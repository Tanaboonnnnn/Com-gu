import { once } from 'node:events';
import { cp, mkdir, mkdtemp, readFile, readdir, realpath, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { expect, test, vi } from 'vitest';
import { effectiveCapabilities, enabledRoots, getConfig, initConfigPath, loadConfig } from '../src/main/config.js';
import { createGeminiWorkspaceCore, geminiPairingDb, startGeminiConnection } from '../src/main/gemini-connection.js';
import { inspectGeminiRoute, type Route } from '../src/main/gemini-route.js';
import { createGeminiSetup } from '../src/main/gemini-setup.js';
import { loadMachineProfile } from '../src/main/machine/profile.js';
import { loadOrCreateMcpSecrets } from '../src/main/mcp/credential.js';
import { startMcpServer } from '../src/main/mcp/server.js';
// @ts-expect-error Same local client as the installed upgrade smoke.
import { RawMcpClient } from '../scripts/mcp-http-client.mjs';
// @ts-expect-error Standalone JavaScript gateway used by the Windows desktop app.
import { startDesktopCandidate } from '../extras/gemini-preview/desktop-runtime.mjs';
// @ts-expect-error Shared with the installed Windows upgrade smoke.
import { seedUpgradeProfile } from '../scripts/gemini-upgrade-fixture.mjs';

// Same platform split as gemini-flow: no platform spoofing, real scoped
// workspace and protected loopback gateway on every OS.
const start: typeof startGeminiConnection = async options => {
  if (process.platform === 'win32' || process.platform === 'linux') return startGeminiConnection(options);
  const workspace = await createGeminiWorkspaceCore(options.selectedRoot);
  try {
    const gateway = await startDesktopCandidate({
      ...workspace, issuer: options.issuer, workspaceLabel: workspace.workspaceGrant.root.name,
      listenPort: options.port,
      db: await geminiPairingDb(options.profileDirectory, options.issuer,
        workspace.workspaceGrant.storageKey, workspace.legacyStorageKeys)
    });
    return {
      begin: gateway.begin, revoke: gateway.revoke, status: gateway.status,
      async close() {
        try { await gateway.close(); } finally { await workspace.close(); }
      }
    };
  } catch (error) {
    await workspace.close();
    throw error;
  }
};

async function takePort() {
  const server = createServer().listen(0, '127.0.0.1');
  await once(server, 'listening');
  const address = server.address();
  await new Promise<void>((resolve, reject) => server.close(err => err ? reject(err) : resolve()));
  if (!address || typeof address === 'string') throw new Error('Missing fixture port');
  return address.port;
}

test('configured 4.1.0 snapshot preserves both Core folders, command-off policy and the dormant pair', async () => {
  const dir = await realpath(await mkdtemp(path.join(tmpdir(), 'comgu-410-core-')));
  const profile = path.join(dir, 'profile');
  const workspace = path.join(dir, 'workspace');
  const backup = path.join(dir, 'snapshot');
  try {
    await mkdir(profile);
    await mkdir(workspace);
    await writeFile(path.join(workspace, 'kept.txt'), 'updater-workspace-ok');
    const existing = await seedUpgradeProfile(profile, workspace, 43827);
    await cp(profile, backup, { recursive: true, force: false, errorOnExist: true });
    initConfigPath(profile);
    const config = await loadConfig();
    const core = await startMcpServer(() => ({
      roots: config.roots, caps: effectiveCapabilities(config), readOnly: config.readOnly,
      sessionTools: false, agentTools: false
    }), await loadMachineProfile(profile));
    try {
      const client = new RawMcpClient(core.url);
      const names = (await client.listTools()).tools.map((tool: { name: string }) => tool.name);
      expect(names).toEqual(['read', 'view_image', 'find']);
      for (const [alias, marker] of [['fixture', 'updater-workspace-ok'], ['other', 'other-workspace-ok']] as const) {
        const read = await client.callTool({ name: 'read', arguments: { paths: ['/' + alias + '/kept.txt'] } });
        expect(JSON.stringify(read.content)).toContain(marker);
      }
    } finally { await core.stop(); }
    await existing.verify(profile);
    await existing.verify(backup);
    await writeFile(path.join(profile, 'gemini-route.json'), '{}');
    await expect(existing.verify(profile)).rejects.toThrow(/profile|identity/);
    await existing.verify(backup);
  } finally { await rm(dir, { recursive: true, force: true, maxRetries: 5 }); }
});

test.each([
  { https: 8443, initial: 'mapped' },
  { https: 10000, initial: 'available' },
  { https: 8443, initial: 'conflict' }
])('4.1.0 profile: $initial :$https keeps its issuer, pair, provider scopes and Core identity', async ({ https, initial }) => {
  const dir = await realpath(await mkdtemp(path.join(tmpdir(), 'comgu-410-')));
  const profile = path.join(dir, 'profile');
  const workspace = path.join(dir, 'workspace');
  let setup: ReturnType<typeof createGeminiSetup> | undefined;
  try {
    await mkdir(profile);
    await mkdir(workspace);
    await writeFile(path.join(workspace, 'kept.txt'), 'shared-workspace-ok');
    const port = await takePort();
    const { token, route, verify } = await seedUpgradeProfile(profile, workspace, port, https);
    initConfigPath(profile);
    const config = structuredClone(await loadConfig());
    expect(enabledRoots(config.roots).map(r => r.name)).toEqual(['other', 'fixture']);
    expect(config.readOnly).toBe(true);
    expect((await loadMachineProfile(profile)).name).toBe('upgrade-test');
    await loadOrCreateMcpSecrets(profile);

    const base = 'http://127.0.0.1:' + port;
    const rpc = (method: string, params: object, auth?: string) => fetch(base + '/mcp', {
      method: 'POST', redirect: 'error', signal: AbortSignal.timeout(5000),
      headers: { 'content-type': 'application/json', ...(auth && { authorization: 'Bearer ' + auth }) },
      body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params })
    });
    // Fixed CLI fixture. Preserve unrelated :443 handlers. An existing exact
    // mapping is owned by its creator, never adopted by ComGu for teardown.
    const { hostname, host } = new URL(route.issuer);
    const unrelated = {
      TCP: { '443': { HTTPS: true } },
      Web: { [hostname + ':443']: { Handlers: {
        '/creative-mcp': { Proxy: 'http://127.0.0.1:1234' },
        '/tesseract-gemini': { Proxy: 'http://127.0.0.1:1235' }
      } } }, AllowFunnel: { [hostname + ':443']: true }
    };
    const mapping = {
      TCP: { [https]: { HTTPS: true } },
      Web: { [host]: { Handlers: { '/': { Proxy: initial === 'conflict' ? 'http://127.0.0.1:1236' : base } } } },
      AllowFunnel: { [host]: true }
    };
    let owned = false;
    const probe = (input: unknown, listening: boolean) => inspectGeminiRoute(input, listening, async key => {
      if (key === 'self') return JSON.stringify({ BackendState: 'Running', Self: { DNSName: hostname + '.' } });
      if (key === 'ports') return 'TCP  127.0.0.1:1234  0.0.0.0:0  LISTENING';
      if (owned) return JSON.stringify({ ...unrelated, Foreground: { fixture: mapping } });
      return JSON.stringify(initial === 'available' ? unrelated : {
        TCP: { ...unrelated.TCP, ...mapping.TCP }, Web: { ...unrelated.Web, ...mapping.Web },
        AllowFunnel: { ...unrelated.AllowFunnel, ...mapping.AllowFunnel }
      });
    });

    const close = vi.fn(async () => { owned = false; });
    const open = vi.fn(async (approved: Route, valid: () => boolean) => {
      expect(initial).toBe('available');
      expect(approved).toEqual(route);
      expect(valid()).toBe(true);
      // No external exposure: verify the *real* listener enforces authentication
      // before simulating a dedicated foreground mapping.
      expect((await rpc('tools/list', {})).status).toBe(401);
      owned = true;
      return { alive: () => owned, close, exited: new Promise<void>(() => {}) };
    });
    const confirm = vi.fn(async () => true);
    const launch = vi.fn(start);
    setup = createGeminiSetup(profile, confirm, getConfig, launch, probe, open);
    expect(await setup.status()).toMatchObject({ state: 'ready', issuer: route.issuer, port });
    expect(confirm).not.toHaveBeenCalled();
    expect(launch).not.toHaveBeenCalled();
    expect(open).not.toHaveBeenCalled();

    if (initial === 'conflict') {
      await expect(setup.begin()).rejects.toThrow();
      expect(launch).not.toHaveBeenCalled();
    } else {
      const result = await setup.begin();
      expect(result.reused).toBe(true);
      expect(result.mcpUrl).toBe(route.issuer + '/mcp');
      expect(Object.keys(result).sort()).toEqual(['mcpUrl', 'reused', 'workspaceLabel']);
      expect(confirm).toHaveBeenCalledTimes(1);
      expect(launch).toHaveBeenCalledTimes(1);
      expect((await rpc('tools/list', {})).status).toBe(401);
      const listed = await rpc('tools/list', {}, token);
      expect(listed.status).toBe(200);
      const tools = (await listed.json()).result.tools;
      expect(tools.map((t: { name: string }) => t.name)).toEqual(['read', 'view_image', 'find']);
      for (const tool of tools) expect(tool.inputSchema.properties.workspace.enum).toEqual(['fixture', 'extra']);
      // A restored read-only pair also rejects stale or guessed names from an
      // upgraded client. No native input or job journal may come from discovery or calls.
      const jobId = '00000000-0000-4000-8000-000000000001';
      for (const [name, args] of [
        ['observe', {}],
        ['computer', { frameId: jobId, actions: [{ type: 'click', x: 0, y: 0 }] }],
        ['run_project_task', { workspace: 'extra', task: 'test', request_id: 'upgrade-read-only' }],
        ['job_status', { workspace: 'extra', job_id: jobId }],
        ['job_logs', { workspace: 'extra', job_id: jobId, cursor: 0 }],
        ['cancel_job', { workspace: 'extra', job_id: jobId }]
      ] as const) {
        const response = await rpc('tools/call', { name, arguments: args }, token);
        expect(response.status).toBe(200);
        expect(await response.json()).toMatchObject({ error: { code: -32602 } });
      }
      expect((await readdir(profile)).some(name => name.includes('.jobs.sqlite'))).toBe(false);
      expect(await readFile(path.join(workspace, 'kept.txt'), 'utf8')).toBe('shared-workspace-ok');
      expect(confirm).toHaveBeenCalledTimes(1);
      for (const [alias, marker] of [['fixture', 'shared-workspace-ok'], ['extra', 'extra-workspace-ok']] as const) {
        const response = await rpc('tools/call', { name: 'read', arguments: {
          workspace: alias, paths: ['kept.txt']
        } }, token);
        expect(response.status).toBe(200);
        expect(JSON.stringify((await response.json()).result.content)).toContain(marker);
      }
      expect(await setup.status()).toMatchObject({ paired: true, readSucceeded: true });
    }
    expect(open).toHaveBeenCalledTimes(initial === 'available' ? 1 : 0);
    await setup.close();
    setup = undefined;
    expect(close).toHaveBeenCalledTimes(initial === 'available' ? 1 : 0);
    expect(getConfig()).toEqual(config);
    await verify(profile);
  } finally {
    try { await setup?.close(); } finally { await rm(dir, { recursive: true, force: true, maxRetries: 5 }); }
  }
});
