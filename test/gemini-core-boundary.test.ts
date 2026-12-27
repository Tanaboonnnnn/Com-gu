import { mkdtemp, mkdir, readFile, writeFile, rm, link, realpath } from 'node:fs/promises';
import path from 'node:path';
import { tmpdir } from 'node:os';
import { createHash, randomBytes } from 'node:crypto';
import { createMcpHandler } from '@modelcontextprotocol/server';
import { once } from 'node:events';
import { beforeEach, afterEach, expect, test, vi } from 'vitest';
import { clearManualWorkspaceScope, setManualWorkspaceScope } from '../src/main/chat-workspace-scope.js';
import { rawPromises } from '../src/main/rawfs.js';
import { getLog } from '../src/main/logger.js';
// @ts-expect-error Standalone JavaScript gateway.
import { createGateway } from '../extras/gemini-preview/gateway.mjs';
import { defaultConfig, getConfig, initConfigPath, saveConfig } from '../src/main/config.js';
import { lastRequestAt, startMcpServer, type McpEndpoint } from '../src/main/mcp/server.js';
import { createGeminiWorkspaceCore } from '../src/main/gemini-connection.js';
import { buildServer, lastToolCallAt } from '../src/main/mcp/tools.js';
// @ts-expect-error Standalone JavaScript client shared with the Windows connector.
import { createLocalSession } from '../extras/gemini-preview/local-session.mjs';

let dir: string;
let primary: McpEndpoint;
let inner: Awaited<ReturnType<typeof createGeminiWorkspaceCore>>;
let chat: ReturnType<typeof createLocalSession>;

beforeEach(async () => {
  dir = await realpath(await mkdtemp(path.join(tmpdir(), 'comgu-gemini-test-')));
  const roots = ['chosen', 'other'].map(name => ({ name, path: path.join(dir, name) }));
  for (const root of roots) {
    await mkdir(root.path);
    await writeFile(path.join(root.path, 'note.txt'), root.name + '-demo\n');
  }
  initConfigPath(dir);
  const cfg = defaultConfig();
  await saveConfig({ ...cfg, roots, readOnly: false });
  primary = await startMcpServer(() => ({
    roots, caps: { ...cfg.capabilities, read: true, command: true, search: true },
    readOnly: false, sessionTools: false, agentTools: false
  }));
  chat = createLocalSession({ resolveEndpoint: async () => primary.url });
});

async function connectWorkspace() {
  inner = await createGeminiWorkspaceCore('chosen');
  return inner.workspaceCore;
}

afterEach(async () => {
  clearManualWorkspaceScope();
  await inner?.close();
  await primary?.stop();
  await rm(dir, { recursive: true, force: true });
});

const names = (tools: {name:string}[]) => tools.map(({ name }) => name);
const geminiTools = ['read', 'view_image', 'apply_patch', 'files_patch_v1', 'exec_command', 'write_stdin'];
test.each(['gemini','chatgpt'])('discovery is independent when %s connects first', async first => {
  const workspace = await connectWorkspace();
  if (first === 'gemini') expect(names(await workspace.listTools())).toEqual(geminiTools);
  const gpt = names(await chat.listTools());
  expect(gpt).toContain('exec_command');
  expect(gpt).toContain('apply_patch');
  expect(gpt).toContain('files_patch_v1');
  expect(gpt).toContain('run_project_task');
  expect(gpt).not.toContain('find');
  const scoped = names(await workspace.listTools());
  expect(scoped).toEqual(geminiTools);
});
test('Gemini does not count as ChatGPT connection or activity', async () => {
  const workspace = await connectWorkspace();
  await workspace.callTool('read', { paths: ['/chosen/note.txt'] });
  expect(lastRequestAt('core')).toBeNull();
  expect(lastToolCallAt('core')).toBeNull();
  expect(lastToolCallAt()).toBeNull();
});
test('a yielded Gemini command returns the terminal handle in text so write_stdin can continue it', async () => {
  const workspace = await connectWorkspace();
  await writeFile(path.join(dir, 'chosen', 'wait.cjs'), `
    const fs = require('node:fs');
    const poll = setInterval(() => {
      if (fs.existsSync('release.txt')) { clearInterval(poll); process.stdout.write('released'); }
    }, 25);
    setTimeout(() => process.exit(2), 15000).unref();
  `);
  const started = await workspace.callTool('exec_command', { cmd: 'node wait.cjs', yield_time_ms: 250 });
  expect(started.isError ?? false).toBe(false);
  const text = started.content[0].text;
  const handle = text.match(/Terminal handle: ([0-9a-f-]{36})/)?.[1];
  expect(handle).toBeTruthy();
  const sessionId = Number(text.match(/Process running with session ID (\d+)/)?.[1]);
  expect(Number.isInteger(sessionId)).toBe(true);
  await writeFile(path.join(dir, 'chosen', 'release.txt'), '1');
  let polled = await workspace.callTool('write_stdin', {
    session_id: sessionId, terminal_handle: handle, yield_time_ms: 1000
  });
  expect(polled.isError ?? false).toBe(false);
  expect(polled.content[0].text).toContain('released');
  expect(polled.content[0].text).toContain('Terminal handle: ' + handle);
  for (let attempt = 0; attempt < 20 && !polled.content[0].text.includes('Process exited with code 0'); attempt++) {
    polled = await workspace.callTool('write_stdin', {
      session_id: sessionId, terminal_handle: handle, yield_time_ms: 250
    });
  }
  expect(polled.content[0].text).toContain('Process exited with code 0');
});
test('opening Gemini preserves an already healthy ChatGPT endpoint', async () => {
  await chat.listTools();
  const before = lastRequestAt('core');
  expect(before).not.toBeNull();
  await connectWorkspace();
  expect(lastRequestAt('core')).toBe(before);
});
test('the file handlers use the selected root rather than the complete host config', async () => {
  await saveConfig({ ...getConfig(), capabilities: { ...getConfig().capabilities, command: false } });
  const workspace = await connectWorkspace();
  expect(JSON.stringify(await workspace.callTool('read', { paths: ['/chosen/note.txt'] }))).toContain('chosen-demo');
  const other = await workspace.callTool('read', { paths: ['/other/note.txt'] });
  expect(JSON.stringify(other)).not.toContain('other-demo');
  const found = await workspace.callTool('find', { query: 'note.txt' });
  expect(JSON.stringify(found)).toContain('/chosen/note.txt');
  expect(JSON.stringify(found)).not.toContain('/other/note.txt');
  const native = await workspace.callTool('read', { paths: [path.join(dir, 'other', 'note.txt')] });
  expect(JSON.stringify(native)).not.toContain('other-demo');
  const patch = await workspace.callTool('files_patch_v1', editArgs('other-demo', 'new-text', '/other/note.txt'));
  expect(patch.isError).toBe(true);
  setManualWorkspaceScope(getConfig().roots, { primaryRoot: 'other', sharedRoots: [] });
  const updated = await workspace.callTool('files_patch_v1', editArgs('chosen-demo', 'new-text'));
  expect(updated.isError ?? false).toBe(false);
  expect(await readFile(path.join(dir, 'chosen', 'note.txt'), 'utf8')).toBe('new-text\n');
  expect(await readFile(path.join(dir, 'other', 'note.txt'), 'utf8')).toBe('other-demo\n');
});

function digest(text: string | Buffer) {
  return createHash('sha256').update(text).digest('hex');
}

function editArgs(before: string, after: string, file = 'note.txt', original = before + '\n') {
  return { path: file, expected_sha256: digest(original), patch: { old_text: before, new_text: after } };
}

function update(file: string, before: string, after: string) {
  return { patch: ['*** Begin Patch', '*** Update File: ' + file, '@@', '-' + before, '+' + after, '*** End Patch'].join('\n') };
}

test('simultaneous GPT and Gemini updates cannot both acknowledge the same old text', async () => {
  const workspace = await connectWorkspace();
  const file = path.join(dir, 'chosen', 'note.txt');
  // Stop the GPT update at its last write (after verification), then edit from Gemini.
  let announce!: () => void;
  let resume!: () => void;
  const paused = new Promise<void>(resolve => { announce = resolve; });
  const wait = new Promise<void>(resolve => { resume = resolve; });
  const write = rawPromises.writeFile.bind(rawPromises);
  const spy = vi.spyOn(rawPromises, 'writeFile').mockImplementation(async (target, content, options) => {
    if (target === file && content === 'gpt-update\n') {
      announce();
      await wait;
    }
    return write(target, content, options);
  });
  const gpt = chat.callTool('apply_patch', update('/chosen/note.txt', 'chosen-demo', 'gpt-update'));
  try {
    await Promise.race([paused, gpt.then(() => { throw new Error('GPT did not reach the write'); })]);
    const gemini = await workspace.callTool('files_patch_v1', editArgs('chosen-demo', 'gemini-update'));
    expect(gemini.isError).toBe(true);
    expect(JSON.stringify(gemini)).toContain('PATCH_CONFLICT');
    await writeFile(path.join(dir, 'chosen', 'independent.txt'), 'other\n');
    const independent = await workspace.callTool('files_patch_v1', editArgs('other', 'other-edit', 'independent.txt'));
    expect(independent.isError ?? false).toBe(false);
  } finally {
    resume();
    spy.mockRestore();
    await gpt;
  }
  expect((await gpt).isError ?? false).toBe(false);
  expect(await readFile(file, 'utf8')).toBe('gpt-update\n');
  const followup = await workspace.callTool('files_patch_v1', editArgs('gpt-update', 'followup'));
  expect(followup.isError ?? false).toBe(false);
  expect(await readFile(file, 'utf8')).toBe('followup\n');
});

test('authenticated gateway does not re-list on dispatch; rejects stale tools and direct shell calls', async () => {
  const core = await connectWorkspace();
  const issuer = 'https://workspace.example.test';
  const redirect = 'https://oauth-redirect.googleusercontent.com/r/fixture';
  const list = vi.spyOn(core, 'listTools');
  const dispatched = vi.spyOn(core, 'callTool');
  const events: string[] = [];
  const { app, pairing } = await createGateway({
    onWorkspaceActivity: (message: string) => events.push(message),
    issuer, db: path.join(dir, 'oauth.json'), workspaceCore: core, workspaceGrant: inner.workspaceGrant
  });
  app.listen(0, '127.0.0.1');
  await once(app, 'listening');
  try {
    const { pin, client, secret } = await pairing.arm({ manual: true });
    const verifier = randomBytes(32).toString('base64url');
    const request = {
      client, redirect, state: 'test', resource: issuer + '/mcp', method: 'S256',
      challenge: createHash('sha256').update(verifier).digest('base64url')
    };
    const code = await pairing.authorize(request, pin);
    const { access_token } = await pairing.exchange({ ...request, code, secret, verifier });
    const rpc = async (method: string, params: object = {}) => {
      const response = await fetch('http://127.0.0.1:' + app.address().port + '/mcp', {
        method: 'POST', headers: { 'content-type': 'application/json', authorization: 'Bearer ' + access_token },
        body: JSON.stringify({ jsonrpc: '2.0', id: 'fixture-request', method, params })
      });
      return { status: response.status, body: await response.json() };
    };
    const tools = (await rpc('tools/list')).body.result.tools;
    expect(names(tools)).toEqual(['read', 'view_image', 'apply_patch', 'files_patch_v1', 'exec_command', 'write_stdin']);
    expect(tools.find((tool: { name: string }) => tool.name === 'files_patch_v1').annotations.readOnlyHint).toBe(false);
    for (let i = 0; i < 3; i++) {
      const read = await rpc('tools/call', { name: 'read', arguments: { paths: ['/chosen/note.txt'] } });
      expect(JSON.stringify(read.body)).toContain('chosen-demo');
    }
    const edit = { name: 'files_patch_v1', arguments: editArgs('chosen-demo', 'changed') };
    expect((await rpc('tools/call', edit)).body.result.isError ?? false).toBe(false);
    expect(await readFile(path.join(dir, 'chosen', 'note.txt'), 'utf8')).toBe('changed\n');
    expect(list).toHaveBeenCalledTimes(1);
    await saveConfig({ ...getConfig(), readOnly: true });
    expect(names((await rpc('tools/list')).body.result.tools)).toEqual(['read', 'view_image']);
    for (const name of ['files_patch_v1', 'apply_patch', 'exec_command', 'write_stdin', 'computer', 'session', 'agents']) {
      const response = await rpc('tools/call', { name, arguments: {} });
      expect(response.body.error.code).toBe(-32602);
    }
    expect(dispatched).toHaveBeenCalledTimes(4);
    expect(events).toContain('tools/list: read, view_image, apply_patch, files_patch_v1, exec_command, write_stdin');
    expect(events).toContain('#4 files_patch_v1 received');
    expect(events).toContain('#4 files_patch_v1 core completed');
    expect(events).toContain('#5 files_patch_v1 denied');
    for (const privateValue of [access_token, secret, pin, 'note.txt', 'chosen-demo', 'changed', 'fixture-request']) {
      expect(events.join(' ')).not.toContain(privateValue);
    }
    const stale = (await rpc('tools/call', { name: 'apply_patch', arguments: update('note.txt', 'changed', 'forbidden') })).body;
    expect(stale.error.code).toBe(-32602);
    expect(dispatched).toHaveBeenCalledTimes(4);
    await pairing.revoke();
    expect((await rpc('tools/list')).status).toBe(401);
    expect(JSON.stringify(getLog())).not.toContain(access_token);
  } finally {
    app.closeAllConnections();
    app.close();
  }
});

test('a read-only grant never widens and disabling its root requires new approval', async () => {
  await saveConfig({ ...getConfig(), readOnly: true });
  const workspace = await connectWorkspace();
  expect(names(await workspace.listTools())).toEqual(['read', 'view_image', 'find']);
  await saveConfig({ ...getConfig(), readOnly: false });
  expect(names(await workspace.listTools())).toEqual(['read', 'view_image']);
  const roots = getConfig().roots;
  await saveConfig({ ...getConfig(), roots: roots.map(r => ({ ...r, enabled: r.name !== 'chosen' })) });
  const read = () => workspace.callTool('read', { paths: ['/chosen/note.txt'] });
  expect((await read()).isError).toBe(true);
  await saveConfig({ ...getConfig(), roots });
  expect((await read()).isError).toBe(true);
});

test('Gemini text routes reject image decoding and redact failed input from local logs', async () => {
  const workspace = await connectWorkspace();
  const name = 'fixture-private-file-name.png';
  await writeFile(path.join(dir, 'chosen', name), 'not an image');
  const response = await workspace.callTool('read', { paths: ['/chosen/' + name] });
  expect(response.isError).toBe(true);
  expect(JSON.stringify(response)).toContain('text only');
  expect(JSON.stringify(getLog())).not.toContain(name);
});

test('versioned patch uses the exact raw-byte hash from a ranged read and preserves BOM, CRLF and Unicode', async () => {
  const workspace = await connectWorkspace();
  const file = path.join(dir, 'chosen', 'note.txt');
  const original = '\ufefffirst\r\nไทยρ\r\nthird\r\n';
  await writeFile(file, original);
  const read = await workspace.callTool('read', { paths: ['/chosen/note.txt'], start_line: 2, end_line: 2 });
  expect(read.content[0].text).toContain('sha256: ' + digest(original));
  expect(read.content[0].text).not.toContain('first');
  const args = editArgs('ไทยρ', 'ไทยπ\nfourth', 'note.txt', original);
  const expected = '\ufefffirst\r\nไทยπ\r\nfourth\r\nthird\r\n';
  const applied = await workspace.callTool('files_patch_v1', args);
  expect(applied.structuredContent).toEqual({ status: 'updated', path: 'note.txt', sha256: digest(expected) });
  expect(applied.content[0].text).toContain(digest(expected));
  expect(await readFile(file, 'utf8')).toBe(expected);
  // Old text still exists. A stale hash alone must fail before the match.
  const stale = await workspace.callTool('files_patch_v1', editArgs('first', 'changed', 'note.txt', original));
  expect(stale.isError).toBe(true);
  expect(stale.content[0].text).toContain('PATCH_CONFLICT');
  expect(await readFile(file, 'utf8')).toBe(expected);
});

test('declines non-relative or ambiguous edits, malformed input, binary, unsafe aliases and legacy operations', async () => {
  const workspace = await connectWorkspace();
  const root = path.join(dir, 'chosen');
  const valid = editArgs('chosen-demo', 'changed');
  const deny = async (args: object) => {
    const result = await workspace.callTool('files_patch_v1', args);
    expect(result.isError, JSON.stringify(args).slice(0, 120)).toBe(true);
  };
  for (const invalid of ['../other/note.txt', '/chosen/note.txt', 'C:\\note.txt', 'C:/note.txt', './note.txt', 'missing.txt']) {
    await deny({ ...valid, path: invalid });
  }
  await deny({ path: valid.path, patch: valid.patch });
  await deny({ ...valid, expected_sha256: 'not-a-digest' });
  await deny({ ...valid, move: 'elsewhere' });
  await deny({ ...valid, patch: update('note.txt', 'chosen-demo', 'changed').patch });
  await deny(editArgs('chosen-demo', '\0not text'));
  await deny(editArgs('chosen-demo', 'ก'.repeat(16000)));
  const file = path.join(root, 'note.txt');
  expect(await readFile(file, 'utf8')).toBe('chosen-demo\n');
  const linked = path.join(root, 'linked.txt');
  await link(file, linked);
  await deny(valid);
  await rm(linked);
  for (const original of [Buffer.from('chosen-demo\0'), Buffer.from([0xff, 65]), Buffer.from('chosen-demochosen-demo')]) {
    await writeFile(file, original);
    await deny({ ...valid, expected_sha256: digest(original) });
    expect(await readFile(file)).toEqual(original);
  }
  await expect(readFile(path.join(root, 'missing.txt'))).rejects.toMatchObject({ code: 'ENOENT' });
  expect(await readFile(path.join(dir, 'other', 'note.txt'), 'utf8')).toBe('other-demo\n');
});

test('Gemini write tools follow the same host permissions as GPT Core', async () => {
  const config = getConfig();
  await saveConfig({ ...config, capabilities: { ...config.capabilities, edit: false, create: false, move: false, deleteFile: false } });
  const workspace = await connectWorkspace();
  expect(names(await workspace.listTools())).toEqual(['read', 'view_image', 'exec_command', 'write_stdin']);
  await inner.close();
  await saveConfig(config);
  const restored = await connectWorkspace();
  expect(names(await restored.listTools())).toEqual(['read', 'view_image', 'apply_patch', 'files_patch_v1', 'exec_command', 'write_stdin']);
  await inner.close();
  await saveConfig({ ...config, capabilities: { ...config.capabilities, read: false } });
  const noRead = await connectWorkspace();
  expect(names(await noRead.listTools())).not.toContain('files_patch_v1');
  expect(names(await noRead.listTools())).toContain('apply_patch');
});

test('a capped read hashes the complete stream rather than the displayed excerpt', async () => {
  const workspace = await connectWorkspace();
  const source = 'Line 1\n' + 'payload\n'.repeat(18000);
  await writeFile(path.join(dir, 'chosen', 'note.txt'), source);
  const read = await workspace.callTool('read', { paths: ['/chosen/note.txt'], max_bytes: 100 });
  expect(read.content[0].text).toContain('sha256: ' + digest(source));
  expect(read.content[0].text).toContain('output cap reached');
});

test('workspace read and find stay inside the private JSON response cap, with actionable refusals', async () => {
  await saveConfig({ ...getConfig(), capabilities: { ...getConfig().capabilities, command: false } });
  const workspace = await connectWorkspace();
  const file = path.join(dir, 'chosen', 'note.txt');
  const source = ('match' + '"\\'.repeat(146) + '\n').repeat(600);
  await writeFile(file, source);
  const read = await workspace.callTool('read', { paths: ['note.txt'] });
  expect(read.isError ?? false).toBe(false);
  expect(read.content[0].text).toContain('sha256: ' + digest(source));
  expect(read.content[0].text).toMatch(/continue with start_line=[1-9]\d+/);
  expect(Buffer.byteLength(JSON.stringify(read))).toBeLessThan(128 * 1024);
  const find = await workspace.callTool('find', { path: 'note.txt', mode: 'content', query: 'match', max_results: 500 });
  expect(find.isError).toBe(true);
  expect(find.content[0].text).toContain('max_results');
  for (const source of ['x'.repeat(160_000), '"'.repeat(90_000), 'abc\0xyz']) {
    await writeFile(file, source);
    const error = await workspace.callTool('read', { paths: ['note.txt'] });
    expect(error.isError).toBe(true);
    expect(error.content[0].text).not.toContain('exec_command');
    expect(error.content[0].text).toMatch(/48 KiB|text only/);
  }
  expect((await workspace.callTool('read', { paths: ['/chosen'] })).isError).toBe(true);
});

test('revoking live permission while the target is open prevents commit', async () => {
  const workspace = await connectWorkspace();
  const file = path.join(dir, 'chosen', 'note.txt');
  const original = rawPromises.open.bind(rawPromises);
  let revoked = false;
  const spy = vi.spyOn(rawPromises, 'open').mockImplementation(async (target, flags, mode) => {
    const handle = await original(target, flags, mode);
    if (target === file && !revoked) {
      revoked = true;
      await saveConfig({ ...getConfig(), readOnly: true });
    }
    return handle;
  });
  try {
    const denied = await workspace.callTool('files_patch_v1', editArgs('chosen-demo', 'changed'));
    expect(revoked).toBe(true);
    expect(denied.isError).toBe(true);
    expect(denied.content[0].text).toContain('TOOL_DISABLED');
    expect(await readFile(file, 'utf8')).toBe('chosen-demo\n');
  } finally {
    spy.mockRestore();
  }
});

test.each(['in-place editor save', 'read-only change', 'grant closure'])('protects against %s during the final workspace check', async event => {
  await connectWorkspace();
  const original = inner.workspaceGrant;
  const file = path.join(dir, 'chosen', 'note.txt');
  let checks = 0;
  const workspaceGrant = {
    ...original,
    async requireTool(name: string) {
      // First check: dispatch. Second check: after opening the target, before commit.
      const authorized = await original.requireTool(name);
      if (++checks === 2) {
        if (event === 'in-place editor save') await writeFile(file, 'editor-save\n');
        else if (event === 'read-only change') await saveConfig({ ...getConfig(), readOnly: true });
        else original.invalidate();
      }
      return authorized;
    }
  };
  const handler = createMcpHandler(() => buildServer({
    roots: [original.root], workspaceGrant, runtimeProfile: 'cli',
    caps: { ...getConfig().capabilities, command: false }, readOnly: false,
    sessionTools: false, agentTools: false
  }, 'core'));
  try {
    const workspace = createLocalSession({ localHandler: handler });
    const result = await workspace.callTool('files_patch_v1', editArgs('chosen-demo', 'changed'));
    expect(checks).toBeGreaterThanOrEqual(2);
    if (event !== 'in-place editor save') {
      expect(result.isError).toBe(true);
      expect(result.content[0].text).toContain('TOOL_DISABLED');
      expect(await readFile(file, 'utf8')).toBe('chosen-demo\n');
      return;
    }
    expect(await readFile(file, 'utf8')).toBe('editor-save\n');
    expect(result.isError).toBe(true);
    expect(result.content[0].text).toContain('PATCH_CONFLICT');
    const retry = await workspace.callTool('files_patch_v1', editArgs('editor-save', 'confirmed'));
    expect(retry.isError ?? false).toBe(false);
    expect(await readFile(file, 'utf8')).toBe('confirmed\n');
  } finally {
    await handler.close();
  }
});

test('partial I/O failure restores the pre-edit bytes and releases the path claim', async () => {
  const workspace = await connectWorkspace();
  const file = path.join(dir, 'chosen', 'note.txt');
  const original = rawPromises.open.bind(rawPromises);
  const spy = vi.spyOn(rawPromises, 'open').mockImplementation(async (target, flags, mode) => {
    const handle = await original(target, flags, mode);
    if (target === file) {
      const write = handle.write.bind(handle);
      vi.spyOn(handle, 'write').mockImplementationOnce(async () => {
        await write(Buffer.from('chX'), 0, 3, 0);
        throw new Error('fixture I/O interruption');
      });
    }
    return handle;
  });
  try {
    const failed = await workspace.callTool('files_patch_v1', editArgs('chosen-demo', 'chXnged'));
    expect(failed.isError).toBe(true);
    expect(failed.content[0].text).toContain('original content verified');
    expect(await readFile(file, 'utf8')).toBe('chosen-demo\n');
  } finally {
    spy.mockRestore();
  }
  expect((await workspace.callTool('files_patch_v1', editArgs('chosen-demo', 'changed'))).isError ?? false).toBe(false);
});

test('relative glob and find use the approved folder with no ChatGPT cwd', async () => {
  await saveConfig({ ...getConfig(), capabilities: { ...getConfig().capabilities, command: false } });
  const workspace = await connectWorkspace();
  const src = path.join(dir, 'chosen', 'src');
  await mkdir(src);
  await writeFile(path.join(src, 'demo.txt'), 'file-content');
  const glob = await workspace.callTool('read', { paths: ['src/*.txt', '*.txt'] });
  expect(glob.content[0].text).toContain('file-content');
  expect(glob.content[0].text).toContain('chosen-demo');
  const found = await workspace.callTool('find', { path: 'src', query: 'demo' });
  expect(found.content[0].text).toContain('/chosen/src/demo.txt');
});

test('a save replacing the path during sync cannot be acknowledged or undone by the old descriptor', async () => {
  const workspace = await connectWorkspace();
  const file = path.join(dir, 'chosen', 'note.txt');
  const original = rawPromises.open.bind(rawPromises);
  const spy = vi.spyOn(rawPromises, 'open').mockImplementation(async (target, flags, mode) => {
    const handle = await original(target, flags, mode);
    if (target === file) {
      const sync = handle.sync.bind(handle);
      vi.spyOn(handle, 'sync').mockImplementationOnce(async () => {
        await sync();
        await rawPromises.rename(file, file + '.old');
        await writeFile(file, 'editor-content\n');
      });
    }
    return handle;
  });
  try {
    const result = await workspace.callTool('files_patch_v1', editArgs('chosen-demo', 'changed'));
    expect(result.isError).toBe(true);
    expect(result.content[0].text).toContain('PATCH_UNCONFIRMED');
    expect(await readFile(file, 'utf8')).toBe('editor-content\n');
  } finally {
    spy.mockRestore();
  }
});
