import type { LookupAddress } from 'node:dns';
import { lookup } from 'node:dns/promises';
import type { IncomingMessage } from 'node:http';
import { get } from 'node:https';
import { BlockList, isIP } from 'node:net';
import { checkServerIdentity, type TLSSocket } from 'node:tls';
import { APP_VERSION } from './version.js';
// @ts-expect-error The standalone desktop gateway uses the same hosted-issuer allowlist.
import { isZrokIssuer, ZROK_PROOF_PREFIX } from '../../extras/gemini-preview/zrok-ingress.mjs';

type Proof = Readonly<{ issuer: string; path: string; response: string }>;
type Transport = {
  resolve: (hostname: string) => Promise<LookupAddress[]>;
  get: typeof get;
};

const nonPublic = new BlockList();
for (const [address, bits] of [
  ['0.0.0.0', 8], ['10.0.0.0', 8], ['100.64.0.0', 10], ['127.0.0.0', 8], ['169.254.0.0', 16],
  ['172.16.0.0', 12], ['192.0.0.0', 24], ['192.0.2.0', 24], ['192.88.99.0', 24], ['192.168.0.0', 16],
  ['198.18.0.0', 15], ['198.51.100.0', 24], ['203.0.113.0', 24], ['224.0.0.0', 4], ['240.0.0.0', 4]
] as const) nonPublic.addSubnet(address, bits);
const globalV6 = new BlockList();
globalV6.addSubnet('2000::', 3, 'ipv6');
for (const [address, bits] of [
  ['2001::', 23], ['2001:db8::', 32], ['2002::', 16], ['3fff::', 20]
] as const) nonPublic.addSubnet(address, bits, 'ipv6');

function publicAddress({ address, family }: LookupAddress) {
  if (isIP(address) !== family || address.includes('%')) return false;
  return family === 4 ? !nonPublic.check(address, 'ipv4')
    : family === 6 && globalV6.check(address, 'ipv6') && !nonPublic.check(address, 'ipv6');
}

const fault = (code: string) => new Error(code);
const disconnected = () => fault('GEMINI_ZROK_UNREACHABLE');
const wrongTarget = () => fault('GEMINI_ZROK_TARGET');
const insecure = () => fault('GEMINI_ZROK_TLS');
const warning = (text: string) => /<meta\b[^>]{0,180}\bcontent=["']zrok interstitial["']/i.test(text);

function whileAllowed<T>(promise: Promise<T>, signal: AbortSignal): Promise<T> {
  return new Promise((resolve, reject) => {
    const abort = () => reject(disconnected());
    signal.addEventListener('abort', abort, { once: true });
    promise.then(resolve, reject).finally(() => signal.removeEventListener('abort', abort)).catch(() => undefined);
    if (signal.aborted) abort();
  });
}

async function checkResponse(res: IncomingMessage, expected: string) {
  try {
    if ((res.socket as TLSSocket | null)?.authorized !== true) throw insecure();
    const status = res.statusCode ?? 0;
    if (status === 401 || status === 403 || status === 407 || (status >= 300 && status < 400))
      throw fault('GEMINI_ZROK_ACCESS');
    if (status !== 200) throw wrongTarget();
    let prefix = '';
    for await (const chunk of res) {
      const bytes = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
      // Keep only a bounded prefix. The provider may return a much larger HTML
      // warning page; do not render or store it, or follow any redirects.
      const available = 4096 - prefix.length;
      prefix += bytes.subarray(0, available).toString('latin1');
      if (warning(prefix)) throw fault('GEMINI_ZROK_INTERSTITIAL');
      if (bytes.length > available) throw wrongTarget();
    }
    if (!/^text\/plain(?:\s*;|$)/i.test(res.headers['content-type'] ?? '') ||
        res.headers['content-encoding'] || prefix !== expected) throw wrongTarget();
  } finally {
    if (!res.complete) res.destroy();
  }
}

/** Anonymous, deliberate one-shot check after local native consent. Never follow an external URL. */
export async function verifyZrokProof(
  proof: Proof,
  canceled?: AbortSignal,
  transport: Transport = { resolve: hostname => lookup(hostname, { all: true }), get }
): Promise<void> {
  if (!isZrokIssuer(proof.issuer) || !proof.path.startsWith(ZROK_PROOF_PREFIX) ||
      proof.path.length !== ZROK_PROOF_PREFIX.length + 32 ||
      !/^[A-Za-z0-9_-]{32}$/.test(proof.path.slice(ZROK_PROOF_PREFIX.length)) ||
      proof.response.length !== 43 || !/^[A-Za-z0-9_-]{43}$/.test(proof.response))
    throw fault('GEMINI_ROUTE_INVALID');
  const hostname = new URL(proof.issuer).hostname;
  const deadline = AbortSignal.timeout(5000);
  const signal = canceled ? AbortSignal.any([deadline, canceled]) : deadline;
  if (signal.aborted) throw disconnected();
  let addresses: LookupAddress[];
  try { addresses = await whileAllowed(transport.resolve(hostname), signal); }
  catch { throw disconnected(); }
  if (signal.aborted || !addresses.length || !addresses.every(publicAddress)) throw disconnected();
  // Dial the validated IP, not another lookup of the hostname. Use the
  // original public DNS name for Host, SNI and certificate verification.
  const target = addresses[0]!;
  await whileAllowed(new Promise<void>((resolve, reject) => {
    try {
      const request = transport.get({
        hostname: target.address, family: target.family, port: 443, servername: hostname,
        path: proof.path, method: 'GET', agent: false, signal, rejectUnauthorized: true,
        checkServerIdentity: (_server, cert) => checkServerIdentity(hostname, cert),
        headers: {
          Host: hostname,
          // zrok distinguishes interactive browsers from ordinary HTTP clients.
          // This request proves the listener, not a browser visit or Gemini access.
          'User-Agent': 'ComGu/' + APP_VERSION + ' (public-link verifier)',
          Accept: 'text/plain', 'Accept-Encoding': 'identity', 'Cache-Control': 'no-store'
        }
      }, res => { void checkResponse(res, proof.response).then(resolve, reject); });
      request.once('error', (error: NodeJS.ErrnoException) => {
        const code = error.code ?? '';
        reject(/^(ERR_TLS_|ERR_SSL_|CERT_|UNABLE_TO_|DEPTH_ZERO_|SELF_SIGNED_)/.test(code) ? insecure() : disconnected());
      });
    } catch { reject(disconnected()); }
  }), signal);
}
