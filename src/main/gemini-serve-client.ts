import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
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
async function exchange(op: 'read' | 'cas', input?: Buffer): Promise<Buffer> {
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
