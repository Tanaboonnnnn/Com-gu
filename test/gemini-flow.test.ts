import { createHash, randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { mkdir, mkdtemp, readFile, realpath, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { expect, test, vi } from 'vitest';
import { defaultConfig, getConfig, initConfigPath, loadConfig, saveConfig, updateConfig } from '../src/main/config.js';
import { createGeminiWorkspaceCore, geminiPairingPath, startGeminiConnection } from '../src/main/gemini-connection.js';
import { loadGeminiSetup } from '../src/main/gemini-setup.js';
import { lastRequestAt, startMcpServer } from '../src/main/mcp/server.js';
// @ts-expect-error Standalone JavaScript gateway used by the Windows desktop app.
import { startDesktopCandidate } from '../extras/gemini-preview/desktop-runtime.mjs';
// @ts-expect-error Standalone JavaScript MCP client.
import { createLocalSession } from '../extras/gemini-preview/local-session.mjs';

// Only the fixture transport varies by host. Exercise the real Windows starter on
// Windows; elsewhere inject the same scoped Core and gateway, not a platform override.
const fixtureStart: typeof startGeminiConnection = async options => {
  if (process.platform === 'win32') return startGeminiConnection(options);
  const workspace = await createGeminiWorkspaceCore(options.selectedRoot);
  try {
    const gateway = await startDesktopCandidate({
      ...workspace, issuer: options.issuer, workspaceLabel: workspace.workspaceGrant.root.name,
      listenPort: options.port,
      db: geminiPairingPath(options.profileDirectory, options.issuer, workspace.workspaceGrant.storageKey)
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
    const list = async () => {
      const response = await fetch(base + '/mcp', {
        method: 'POST', redirect: 'error',
        headers: { 'content-type': 'application/json', authorization: 'Bearer ' + token },
        body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/list', params: {} })
      });
      expect(response.status).toBe(200);
      return toolNames((await response.json()).result.tools);
    };
    expect(await list()).toEqual(['read', 'find', 'files_patch_v1']);
    await setup.close();
    setup = await loadGeminiSetup(dir, approve, start);
    if (!setup) throw new Error('Setup unavailable after restart');
    const resumed = await setup.begin();
    expect(approve).toHaveBeenCalledTimes(3);
    expect(resumed.reused).toBe(true);
    expect(Object.keys(resumed).sort()).toEqual(['mcpUrl', 'reused', 'workspaceLabel']);
    expect(await list()).toEqual(['read', 'find', 'files_patch_v1']);
    await saveConfig({ ...config, roots: [{ ...root, enabled: false }] });
    expect(await list()).toEqual([]);
    await saveConfig(config);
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
    await saveConfig({ ...defaultConfig(), roots });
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
      expect(await first.status?.()).toEqual({ paired: false, readSucceeded: false });
      tokenA = await consent(first.base, pair, a.issuer);
      const listed = await (await first.rpc(tokenA, 'tools/list')).json();
      expect(toolNames(listed.result.tools)).toEqual(['read', 'find']);
      expect(await first.status?.()).toEqual({ paired: true, readSucceeded: false });
      expect(await first.read(tokenA)).toContain('marker-first-projects');
      expect(await first.status?.()).toEqual({ paired: true, readSucceeded: true });
    } finally { await first.close(); }

    const second = await open(b);
    try {
      expect((await second.rpc(tokenA, 'tools/list')).status).toBe(401);
      const pair = await second.begin();
      expect(pair.workspaceLabel).toBe('projects, extra');
      tokenB = await consent(second.base, pair, b.issuer, 'projects, extra');
      expect(await second.read(tokenB)).toBeNull();
      expect(await second.read(tokenB, 'other')).toBeNull();
      expect(await second.status?.()).toEqual({ paired: true, readSucceeded: false });
      expect(await second.read(tokenB, 'projects')).toContain('marker-second-projects');
      expect(await second.read(tokenB, 'extra')).toContain('marker-second-extra');

      await updateConfig(config => ({ ...config, roots: config.roots.map(
        root => root.name === 'extra' ? { ...root, gemini: 'off' as const } : root
      ) }));
      // Same active client; no new tools/list between disabling and reading.
      expect(await second.read(tokenB, 'extra')).toBeNull();
      expect(await second.read(tokenB, 'projects')).toContain('marker-second-projects');
      await second.revoke();
      expect(await second.status?.()).toEqual({ paired: false, readSucceeded: false });
      expect((await second.rpc(tokenB, 'tools/list')).status).toBe(401);
    } finally { await second.close(); }

    const restarted = await open(a);
    try {
      const pair = await restarted.begin();
      expect(pair.reused).toBe(true);
      expect(Object.keys(pair).sort()).toEqual(['mcpUrl', 'reused', 'workspaceLabel']);
      expect(await restarted.status?.()).toEqual({ paired: true, readSucceeded: false });
      expect((await restarted.rpc(tokenB, 'tools/list')).status).toBe(401);
      expect(await restarted.read(tokenA)).toContain('marker-first-projects');
    } finally { await restarted.close(); }
  } finally {
    await rm(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
  }
});
