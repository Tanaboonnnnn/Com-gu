import { access, mkdtemp, readFile, realpath, rename, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createHash, randomUUID } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';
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
  const resumeFile = path.join(dir, 'gemini-zrok-resume.json');
  const tsBytes = JSON.stringify(oldTS, null, 2) + '\n';
  const zrokBytes = JSON.stringify(oldZrok, null, 2) + '\n';
  await writeFile(tsFile, tsBytes);
  if (seedOldZrok) await writeFile(zrokFile, zrokBytes);
  const settings = {
    roots: [{ name: 'work', path: dir, enabled: true, gemini: 'read' as 'off' | 'read' }],
    capabilities: { read: true, search: true, edit: true }, readOnly: false
  };
  const confirm = vi.fn(async (..._details: unknown[]) => true);
  const close = vi.fn(async () => {});
  const revoke = vi.fn(async () => {});
  const proveZrok = vi.fn(async (valid: () => Promise<boolean>) => {
    if (!await valid()) throw new Error('GEMINI_CANDIDATE_NOT_READY');
  });
  const status = vi.fn(async () => ({ paired: false, readSucceeded: false }));
  const canResume = vi.fn(async () => true);
  const start = vi.fn(async (options: { issuer: string; stillAllowed?: () => boolean }) => ({ close, revoke, proveZrok, status, canResume,
    begin: vi.fn(async () => ({ workspaceLabel: 'work', mcpUrl: options.issuer + '/mcp', clientId: 'test-id',
      clientSecret: 'test-secret', pin: 'K7FZ-PE5M-8YD4' })) }));
  const inspect = vi.fn(async () => ({ state: 'mapped' as const, issuer: oldTS.issuer }));
  const openFunnel = vi.fn(async () => { throw new Error('unrelated route change'); });
  const onInterstitial = vi.fn(async (_issuer: string, _stillCurrent: () => Promise<boolean>) => {});
  const newSetup = () => createGeminiSetup(dir, confirm, () => settings, start, inspect, openFunnel, undefined, onInterstitial);
  const setup = newSetup();
  t.onTestFinished(async () => {
    try { await setup.close(); }
    finally { await rm(dir, { recursive: true, force: true }); }
  });
  expect(setup.connectZrok, 'this build must keep independently controlled zrok setup').toBeTypeOf('function');
  return { dir, tsFile, zrokFile, resumeFile, tsBytes, zrokBytes, setup, settings, confirm, start, inspect, openFunnel,
    proveZrok, status, canResume, close, revoke, onInterstitial, newSetup };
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
  expect(JSON.parse(await readFile(f.resumeFile, 'utf8'))).toMatchObject({ ...zrok, schema: 1, active: true,
    routeIdentity: expect.stringMatching(/^[0-9a-f]{64}$/), scope: expect.stringMatching(/^[0-9a-f]{64}$/), capabilities: 3 });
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


it('restores the exact verified and paired zrok route after process restart without arming or touching Tailscale', async t => {
  const f = await fixture(t);
  await f.setup.connectZrok(zrok);
  await f.setup.close();
  const restarted = f.newSetup();
  t.onTestFinished(() => restarted.close());
  f.status.mockResolvedValue({ paired: true, readSucceeded: false });
  await restarted.restoreZrok();
  expect(f.start).toHaveBeenCalledTimes(2);
  expect(f.start).toHaveBeenLastCalledWith(expect.objectContaining({ ...zrok, port: 43829, provider: 'zrok' }));
  expect(f.proveZrok).toHaveBeenCalledTimes(2);
  expect(f.confirm).toHaveBeenCalledTimes(1);
  const resumedRun = await f.start.mock.results[1]!.value;
  expect(resumedRun.begin).not.toHaveBeenCalled();
  expect((await restarted.zrokStatus())).toMatchObject({ saved: zrok, listening: true, paired: true });
  expect(f.inspect).not.toHaveBeenCalled();
  expect(f.openFunnel).not.toHaveBeenCalled();
  expect(await readFile(f.tsFile, 'utf8')).toBe(f.tsBytes);
});

it('keeps OAuth/MCP admitted on capability narrowing but still rejects unapproved expansion and root revocation', async t => {
  const f = await fixture(t);
  f.settings.capabilities.search = false;
  await f.setup.connectZrok(zrok);
  const isLive = f.start.mock.calls[0]![0].stillAllowed!;
  expect(isLive()).toBe(true);
  f.settings.readOnly = true;
  expect(isLive()).toBe(true);
  expect((await f.setup.zrokStatus()).scopeChanged).toBeUndefined();
  f.settings.capabilities.search = true;
  expect(isLive()).toBe(false);
  f.settings.capabilities.search = false;
  f.settings.roots[0]!.gemini = 'off';
  expect(isLive()).toBe(false);
});

it('keeps the zrok connection admitted when another Gemini folder is toggled, and resumes with a legacy exact-set digest', async t => {
  const f = await fixture(t);
  f.settings.roots.push({ name: 'extra', path: f.dir + '-extra', enabled: true, gemini: 'off' as 'off' | 'read' });
  await f.setup.connectZrok(zrok);
  const isLive = f.start.mock.calls[0]![0].stillAllowed!;
  expect(isLive()).toBe(true);
  f.settings.roots[1]!.gemini = 'read';
  expect(isLive()).toBe(true);
  expect((await f.setup.zrokStatus()).scopeChanged).toBeUndefined();
  f.settings.roots[1]!.gemini = 'off';
  expect(isLive()).toBe(true);
  f.settings.roots[0]!.gemini = 'off';
  expect(isLive()).toBe(false);
});

it('accepts a legacy exact-set resume digest once', async t => {
  const f = await fixture(t);
  await f.setup.connectZrok(zrok);
  const intent = JSON.parse(await readFile(f.resumeFile, 'utf8'));
  const workspace = JSON.stringify(f.settings.roots.map(r => [r.name, r.path, r.gemini, undefined, undefined]));
  const ids = JSON.stringify(await Promise.all(f.settings.roots.map(async root => {
    const canonical = await realpath(root.path);
    const info = await stat(canonical, { bigint: true });
    return [canonical, String(info.dev), String(info.ino), String(info.birthtimeNs)];
  })));
  const legacy = createHash('sha256').update(JSON.stringify([workspace, ids])).digest('hex');
  expect(intent.scope).not.toBe(legacy);
  await writeFile(f.resumeFile, JSON.stringify({ ...intent, scope: legacy }));
  await f.setup.close();
  const restarted = f.newSetup();
  t.onTestFinished(() => restarted.close());
  f.status.mockResolvedValue({ paired: true, readSucceeded: false });
  await restarted.restoreZrok();
  expect(f.start).toHaveBeenCalledTimes(2);
  expect((await restarted.zrokStatus())).toMatchObject({ saved: zrok, listening: true, paired: true });
});

it('does not restore a legacy record with ambiguous Stop history, or a route explicitly stopped in this release', async t => {
  const f = await fixture(t, true);
  const legacy = f.newSetup();
  await legacy.restoreZrok();
  expect(f.start).not.toHaveBeenCalled();
  await legacy.close();
  await f.setup.connectZrok(zrok);
  await f.setup.stopZrok();
  await f.setup.close();
  const stopped = f.newSetup();
  t.onTestFinished(() => stopped.close());
  await stopped.restoreZrok();
  expect(f.start).toHaveBeenCalledTimes(1);
  expect((await stopped.zrokStatus()).listening).toBe(false);
});


it('does not probe or arm without a resumable pair; a dormant route can still be stopped', async t => {
  const f = await fixture(t);
  await f.setup.connectZrok(zrok);
  await f.setup.close();
  f.canResume.mockResolvedValue(false);
  const restarted = f.newSetup();
  t.onTestFinished(() => restarted.close());
  await restarted.restoreZrok();
  expect(f.start).toHaveBeenCalledTimes(2);
  expect(f.proveZrok).toHaveBeenCalledOnce();
  expect((await f.start.mock.results[1]!.value).begin).not.toHaveBeenCalled();
  expect((await restarted.zrokStatus())).toMatchObject({ autoResume: true, listening: false });
  await restarted.stopZrok();
  await restarted.close();
  const stopped = f.newSetup();
  t.onTestFinished(() => stopped.close());
  await stopped.restoreZrok();
  expect(f.start).toHaveBeenCalledTimes(2);
  expect(JSON.parse(await readFile(f.zrokFile, 'utf8'))).toEqual(zrok);
});

it('fails closed on an interstitial during startup and never opens a browser automatically', async t => {
  const f = await fixture(t);
  await f.setup.connectZrok(zrok);
  await f.setup.close();
  const before = await readFile(f.zrokFile, 'utf8');
  f.proveZrok.mockRejectedValueOnce(new Error('GEMINI_ZROK_INTERSTITIAL'));
  const restarted = f.newSetup();
  t.onTestFinished(() => restarted.close());
  await restarted.restoreZrok();
  expect(f.onInterstitial).not.toHaveBeenCalled();
  expect(f.close).toHaveBeenCalledTimes(2);
  expect((await f.start.mock.results[1]!.value).begin).not.toHaveBeenCalled();
  expect((await restarted.zrokStatus())).toMatchObject({ saved: zrok, autoResume: true, listening: false });
  expect(await readFile(f.zrokFile, 'utf8')).toBe(before);
});

it('does not restore when the selected folder grant was revoked or changed', async t => {
  const f = await fixture(t);
  await f.setup.connectZrok(zrok);
  await f.setup.close();
  f.settings.roots[0]!.gemini = 'off';
  const restarted = f.newSetup();
  t.onTestFinished(() => restarted.close());
  await restarted.restoreZrok();
  expect(f.start).toHaveBeenCalledOnce();
  expect((await restarted.zrokStatus()).listening).toBe(false);
});

it('does not re-enable startup after explicit Stop races ordinary Quit', async t => {
  const f = await fixture(t);
  await f.setup.connectZrok(zrok);
  const stop = f.setup.stopZrok();
  expect(f.start.mock.calls[0]![0].stillAllowed!()).toBe(false);
  await Promise.all([stop, f.setup.close()]);
  expect(JSON.parse(await readFile(f.zrokFile, 'utf8'))).toEqual(zrok);
  const restarted = f.newSetup();
  t.onTestFinished(() => restarted.close());
  await restarted.restoreZrok();
  expect(f.start).toHaveBeenCalledOnce();
});


it('an actual pinned 4.1.4 rollback reads the current route and deliberately verifies without replacing pairing state', async t => {
  const f = await fixture(t);
  await f.setup.connectZrok(zrok);
  await f.setup.close();
  const saved = await readFile(f.zrokFile);
  const legacySha = 'b4186fd2882bc15ffcfd14dcd5f6b3d2ff8093db';
  const historical = execFileSync('git', ['show', legacySha + ':src/main/gemini-setup.ts']);
  expect(createHash('sha256').update(historical).digest('hex')).toBe('ac48a351de8b1b3a5cb41c286ea65916bb8081b56701dbc346f7a8f4f2923a5d');
  const old = fileURLToPath(new URL('../src/main/.zrok-rollback-' + randomUUID() + '.ts', import.meta.url));
  await writeFile(old, historical, { flag: 'wx' });
  t.onTestFinished(() => rm(old));
  const entry = pathToFileURL(old).href;
  const legacy: { createGeminiSetup: typeof createGeminiSetup } = await import(/* @vite-ignore */ entry);
  const resumedStart = async (options: Parameters<typeof f.start>[0]) => {
    const run = await f.start(options);
    return { ...run, begin: async () => ({ workspaceLabel: 'work', mcpUrl: zrok.issuer + '/mcp', reused: true }) };
  };
  const rollback = legacy.createGeminiSetup(f.dir, f.confirm, () => f.settings, resumedStart, f.inspect, f.openFunnel);
  t.onTestFinished(() => rollback.close());
  expect((await rollback.zrokStatus())).toEqual({ saved: zrok, listening: false, tailscaleActive: false });
  expect(f.start).toHaveBeenCalledOnce();
  const oldVerify = await rollback.connectZrok(zrok);
  expect(oldVerify).toMatchObject({ reused: true, mcpUrl: zrok.issuer + '/mcp' });
  expect(oldVerify).not.toHaveProperty('clientSecret');
  expect(f.confirm).toHaveBeenCalledTimes(2);
  expect(f.proveZrok).toHaveBeenCalledTimes(2);
  expect(await readFile(f.zrokFile)).toEqual(saved);
  expect(JSON.parse(saved.toString('utf8'))).toEqual(zrok);
  expect(await readFile(f.tsFile, 'utf8')).toBe(f.tsBytes);
});

it('fails closed on a torn or ABA-changed legacy route and matching old-looking bytes', async t => {
  const f = await fixture(t);
  await f.setup.connectZrok(zrok);
  await f.setup.close();
  const before = await readFile(f.zrokFile);
  const replacement = f.zrokFile + '.replacement';
  await writeFile(replacement, before, { flag: 'wx' });
  await rename(replacement, f.zrokFile);
  const restarted = f.newSetup();
  t.onTestFinished(() => restarted.close());
  await restarted.restoreZrok();
  expect(f.start).toHaveBeenCalledOnce();
  expect((await restarted.zrokStatus())).toMatchObject({ saved: zrok, listening: false });
  expect((await restarted.zrokStatus()).autoResume).toBeUndefined();
});

it('does not resurrect stopped startup intent after a failed manual Verify', async t => {
  const f = await fixture(t);
  await f.setup.connectZrok(zrok);
  await f.setup.stopZrok();
  f.proveZrok.mockRejectedValueOnce(new Error('GEMINI_ZROK_INTERSTITIAL'));
  await expect(f.setup.connectZrok(zrok)).rejects.toThrow('GEMINI_ZROK_INTERSTITIAL');
  await f.setup.close();
  const restarted = f.newSetup();
  t.onTestFinished(() => restarted.close());
  await restarted.restoreZrok();
  expect(f.start).toHaveBeenCalledTimes(2);
  expect(JSON.parse(await readFile(f.resumeFile, 'utf8'))).toEqual({ schema: 1, active: false });
  expect(JSON.parse(await readFile(f.zrokFile, 'utf8'))).toEqual(zrok);
});


it('checks that the exact resume intent remains current through the one-time startup proof', async t => {
  const f = await fixture(t);
  await f.setup.connectZrok(zrok);
  await f.setup.close();
  f.proveZrok.mockImplementationOnce(async check => {
    expect(await check()).toBe(true);
    const replacement = f.resumeFile + '.replacement';
    await writeFile(replacement, JSON.stringify({ schema: 1, active: false }), { flag: 'wx' });
    await rename(replacement, f.resumeFile);
    expect(await check()).toBe(false);
  });
  const restarted = f.newSetup();
  t.onTestFinished(() => restarted.close());
  await restarted.restoreZrok();
  expect(f.close).toHaveBeenCalledTimes(2);
  expect((await restarted.zrokStatus()).listening).toBe(false);
  expect((await restarted.zrokStatus()).autoResume).toBeUndefined();
  expect((await f.start.mock.results[1]!.value).begin).not.toHaveBeenCalled();
});

it('rejects unknown intent keys without changing the separately readable legacy route', async t => {
  const f = await fixture(t);
  await f.setup.connectZrok(zrok);
  await f.setup.close();
  const saved = await readFile(f.zrokFile);
  const intent = JSON.parse(await readFile(f.resumeFile, 'utf8'));
  await writeFile(f.resumeFile, JSON.stringify({ ...intent, extra: true }));
  const restarted = f.newSetup();
  t.onTestFinished(() => restarted.close());
  await restarted.restoreZrok();
  expect(f.start).toHaveBeenCalledOnce();
  expect((await restarted.zrokStatus())).toMatchObject({ saved: zrok, listening: false });
  expect((await restarted.zrokStatus()).autoResume).toBeUndefined();
  expect(await readFile(f.zrokFile)).toEqual(saved);
});

it('rotates OAuth credentials on demand without repeating route proof, closing the listener or changing saved route intent', async t => {
  const f = await fixture(t);
  const first = await f.setup.connectZrok(zrok);
  expect(first.setup.listening).toBe(true);
  const routeBytes = await readFile(f.zrokFile);
  const resumeBytes = await readFile(f.resumeFile);
  const runtime = await f.start.mock.results[0]!.value;
  runtime.begin.mockResolvedValueOnce({ workspaceLabel: 'work', mcpUrl: zrok.issuer + '/mcp',
    clientId: 'rotated-id', clientSecret: 'rotated-secret', pin: 'P2ND-W8RM-7XTK', reused: false });
  const renewed = await f.setup.renewZrokPairing();
  expect(renewed).toMatchObject({ mcpUrl: zrok.issuer + '/mcp', clientId: 'rotated-id',
    clientSecret: 'rotated-secret', pin: 'P2ND-W8RM-7XTK', setup: { saved: zrok, listening: true, autoResume: true } });
  expect(f.revoke).toHaveBeenCalledOnce();
  expect(runtime.begin).toHaveBeenCalledTimes(2);
  expect(f.proveZrok).toHaveBeenCalledOnce();
  expect(f.confirm).toHaveBeenCalledOnce();
  expect(f.close).not.toHaveBeenCalled();
  expect(await readFile(f.zrokFile)).toEqual(routeBytes);
  expect(await readFile(f.resumeFile)).toEqual(resumeBytes);
  expect(f.start).toHaveBeenCalledOnce();
  expect(await f.setup.zrokStatus()).toMatchObject({ saved: zrok, listening: true, autoResume: true });
});

it('refuses credential rotation when the saved resume intent or approved scope changed', async t => {
  const f = await fixture(t);
  await f.setup.connectZrok(zrok);
  const intent = JSON.parse(await readFile(f.resumeFile, 'utf8'));
  await writeFile(f.resumeFile, JSON.stringify({ ...intent, active: false }));
  await expect(f.setup.renewZrokPairing()).rejects.toThrow('GEMINI');
  expect(f.revoke).not.toHaveBeenCalled();
});
