/**
 * No machine state, no real CLI, sockets, tokens or Windows clicks. Tests the
 * real route parser / setup persistence with injected Tailscale status and a
 * denied prompt. A pass cannot establish that a live Funnel was unchanged.
 */
import { mkdir, mkdtemp, rm, readFile, readdir, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import { inspectGeminiRoute } from '../src/main/gemini-route.js';
import { createGeminiSetup } from '../src/main/gemini-setup.js';

vi.mock('../src/main/gemini-connection.js', () => ({
  startGeminiConnection: vi.fn(), revokeStoredGeminiPairing: vi.fn()
}));

const scratch: string[] = [];
afterEach(async () => {
  for (const dir of scratch.splice(0)) await rm(dir, { recursive: true, force: true });
});

const host = 'lab.demo.ts.net';
const legacy = 'https://' + host;
const address = host + ':443';
const route = { issuer: legacy + ':8443', selectedRoot: 'sample', port: 56001 };
const coexist = (creativePort = 55001, tesseractPort = 43821) => ({
  TCP: { 443: { HTTPS: true } },
  Web: { [address]: { Handlers: {
    '/creative-mcp': { Proxy: 'http://127.0.0.1:' + creativePort },
    '/tesseract-gemini/': { Proxy: 'http://127.0.0.1:' + tesseractPort + '/' }
  } } },
  AllowFunnel: { [address]: true }
});
const inspect = (map: object) => vi.fn(async (key: 'self' | 'serve' | 'ports') => {
  if (key === 'self') return JSON.stringify({ BackendState: 'Running', Self: { DNSName: host + '.' } });
  if (key === 'serve') return JSON.stringify(map);
  if (key === 'ports') return 'TCP  127.0.0.1:55001   0.0.0.0:0   LISTENING\r\n';
  throw new Error('Unexpected CLI operation');
});

it.each([8443, 10000])('keeps existing named :443 handlers outside a dedicated :%i inspection', async port => {
  for (const config of [coexist(), { Foreground: { external: coexist() } }]) {
    const read = inspect(config);
    const issuer = legacy + ':' + port;
    expect(await inspectGeminiRoute({ ...route, issuer }, false, read)).toEqual({ state: 'available', issuer });
    expect(read.mock.calls).toEqual([['self'], ['serve'], ['ports']]);
    expect(await inspectGeminiRoute({ ...route, issuer: legacy }, false, read)).toEqual({ state: 'conflict' });
    // Even a plausible prefix is not an approved new origin.
    read.mockClear();
    for (const suffix of ['/creative-mcp', '/tesseract-gemini', '/comgu-gemini']) {
      expect(await inspectGeminiRoute({ ...route, issuer: legacy + suffix }, false, read)).toEqual({ state: 'invalid' });
    }
    expect(read).not.toHaveBeenCalled();
  }
});

it('refuses to bind a local port already targeted by either named :443 handler, foreground or background', async () => {
  for (const map of [coexist(route.port), coexist(55001, route.port)]) {
    for (const config of [map, { Foreground: { external: map } }]) {
      for (const issuer of [route.issuer, legacy + ':10000']) {
        const read = inspect(config);
        expect(await inspectGeminiRoute({ ...route, issuer }, false, read)).toEqual({ state: 'conflict', issuer });
        expect(read.mock.calls).toEqual([['self'], ['serve']]);
      }
    }
  }
});

it.each([legacy, route.issuer, legacy + ':10000'])('does not migrate or widen %s on open, failed save, cancel, or restart', async issuer => {
  const dir = await mkdtemp(path.join(tmpdir(), 'comgu-qa-443-'));
  scratch.push(dir);
  const project = path.join(dir, 'sample');
  const other = path.join(dir, 'other');
  for (const folder of [project, other]) await mkdir(folder);
  const settings = {
    roots: [
      { name: 'sample', path: project, enabled: true, gemini: 'read' as const },
      { name: 'other', path: other, enabled: true, gemini: 'off' as const }
    ],
    capabilities: { read: true, search: true, edit: false }, readOnly: true
  };
  const file = path.join(dir, 'gemini-route.json');
  const existing = { ...route, issuer };
  const bytes = '\uFEFF' + JSON.stringify(existing, null, 2) + '\r\n';
  await writeFile(file, bytes, { flag: 'wx' });
  const initial = structuredClone(settings);
  const read = inspect(coexist());
  const confirm = vi.fn(async (_candidate: typeof route) => false);
  const start = vi.fn();
  const check = (input: unknown, listening: boolean) => inspectGeminiRoute(input, listening, read);
  const open = () => createGeminiSetup(dir, confirm, () => settings, start, check);
  const setup = open();
  const expected = { state: 'ready', root: 'sample', issuer, port: route.port };
  try {
    expect(await setup.status()).toMatchObject(expected);
    expect(confirm).not.toHaveBeenCalled();
    expect(read).not.toHaveBeenCalled();
    for (const bad of [legacy, legacy + '/creative-mcp', legacy + '/tesseract-gemini', legacy + '/comgu-gemini']) {
      await expect(setup.saveRoute({ ...route, issuer: bad })).rejects.toThrow('GEMINI_ROUTE_INVALID');
    }
    await expect(setup.begin()).rejects.toThrow();
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(confirm.mock.calls[0]?.[0]).toEqual(existing);
    expect(await setup.status()).toMatchObject(expected);
  } finally { await setup.close(); }
  const restart = open();
  try { expect(await restart.status()).toMatchObject(expected); }
  finally { await restart.close(); }
  expect(start).not.toHaveBeenCalled();
  expect(confirm).toHaveBeenCalledTimes(1);
  expect(settings).toEqual(initial);
  expect(await readFile(file, 'utf8')).toBe(bytes);
  expect((await readdir(dir)).sort()).toEqual(['gemini-route.json', 'other', 'sample']);
});
