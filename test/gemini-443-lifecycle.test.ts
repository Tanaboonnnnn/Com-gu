/**
 * Real setup, route parser and CLI argument construction. The fake binary is
 * never executed; status, native decision, gateway and child process are fakes.
 * This is NOT a Windows, CLI, external endpoint, or live Gemini Web run.
 */
import { EventEmitter } from 'node:events';
import { mkdtemp, rm, readFile, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import { openGeminiFunnel } from '../src/main/gemini-funnel.js';
import { inspectGeminiRoute } from '../src/main/gemini-route.js';
import { createGeminiSetup } from '../src/main/gemini-setup.js';

const stub = vi.hoisted(() => ({ spawn: vi.fn() }));
vi.mock('node:child_process', async original => ({
  ...await original<typeof import('node:child_process')>(),
  spawn: stub.spawn, execFile: vi.fn(() => { throw new Error('Real CLI not permitted'); })
}));
vi.mock('../src/main/gemini-connection.js', () => ({
  startGeminiConnection: vi.fn(), revokeStoredGeminiPairing: vi.fn()
}));
vi.mock('../src/main/gemini-route.js', async original => ({
  ...await original<typeof import('../src/main/gemini-route.js')>(),
  localExecutable: (program: string) => {
    if (program !== 'tailscale') throw new Error('Unexpected executable');
    return { exe: 'synthetic-only', options: { windowsHide: true, shell: false } };
  }
}));

const scratch: string[] = [];
afterEach(async () => {
  for (const dir of scratch.splice(0)) await rm(dir, { recursive: true, force: true });
});

const host = 'lab.demo.ts.net';
const same443 = (creativePort: number) => ({
  TCP: { 443: { HTTPS: true } },
  Web: { [host + ':443']: { Handlers: {
    '/creative-mcp': { Proxy: 'http://127.0.0.1:' + creativePort },
    '/tesseract-gemini/': { Proxy: 'http://127.0.0.1:43821/' }
  } } },
  AllowFunnel: { [host + ':443']: true }
});

async function fixture(port: number, conflict = false) {
  stub.spawn.mockReset();
  const dir = await mkdtemp(path.join(tmpdir(), 'comgu-qa-443-session-'));
  scratch.push(dir);
  const file = path.join(dir, 'gemini-route.json');
  const target = host + ':' + port;
  const route = { issuer: 'https://' + target, port: 56001, selectedRoot: 'sample' };
  const original = JSON.stringify(route, null, 2) + '\r\n';
  await writeFile(file, original, { flag: 'wx' });
  const settings = {
    roots: [{ name: 'sample', path: dir, enabled: true, gemini: 'read' as const }],
    capabilities: { read: true, search: true, edit: false }, readOnly: true
  };
  const before = same443(conflict ? route.port : 55001);
  const ours = {
    TCP: { [port]: { HTTPS: true } },
    Web: { [target]: { Handlers: { '/': { Proxy: 'http://127.0.0.1:' + route.port } } } },
    AllowFunnel: { [target]: true }
  };
  let session: object | undefined;
  const snapshot = () => session ? { ...before, Foreground: { own: session } } : before;
  const observations: object[] = [];
  const probe = (input: unknown, listening: boolean) => inspectGeminiRoute(input, listening, async key => {
    if (key === 'self') return JSON.stringify({ BackendState: 'Running', Self: { DNSName: host + '.' } });
    if (key === 'ports') return 'TCP  127.0.0.1:55001   0.0.0.0:0   LISTENING\r\n';
    if (key !== 'serve') throw new Error('Unexpected CLI operation');
    observations.push(structuredClone(snapshot()));
    return JSON.stringify(snapshot());
  });
  const endChild = vi.fn();
  stub.spawn.mockImplementation((exe: string, args: string[], opts: object) => {
    expect(exe).toBe('synthetic-only');
    expect(args).toEqual(['funnel', '--https=' + port, 'http://127.0.0.1:' + route.port]);
    expect(opts).toMatchObject({ windowsHide: true, shell: false, stdio: 'ignore', detached: false });
    expect(session).toBeUndefined();
    session = ours;
    const child = Object.assign(new EventEmitter(), {
      pid: 42, killed: false, exitCode: null, signalCode: null,
      kill() {
        endChild();
        this.killed = true;
        session = undefined;
        queueMicrotask(() => child.emit('close'));
        return true;
      }
    });
    return child;
  });
  const confirm = vi.fn(async () => true);
  const begin = vi.fn(async () => ({ reused: true, mcpUrl: route.issuer + '/mcp', workspaceLabel: 'sample' }));
  const revoke = vi.fn(async () => {});
  const close = vi.fn(async () => { expect(session).toBeUndefined(); });
  const start = vi.fn(async () => ({ begin, revoke, close }));
  const open = () => createGeminiSetup(dir, confirm, () => settings, start, probe, openGeminiFunnel);
  return { open, start, confirm, begin, close, revoke, endChild, file, original, snapshot,
    before: structuredClone(before), during: structuredClone({ ...before, Foreground: { own: ours } }), observations };
}

it.each([8443, 10000])('keeps both :443 paths through :%i start, repeat, quit, reopen and revoke', async port => {
  const t = await fixture(port);
  const first = t.open();
  try {
    t.confirm.mockResolvedValueOnce(false);
    await expect(first.begin()).rejects.toThrow();
    expect(t.start).not.toHaveBeenCalled();
    expect(stub.spawn).not.toHaveBeenCalled();
    expect(t.snapshot()).toEqual(t.before);
    await expect(first.begin()).resolves.toMatchObject({ reused: true });
    await expect(first.begin()).resolves.toMatchObject({ reused: true });
    expect(stub.spawn).toHaveBeenCalledOnce();
    expect(t.snapshot()).toEqual(t.during);
    expect(t.observations).toContainEqual(t.during);
    expect(t.observations.every(map => JSON.stringify(map) === JSON.stringify(t.before)
      || JSON.stringify(map) === JSON.stringify(t.during))).toBe(true);
  } finally { await first.close(); }
  expect(t.endChild).toHaveBeenCalledOnce();
  expect(t.snapshot()).toEqual(t.before);
  expect(t.revoke).not.toHaveBeenCalled();
  const second = t.open();
  try {
    await expect(second.begin()).resolves.toMatchObject({ reused: true });
    expect(t.snapshot()).toEqual(t.during);
    await second.disconnect();
  } finally { await second.close(); }
  expect(stub.spawn).toHaveBeenCalledTimes(2);
  expect(t.endChild).toHaveBeenCalledTimes(2);
  expect(t.close).toHaveBeenCalledTimes(2);
  expect(t.revoke).toHaveBeenCalledOnce();
  expect(t.snapshot()).toEqual(t.before);
  expect(await readFile(t.file, 'utf8')).toBe(t.original);
});

it('never launches or binds when :443 already targets the requested loopback, even after mock approval', async () => {
  const t = await fixture(8443, true);
  const setup = t.open();
  try { await expect(setup.begin()).rejects.toThrow(); }
  finally { await setup.close(); }
  expect(t.confirm).toHaveBeenCalledOnce();
  expect(t.start).not.toHaveBeenCalled();
  expect(t.begin).not.toHaveBeenCalled();
  expect(stub.spawn).not.toHaveBeenCalled();
  expect(t.snapshot()).toEqual(t.before);
  expect(await readFile(t.file, 'utf8')).toBe(t.original);
});

it('does not publish legacy :443 or an unreviewed shared prefix via the low-level launch helper', async () => {
  stub.spawn.mockReset();
  for (const suffix of ['', ':443', '/creative-mcp', '/tesseract-gemini', '/comgu-gemini']) {
    const route = { issuer: 'https://' + host + suffix, selectedRoot: 'sample', port: 56001 };
    await expect(openGeminiFunnel(route, () => true)).rejects.toThrow();
  }
  expect(stub.spawn).not.toHaveBeenCalled();
});

it('does not return a stale connection if a route file changes while the local client is being prepared', async () => {
  const t = await fixture(8443);
  const changed = JSON.stringify({ ...JSON.parse(t.original), issuer: 'https://' + host + ':10000' });
  t.begin.mockImplementationOnce(async () => {
    await writeFile(t.file, changed);
    return { reused: true, mcpUrl: 'https://' + host + ':8443/mcp', workspaceLabel: 'sample' };
  });
  const setup = t.open();
  try { await expect(setup.begin()).rejects.toThrow('GEMINI_ROUTE_NOT_READY'); }
  finally { await setup.close(); }
  expect(stub.spawn).toHaveBeenCalledOnce();
  expect(t.endChild).toHaveBeenCalledOnce();
  expect(t.close).toHaveBeenCalledOnce();
  expect(t.revoke).not.toHaveBeenCalled();
  expect(t.snapshot()).toEqual(t.before);
  expect(await readFile(t.file, 'utf8')).toBe(changed);
});
