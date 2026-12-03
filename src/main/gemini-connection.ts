import { createHash } from 'node:crypto';
import path from 'node:path';
import { effectiveCapabilities, getConfig } from './config.js';
import { startMcpServer } from './mcp/server.js';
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
    ...(caps.create || caps.edit || caps.move || caps.deleteFile ? ['apply_patch'] : [])
  ];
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
  const ceiling = effectiveCapabilities(getConfig());
  const workspaceGrant = await approveWorkspace({
    selection: options.selectedRoot,
    getState: () => ({ roots: getConfig().roots, allowedTools: liveTools() })
  });
  const pinnedRoot = workspaceGrant.root as { name: string; path: string };
  const cap = (key: keyof typeof ceiling) => ceiling[key] && effectiveCapabilities(getConfig())[key];
  const core = await startMcpServer(() => ({
    roots: [pinnedRoot],
    caps: {
      browse: false, search: cap('search'), read: cap('read'), metadata: false,
      create: cap('create'), edit: cap('edit'), move: cap('move'), deleteFile: cap('deleteFile'),
      command: false, screen: false, control: false, clipboardRead: false, clipboardWrite: false
    },
    readOnly: getConfig().readOnly, sessionTools: false, agentTools: false
  }), undefined, 'cli');
  try {
    const inner = createLocalSession({ resolveEndpoint: async () => core.url });
    const workspaceCore = {
      async listTools() {
        return inner.listTools();
      },
      async callTool(name: string, args: object) {
        if (!['read', 'find', 'apply_patch'].includes(name)) throw new Error('Unsupported tool');
        await workspaceGrant.requireTool(name);
        return inner.callTool(name, args);
      }
    };
    const candidate = await startDesktopCandidate({
      issuer: options.issuer,
      // Pairing belongs to this exact workspace and issuer, not another HTTPS route.
      db: path.join(options.profileDirectory, 'gemini-' + createHash('sha256')
        .update(JSON.stringify([options.issuer, workspaceGrant.storageKey])).digest('hex') + '.json'),
      workspaceLabel: pinnedRoot.name,
      listenPort: options.port,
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
          finally { await core.stop({ forceAfterMs: 2000 }); }
        })();
      }
    };
  } catch (error) {
    workspaceGrant.invalidate();
    await core.stop({ forceAfterMs: 2000 });
    throw error;
  }
}
