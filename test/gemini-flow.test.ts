import { createHash, randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { mkdir, mkdtemp, readFile, readdir, realpath, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { expect, test, vi } from 'vitest';
import { defaultConfig, getConfig, initConfigPath, loadConfig, onConfigCommitted, saveConfig, updateConfig } from '../src/main/config.js';
import { createGeminiWorkspaceCore, geminiPairingDb, startGeminiConnection } from '../src/main/gemini-connection.js';
import { loadGeminiSetup } from '../src/main/gemini-setup.js';
import { lastRequestAt, startMcpServer } from '../src/main/mcp/server.js';
// @ts-expect-error Standalone JavaScript gateway used by the Windows desktop app.
import { startDesktopCandidate } from '../extras/gemini-preview/desktop-runtime.mjs';
// @ts-expect-error Standalone JavaScript MCP client.
import { createLocalSession } from '../extras/gemini-preview/local-session.mjs';

// Keep the production Windows setup, authorization, tools and gateway. Only
// the local dialog and native GUI effects are replaced to exercise safe denial.
const windows = vi.hoisted(() => {
  const screen = { x: 0, y: 0, width: 160, height: 120 };
  return {
    confirm: vi.fn(async () => ({ response: 0 })),
    observe: vi.fn(async (request: { kind: string }) => {
      if (request.kind !== 'active') throw new Error('No pixel capture is allowed in this fixture');
      return { kind: 'active', screen, window: {
        id: 41, identity: '47:638090000000000000:28', title: 'Fixture editor',
        process: 'fixture-editor', state: 'foreground', ...screen
      } };
    }),
    act: vi.fn(async () => { throw new Error('No native input is allowed in this fixture'); })
  };
});
vi.mock('electron', () => ({ dialog: { showMessageBox: windows.confirm } }));
vi.mock('../src/main/desktop/windows.js', () => ({ windowsDesktopDriver: () => ({
  observe: windows.observe, act: windows.act
}) }));

// Only the fixture transport varies by host. Exercise the real Windows starter on
// Windows; elsewhere inject the same scoped Core and gateway, not a platform override.
const fixtureStart: typeof startGeminiConnection = async options => {
  if (process.platform === 'win32' || process.platform === 'linux') return startGeminiConnection(options);
  const workspace = await createGeminiWorkspaceCore(options.selectedRoot);
  try {
    const gateway = await startDesktopCandidate({
      ...workspace, issuer: options.issuer, workspaceLabel: workspace.workspaceGrant.root.name,
      listenPort: options.port,
      db: await geminiPairingDb(options.profileDirectory, options.issuer,
        workspace.workspaceGrant.storageKey, workspace.legacyStorageKeys)
    });
    // Mirror startGeminiConnection: the primary folder owns the listener, other
    // Gemini folders refresh the served set in place.
    const stopWatching = onConfigCommitted(() => {
      if (!workspace.unchanged()) {
        workspace.workspaceGrant.invalidate();
        return;
      }
      void workspace.refresh().catch(() => workspace.workspaceGrant.invalidate());
    });
    return {
      begin: gateway.begin, revoke: gateway.revoke, status: gateway.status,
      async close() {
        stopWatching();
        try { await gateway.close(); } finally { await workspace.close(); }
      }
    };
  } catch (error) {
    await workspace.close();
    throw error;
  }
};

async function loopbackPort() {
  const server = createServer().listen(0, '127.0.0.1');
  await once(server, 'listening');
  const address = server.address();
  await new Promise<void>((resolve, reject) => server.close(err => err ? reject(err) : resolve()));
  if (!address || typeof address === 'string') throw new Error('No test port');
  return address.port;
}

const issuer = 'https://machine.tailnet.ts.net:8443';
const redirect = 'https://oauth-redirect.googleusercontent.com/r/comgu-local-flow';
const toolNames = (tools: { name: string }[]) => tools.map(tool => tool.name);
const desktopTools = process.platform === 'win32' ? ['observe', 'computer'] : [];
const jobTools = process.platform === 'win32' || process.platform === 'linux' ? ['run_project_task', 'job_status', 'job_logs', 'cancel_job'] : [];
const projectCall = { name: 'run_project_task', arguments: { task: 'test', request_id: 'flow-fixture-test' } };
const noJobJournal = async (dir: string) => expect((await readdir(dir)).some(name => name.includes('.jobs.sqlite'))).toBe(false);

// Neither the issuer nor the callback is contacted. Read the consent form and
// complete the PKCE round trip exclusively against the local test listener.
async function consent(base: string, pair: { clientId: string; clientSecret: string; pin: string },
  origin = issuer, expectedWorkspace = 'projects') {
  const verifier = randomBytes(32).toString('base64url');
  const fields = {
    client_id: pair.clientId, response_type: 'code', redirect_uri: redirect,
    resource: origin + '/mcp', state: randomBytes(32).toString('base64url'),
    code_challenge_method: 'S256', code_challenge: createHash('sha256').update(verifier).digest('base64url')
  };
  const form = await fetch(base + '/authorize?' + new URLSearchParams(fields), { redirect: 'error' });
  expect(form.status).toBe(200);
  const html = await form.text();
  expect(html.includes('Workspace: <strong>' + expectedWorkspace + '</strong>')).toBe(true);
  const confirmation = html.match(/name="confirmation" value="([^"]+)"/)?.[1];
  if (!confirmation) throw new Error('Missing local consent field');
  const approval = await fetch(base + '/authorize', {
    method: 'POST', redirect: 'error', headers: { Origin: origin },
    body: new URLSearchParams({ ...fields, confirmation, pin: pair.pin })
  });
  expect(approval.status).toBe(200);
  const target = (await approval.text()).match(/id="continue" href="([^"]+)"/)?.[1];
  if (!target) throw new Error('Missing consent callback');
  const callback = new URL(target.replaceAll('&amp;', '&'));
  expect(callback.origin + callback.pathname).toBe(redirect);
  expect(callback.searchParams.get('state') === fields.state).toBe(true);
  const response = await fetch(base + '/token', {
    method: 'POST', redirect: 'error',
    body: new URLSearchParams({
      grant_type: 'authorization_code', client_id: pair.clientId, client_secret: pair.clientSecret,
      code_verifier: verifier, code: callback.searchParams.get('code') ?? '', redirect_uri: redirect
    })
  });
  expect(response.status).toBe(200);
  return (await response.json()).access_token as string;
}

test('Setup requires consent, resumes a scoped local pairing and leaves ChatGPT and its tunnel alone', async () => {
  const dir = await realpath(await mkdtemp(path.join(tmpdir(), 'comgu-flow-')));
  const root = { name: 'projects', path: path.join(dir, 'work') };
  let setup: Awaited<ReturnType<typeof loadGeminiSetup>> = null;
  let primary: Awaited<ReturnType<typeof startMcpServer>> | undefined;
  try {
    await mkdir(root.path);
    await writeFile(path.join(root.path, 'note.txt'), 'test workspace');
    initConfigPath(dir);
    const config = await saveConfig({ ...defaultConfig(), roots: [root] });
    const tunnel = { ...config.tunnel };
    primary = await startMcpServer(() => ({
      roots: getConfig().roots, caps: config.capabilities, readOnly: false, sessionTools: false, agentTools: false
    }));
    const primaryUrl = primary.url;
    const chat = createLocalSession({ resolveEndpoint: async () => primaryUrl });
    const chatTools = toolNames(await chat.listTools());
    expect(chatTools).toEqual(expect.arrayContaining(['exec_command', 'write_stdin', 'apply_patch']));
    const activity = lastRequestAt('core');
    expect(activity).not.toBeNull();

    const port = await loopbackPort();
    const route = { issuer, port, selectedRoot: root.name };
    const file = path.join(dir, 'gemini-route.json');
    await writeFile(file, JSON.stringify(route));
    const approve = vi.fn().mockResolvedValueOnce(false).mockResolvedValue(true);
    const start = vi.fn(fixtureStart);
    setup = await loadGeminiSetup(dir, approve, start);
    if (!setup) throw new Error('Provisioned setup unavailable');
    expect(approve).not.toHaveBeenCalled();
    await expect(setup.begin()).rejects.toThrow('not approved');
    expect(start).not.toHaveBeenCalled();
    const pairing = await setup.begin();
    expect(start).toHaveBeenCalledExactlyOnceWith({ ...route, profileDirectory: dir });
    expect(pairing.mcpUrl).toBe(issuer + '/mcp');
    expect(pairing.workspaceLabel).toBe(root.name);
    const base = 'http://127.0.0.1:' + port;
    const token = await consent(base, pairing);
    const rpc = async (method: string, params: object = {}) => {
      const response = await fetch(base + '/mcp', {
        method: 'POST', redirect: 'error', signal: AbortSignal.timeout(5000),
        headers: { 'content-type': 'application/json', authorization: 'Bearer ' + token },
        body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params })
      });
      expect(response.status).toBe(200);
      return response.json();
    };
    const list = async () => toolNames((await rpc('tools/list')).result.tools);
    const workspaceTools = ['read', 'view_image', 'apply_patch', 'files_patch_v1', 'exec_command', 'write_stdin'];
    const limitedTools = ['read', 'view_image', 'apply_patch', 'files_patch_v1'];
    const enabledTools = [...workspaceTools, ...desktopTools, ...jobTools];
    expect(await list()).toEqual(enabledTools);
    await noJobJournal(dir);
    expect(windows.observe).not.toHaveBeenCalled();
    expect(windows.confirm).not.toHaveBeenCalled();
    if (process.platform === 'win32') {
      const deniedInput = await rpc('tools/call', { name: 'computer', arguments: {
        frameId: 1, actions: [{ type: 'click', x: 3, y: 2 }]
      } });
      expect(deniedInput.result).toMatchObject({ isError: true });
      expect(windows.act).toHaveBeenCalledTimes(1);
      const deniedCapture = await rpc('tools/call', { name: 'observe', arguments: {} });
      expect(deniedCapture.result).toMatchObject({ isError: true });
      expect(windows.observe).toHaveBeenCalled();
      // Desktop tools use the same host permissions as GPT; there is no Gemini consent dialog.
      expect(windows.confirm).not.toHaveBeenCalled();
    }
    await setup.close();
    setup = await loadGeminiSetup(dir, approve, start);
    if (!setup) throw new Error('Setup unavailable after restart');
    const resumed = await setup.begin();
    expect(approve).toHaveBeenCalledTimes(3);
    expect(resumed.reused).toBe(true);
    expect(Object.keys(resumed).sort()).toEqual(['mcpUrl', 'reused', 'workspaceLabel']);
    expect(await list()).toEqual(enabledTools);
    await saveConfig({ ...config, capabilities: { ...config.capabilities, command: false, screen: false, control: false, clipboardRead: false, clipboardWrite: false } });
    expect(await list()).toEqual(limitedTools);
    expect(await rpc('tools/call', projectCall)).toMatchObject({ error: { code: -32602 } });
    await noJobJournal(dir);
    expect(await readFile(path.join(root.path, 'note.txt'), 'utf8')).toBe('test workspace');
    await saveConfig({ ...config, roots: [{ ...root, enabled: false }] });
    if (process.platform === 'darwin') {
      // The fallback gateway uses synthetic in-process grants; exercise its observed revocation.
      expect(await list()).toEqual([]);
    }
    await saveConfig(config);
    // The real Windows listener must revoke even if no remote call observed the disabled root.
    expect(await list()).toEqual([]);
    approve.mockResolvedValueOnce(false);
    await expect(setup.begin()).rejects.toThrow('not approved');
    expect(start).toHaveBeenCalledTimes(2);
    expect(lastRequestAt('core')).toBe(activity);
    expect(toolNames(await chat.listTools())).toEqual(chatTools);
    expect(getConfig().tunnel).toEqual(tunnel);
    expect(await readFile(file, 'utf8')).toBe(JSON.stringify(route));
  } finally {
    try { await setup?.close(); } finally {
      await primary?.stop();
      await rm(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
    }
  }
});

test('a folder ticked for Gemini after connecting joins the active gateway without re-verifying', async () => {
  const dir = await realpath(await mkdtemp(path.join(tmpdir(), 'comgu-add-folder-')));
  const issuer = 'https://add.tailnet.ts.net:8443';
  let connection: Awaited<ReturnType<typeof fixtureStart>> | undefined;
  try {
    initConfigPath(dir);
    const roots = [
      { name: 'projects', path: path.join(dir, 'work'), enabled: true, gemini: 'edit' as const },
      { name: 'extra', path: path.join(dir, 'extra'), enabled: true, gemini: 'off' as const }
    ];
    for (const root of roots) {
      await mkdir(root.path);
      await writeFile(path.join(root.path, 'note.txt'), root.name + ' marker');
    }
    await saveConfig({ ...defaultConfig(), roots,
      capabilities: { ...defaultConfig().capabilities, command: false, screen: false, control: false, clipboardRead: false, clipboardWrite: false } });
    const port = await loopbackPort();
    connection = await fixtureStart({ profileDirectory: dir, issuer, selectedRoot: 'projects', port });
    const pair = await connection.begin();
    const base = 'http://127.0.0.1:' + port;
    const token = await consent(base, pair, issuer, 'projects');
    const rpc = async (method: string, params: object = {}) => (await (await fetch(base + '/mcp', {
      method: 'POST', redirect: 'error', signal: AbortSignal.timeout(5000),
      headers: { 'content-type': 'application/json', authorization: 'Bearer ' + token },
      body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params })
    })).json());
    const read = async (workspace?: string) => {
      const { result, error } = await rpc('tools/call', { name: 'read', arguments: { workspace, paths: ['note.txt'] } });
      if (error?.code === -32602 || result?.isError === true) return null;
      return JSON.stringify(result.content);
    };
    expect(await read()).toContain('projects marker');
    expect(await read('extra')).toBeNull();
    await updateConfig(config => ({ ...config, roots: config.roots.map(root => root.name === 'extra' ? { ...root, gemini: 'edit' as const } : root) }));
    let tools: { name: string; inputSchema: { properties: { workspace?: { enum?: string[] } } } }[] = [];
    for (let attempt = 0; attempt < 100; attempt++) {
      tools = (await rpc('tools/list')).result.tools;
      if (tools.find(tool => tool.name === 'read')?.inputSchema.properties.workspace?.enum?.includes('extra')) break;
      await new Promise(resolve => setTimeout(resolve, 50));
    }
    expect(tools.find(tool => tool.name === 'read')?.inputSchema.properties.workspace?.enum).toEqual(['projects', 'extra']);
    expect(await read('extra')).toContain('extra marker');
    expect(await read('projects')).toContain('projects marker');
  } finally {
    await connection?.close();
    await rm(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
  }
});

// Each Windows profile owns a different root and OAuth state. The app's config
// is process-wide, so close each real loopback gateway before switching profiles.
// This is not a Windows consent click or a live Gemini Web session.
test('same alias, two profiles: isolate first reads, multi-folder grants, restart and revoke', async () => {
  const dir = await realpath(await mkdtemp(path.join(tmpdir(), 'comgu-profiles-')));
  const makeProfile = async (id: string, multi: boolean) => {
    const profileDirectory = path.join(dir, id);
    initConfigPath(profileDirectory);
    const roots = [
      { name: 'projects', path: path.join(profileDirectory, 'work'), enabled: true, gemini: 'read' as const },
      { name: 'other', path: path.join(profileDirectory, 'other'), enabled: true, gemini: 'off' as const }
    ];
    if (multi) roots.push({ name: 'extra', path: path.join(profileDirectory, 'extra'), enabled: false, gemini: 'read' });
    for (const root of roots) {
      await mkdir(root.path, { recursive: true });
      await writeFile(path.join(root.path, 'note.txt'), 'marker-' + id + '-' + root.name);
    }
    await saveConfig({ ...defaultConfig(), roots,
      capabilities: { ...defaultConfig().capabilities, command: false, screen: false, control: false, clipboardRead: false, clipboardWrite: false } });
    return { profileDirectory, issuer: 'https://' + id + '.tailnet.ts.net:8443', selectedRoot: 'projects' };
  };
  const open = async (profile: Awaited<ReturnType<typeof makeProfile>>) => {
    initConfigPath(profile.profileDirectory);
    await loadConfig();
    const port = await loopbackPort();
    const connection = await fixtureStart({ ...profile, port });
    const base = 'http://127.0.0.1:' + port;
    const rpc = (token: string, method: string, params: object = {}) => fetch(base + '/mcp', {
      method: 'POST', redirect: 'error', signal: AbortSignal.timeout(5_000),
      headers: { 'content-type': 'application/json', authorization: 'Bearer ' + token },
      body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params })
    });
    async function read(token: string, workspace?: string) {
      const response = await rpc(token, 'tools/call', {
        name: 'read', arguments: { workspace, paths: ['note.txt'] }
      });
      expect(response.status).toBe(200);
      const { result, error } = await response.json();
      if (error?.code === -32602 || result?.isError === true) return null;
      expect(Array.isArray(result?.content)).toBe(true);
      return JSON.stringify(result.content);
    }
    return { ...connection, base, rpc, read };
  };
  try {
    const a = await makeProfile('first', false);
    const b = await makeProfile('second', true);
    let tokenA: string, tokenB: string;
    const first = await open(a);
    try {
      const pair = await first.begin();
      expect(await first.status?.()).toEqual({ paired: false, readSucceeded: false, accounts: { paired: 0, pending: 1, limit: 8 } });
      tokenA = await consent(first.base, pair, a.issuer);
      const listed = await (await first.rpc(tokenA, 'tools/list')).json();
      expect(toolNames(listed.result.tools)).toEqual(['read', 'view_image', 'find', 'apply_patch', 'files_patch_v1']);
      const deniedJob = await first.rpc(tokenA, 'tools/call', projectCall);
      expect(deniedJob.status).toBe(200);
      expect(await deniedJob.json()).toMatchObject({ error: { code: -32602 } });
      await noJobJournal(a.profileDirectory);
      expect(await first.status?.()).toEqual({ paired: true, readSucceeded: false, accounts: { paired: 1, pending: 0, limit: 8 } });
      expect(await first.read(tokenA)).toContain('marker-first-projects');
      expect(await first.status?.()).toEqual({ paired: true, readSucceeded: true, accounts: { paired: 1, pending: 0, limit: 8 } });
    } finally { await first.close(); }

    const second = await open(b);
    try {
      expect((await second.rpc(tokenA, 'tools/list')).status).toBe(401);
      const pair = await second.begin();
      expect(pair.workspaceLabel).toBe('projects, extra');
      tokenB = await consent(second.base, pair, b.issuer, 'projects, extra');
      const listed = await (await second.rpc(tokenB, 'tools/list')).json();
      expect(toolNames(listed.result.tools)).toEqual(['read', 'view_image', 'find', 'apply_patch', 'files_patch_v1']);
      for (const workspace of ['projects', 'extra']) {
        const deniedJob = await second.rpc(tokenB, 'tools/call', {
          ...projectCall, arguments: { ...projectCall.arguments, workspace }
        });
        expect(deniedJob.status).toBe(200);
        expect(await deniedJob.json()).toMatchObject({ error: { code: -32602 } });
      }
      await noJobJournal(b.profileDirectory);
      expect(await second.read(tokenB)).toBeNull();
      expect(await second.read(tokenB, 'other')).toBeNull();
      expect(await second.status?.()).toEqual({ paired: true, readSucceeded: false, accounts: { paired: 1, pending: 0, limit: 8 } });
      expect(await second.read(tokenB, 'projects')).toContain('marker-second-projects');
      expect(await second.read(tokenB, 'extra')).toContain('marker-second-extra');

      await updateConfig(config => ({ ...config, roots: config.roots.map(
        root => root.name === 'extra' ? { ...root, gemini: 'off' as const } : root
      ) }));
      // Same active client; no new tools/list between disabling and reading.
      expect(await second.read(tokenB, 'extra')).toBeNull();
      expect(await second.read(tokenB, 'projects')).toContain('marker-second-projects');
      await second.revoke();
      expect(await second.status?.()).toEqual({ paired: false, readSucceeded: false, accounts: { paired: 0, pending: 0, limit: 8 } });
      expect((await second.rpc(tokenB, 'tools/list')).status).toBe(401);
    } finally { await second.close(); }

    const restarted = await open(a);
    try {
      const pair = await restarted.begin();
      expect(pair.reused).toBe(true);
      expect(Object.keys(pair).sort()).toEqual(['mcpUrl', 'reused', 'workspaceLabel']);
      expect(await restarted.status?.()).toEqual({ paired: true, readSucceeded: false, accounts: { paired: 1, pending: 0, limit: 8 } });
      expect((await restarted.rpc(tokenB, 'tools/list')).status).toBe(401);
      expect(await restarted.read(tokenA)).toContain('marker-first-projects');
    } finally { await restarted.close(); }
  } finally {
    await rm(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
  }
});
