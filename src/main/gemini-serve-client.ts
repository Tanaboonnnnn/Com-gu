import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync } from 'node:fs';
import { request as httpRequest } from 'node:http';
import { platform } from 'node:os';
import path from 'node:path';
import { verifiedLocalAPIExecutable } from './gemini-localapi-integrity.js';

export interface ServeConfigClient {
  read(): Promise<{ config: unknown; etag: string }>;
  write(config: unknown, etag: string): Promise<void>;
}

const limit = 1024 * 1024;
const etagSize = 64;
const headerSize = etagSize + 1;
const unavailable = () => new Error('GEMINI_ROUTE_NOT_READY');
const validETag = (tag: unknown): tag is string =>
  typeof tag === 'string' && tag.length === etagSize && /^[0-9a-f]+$/.test(tag);

// The official Windows library establishes the same-account LocalAPI
// connection. Never fall back to raw Node HTTP or independent CLI edits: a
// read followed by CLI set-path cannot enforce our exact approved snapshot.
async function exchangeWindows(op: 'read' | 'cas', input?: Buffer): Promise<Buffer> {
  const deadline = performance.now() + 4000;
  const executable = await verifiedLocalAPIExecutable(deadline);
  if (performance.now() >= deadline) throw unavailable();
  return new Promise((resolve, reject) => {
    const child = spawn(executable, [op], {
      shell: false, windowsHide: true, stdio: ['pipe', 'pipe', 'ignore'], cwd: path.dirname(executable),
      // The helper uses the fixed vendor pipe; it does not inherit app/provider credentials.
      env: process.env.SystemRoot ? { SystemRoot: process.env.SystemRoot } : {}
    });
    const parts: Buffer[] = [];
    let size = 0;
    let settled = false;
    const maxReply = op === 'read' ? headerSize + limit : 0;
    const timer = setTimeout(fail, Math.max(0, deadline - performance.now()));
    function fail() {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      try { child.kill(); } catch { /* termination is scoped to this child */ }
      reject(unavailable());
    }
    child.on('error', fail);
    child.stdin.on('error', fail);
    child.stdout.on('error', fail);
    child.stdout.on('data', (chunk: Buffer) => {
      if (settled) return;
      size += chunk.length;
      if (size > maxReply) return fail();
      parts.push(chunk);
    });
    child.once('close', (code, signal) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      // All refusal/stale/interrupted completions use the existing safe
      // reevaluation path. No daemon output or helper exception enters Activity.
      if (code !== 0 || signal) reject(unavailable());
      else resolve(Buffer.concat(parts, size));
    });
    child.stdin.end(input);
  });
}

// On Linux the daemon exposes the same LocalAPI over its Unix socket, so the
// exact If-Match transaction runs in-process without an external helper.
function tailscaleSocket(): string {
  const explicit = process.env['COMGU_TAILSCALE_SOCKET'];
  if (explicit && path.isAbsolute(explicit)) return explicit;
  const candidates = ['/run/tailscale/tailscaled.sock', '/var/run/tailscale/tailscaled.sock'];
  const runtime = process.env['XDG_RUNTIME_DIR'];
  if (runtime) candidates.push(path.join(runtime, 'tailscale', 'tailscaled.sock'));
  candidates.push('/tmp/tailscaled.sock');
  for (const candidate of candidates) if (existsSync(candidate)) return candidate;
  throw unavailable();
}

function exchangeLinux(op: 'read' | 'cas', input?: Buffer): Promise<Buffer> {
  return new Promise((resolve, reject) => {
    let settled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const finish = (error: Error | null, value?: Buffer) => {
      if (settled) return;
      settled = true;
      if (timer) clearTimeout(timer);
      if (error) reject(error); else resolve(value ?? Buffer.alloc(0));
    };
    let etag: string | undefined;
    let body: Buffer | undefined;
    if (op === 'cas') {
      if (!input || input.length <= etagSize || input.length > headerSize + limit || input[etagSize] !== 10) {
        finish(unavailable());
        return;
      }
      etag = input.subarray(0, etagSize).toString('latin1');
      if (!validETag(etag)) { finish(unavailable()); return; }
      body = input.subarray(headerSize);
    }
    let socketPath: string;
    try { socketPath = tailscaleSocket(); } catch (error) { finish(error as Error); return; }
    const headers: Record<string, string> = { Host: 'local-tailscaled.sock' };
    if (op === 'cas') {
      headers['If-Match'] = etag!;
      headers['Content-Type'] = 'application/json';
      headers['Content-Length'] = String(body!.length);
    }
    const request = httpRequest({
      socketPath, path: '/localapi/v0/serve-config', method: op === 'read' ? 'GET' : 'POST', headers
    }, response => {
      const status = response.statusCode ?? 0;
      if (status !== 200) { response.resume(); finish(unavailable()); return; }
      if (op === 'cas') {
        let ack = 0;
        response.on('data', (chunk: Buffer) => { ack += chunk.length; });
        response.on('end', () => finish(ack === 0 ? null : unavailable()));
        response.on('error', () => finish(unavailable()));
        return;
      }
      const tag = response.headers['etag'];
      const encoding = response.headers['content-encoding'];
      if (typeof tag !== 'string' || !validETag(tag) || (encoding !== undefined && encoding !== 'identity')) {
        response.resume();
        finish(unavailable());
        return;
      }
      const chunks: Buffer[] = [];
      let size = 0;
      response.on('data', (chunk: Buffer) => {
        size += chunk.length;
        if (size > limit + 1) { request.destroy(); finish(unavailable()); return; }
        chunks.push(chunk);
      });
      response.on('end', () => {
        if (size > limit) { finish(unavailable()); return; }
        const payload = Buffer.concat(chunks, size);
        if (createHash('sha256').update(payload).digest('hex') !== tag) { finish(unavailable()); return; }
        finish(null, Buffer.concat([Buffer.from(tag + '\n', 'latin1'), payload]));
      });
      response.on('error', () => finish(unavailable()));
    });
    timer = setTimeout(() => { request.destroy(); finish(unavailable()); }, 4000);
    request.on('error', () => finish(unavailable()));
    request.end(body);
  });
}

async function exchange(op: 'read' | 'cas', input?: Buffer): Promise<Buffer> {
  if (platform() === 'linux') return exchangeLinux(op, input);
  return exchangeWindows(op, input);
}

export const serveConfig: ServeConfigClient = {
  async read() {
    try {
      const frame = await exchange('read');
      const etag = frame.subarray(0, etagSize).toString('latin1');
      const data = frame.subarray(headerSize);
      if (!validETag(etag) || frame[etagSize] !== 10 ||
          etag !== createHash('sha256').update(data).digest('hex')) throw unavailable();
      const config: unknown = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(data));
      if (typeof config !== 'object' || Array.isArray(config)) throw unavailable();
      return { config, etag };
    } catch { throw unavailable(); }
  },
  async write(config, etag) {
    try {
      if (!validETag(etag)) throw unavailable();
      const body = JSON.stringify(config);
      if (!body?.startsWith('{') || Buffer.byteLength(body) > limit) throw unavailable();
      await exchange('cas', Buffer.from(etag + '\n' + body));
    } catch { throw unavailable(); }
  }
};
