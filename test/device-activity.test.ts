import { promises as fs } from 'node:fs';
import path from 'node:path';
import { afterAll, beforeAll, expect, it, vi } from 'vitest';
import { unifiedExecManager } from '../src/main/codex/manager.js';
import { defaultConfig, initConfigPath, saveConfig } from '../src/main/config.js';
import { commandPreview, createDeviceAction } from '../src/main/device-activity.js';
import { formatLogAsJson, formatLogForClipboard, getLog, logInfo, onLog } from '../src/main/logger.js';
import { startMcpServer, type McpEndpoint } from '../src/main/mcp/server.js';
import { makeTempDir, removeTempDir } from './helpers.js';

let home = '';
let dir = '';
let endpoint: McpEndpoint;
let requestId = 0;
beforeAll(async () => {
  home = await makeTempDir('comgu-device-activity-');
  dir = path.join(home, 'workspace');
  await fs.mkdir(dir);
  initConfigPath(home);
  const config = defaultConfig();
  const roots = [{ name: 'workspace', path: dir }];
  const caps = { ...config.capabilities, command: true, create: true };
  await saveConfig({ ...config, capabilities: caps, roots, readOnly: false });
  endpoint = await startMcpServer(() => ({
    roots, caps, readOnly: false, sessionTools: false, agentTools: false, runtimeProfile: 'desktop-app'
  }));
});
afterAll(async () => {
  await endpoint?.stop();
  await unifiedExecManager.terminateAllProcesses();
  if (home) await removeTempDir(home);
});

async function call(name: string, args: Record<string, unknown>) {
  const response = await fetch(endpoint.urls.core, {
    method: 'POST',
    headers: { 'content-type': 'application/json', accept: 'application/json, text/event-stream',
      'x-request-id': 'wfr_not_an_agent_identity' },
    body: JSON.stringify({ jsonrpc: '2.0', id: ++requestId, method: 'tools/call', params: { name, arguments: args } })
  });
  expect(response.status).toBe(200);
  const body = await response.text();
  return JSON.parse(body.split(/\r?\n/).find(line => line.startsWith('data:'))?.slice(5) ?? body).result;
}

const events = () => getLog().flatMap(entry => entry.deviceAction ? [entry.deviceAction] : []);
const afterEvent = (last: number) => events().filter(e => e.id > last);

it('links a real shell start to a later nonzero exit even when no client polls the yielded process', async () => {
  const last = events().at(-1)?.id ?? 0;
  await fs.writeFile(path.join(dir, 'wait.cjs'), `
    const fs = require('node:fs');
    fs.writeFileSync('ready.txt', 'fixture-ready');
    const poll = setInterval(() => {
      if (fs.existsSync('release.txt')) {
        clearInterval(poll);
        fs.writeFileSync('released.txt', 'fixture-released');
        process.stdout.write('testOutputNotForActivity');
        process.exitCode = 4;
      }
    }, 25);
    setTimeout(() => process.exit(3), 12000).unref();
  `);
  try {
    const reply = await call('exec_command', {
      cmd: 'node wait.cjs testArgNotForActivity', workdir: '/workspace', login: false, yield_time_ms: 250,
      // PowerShell -Command maps a final native failure to 1 without an explicit exit.
      // This test is about the shell exit receipt, so use a shell that preserves 4.
      ...(process.platform === 'win32' ? {
        shell: path.join(process.env.SystemRoot ?? 'C:\\Windows', 'System32', 'cmd.exe')
      } : {})
    });
    expect(typeof reply.structuredContent.session_id).toBe('number');
    expect(formatLogForClipboard()).not.toContain(' -> ' + reply.structuredContent.session_id);
    const beforeExit = afterEvent(last);
    expect(beforeExit).toHaveLength(1);
    const started = beforeExit[0]!;
    expect(started).toMatchObject({ action: 'exec_command', phase: 'running', source: 'core', requested: 'node' });
    expect(started).not.toHaveProperty('actor');
    expect(started).not.toHaveProperty('changedFiles');
    for (let i = 0; i < 501; i++) logInfo('fixture system noise ' + i);
    expect(JSON.parse(formatLogAsJson('device'))).toMatchObject([{ deviceAction: { id: started.id, phase: 'running' } }]);
    expect(formatLogForClipboard('device')).not.toContain('system noise');
    await vi.waitFor(async () => expect(await fs.readFile(path.join(dir, 'ready.txt'), 'utf8')).toBe('fixture-ready'));
    await fs.writeFile(path.join(dir, 'release.txt'), '');
    await vi.waitFor(() => expect(afterEvent(last)).toMatchObject([
      { id: started.id, phase: 'exited', exitCode: 4, startedAt: started.startedAt, elapsedMs: expect.any(Number) }
    ]), { timeout: 6000 });
    expect(await fs.readFile(path.join(dir, 'released.txt'), 'utf8')).toBe('fixture-released');
    for (const rendered of [JSON.stringify(getLog()), formatLogAsJson(), formatLogForClipboard()])
      for (const privateValue of ['testOutputNotForActivity', 'testArgNotForActivity', 'wfr_not_an_agent_identity',
        reply.structuredContent.terminal_handle ?? 'fixture_no_handle'])
        expect(rendered).not.toContain(privateValue);
  } finally {
    await unifiedExecManager.terminateAllProcesses();
  }
});

it('reports a refusal before an invalid workdir spawns anything without returning launcher details in Activity', async () => {
  const last = events().at(-1)?.id ?? 0;
  const reply = await call('exec_command', {
    cmd: 'node testDeniedArgument', workdir: '/workspace/testSensitiveDirectory', login: false
  });
  expect(reply.isError).toBe(true);
  expect(afterEvent(last)).toMatchObject([{ action: 'exec_command', phase: 'not_started', source: 'core' }]);
  const audit = JSON.stringify(getLog().slice(-5));
  expect(audit).not.toContain('testSensitiveDirectory');
  expect(audit).not.toContain('testDeniedArgument');
});

it('states a file change only when the patch execution has observed it, without copying the path or content', async () => {
  const last = events().at(-1)?.id ?? 0;
  const file = 'testPrivateFilename.txt';
  const patch = ['*** Begin Patch', '*** Add File: /workspace/' + file, '+testContentNotForActivity', '*** End Patch'].join('\n');
  const transitions: Array<{ id: number; phase: string }> = [];
  const unsub = onLog(entry => { if (entry.deviceAction) transitions.push(entry.deviceAction); });
  try {
    const reply = await call('apply_patch', { patch });
    expect(reply.isError).not.toBe(true);
  } finally { unsub(); }
  expect(await fs.readFile(path.join(dir, file), 'utf8')).toContain('testContentNotForActivity');
  expect(afterEvent(last)).toMatchObject([{ action: 'apply_patch', phase: 'completed', changedFiles: 1 }]);
  expect(transitions).toMatchObject([
    { phase: 'running', id: last + 1 }, { phase: 'completed', id: last + 1, changedFiles: 1 }
  ]);
  for (const exported of [formatLogAsJson(), formatLogForClipboard()]) {
    expect(exported).not.toContain(file);
    expect(exported).not.toContain('testContentNotForActivity');
  }
});


it.each([
  ['git status --porcelain', 'git status'],
  ['npm run arbitraryPrivateScriptName', 'npm run'],
  ['node script.cjs objectTokenValue', 'node'],
  ['arbitraryExeName argument', undefined],
  ['git status; another command', undefined],
  ['git status && another command', undefined],
  ['git status | another command', undefined],
  ['git status > file', undefined],
  ['node $secret', undefined],
  ["& 'C:\\private\\script.exe'", undefined]
] as const)('exposes only safe operation vocabulary from %s', (command, expected) => {
  expect(commandPreview(command)).toBe(expected);
});

it('does not turn a lost exit into success and lets later observed signal replace uncertainty for the same id', () => {
  const recorder = createDeviceAction('core', 'exec_command', { cmd: 'node hidden.js' })!;
  recorder.observeProcess({ phase: 'launch_unconfirmed', shell: 'powershell', launcher: 'sandbox' });
  const id = events().at(-1)!.id;
  recorder.finish(false);
  expect(events().at(-1)).toMatchObject({ id, phase: 'launch_unconfirmed' });
  recorder.observeProcess({ phase: 'running', shell: 'powershell', launcher: 'sandbox' });
  recorder.observeProcess({ phase: 'unknown' });
  expect(events().at(-1)).toMatchObject({ id, phase: 'unknown', launcher: 'sandbox' });
  expect(events().at(-1)).not.toHaveProperty('exitCode');
  recorder.observeProcess({ phase: 'exited', exitCode: null, signal: 'SIGTERM' });
  expect(events().filter(entry => entry.id === id)).toMatchObject([{ id, phase: 'exited', signal: 'SIGTERM' }]);
  expect(formatLogForClipboard('device')).not.toContain('hidden.js');
});

it('keeps virtual image names out of both Device and legacy Activity diagnostics', async () => {
  const privateFile = 'fixtureActivityImagePath.png';
  await fs.writeFile(path.join(dir, privateFile), Buffer.from(
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=', 'base64'));
  const reply = await call('view_image', { path: '/workspace/' + privateFile });
  expect(reply.isError).not.toBe(true);
  expect(reply.content[0].type).toBe('image');
  for (const scope of ['all','device'] as const) {
    expect(formatLogAsJson(scope)).not.toContain(privateFile);
    expect(formatLogForClipboard(scope)).not.toContain(privateFile);
  }
});
