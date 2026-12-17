import { access, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { expect, it, vi } from 'vitest';
import { createGeminiSetup } from '../src/main/gemini-setup.js';

vi.mock('../src/main/gemini-connection.js', () => ({ startGeminiConnection: vi.fn(), revokeStoredGeminiPairing: vi.fn() }));

const zrok = { issuer: 'https://comgu-route-fixture.shares.zrok.io', selectedRoot: 'work' };
const oldTS = { issuer: 'https://fixture.tailnet.ts.net:8443', selectedRoot: 'work', port: 43827 };
const oldZrok = { issuer: 'https://previous-name.shares.zrok.io', selectedRoot: 'work' };

async function fixture(t: { onTestFinished: (action: () => Promise<void>) => void }, seedOldZrok = false) {
  const dir = await mkdtemp(path.join(tmpdir(), 'comgu-zrok-settings-'));
  const tsFile = path.join(dir, 'gemini-route.json');
  const zrokFile = path.join(dir, 'gemini-zrok-route.json');
  const tsBytes = JSON.stringify(oldTS, null, 2) + '\n';
  const zrokBytes = JSON.stringify(oldZrok, null, 2) + '\n';
  await writeFile(tsFile, tsBytes);
  if (seedOldZrok) await writeFile(zrokFile, zrokBytes);
  const settings = {
    roots: [{ name: 'work', path: dir, enabled: true, gemini: 'read' as 'off' | 'read' }],
    capabilities: { read: true, search: true }, readOnly: true
  };
  const confirm = vi.fn(async (..._details: unknown[]) => true);
  const close = vi.fn(async () => {});
  const revoke = vi.fn(async () => {});
  const proveZrok = vi.fn(async (valid: () => Promise<boolean>) => {
    if (!await valid()) throw new Error('GEMINI_CANDIDATE_NOT_READY');
  });
  const status = vi.fn(async () => ({ paired: false, readSucceeded: false }));
  const start = vi.fn(async (options: { issuer: string }) => ({ close, revoke, proveZrok, status,
    begin: vi.fn(async () => ({ workspaceLabel: 'work', mcpUrl: options.issuer + '/mcp', clientId: 'test-id',
      clientSecret: 'test-secret', pin: 'K7FZ-PE5M-8YD4' })) }));
  const inspect = vi.fn(async () => ({ state: 'mapped' as const, issuer: oldTS.issuer }));
  const openFunnel = vi.fn(async () => { throw new Error('unrelated route change'); });
  const onInterstitial = vi.fn(async (_issuer: string, _stillCurrent: () => Promise<boolean>) => {});
  const setup = createGeminiSetup(dir, confirm, () => settings, start, inspect, openFunnel, undefined, onInterstitial);
  t.onTestFinished(async () => {
    try { await setup.close(); }
    finally { await rm(dir, { recursive: true, force: true }); }
  });
  expect(setup.connectZrok, 'this build must keep independently controlled zrok setup').toBeTypeOf('function');
  return { tsFile, zrokFile, tsBytes, zrokBytes, setup, settings, confirm, start, inspect, openFunnel,
    proveZrok, status, close, revoke, onInterstitial };
}

it('only stores a new zrok profile after deliberate native consent and a complete proof, without reading Tailscale', async t => {
  const f = await fixture(t, true);
  expect((await f.setup.zrokStatus()).saved).toEqual(oldZrok);
  expect(f.proveZrok).not.toHaveBeenCalled();
  const result = await f.setup.connectZrok(zrok);
  expect(result.mcpUrl).toBe(zrok.issuer + '/mcp');
  expect(result.setup).toMatchObject({ saved: zrok, listening: true, paired: false });
  expect(f.confirm).toHaveBeenCalledExactlyOnceWith({ ...zrok, port: 43829 }, undefined, 'zrok');
  expect(f.start).toHaveBeenCalledWith(expect.objectContaining({ ...zrok, provider: 'zrok', port: 43829 }));
  expect(f.proveZrok).toHaveBeenCalledOnce();
  expect(f.inspect).not.toHaveBeenCalled();
  expect(f.openFunnel).not.toHaveBeenCalled();
  expect(await readFile(f.tsFile, 'utf8')).toBe(f.tsBytes);
  expect(JSON.parse(await readFile(f.zrokFile, 'utf8'))).toEqual(zrok);
  await expect(f.setup.begin()).rejects.toThrow('GEMINI_ZROK_BUSY');
  await f.setup.stopZrok();
  expect(f.close).toHaveBeenCalledOnce();
  expect(f.revoke).not.toHaveBeenCalled();
  expect((await f.setup.zrokStatus()).listening).toBe(false);
  expect(await readFile(f.tsFile, 'utf8')).toBe(f.tsBytes);
});

it('native cancellation performs no bind, proof, state change or Tailscale read', async t => {
  const f = await fixture(t, true);
  f.confirm.mockResolvedValueOnce(false);
  await expect(f.setup.connectZrok(zrok)).rejects.toThrow('GEMINI_CANCELLED');
  expect(f.start).not.toHaveBeenCalled();
  expect(f.proveZrok).not.toHaveBeenCalled();
  expect(f.inspect).not.toHaveBeenCalled();
  expect(await readFile(f.tsFile, 'utf8')).toBe(f.tsBytes);
  expect(await readFile(f.zrokFile, 'utf8')).toBe(f.zrokBytes);
});

for (const paired of [false, true]) it(`does not repeat proof or replace a running zrok listener (paired: ${paired})`, async t => {
  const f = await fixture(t);
  await f.setup.connectZrok(zrok);
  f.status.mockResolvedValue({ paired, readSucceeded: paired });
  f.proveZrok.mockRejectedValueOnce(new Error('GEMINI_ZROK_UNREACHABLE'));
  const saved = await readFile(f.zrokFile, 'utf8');
  await expect(f.setup.connectZrok(zrok)).rejects.toThrow('GEMINI_ZROK_BUSY');
  expect(f.confirm).toHaveBeenCalledOnce();
  expect(f.start).toHaveBeenCalledOnce();
  expect(f.proveZrok).toHaveBeenCalledOnce();
  expect(f.close).not.toHaveBeenCalled();
  expect(f.revoke).not.toHaveBeenCalled();
  expect((await f.setup.zrokStatus())).toMatchObject({ saved: zrok, listening: true, paired });
  expect(await readFile(f.zrokFile, 'utf8')).toBe(saved);
  expect(await readFile(f.tsFile, 'utf8')).toBe(f.tsBytes);
});

it('an interstitial closes only the candidate and never prepares pairing or persists the draft', async t => {
  const f = await fixture(t);
  f.proveZrok.mockRejectedValueOnce(new Error('GEMINI_ZROK_INTERSTITIAL'));
  await expect(f.setup.connectZrok(zrok)).rejects.toThrow('GEMINI_ZROK_INTERSTITIAL');
  expect(f.proveZrok).toHaveBeenCalledOnce();
  const runtime = await f.start.mock.results[0]!.value;
  expect(runtime.begin).not.toHaveBeenCalled();
  expect(f.close).toHaveBeenCalledOnce();
  expect(f.revoke).not.toHaveBeenCalled();
  await expect(access(f.zrokFile)).rejects.toMatchObject({ code: 'ENOENT' });
  expect(await readFile(f.tsFile, 'utf8')).toBe(f.tsBytes);
});

it('offers manual review only after the warning closes the candidate; starting again needs fresh approval and proof', async t => {
  const f = await fixture(t, true);
  let observation: unknown, checkAgain: (() => Promise<boolean>) | undefined;
  f.onInterstitial.mockImplementationOnce(async (issuer, stillCurrent) => {
    checkAgain = stillCurrent;
    observation = {
      issuer,
      allowed: await stillCurrent(),
      listenerClosed: f.close.mock.calls.length === 1,
      listenerActive: (await f.setup.zrokStatus()).listening,
      saved: await readFile(f.zrokFile, 'utf8'),
      pairingStarted: (await f.start.mock.results[0]!.value).begin.mock.calls.length
    };
  });
  f.proveZrok.mockRejectedValueOnce(new Error('GEMINI_ZROK_INTERSTITIAL'));
  await expect(f.setup.connectZrok(zrok)).rejects.toThrow('GEMINI_ZROK_INTERSTITIAL');
  expect(f.onInterstitial).toHaveBeenCalledOnce();
  expect(observation).toEqual({ issuer: zrok.issuer, allowed: true, listenerClosed: true,
    listenerActive: false, saved: f.zrokBytes, pairingStarted: 0 });
  expect(await checkAgain?.()).toBe(false);
  expect(f.confirm).toHaveBeenCalledOnce();
  expect(f.proveZrok).toHaveBeenCalledOnce();
  f.confirm.mockResolvedValueOnce(false);
  await expect(f.setup.connectZrok(zrok)).rejects.toThrow('GEMINI_CANCELLED');
  expect(f.proveZrok).toHaveBeenCalledOnce();
  expect((await f.setup.connectZrok(zrok)).mcpUrl).toBe(zrok.issuer + '/mcp');
  expect(f.confirm).toHaveBeenCalledTimes(3);
  expect(f.proveZrok).toHaveBeenCalledTimes(2);
  expect(f.onInterstitial).toHaveBeenCalledOnce();
  expect(await readFile(f.tsFile, 'utf8')).toBe(f.tsBytes);
});

it('does not show a stale warning from a folder disabled while the failed candidate closes', async t => {
  const f = await fixture(t, true);
  f.proveZrok.mockRejectedValueOnce(new Error('GEMINI_ZROK_INTERSTITIAL'));
  f.close.mockImplementationOnce(async () => { f.settings.roots[0]!.gemini = 'off'; });
  await expect(f.setup.connectZrok(zrok)).rejects.toThrow('GEMINI_ZROK_INTERSTITIAL');
  expect(f.onInterstitial).not.toHaveBeenCalled();
  expect((await f.setup.zrokStatus()).listening).toBe(false);
  expect(await readFile(f.zrokFile, 'utf8')).toBe(f.zrokBytes);
});

it('rechecks identity during manual review and keeps the original blocked state if presentation fails', async t => {
  const f = await fixture(t, true);
  const allowed: boolean[] = [];
  f.onInterstitial.mockImplementationOnce(async (_issuer, stillCurrent) => {
    allowed.push(await stillCurrent());
    f.settings.roots[0]!.gemini = 'off';
    allowed.push(await stillCurrent());
    throw new Error('native window closed');
  });
  f.proveZrok.mockRejectedValueOnce(new Error('GEMINI_ZROK_INTERSTITIAL'));
  await expect(f.setup.connectZrok(zrok)).rejects.toThrow('GEMINI_ZROK_INTERSTITIAL');
  expect(allowed).toEqual([true, false]);
  expect((await f.setup.zrokStatus()).listening).toBe(false);
  expect(await readFile(f.zrokFile, 'utf8')).toBe(f.zrokBytes);
});

it('does not offer manual review when an error comes from after proof', async t => {
  const f = await fixture(t, true);
  f.proveZrok.mockImplementationOnce(async valid => {
    if (!await valid()) throw new Error('GEMINI_CANDIDATE_NOT_READY');
    const runtime = await f.start.mock.results[0]!.value;
    runtime.begin.mockRejectedValueOnce(new Error('GEMINI_ZROK_INTERSTITIAL'));
  });
  await expect(f.setup.connectZrok(zrok)).rejects.toThrow('GEMINI_ZROK_INTERSTITIAL');
  expect(f.onInterstitial).not.toHaveBeenCalled();
  expect(await readFile(f.zrokFile, 'utf8')).toBe(f.zrokBytes);
});

it('refuses a new public probe when the current folder or independent profile changes during confirmation', async t => {
  const f = await fixture(t, true);
  f.confirm.mockImplementationOnce(async () => {
    f.settings.roots[0]!.gemini = 'off';
    return true;
  });
  await expect(f.setup.connectZrok(zrok)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  expect(f.start).not.toHaveBeenCalled();
  expect(f.proveZrok).not.toHaveBeenCalled();
  expect(await readFile(f.zrokFile, 'utf8')).toBe(f.zrokBytes);
});

it('does not move a live Tailscale listener or accept a renderer-chosen target port', async t => {
  const f = await fixture(t);
  await expect(f.setup.connectZrok({ ...zrok, port: 43827 })).rejects.toThrow('GEMINI_ROUTE_INVALID');
  await f.setup.begin();
  const consentCount = f.confirm.mock.calls.length;
  await expect(f.setup.connectZrok(zrok)).rejects.toThrow('GEMINI_ZROK_BUSY');
  expect(f.confirm).toHaveBeenCalledTimes(consentCount);
  expect(f.proveZrok).not.toHaveBeenCalled();
  expect(f.close).not.toHaveBeenCalled();
  expect(await readFile(f.tsFile, 'utf8')).toBe(f.tsBytes);
});
