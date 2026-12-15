import { createHash } from 'node:crypto';
import { request } from 'node:http';
import { platform } from 'node:os';

export interface ServeConfigClient {
  read(): Promise<{ config: unknown; etag: string }>;
  write(config: unknown, etag: string): Promise<void>;
}

// Tailscale LocalAPI: paths/paths.go, client/local/serve.go and ipn/ipnlocal/serve.go.
// A CLI read followed by --set-path is NOT atomic: a sibling mount could
// change between commands. Never write without the exact daemon snapshot tag.
const pipe = String.raw`\\.\pipe\ProtectedPrefix\Administrators\Tailscale\tailscaled`;
const limit = 1024 * 1024;
const unavailable = () => new Error('GEMINI_ROUTE_NOT_READY');

function exchange(post?: { body: string; etag: string }): Promise<{ data: Buffer; etag?: string }> {
  return new Promise((resolve, reject) => {
    if (platform() !== 'win32') throw unavailable();
    const req = request({
      socketPath: pipe, agent: false, path: '/localapi/v0/serve-config', method: post ? 'POST' : 'GET',
      headers: {
        Host: 'local-tailscaled.sock',
        ...(post && { 'If-Match': post.etag, 'Content-Type': 'application/json', 'Content-Length': Buffer.byteLength(post.body) })
      }
    }, res => {
      res.on('error', fail);
      if (res.statusCode !== 200) return fail(); // includes 412: re-evaluate, never replay
      const parts: Buffer[] = [];
      let size = 0;
      res.on('data', (chunk: Buffer) => {
        size += chunk.length;
        if (size > limit) return fail();
        parts.push(chunk);
      });
      res.once('end', () => {
        if (!res.complete) return fail();
        clearTimeout(timer);
        resolve({ data: Buffer.concat(parts), etag: res.headers.etag });
      });
    });
    // Bound the entire operation, including pipe connect and a stalled body.
    const timer = setTimeout(fail, 4000);
    function fail() {
      clearTimeout(timer);
      reject(unavailable());
      req.destroy();
    }
    req.on('error', fail);
    req.end(post?.body);
  });
}

export const serveConfig: ServeConfigClient = {
  async read() {
    try {
      const { data, etag } = await exchange();
      if (!etag || etag !== createHash('sha256').update(data).digest('hex')) throw unavailable();
      const config: unknown = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(data));
      if (typeof config !== 'object' || Array.isArray(config)) throw unavailable();
      return { config, etag }; // null is a valid, previously unused ServeConfig
    } catch { throw unavailable(); } // no daemon diagnostics or secrets outside this boundary
  },
  async write(config, etag) {
    try {
      if (typeof etag !== 'string' || !/^[0-9a-f]{64}$/.test(etag)) throw unavailable();
      const body = JSON.stringify(config);
      if (!body?.startsWith('{') || Buffer.byteLength(body) > limit) throw unavailable();
      await exchange({ body, etag });
    } catch { throw unavailable(); }
  }
};
