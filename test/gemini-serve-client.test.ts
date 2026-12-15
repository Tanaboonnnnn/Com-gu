import { createHash } from 'node:crypto';
import { EventEmitter, once } from 'node:events';
import type { RequestOptions } from 'node:http';
import { afterEach, expect, it, vi } from 'vitest';
import { serveConfig } from '../src/main/gemini-serve-client.js';

const mocks = vi.hoisted(() => ({ request: vi.fn(), platform: vi.fn(() => 'win32') }));
vi.mock('node:http', async original => ({ ...await original<typeof import('node:http')>(), request: mocks.request }));
vi.mock('node:os', async original => ({ ...await original<typeof import('node:os')>(), platform: mocks.platform }));

const digest = (value: string) => createHash('sha256').update(value).digest('hex');
const denied = 'GEMINI_ROUTE_NOT_READY';
afterEach(() => {
  vi.useRealTimers();
  mocks.request.mockReset();
  mocks.platform.mockReturnValue('win32');
});

function daemon(statusCode: number, body = '', etag: string | null = digest(body), complete = true) {
  const message = Object.assign(new EventEmitter(), {
    statusCode, headers: { etag: etag ?? undefined }, complete, destroy: vi.fn()
  });
  const req = Object.assign(new EventEmitter(), {
    destroy: vi.fn(),
    end: vi.fn()
  });
  mocks.request.mockImplementationOnce((_opts: RequestOptions, handle: (res: typeof message) => void) => {
    req.end.mockImplementation(() => {
      handle(message);
      if (body) message.emit('data', Buffer.from(body));
      message.emit('end');
    });
    return req;
  });
  return req;
}

it('uses the protected Windows LocalAPI pipe; accepts an empty ServeConfig only with its real ETag', async () => {
  daemon(200, 'null');
  const snapshot = await serveConfig.read();
  expect(snapshot).toEqual({ config: null, etag: digest('null') });
  const next = { TCP: { '443': { HTTPS: true } } };
  const post = daemon(200);
  await serveConfig.write(next, snapshot.etag);
  expect(JSON.parse(String(post.end.mock.calls[0]![0]))).toEqual(next);
  expect(mocks.request).toHaveBeenCalledTimes(2);
  for (const [i, [options]] of mocks.request.mock.calls.entries()) {
    expect(options).toMatchObject({
      method: i ? 'POST' : 'GET',
      path: '/localapi/v0/serve-config', agent: false,
      socketPath: '\\\\.\\pipe\\ProtectedPrefix\\Administrators\\Tailscale\\tailscaled',
      headers: { Host: 'local-tailscaled.sock' }
    });
    expect(options.headers['If-Match']).toBe(i ? snapshot.etag : undefined);
    expect(options.headers.Authorization).toBeUndefined();
  }
});

it.each([null, '', 'short', 'W/"value"', digest('stale')])('refuses missing or stale daemon ETag %s', async etag => {
  daemon(200, '{}', etag);
  await expect(serveConfig.read()).rejects.toThrow(denied);
  expect(mocks.request).toHaveBeenCalledOnce();
});

it('cannot perform an unconditional write, clear all routes via null, or send oversized data', async () => {
  for (const etag of ['', '*', '\n', 'bad', digest('x') + '\n'])
    await expect(serveConfig.write({}, etag)).rejects.toThrow(denied);
  for (const value of [null, [], 'bad', { body: 'a'.repeat(1024 * 1024) }])
    await expect(serveConfig.write(value, digest('{}'))).rejects.toThrow(denied);
  expect(mocks.request).not.toHaveBeenCalled();
});

it('never retries a stale POST or weakens If-Match; a new read sees the changed visibility', async () => {
  const publicConfig = { AllowFunnel: { 'pc.example.ts.net:443': true } };
  const privateConfig = { AllowFunnel: { 'pc.example.ts.net:443': false } };
  daemon(200, JSON.stringify(publicConfig));
  const snapshot = await serveConfig.read();
  daemon(412, 'secret error');
  await expect(serveConfig.write(publicConfig, snapshot.etag)).rejects.toThrow(/^GEMINI_ROUTE_NOT_READY$/);
  daemon(200, JSON.stringify(privateConfig));
  expect((await serveConfig.read()).config).toEqual(privateConfig);
  expect(mocks.request.mock.calls.map(([o]) => o.method)).toEqual(['GET', 'POST', 'GET']);
});

it.each([302, 403, 500])('does not forward %i bodies, redirect, retry or fall back', async status => {
  daemon(status, 'private information');
  await expect(serveConfig.read()).rejects.toThrow(/^GEMINI_ROUTE_NOT_READY$/);
  expect(mocks.request).toHaveBeenCalledOnce();
});

it('rejects corrupt, non-object, incomplete and oversized snapshots', async () => {
  for (const body of ['{', '[]', '12', ' '.repeat(1024 * 1024) + '{}']) {
    daemon(200, body);
    await expect(serveConfig.read()).rejects.toThrow(denied);
  }
  daemon(200, '{}', digest('{}'), false);
  await expect(serveConfig.read()).rejects.toThrow(denied);
});

it('bounds the whole request even if the daemon never connects', async () => {
  vi.useFakeTimers();
  const pending = Object.assign(new EventEmitter(), { destroy: vi.fn(), end: vi.fn() });
  mocks.request.mockReturnValueOnce(pending);
  const result = expect(serveConfig.read()).rejects.toThrow(denied);
  await vi.advanceTimersByTimeAsync(4500);
  await result;
  expect(pending.destroy).toHaveBeenCalled();
  expect(mocks.request).toHaveBeenCalledOnce();
});

it('does not attempt a pipe connection outside Windows', async () => {
  mocks.platform.mockReturnValue('linux');
  await expect(serveConfig.read()).rejects.toThrow(denied);
  await expect(serveConfig.write({}, digest('{}'))).rejects.toThrow(denied);
  expect(mocks.request).not.toHaveBeenCalled();
});

it('carries If-Match and sibling data over real HTTP on a private fixture, never the installed daemon', async () => {
  const http = await vi.importActual<typeof import('node:http')>('node:http');
  const { randomUUID } = await import('node:crypto');
  const original = JSON.stringify({ Web: { 'pc.example.ts.net:443': { Handlers: {
    '/creative-mcp': { Proxy: 'http://127.0.0.1:12100/_hub' }
  } } } });
  const requests: Array<[string | undefined, string | undefined, string | undefined, string | undefined, string]> = [];
  const fixture = http.createServer((req, res) => {
    let body = '';
    req.setEncoding('utf8');
    req.on('data', chunk => { body += chunk; });
    req.on('end', () => {
      requests.push([req.method, req.url, req.headers.host, req.headers['if-match'], body]);
      if (req.method === 'GET') {
        res.setHeader('Etag', digest(original));
        res.end(original);
      } else {
        res.statusCode = req.headers['if-match'] === digest(original) ? 200 : 412;
        res.end();
      }
    });
  });
  if (process.platform === 'win32') fixture.listen('\\\\.\\pipe\\comgu-serve-fixture-' + randomUUID());
  else fixture.listen(0, '127.0.0.1');
  await once(fixture, 'listening');
  try {
    const address = fixture.address()!;
    const target = typeof address === 'string'
      ? { socketPath: address }
      : { socketPath: undefined, hostname: '127.0.0.1', port: address.port };
    mocks.request.mockImplementation((options: RequestOptions, cb: (res: import('node:http').IncomingMessage) => void) =>
      http.request({ ...options, ...target }, cb));
    const { config, etag } = await serveConfig.read();
    await serveConfig.write(config, etag);
    await expect(serveConfig.write(config, digest('changed'))).rejects.toThrow(denied);
    expect(requests).toEqual([
      ['GET', '/localapi/v0/serve-config', 'local-tailscaled.sock', undefined, ''],
      ['POST', '/localapi/v0/serve-config', 'local-tailscaled.sock', digest(original), original],
      ['POST', '/localapi/v0/serve-config', 'local-tailscaled.sock', digest('changed'), original]
    ]);
  } finally {
    fixture.close();
    await once(fixture, 'close');
  }
});
