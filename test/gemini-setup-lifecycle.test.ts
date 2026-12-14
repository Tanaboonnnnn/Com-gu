import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import { loadGeminiSetup } from '../src/main/gemini-setup.js';

vi.mock('../src/main/gemini-connection.js', () => ({ startGeminiConnection: vi.fn() }));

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

it('hides Gemini without a known route or with a route outside the supported form', async () => {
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
