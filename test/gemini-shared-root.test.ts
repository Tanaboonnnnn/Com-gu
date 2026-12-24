import { expect, it, vi } from 'vitest';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createGeminiSetup } from '../src/main/gemini-setup.js';

vi.mock('../src/main/gemini-connection.js', () => ({ startGeminiConnection: vi.fn(), revokeStoredGeminiPairing: vi.fn() }));
import { inspectGeminiRoute } from '../src/main/gemini-route.js';
import * as reservation from '../src/main/gemini-path.js';

const hostname = 'fixture.example.ts.net';
const host = hostname + ':443';
const issuer = 'https://' + hostname + '/comgu';
const route = { selectedRoot: 'work', issuer, port: 43828 };
const proxy = (port: number, path = '') => ({ Proxy: 'http://127.0.0.1:' + port + path });
const handlers = {
  '/': proxy(43820),
  '/creative-mcp': proxy(43822),
  '/tesseract-gemini': proxy(43821),
  '/.well-known/oauth-authorization-server/tesseract-gemini': proxy(43821, '/.well-known/oauth-authorization-server'),
  '/.well-known/oauth-protected-resource/tesseract-gemini/mcp': proxy(43821, '/.well-known/oauth-protected-resource/mcp')
};
const mounts = {
  '/comgu': proxy(route.port),
  '/.well-known/oauth-protected-resource/comgu/mcp': proxy(route.port, '/.well-known/oauth-protected-resource/mcp'),
  '/.well-known/oauth-authorization-server/comgu': proxy(route.port, '/.well-known/oauth-authorization-server')
};
const serve = (Handlers: Record<string, unknown> = handlers) => ({
  TCP: { '443': { HTTPS: true } },
  Web: { [host]: { Handlers } },
  AllowFunnel: { [host]: true }
});
const check = (config: unknown, listening = false, input: unknown = route) => inspectGeminiRoute(input, listening, async which => which === 'self'
  ? JSON.stringify({ BackendState: 'Running', Self: { DNSName: hostname, CapMap: {
      https: null, funnel: null, 'https://tailscale.com/cap/funnel-ports?ports=443': null
    } } })
  : which === 'serve' ? JSON.stringify(config) : 'TCP 127.0.0.1:10000 0.0.0.0:0 LISTENING');

it('offers only an advisory reservation for a simple already-public root, preserving strict defaults', async () => {
  expect(await check(serve())).toEqual({ state: 'available', issuer, reservationRequired: true });
  expect(reservation.inspectPathMapping(serve(), hostname, route.port)).toBe('conflict');
  expect(await check(serve({ ...handlers, '/': proxy(43820, '/_hub') }))).toEqual({ state: 'available', issuer });
  expect(await check(serve({ ...handlers, ...mounts }))).toMatchObject({ state: 'conflict' });
});

it('does not offer reservation over unsafe or overlapping ownership', async () => {
  for (const raw of [
    { ...serve(), AllowFunnel: {} },
    { ...serve(), Foreground: { session: { TCP: { '443': { HTTPS: true } } } } },
    { ...serve(), AllowFunnel: { [host]: true, 'another.example.ts.net:443': true } },
    { ...serve(), Services: { 'svc:fixture': {} } },
    serve({ ...handlers, '/': { Proxy: 'http://localhost:43820' } }),
    serve({ ...handlers, '/': { Proxy: 'http://[::1]:43820' } }),
    serve({ ...handlers, '/': proxy(43820, '/other') }),
    serve({ ...handlers, '/': proxy(route.port) }),
    serve({ ...handlers, '/comgu/extra': proxy(43820) }),
    serve({ ...handlers, '/comgu': mounts['/comgu'] }),
    serve({ ...handlers, '/.well-known/oauth-authorization-server': proxy(43820) }),
    serve({ ...handlers, '/.well-known/oauth-protected-resource/comgu': proxy(43820) })
  ]) {
    const result = await check(raw);
    expect(['conflict', 'unavailable']).toContain(result.state);
    expect(result).not.toHaveProperty('reservationRequired');
  }
});

function daemon(config: unknown = serve()) {
  let generation = 1;
  let value = structuredClone(config);
  const set = (config: unknown) => { value = structuredClone(config); ++generation; };
  return {
    get: () => structuredClone(value),
    set,
    read: vi.fn(async () => ({ config: structuredClone(value), etag: String(generation) })),
    write: vi.fn(async (config: unknown, etag: string) => {
      if (etag !== String(generation)) throw new Error('412');
      set(config);
    })
  };
}

it('attests once before binding the exact root and owns only the three added paths', async () => {
  const client = daemon();
  await expect(reservation.openGeminiPath(route, () => true, client)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  expect(client.write).not.toHaveBeenCalled();
  const consent = vi.fn(async () => true);
  const approval = await reservation.authorizeGeminiPathReservation(route, async () => true, consent, client);
  expect(consent).toHaveBeenCalledOnce();
  expect(client.write).not.toHaveBeenCalled();
  expect(approval).toBeDefined();
  const lease = await reservation.openGeminiPath(route, () => true, client, approval!);
  expect(client.write).toHaveBeenCalledExactlyOnceWith(serve({ ...handlers, ...mounts }), '1');
  expect(await lease.verifyReservation?.()).toBe(true);
  expect(client.get()).toEqual(serve({ ...handlers, ...mounts }));
  expect(await check(client.get(), true)).toEqual({ state: 'mapped', issuer, reservationRequired: true });
  await lease.close();
  expect(client.get()).toEqual(serve());
  await expect(reservation.openGeminiPath(route, () => true, client, approval!)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  expect(client.write).toHaveBeenCalledTimes(2);
});

it('does not write on cancellation or on any scope, route or daemon change after consent', async () => {
  const client = daemon();
  const nope = vi.fn(async () => false);
  expect(await reservation.authorizeGeminiPathReservation(route, async () => true, nope, client)).toBeUndefined();
  expect(nope).toHaveBeenCalledOnce();
  expect(client.write).not.toHaveBeenCalled();

  let current = true;
  const attest = () => reservation.authorizeGeminiPathReservation(route, async () => current, async () => true, client);
  const forOther = await attest();
  await expect(reservation.openGeminiPath({ ...route, selectedRoot: 'different' }, () => true, client, forOther!))
    .rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  const beforeScopeChange = await attest();
  current = false;
  await expect(reservation.openGeminiPath(route, () => true, client, beforeScopeChange!)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  current = true;
  const beforeConfigChange = await attest();
  client.set(serve({ ...handlers, '/other': proxy(43825) }));
  await expect(reservation.openGeminiPath(route, () => true, client, beforeConfigChange!)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  expect(client.write).not.toHaveBeenCalled();
  expect(client.get()).toEqual(serve({ ...handlers, '/other': proxy(43825) }));
});

it('reports an uncertain write without replaying it or removing another mapping', async () => {
  const client = daemon();
  const bound = await reservation.authorizeGeminiPathReservation(route, async () => true, async () => true, client);
  client.write.mockImplementationOnce(async config => {
    client.set(config);
    throw new Error('simulated lost acknowledgement');
  });
  await expect(reservation.openGeminiPath(route, () => true, client, bound!)).rejects.toThrow('GEMINI_PATH_UNCERTAIN');
  expect(client.write).toHaveBeenCalledOnce();
  expect(client.get()).toEqual(serve({ ...handlers, ...mounts }));
});


async function localSetup(hasPrior = true) {
  const dir = await mkdtemp(path.join(tmpdir(), 'comgu-root-optin-'));
  const file = path.join(dir, 'gemini-route.json');
  const old = { ...route, issuer: 'https://' + hostname + ':8443', port: 43827 };
  const oldBytes = JSON.stringify(old, null, 2) + '\n';
  if (hasPrior) await writeFile(file, oldBytes);
  const client = daemon();
  const confirm = vi.fn(async (..._args: unknown[]) => true);
  const close = vi.fn(async () => {});
  const revoke = vi.fn(async () => {});
  const begin = vi.fn(async () => ({ workspaceLabel: 'work', mcpUrl: issuer + '/mcp',
    clientId: 'synthetic-client', clientSecret: 'synthetic-secret', pin: '123456' }));
  const start = vi.fn(async () => ({ begin, close, revoke, status: async () => ({ paired: false, readSucceeded: false }) }));
  const settings = {
    roots: [{ name: 'work', path: dir, enabled: true, gemini: 'read' as 'read' | 'off' }],
    capabilities: { read: true, search: true }, readOnly: true
  };
  const setup = createGeminiSetup(dir, confirm, () => settings, start,
    (input, listening) => check(client.get(), listening, input),
    (input, valid, approval) => reservation.openGeminiPath(input, valid, client, approval),
    (input, valid, consent) => reservation.authorizeGeminiPathReservation(input, valid, consent, client));
  return {
    dir, file, old, oldBytes, client, confirm, settings, setup, close, revoke, begin, start,
    async dispose() {
      try { await setup.close(); }
      finally { await rm(dir, { recursive: true, force: true }); }
    }
  };
}

it('never saves an advisory candidate; Cancel preserves the exact previous profile and none of its routes change', async () => {
  const f = await localSetup();
  try {
    expect(await f.setup.checkRoute(route)).toEqual({ state: 'available', issuer, reservationRequired: true });
    expect(await readFile(f.file, 'utf8')).toBe(f.oldBytes);
    await expect(f.setup.saveRoute(route)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
    expect(f.confirm).not.toHaveBeenCalled();
    f.confirm.mockResolvedValueOnce(false);
    await expect(f.setup.connectDraft(route)).rejects.toThrow('Gemini connection was not approved');
    expect(f.confirm).toHaveBeenCalledExactlyOnceWith(route, undefined, 'shared-root');
    expect(f.start).not.toHaveBeenCalled();
    expect(f.client.write).not.toHaveBeenCalled();
    expect(f.revoke).not.toHaveBeenCalled();
    expect(await readFile(f.file, 'utf8')).toBe(f.oldBytes);
    expect(await f.setup.status()).toMatchObject({ state: 'ready', issuer: f.old.issuer, port: f.old.port });
  } finally { await f.dispose(); }
});

it('only returns new credentials and persists the draft after approved CAS and local setup verification', async () => {
  const f = await localSetup();
  try {
    f.confirm.mockImplementationOnce(async () => {
      expect(f.start).not.toHaveBeenCalled();
      expect(await readFile(f.file, 'utf8')).toBe(f.oldBytes);
      return true;
    });
    f.begin.mockImplementationOnce(async () => {
      expect(await readFile(f.file, 'utf8')).toBe(f.oldBytes);
      expect(f.client.get()).toEqual(serve({ ...handlers, ...mounts }));
      return { workspaceLabel: 'work', mcpUrl: issuer + '/mcp', clientId: 'synthetic-client',
        clientSecret: 'synthetic-secret', pin: '123456' };
    });
    const result = await f.setup.connectDraft(route);
    expect(f.confirm).toHaveBeenCalledExactlyOnceWith(route, undefined, 'shared-root');
    expect(result).toMatchObject({
      mcpUrl: issuer + '/mcp', setup: { issuer, port: route.port, listening: true, paired: false }
    });
    expect(JSON.parse(await readFile(f.file, 'utf8'))).toEqual(route);
    expect(f.start).toHaveBeenCalledBefore(f.client.write);
    expect(f.client.write).toHaveBeenCalledBefore(f.begin);
    expect(f.revoke).not.toHaveBeenCalled();
    expect(await f.setup.checkRoute(route)).toEqual({ state: 'mapped', issuer, reservationRequired: true });
    await f.setup.close();
    expect(f.client.get()).toEqual(serve());
    expect(f.close).toHaveBeenCalledOnce();
  } finally { await f.dispose(); }
});

it('leaves concurrent profile edits and unrelated routes alone', async () => {
  const f = await localSetup();
  try {
    f.confirm.mockImplementationOnce(async () => {
      await writeFile(f.file, JSON.stringify({ ...f.old, port: 50002 }));
      return true;
    });
    await expect(f.setup.connectDraft(route)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
    expect(f.start).not.toHaveBeenCalled();
    expect(f.client.write).not.toHaveBeenCalled();
    expect(JSON.parse(await readFile(f.file, 'utf8'))).toEqual({ ...f.old, port: 50002 });

    const changed = serve({ ...handlers, '/another-app': proxy(43825) });
    f.confirm.mockImplementationOnce(async () => {
      f.client.set(changed);
      return true;
    });
    await expect(f.setup.connectDraft(route)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
    expect(f.client.write).not.toHaveBeenCalled();
    expect(f.client.get()).toEqual(changed);
    expect(JSON.parse(await readFile(f.file, 'utf8'))).toEqual({ ...f.old, port: 50002 });
    expect(f.close).toHaveBeenCalledOnce();
    expect(f.revoke).not.toHaveBeenCalled();
  } finally { await f.dispose(); }
});

it('retains the old settings when local pairing preparation fails after a definite publication', async () => {
  const f = await localSetup();
  try {
    f.begin.mockRejectedValueOnce(new Error('synthetic arm problem'));
    await expect(f.setup.connectDraft(route)).rejects.toThrow('synthetic arm problem');
    expect(await readFile(f.file, 'utf8')).toBe(f.oldBytes);
    expect(f.start).toHaveBeenCalledOnce();
    expect(f.client.write).toHaveBeenCalledTimes(2);
    expect(f.client.get()).toEqual(serve());
    expect(f.revoke).not.toHaveBeenCalled();
  } finally { await f.dispose(); }
});

it('rejects the second Connect while awaiting native consent; Quit invalidates the first without a write', async () => {
  const f = await localSetup();
  let entered!: () => void;
  const shown = new Promise<void>(resolve => { entered = resolve; });
  let finish!: (approved: boolean) => void;
  try {
    f.confirm.mockImplementationOnce(async () => {
      entered();
      return new Promise(resolve => { finish = resolve; });
    });
    const request = f.setup.connectDraft(route).catch(error => error);
    await shown;
    await expect(f.setup.connectDraft(route)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
    const closing = f.setup.close();
    finish(true);
    expect(await request).toBeInstanceOf(Error);
    await closing;
    expect(f.confirm).toHaveBeenCalledOnce();
    expect(f.start).not.toHaveBeenCalled();
    expect(f.client.write).not.toHaveBeenCalled();
    expect(await readFile(f.file, 'utf8')).toBe(f.oldBytes);
  } finally { await f.dispose(); }
});


it('does not expose a transient draft as the saved route or accept a concurrent Check', async () => {
  const f = await localSetup();
  let wake!: () => void;
  const preparing = new Promise<void>(resolve => { wake = resolve; });
  let finish!: () => void;
  try {
    f.begin.mockImplementationOnce(async () => {
      wake();
      await new Promise<void>(resolve => { finish = resolve; });
      return { workspaceLabel: 'work', mcpUrl: issuer + '/mcp', clientId: 'synthetic-client',
        clientSecret: 'synthetic-secret', pin: '123456' };
    });
    const connecting = f.setup.connectDraft(route);
    await preparing;
    expect(await f.setup.status()).toEqual({ state: 'restart', configPath: f.file, listening: true });
    expect(await f.setup.checkRoute(route)).toEqual({ state: 'unavailable' });
    expect(await readFile(f.file, 'utf8')).toBe(f.oldBytes);
    finish();
    await expect(connecting).resolves.toMatchObject({ setup: { issuer, port: route.port } });
    expect(JSON.parse(await readFile(f.file, 'utf8'))).toEqual(route);
  } finally { finish?.(); await f.dispose(); }
});

it('keeps a clean profile missing on Cancel and creates it only after a successful local draft connection', async () => {
  const f = await localSetup(false);
  try {
    expect(await f.setup.status()).toEqual({ state: 'missing', configPath: f.file });
    expect(await f.setup.checkRoute(route)).toEqual({ state: 'available', issuer, reservationRequired: true });
    f.confirm.mockResolvedValueOnce(false);
    await expect(f.setup.connectDraft(route)).rejects.toThrow('Gemini connection was not approved');
    await expect(readFile(f.file)).rejects.toMatchObject({ code: 'ENOENT' });
    expect(f.client.write).not.toHaveBeenCalled();
    expect(f.start).not.toHaveBeenCalled();

    await expect(f.setup.connectDraft(route)).resolves.toMatchObject({ setup: { state: 'ready', issuer, paired: false } });
    expect(JSON.parse(await readFile(f.file, 'utf8'))).toEqual(route);
  } finally { await f.dispose(); }
});
