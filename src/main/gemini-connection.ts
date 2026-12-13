import { createHash } from 'node:crypto';
import path from 'node:path';
import { createMcpHandler } from '@modelcontextprotocol/server';
import { effectiveCapabilities, getConfig } from './config.js';
import { logInfo } from './logger.js';
import { buildServer } from './mcp/tools.js';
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
}

function liveTools(): string[] {
  const caps = effectiveCapabilities(getConfig());
  return [
    ...(caps.read ? ['read'] : []),
    ...(caps.search ? ['find'] : []),
    ...(caps.read && caps.edit ? ['files_patch_v1'] : [])
  ];
}

/** Internal file tools only. No listener, route, or OAuth authority is created here. */
export async function createGeminiWorkspaceCore(selectedRoot: string) {
  const ceiling = effectiveCapabilities(getConfig());
  const workspaceGrant = await approveWorkspace({
    selection: selectedRoot,
    getState: () => ({ roots: getConfig().roots, allowedTools: liveTools() })
  });
  const pinnedRoot = workspaceGrant.root as { name: string; path: string };
  const cap = (key: keyof typeof ceiling) => ceiling[key] && effectiveCapabilities(getConfig())[key];
  // A second startMcpServer() used to reset ChatGPT's live connection state and
  // share its exposure snapshot. Keep the authenticated, scoped MCP leg in-process.
  const core = createMcpHandler(() => buildServer({
    roots: [pinnedRoot], workspaceGrant, runtimeProfile: 'cli',
    caps: {
      browse: false, search: cap('search'), read: cap('read'), metadata: false,
      create: false, edit: cap('read') && cap('edit'), move: false, deleteFile: false,
      command: false, screen: false, control: false, clipboardRead: false, clipboardWrite: false
    },
    readOnly: getConfig().readOnly, sessionTools: false, agentTools: false
  }, 'core'));
  const workspaceCore = createLocalSession({ localHandler: core });
  return {
    workspaceCore, workspaceGrant,
    async close() {
      workspaceGrant.invalidate();
      await core.close();
    }
  };
}

// Local main-process entry point only. Selection must come from explicit local UI
// approval. File tools get a single pinned workspace.
export async function startGeminiConnection(options: Options) {
  if (process.platform !== 'win32' || !Number.isInteger(options.port) ||
      options.port < 1 || options.port > 65535 || !path.isAbsolute(options.profileDirectory)) {
    throw new Error('Invalid Gemini connection configuration');
  }
  const issuer = new URL(options.issuer);
  if (issuer.protocol !== 'https:' || issuer.origin !== options.issuer) {
    throw new Error('Gemini requires a separate HTTPS origin');
  }
  const workspace = await createGeminiWorkspaceCore(options.selectedRoot);
  const { workspaceGrant, workspaceCore } = workspace;
  try {
    const candidate = await startDesktopCandidate({
      issuer: options.issuer,
      // Pairing belongs to this exact workspace and issuer, not another HTTPS route.
      db: path.join(options.profileDirectory, 'gemini-' + createHash('sha256')
        .update(JSON.stringify([options.issuer, workspaceGrant.storageKey])).digest('hex') + '.json'),
      workspaceLabel: workspaceGrant.root.name,
      listenPort: options.port,
      onWorkspaceActivity: (message: string) => logInfo('Gemini ' + message),
      workspaceCore, workspaceGrant
    });
    let closing: Promise<void> | undefined;
    return {
      begin: candidate.begin,
      revoke: candidate.revoke,
      close() {
        return closing ??= (async () => {
          workspaceGrant.invalidate();
          try { await candidate.close(); }
          finally { await workspace.close(); }
        })();
      }
    };
  } catch (error) {
    await workspace.close();
    throw error;
  }
}
