import { createHash, randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { mkdir, mkdtemp, readFile, realpath, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { expect, test, vi } from 'vitest';
import { defaultConfig, getConfig, initConfigPath, saveConfig } from '../src/main/config.js';
import { createGeminiWorkspaceCore, startGeminiConnection } from '../src/main/gemini-connection.js';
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
      ...workspace, issuer: options.issuer, workspaceLabel: options.selectedRoot,
      listenPort: options.port, db: path.join(options.profileDirectory, 'fixture-pairing.json')
    });
    return {
      begin: gateway.begin, revoke: gateway.revoke,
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
async function consent(base: string, pair: { clientId: string; clientSecret: string; pin: string }) {
  const verifier = randomBytes(32).toString('base64url');
  const fields = {
    client_id: pair.clientId, response_type: 'code', redirect_uri: redirect,
    resource: issuer + '/mcp', state: randomBytes(32).toString('base64url'),
    code_challenge_method: 'S256', code_challenge: createHash('sha256').update(verifier).digest('base64url')
  };
  const form = await fetch(base + '/authorize?' + new URLSearchParams(fields), { redirect: 'error' });
  expect(form.status).toBe(200);
  const html = await form.text();
  expect(html.includes('Workspace: <strong>projects</strong>')).toBe(true);
  const confirmation = html.match(/name="confirmation" value="([^"]+)"/)?.[1];
  if (!confirmation) throw new Error('Missing local consent field');
  const approval = await fetch(base + '/authorize', {
    method: 'POST', redirect: 'error', headers: { Origin: issuer },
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
