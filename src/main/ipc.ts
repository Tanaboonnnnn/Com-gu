/**
 * IPC surface.
 *
 * A fixed list of named handlers, each validating its own input with zod. There is no
 * generic "call this method" or "read this file" channel, so a compromised renderer
 * gains only the operations listed below — it can never reach the filesystem or spawn
 * a process directly. Secrets travel one way: the renderer can set or clear the API
 * key but can never read it back.
 */

import path from 'node:path';
import { isDeepStrictEqual } from 'node:util';
import { app, BrowserWindow, clipboard, dialog, ipcMain, nativeTheme, shell } from 'electron';
import { z } from 'zod';
import { CAPABILITIES, type AppState, type Config, type GeminiRouteCheck, type GeminiRouteInput, type GeminiSetupStatus, type GeminiZrokInput, type GeminiZrokStatus } from '../shared/types.js';
import { applySettings, connect, disconnect, getStatus, onStatusChange } from './connection.js';
import { getConfig, updateConfig } from './config.js';
import { runDiagnostics } from './diagnostics.js';
import { formatLogAsJson, formatLogForClipboard, getLog, logInfo, onLog } from './logger.js';
import { RESERVED_ROOT_NAMES, uniqueRootName, validateNewRoot, SandboxError } from './sandbox.js';
import {
  archiveUnreadableSecrets,
  hasSecret,
  isEncryptionAvailable,
  SecretStorageError,
  secureStorageStatus,
  setSecret,
  storedCredentialsAccessFailed,
  storedCredentialsUnreadable
} from './secrets.js';
import { bundledVersion, locateBinary } from './tunnel/locate.js';
import { TUNNEL_ID_PATTERN } from './tunnel/index.js';
import { forgetWorkspaceRoot, renameWorkspaceRoot } from './workspace.js';
import { hostPlatformInfo } from './platform.js';
import { zrokRouteSchema } from './gemini-zrok-route.js';
import { checkForUpdate, downloadUpdate, installDownloadedUpdate, installerAssetName, resolveUpdateTarget } from './updater.js';
import { launchAtLoginState, setLaunchAtLogin } from './startup.js';
import type { UpdateCheckResult } from '../shared/types.js';
import { commandSandboxRuntimeStatus, prepareCommandSandboxHost } from './run/command-sandbox.js';
import { projectRuntimeHealth } from './health.js';
import { recoverSystem } from './recovery.js';
type UpdateUiState =
  | { status: 'idle' | 'checking' | 'unsupported'; currentVersion: string }
  | { status: 'current'; currentVersion: string; latestVersion: string }
  | {
      status: 'available';
      currentVersion: string;
      latestVersion: string;
      releaseName: string;
      releaseNotes: string;
    }
  | { status: 'downloading'; currentVersion: string; latestVersion: string }
  | { status: 'launched'; currentVersion: string; latestVersion: string }
  | { status: 'error'; currentVersion: string; message: string };

const UPDATE_OFFER_TTL_MS = 60_000;
let runBackgroundUpdateCheck: (() => Promise<void>) | null = null;

/** Called once by startup. Checks only: Policy B never downloads or launches here. */
export async function checkForUpdatesInBackground(): Promise<void> {
  await runBackgroundUpdateCheck?.();
}

/** The only URLs the renderer may ask the OS to open. */
const ALLOWED_LINKS = new Set([
  'https://gemini.google.com/apps',
  // ChatGPT renamed this page from Connectors to Apps and the button followed it; the
  // allowlist did not, so "Open Apps" had been refused here ever since.
  'https://chatgpt.com/#settings/Apps',
  'https://platform.openai.com/settings/organization/tunnels',
  'https://platform.openai.com/settings/organization/api-keys',
  'https://github.com/openai/tunnel-client/releases',
  'https://developers.openai.com/api/docs/guides/secure-mcp-tunnels',
  'https://developers.openai.com/api/docs/guides/developer-mode',
]);

const capabilityPatch = z.object(
  Object.fromEntries(CAPABILITIES.map((c) => [c, z.boolean()])) as Record<
    (typeof CAPABILITIES)[number],
    z.ZodBoolean
  >
);

const settingsPatch = z.object({
  capabilities: capabilityPatch,
  readOnly: z.boolean(),
  tunnel: z.object({
    kind: z.enum(['openai', 'cloudflared', 'manual']),
    tunnelId: z
      .string()
      .max(128)
      .refine((v) => v === '' || TUNNEL_ID_PATTERN.test(v), 'Expected tunnel_ followed by 32 hex characters'),
    // The Desktop connector's own tunnel. Empty is normal and means "not published":
    // Desktop is optional, and most users will never create a second Secure Tunnel.
    desktopTunnelId: z
      .string()
      .max(128)
      .refine((v) => v === '' || TUNNEL_ID_PATTERN.test(v), 'Expected tunnel_ followed by 32 hex characters'),
    linuxDesktopOnCore: z.boolean().optional(),
    binaryPath: z.string().max(4096)
  }),
  ui: z.object({
    minimizeToTray: z.boolean(),
    autoConnect: z.boolean(),
    privacyScreenshots: z.boolean(),
    theme: z.enum(['light', 'dark']),
    locale: z.enum(['en', 'th'])
  })
});

const settingsSave = z.object({ base: settingsPatch, patch: settingsPatch }).strict();
type SettingsSnapshot = z.infer<typeof settingsPatch>;

/**
 * Three-way merge for the renderer's settings form.
 *
 * Independent renderer saves can race. Only apply fields changed relative to the
 * renderer's own base; preserve legacy settings when adjusting unrelated controls.
 */
function mergeSettings(current: Config, base: SettingsSnapshot, wanted: SettingsSnapshot): SettingsSnapshot {
  const pick = <T>(live: T, before: T, next: T): T => (Object.is(before, next) ? live : next);
  const capabilities = Object.fromEntries(
    CAPABILITIES.map((capability) => [
      capability,
      pick(current.capabilities[capability], base.capabilities[capability], wanted.capabilities[capability])
    ])
  ) as Config['capabilities'];
  return {
    capabilities,
    readOnly: pick(current.readOnly, base.readOnly, wanted.readOnly),
    tunnel: {
      kind: pick(current.tunnel.kind, base.tunnel.kind, wanted.tunnel.kind),
      tunnelId: pick(current.tunnel.tunnelId, base.tunnel.tunnelId, wanted.tunnel.tunnelId),
      desktopTunnelId: pick(
        current.tunnel.desktopTunnelId,
        base.tunnel.desktopTunnelId,
        wanted.tunnel.desktopTunnelId
      ),
      linuxDesktopOnCore: process.platform === 'linux'
        ? pick(current.tunnel.linuxDesktopOnCore, base.tunnel.linuxDesktopOnCore, wanted.tunnel.linuxDesktopOnCore)
        : current.tunnel.linuxDesktopOnCore,
      binaryPath: pick(current.tunnel.binaryPath, base.tunnel.binaryPath, wanted.tunnel.binaryPath)
    },
    ui: {
      minimizeToTray: pick(current.ui.minimizeToTray, base.ui.minimizeToTray, wanted.ui.minimizeToTray),
      autoConnect: pick(current.ui.autoConnect, base.ui.autoConnect, wanted.ui.autoConnect),
      privacyScreenshots: pick(
        current.ui.privacyScreenshots,
        base.ui.privacyScreenshots,
        wanted.ui.privacyScreenshots
      ),
      theme: pick(current.ui.theme, base.ui.theme, wanted.ui.theme),
      locale: pick(current.ui.locale, base.ui.locale, wanted.ui.locale)
    }
  };
}

const renameRoot = z.object({
  name: z.string().min(1).max(32),
  newName: z
    .string()
    .min(1)
    .max(32)
    .regex(/^[a-z0-9][a-z0-9._-]*$/, 'Lowercase letters, digits, dot, dash and underscore only')
});

const recoveryOperation = z.literal('restart-tunnel');

function resolvedBinary(config: Config): string | null {
  if (config.tunnel.kind === 'cloudflared') return locateBinary('cloudflared', config.tunnel.binaryPath);
  if (config.tunnel.kind === 'openai') return locateBinary('tunnel-client', config.tunnel.binaryPath);
  return null;
}

async function buildState(): Promise<AppState> {
  const config = getConfig();
  const status = getStatus();
  const [rawSecureStorage, hasApiKey] = await Promise.all([secureStorageStatus(), hasSecret('openaiApiKey')]);
  const accessFailed = storedCredentialsAccessFailed();
  const unreadable = storedCredentialsUnreadable();
  const secureStorage = unreadable
    ? { ...rawSecureStorage, available: false, reason: 'stored_credentials_unreadable' as const }
    : accessFailed
      ? { ...rawSecureStorage, available: false, reason: 'credential_access_retryable' as const }
      : rawSecureStorage;
  return {
    // An allowlist keeps retired fields (including custom Goal prompts) in the
    // profile for rollback, never in renderer snapshots or writable IPC.
    config: {
      roots: config.roots,
      capabilities: config.capabilities,
      readOnly: config.readOnly,
      tunnel: config.tunnel,
      ui: config.ui
    },
    status,
    platform: hostPlatformInfo(),
    secureStorage,
    storedCredentialsAccessFailed: accessFailed,
    storedCredentialsUnreadable: unreadable,
    hasApiKey,
    resolvedBinary: resolvedBinary(config),
    bundledTunnelVersion: bundledVersion(),
    systemHealth: projectRuntimeHealth(status),
    commandSandbox: commandSandboxRuntimeStatus()
  };
}

/** Wraps a handler so a thrown error becomes a message the UI can show. */
function handle<T>(channel: string, fn: (payload: unknown) => Promise<T>, authorize?: (event: Electron.IpcMainInvokeEvent) => boolean): void {
  ipcMain.handle(channel, async (event, payload: unknown) => {
    try {
      if (authorize && !authorize(event)) throw new Error('This action is only available in the main window');
      return { ok: true as const, data: await fn(payload) };
    } catch (err) {
      const message =
        err instanceof SandboxError || err instanceof z.ZodError
          ? err instanceof z.ZodError
            ? (err.issues[0]?.message ?? 'Invalid input')
            : err.message
          : err instanceof Error
            ? err.message
            : String(err);
      return {
        ok: false as const,
        error: message,
        ...(err instanceof SecretStorageError ? { errorCode: err.code } : {})
      };
    }
  });
}

// Route discovery only accepts this device's own Tailscale origin. Main rechecks
// ownership, the folder grant and port status independently before committing.
const geminiRoute = z.object({
  selectedRoot: z.string().max(32).regex(/^[a-z0-9][a-z0-9._-]*$/),
  issuer: z.string().max(200).regex(/^https:\/\/[a-z0-9-]+\.[a-z0-9-]+\.ts\.net(?:\/comgu|:(?:8443|10000))?$/),
  port: z.number().int().min(1024).max(65535)
}).strict();
const geminiProbe = geminiRoute.extend({
  selectedRoot: geminiRoute.shape.selectedRoot.or(z.literal('')),
  issuer: geminiRoute.shape.issuer.or(z.literal(''))
});

type LocalGeminiPairing = {
  mcpUrl: string;
  workspaceLabel: string;
  clientId?: string;
  clientSecret?: string;
  pin?: string;
  reused?: boolean;
};
type LocalGeminiSetup = {
  status: () => Promise<GeminiSetupStatus>;
  checkRoute?: (route: GeminiRouteInput) => Promise<GeminiRouteCheck>;
  saveRoute?: (route: GeminiRouteInput) => Promise<GeminiSetupStatus>;
  connectDraft?: (route: GeminiRouteInput) => Promise<LocalGeminiPairing & { setup: GeminiSetupStatus }>;
  disconnect?: () => Promise<void>;
  begin: (options?: { add?: boolean }) => Promise<LocalGeminiPairing>;
  zrokStatus?: () => Promise<GeminiZrokStatus>;
  connectZrok?: (route: GeminiZrokInput) => Promise<LocalGeminiPairing & { setup: GeminiZrokStatus }>;
  renewZrokPairing?: () => Promise<LocalGeminiPairing & { setup: GeminiZrokStatus }>;
  addZrokAccount?: () => Promise<LocalGeminiPairing & { setup: GeminiZrokStatus }>;
  stopZrok?: () => Promise<void>;
};
function safeGeminiPairError(error: unknown): Error {
  // Filesystem, OAuth and listener errors may contain private details.
  const code = error instanceof Error ? error.message : '';
  if (['GEMINI_ROUTE_INVALID', 'GEMINI_ROUTE_NOT_READY', 'GEMINI_EXTERNAL_FUNNEL', 'GEMINI_PATH_UNCERTAIN',
    'GEMINI_CANCELLED', 'GEMINI_ZROK_BUSY', 'GEMINI_PAIRING_LIMIT'].includes(code))
    return new Error(code);
  return new Error(code === 'Gemini connection was not approved' ? 'GEMINI_CANCELLED' : 'GEMINI_PAIR_FAILED');
}
let geminiCandidateSetup: LocalGeminiSetup | null = null;

/** Only the main process can install this lifecycle. No renderer-provided profile paths or capabilities. */
export function setGeminiCandidateSetup(setup: LocalGeminiSetup | null): void {
  geminiCandidateSetup = setup;
}

export function registerIpc(getWindow: () => BrowserWindow | null): void {
  const geminiSender = (event: Electron.IpcMainInvokeEvent): boolean => {
    const target = getWindow();
    return !!target && !target.isDestroyed() && event.sender === target.webContents &&
      event.senderFrame === target.webContents.mainFrame;
  };

  const push = (channel: string, ...args: unknown[]): void => {
    const target = getWindow();
    if (!target || target.isDestroyed()) return;
    target.webContents.send(channel, ...args);
  };

  const currentVersion = app.getVersion();
  let updateState: UpdateUiState = { status: 'idle', currentVersion };
  let offer: {
    release: Extract<UpdateCheckResult, { status: 'available' }>;
    installer: string;
    checkedAt: number;
  } | null = null;
  const freshOffer = (installer: string): boolean => {
    if (!offer || offer.installer !== installer) return false;
    const age = Date.now() - offer.checkedAt;
    return age >= 0 && age < UPDATE_OFFER_TTL_MS;
  };
  let updateCheckInFlight: Promise<UpdateUiState> | null = null;

  const publishUpdateState = (next: UpdateUiState): UpdateUiState => {
    updateState = next;
    push('update:changed', next);
    return next;
  };

  const runUpdateCheck = (): Promise<UpdateUiState> => {
    if (updateCheckInFlight) return updateCheckInFlight;
    if (updateState.status === 'downloading') return Promise.resolve(updateState);
    const target = resolveUpdateTarget(process.platform, process.arch, process.env);
    if (!target) return Promise.resolve(publishUpdateState({ status: 'unsupported', currentVersion }));
    // Clicking a just-announced update opens the validated offer, not another
    // immediate request that can discard it on a transient failure or rate limit.
    const installer = installerAssetName(target);
    if (updateState.status === 'available' && freshOffer(installer)) return Promise.resolve(updateState);
    offer = null;
    publishUpdateState({ status: 'checking', currentVersion });
    updateCheckInFlight = checkForUpdate({ currentVersion, target }).then((result) => {
      if (result.status === 'available') {
        offer = { release: result, installer, checkedAt: Date.now() };
        return publishUpdateState({
          status: 'available',
          currentVersion,
          latestVersion: result.latestVersion,
          releaseName: result.releaseName,
          releaseNotes: result.releaseNotes
        });
      }
      return publishUpdateState(result);
    }).finally(() => {
      updateCheckInFlight = null;
    });
    return updateCheckInFlight;
  };

  runBackgroundUpdateCheck = async () => {
    await runUpdateCheck();
  };

  // Launch-at-login belongs to the OS, not config.json. Read it fresh whenever the UI asks.
  handle('startup:get', async () => launchAtLoginState());
  handle('startup:set', async (payload) => {
    const { enabled } = z.object({ enabled: z.boolean() }).strict().parse(payload);
    return setLaunchAtLogin(enabled);
  });

  handle('update:get', async () => updateState);
  handle('update:check', async () => runUpdateCheck());
  handle('update:install', async () => {
    if (updateState.status === 'checking' || updateState.status === 'downloading' || updateState.status === 'launched') {
      return updateState;
    }
    if (!offer || updateState.status !== 'available') {
      return publishUpdateState({ status: 'error', currentVersion, message: 'Check for an update first.' });
    }
    const target = resolveUpdateTarget(process.platform, process.arch, process.env);
    if (!target) return publishUpdateState({ status: 'unsupported', currentVersion });
    const { release, installer } = offer;
    if (!freshOffer(installerAssetName(target))) {
      const refreshed = await runUpdateCheck();
      // The user confirmed exactly this offer. If anything changed (even just the
      // checksum URL on the same version), show the new result for another review.
      if (refreshed.status !== 'available' || !offer || installer !== offer.installer ||
          !isDeepStrictEqual(release, offer.release)) return refreshed;
    }
    offer = null;
    publishUpdateState({ status: 'downloading', currentVersion, latestVersion: release.latestVersion });
    let failure = 'Could not stage the update. Check the temporary folder and try again.';
    try {
      const downloaded = await downloadUpdate({
        target,
        version: release.latestVersion,
        assets: release.assets,
        stagingDir: path.join(app.getPath('temp'), 'comgu-updates', `v${release.latestVersion}`)
      });
      if (downloaded.status === 'error') {
        return publishUpdateState({ status: 'error', currentVersion, message: downloaded.message });
      }
      failure = 'Could not verify the staged installer (SHA-256). Download the update again.';
      await installDownloadedUpdate({
        installerPath: downloaded.installerPath,
        sha256: downloaded.sha256,
        launch: async (installerPath) => {
          failure = 'Could not open the verified installer. Check that this device allows installation.';
          if (await shell.openPath(installerPath)) throw new Error(failure);
        }
      });
      return publishUpdateState({ status: 'launched', currentVersion, latestVersion: release.latestVersion });
    } catch {
      // Native errors may include private paths. A failed stage must also clear the busy state.
      return publishUpdateState({ status: 'error', currentVersion, message: failure });
    }
  });

  handle('state:get', async () => {
    const state = await buildState();
    // Native package smoke uses this as the end-to-end renderer readiness barrier. Unlike
    // `did-finish-load`, it can only happen after the renderer's first IPC request has completed
    // secure-storage availability/decryption probes and the rest of the initial state snapshot.
    logInfo('renderer state ready');
    return state;
  });

  handle('settings:save', async (payload) => {
    const request = settingsSave.parse(payload);
    const next = await updateConfig((config) => ({ ...config, ...mergeSettings(config, request.base, request.patch) }));
    // Renderer palette changes are immediate, so keep OS/Electron-owned chrome in lock-step too.
    // Without this, selecting Dark on macOS left the title bar, menus and file picker in the
    // system theme until restart (and startup still defaulted to system before index.ts applies it).
    nativeTheme.themeSource = next.ui.theme;
    // BrowserWindow's native backing color is fixed at construction unless updated explicitly.
    // Keep it in lock-step too: the default macOS application menu exposes Reload, and after a
    // live theme switch an old opposite background otherwise flashes behind the renderer while it
    // paints again. This is also the color Electron shows during any later renderer reload/failure.
    getWindow()?.setBackgroundColor(next.ui.theme === 'dark' ? '#0e0e11' : '#ffffff');
    // Permissions and the second tunnel id both decide whether the optional Desktop
    // connector should be published. Without this, enabling desktop access or pasting its
    // tunnel id left the connector unpublished until the user happened to reconnect, with
    // the card still saying "not published" and nothing explaining why.
    await applySettings();
    logInfo('settings updated');
    return buildState();
  });

  async function addRoot(geminiOnly: boolean) {
    if (geminiOnly && !geminiCandidateSetup) throw new Error('Gemini is unavailable.');
    const window = getWindow();
    if (!window) throw new Error('No window');
    const result = await dialog.showOpenDialog(window, {
      title: geminiOnly ? 'Approve a folder for Gemini' : 'Approve a folder for ChatGPT',
      properties: ['openDirectory']
    });
    if (result.canceled || !result.filePaths[0]) return buildState();

    let addedName = '';
    await updateConfig(async (config) => {
      const real = await validateNewRoot(result.filePaths[0]!, config.roots);
      const name = uniqueRootName(real, config.roots);
      addedName = name;
      // One atomic save. A Gemini-only folder is never temporarily visible to GPT.
      const root: Config['roots'][number] = {
        name, path: real, enabled: !geminiOnly, gemini: geminiOnly ? 'edit' : 'off'
      };
      return { ...config, roots: [...config.roots, root] };
    });
    logInfo(`approved folder /${addedName} for ${geminiOnly ? 'Gemini' : 'ChatGPT'}`);
    return buildState();
  }
  handle('roots:add', () => addRoot(false));
  handle('roots:addGemini', () => addRoot(true), geminiSender);

  const folderMode = z.enum(['off', 'read', 'edit']);
  const folderRequest = z.object({
    root: z.object({
      name: z.string().min(1).max(32), path: z.string().min(2).max(4096),
      enabled: z.boolean().optional(), gemini: folderMode.optional(),
      geminiGrantId: z.uuid().optional(), geminiEditId: z.uuid().optional()
    }).strict(),
    patch: z.object({ enabled: z.boolean().optional(), gemini: folderMode.optional() }).strict()
  }).strict();

  handle('roots:setProviders', async (payload) => {
    const setup = geminiCandidateSetup;
    if (!setup) throw new Error('Gemini is unavailable.');
    const { root, patch } = folderRequest.parse(payload);
    if (patch.enabled === undefined && patch.gemini === undefined) throw new Error('Choose a provider.');
    // Legacy routes carried one implicit grant. Keep it only if the trusted local
    // route still names this exact row. Never use a renderer-provided route name.
    const legacy = root.gemini === undefined && root.enabled !== false && patch.enabled === false &&
      patch.gemini !== 'off' && (await setup.status()).root === root.name;
    await updateConfig(config => {
      const live = config.roots.find(item => item.name === root.name);
      if (!live || setup !== geminiCandidateSetup || !isDeepStrictEqual(live, root)) {
        throw new Error('Folder permissions changed. Check the folder and try again.');
      }
      const enabled = patch.enabled ?? live.enabled;
      const gemini = patch.gemini ?? live.gemini ?? (legacy ? 'edit' : 'off');
      return { ...config, roots: config.roots.map(item => item === live ? { ...live, enabled, gemini } : item) };
    });
    logInfo(`updated providers for /${root.name}`);
    return buildState();
  }, geminiSender);

  handle('roots:remove', async (payload) => {
    const { name } = z.object({ name: z.string().min(1).max(32) }).parse(payload);
    await updateConfig((config) => {
      if (!config.roots.some((root) => root.name === name)) throw new Error(`/${name} is not an approved folder`);
      return {
        ...config,
        roots: config.roots.filter((r) => r.name !== name)
      };
    });
    forgetWorkspaceRoot(name);
    logInfo(`removed folder /${name}`);
    return buildState();
  });

  handle('roots:setEnabled', async (payload) => {
    const { name, enabled } = z.object({ name: z.string().min(1).max(32), enabled: z.boolean() }).parse(payload);
    await updateConfig((config) => {
      if (!config.roots.some((root) => root.name === name)) throw new Error(`/${name} is not an approved folder`);
      return {
        ...config,
        roots: config.roots.map((root) => (root.name === name ? { ...root, enabled,
          ...(geminiCandidateSetup && root.gemini === undefined ? { gemini: 'off' as const } : {}) } : root))
      };
    });
    logInfo(`${enabled ? 'enabled' : 'disabled'} folder /${name}`);
    return buildState();
  });

  handle('roots:rename', async (payload) => {
    const { name, newName } = renameRoot.parse(payload);
    if (RESERVED_ROOT_NAMES.has(newName)) {
      throw new SandboxError(`/${newName} is reserved by ComGu and cannot be used as a folder name`);
    }
    const captured = getConfig().roots.find((root) => root.name === name);
    if (!captured) throw new Error(`/${name} is not an approved folder`);
    await updateConfig((config) => {
      if (!config.roots.some((root) => root.name === name)) throw new Error(`/${name} is not an approved folder`);
      if (config.roots.some((r) => r.name !== name && r.name === newName)) {
        throw new Error(`/${newName} is already used`);
      }
      return {
        ...config,
        roots: config.roots.map((r) => (r.name === name ? { ...r, name: newName,
          ...(geminiCandidateSetup && r.gemini === undefined && name !== newName ? { gemini: 'off' as const } : {}) } : r))
      };
    });
    renameWorkspaceRoot(name, newName);
    return buildState();
  });

  // Legacy credentials remain in the encrypted store. This renderer can only change the tunnel key.
  handle('secret:set', async (payload) => {
    const { value, key } = z
      .object({ value: z.string().max(500), key: z.literal('openaiApiKey').default('openaiApiKey') })
      .parse(payload);
    if (!(await isEncryptionAvailable())) {
      throw new Error('Secure OS credential storage is unavailable, so the key cannot be stored safely.');
    }
    await setSecret(key, value);
    logInfo(value.trim() === '' ? 'api key cleared' : 'api key stored');
    return buildState();
  });

  // Recovery is intentionally a separate explicit action from setting/clearing one key. An
  // unreadable blob may also contain the OpenRouter key and browser-pairing identity, so pretending
  // one field can be replaced safely would either destroy unknown data or weaken the fail-closed
  // rule. secrets.ts preserves the original ciphertext before this handler returns success.
  handle('secret:resetUnreadable', async () => {
    await archiveUnreadableSecrets();
    logInfo('unreadable encrypted credential store archived; fresh secure store ready');
    return buildState();
  });

  handle('binary:pick', async () => {
    const window = getWindow();
    if (!window) throw new Error('No window');
    const result = await dialog.showOpenDialog(window, {
      title: 'Select the tunnel executable',
      properties: ['openFile'],
      ...(process.platform === 'win32' ? { filters: [{ name: 'Programs', extensions: ['exe'] }] } : {})
    });
    if (result.canceled || !result.filePaths[0]) return buildState();
    await updateConfig((config) => ({
      ...config,
      tunnel: { ...config.tunnel, binaryPath: result.filePaths[0]! }
    }));
    // This is a Core transport setting just like changing the method/tunnel id in the form.
    // Apply it immediately when connected rather than saving a path the running child never
    // uses until some unrelated future reconnect.
    await applySettings();
    return buildState();
  });

  handle('connection:connect', async () => {
    await connect();
    return buildState();
  });

  handle('connection:disconnect', async () => {
    await disconnect();
    return buildState();
  });

  handle('diagnostics:run', async () => runDiagnostics());
  handle('recovery:run', async (payload) => recoverSystem(recoveryOperation.parse(payload)));

  handle('log:get', async () => getLog());
  const logScope = z.enum(['all', 'device']).optional();
  handle('log:text', async (scope) => formatLogForClipboard(logScope.parse(scope)));
  handle('log:json', async (scope) => formatLogAsJson(logScope.parse(scope)));
  handle('clipboard:write', async (payload) => {
    const { text } = z.object({ text: z.string().max(1_000_000) }).parse(payload);
    clipboard.writeText(text);
    return true;
  });

  handle('gemini-candidate:status', async () => {
    try { return await geminiCandidateSetup?.status() ?? null; }
    catch { throw new Error('GEMINI_STATUS_FAILED'); }
  }, geminiSender);
  handle('gemini-candidate:check-route', async payload => {
    const route = geminiProbe.safeParse(payload);
    if (!route.success) return { state: 'invalid' };
    try { return await geminiCandidateSetup?.checkRoute?.(route.data) ?? { state: 'unavailable' }; }
    catch { return { state: 'unavailable' }; }
  }, geminiSender);
  handle('gemini-candidate:save-route', async payload => {
    const route = geminiRoute.safeParse(payload);
    if (!route.success) throw new Error('GEMINI_ROUTE_INVALID');
    if (!geminiCandidateSetup?.saveRoute) throw new Error('GEMINI_ROUTE_FAILED');
    try { return await geminiCandidateSetup.saveRoute(route.data); }
    catch (error) {
      const code = error instanceof Error ? error.message : '';
      throw new Error(['GEMINI_ROUTE_INVALID', 'GEMINI_ROUTE_NOT_READY', 'GEMINI_CANCELLED'].includes(code)
        ? code : 'GEMINI_ROUTE_FAILED');
    }
  }, geminiSender);
  handle('gemini-candidate:disconnect', async payload => {
    if (payload !== undefined || !geminiCandidateSetup?.disconnect) throw new Error('GEMINI_DISCONNECT_FAILED');
    try { await geminiCandidateSetup.disconnect(); }
    catch (error) {
      if (error instanceof Error && ['GEMINI_CANCELLED', 'GEMINI_PATH_UNCERTAIN'].includes(error.message))
        throw new Error(error.message);
      throw new Error('GEMINI_DISCONNECT_FAILED');
    }
  }, geminiSender);
  handle('gemini-candidate:begin', async payload => {
    const options = z.object({ add: z.literal(true) }).strict().optional().safeParse(payload);
    if (!options.success || !geminiCandidateSetup) throw new Error('GEMINI_PAIR_FAILED');
    try { return options.data ? await geminiCandidateSetup.begin(options.data) : await geminiCandidateSetup.begin(); }
    catch (error) { throw safeGeminiPairError(error); }
  }, geminiSender);
  handle('gemini-candidate:connect-draft', async payload => {
    const route = geminiRoute.safeParse(payload);
    if (!route.success || !route.data.issuer.endsWith('.ts.net/comgu')) throw new Error('GEMINI_ROUTE_INVALID');
    if (!geminiCandidateSetup?.connectDraft) throw new Error('GEMINI_PAIR_FAILED');
    try { return await geminiCandidateSetup.connectDraft(route.data); }
    catch (error) { throw safeGeminiPairError(error); }
  }, geminiSender);

  // zrok is not another input mode for the existing Tailscale actions.
  // Status never verifies the public link, and this action accepts neither
  // local target parameters nor a renderer-supplied approval flag.
  handle('gemini-zrok:status', async payload => {
    if (payload !== undefined) throw new Error('GEMINI_STATUS_FAILED');
    try { return await geminiCandidateSetup?.zrokStatus?.() ?? null; }
    catch { throw new Error('GEMINI_STATUS_FAILED'); }
  }, geminiSender);
  handle('gemini-zrok:connect', async payload => {
    const route = zrokRouteSchema.safeParse(payload);
    if (!route.success) throw new Error('GEMINI_ROUTE_INVALID');
    if (!geminiCandidateSetup?.connectZrok) throw new Error('GEMINI_PAIR_FAILED');
    try { return await geminiCandidateSetup.connectZrok(route.data); }
    catch (error) {
      const code = error instanceof Error ? error.message : '';
      if (['GEMINI_ZROK_INTERSTITIAL', 'GEMINI_ZROK_ACCESS', 'GEMINI_ZROK_TLS', 'GEMINI_ZROK_TARGET',
        'GEMINI_ZROK_UNREACHABLE', 'GEMINI_ZROK_PORT_BUSY', 'GEMINI_ZROK_SETTINGS'].includes(code)) throw new Error(code);
      throw safeGeminiPairError(error);
    }
  }, geminiSender);
  handle('gemini-zrok:renew', async payload => {
    if (payload !== undefined || !geminiCandidateSetup?.renewZrokPairing) throw new Error('GEMINI_PAIR_FAILED');
    try { return await geminiCandidateSetup.renewZrokPairing(); }
    catch (error) { throw safeGeminiPairError(error); }
  }, geminiSender);
  handle('gemini-zrok:add-account', async payload => {
    if (payload !== undefined || !geminiCandidateSetup?.addZrokAccount) throw new Error('GEMINI_PAIR_FAILED');
    try { return await geminiCandidateSetup.addZrokAccount(); }
    catch (error) { throw safeGeminiPairError(error); }
  }, geminiSender);
  handle('gemini-zrok:stop', async payload => {
    if (payload !== undefined || !geminiCandidateSetup?.stopZrok) throw new Error('GEMINI_DISCONNECT_FAILED');
    try { await geminiCandidateSetup.stopZrok(); }
    catch { throw new Error('GEMINI_DISCONNECT_FAILED'); }
  }, geminiSender);

  handle('link:open', async (payload) => {
    const { url } = z.object({ url: z.string().max(500) }).parse(payload);
    if (!ALLOWED_LINKS.has(url)) throw new Error('That link is not allowed');
    await shell.openExternal(url);
    return true;
  });

  // Explicit maintenance only: this is the sole renderer path that may request UAC for MXC
  // host preparation. No argument can select a helper, command or path.
  handle('commandSandbox:prepare', async () => {
    await prepareCommandSandboxHost();
    return buildState();
  });


  // Push updates so the UI reflects tunnel progress without polling. buildState() crosses
  // async secret reads, so an older snapshot can otherwise resolve after a newer one and
  // repaint stale config/status. Latest-request-wins makes the push stream monotonic.
  /**
   * Sends to the renderer, if there still is one.
   *
   * A null window was always handled; a *destroyed* one was not. Electron keeps the object
   * alive after the window is gone, so `getWindow()` stays truthy and merely reading
   * `.webContents` off it throws. That is not just a missed repaint: `onLog` runs inside
   * `log()`, synchronously, on the caller's own stack — so once the window was destroyed,
   * every log line written during teardown threw into whatever was writing it. The MCP drain's
   * force-close timer died on its own `logWarn` before it could force anything, and the app
   * sat draining a half-closed tunnel socket forever, with no window, no tray, and the
   * single-instance lock still held.
   */
  let statePushGeneration = 0;
  const pushState = (): void => {
    const generation = ++statePushGeneration;
    void buildState().then((state) => {
      if (generation !== statePushGeneration) return;
      push('state:changed', state);
    });
  };
  onStatusChange(pushState);
  onLog((entry) => push('log:entry', entry));
}
