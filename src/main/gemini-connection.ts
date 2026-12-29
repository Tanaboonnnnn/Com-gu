import { createHash } from 'node:crypto';
import { lstat, readdir, rename } from 'node:fs/promises';
import path from 'node:path';
import { createMcpHandler } from '@modelcontextprotocol/server';
import { effectiveCapabilities, getConfig, mcpCredentialDirectory, onConfigCommitted } from './config.js';
import { geminiMode, geminiRoots } from '../shared/gemini-roots.js';
import { isPathIssuer } from './gemini-route.js';
import { isZrokIssuer, ZROK_COMGU_PORT } from './gemini-zrok-route.js';
import { verifyZrokProof } from './gemini-zrok-proof.js';
import type { Root } from '../shared/types.js';
import { isContained } from './sandbox.js';
import { fail } from './mcp/kernel.js';
// @ts-expect-error Standalone JavaScript runtime shared with the loopback fixture.
import { createPairing } from '../../extras/gemini-preview/pairing.mjs';
import { logInfo } from './logger.js';
import { buildServer } from './mcp/tools.js';
import { createGeminiUnifiedTools } from './gemini-unified-tools.js';
import { DesktopError, type DesktopCapabilities, type DesktopDriver } from './desktop/driver.js';
import { geminiSupported } from './platform.js';
import { runGeminiProjectTask } from './gemini-project-runner.js';
// @ts-expect-error Standalone JavaScript runtime shared with the loopback fixture.
import { approveWorkspace } from '../../extras/gemini-preview/workspace-grant.mjs';
// @ts-expect-error Standalone JavaScript runtime shared with the loopback fixture.
import { createLocalSession } from '../../extras/gemini-preview/local-session.mjs';
// @ts-expect-error Standalone JavaScript runtime shared with the loopback fixture.
import { startDesktopCandidate } from '../../extras/gemini-preview/desktop-runtime.mjs';

interface Options {
  selectedRoot: string;
  issuer: string;
  profileDirectory: string;
  port: number;
  provider?: 'zrok';
  stillAllowed?: () => boolean;
}

type Grant = {
  root: { name: string; path: string };
  configuredPath: string;
  storageKey: string;
  allowedTools(): Promise<string[]>;
  requireTool(name: string): Promise<Root>;
  requireWorkspace(): Promise<Root>;
  assertStillEnabled(name: string): void;
  invalidate(): void;
};

function liveTools(): string[] {
  const caps = effectiveCapabilities(getConfig());
  return [
    ...(caps.read || caps.browse || caps.metadata ? ['read'] : []),
    ...(caps.read ? ['view_image'] : []),
    ...(!caps.command && caps.search ? ['find'] : []),
    ...(caps.create || caps.edit || caps.move || caps.deleteFile ? ['apply_patch'] : []),
    ...(caps.read && caps.edit ? ['files_patch_v1'] : []),
    ...(caps.command ? ['exec_command', 'write_stdin'] : [])
  ];
}

const denied = () => new Error('Gemini workspace or tool is not approved');

function scope(selectedRoot: string) {
  return geminiRoots(getConfig().roots, selectedRoot).map(root => ({
    name: root.name, path: root.path, mode: root.gemini, grantId: root.geminiGrantId, editId: root.geminiEditId
  }));
}

type ScopeEntry = ReturnType<typeof scope>[number];
type Pin = { grant: Grant; entry: ScopeEntry };

const pinIdentity = (entry: ScopeEntry) =>
  JSON.stringify([entry.name, entry.path, entry.mode, entry.grantId, entry.editId]);

/** The exact-set key older builds used for the pairing database filename. */
function legacyStorageKey(pins: readonly Pin[], entries: readonly ScopeEntry[]) {
  return pins.length === 1 && entries[0]!.mode === undefined ? pins[0]!.grant.storageKey :
    createHash('sha256').update(JSON.stringify(pins.map((pin, i) =>
      [pin.grant.storageKey, entries[i]!.mode, entries[i]!.grantId, entries[i]!.editId]))).digest('hex');
}

/** One trusted local approval, one immutable grant per exact folder, never a common ancestor. */
async function pinScope(selectedRoot: string, existing: readonly Pin[] = []) {
  const profile = mcpCredentialDirectory();
  const initial = scope(selectedRoot);
  if (!initial.length) throw denied();
  const primary = initial[0]!;
  // Adding or removing another Gemini folder refreshes the served set; only the
  // primary folder (the route's own selection) can invalidate this listener.
  const unchanged = () => profile === mcpCredentialDirectory() &&
    JSON.stringify(scope(selectedRoot)[0] ?? null) === JSON.stringify(primary);
  const pins: Pin[] = await Promise.all(initial.map(async original => {
    const { name, path: configured } = original;
    const identity = pinIdentity(original);
    const reused = existing.find(pin => pinIdentity(pin.entry) === identity);
    if (reused) return reused;
    const grant: Grant = await approveWorkspace({
      selection: name,
      getState() {
        const matches = getConfig().roots.filter(root => root.name === name);
        const live = matches[0];
        if (!live || matches.length !== 1 || profile !== mcpCredentialDirectory() ||
            live.path !== configured || geminiMode(live, selectedRoot) === 'off' ||
            original.grantId !== live.geminiGrantId || original.editId !== live.geminiEditId) throw denied();
        // One unified Gemini tool list for every enabled Gemini folder. An off/on
        // ABA change invalidates the grant generation and cannot revive authority.
        return { roots: [{ name, path: configured }], allowedTools: liveTools() };
      }
    });
    return { grant, entry: original };
  }));
  // Recheck after every directory identity has resolved. A partially approved set
  // must not become a listener even if the other directories remain valid.
  if (!unchanged() || pins.some((a, i) => pins.some((b, j) =>
    i !== j && isContained(a.grant.root.path, b.grant.root.path)))) throw denied();
  // The pairing belongs to the primary folder and issuer, so adding or removing
  // another Gemini folder keeps the same OAuth client and tokens.
  const storageKey = pins[0]!.grant.storageKey;
  // Older builds bound the pairing file to the exact folder set (or to the
  // primary folder's grant generation). Keep those keys only to migrate.
  const legacyStorageKeys = [...new Set([
    legacyStorageKey(pins, initial), legacyStorageKey([pins[0]!], [initial[0]!])
  ])].filter(key => key !== storageKey);
  return { pins, entries: initial, storageKey, legacyStorageKeys, unchanged };
}

function scopedCore(workspaceGrant: Grant) {
  const ceiling = effectiveCapabilities(getConfig());
  const cap = (key: keyof typeof ceiling) => ceiling[key] && effectiveCapabilities(getConfig())[key];
  // Never pass the set of roots into a single Core. A call can resolve paths,
  // globs and workspace-relative edits inside its own pinned grant only.
  const core = createMcpHandler(() => buildServer({
    roots: [workspaceGrant.root], workspaceGrant, runtimeProfile: 'cli',
    terminalGrant: createHash('sha256').update(JSON.stringify(['gemini-terminal', workspaceGrant.storageKey])).digest('hex'),
    caps: {
      browse: cap('browse'), search: cap('search'), read: cap('read'), metadata: cap('metadata'),
      create: cap('create'), edit: cap('edit'), move: cap('move'), deleteFile: cap('deleteFile'),
      command: cap('command'), screen: false, control: false, clipboardRead: false, clipboardWrite: false
    },
    readOnly: getConfig().readOnly, sessionTools: false, agentTools: false
  }, 'core'));
  return { session: createLocalSession({ localHandler: core }), close: () => core.close() };
}

type Tool = { name: string; inputSchema: { properties: Record<string, unknown>; required?: string[] } };

/** Internal file tools only. No listener, route, or OAuth authority is created here. */
export async function createGeminiWorkspaceCore(selectedRoot: string) {
  const profile = mcpCredentialDirectory();
  let state = await pinScope(selectedRoot);
  let closed = false;
  const originalPrimary = JSON.stringify(state.entries[0]);
  const unchanged = () => profile === mcpCredentialDirectory() &&
    JSON.stringify(scope(selectedRoot)[0] ?? null) === originalPrimary;
  const cores = new Map<Grant, ReturnType<typeof scopedCore>>();
  const session = (pin: Grant) => {
    if (!cores.has(pin)) cores.set(pin, scopedCore(pin));
    return cores.get(pin)!.session;
  };
  const primary = () => state.pins[0]!.grant;
  const multi = () => state.pins.length > 1;
  const grants = () => new Map(state.pins.map(pin => [pin.grant.root.name, pin.grant]));
  function choose(workspace: unknown) {
    if (workspace === undefined && !multi()) return primary();
    return typeof workspace === 'string' ? grants().get(workspace) : undefined;
  }
  const permissionsOf = (pins: readonly Pin[]) =>
    Promise.all(pins.map(async pin => ({ name: pin.grant.root.name, tools: await pin.grant.allowedTools() })));
  const permissions = () => permissionsOf(state.pins);
  const levelsOf = async (pins: readonly Pin[]) =>
    (await permissionsOf(pins)).map(({ name, tools }) => name + ': ' + tools.join(', ')).join('; ');
  let levels = await levelsOf(state.pins);
  if (!unchanged()) throw denied();
  const workspaceGrant = {
    get root() {
      return multi() ? { name: state.pins.map(pin => pin.grant.root.name).join(', '), path: '' } : primary().root;
    },
    get configuredPath() { return primary().configuredPath; },
    get storageKey() { return state.storageKey; },
    get levels() { return levels; },
    async allowedTools() {
      return [...new Set((await permissions()).flatMap(item => item.tools))];
    },
    async requireTool(name: string, workspace?: unknown) {
      const pin = choose(workspace);
      if (!pin) throw denied();
      return pin.requireTool(name);
    },
    async requireWorkspace() { return primary().requireWorkspace(); },
    assertStillEnabled(name: string) { primary().assertStillEnabled(name); },
    invalidate() { for (const pin of state.pins) pin.grant.invalidate(); }
  };
  const workspaceCore = {
    async listTools() {
      const allowed = await permissions();
      if (!allowed.some(item => item.tools.length)) return [];
      // Only the tool schemas are common; never forward a call to a default root
      // when a multi-folder client omitted its selector, even after revocation.
      const schemas: Tool[] = await session(primary()).listTools();
      return schemas.flatMap(tool => {
        const names = allowed.filter(item => item.tools.includes(tool.name)).map(item => item.name);
        if (!names.length) return [];
        if (!multi()) return [tool];
        const schema = tool.inputSchema;
        return [{ ...tool, inputSchema: {
          ...schema, required: [...(schema.required ?? []), 'workspace'],
          properties: { ...schema.properties, workspace: {
            type: 'string', enum: names, description: 'Choose one approved folder name. All paths in this call refer to this folder only.'
          } }
        } }];
      });
    },
    async callTool(name: string, args: object) {
      const { workspace, ...input } = args as { workspace?: unknown };
      const pin = choose(workspace);
      if (!pin) return fail('WORKSPACE_REQUIRED: choose one enabled folder from the workspace field in tools/list.');
      try { await pin.requireTool(name); }
      catch { return fail('TOOL_DISABLED: workspace or permission is no longer available.'); }
      return session(pin).callTool(name, input);
    }
  };
  async function runRefresh() {
    if (closed) return;
    for (let attempt = 0; attempt < 8; attempt++) {
      const previous = state;
      const before = JSON.stringify(scope(selectedRoot));
      if (before === '[]') {
        for (const pin of previous.pins) pin.grant.invalidate();
        throw denied();
      }
      let next: Awaited<ReturnType<typeof pinScope>>;
      try {
        next = await pinScope(selectedRoot, previous.pins);
      } catch (error) {
        if (JSON.stringify(scope(selectedRoot)) !== before) continue;
        for (const pin of previous.pins) pin.grant.invalidate();
        throw error;
      }
      const fresh = next.pins.filter(pin => !previous.pins.includes(pin));
      if (closed || JSON.stringify(next.entries[0] ?? null) !== originalPrimary) {
        for (const pin of [...previous.pins, ...fresh]) pin.grant.invalidate();
        if (closed) return;
        throw denied();
      }
      if (JSON.stringify(scope(selectedRoot)) !== JSON.stringify(next.entries)) {
        for (const pin of fresh) pin.grant.invalidate();
        continue;
      }
      for (const pin of previous.pins) {
        if (!next.pins.includes(pin)) pin.grant.invalidate();
      }
      for (const [pin, core] of cores) {
        if (!next.pins.some(item => item.grant === pin)) {
          cores.delete(pin);
          void core.close().catch(() => undefined);
        }
      }
      levels = await levelsOf(next.pins);
      state = next;
      return;
    }
    for (const pin of state.pins) pin.grant.invalidate();
    throw denied();
  }
  let queue: Promise<void> = Promise.resolve();
  function refresh(): Promise<void> {
    const run = queue.then(runRefresh);
    queue = run.catch(() => undefined);
    return run;
  }
  return {
    workspaceCore, workspaceGrant, unchanged, refresh,
    get workspaceNames() { return state.pins.map(pin => pin.grant.root.name); },
    get legacyStorageKeys() { return state.legacyStorageKeys; },
    async requireExtensionWorkspace(name: string | undefined) {
      const pin=choose(name);
      if(!pin||!unchanged())throw denied();
      return pin.requireWorkspace();
    },
    async close() {
      closed = true;
      workspaceGrant.invalidate();
      await Promise.all([...cores.values()].map(core => core.close()));
    }
  };
}

export function geminiPairingPath(profileDirectory: string, issuer: string, storageKey: string) {
  return path.join(profileDirectory, 'gemini-' + createHash('sha256')
    .update(JSON.stringify([issuer, storageKey])).digest('hex') + '.json');
}

async function existingPairingFile(file: string) {
  const stat = await lstat(file).catch(error => {
    if (error.code === 'ENOENT') return undefined;
    throw denied();
  });
  if (!stat) return undefined;
  if (!stat.isFile() || stat.nlink !== 1) throw denied();
  return file;
}

/** Older builds left one pairing file per folder set. The newest resumable one is the last pair. */
async function pairingCandidates(profileDirectory: string, issuer: string) {
  const names = await readdir(profileDirectory).catch(() => [] as string[]);
  const found: { file: string; mtime: number }[] = [];
  for (const name of names) {
    if (!/^gemini-[0-9a-f]{64}\.json$/.test(name)) continue;
    const file = path.join(profileDirectory, name);
    const stat = await lstat(file).catch(() => undefined);
    if (!stat?.isFile() || stat.nlink !== 1) continue;
    const pairing = await createPairing({ db: file, issuer, acceptRedirect: () => false });
    if (await pairing.canResume().catch(() => false)) found.push({ file, mtime: stat.mtimeMs });
  }
  return found.sort((a, b) => b.mtime - a.mtime).map(item => item.file);
}

/** Find the pairing for this primary folder, including legacy exact-set files. */
async function storedGeminiPairingPath(profileDirectory: string, issuer: string, storageKey: string, legacyStorageKeys: readonly string[]) {
  const db = geminiPairingPath(profileDirectory, issuer, storageKey);
  if (await existingPairingFile(db)) return db;
  for (const legacyKey of legacyStorageKeys) {
    const legacy = await existingPairingFile(geminiPairingPath(profileDirectory, issuer, legacyKey));
    if (legacy) return legacy;
  }
  return (await pairingCandidates(profileDirectory, issuer))[0];
}

/** Resolve the pairing database, migrating a legacy exact-set file to the primary folder. */
export async function geminiPairingDb(profileDirectory: string, issuer: string, storageKey: string, legacyStorageKeys: readonly string[] = []) {
  const db = geminiPairingPath(profileDirectory, issuer, storageKey);
  if (await lstat(db).catch(() => undefined)) return db;
  const legacy = await storedGeminiPairingPath(profileDirectory, issuer, storageKey, legacyStorageKeys);
  if (!legacy) return db;
  await rename(legacy, db).catch(() => undefined);
  return db;
}

/** Revoke a dormant pair only in this profile and primary folder. */
export async function revokeStoredGeminiPairing(options: Omit<Options, 'port'>) {
  if (options.profileDirectory !== mcpCredentialDirectory()) throw denied();
  const { storageKey, legacyStorageKeys, unchanged, pins } = await pinScope(options.selectedRoot);
  try {
    const issuer = options.issuer;
    const db = await storedGeminiPairingPath(options.profileDirectory, issuer, storageKey, legacyStorageKeys);
    if (!db) return;
    const pairing = await createPairing({ db, issuer, acceptRedirect: () => false });
    // canResume reads and validates the issuer and pairing format, without arming.
    await pairing.canResume();
    if (!unchanged()) throw denied();
    await pairing.revoke();
  } finally { pins.forEach(pin => pin.grant.invalidate()); }
}

function unavailableDesktopDriver(reason: string): DesktopDriver {
  const capabilities = async (): Promise<DesktopCapabilities> => ({
    available: false, capture: false, pointer: false, keyboard: false,
    clipboardRead: false, clipboardWrite: false, windows: false, uiElements: false, focus: false, reason
  });
  return {
    capabilities,
    observe: (async () => { throw new DesktopError(reason); }) as DesktopDriver['observe'],
    act: async () => { throw new DesktopError(reason); },
    dispose: async () => undefined
  };
}

let linuxDesktopDriver: Promise<DesktopDriver> | undefined;

async function geminiDesktopDriver(): Promise<DesktopDriver> {
  if (process.platform === 'win32') {
    const { windowsDesktopDriver } = await import('./desktop/windows.js');
    return windowsDesktopDriver();
  }
  if (process.platform === 'linux') {
    linuxDesktopDriver ??= (async () => {
      const { probeLinuxDesktop } = await import('./desktop/linux/index.js');
      const probe = await probeLinuxDesktop();
      return probe.driver ?? unavailableDesktopDriver(probe.reason);
    })();
    return linuxDesktopDriver;
  }
  return unavailableDesktopDriver('Desktop control is unavailable on this platform.');
}

// Local main-process entry point only. Selection must come from explicit local UI
// approval. Every file call gets exactly one pinned workspace.
export async function startGeminiConnection(options: Options) {
  if (!geminiSupported() || !Number.isInteger(options.port) ||
      options.port < 1 || options.port > 65535 || !path.isAbsolute(options.profileDirectory) ||
      options.profileDirectory !== mcpCredentialDirectory()) {
    throw new Error('Invalid Gemini connection configuration');
  }
  const issuer = new URL(options.issuer);
  const zrok = options.provider === 'zrok';
  if (issuer.protocol !== 'https:' || (issuer.origin !== options.issuer && !isPathIssuer(options.issuer)) ||
      isZrokIssuer(options.issuer) !== zrok || (zrok && options.port !== ZROK_COMGU_PORT)) {
    throw new Error('Gemini requires a valid HTTPS issuer');
  }
  const workspace = await createGeminiWorkspaceCore(options.selectedRoot);
  const { workspaceGrant, workspaceCore } = workspace;
  const db = await geminiPairingDb(options.profileDirectory, options.issuer,
    workspaceGrant.storageKey, workspace.legacyStorageKeys);
  const workspaceKey = workspaceGrant.storageKey;
  let currentPrincipal: ((principal: string) => boolean) | undefined;
  const startedReadOnly = getConfig().readOnly;
  let activeScope = true;
  let activeExtensions = !startedReadOnly;
  function scopeStillActive() {
    if (activeScope && !workspace.unchanged()) {
      activeScope = false;
    }
    return activeScope;
  }
  const extensions = createGeminiUnifiedTools({
    driver: geminiDesktopDriver,
    workspaceNames: () => workspace.workspaceNames,
    workspaceKey,
    workspace: workspace.requireExtensionWorkspace,
    caps: () => effectiveCapabilities(getConfig()),
    privacyScreenshots: () => getConfig().ui.privacyScreenshots,
    journal: db + '.jobs.sqlite',
    writable: () => scopeStillActive() && activeExtensions && !getConfig().readOnly,
    principalCurrent: principal => currentPrincipal?.(principal) === true,
    runner: runGeminiProjectTask,
    async confirm(request, signal) {
      const { dialog } = await import('electron');
      const answer=await dialog.showMessageBox({
        type:'warning', title:'ComGu • Gemini', buttons:['Deny','Allow this task'], defaultId:0,cancelId:0,
        message:'Allow Gemini to run a project task?',
        detail:`${request.root}: ${request.task}\nThis runs the project’s existing script only inside the approved ${process.platform === 'win32' ? 'Windows sandbox' : 'project folder'}.`,
        ...(signal ? {signal} : {})
      });
      return answer.response===1;
    }
  });
  const stopWatching = onConfigCommitted(() => {
    // The primary folder owns this listener: disabling it is irreversible, even
    // if no remote call happened between disable and restore. Other Gemini
    // folders can be added or removed while it runs, so refresh the served set.
    if (!scopeStillActive() || getConfig().readOnly) {
      workspaceGrant.invalidate();
      activeExtensions = false;
      void extensions.close().catch(() => undefined);
      return;
    }
    void workspace.refresh().catch(() => {
      workspaceGrant.invalidate();
      activeScope = false;
      activeExtensions = false;
      void extensions.close().catch(() => undefined);
    });
  });
  try {
    const candidate = await startDesktopCandidate({
      issuer: options.issuer,
      // Pairing belongs to this primary folder and issuer, not another HTTPS route.
      db,
      workspaceLabel: () => workspaceGrant.root.name,
      listenPort: options.port,
      onWorkspaceActivity: (message: string) => logInfo('Gemini ' + message),
      workspaceCore, workspaceGrant, extendedTools: extensions,
      ...(zrok && { provider: 'zrok', verifyZrok: verifyZrokProof,
        stillAllowed: () => scopeStillActive() && options.stillAllowed?.() === true })
    });
    currentPrincipal = candidate.isCurrentPrincipal;
    let closing: Promise<void> | undefined;
    return {
      ...({ status: candidate.status, proveZrok: candidate.proveZrok,
        canResume: zrok ? async () => {
          if (!scopeStillActive()) return false;
          const file = await lstat(db).catch(() => undefined);
          return !!file && file.isFile() && file.nlink === 1 &&
            scopeStillActive() && await candidate.canResume() && scopeStillActive();
        } : undefined
      } as {
        status?: () => Promise<{ paired: boolean; readSucceeded: boolean; accounts?: { paired: number; pending: number; limit: number } }>;
        proveZrok?: (stillCurrent: () => Promise<boolean>) => Promise<void>;
        canResume?: () => Promise<boolean>;
      }),
      async begin(options?: { add?: boolean }) {
        if (!scopeStillActive()) throw new Error('GEMINI_CANDIDATE_NOT_READY');
        const result = await candidate.begin(options);
        if (!scopeStillActive()) throw new Error('GEMINI_CANDIDATE_NOT_READY');
        return result;
      },
      revoke: candidate.revoke,
      close() {
        return closing ??= (async () => {
          stopWatching();
          workspaceGrant.invalidate();
          const stoppingExtensions=extensions.close();
          try { await candidate.close(); }
          finally { await Promise.all([stoppingExtensions,workspace.close()]); }
        })();
      }
    };
  } catch (error) {
    stopWatching();
    await Promise.all([extensions.close(),workspace.close()]);
    throw error;
  }
}
