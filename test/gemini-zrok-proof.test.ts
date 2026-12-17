import { EventEmitter } from 'node:events';
import type { IncomingMessage } from 'node:http';
import { Readable } from 'node:stream';
import { describe, expect, it, vi } from 'vitest';
import type { get } from 'node:https';
import { APP_VERSION } from '../src/main/version.js';

const host = 'comgu-proof-fixture.shares.zrok.io';
const fixture = { issuer: 'https://' + host,
  path: '/.well-known/comgu-route-check/' + 'Q'.repeat(32), response: 'z'.repeat(43) };

function transport(statusCode: number, body: string, contentType = 'text/plain; charset=us-ascii', tls = true) {
  const get = vi.fn((_options: unknown, receive: (r: IncomingMessage) => void) => {
    const request = new EventEmitter();
    const result = Object.assign(Readable.from([Buffer.from(body)]), {
      statusCode, headers: { 'content-type': contentType, 'set-cookie': ['provider-cookie=not-used'], location: 'https://unexpected.example.test/' },
      socket: { authorized: tls }
    });
    queueMicrotask(() => receive(result as unknown as IncomingMessage));
    return request;
  });
  const resolve = vi.fn(async (_host: string) => [{ address: '8.8.8.8', family: 4 }]);
  return { get, resolve, deps: { resolve, get: get as unknown as typeof getHttps } };
}

// Tests supply transport outcomes, never make requests to provider hosts or public IPs.
type HttpsGet = typeof get;
const getHttps = undefined as unknown as HttpsGet;
const proofModule = async () => {
  // Let the baseline assert an absent feature without a top-level import error.
  const file = '../src/main/gemini-zrok-proof.js';
  const feature = await import(file).catch(() => null);
  expect(feature?.verifyZrokProof, 'this build must verify the exact zrok TLS route before opening').toBeTypeOf('function');
  return feature.verifyZrokProof as (proof: typeof fixture, signal?: AbortSignal, deps?: ReturnType<typeof transport>['deps']) => Promise<void>;
};

describe('zrok public proof boundary', () => {
  it('uses an honestly identified machine request to the pinned HTTPS authority without browser headers or credentials', async () => {
    const verify = await proofModule();
    const t = transport(200, fixture.response);
    await verify(fixture, undefined, t.deps);
    expect(t.resolve).toHaveBeenCalledExactlyOnceWith(host);
    expect(t.get).toHaveBeenCalledOnce();
    const request = t.get.mock.calls[0]![0] as { headers: Record<string, string> };
    expect(request).toMatchObject({ hostname: '8.8.8.8', port: 443, servername: host,
      path: fixture.path, method: 'GET', agent: false, rejectUnauthorized: true });
    expect(request.headers).toEqual({ Host: host, 'User-Agent': 'ComGu/' + APP_VERSION + ' (public-link verifier)',
      Accept: 'text/plain', 'Accept-Encoding': 'identity', 'Cache-Control': 'no-store' });
  });

  it('rejects an unsupported family, alias, port, path and userinfo before a lookup', async () => {
    const verify = await proofModule();
    const t = transport(200, fixture.response);
    for (const issuer of [
      'https://fixture.share.zrok.io', 'https://fixture.shares.zrok.io.evil.test',
      'https://extra.fixture.shares.zrok.io', 'https://' + host + ':443', 'https://' + host + '/mcp',
      'https://user@' + host, 'https://' + host + '/#fragment', 'https://' + host + '\n', 'http://' + host
    ]) {
      await expect(verify({ ...fixture, issuer }, undefined, t.deps)).rejects.toThrow('GEMINI_ROUTE_INVALID');
    }
    expect(t.resolve).not.toHaveBeenCalled();
    expect(t.get).not.toHaveBeenCalled();
  });

  it('fails before a socket when resolution includes any private, mapped or reserved address', async () => {
    const verify = await proofModule();
    for (const [address, family] of [['127.0.0.1',4],['100.66.1.1',4],['169.254.169.254',4],
      ['192.168.1.1',4],['198.18.0.1',4],['::ffff:192.168.1.1',6],['fe80::1',6],['2002::1',6],['2001:db8::1',6]] as const) {
      const t = transport(200, fixture.response);
      t.resolve.mockResolvedValue([{ address: '8.8.8.8', family: 4 }, { address, family }]);
      await expect(verify(fixture, undefined, t.deps)).rejects.toThrow('GEMINI_ZROK_UNREACHABLE');
      expect(t.get).not.toHaveBeenCalled();
    }
  });

  it('reports the actual warning, redirects and wrong proof without cookies, retries or false verification', async () => {
    const verify = await proofModule();
    for (const [s, body, media, tls, error] of [
      [200, '<html><meta name="description" content="zrok interstitial"></html>', 'text/html', true, 'GEMINI_ZROK_INTERSTITIAL'],
      [200, '<html>Another application</html>', 'text/html', true, 'GEMINI_ZROK_TARGET'],
      [200, fixture.response, 'text/html', true, 'GEMINI_ZROK_TARGET'],
      [302, fixture.response, 'text/plain', true, 'GEMINI_ZROK_ACCESS'],
      [401, '', 'text/plain', true, 'GEMINI_ZROK_ACCESS'],
      [200, fixture.path, 'text/plain', true, 'GEMINI_ZROK_TARGET'],
      [200, 'a'.repeat(20000), 'text/plain', true, 'GEMINI_ZROK_TARGET'],
      [200, fixture.response, 'text/plain', false, 'GEMINI_ZROK_TLS']
    ] as const) {
      const t = transport(s, body, media, tls);
      await expect(verify(fixture, undefined, t.deps)).rejects.toThrow(error);
      expect(t.get).toHaveBeenCalledOnce();
    }
  });
});
