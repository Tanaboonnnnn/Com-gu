import { mkdir, mkdtemp, readdir, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import { revokeStoredGeminiPairing } from '../src/main/gemini-connection.js';
import { createGeminiSetup, loadGeminiSetup } from '../src/main/gemini-setup.js';

vi.mock('../src/main/gemini-connection.js', () => ({ startGeminiConnection: vi.fn(), revokeStoredGeminiPairing: vi.fn() }));

const cleanup: string[] = [];
afterEach(async () => {
  for (const dir of cleanup.splice(0)) await rm(dir, { recursive: true, force: true });
});
const good = { issuer: 'https://machine.tailnet.ts.net:8443', port: 56001, selectedRoot: 'projects' };
async function profile(value?: object) {
  const dir = await mkdtemp(path.join(tmpdir(), 'comgu-setup-test-'));
  cleanup.push(dir);
  if (value) await writeFile(path.join(dir, 'gemini-route.json'), JSON.stringify(value));
  return dir;
}

it('does not arm pairing without a known route or with a route outside the supported form', async () => {
  for (const bad of [undefined, { ...good, port: 0 }, { ...good, issuer: 'http://machine.tailnet.ts.net' },
    { ...good, issuer: good.issuer + '/path' }, { ...good, selectedRoot: '../../all' },
    { ...good, capabilities: ['computer'] }]) {
    expect(await loadGeminiSetup(await profile(bad), vi.fn())).toBeNull();
  }
});

it('starts only after local approval and uses exactly the provisioned setup', async () => {
  const dir = await profile(good);
  const running = { begin: vi.fn(async () => ({ pin: 'synthetic' })), revoke: vi.fn(), close: vi.fn(async () => {}) };
  const start = vi.fn(async () => running);
  const approve = vi.fn().mockResolvedValueOnce(false).mockResolvedValue(true);
  const setup = await loadGeminiSetup(dir, approve, start);
  expect(setup).not.toBeNull();
  expect(start).not.toHaveBeenCalled();
  await expect(setup?.begin()).rejects.toThrow('not approved');
  expect(start).not.toHaveBeenCalled();
  await expect(setup?.begin()).resolves.toEqual({ pin: 'synthetic' });
  await expect(setup?.begin()).resolves.toEqual({ pin: 'synthetic' });
  expect(start).toHaveBeenCalledExactlyOnceWith({ ...good, profileDirectory: dir });
  await setup?.close();
  expect(running.close).toHaveBeenCalledOnce();
  await expect(setup?.begin()).rejects.toThrow('closing');
});

it('does not allow a second start or open a service after shutdown during approval', async () => {
  const dir = await profile(good);
  let confirm!: (approved: boolean) => void;
  const approval = new Promise<boolean>(resolve => { confirm = resolve; });
  const start = vi.fn();
  const setup = await loadGeminiSetup(dir, () => approval, start);
  const first = expect(setup?.begin()).rejects.toThrow('not approved');
  await expect(setup?.begin()).rejects.toThrow('in progress');
  const stopped = setup?.close();
  confirm(true);
  await first;
  await stopped;
  expect(start).not.toHaveBeenCalled();
});

it('releases an invalidated workspace before a new approval, without revoking or silently switching grants', async () => {
  const dir = await profile(good);
  const stale = {
    begin: vi.fn().mockResolvedValueOnce({ reused: true }).mockRejectedValue(new Error('GEMINI_CANDIDATE_NOT_READY')),
    close: vi.fn(async () => {}), revoke: vi.fn()
  };
  const fresh = { begin: vi.fn(async () => ({ reused: true })), close: vi.fn(async () => {}), revoke: vi.fn() };
  const start = vi.fn().mockResolvedValueOnce(stale).mockResolvedValueOnce(fresh);
  const approve = vi.fn().mockResolvedValueOnce(true).mockImplementationOnce(async () => {
    expect(stale.close).toHaveBeenCalledOnce();
    return false;
  }).mockResolvedValue(true);
  const setup = await loadGeminiSetup(dir, approve, start);
  await expect(setup?.begin()).resolves.toEqual({ reused: true });
  await expect(setup?.begin()).rejects.toThrow('not approved');
  expect(start).toHaveBeenCalledOnce();
  expect(stale.revoke).not.toHaveBeenCalled();
  expect(stale.close).toHaveBeenCalledOnce();
  await expect(setup?.begin()).resolves.toEqual({ reused: true });
  expect(approve).toHaveBeenCalledTimes(3);
  expect(start).toHaveBeenCalledTimes(2);
  expect(fresh.begin).toHaveBeenCalledOnce();
  await setup?.close();
  expect(fresh.close).toHaveBeenCalledOnce();
});

it('does not replace a healthy candidate after an ordinary pairing error', async () => {
  const dir = await profile(good);
  const active = {
    begin: vi.fn().mockResolvedValueOnce({ reused: true }).mockRejectedValueOnce(new Error('request denied'))
      .mockResolvedValue({ reused: true }),
    close: vi.fn(async () => {}), revoke: vi.fn()
  };
  const start = vi.fn(async () => active);
  const approve = vi.fn(async () => true);
  const setup = await loadGeminiSetup(dir, approve, start);
  await setup?.begin();
  await expect(setup?.begin()).rejects.toThrow('request denied');
  await expect(setup?.begin()).resolves.toEqual({ reused: true });
  expect(approve).toHaveBeenCalledOnce();
  expect(start).toHaveBeenCalledOnce();
  expect(active.close).not.toHaveBeenCalled();
  expect(active.revoke).not.toHaveBeenCalled();
  await setup?.close();
});

it('serializes setup on an active candidate and never returns a pairing during shutdown', async () => {
  const dir = await profile(good);
  let finish!: () => void;
  const pending = new Promise<void>(resolve => { finish = resolve; });
  const running = {
    begin: vi.fn().mockResolvedValueOnce({ reused: true })
      .mockImplementationOnce(async () => { await pending; return { reused: true }; }),
    close: vi.fn(async () => {}), revoke: vi.fn()
  };
  const setup = await loadGeminiSetup(dir, async () => true, async () => running);
  await setup?.begin();
  const second = setup!.begin();
  await expect(setup?.begin()).rejects.toThrow('in progress');
  const stopped = setup?.close();
  finish();
  await expect(second).rejects.toThrow('closing');
  await stopped;
  expect(running.begin).toHaveBeenCalledTimes(2);
  expect(running.close).toHaveBeenCalledOnce();
});

it('asks only once per attempt even if the newly approved workspace is unavailable too', async () => {
  const dir = await profile(good);
  const unavailable = new Error('GEMINI_CANDIDATE_NOT_READY');
  const old = {
    begin: vi.fn().mockResolvedValueOnce({ reused: true }).mockRejectedValue(unavailable),
    close: vi.fn(async () => {}), revoke: vi.fn()
  };
  const replacement = { begin: vi.fn().mockRejectedValue(unavailable), close: vi.fn(async () => {}), revoke: vi.fn() };
  const start = vi.fn().mockResolvedValueOnce(old).mockResolvedValueOnce(replacement);
  const approve = vi.fn(async () => true);
  const setup = await loadGeminiSetup(dir, approve, start);
  await setup?.begin();
  await expect(setup?.begin()).rejects.toThrow('GEMINI_CANDIDATE_NOT_READY');
  expect(approve).toHaveBeenCalledTimes(2);
  expect(start).toHaveBeenCalledTimes(2);
  await setup?.close();
  expect(old.close).toHaveBeenCalledOnce();
  expect(replacement.close).toHaveBeenCalledOnce();
});

it('reports a bounded local diagnosis for the active profile without arming or revealing malformed file contents', async () => {
  const dir = await profile();
  const file = path.join(dir, 'gemini-route.json');
  const root = { name: 'projects', path: dir, enabled: true };
  const state = { roots: [root], capabilities: { read: true, search: false } };
  const confirm = vi.fn(async () => true);
  const start = vi.fn();
  const setup = createGeminiSetup(dir, confirm, () => state, start);
  await expect(setup.status()).resolves.toEqual({ state: 'missing', configPath: file });
  for (const text of ['{not JSON', JSON.stringify({ ...good, secret: 'do not display' }),
    ' '.repeat(4097) + JSON.stringify(good), JSON.stringify({ ...good, selectedRoot: '/projects' }),
    JSON.stringify({ ...good, issuer: good.issuer + '/' }), JSON.stringify({ ...good, port: 0 })]) {
    await writeFile(file, text);
    await expect(setup.status()).resolves.toEqual({ state: 'invalid', configPath: file });
    await expect(setup.begin()).rejects.toThrow();
  }
  // UTF-8 output from Windows PowerShell 5.1 may start with exactly one BOM.
  await writeFile(file, '\uFEFF' + JSON.stringify(good));
  const result = { configPath: file, root: 'projects', issuer: good.issuer, port: good.port };
  await expect(setup.status()).resolves.toEqual({ ...result, state: 'ready' });
  for (const roots of [[], [{...root, enabled: false}], [root, root], [{...root, path: file}]]) {
    state.roots = roots;
    await expect(setup.status()).resolves.toEqual({ ...result, state: 'workspace' });
    await expect(setup.begin()).rejects.toThrow();
  }
  state.roots = [root];
  state.capabilities.read = false;
  await expect(setup.status()).resolves.toEqual({ ...result, state: 'permissions' });
  await expect(setup.begin()).rejects.toThrow();
  state.capabilities.search = true;
  await expect(setup.status()).resolves.toEqual({ ...result, state: 'ready' });
  expect(confirm).not.toHaveBeenCalled();
  expect(start).not.toHaveBeenCalled();
  await setup.close();
});

it('rechecks local readiness after approval, never silently swaps a running route, and supports retry', async () => {
  const dir = await profile(good);
  const file = path.join(dir, 'gemini-route.json');
  const state = { roots: [{ name: 'projects', path: dir }], capabilities: { read: true, search: false } };
  const running = { begin: vi.fn(async () => ({ reused: true })), revoke: vi.fn(), close: vi.fn(async () => {}) };
  const start = vi.fn(async () => running);
  const changed = JSON.stringify({ ...good, port: good.port + 1 });
  const confirm = vi.fn().mockResolvedValueOnce(false).mockImplementationOnce(async () => {
    await writeFile(file, changed);
    return true;
  }).mockResolvedValue(true);
  const setup = createGeminiSetup(dir, confirm, () => state, start);
  await expect(setup.begin()).rejects.toThrow('not approved');
  await expect(setup.begin()).rejects.toThrow();
  expect(start).not.toHaveBeenCalled();
  await expect(setup.begin()).resolves.toEqual({ reused: true });
  expect(start).toHaveBeenCalledExactlyOnceWith({ ...good, port: good.port + 1, profileDirectory: dir });
  await writeFile(file, JSON.stringify(good));
  await expect(setup.status()).resolves.toEqual({ state: 'restart', configPath: file, listening: true });
  await expect(setup.begin()).rejects.toThrow();
  expect(running.begin).toHaveBeenCalledOnce();
  await setup.close();
  expect(running.close).toHaveBeenCalledOnce();
  await expect(setup.begin()).rejects.toThrow();
});

it('does not conflate an unreadable location with a missing route', async () => {
  const dir = await profile();
  const configPath = path.join(dir, 'gemini-route.json');
  await mkdir(configPath);
  const setup = createGeminiSetup(dir, vi.fn(), vi.fn(), vi.fn());
  await expect(setup.status()).resolves.toEqual({ state: 'unreadable', configPath });
  await setup.close();
});

it.each(['stop', 'disable', 'rename', 'permissions'])('blocks concurrent setup and %s during consent', async change => {
  const dir = await profile(good);
  const root = { name: 'projects', path: dir, enabled: true };
  const state = { roots: [root], capabilities: { read: true, search: false } };
  let entered!: () => void;
  let approve!: (ok: boolean) => void;
  const prompted = new Promise<void>(resolve => { entered = resolve; });
  const wait = new Promise<boolean>(resolve => { approve = resolve; });
  const confirm = vi.fn(() => { entered(); return wait; });
  const start = vi.fn();
  const setup = createGeminiSetup(dir, confirm, () => state, start);
  const attempt = expect(setup.begin()).rejects.toThrow();
  await prompted;
  await expect(setup.begin()).rejects.toThrow();
  const stopped = change === 'stop' ? setup.close() : undefined;
  if (change === 'disable') root.enabled = false;
  if (change === 'rename') root.path = path.dirname(dir);
  if (change === 'permissions') state.capabilities.read = false;
  approve(true);
  await attempt;
  await stopped;
  expect(start).not.toHaveBeenCalled();
  expect(confirm).toHaveBeenCalledOnce();
  await setup.close();
});

it('can save an explicitly approved folder from clean setup without arming, launching or publishing anything', async () => {
  const dir = await profile();
  const root = { name: 'projects', path: dir, enabled: false, gemini: 'read' as const };
  const state = { roots: [root], capabilities: { read: true, search: true } };
  const confirm = vi.fn(async () => true);
  const start = vi.fn();
  const probe = vi.fn(async () => ({ state: 'available' as const, issuer: good.issuer }));
  const setup = createGeminiSetup(dir, confirm, () => state, start, probe);
  expect(await setup.saveRoute(good)).toMatchObject({ state: 'ready', issuer: good.issuer, port: good.port, root: root.name });
  expect(probe).toHaveBeenCalledOnce();
  expect(start).not.toHaveBeenCalled();
  expect(confirm).not.toHaveBeenCalled();
  expect(JSON.parse(await readFile(path.join(dir, 'gemini-route.json'), 'utf8'))).toEqual(good);
  await setup.close();
});

it('allows a second authorized folder to change during the first approval without changing the primary route', async () => {
  const dir = await profile(good);
  const second = await profile();
  const extra = { name: 'notes', path: second, gemini: 'read' as 'read' | 'edit' };
  const state = { roots: [{ name: good.selectedRoot, path: dir }, extra], capabilities: { read: true, search: true } };
  const confirm = vi.fn(async () => { extra.gemini = 'edit'; return true; });
  const running = { begin: vi.fn(async () => ({ pin: 'synthetic' })), revoke: vi.fn(), close: vi.fn(async () => {}) };
  const start = vi.fn(async () => running);
  const setup = createGeminiSetup(dir, confirm, () => state, start);
  await expect(setup.begin()).resolves.toEqual({ pin: 'synthetic' });
  expect(confirm).toHaveBeenCalledOnce();
  expect(start).toHaveBeenCalledExactlyOnceWith({ ...good, profileDirectory: dir });
  await setup.close();
});

const guided = (path: string) => ({
  roots: [{ name: good.selectedRoot, path, enabled: false, gemini: 'read' as const }],
  capabilities: { read: true, search: true }
});
const mapped = async () => ({ state: 'mapped' as const, issuer: good.issuer });

it('does not save invalid input, legacy-only selections, overlapping roots, or occupied routes', async () => {
  const dir = await profile();
  const state = guided(dir);
  const setup = createGeminiSetup(dir, vi.fn(), () => state, vi.fn(), async () => ({ state: 'conflict' }));
  for (const input of [null, { ...good, issuer: good.issuer.split(':8443')[0] },
    { ...good, secret: 'do not save' }, { ...good, selectedRoot: '' }])
    await expect(setup.saveRoute(input)).rejects.toThrow('GEMINI_ROUTE_INVALID');
  await expect(setup.saveRoute(good)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  const legacy = createGeminiSetup(dir, vi.fn(), () => ({
    ...state, roots: [{ name: good.selectedRoot, path: dir, enabled: true }]
  }), vi.fn(), mapped);
  await expect(legacy.saveRoute(good)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  const nested = path.join(dir, 'child');
  await mkdir(nested);
  state.roots.push({ ...state.roots[0]!, name: 'child', path: nested });
  const overlap = createGeminiSetup(dir, vi.fn(), () => state, vi.fn(), mapped);
  await expect(overlap.saveRoute(good)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  expect((await setup.status()).state).toBe('missing');
});

it('never overwrites concurrent route edits, or changes an unrelated profile', async () => {
  const first = await profile(), second = await profile(good);
  const file = path.join(first, 'gemini-route.json');
  const setup = createGeminiSetup(first, vi.fn(), () => guided(first), vi.fn(), async () => {
    await writeFile(file, 'external edit');
    return mapped();
  });
  await expect(setup.saveRoute(good)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  expect(await readFile(file, 'utf8')).toBe('external edit');
  expect(await readdir(first)).toEqual(['gemini-route.json']);
  expect(JSON.parse(await readFile(path.join(second, 'gemini-route.json'), 'utf8'))).toEqual(good);
});

it('requires native repair confirmation and preserves a malformed file without reflecting its contents', async () => {
  const dir = await profile({ invalid: 'not a route' });
  const confirm = vi.fn().mockResolvedValueOnce(false).mockResolvedValueOnce(true);
  const setup = createGeminiSetup(dir, confirm, () => guided(dir), vi.fn(), mapped);
  await expect(setup.saveRoute(good)).rejects.toThrow('GEMINI_CANCELLED');
  expect(await readdir(dir)).toEqual(['gemini-route.json']);
  expect(confirm).toHaveBeenCalledWith(good, 'repair');
  await expect(setup.saveRoute(good)).resolves.toMatchObject({ state: 'ready' });
  const backup = (await readdir(dir)).find(file => file.endsWith('.bak'));
  expect(backup).toBeTruthy();
  expect(JSON.parse(await readFile(path.join(dir, backup!), 'utf8'))).toEqual({ invalid: 'not a route' });
});

it('rechecks ownership after native approval before starting, and serializes all mutations', async () => {
  const dir = await profile(good);
  let finish!: () => void;
  const pending = new Promise<void>(resolve => { finish = resolve; });
  const start = vi.fn();
  const setup = createGeminiSetup(dir, async () => true, () => guided(dir), start, async () => {
    await pending;
    return { state: 'wrong-host' };
  });
  const begin = expect(setup.begin()).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  await expect(setup.checkRoute(good)).resolves.toEqual({ state: 'unavailable' });
  await expect(setup.saveRoute(good)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  await expect(setup.disconnect()).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  finish();
  await begin;
  expect(start).not.toHaveBeenCalled();
});

it('can revoke and close the pinned listener after a config edit without moving it to another port', async () => {
  const dir = await profile(good);
  const confirm = vi.fn().mockResolvedValueOnce(true).mockResolvedValueOnce(false).mockResolvedValueOnce(true);
  const candidate = {
    begin: vi.fn(async () => ({ reused: true })),
    status: vi.fn(async () => ({ paired: true, readSucceeded: false })),
    revoke: vi.fn(), close: vi.fn(async () => {})
  };
  const probe = vi.fn(mapped);
  const setup = createGeminiSetup(dir, confirm, () => guided(dir), async () => candidate, probe);
  await setup.begin();
  expect(await setup.status()).toMatchObject({ state: 'ready', listening: true, paired: true, readSucceeded: false });
  expect(await setup.checkRoute(good)).toEqual(await mapped());
  expect(probe).toHaveBeenLastCalledWith(good, true);
  expect(await setup.checkRoute({ ...good, port: good.port + 1 })).toEqual({ state: 'conflict' });
  await writeFile(path.join(dir, 'gemini-route.json'), 'broken');
  expect(await setup.status()).toMatchObject({ state: 'invalid', listening: true });
  await expect(setup.disconnect()).rejects.toThrow('GEMINI_CANCELLED');
  expect(candidate.revoke).not.toHaveBeenCalled();
  await setup.disconnect();
  expect(confirm).toHaveBeenLastCalledWith(good, 'disconnect');
  expect(candidate.revoke).toHaveBeenCalledOnce();
  expect(candidate.close).toHaveBeenCalledOnce();
  expect((await setup.status()).listening).toBeFalsy();
});

it('revokes an inactive pairing only in the exact selected profile after fresh consent', async () => {
  const dir = await profile(good);
  const confirm = vi.fn(async () => true);
  const start = vi.fn();
  const setup = createGeminiSetup(dir, confirm, () => guided(dir), start, vi.fn());
  await setup.disconnect();
  expect(confirm).toHaveBeenCalledWith(good, 'disconnect');
  expect(revokeStoredGeminiPairing).toHaveBeenCalledExactlyOnceWith({
    issuer: good.issuer, selectedRoot: good.selectedRoot, profileDirectory: dir
  });
  expect(start).not.toHaveBeenCalled();
});
