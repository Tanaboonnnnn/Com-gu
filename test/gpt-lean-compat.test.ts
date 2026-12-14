import { promises as fs } from 'node:fs';
import path from 'node:path';
import { afterEach, beforeEach, expect, it } from 'vitest';
import { defaultConfig, effectiveCapabilities, getConfig, initConfigPath, loadConfig, saveConfig } from '../src/main/config.js';
import { unifiedExecManager } from '../src/main/codex/manager.js';
import { resetExecOwnershipForTests } from '../src/main/codex/ownership.js';
import { startMcpServer, type McpEndpoint } from '../src/main/mcp/server.js';
import { IDENTITY_EVIDENCE_MS } from '../src/main/mcp/kernel.js';
import { makeTempDir, removeTempDir, writeTree } from './helpers.js';
// @ts-ignore Existing dependency-free MCP benchmark uses ESM.
import { metricStats } from '../scripts/benchmark-mcp-latency.mjs';
// @ts-ignore Standalone packaged harness runs under Node.
import { exerciseStatelessTerminal } from '../scripts/smoke-packaged-core.mjs';

// Opt in to repeated measurements. No real config, tunnel, cached chat identity or GUI is used.
const rounds = Number(process.env.COMGU_GPT_BENCHMARK_ROUNDS ?? 1);
if (!Number.isSafeInteger(rounds) || rounds < 1 || rounds > 100) throw new Error('Expected 1–100 benchmark rounds.');
let dir: string;
let endpoint: McpEndpoint;
let request = 0;

async function openCore() {
  return startMcpServer(() => {
    const config = getConfig();
    return { roots: config.roots, caps: effectiveCapabilities(config), readOnly: config.readOnly };
  });
}

beforeEach(async () => {
  dir = await makeTempDir('comgu-gpt-compat-');
  initConfigPath(dir);
  const workspace = path.join(dir, 'workspace');
  await writeTree(workspace, {
    'probe.cjs': [
      'if (!process.stdin.isTTY) process.exit(10);',
      'const lines = require("node:readline").createInterface({input: process.stdin});',
      'lines.once("line", line => { console.log("ACK:" + line.toUpperCase()); lines.close(); });',
      'setTimeout(() => process.exit(11), 90000).unref();'
    ].join('\n')
  });
  const config = defaultConfig();
  await saveConfig({
    ...config,
    roots: [{ name: 'fixture', path: workspace }],
    capabilities: { ...config.capabilities, command: true, deleteFile: false },
    sessions: { ...config.sessions, record: false },
    multiAgent: { ...config.multiAgent, enabled: false },
    tunnel: { ...config.tunnel, kind: 'manual' }
  });
  endpoint = await openCore();
});

afterEach(async () => {
  await endpoint?.stop();
  await unifiedExecManager.terminateAllProcesses();
  resetExecOwnershipForTests();
  if (dir) await removeTempDir(dir);
});

type Result = {
  isError?: boolean;
  structuredContent?: {
    session_id?: number;
    terminal_handle?: string;
    output: string;
    exit_code?: number;
    wall_time_seconds: number;
  };
};

// A new request ID on every invocation is intentional. A pre-seeded browser correlation or
// reusing a simulated chat ID would miss the delay seen by clients without the extension.
async function invoke(name: string, args: Record<string, unknown>): Promise<Result> {
  const id = ++request;
  const response = await fetch(endpoint.urls.core, {
    method: 'POST',
    redirect: 'error',
    signal: AbortSignal.timeout(65_000),
    headers: {
      'content-type': 'application/json',
      accept: 'application/json, text/event-stream',
      'x-request-id': 'wfr_gpt_compat_' + id + '/test'
    },
    body: JSON.stringify({ jsonrpc: '2.0', id, method: 'tools/call', params: { name, arguments: args } })
  });
  expect(response.status).toBe(200);
  const text = await response.text();
  const frame = [...text.matchAll(/^data:\s*(.*)$/gm)].at(-1)?.[1] ?? text;
  const body = JSON.parse(frame);
  expect(body.id).toBe(id);
  expect(body.result !== undefined, name + ' must produce an MCP tool result').toBe(true);
  return body.result;
}

it('preserves one-shot output and an actual PTY round trip without page evidence', async () => {
  const quick: number[] = [];
  const accept: number[] = [];
  const finish: number[] = [];
  // A cold discovery request is not a sample of steady-state command latency.
  const run = (cmd: string, tty: boolean) => invoke('exec_command', {
    cmd, tty, login: false, workdir: '/fixture', yield_time_ms: tty ? 250 : 5_000
  });
  expect((await run('echo warmup', false)).structuredContent?.exit_code).toBe(0);
  for (let i = 0; i < rounds; i++) {
    const start = performance.now();
    const one = await run('echo quick-ok', false);
    quick.push(performance.now() - start);
    expect(one.structuredContent?.exit_code).toBe(0);
    expect(one.structuredContent?.output).toContain('quick-ok');
    expect(one.structuredContent?.session_id).toBeUndefined();

    const dispatch = performance.now();
    const opened = (await run('node probe.cjs', true)).structuredContent;
    accept.push(performance.now() - dispatch);
    expect(Number.isInteger(opened?.session_id)).toBe(true);
    const continuation = {
      session_id: opened?.session_id,
      ...(opened?.terminal_handle ? { terminal_handle: opened.terminal_handle } : {})
    };
    const sent = performance.now();
    let result = (await invoke('write_stdin', { ...continuation, chars: 'reply\r', yield_time_ms: 2_000 })).structuredContent;
    let output = result?.output ?? '';
    if (result?.session_id !== undefined) {
      expect(result.session_id === opened?.session_id).toBe(true);
      result = (await invoke('write_stdin', { ...continuation, chars: '', yield_time_ms: 5_000 })).structuredContent;
      output += result?.output ?? '';
    }
    finish.push(performance.now() - sent);
    // This cannot be satisfied by the PTY echoing input back to the caller.
    expect(output).toContain('ACK:REPLY');
    expect(result?.exit_code).toBe(0);
    expect(result?.session_id).toBeUndefined();
    expect(typeof result?.wall_time_seconds).toBe('number');
  }
  if (process.env.COMGU_GPT_BENCHMARK_ROUNDS) {
    console.log('GPT_LOOPBACK_MS', JSON.stringify({
      platform: process.platform, arch: process.arch, node: process.version, identityWindowMs: IDENTITY_EVIDENCE_MS,
      quick: metricStats(quick), accept: metricStats(accept), finish: metricStats(finish)
    }));
  }
}, 130_000 * rounds);

it('accepts the package smoke through the actual Core shell with no browser correlation', async () => {
  await exerciseStatelessTerminal({
    callTool: ({ name, arguments: args }: { name: string; arguments: Record<string, unknown> }) => invoke(name, args)
  });
}, 15_000);

it('keeps the same credentials and approved roots on restart without reviving history', async () => {
  await endpoint.stop();
  const secrets = path.join(dir, 'mcp-credentials.json');
  const before = await fs.readFile(secrets);
  const config = getConfig();
  const originalRoots = config.roots;
  await saveConfig({
    ...config,
    sessions: { ...config.sessions, record: true },
    multiAgent: { ...config.multiAgent, enabled: true },
    compaction: { ...config.compaction, auto: true }
  });
  const history = path.join(dir, 'sessions');
  await writeTree(history, { 'rollback.txt': 'untouched' });
  await loadConfig();
  endpoint = await openCore();

  expect(getConfig().roots).toEqual(originalRoots);
  expect((await fs.readFile(secrets)).equals(before)).toBe(true);
  expect((await invoke('read', { paths: ['/fixture/probe.cjs'] })).isError).not.toBe(true);
  expect((await invoke('read', { paths: ['/unapproved/probe.cjs'] })).isError).toBe(true);
  expect(await fs.readdir(history)).toEqual(['rollback.txt']);
  expect(await fs.readFile(path.join(history, 'rollback.txt'), 'utf8')).toBe('untouched');
});
