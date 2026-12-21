import { createHash } from 'node:crypto';
import { lstat } from 'node:fs/promises';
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
import { windowsDesktopDriver } from './desktop/windows.js';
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
  assertStillEnabled(name: string): void;
  invalidate(): void;
};

function liveTools(edit: boolean): string[] {
  const caps = effectiveCapabilities(getConfig());
  return [
    ...(caps.read ? ['read'] : []),
    ...(caps.search ? ['find'] : []),
    ...(edit && caps.read && caps.edit ? ['files_patch_v1'] : [])
  ];
}

const denied = () => new Error('Gemini workspace or tool is not approved');

function scope(selectedRoot: string) {
  return geminiRoots(getConfig().roots, selectedRoot).map(root => ({
    name: root.name, path: root.path, mode: root.gemini, grantId: root.geminiGrantId, editId: root.geminiEditId
  }));
}

/** One trusted local approval, one immutable grant per exact folder, never a common ancestor. */
async function pinScope(selectedRoot: string) {
  const profile = mcpCredentialDirectory();
  const initial = scope(selectedRoot);
  if (!initial.length) throw denied();
  const unchanged = () => profile === mcpCredentialDirectory() &&
    JSON.stringify(scope(selectedRoot)) === JSON.stringify(initial);
  const pins = await Promise.all(initial.map(async original => {
    const { name, path: configured } = original;
    const grant: Grant = await approveWorkspace({
      selection: name,
      getState() {
        const matches = getConfig().roots.filter(root => root.name === name);
        const live = matches[0];
        if (!live || matches.length !== 1 || profile !== mcpCredentialDirectory() ||
            live.path !== configured || geminiMode(live, selectedRoot) === 'off' ||
            (original.mode === undefined) !== (live.gemini === undefined) ||
            original.grantId !== live.geminiGrantId) throw denied();
        // The approval ceiling and current edit generation must both permit a patch.
        // An off/on ABA change cannot revive authority between two cached calls.
        const edit = geminiMode(live, selectedRoot) === 'edit' && live.geminiEditId === original.editId;
        return { roots: [{ name, path: configured }], allowedTools: liveTools(edit) };
      }
    });
    return grant;
  }));
  // Recheck after every directory identity has resolved. A partially approved set
  // must not become a listener even if the other directories remain valid.
  if (!unchanged() || pins.some((grant, i) => pins.some((other, j) =>
    i !== j && isContained(grant.root.path, other.root.path)))) throw denied();
  // Preserve the existing database key only for the unchanged legacy selection.
  const storageKey = pins.length === 1 && initial[0]!.mode === undefined ? pins[0]!.storageKey :
    createHash('sha256').update(JSON.stringify(pins.map((pin, i) =>
      [pin.storageKey, initial[i]!.mode, initial[i]!.grantId, initial[i]!.editId]))).digest('hex');
  function invalidateChangedLegacyRoots() {
    const current = scope(selectedRoot);
    for (const [i, original] of initial.entries()) {
      if (original.mode === undefined && (profile !== mcpCredentialDirectory() ||
          !current.some(root => root.name === original.name && root.path === original.path && root.mode === undefined))) {
        pins[i]!.invalidate();
      }
    }
  }
  return { pins, storageKey, unchanged, invalidateChangedLegacyRoots };
}

function scopedCore(workspaceGrant: Grant) {
  const ceiling = effectiveCapabilities(getConfig());
  const cap = (key: keyof typeof ceiling) => ceiling[key] && effectiveCapabilities(getConfig())[key];
  // Never pass the set of roots into a single Core. A call can resolve paths,
  // globs and workspace-relative edits inside its own pinned grant only.
  const core = createMcpHandler(() => buildServer({
    roots: [workspaceGrant.root], workspaceGrant, runtimeProfile: 'cli',
    caps: {
      browse: false, search: cap('search'), read: cap('read'), metadata: false,
      create: false, edit: cap('read') && cap('edit'), move: false, deleteFile: false,
      command: false, screen: false, control: false, clipboardRead: false, clipboardWrite: false
    },
    readOnly: getConfig().readOnly, sessionTools: false, agentTools: false
  }, 'core'));
  return { session: createLocalSession({ localHandler: core }), close: () => core.close() };
}

type Tool = { name: string; inputSchema: { properties: Record<string, unknown>; required?: string[] } };

/** Internal file tools only. No listener, route, or OAuth authority is created here. */
export async function createGeminiWorkspaceCore(selectedRoot: string) {
  const { pins, storageKey, unchanged, invalidateChangedLegacyRoots } = await pinScope(selectedRoot);
  const primary = pins[0]!;
  const multi = pins.length > 1;
  const grants = new Map(pins.map(pin => [pin.root.name, pin]));
  const cores = new Map<Grant, ReturnType<typeof scopedCore>>();
  const session = (pin: Grant) => {
    if (!cores.has(pin)) cores.set(pin, scopedCore(pin));
    return cores.get(pin)!.session;
  };
  function choose(workspace: unknown) {
    if (workspace === undefined && !multi) return primary;
    return typeof workspace === 'string' ? grants.get(workspace) : undefined;
  }
  async function permissions() {
    return Promise.all(pins.map(async pin => ({ name: pin.root.name, tools: await pin.allowedTools() })));
  }
  const levels = (await permissions()).map(({ name, tools }) => name + ': ' + tools.join(', ')).join('; ');
  if (!unchanged()) throw denied();
  const workspaceGrant = {
    ...primary, storageKey, levels,
    root: multi ? { name: Array.from(grants.keys()).join(', '), path: '' } : primary.root,
    async allowedTools() {
      return [...new Set((await permissions()).flatMap(item => item.tools))];
    },
    async requireTool(name: string, workspace?: unknown) {
      const pin = choose(workspace);
      if (!pin) throw denied();
      return pin.requireTool(name);
    },
    invalidate() { for (const pin of pins) pin.invalidate(); }
  };
  const workspaceCore = {
    async listTools() {
      const allowed = await permissions();
      if (!allowed.some(item => item.tools.length)) return [];
      // Only the tool schemas are common; never forward a call to a default root
      // when a multi-folder client omitted its selector, even after revocation.
      const schemas: Tool[] = await session(primary).listTools();
      return schemas.flatMap(tool => {
        const names = allowed.filter(item => item.tools.includes(tool.name)).map(item => item.name);
        if (!names.length) return [];
        if (!multi) return [tool];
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
  return {
    workspaceCore, workspaceGrant, unchanged, invalidateChangedLegacyRoots,
    workspaceNames: [...grants.keys()],
    async requireExtensionWorkspace(name: string | undefined) {
      const pin=choose(name);
      if(!pin||!unchanged())throw denied();
      return pin.requireTool('files_patch_v1');
    },
    async close() {
      workspaceGrant.invalidate();
      await Promise.all([...cores.values()].map(core => core.close()));
    }
  };
}

export function geminiPairingPath(profileDirectory: string, issuer: string, storageKey: string) {
  return path.join(profileDirectory, 'gemini-' + createHash('sha256')
    .update(JSON.stringify([issuer, storageKey])).digest('hex') + '.json');
}

/** Revoke a dormant pair only in this profile and exact current workspace set. */
export async function revokeStoredGeminiPairing(options: Omit<Options, 'port'>) {
  if (options.profileDirectory !== mcpCredentialDirectory()) throw denied();
  const { storageKey, unchanged, pins } = await pinScope(options.selectedRoot);
  try {
    const issuer = options.issuer;
    const db = geminiPairingPath(options.profileDirectory, issuer, storageKey);
    const stat = await lstat(db).catch(error => {
      if (error.code !== 'ENOENT') throw denied();
    });
    if (!stat) return;
    if (!stat.isFile() || stat.nlink !== 1) throw denied();
    const pairing = await createPairing({ db, issuer, acceptRedirect: () => false });
    // canResume reads and validates the issuer and pairing format, without arming.
    await pairing.canResume();
    if (!unchanged()) throw denied();
    await pairing.revoke();
  } finally { pins.forEach(pin => pin.invalidate()); }
}

// Local main-process entry point only. Selection must come from explicit local UI
// approval. Every file call gets exactly one pinned workspace.
export async function startGeminiConnection(options: Options) {
  if (process.platform !== 'win32' || !Number.isInteger(options.port) ||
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
  const db = geminiPairingPath(options.profileDirectory, options.issuer, workspaceGrant.storageKey);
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
    driver: windowsDesktopDriver,
    workspaceNames: workspace.workspaceNames,
    workspaceKey: workspaceGrant.storageKey,
    workspace: workspace.requireExtensionWorkspace,
    capability(name) {
      const caps = effectiveCapabilities(getConfig());
      return name === 'job' ? caps.command : name === 'observe' ? caps.screen : caps.screen && caps.control;
    },
    journal: db + '.jobs.sqlite',
    writable: () => scopeStillActive() && activeExtensions && !getConfig().readOnly,
    principalCurrent: principal => currentPrincipal?.(principal) === true,
    runner: runGeminiProjectTask,
    async confirm(request, signal) {
      const { dialog } = await import('electron');
      const desktop=request.kind==='desktop';
      const answer=await dialog.showMessageBox({
        type:'warning', title:'ComGu • Gemini', buttons:['Deny', desktop?'Allow for 5 minutes':'Allow this task'], defaultId:0,cancelId:0,
        message:desktop?'Allow Gemini to see and control this window for five minutes?':'Allow Gemini to run a sandboxed project task?',
        detail:request.kind==='desktop'
          ? `${request.title} (${request.process})\nGemini receives the image and can interact with visible controls in this window. Close or remove sensitive content inside the selected window before approving. A cover or overlay does not hide content from direct capture.`
          : `${request.root}: ${request.task}\nThis runs the project’s existing script only inside the approved Windows sandbox.`,
        ...(signal ? {signal} : {})
      });
      return answer.response===1;
    }
  });
  const stopWatching = onConfigCommitted(() => {
    // A root invalidation is irreversible for this listener, including legacy
    // profiles with no persisted grant ID. Observe the commit even if the
    // remote client made no call between disable and restore.
    workspace.invalidateChangedLegacyRoots();
    if (!scopeStillActive() || getConfig().readOnly) {
      activeExtensions = false;
      void extensions.close().catch(() => undefined);
    }
  });
  try {
    const candidate = await startDesktopCandidate({
      issuer: options.issuer,
      // Pairing belongs to this exact workspace and issuer, not another HTTPS route.
      db,
      workspaceLabel: workspaceGrant.root.name,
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
        status?: () => Promise<{ paired: boolean; readSucceeded: boolean }>;
        proveZrok?: (stillCurrent: () => Promise<boolean>) => Promise<void>;
        canResume?: () => Promise<boolean>;
      }),
      async begin() {
        if (!scopeStillActive()) throw new Error('GEMINI_CANDIDATE_NOT_READY');
        const result = await candidate.begin();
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
