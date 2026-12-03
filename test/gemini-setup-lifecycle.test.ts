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
