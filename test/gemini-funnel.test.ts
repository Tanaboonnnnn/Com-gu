import { EventEmitter } from 'node:events';
import { expect, it, vi } from 'vitest';
import { openGeminiFunnel } from '../src/main/gemini-funnel.js';

const { spawn } = vi.hoisted(() => ({ spawn: vi.fn() }));
vi.mock('node:child_process', async importOriginal => ({
  ...await importOriginal<typeof import('node:child_process')>(), spawn
}));
vi.mock('../src/main/gemini-route.js', async importOriginal => ({
  ...await importOriginal<typeof import('../src/main/gemini-route.js')>(),
  localExecutable: () => ({
    exe: 'C:\\Program Files\\Tailscale\\tailscale.exe',
    options: { windowsHide: true, shell: false, cwd: 'C:\\Program Files\\Tailscale', env: {} }
  })
}));

const route = { issuer: 'https://pc.example.ts.net:8443', port: 43827, selectedRoot: 'work' };

it('launches only the hidden fixed executable and a dedicated loopback destination, releases only that child', async () => {
  const child = Object.assign(new EventEmitter(), {
    pid: 1234, exitCode: null, signalCode: null, killed: false, kill: vi.fn(() => child.emit('close'))
  });
  spawn.mockReturnValueOnce(child);
  const initial = process.listenerCount('exit');
  const lease = await openGeminiFunnel(route, () => true);
  expect(spawn).toHaveBeenCalledExactlyOnceWith('C:\\Program Files\\Tailscale\\tailscale.exe',
    ['funnel', '--https=8443', 'http://127.0.0.1:43827'],
    { windowsHide: true, shell: false, cwd: 'C:\\Program Files\\Tailscale', env: {}, detached: false, stdio: 'ignore' });
  expect(lease.alive()).toBe(true);
  await Promise.all([lease.close(), lease.close(), lease.exited]);
  expect(child.kill).toHaveBeenCalledOnce();
  expect(lease.alive()).toBe(false);
  expect(process.listenerCount('exit')).toBe(initial);
});

it('never starts a legacy port, path, malformed destination, extra options or cancelled process', async () => {
  spawn.mockClear();
  for (const bad of [{ ...route, issuer: 'https://pc.example.ts.net' }, { ...route, issuer: route.issuer + '/custom' },
    { ...route, port: 1 }, { ...route, shell: true }, { ...route, issuer: route.issuer + ' --bg' }]) {
    await expect(openGeminiFunnel(bad, () => true)).rejects.toThrow();
  }
  await expect(openGeminiFunnel(route, () => false)).rejects.toThrow('GEMINI_ROUTE_NOT_READY');
  expect(spawn).not.toHaveBeenCalled();
});

it('handles a failed spawn without exposing diagnostics or attempting to kill another process', async () => {
  const child = Object.assign(new EventEmitter(), { pid: undefined, kill: vi.fn() });
  spawn.mockReturnValueOnce(child);
  const lease = await openGeminiFunnel(route, () => true);
  child.emit('error', new Error('fixture private CLI diagnostic'));
  child.emit('close');
  expect(lease.alive()).toBe(false);
  await lease.close();
  expect(child.kill).not.toHaveBeenCalled();
});
