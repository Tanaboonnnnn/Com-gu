import { promises as fs } from 'node:fs';
import path from 'node:path';
import { afterAll, beforeAll, expect, it, vi } from 'vitest';
import { defaultConfig, getConfig, initConfigPath, saveConfig } from '../src/main/config.js';
import { startMcpServer, type McpEndpoint } from '../src/main/mcp/server.js';
import * as optional from '../src/main/mcp/optional-runtime.js';
import { IDENTITY_EVIDENCE_MS } from '../src/main/mcp/kernel.js';
import { unifiedExecManager } from '../src/main/codex/manager.js';
import { HeadTailBuffer } from '../src/main/codex/head-tail-buffer.js';
import { resetExecOwnershipForTests } from '../src/main/codex/ownership.js';
import { formatLogAsJson } from '../src/main/logger.js';
import { clearManualWorkspaceScope, setManualWorkspaceScope } from '../src/main/chat-workspace-scope.js';
import { makeTempDir, removeTempDir } from './helpers.js';

let home: string;
let endpoint: McpEndpoint;
let n = 0;
beforeAll(async () => {
  home = await makeTempDir('comgu-browserless-');
  await fs.mkdir(path.join(home, 'approved'));
  await connect(home);
});
async function connect(profile: string) {
  initConfigPath(profile);
  const dir = path.join(home, 'approved');
  const config = defaultConfig();
  const roots = [{ name: 'workspace', path: dir }];
  const caps = { ...config.capabilities, read: true, create: true, command: true };
  await saveConfig({ ...config, capabilities: caps, roots, readOnly: false,
    sessions: { ...config.sessions, record: false }, multiAgent: { ...config.multiAgent, enabled: false } });
  endpoint = await startMcpServer(() => ({
    roots, caps: { ...caps, command: getConfig().capabilities.command }, readOnly: false, sessionTools: false, agentTools: false
  }));
}
afterAll(async () => {
  await endpoint?.stop();
  await unifiedExecManager.terminateAllProcesses();
  resetExecOwnershipForTests();
  if (home) await removeTempDir(home);
});

async function request(name: string, args: Record<string, unknown>, header = true, denied = false, signal?: AbortSignal) {
  const id = ++n;
  const start = performance.now();
  const response = await fetch(endpoint.urls.core, {
    method: 'POST', signal,
    headers: { 'content-type': 'application/json', accept: 'application/json, text/event-stream',
      ...(header ? { 'x-request-id': `wfr_fixture_${id}/attempt` } : {}) },
    body: JSON.stringify({ jsonrpc: '2.0', id, method: 'tools/call', params: { name, arguments: args } })
  });
  const body = await response.text();
  const ms = Math.round((performance.now() - start) * 100) / 100;
  expect(response.status).toBe(200);
  const message = JSON.parse(body.split(/\r?\n/).find(line => line.startsWith('data:'))?.slice(5) ?? body);
  expect(message.result?.isError === true || !!message.error).toBe(denied);
  return { ms, data: message.result?.structuredContent, text: message.result?.content?.[0]?.text as string };
}
const patch = (name: string) => ({ patch: ['*** Begin Patch', `*** Add File: /workspace/${name}.txt`, '+fixture', '*** End Patch'].join('\n') });
const unknown = { session_id: 4321, mode: 'status', status_handle: '11111111-1111-4111-8111-111111111111' };

it('never waits for a missing browser on an absolute patch or an unowned status query', async () => {
  const wait = vi.spyOn(optional, 'awaitFreshCallOrigin').mockResolvedValue(null);
  try {
    await request('apply_patch', patch('one'));
    expect(await fs.readFile(path.join(home, 'approved', 'one.txt'), 'utf8')).toContain('fixture');
    expect((await request('write_stdin', unknown)).data.command_status).toBe('unknown');
    expect(wait).not.toHaveBeenCalled();
  } finally {
    wait.mockRestore();
  }
});

it.each(['swarmRunning', 'hasRetiredWorkerLeases', 'hasDormantWorkerLeases'] as const)(
  'fails closed without browser evidence when %s is set',
  async (fence) => {
    const active = vi.spyOn(optional, fence).mockReturnValue(true);
    const wait = vi.spyOn(optional, 'awaitFreshCallOrigin').mockResolvedValue(null);
    try {
      await request('apply_patch', patch(fence), true, true);
      await expect(fs.access(path.join(home, 'approved', fence + '.txt'))).rejects.toMatchObject({ code: 'ENOENT' });
      expect(wait).not.toHaveBeenCalled();
    } finally {
      active.mockRestore();
      wait.mockRestore();
    }
  }
);

it('keeps a yielded terminal across endpoint reconnect but not a different grant, root set or process generation', async () => {
  const folder = path.join(home, 'approved');
  const fixture = path.join(folder, 'wait.cjs');
  await fs.writeFile(fixture, `
    const fs = require('node:fs');
    fs.appendFileSync('started.txt', '1');
    const poll = setInterval(() => {
      if (fs.existsSync('release.txt')) {
        clearInterval(poll);
        process.stdout.write('resume-ok');
      }
    }, 25);
    setTimeout(() => process.exit(2), 25000).unref();
  `);
  const launch = { cmd: 'node wait.cjs', workdir: '/workspace', login: false, yield_time_ms: 250 };
  const recorded = vi.spyOn(optional, 'recordToolCall');
  try {
    const initial = await request('exec_command', launch);
    expect(typeof initial.data.terminal_handle).toBe('string');
    expect(initial.text).toContain(`Terminal handle: ${initial.data.terminal_handle}`);
    expect(initial.data.status_handle).toBeUndefined();
    const { session_id, terminal_handle } = initial.data;
    const resume = { session_id, terminal_handle, yield_time_ms: 250 };
    await vi.waitFor(async () => expect(await fs.readFile(path.join(folder, 'started.txt'), 'utf8')).toBe('1'),
      { timeout: 8_000 });
    await request('write_stdin', { session_id }, true, true);
    await request('write_stdin', { ...resume, terminal_handle: unknown.status_handle }, true, true);
    const current = getConfig();
    setManualWorkspaceScope(current.roots, { primaryRoot: 'workspace', sharedRoots: [] });
    try {
      await request('write_stdin', resume, true, true);
    } finally {
      clearManualWorkspaceScope();
    }
    await saveConfig({ ...current, roots: current.roots.map(r => ({ ...r, enabled: false })) });
    await request('write_stdin', resume, true, true);
    await saveConfig(current);
    await endpoint.stop();
    await connect(path.join(home, 'different-grant'));
    await request('write_stdin', resume, true, true);
    await endpoint.stop();
    await connect(home);
    await fs.writeFile(path.join(folder, 'release.txt'), '1');
    const result = await request('write_stdin', resume);
    expect(result.data.output).toContain('resume-ok');
    if (result.data.session_id !== undefined) {
      const terminal = await request('write_stdin', resume);
      expect(terminal.data.exit_code).toBe(0);
    } else {
      expect(result.data.exit_code).toBe(0);
    }
    expect(await fs.readFile(path.join(folder, 'started.txt'), 'utf8')).toBe('1');
    expect(formatLogAsJson().includes(terminal_handle)).toBe(false);
    expect(JSON.stringify(recorded.mock.calls).includes(terminal_handle)).toBe(false);
    await request('write_stdin', resume, true, true);
  } finally {
    recorded.mockRestore();
    await unifiedExecManager.terminateAllProcesses();
  }
});

it.each(['command', 'workspace'] as const)(
  'a disconnected poll releases its lock without draining output and rechecks queued input after %s revocation',
  async (revoked) => {
    const folder = path.join(home, 'approved');
    const ready = 'released-' + revoked;
    const script = 'blocked-' + revoked + '.cjs';
    await fs.writeFile(path.join(folder, script), `
      const timer = setInterval(() => {
        if (require('node:fs').existsSync('${ready}')) {
          clearInterval(timer);
          console.log('after-disconnect');
        }
      }, 20);
      setTimeout(() => process.exit(3), 20000).unref();
    `);
    const initial = getConfig();
    const calls = vi.spyOn(unifiedExecManager, 'writeStdin');
    const controller = new AbortController();
    try {
      const { data } = await request('exec_command', {
        cmd: 'node ' + script, workdir: '/workspace', login: false, yield_time_ms: 250
      });
      const handle = { session_id: data.session_id, terminal_handle: data.terminal_handle };
      const abandoned = request('write_stdin', { ...handle, yield_time_ms: 15_000 }, true, false, controller.signal)
        .then(() => 'unexpected response', error => error.name);
      await vi.waitFor(() => expect(calls.mock.calls.length).toBe(1), { timeout: 3000 });
      const queued = request('write_stdin', { ...handle, chars: '\u0003', yield_time_ms: 250 }, true, true);
      await vi.waitFor(() => expect(calls.mock.calls.length).toBe(2), { timeout: 3000 });
      await saveConfig(revoked === 'command'
        ? { ...initial, capabilities: { ...initial.capabilities, command: false } }
        : { ...initial, roots: initial.roots.map(r => ({ ...r, enabled: false })) });
      controller.abort();
      expect(await abandoned).toBe('AbortError');
      let result = 'revoked input still queued after disconnect';
      const done = queued.then(r => { result = r.text; }, () => { result = 'unexpected queue outcome'; });
      await vi.waitFor(() => expect(result).toContain('TERMINAL_AUTHORITY_CHANGED'), { timeout: 3000 });
      await done;
      expect(unifiedExecManager.listProcesses()).toHaveLength(1);
      await saveConfig(initial);
      await fs.writeFile(path.join(folder, ready), '1');
      expect((await request('write_stdin', handle)).data.output).toContain('after-disconnect');
    } finally {
      controller.abort();
      calls.mockRestore();
      await saveConfig(initial);
      await unifiedExecManager.terminateAllProcesses();
    }
  }, 20_000
);

it.each(['disconnect', 'revocation'])('an interactive write interrupted by %s preserves replies without repeating input', async cause => {
  const folder = path.join(home, 'approved', cause);
  await fs.mkdir(folder);
  const controller = new AbortController();
  await fs.writeFile(path.join(folder, 'interactive.cjs'), `
    const fs = require('node:fs');
    process.stdin.on('data', chunk => {
      fs.appendFileSync('received.txt', chunk.toString().trim());
      process.stdout.write('reply-early\\n');
      setTimeout(() => process.stdout.write('reply-late\\n'), 250);
    });
    const finish = setInterval(() => {
      if (fs.existsSync('finish.txt')) {
        clearInterval(finish);
        process.stdout.write('finished\\n', () => process.exit(0));
      }
    }, 25);
    setTimeout(() => process.exit(2), 20000).unref();
  `);
  const observed = vi.spyOn(HeadTailBuffer.prototype, 'pushChunk');
  try {
    const { data } = await request('exec_command', {
      cmd: 'node interactive.cjs', workdir: '/workspace/' + cause, login: false, tty: true, yield_time_ms: 250
    });
    const handle = { session_id: data.session_id, terminal_handle: data.terminal_handle };
    const disconnected = cause === 'disconnect';
    const abandoned = request('write_stdin', {
      ...handle, chars: 'once\r', yield_time_ms: disconnected ? 6_000 : 2_000
    }, true, !disconnected, controller.signal).then(response => response.text, error => error.name);
    // Wait for output to reach the manager, not merely for the client to send its input.
    await vi.waitFor(() => {
      expect(observed.mock.calls.map(([chunk]) => chunk.toString()).join('')).toContain('reply-late');
    }, { timeout: 5_000 });
    if (disconnected) {
      controller.abort();
      expect(await abandoned).toBe('AbortError');
    } else {
      setManualWorkspaceScope(getConfig().roots, { primaryRoot: 'workspace', sharedRoots: [] });
      const rejected = await abandoned;
      expect(rejected).toContain('TERMINAL_RESPONSE_INTERRUPTED');
      expect(rejected).not.toContain('reply-');
      clearManualWorkspaceScope();
    }
    const resumed = await request('write_stdin', handle, true, false, AbortSignal.timeout(3_000));
    if (process.env.COMGU_NO_PAGE_BENCH === '1') {
      console.log('recovered-poll', JSON.stringify({ cause,
        ms: resumed.ms, replies: resumed.data.output.match(/reply-/g)?.length ?? 0,
        received: await fs.readFile(path.join(folder, 'received.txt'), 'utf8')
      }));
    }
    expect(resumed.data.output).toMatch(/reply-early[\s\S]*reply-late/);
    expect(resumed.ms).toBeLessThan(3_000);
    await fs.writeFile(path.join(folder, 'finish.txt'), '1');
    // An empty poll returns the first bytes, not necessarily the PTY's exit. If
    // teardown races the natural exit, Windows starts a slow process-tree kill.
    // Consume the terminal state separately without sending any more input.
    const exitBy = AbortSignal.timeout(5_000);
    const exitStart = performance.now();
    let done = await request('write_stdin', handle, true, false, exitBy);
    let tail = done.data.output;
    while (done.data.session_id !== undefined) {
      done = await request('write_stdin', handle, true, false, exitBy);
      tail += done.data.output;
    }
    expect(tail).not.toContain('reply-');
    expect(tail).toContain('finished');
    expect(done.data.exit_code).toBe(0);
    expect(unifiedExecManager.listProcesses()).toHaveLength(0);
    if (process.env.CI) {
      console.log('PTY recovery', { cause, replyMs: resumed.ms, exitMs: Math.round(performance.now() - exitStart) });
    }
    expect(await fs.readFile(path.join(folder, 'received.txt'), 'utf8')).toBe('once');
  } finally {
    controller.abort();
    clearManualWorkspaceScope();
    observed.mockRestore();
    await unifiedExecManager.terminateAllProcesses();
  }
}, 25_000);

it('rejects an old handle on id reuse after manager shutdown and allows only its owner to interrupt', async () => {
  const rand = vi.spyOn(Math, 'random');
  const launch = async () => {
    rand.mockReturnValueOnce(0);
    const { data } = await request('exec_command', {
      cmd: 'node -e "setTimeout(()=>{},25000)"', login: false, workdir: '/workspace', yield_time_ms: 250
    });
    return { session_id: data.session_id, terminal_handle: data.terminal_handle, chars: '\u0003', yield_time_ms: 2500 };
  };
  try {
    const old = await launch();
    await unifiedExecManager.terminateAllProcesses();
    resetExecOwnershipForTests();
    const replacement = await launch();
    expect(old.session_id).toBe(replacement.session_id);
    expect(old.terminal_handle === replacement.terminal_handle).toBe(false);
    await request('write_stdin', old, true, true);
    expect(unifiedExecManager.listProcesses()).toHaveLength(1);
    await request('write_stdin', replacement);
    await vi.waitFor(() => expect(unifiedExecManager.listProcesses()).toHaveLength(0), { timeout: 5_000 });
  } finally {
    rand.mockRestore();
    await unifiedExecManager.terminateAllProcesses();
  }
});

it('never guesses a mutation target from root order; explicit paths and a validated selection still work', async () => {
  const initial = getConfig();
  const second = path.join(home, 'second');
  await fs.mkdir(second);
  const roots = [...initial.roots, { name: 'other', path: second }];
  const relative = { patch: '*** Begin Patch\n*** Add File: relative.txt\n+ok\n*** End Patch' };
  const cmd = { cmd: 'node -e "console.log(require(\'node:path\').basename(process.cwd()))"', login: false, yield_time_ms: 5000 };
  try {
    await saveConfig({ ...initial, roots });
    const ambiguous = await request('exec_command', cmd, true, true);
    expect(ambiguous.text).toContain('WORKSPACE_SCOPE_REQUIRED');
    const unclear = await request('apply_patch', relative, true, true);
    expect(unclear.text).toContain('WORKSPACE_SCOPE_REQUIRED');
    expect((await request('exec_command', { ...cmd, workdir: '/other' })).data.output).toContain('second');
    await request('apply_patch', patch('explicit'));
    setManualWorkspaceScope(roots, { primaryRoot: 'other', sharedRoots: [] });
    expect((await request('exec_command', cmd)).data.output).toContain('second');
    await request('apply_patch', relative);
    expect(await fs.readFile(path.join(second, 'relative.txt'), 'utf8')).toContain('ok');
    await expect(fs.access(path.join(home, 'approved', 'relative.txt'))).rejects.toMatchObject({ code: 'ENOENT' });
  } finally {
    clearManualWorkspaceScope();
    await saveConfig(initial);
  }
});

it.runIf(process.env.COMGU_NO_PAGE_BENCH === '1')('measures real loopback MCP without page evidence', async () => {
  const sample = <T,>(f: (i: number) => Promise<T>) => Promise.all(Array.from({ length: 10 }, (_, i) => f(i)));
  const summary = (values: number[]) => {
    const sorted = [...values].sort((a, b) => a - b);
    return { n: values.length, p50: sorted[Math.ceil(values.length * .50) - 1], p95: sorted[Math.ceil(values.length * .95) - 1] };
  };
  const controls = await sample(i => request('apply_patch', patch('control' + i), false));
  const fast = [];
  for (let i = 0; i < 10; i++) {
    const reply = await request('exec_command', {
      cmd: 'node -e "setTimeout(()=>console.log(123),200)"', login: false, workdir: '/workspace'
    });
    expect(reply.data.exit_code).toBe(0);
    fast.push(reply.ms);
  }
  console.log(JSON.stringify({ evidenceWindow: IDENTITY_EVIDENCE_MS,
    patchNoHeader: summary(controls.map(v => v.ms)), sequential200ms: summary(fast) }));
  const [patches, statuses, long] = await Promise.all([
    sample(i => request('apply_patch', patch('delayed' + i))),
    sample(() => request('write_stdin', unknown)),
    (async () => {
      const launched = await request('exec_command', {
        cmd: 'node -e "setTimeout(()=>console.log(456),30000)"', login: false, workdir: '/workspace', yield_time_ms: 250
      });
      expect(typeof launched.data.session_id).toBe('number');
      const result = await request('write_stdin', { session_id: launched.data.session_id,
        ...(launched.data.terminal_handle ? { terminal_handle: launched.data.terminal_handle } : {}),
        yield_time_ms: 40_000 });
      expect(result.data.output).toContain('456');
      return { ack: launched.ms, poll: result.ms, total: +(launched.ms + result.ms).toFixed(2) };
    })()
  ]);
  console.log(JSON.stringify({ patchHeader: summary(patches.map(v => v.ms)), statusHeader: summary(statuses.map(v=>v.ms)), task30s: long }));
}, 100_000);

it.runIf(process.env.COMGU_NO_PAGE_BENCH === '1')('measures default yield for ten concurrent 30-second tasks', async () => {
  const launches = await Promise.all(Array.from({ length: 10 }, () => request('exec_command', {
    cmd: 'node -e "setTimeout(()=>console.log(789),30000)"', login: false, workdir: '/workspace'
  })));
  const sorted = launches.map(v => v.ms).sort((a,b) => a-b);
  console.log(JSON.stringify({ defaultYield30s: { n: sorted.length, p50: sorted[4], p95: sorted[9] } }));
  expect(new Set(launches.map(v => v.data.session_id)).size).toBe(10);
  await Promise.all(launches.map(async ({ data }) => {
    const result = await request('write_stdin', { session_id: data.session_id,
      ...(data.terminal_handle ? { terminal_handle: data.terminal_handle } : {}), yield_time_ms: 40_000 });
    expect(result.data.output).toContain('789');
  }));
}, 100_000);
