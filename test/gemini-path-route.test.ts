import { mkdtemp, readFile, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { openGeminiPath } from '../src/main/gemini-path.js';
import { createGeminiSetup } from '../src/main/gemini-setup.js';
import { expect, it, vi } from 'vitest';
import { inspectGeminiRoute, routeSchema } from '../src/main/gemini-route.js';

vi.mock('../src/main/gemini-connection.js', () => ({
  startGeminiConnection: vi.fn(), revokeStoredGeminiPairing: vi.fn()
}));

const name = 'machine.tailnet.ts.net';
const host = name + ':443';
const issuer = 'https://' + name + '/comgu';
const route = { selectedRoot: 'work', issuer, port: 43828 };
const upstream = 'http://127.0.0.1:43828';
const own = {
  '/comgu': { Proxy: upstream },
  '/.well-known/oauth-protected-resource/comgu/mcp': { Proxy: upstream + '/.well-known/oauth-protected-resource/mcp' },
  '/.well-known/oauth-authorization-server/comgu': { Proxy: upstream + '/.well-known/oauth-authorization-server' }
};
const siblings = {
  '/': { Proxy: 'http://127.0.0.1:43820/_hub' },
  '/creative-mcp': { Proxy: 'http://127.0.0.1:43820' },
  '/tesseract-gemini': { Proxy: 'http://127.0.0.1:43821' },
  '/.well-known/oauth-authorization-server/tesseract-gemini': { Proxy: 'http://127.0.0.1:43821/.well-known/oauth-authorization-server' }
};
function config(Handlers: Record<string, unknown> = siblings) {
  return {
    TCP: { '443': { HTTPS: true } },
    Web: { [host]: { Handlers } },
    AllowFunnel: { [host]: true },
    Foreground: { old: {
      TCP: { '8443': { HTTPS: true } },
      Web: { [name + ':8443']: { Handlers: { '/': { Proxy: 'http://127.0.0.1:43827' } } } },
      AllowFunnel: { [name + ':8443']: true }
    } }
  };
}
function check(serve: unknown, override = route) {
  return inspectGeminiRoute(override, false, async key => key === 'self'
    ? JSON.stringify({ BackendState: 'Running', Self: { DNSName: name + '.', CapMap: {
      https: null, funnel: null, 'https://tailscale.com/cap/funnel-ports?ports=443,8443,10000': null } } })
    : key === 'serve' ? JSON.stringify(serve) : 'TCP 127.0.0.1:1234 0.0.0.0:0 LISTENING');
}

it('supports shared public 443 siblings while preserving the full /comgu issuer and existing 8443', async () => {
  expect(await check(config())).toEqual({ state: 'available', issuer });
  expect(await check(config(), { ...route, issuer: '' })).toEqual({ state: 'available', issuer });
  expect(await check(config({ ...siblings, ...own }))).toEqual({ state: 'mapped', issuer });
  expect(await check(config(), { ...route, port: 43827 })).toMatchObject({ state: 'conflict' });
  expect(await check(config(), { ...route, issuer: 'https://other.tailnet.ts.net/comgu' })).toEqual({ state: 'wrong-host' });
});

it('accepts only canonical /comgu on a default-port HTTPS machine', () => {
  expect(routeSchema.safeParse(route).success).toBe(true);
  for (const bad of ['/comgu/', '/comgu/mcp', '/comgu?x=1', '/comgu#foo', '/a/../comgu', ':443/comgu', ':8443/comgu', '/COMGU', '/comgu-gemini'])
    expect(routeSchema.safeParse({ ...route, issuer: 'https://' + name + bad }).success).toBe(false);
});


function daemon(initial: unknown = config()) {
  let snapshot = structuredClone(initial), rev = 1;
  const set = (value: unknown) => { snapshot = structuredClone(value); rev++; };
  const read = vi.fn(async () => ({ config: structuredClone(snapshot), etag: String(rev) }));
  const write = vi.fn(async (next: unknown, etag: string) => {
    if (etag !== String(rev)) throw new Error('412');
    set(next);
  });
  return { read, write, get: () => structuredClone(snapshot), set };
}

it('adds only the three scoped background paths by single compare-and-swap then removes only its own paths', async () => {
  const client = daemon();
  const session = await openGeminiPath(route, () => true, client);
  expect(session.alive()).toBe(true);
  expect(client.write).toHaveBeenCalledExactlyOnceWith(config({ ...siblings, ...own }), '1');
  const added = { ...siblings, '/test': { Text: 'unrelated' } };
  client.set(config({ ...added, ...own }));
  await Promise.all([session.close(), session.close(), session.exited]);
  expect(session.alive()).toBe(false);
  expect(client.write).toHaveBeenCalledTimes(2);
  expect(client.write).toHaveBeenLastCalledWith(config(added), '3');
  expect(client.get()).toEqual(config(added));
});

it('cleans a newly provisioned port and never changes an originally shared TCP or AllowFunnel', async () => {
  const empty = daemon(null);
  const first = await openGeminiPath(route, () => true, empty);
  expect(await check(empty.get())).toEqual({ state: 'mapped', issuer });
  await first.close();
  expect(empty.get()).toEqual({});
  const shared = daemon();
  const second = await openGeminiPath(route, () => true, shared);
  shared.set(config(own));
  await second.close();
  expect(shared.get()).toEqual(config({}));
});

it('leaves changed ownership, private visibility and unrelated routes in place during cleanup', async () => {
  const client = daemon();
  const lease = await openGeminiPath(route, () => true, client);
  const other = { '/comgu': { Proxy: 'http://127.0.0.1:39999' } };
  client.set({ ...config({ ...siblings, ...own, ...other }), AllowFunnel: {} });
  await lease.close();
  expect(client.get()).toEqual({ ...config({ ...siblings, ...other }), AllowFunnel: {} });
});

it('does not replay a stale ETag, adopt an uncertain write or remove concurrent public routes', async () => {
  for (const changed of [config({ ...siblings, ...own }), { ...config(), AllowFunnel: {} }, config({ ...siblings, '/new': siblings['/'] })]) {
    const client = daemon();
    client.write.mockImplementationOnce(async () => {
      client.set(changed);
      throw new Error('412 or lost response');
    });
    await expect(openGeminiPath(route, () => true, client)).rejects.toThrow(/^GEMINI_(ROUTE_NOT_READY|PATH_UNCERTAIN)$/);
    expect(client.write).toHaveBeenCalledTimes(1);
    expect(client.get()).toEqual(changed);
  }
  const client = daemon();
  const lease = await openGeminiPath(route, () => true, client);
  client.write.mockRejectedValueOnce(new Error('412'));
  await expect(lease.close()).rejects.toThrow('GEMINI_PATH_UNCERTAIN');
  expect(client.write).toHaveBeenCalledTimes(2);
});

it('blocks private, partial, ambiguous and conflicting path claims before writing any configuration', async () => {
  for (const bad of [
    { ...config(), AllowFunnel: {} }, { ...config(), AllowFunnel: { [host]: false } },
    { ...config(), TCP: { '443': { TCPForward: '127.0.0.1:12345' } } },
    { ...config(), Foreground: { session: { TCP: { '443': { HTTPS: true } } } } },
    { ...config(), Services: { 'svc:other': {} } },
    { ...config(), Web: { ...config().Web, ['other.tailnet.ts.net:443']: { Handlers: siblings } } },
    ...['/comgu', '/comgu/', '/comgu/extra', '/.well-known', '/.well-known/oauth-protected-resource/comgu',
      '/.well-known/oauth-authorization-server/comgu/', '/.well-known/oauth-authorization-server/comgu/child',
      '//comgu', '/foo/../comgu', '/%63omgu'].map(mount => config({ ...siblings, [mount]: siblings['/creative-mcp'] })),
    config({ '/': { Proxy: 'http://127.0.0.1:5000/not-a-simple-root' } }),
    config({ '/': { Proxy: 'http://127.0.0.1:5000/dir/../_hub' } }),
    config({ '/': { Proxy: 'http://127.0.0.1:99999/_hub' } }),
    config({ '/another': own['/comgu'] }), config({ '/comgu': own['/comgu'] }),
    config({ ...own, '/another': own['/comgu'] })
  ]) {
    expect(['unavailable', 'conflict']).toContain((await check(bad)).state);
    const client = daemon(bad);
    await expect(openGeminiPath(route, () => true, client)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
    expect(client.write).not.toHaveBeenCalled();
  }
  const client = daemon(config(own));
  await expect(openGeminiPath(route, () => true, client)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  expect(client.write).not.toHaveBeenCalled();
});

it('requires actual 443 eligibility and a still-valid approval before exposure', async () => {
  const caps = async (CapMap: object) => inspectGeminiRoute(route, true, async key => key === 'self'
    ? JSON.stringify({ BackendState: 'Running', Self: { DNSName: name, CapMap } }) : 'null');
  const basic = { https: null, funnel: null };
  for (const map of [{}, basic,
    { ...basic, 'https://tailscale.com/cap/funnel-ports?ports=8443,10000': null },
    { ...basic, 'https://tailscale.com/cap/funnel-ports?ports=8443&ports=443': null },
    { ...basic, 'https://other.example/cap/funnel-ports?ports=443': null },
    { ...basic, 'https://tailscale.com/other/../cap/funnel-ports?ports=443': null },
    { ...basic, 'https://tailscale.com/cap/funnel-ports?ports=8443%252C443': null }
  ])
    expect(await caps(map)).toMatchObject({ state: 'unavailable' });
  expect(await caps({ ...basic, 'https://tailscale.com/cap/funnel-ports?ports=442-448,8443': null }))
    .toEqual({ state: 'available', issuer });
  expect(await caps({ ...basic, 'https://tailscale.com/cap/funnel-ports?ports=8443%2C443': null }))
    .toEqual({ state: 'available', issuer });
  const client = daemon();
  await expect(openGeminiPath(route, vi.fn().mockReturnValueOnce(true).mockReturnValue(false), client)).rejects.toThrow();
  expect(client.write).not.toHaveBeenCalled();
});

it('preserves grants and the old pairing, binds before publishing, rechecks and cleans up on quit', async () => {
  const dir = await mkdtemp(path.join(tmpdir(), 'comgu-path-'));
  try {
    const file = path.join(dir, 'gemini-route.json');
    const prior = { ...route, issuer: 'https://' + name + ':8443', port: 43827 };
    await writeFile(file, JSON.stringify(prior));
    const client = daemon();
    const settings = {
      roots: [{ name: 'work', path: dir, enabled: true, gemini: 'read' as 'read' | undefined }],
      capabilities: { read: true, search: true, edit: false }, readOnly: true
    };
    const probe = (input: unknown, listening: boolean) => inspectGeminiRoute(input, listening, async key => {
      if (key === 'self') return JSON.stringify({ BackendState: 'Running', Self: { DNSName: name, CapMap: {
        https: null, funnel: null, 'https://tailscale.com/cap/funnel-ports?ports=443,8443,10000': null
      } } });
      if (key === 'serve') return JSON.stringify(client.get());
      return 'TCP 127.0.0.1:43827 0.0.0.0:0 LISTENING';
    });
    const approve = vi.fn(async () => true);
    const revoke = vi.fn(async () => {});
    const close = vi.fn(async () => {});
    const begin = vi.fn(async () => ({ reused: true, mcpUrl: issuer + '/mcp', workspaceLabel: 'work' }));
    const start = vi.fn(async () => ({ begin, revoke, close }));
    const open = () => createGeminiSetup(dir, approve, () => settings, start, probe,
      (candidate, valid) => openGeminiPath(candidate, valid, client));
    const setup = open();
    expect(await setup.status()).toMatchObject({ issuer: prior.issuer, state: 'ready' });
    const private443 = { ...config(), AllowFunnel: {} };
    client.set(private443);
    expect(await setup.checkRoute({ ...route, issuer: '' })).toEqual({ state: 'conflict', reason: 'private-443', issuer });
    expect(await readFile(file, 'utf8')).toBe(JSON.stringify(prior));
    expect(client.get()).toEqual(private443);
    expect(client.write).not.toHaveBeenCalled();
    expect(approve).not.toHaveBeenCalled();
    expect(start).not.toHaveBeenCalled();
    expect(revoke).not.toHaveBeenCalled();
    client.set(config());
    expect(await setup.saveRoute(route)).toMatchObject({ issuer, port: 43828, state: 'ready' });
    approve.mockResolvedValueOnce(false);
    await expect(setup.begin()).rejects.toThrow();
    expect(start).not.toHaveBeenCalled();
    expect(client.write).not.toHaveBeenCalled();
    await expect(setup.begin()).resolves.toMatchObject({ mcpUrl: issuer + '/mcp' });
    expect(start).toHaveBeenCalledBefore(client.write);
    expect(client.write).toHaveBeenCalledBefore(begin);
    expect(await setup.checkRoute(route)).toEqual({ state: 'mapped', issuer });
    await setup.close();
    expect(client.get()).toEqual(config());
    expect(close).toHaveBeenCalledOnce();
    expect(revoke).not.toHaveBeenCalled();
    expect(JSON.parse(await readFile(file, 'utf8'))).toEqual(route);
    settings.roots[0]!.gemini = undefined;
    const inherited = open();
    expect(await inherited.status()).toMatchObject({ state: 'workspace' });
    await expect(inherited.begin()).rejects.toThrow();
    expect(start).toHaveBeenCalledOnce();
    await inherited.close();
  } finally { await rm(dir, { recursive: true, force: true }); }
});

it.each([
  ['foreground-443', 'conflict', { ...config(), Foreground: { active: { TCP: { '443': { HTTPS: true } } } } }],
  ['other-host-443', 'conflict', { ...config(), AllowFunnel: { [host]: true, 'different.fixture.ts.net:443': false } }],
  ['incompatible-443', 'conflict', { ...config(), TCP: { '443': { TCPForward: '127.0.0.1:23333' } } }],
  ['private-443', 'conflict', { ...config(), AllowFunnel: {} }],
  ['root-fallback', 'conflict', config({ ...siblings, '/': { Proxy: 'http://127.0.0.1:33333/fixture-private' } })],
  ['ambiguous-mount', 'conflict', config({ ...siblings, '/bad/%66ixture': siblings['/creative-mcp'] })],
  ['namespace-conflict', 'conflict', config({ ...siblings, '/comgu': siblings['/creative-mcp'] })],
  ['partial-namespace', 'conflict', config({ ...siblings, '/comgu': own['/comgu'] })],
  ['local-port-reserved', 'conflict', config({ ...siblings, '/other': own['/comgu'] })],
  ['unsupported-config', 'unavailable', { ...config(), Services: { 'svc:fixture-private': {} } }]
] as const)('diagnostic Check classifies %s without disclosure or a write', async (reason, state, raw) => {
  const initial = JSON.stringify(raw);
  const result = await check(raw, { ...route, issuer: '' });
  expect(result).toEqual({ state, reason, issuer });
  expect(JSON.stringify(result)).not.toMatch(/fixture-private|different\.fixture|127\.0\.0\.1|33333/);
  const client = daemon(raw);
  await expect(openGeminiPath(route, () => true, client)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  expect(client.write).not.toHaveBeenCalled();
  expect(JSON.stringify(client.get())).toBe(initial);
});

it('diagnostic Check distinguishes missing Funnel policy from an occupied listener without extra probes', async () => {
  const main = { BackendState: 'Running', Self: { DNSName: name, CapMap: {
    https: null, funnel: null, 'https://tailscale.com/cap/funnel-ports?ports=443': null
  } } };
  const read = vi.fn(async key => key === 'self' ? JSON.stringify(main) : key === 'serve'
    ? JSON.stringify(config()) : 'TCP 127.0.0.1:43828 0.0.0.0:0 LISTENING');
  expect(await inspectGeminiRoute({ ...route, issuer: '' }, false, read)).toEqual({ state: 'port-busy', issuer });
  expect(read.mock.calls).toEqual([['self'], ['serve'], ['ports']]);
  read.mockClear();
  Reflect.deleteProperty(main.Self.CapMap, 'funnel');
  expect(await inspectGeminiRoute({ ...route, issuer: '' }, false, read)).toEqual({
    state: 'unavailable', reason: 'funnel-policy', issuer
  });
  expect(read.mock.calls).toEqual([['self'], ['serve']]);
});
