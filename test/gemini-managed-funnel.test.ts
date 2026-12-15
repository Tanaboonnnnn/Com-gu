import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import type { GeminiRouteCheck } from '../src/shared/types.js';
import { createGeminiSetup } from '../src/main/gemini-setup.js';

vi.mock('../src/main/gemini-connection.js', () => ({ startGeminiConnection: vi.fn(), revokeStoredGeminiPairing: vi.fn() }));

const cleanup: string[] = [];
afterEach(async () => {
  for (const dir of cleanup.splice(0)) await rm(dir, { recursive: true, force: true });
});

async function fixture(port = '8443', explicit = true) {
  const dir = await mkdtemp(path.join(tmpdir(), 'comgu-managed-'));
  cleanup.push(dir);
  const route = { issuer: 'https://pc.example.ts.net' + (port ? ':' + port : ''), port: 43827, selectedRoot: 'sample' };
  const file = path.join(dir, 'gemini-route.json');
  await writeFile(file, JSON.stringify(route));
  const state = {
    roots: [{ name: 'sample', path: dir, enabled: true, gemini: explicit ? 'read' as const : undefined }],
    capabilities: { read: true, search: false }
  };
  const order: string[] = [];
  let check: GeminiRouteCheck = { state: 'available', issuer: route.issuer };
  let live = false;
  let exit!: () => void;
  const exited = new Promise<void>(resolve => { exit = () => { live = false; resolve(); }; });
  const lease = {
    alive: () => live, exited,
    close: vi.fn(async () => { order.push('close-funnel'); exit(); })
  };
  const candidate = {
    begin: vi.fn(async () => {
      order.push('pair');
      return { mcpUrl: route.issuer + '/mcp', workspaceLabel: 'sample', reused: true };
    }),
    close: vi.fn(async () => { order.push('close-gateway'); }),
    revoke: vi.fn(async () => { order.push('revoke'); })
  };
  const confirm = vi.fn(async () => { order.push('confirm'); return true; });
  const start = vi.fn(async () => { order.push('bind'); return candidate; });
  const probe = vi.fn(async (_input: unknown, listening: boolean) => {
    order.push(listening ? 'verify' : 'preflight');
    return check;
  });
  const open = vi.fn(async () => {
    order.push('open');
    live = true;
    check = { state: 'mapped', issuer: route.issuer, foreground: true };
    return lease;
  });
  const setup = createGeminiSetup(dir, confirm, () => state, start, probe, open);
  return {
    setup, route, file, state, order, candidate, lease, confirm, start, probe, open, exit,
    setCheck: (next: GeminiRouteCheck) => { check = next; }
  };
}

it.each(['8443', '10000'])('confirms, binds, opens and verifies :%s before pairing; repeat Connect reuses the child', async port => {
  const f = await fixture(port);
  await f.setup.status();
  await f.setup.checkRoute(f.route);
  expect(f.open).not.toHaveBeenCalled();
  expect(f.start).not.toHaveBeenCalled();
  f.order.length = 0;
  await expect(f.setup.begin()).resolves.toMatchObject({ mcpUrl: f.route.issuer + '/mcp', reused: true });
  expect(f.order).toEqual(['confirm', 'preflight', 'bind', 'verify', 'open', 'verify', 'pair', 'verify']);
  await f.setup.begin();
  expect(f.order.slice(-3)).toEqual(['verify', 'pair', 'verify']);
  expect(f.open).toHaveBeenCalledOnce();
  expect(f.start).toHaveBeenCalledOnce();
  expect(f.confirm).toHaveBeenCalledOnce();
  await f.setup.close();
  expect(f.order.slice(-2)).toEqual(['close-funnel', 'close-gateway']);
  expect(f.candidate.revoke).not.toHaveBeenCalled();
  expect(await readFile(f.file, 'utf8')).toBe(JSON.stringify(f.route));
});

it('stops only the child it created, on confirmed disconnect, without touching other routes', async () => {
  const f = await fixture();
  await f.setup.begin();
  f.confirm.mockResolvedValueOnce(false);
  await expect(f.setup.disconnect()).rejects.toThrow('GEMINI_CANCELLED');
  expect(f.lease.close).not.toHaveBeenCalled();
  await f.setup.disconnect();
  await f.setup.close();
  expect(f.lease.close).toHaveBeenCalledOnce();
  expect(f.candidate.revoke).toHaveBeenCalledOnce();
  expect(f.candidate.close).toHaveBeenCalledOnce();
  expect(f.order.slice(-3)).toEqual(['revoke', 'close-funnel', 'close-gateway']);
});

it('uses an exact external background mapping read-only, never silently turns an external terminal into an app lease', async () => {
  const f = await fixture();
  f.setCheck({ state: 'mapped', issuer: f.route.issuer, foreground: true });
  await expect(f.setup.begin()).rejects.toThrow('GEMINI_EXTERNAL_FUNNEL');
  expect(f.start).not.toHaveBeenCalled();
  f.setCheck({ state: 'mapped', issuer: f.route.issuer });
  await f.setup.begin();
  await f.setup.disconnect();
  expect(f.open).not.toHaveBeenCalled();
  expect(f.lease.close).not.toHaveBeenCalled();
  expect(f.candidate.revoke).toHaveBeenCalledOnce();
});

it('keeps legacy and inherited local-only connections out of publication', async () => {
  for (const f of [await fixture(''), await fixture('8443', false)]) {
    await f.setup.begin();
    await f.setup.close();
    expect(f.probe).not.toHaveBeenCalled();
    expect(f.open).not.toHaveBeenCalled();
    expect(f.candidate.begin).toHaveBeenCalledOnce();
  }
});

it('never publishes after cancellation or listen failure', async () => {
  const f = await fixture();
  f.confirm.mockResolvedValueOnce(false);
  await expect(f.setup.begin()).rejects.toThrow('not approved');
  expect(f.start).not.toHaveBeenCalled();
  expect(f.probe).not.toHaveBeenCalled();
  f.start.mockRejectedValueOnce(new Error('bind failed'));
  await expect(f.setup.begin()).rejects.toThrow();
  expect(f.open).not.toHaveBeenCalled();
  expect(f.candidate.begin).not.toHaveBeenCalled();
});

it.each(['conflict', 'unavailable', 'wrong-host'] as const)('closes without pairing on a post-bind %s', async state => {
  const f = await fixture();
  f.probe.mockResolvedValueOnce({ state: 'available', issuer: f.route.issuer }).mockResolvedValueOnce({ state });
  await expect(f.setup.begin()).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  expect(f.open).not.toHaveBeenCalled();
  expect(f.candidate.begin).not.toHaveBeenCalled();
  expect(f.candidate.close).toHaveBeenCalledOnce();
});

it('refuses any changed folder scope or route while launching, and never returns pairing details', async () => {
  for (const changed of ['folder', 'file', 'shutdown']) {
    const f = await fixture();
    const launch = f.open.getMockImplementation()!;
    let stopping: Promise<void> | undefined;
    f.open.mockImplementationOnce(async () => {
      const lease = await launch();
      if (changed === 'folder') f.state.capabilities.read = false;
      if (changed === 'file') await writeFile(f.file, JSON.stringify({ ...f.route, port: 30000 }));
      if (changed === 'shutdown') stopping = f.setup.close();
      return lease;
    });
    await expect(f.setup.begin()).rejects.toThrow();
    await stopping;
    expect(f.candidate.begin).not.toHaveBeenCalled();
    expect(f.lease.close).toHaveBeenCalledOnce();
    expect(f.candidate.close).toHaveBeenCalledOnce();
  }
});

it('fails closed on startup error or a different route after launch, preserving the pairing', async () => {
  for (const fault of ['open', 'background', 'swap', 'died']) {
    const f = await fixture();
    if (fault === 'open') f.open.mockRejectedValueOnce(new Error('CLI diagnostics must not escape'));
    else {
      const launch = f.open.getMockImplementation()!;
      f.open.mockImplementationOnce(async () => {
        const lease = await launch();
        if (fault === 'died') f.exit();
        else f.setCheck(fault === 'background' ? { state: 'mapped', issuer: f.route.issuer } :
          { state: 'mapped', issuer: 'https://different.example.ts.net:8443', foreground: true });
        return lease;
      });
    }
    await expect(f.setup.begin()).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
    expect(f.candidate.begin).not.toHaveBeenCalled();
    expect(f.candidate.revoke).not.toHaveBeenCalled();
    expect(f.candidate.close).toHaveBeenCalledOnce();
    expect(f.lease.close).toHaveBeenCalledTimes(fault === 'open' ? 0 : 1);
    expect((await f.setup.status()).listening).toBeFalsy();
  }
});

it('retires the listener on a lost child, without revocation or a background retry', async () => {
  const f = await fixture();
  await f.setup.begin();
  f.exit();
  await vi.waitFor(() => expect(f.candidate.close).toHaveBeenCalledOnce());
  expect((await f.setup.status()).listening).toBeFalsy();
  expect(f.candidate.revoke).not.toHaveBeenCalled();
  expect(f.open).toHaveBeenCalledOnce();
  await f.setup.close();
});

it('rechecks the exact route before any subsequent pairing', async () => {
  const f = await fixture();
  await f.setup.begin();
  f.setCheck({ state: 'conflict' });
  await expect(f.setup.begin()).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  expect(f.open).toHaveBeenCalledOnce();
  expect(f.candidate.begin).toHaveBeenCalledOnce();
  expect(f.candidate.close).toHaveBeenCalledOnce();
  expect(f.candidate.revoke).not.toHaveBeenCalled();
});

it('does not disclose pairing after an external route edit during an asynchronous begin', async () => {
  const f = await fixture();
  f.candidate.begin.mockImplementationOnce(async () => {
    await writeFile(f.file, JSON.stringify({ ...f.route, selectedRoot: 'other' }));
    return { mcpUrl: f.route.issuer + '/mcp', workspaceLabel: 'sample', reused: true };
  });
  await expect(f.setup.begin()).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  expect(f.lease.close).toHaveBeenCalledOnce();
  expect(f.candidate.close).toHaveBeenCalledOnce();
  expect(f.candidate.revoke).not.toHaveBeenCalled();
});

it.each(['managed foreground', 'external background'] as const)(
  'withholds pairing on a Serve race across asynchronous begin (%s)',
  async mode => {
    const f = await fixture();
    const managed = mode === 'managed foreground';
    if (!managed) f.setCheck({ state: 'mapped', issuer: f.route.issuer });
    const pair = f.candidate.begin.getMockImplementation()!;
    f.candidate.begin.mockImplementationOnce(async () => {
      const result = await pair();
      f.setCheck({ state: 'conflict', issuer: f.route.issuer });
      return result;
    });
    await expect(f.setup.begin()).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
    expect(f.order).toEqual(['confirm', 'preflight', 'bind', 'verify',
      ...(managed ? ['open', 'verify'] : []), 'pair', 'verify',
      ...(managed ? ['close-funnel'] : []), 'close-gateway']);
    expect(f.candidate.close).toHaveBeenCalledOnce();
    expect(f.lease.close).toHaveBeenCalledTimes(managed ? 1 : 0);
    expect(f.candidate.revoke).not.toHaveBeenCalled();
    expect(f.open).toHaveBeenCalledTimes(managed ? 1 : 0);
    expect(await readFile(f.file, 'utf8')).toBe(JSON.stringify(f.route));
    expect((await f.setup.status()).listening).toBeFalsy();
    await f.setup.close();
  }
);

it.each(['managed foreground', 'external background'] as const)(
  'checks a final snapshot after awaited route inspection (%s)',
  async mode => {
    const f = await fixture();
    const managed = mode === 'managed foreground';
    if (!managed) f.setCheck({ state: 'mapped', issuer: f.route.issuer });
    const originalProbe = f.probe.getMockImplementation()!;
    f.probe.mockImplementation(async (input, listening) => {
      if (f.order.includes('pair')) await writeFile(f.file, JSON.stringify({ ...f.route, port: 43828 }));
      // Even a seemingly healthy response is now stale for the saved route.
      return originalProbe(input, listening);
    });
    await expect(f.setup.begin()).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
    expect(f.candidate.begin).toHaveBeenCalledOnce();
    expect(f.lease.close).toHaveBeenCalledTimes(managed ? 1 : 0);
    expect(f.candidate.close).toHaveBeenCalledOnce();
    expect(f.candidate.revoke).not.toHaveBeenCalled();
    expect(await readFile(f.file, 'utf8')).toBe(JSON.stringify({ ...f.route, port: 43828 }));
    await f.setup.close();
  }
);

it.each(['managed foreground', 'external background'] as const)(
  'does not certify a same-destination ownership swap on a read-only Check (%s)',
  async mode => {
    const f = await fixture();
    const managed = mode === 'managed foreground';
    if (!managed) f.setCheck({ state: 'mapped', issuer: f.route.issuer });
    await f.setup.begin();
    f.setCheck({ state: 'mapped', issuer: f.route.issuer, ...(!managed ? { foreground: true as const } : {}) });
    await expect(f.setup.checkRoute(f.route)).resolves.toEqual({ state: 'conflict', issuer: f.route.issuer });
    expect(f.candidate.close).not.toHaveBeenCalled();
    expect(f.lease.close).not.toHaveBeenCalled();
    expect(f.candidate.revoke).not.toHaveBeenCalled();
    expect(f.open).toHaveBeenCalledTimes(managed ? 1 : 0);
    await f.setup.close();
  }
);

it('waits for an already retiring gateway during shutdown without double close', async () => {
  const f = await fixture();
  let closeStarted!: () => void;
  const closing = new Promise<void>(resolve => { closeStarted = resolve; });
  let finish!: () => void;
  const pending = new Promise<void>(resolve => { finish = resolve; });
  f.candidate.close.mockImplementationOnce(async () => { closeStarted(); await pending; });
  await f.setup.begin();
  f.exit();
  await closing;
  let done = false;
  const stopped = f.setup.close().then(() => { done = true; });
  try {
    await new Promise(resolve => setImmediate(resolve));
    expect(done).toBe(false);
    expect(f.candidate.close).toHaveBeenCalledOnce();
  } finally { finish(); }
  await stopped;
  await f.setup.close();
  expect(f.lease.close).toHaveBeenCalledOnce();
  expect(f.candidate.close).toHaveBeenCalledOnce();
  expect(f.candidate.revoke).not.toHaveBeenCalled();
});

it('waits for detached close before even re-prompting on the next Connect', async () => {
  const f = await fixture();
  let closeStarted!: () => void;
  const closing = new Promise<void>(resolve => { closeStarted = resolve; });
  let finish!: () => void;
  const pending = new Promise<void>(resolve => { finish = resolve; });
  f.candidate.close.mockImplementationOnce(async () => { closeStarted(); await pending; });
  await f.setup.begin();
  f.exit();
  await closing;
  let prompted!: () => void;
  const prompt = new Promise<'prompt'>(resolve => { prompted = () => resolve('prompt'); });
  f.confirm.mockImplementationOnce(async () => { prompted(); return false; });
  const next = expect(f.setup.begin()).rejects.toThrow('not approved');
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const stillWaiting = new Promise(resolve => { timer = setTimeout(() => resolve('blocked'), 100); });
    expect(await Promise.race([prompt, stillWaiting])).toBe('blocked');
    expect(f.confirm).toHaveBeenCalledOnce();
    expect(f.start).toHaveBeenCalledOnce();
  } finally { clearTimeout(timer); finish(); }
  await next;
  expect(f.confirm).toHaveBeenCalledTimes(2);
  expect(f.start).toHaveBeenCalledOnce();
  await f.setup.close();
  expect(f.candidate.close).toHaveBeenCalledOnce();
});

it('reports a child-exit cleanup error on teardown without a duplicate or unhandled rejection', async () => {
  const f = await fixture();
  f.candidate.close.mockRejectedValueOnce(new Error('fixture cleanup failed'));
  await f.setup.begin();
  f.exit();
  await vi.waitFor(() => expect(f.candidate.close).toHaveBeenCalledOnce());
  await expect(f.setup.close()).rejects.toThrow('fixture cleanup failed');
  await expect(f.setup.close()).rejects.toThrow('fixture cleanup failed');
  expect(f.lease.close).toHaveBeenCalledOnce();
  expect(f.candidate.close).toHaveBeenCalledOnce();
  expect(f.candidate.revoke).not.toHaveBeenCalled();
});
