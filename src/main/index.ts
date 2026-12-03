/**
 * Main process entry: window, tray, and the security posture for the renderer.
 */

import path from 'node:path';
import { app, BrowserWindow, Menu, Tray, clipboard, dialog, nativeImage, nativeTheme, screen, session } from 'electron';
import { getConfig, initConfigPath, loadConfig } from './config.js';
import { checkForUpdatesInBackground, registerIpc, setGeminiCandidateSetup } from './ipc.js';
import { loadGeminiSetup } from './gemini-setup.js';
import { logError, logInfo, logWarn } from './logger.js';
import { writePerfReadyMarker } from './perf-marker.js';
import { unifiedExecManager } from './codex/manager.js';
import { initSecretsPath } from './secrets.js';
import { recoverDurableGoalRuns, setBrowserOpener, shutdownBridge, startBridge } from './bridge.js';
import { flushSessions, initSessionStore, pruneSessions } from './session/store.js';
import {
  flushRecorder,
  queueDeterministicAttributionRepair,
  setAgentBinder,
  setAgentConversationLookup
} from './session/recorder.js';
import type { RetiredWorkersSnapshot, SwarmSnapshot } from './agents.js';
import { flushDurable, initDurableStore, readDurable, writeDurableNow } from './durable.js';
import { restoreRequestCorrelations } from './session/correlation.js';
import { configureComputerClipboard, stopComputerHelper } from './computer/index.js';
import type { GoalObjectivesSnapshot } from './goal.js';
import {
  CONTINUATIONS_STATE,
  restoreContinuations,
  setContinuationRecoveryHooks,
  type ContinuationSnapshot
} from './session/continuation.js';
import { startSessionRetentionMaintenance } from './session/retention.js';
import { runShutdownSequence } from './shutdown.js';
import { windowLayoutForWorkArea } from './window-layout.js';
import { openInPreferredBrowser } from './browser.js';
import {
  createWindowActivationGate,
  ownsAppRuntime,
  registerNativeWindowActivation,
  shouldBeginAppBootstrap,
  shouldQuitOnWindowAllClosed
} from './window-lifecycle.js';
import { trayGuidArgsForPlatform, trayImageSpec } from './tray-image.js';
import { browserWindowIconPath } from './window-icon.js';
import { migrateLegacyUserData, resolveCompatibleUserDataPath } from './migration.js';
import { t, type MessageKey } from '../shared/i18n/index.js';
import {
  CHAT_WORKSPACE_SCOPES_STATE,
  restoreChatWorkspaceScopes,
  type ChatWorkspaceScopesSnapshot
} from './chat-workspace-scope.js';
import { extensionDir } from './extension-path.js';
import { passwordStoreForDesktop } from './linux-password-store.js';
import { runtimeProfile } from './runtime/profile.js';
import { createComGuRuntime } from './runtime/runtime.js';
import { createRuntimeFeatureLoader } from './runtime/features.js';
import {
  desktopFeatureFactories,
  loadedDesktopAgentsModule,
  loadedDesktopGoalModule
} from './runtime/desktop-features.js';
import { currentMachineProfile, initMachineProfile } from './machine/profile.js';
import { createRuntimeControlServer } from './runtime/control.js';
import {
  applySettings as applyConnectionSettings,
  connect as connectConnection,
  disconnect as disconnectConnection,
  getStatus as connectionStatus,
  onStatusChange as onConnectionStatusChange,
  shutdownConnection
} from './connection.js';

/** Durable state file holding the multi-agent run. Hashes only, never credentials. */
const SWARM_STATE = 'swarm';
const RETIRED_WORKERS_STATE = 'retired-workers';
const GOAL_OBJECTIVES_STATE = 'goal-objectives';
const ACTIVE_RUNTIME_PROFILE = runtimeProfile('desktop-app');
const desktopFeatures = createRuntimeFeatureLoader(ACTIVE_RUNTIME_PROFILE, desktopFeatureFactories());
const desktopRuntime = createComGuRuntime(ACTIVE_RUNTIME_PROFILE, {
  connect: connectConnection,
  disconnect: disconnectConnection,
  status: connectionStatus,
  subscribe: onConnectionStatusChange,
  shutdown: shutdownConnection
}, undefined, desktopFeatures);
configureComputerClipboard({
  readText: () => clipboard.readText(),
  writeText: (text) => clipboard.writeText(text)
});

let window: BrowserWindow | null = null;
let geminiSetup: Awaited<ReturnType<typeof loadGeminiSetup>> = null;
let tray: Tray | null = null;
let quitting = false;
let shutdownStarted = false;
let shutdownComplete = false;
let stopSessionRetention: (() => void) | null = null;
let desktopControlReady = false;

// Ask Electron for GNOME Secret Service explicitly before safeStorage/OSCrypt initialises. A
// user-supplied --password-store remains authoritative, and KDE stays on Electron's native
// KWallet generation detection. ComGu still rejects any resulting v10 ciphertext later.
if (process.platform === 'linux' && !app.commandLine.hasSwitch('password-store')) {
  const store = passwordStoreForDesktop(process.env['XDG_CURRENT_DESKTOP']);
  if (store) app.commandLine.appendSwitch('password-store', store);
}

// Preserve the original Electron userData for upgraded users before Chromium/safeStorage
// initialize. The old directory contains Local State, which owns the OS-encrypted key used to
// decrypt secrets.bin. Clean installs keep Electron's normal ComGu directory.
const defaultUserData = app.getPath('userData');
const compatibleUserData = resolveCompatibleUserDataPath({
  appDataDir: path.dirname(defaultUserData),
  defaultUserDataDir: defaultUserData
});
if (compatibleUserData !== defaultUserData) app.setPath('userData', compatibleUserData);

// One instance only: two copies would fight over the tunnel and the config file.
const hasSingleInstanceLock = app.requestSingleInstanceLock();
if (!hasSingleInstanceLock) {
  // `app.quit()` does not make the rest of this module stop executing. Mark this process as a
  // terminal secondary instance immediately, so neither native activation nor the async bootstrap
  // below can touch shared config/durable state while the primary instance is still running.
  quitting = true;
  app.quit();
}

// Electron's single-instance lock only arbitrates Desktop vs Desktop. The profile control
// channel is the frontend-independent authority shared with the standalone CLI, and is acquired
// before machine/config/secrets/durable initialization. A losing Desktop process therefore never
// reaches mutable ComGu profile bootstrap.
const desktopControlServer = createRuntimeControlServer({
  profileDir: compatibleUserData,
  handlers: {
    status: async () => ({
      runtime: desktopControlReady ? 'running' : 'starting',
      mode: 'desktop',
      machine: currentMachineProfile(),
      connection: desktopRuntime.status()
    }),
    connect: async () => {
      if (!desktopControlReady) throw new Error('Desktop runtime is still starting');
      await desktopRuntime.connect();
    },
    disconnect: async () => {
      if (!desktopControlReady) throw new Error('Desktop runtime is still starting');
      await desktopRuntime.disconnect();
    },
    reload: async () => {
      if (!desktopControlReady) throw new Error('Desktop runtime is still starting');
      await loadConfig();
      await applyConnectionSettings();
    },
    shutdown: async () => {
      setImmediate(() => app.quit());
    }
  }
});
let desktopControlStartError: Error | null = null;
const desktopControlStart = hasSingleInstanceLock
  ? desktopControlServer.start().then(
      () => true,
      (error) => {
        desktopControlStartError = error instanceof Error ? error : new Error(String(error));
        return false;
      }
    )
  : Promise.resolve(false);

function createWindow(): void {
  const layout = windowLayoutForWorkArea(screen.getPrimaryDisplay().workArea);
  const icon = browserWindowIconPath(process.platform, app.isPackaged, process.resourcesPath);
  window = new BrowserWindow({
    ...layout,
    ...(icon ? { icon } : {}),
    fullscreenable: false,
    show: false,
    autoHideMenuBar: true,
    // Painted before the renderer loads, so a dark window never flashes white.
    backgroundColor: getConfig().ui.theme === 'dark' ? '#0e0e11' : '#ffffff',
    title: 'ComGu',
    webPreferences: {
      preload: path.join(__dirname, '../preload/index.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      webviewTag: false,
      // The renderer only ever loads our own local files.
      webSecurity: true
    }
  });

  window.once('ready-to-show', () => {
    // A renderer can finish loading after Cmd+Q has already entered bounded teardown. Never let
    // that late native event make the app visible again while `will-quit` is draining.
    if (!quitting) window?.show();
  });

  // A renderer that fails to load leaves a blank window with no other clue, so
  // record it where the diagnostics panel can show it.
  window.webContents.on('did-finish-load', () => logInfo('window loaded'));
  window.webContents.on('did-fail-load', (_event, code, description) =>
    logError(`window failed to load (${code}): ${description}`)
  );
  // Renderer errors are otherwise invisible from here. Only errors, and only the
  // message text — never anything the page was working with.
  window.webContents.on('console-message', (details) => {
    if (details.level === 'error') logError(`renderer: ${details.message}`);
  });

  // Nothing in this app should ever open a second window or navigate away.
  window.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
  window.webContents.on('will-navigate', (event) => event.preventDefault());
  window.webContents.on('will-redirect', (event) => event.preventDefault());
  window.webContents.on('will-attach-webview', (event) => event.preventDefault());

  window.on('close', (event) => {
    if (!quitting && getConfig().ui.minimizeToTray) {
      event.preventDefault();
      window?.hide();
    }
  });

  // Electron keeps the object after the window is gone, and every member on it throws from
  // then on. Holding that reference made `getWindow()` answer "yes, there is a window" for
  // the rest of the process, so the renderer pushes and the tray's Open both aimed at a
  // corpse. Dropping it is what makes those paths take their existing null branch.
  window.on('closed', () => {
    window = null;
  });

  if (process.env.ELECTRON_RENDERER_URL) {
    void window.loadURL(process.env.ELECTRON_RENDERER_URL);
  } else {
    void window.loadFile(path.join(__dirname, '../renderer/index.html'));
  }
}

function showWindow(): void {
  // Defense in depth for every current or future native activation source. The explicit gate
  // below additionally protects the long pre-window startup interval, while this invariant makes
  // a direct caller harmless once `before-quit` has started.
  if (quitting) return;
  if (!window) {
    createWindow();
    return;
  }
  if (window.isMinimized()) window.restore();
  window.show();
  window.focus();
}

// Electron promises `second-instance` only after its own `ready`, not after our async startup.
// Until CSP/permission handlers and IPC are installed below, a re-launch is only a focus request
// for the initial window that startup is already going to show, so do not construct one early.
const windowActivation = createWindowActivationGate(showWindow);

/** Build the native tray image from encoded PNGs, never platform-dependent bitmap bytes. */
function trayIcon(running: boolean): Electron.NativeImage {
  const spec = trayImageSpec(process.platform, running);
  const [base, ...highDpi] = spec.representations;
  const image = nativeImage.createFromBuffer(base.png, { scaleFactor: base.scaleFactor });
  for (const representation of highDpi) {
    image.addRepresentation({
      scaleFactor: representation.scaleFactor,
      dataURL: `data:image/png;base64,${representation.png.toString('base64')}`
    });
  }
  if (spec.template) image.setTemplateImage(true);
  return image;
}

function refreshTray(): void {
  if (!tray) return;
  const state = desktopRuntime.status().state;
  const locale = getConfig().ui.locale === 'th' ? 'th' : 'en';
  const tr = (key: MessageKey): string => t(locale, key);
  const connected = state === 'connected';
  const offline = state === 'offline';
  // Offline keeps the running icon: the bridge is up, the internet is not.
  const running = connected || offline;
  const label = connected ? tr('status.connected') : offline ? tr('status.offline') : tr('status.notConnected');
  tray.setImage(trayIcon(running));
  tray.setToolTip(`ComGu — ${label}`);
  tray.setContextMenu(
    Menu.buildFromTemplate([
      { label, enabled: false },
      { type: 'separator' },
      { label: tr('tray.open'), click: windowActivation.request },
      {
        label: running ? tr('common.disconnect') : tr('common.connect'),
        click: () => void (running ? desktopRuntime.disconnect() : desktopRuntime.connect())
      },
      { type: 'separator' },
      {
        label: tr('tray.quit'),
        click: () => {
          quitting = true;
          app.quit();
        }
      }
    ])
  );
}

app.on('second-instance', windowActivation.request);

void app.whenReady().then(async () => {
  // This guard is intentionally before even app.getPath/init* calls. A secondary instance, or a
  // primary that was told to quit before ready, must never touch the primary's shared userData.
  if (!shouldBeginAppBootstrap(hasSingleInstanceLock, quitting)) return;
  if (!(await desktopControlStart)) {
    logWarn(`profile already owned; Desktop runtime will not start: ${desktopControlStartError?.message ?? 'unknown owner'}`);
    quitting = true;
    app.quit();
    return;
  }
  const userData = app.getPath('userData');
  // Machine identity is non-secret and must exist before any connector metadata is constructed.
  // New/upgraded installs remain on legacy connector names until the user confirms an alias.
  await initMachineProfile(userData);
  if (windowActivation.isDisabled()) return;
  // Changing package/app identity changes Electron's default userData directory. Copy only the
  // two bootstrap files that must exist before their owners initialize; never delete the legacy
  // directory and never decrypt secrets as part of this compatibility migration.
  const legacyUserData = path.join(path.dirname(userData), 'chat-on-steroids');
  if (path.resolve(legacyUserData) !== path.resolve(userData)) {
    try {
      await migrateLegacyUserData({ legacyDir: legacyUserData, destinationDir: userData });
    } catch (error) {
      logWarn(`legacy user-data migration did not complete: ${(error as Error).message}`);
    }
  }
  initConfigPath(userData);
  initSecretsPath(userData);
  initSessionStore(userData);
  initDurableStore(userData);
  await loadConfig();
  if (windowActivation.isDisabled()) return;
  await desktopRuntime.start();
  desktopControlReady = true;
  if (windowActivation.isDisabled()) return;
  // Keep Chrome's stable unpacked folder synchronized with the installed ComGu release before
  // the bridge can tell an older running service worker which app version it is talking to.
  // The extension itself verifies the on-disk manifest before reloading, so a failed copy cannot
  // turn an app/extension mismatch into a reload loop.
  if (app.isPackaged && !extensionDir()) {
    logWarn('packaged extension could not be refreshed; keeping any last-known-good copy');
  }
  // The renderer has its own explicit light/dark palette, so native chrome must follow the same
  // user choice instead of Electron's default `system` theme. On macOS this controls the window
  // frame, application menus and OS dialogs; on Linux/Windows it covers Electron-native UI.
  nativeTheme.themeSource = getConfig().ui.theme;
  const savedChatWorkspaceScopes = await readDurable<ChatWorkspaceScopesSnapshot>(CHAT_WORKSPACE_SCOPES_STATE);
  if (windowActivation.isDisabled()) return;
  restoreChatWorkspaceScopes(savedChatWorkspaceScopes);
  const savedGoalObjectives = await readDurable<GoalObjectivesSnapshot>(GOAL_OBJECTIVES_STATE);
  if (windowActivation.isDisabled()) return;
  if (getConfig().goal.enabled || (savedGoalObjectives?.objectives.length ?? 0) > 0) {
    await desktopFeatures.ensure('goal');
    loadedDesktopGoalModule()?.restoreGoalObjectives(savedGoalObjectives);
  }
  // Request ownership must exist before either side of the bridge can race in. A request id
  // that was proved yesterday remains the same workflow today even if its ChatGPT tab closed.
  await restoreRequestCorrelations();
  if (windowActivation.isDisabled()) return;
  setAgentConversationLookup((agent) => loadedDesktopAgentsModule()?.agentConversation(agent) ?? null);
  // The prime's chat is the user's own, so no extension report can name it. It is bound
  // when the recorder manages to place the prime's first call. See recordToolCall.
  setAgentBinder((agent, conversationId) => {
    loadedDesktopAgentsModule()?.bindConversation(agent, conversationId);
  });
  // Before anything can call an agent tool, and before a run is restored: the broker
  // decides whether a previous run has been abandoned partly from which ChatGPT tabs are
  // open, and without this it can only answer "I cannot see" — which it treats, on
  // purpose, as a reason to leave the existing run alone.
  // How a fresh chat actually opens. The app asks the OS to open the ChatGPT URL, which
  // launches the browser if it is closed and creates the tab if there is none — the two
  // cases the old "wait for a ChatGPT tab to poll us" delivery could never handle. Wired
  // before any restored command is delivered, so a resume queued yesterday opens as soon
  // as the bridge starts rather than waiting for the user to visit ChatGPT.
  setBrowserOpener(async (url, family) => {
    const preference = getConfig().browser.preference;
    const browser = await openInPreferredBrowser(url, { preference, primeFamily: family });
    if (browser) return;
    throw new Error(
      preference === 'prime'
        ? 'the prime browser family is not proven or no matching installed browser was found'
        : `no installed ${preference} browser was found`
    );
  });

  // Persistence is a process-lifetime dependency of the broker, not a feature-toggle
  // dependency. Multi-agent can be enabled from Settings without restarting the process;
  // keeping both sinks wired from startup guarantees the first spawn can cross its durable
  // acceptance barrier even when this launch began with multi-agent disabled.
  const retiredWorkers = await readDurable<RetiredWorkersSnapshot>(RETIRED_WORKERS_STATE);
  if (windowActivation.isDisabled()) return;
  const savedSwarm = await readDurable<SwarmSnapshot>(SWARM_STATE);
  if (windowActivation.isDisabled()) return;
  const hasAgentRecoveryState =
    (retiredWorkers?.workers.length ?? 0) > 0 ||
    Boolean(savedSwarm && (savedSwarm as { agents?: unknown[] }).agents?.length);
  if (getConfig().multiAgent.enabled || hasAgentRecoveryState) {
    await desktopFeatures.ensure('agents');
    const agents = loadedDesktopAgentsModule();
    if (agents) {
      agents.restoreRetiredWorkers(retiredWorkers);
      agents.restoreSwarm(savedSwarm);
      if (!getConfig().multiAgent.enabled) {
        agents.pauseSwarmForDisable('multi-agent mode is disabled');
        await writeDurableNow(SWARM_STATE, agents.snapshotSwarm());
        if (windowActivation.isDisabled()) return;
      }
    }
  }
  // Continuation recovery is after swarm restore because an interrupted durable rebind may
  // have to finish publishing the prime transfer that was frozen in that snapshot.
  setContinuationRecoveryHooks({
    repairPrimeTransfer: (from, to) => loadedDesktopAgentsModule()?.repairPrimeConversationAfterRecovery(from, to) ?? false
  });
  // Durable Run control state is restored before Compact & Resume can deliver anything. An
  // ambiguous Goal send therefore blocks redraft after restart instead of being mistaken for a
  // fresh turn merely because the browser process disappeared.
  await recoverDurableGoalRuns();
  if (windowActivation.isDisabled()) return;
  const savedContinuations = await readDurable<ContinuationSnapshot>(CONTINUATIONS_STATE);
  if (windowActivation.isDisabled()) return;
  await restoreContinuations(savedContinuations);
  if (windowActivation.isDisabled()) return;

  // Strict CSP for our own page. There is no remote content and no inline script.
  session.defaultSession.webRequest.onHeadersReceived((details, callback) => {
    callback({
      responseHeaders: {
        ...details.responseHeaders,
        'Content-Security-Policy': [
          "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'"
        ]
      }
    });
  });

  // Deny every permission request; the UI needs none of them.
  session.defaultSession.setPermissionRequestHandler((_wc, _permission, callback) => callback(false));

  // From here on a second launch may safely focus/recreate the window: renderer security policy
  // is installed and the renderer's fixed IPC methods already have handlers before it can load.
  if (process.platform === 'win32') {
    geminiSetup = await loadGeminiSetup(app.getPath('userData'), async (route) => {
      const root = getConfig().roots.find(item => item.name === route.selectedRoot && item.enabled !== false);
      if (!root || !window || window.isDestroyed()) return false;
      const result = await dialog.showMessageBox(window, {
        type: 'warning', buttons: ['Cancel', 'Allow Gemini'], defaultId: 0, cancelId: 0,
        message: 'Allow Gemini to use this workspace?',
        detail: root.path + '\n\nPublic HTTPS endpoint: ' + route.issuer + '\nGemini can read text, search, and apply patches only if permitted for this folder. No image viewing, terminal, or computer control. ChatGPT permissions stay unchanged.'
      });
      return result.response === 1 && getConfig().roots.some(item =>
        item.name === root.name && item.path === root.path && item.enabled !== false
      );
    });
    if (windowActivation.isDisabled()) return;
    setGeminiCandidateSetup(geminiSetup?.begin ?? null);
  }
  registerIpc(() => window);
  windowActivation.enable();
  windowActivation.request();
  // macOS `activate` can fire on first launch, so do not wire it at module load where it could
  // create a BrowserWindow before Electron is ready. Once the initial window path is established,
  // Dock activation/re-launch can safely recreate or focus it.
  registerNativeWindowActivation(app, windowActivation.request);

  tray = new Tray(trayIcon(false), ...trayGuidArgsForPlatform());
  tray.on('click', windowActivation.request);
  refreshTray();
  desktopRuntime.subscribe(refreshTray);

  logInfo('app started');
  void writePerfReadyMarker(process.env).catch((error) =>
    logError(`performance ready marker failed: ${error instanceof Error ? error.message : String(error)}`)
  );

  // Policy B: learn whether an update exists once per launch, but never make startup wait
  // for GitHub and never download or launch an installer without a later explicit user action.
  void checkForUpdatesInBackground();

  // Historical Unattributed repair may legitimately scan and rewrite a large legacy bucket.
  // It is maintenance, not a prerequisite for showing the app or accepting new exact-id
  // traffic, so never make startup/reload wait behind years of old session history.
  queueDeterministicAttributionRepair();

  // The bridge serves recording and multi-agent mode both: recording needs the
  // extension to observe the chat, and multi-agent mode needs it to open worker tabs.
  // Either switch being on starts it. ipc.ts applies the same rule on a settings save.
  if (ACTIVE_RUNTIME_PROFILE.browser && (getConfig().sessions.record || getConfig().multiAgent.enabled)) {
    void startBridge();
  }
  // Retention governs recordings already stored on disk, independent of whether recording is
  // currently enabled. The tray app can stay alive for days, so run once now and keep a coarse
  // maintenance timer rather than making expiry depend on the next process restart.
  stopSessionRetention = startSessionRetentionMaintenance({
    retainDays: () => getConfig().sessions.retainDays,
    prune: pruneSessions,
    onRemoved: (removed) => logInfo(`removed ${removed} session(s) past the retention window`),
    onError: (err) => logError(`session pruning failed: ${err.message}`)
  });

  if (getConfig().ui.autoConnect) void desktopRuntime.connect();
});

app.on('before-quit', () => {
  if (!ownsAppRuntime(hasSingleInstanceLock)) return;
  quitting = true;
  desktopControlReady = false;
  // From this point `will-quit` owns a bounded teardown. A Dock click/relaunch arriving while
  // that sequence drains must not recreate or reveal a window after the tray has disappeared.
  windowActivation.disable();
});

app.on('window-all-closed', () => {
  if (!ownsAppRuntime(hasSingleInstanceLock)) return;
  // macOS convention: closing the last window is not quitting the application. The Dock/menu
  // bar stay alive and `activate` recreates it. Windows/Linux retain the explicit close-to-tray
  // preference; Cmd+Q / app.quit bypasses this event and still enters the shutdown sequence.
  if (shouldQuitOnWindowAllClosed(process.platform, getConfig().ui.minimizeToTray)) app.quit();
});

app.on('will-quit', (event) => {
  // A secondary instance called app.quit() only to get out of the primary's way. It must be
  // allowed to exit normally: preventing that quit and flushing/stopping the primary's shared
  // stores from a process that never initialized or owns them is both a hang and data race.
  if (!ownsAppRuntime(hasSingleInstanceLock)) return;
  if (shutdownComplete) return;
  event.preventDefault();
  if (shutdownStarted) return;
  shutdownStarted = true;
  stopSessionRetention?.();
  stopSessionRetention = null;
  tray?.destroy();
  tray = null;

  void runShutdownSequence(
    [
      // Phase 1: stop both listeners from admitting work and let accepted requests drain.
      // The budget has to clear the drains it contains, or it would silently defeat them:
      // the bridge force-closes wedged localhost sockets at 15s and the MCP endpoint forces
      // its own drain at 30s. This is the outer bound on both, not a competing one.
      { name: 'admission/drain', budgetMs: 40_000, run: () => [desktopRuntime.shutdown(), shutdownBridge(), geminiSetup?.close() ?? Promise.resolve()] },
      // Phase 2: only after request handlers are done may their owned child processes go.
      {
        name: 'process cleanup',
        budgetMs: 15_000,
        run: () => [unifiedExecManager.terminateAllProcesses(), stopComputerHelper()]
      },
      // Phase 3: recorder work can enqueue both session projections and named durable state.
      { name: 'recorder flush', budgetMs: 10_000, run: () => [flushRecorder()] },
      // These are independent writers. One rejection must never skip the other flush.
      { name: 'durable flush', budgetMs: 10_000, run: () => [flushSessions(), flushDurable()] },
      // Release frontend-independent profile ownership only after every mutable writer is done.
      // Otherwise a CLI could acquire the same profile while Desktop is still flushing state.
      { name: 'profile ownership release', budgetMs: 5_000, run: () => [desktopControlServer.close()] }
    ],
    {
      info: logInfo,
      warn: logWarn,
      error: logError,
      // Not `app.quit()`. See the note on ShutdownHooks.exit: a quit raised from the
      // continuation that ends this sequence is dropped by Electron, and the app is left
      // running with nothing to click and the single-instance lock still held.
      exit: () => {
        shutdownComplete = true;
        app.exit(0);
      }
    }
  );
});

// Belt and braces: no web contents anywhere in this app may open a window or
// navigate. External links go through the vetted allowlist in ipc.ts instead.
app.on('web-contents-created', (_event, contents) => {
  contents.setWindowOpenHandler(() => ({ action: 'deny' }));
  contents.on('will-navigate', (event) => event.preventDefault());
  contents.on('will-redirect', (event) => event.preventDefault());
});
