import path from 'node:path';
import { EventEmitter } from 'node:events';
import { createHash } from 'node:crypto';
import { afterEach, expect, it, vi } from 'vitest';
import { serveConfig } from '../src/main/gemini-serve-client.js';

const mocks = vi.hoisted(() => ({
  spawn: vi.fn(), platform: vi.fn(() => 'win32'), arch: vi.fn(() => 'x64'), oldHTTP: vi.fn(() => {
    throw new Error('Direct Node HTTP fixture must not be used');
  })
}));
vi.mock('electron', () => ({ app: { isPackaged: false, getAppPath: () => path.resolve('fixture-app') } }));
vi.mock('node:child_process', async original => ({ ...await original<typeof import('node:child_process')>(), spawn: mocks.spawn }));
vi.mock('node:os', async original => ({ ...await original<typeof import('node:os')>(), platform: mocks.platform, arch: mocks.arch }));
vi.mock('node:http', async original => ({ ...await original<typeof import('node:http')>(), request: mocks.oldHTTP }));
// Wire-only tests inject the checked path. The separate integrity suite
// exercises the actual archive/physical-file guard and spawn together.
vi.mock('../src/main/gemini-localapi-integrity.js', () => ({
  verifiedLocalAPIExecutable: async () => {
    const target=mocks.arch();
    if (mocks.platform()!=='win32' || (target!=='arm64' && target!=='x64')) throw new Error('GEMINI_ROUTE_NOT_READY');
    return path.resolve('fixture-app','resources','packaging','tailscale-localapi','win32',target,'comgu-tailscale-localapi.exe');
  }
}));


const digest = (body: string) => createHash('sha256').update(body).digest('hex');
const refuse = /^GEMINI_ROUTE_NOT_READY$/;
const snapshot = (body: string, tag = digest(body)) => Buffer.from(tag + '\n' + body);

function helper(code: number, output?: Buffer, signal?: string) {
  const stdout = new EventEmitter();
  const stdin = Object.assign(new EventEmitter(), { end: vi.fn() });
  const child = Object.assign(new EventEmitter(), { stdin, stdout, kill: vi.fn() });
  if (output !== undefined) stdin.end.mockImplementation(() => {
    if (output.length) stdout.emit('data', output);
    child.emit('close', code, signal ?? null);
  });
  mocks.spawn.mockReturnValueOnce(child);
  return child;
}

afterEach(() => {
  vi.useRealTimers();
  mocks.spawn.mockReset();
  mocks.oldHTTP.mockClear();
  mocks.platform.mockReturnValue('win32');
  mocks.arch.mockReturnValue('x64');
});

it('uses the exact bundled native helper operations, never raw Node HTTP or a shell', async () => {
  helper(0, snapshot('null'));
  const { config, etag } = await serveConfig.read();
  expect(config).toBeNull();
  const next = { Web: { sibling: true } };
  const writer = helper(0, Buffer.alloc(0));
  await serveConfig.write(next, etag);
  expect(writer.stdin.end).toHaveBeenCalledWith(snapshot(JSON.stringify(next), etag));
  expect(mocks.oldHTTP).not.toHaveBeenCalled();
  expect(mocks.spawn.mock.calls.map(([file, args, options]) => {
    expect(path.isAbsolute(file)).toBe(true);
    expect(String(file).replaceAll('\\','/')).toMatch(/resources\/packaging\/tailscale-localapi\/win32\/x64\/comgu-tailscale-localapi\.exe$/);
    expect(options).toMatchObject({ shell: false, windowsHide: true, stdio: ['pipe', 'pipe', 'ignore'] });
    return args;
  })).toEqual([['read'], ['cas']]);
});

it('chooses only the ARM64 packaged development resource for that app architecture', async () => {
  mocks.arch.mockReturnValue('arm64');
  helper(0, snapshot('{}'));
  await expect(serveConfig.read()).resolves.toMatchObject({ config: {} });
  expect(String(mocks.spawn.mock.calls[0]![0]).replaceAll('\\','/')).toMatch(/win32\/arm64\/comgu-tailscale-localapi\.exe$/);
});

it('does not retry failed CAS or forward helper output', async () => {
  helper(4, Buffer.from('fixture raw diagnostics'));
  await expect(serveConfig.write({}, digest('null'))).rejects.toThrow(refuse);
  expect(mocks.spawn).toHaveBeenCalledTimes(1);
  expect(mocks.oldHTTP).not.toHaveBeenCalled();
});

it('revalidates byte hash, UTF-8, shape and complete helper exit independently', async () => {
  for (const payload of [Buffer.from('noframe'),snapshot('{}',digest('null')),snapshot('[]'),
    snapshot('{'),Buffer.concat([Buffer.from('a'.repeat(64)+'\n'),Buffer.from([0xff])]),
    Buffer.alloc((1<<20)+66)]) {
    helper(0,payload);
    await expect(serveConfig.read()).rejects.toThrow(refuse);
  }
  helper(1,snapshot('{}'));
  await expect(serveConfig.read()).rejects.toThrow(refuse);
});

it('bounds a hung helper and terminates only its own process', async () => {
  vi.useFakeTimers();
  const hanging = helper(0);
  const waiting=expect(serveConfig.read()).rejects.toThrow(refuse);
  await vi.advanceTimersByTimeAsync(4500);
  await waiting;
  expect(hanging.kill).toHaveBeenCalledTimes(1);
  expect(mocks.spawn).toHaveBeenCalledTimes(1);
});

it('refuses unsupported hosts or architecture and invalid CAS without spawning', async () => {
  for (const tag of ['', '*', 'W/"abc"', digest('{}')+'\n'])
    await expect(serveConfig.write({},tag)).rejects.toThrow(refuse);
  for (const body of [null,[],{ long: 'ก'.repeat(400_000) }])
    await expect(serveConfig.write(body,digest('{}'))).rejects.toThrow(refuse);
  mocks.arch.mockReturnValue('ia32');
  await expect(serveConfig.read()).rejects.toThrow(refuse);
  mocks.platform.mockReturnValue('linux');
  await expect(serveConfig.read()).rejects.toThrow(refuse);
  expect(mocks.spawn).not.toHaveBeenCalled();
  expect(mocks.oldHTTP).not.toHaveBeenCalled();
});

it('does not expose a malformed acknowledgment or attempt a fallback when the helper is missing', async () => {
  helper(0, Buffer.from('fixture-config stdout'));
  await expect(serveConfig.write({}, digest('null'))).rejects.toThrow(refuse);
  const child = helper(0);
  child.stdin.end.mockImplementation(() => child.emit('error', Object.assign(new Error('fixture internal path'), { code: 'ENOENT' })));
  await expect(serveConfig.read()).rejects.toThrow(refuse);
  expect(mocks.spawn).toHaveBeenCalledTimes(2);
  expect(mocks.oldHTTP).not.toHaveBeenCalled();
});
