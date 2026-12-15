import { randomBytes } from 'node:crypto';

const hosted = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.shares\.zrok\.io$/;
export const ZROK_COMGU_PORT = 43829;
export const ZROK_PROOF_PREFIX = '/.well-known/comgu-route-check/';

// Hosted zrok v2 uses the plural namespace. An origin, not a URL the app is
// allowed to follow or a provider management address. Keep aliases distinct.
export function isZrokIssuer(value) {
  if (typeof value !== 'string' || value.length > 100) return false;
  try {
    const url = new URL(value);
    return url.protocol === 'https:' && !url.port && value === url.origin && hosted.test(url.hostname);
  } catch { return false; }
}

// Owned by one loopback listener. It starts with no HTTP OAuth/MCP authority,
// including after restart with a valid saved pairing for this same issuer.
export function createZrokAdmission(issuer, verify, live = () => true) {
  if (!isZrokIssuer(issuer) || typeof verify !== 'function' || typeof live !== 'function')
    throw new Error('Invalid zrok ingress');
  let listening = true;
  let granted = false;
  let pending;
  const unavailable = () => new Error('GEMINI_CANDIDATE_NOT_READY');
  const permitted = () => {
    try { return listening && live() === true; }
    catch { return false; }
  };
  const ready = () => permitted() && granted;
  return {
    ready,
    serve(req, res) {
      if (pending && !pending.served && permitted() && req.method === 'GET' && req.url === pending.path &&
          !req.headersDistinct.authorization && !req.headersDistinct.cookie && !req.headersDistinct.origin) {
        pending.served = true;
        res.writeHead(200, { 'content-type': 'text/plain; charset=us-ascii', 'cache-control': 'no-store',
          'x-content-type-options': 'nosniff', 'referrer-policy': 'no-referrer' });
        res.end(pending.response);
        return true;
      }
      // The challenge endpoint always closes after use, even if the OAuth
      // routes are subsequently unlocked. Unknown paths are never forwarded.
      if (ready() && !req.url?.startsWith(ZROK_PROOF_PREFIX)) return false;
      res.writeHead(404, { 'cache-control': 'no-store', 'x-content-type-options': 'nosniff' });
      res.end();
      return true;
    },
    async prove(stillCurrent) {
      if (!permitted() || pending || granted || typeof stillCurrent !== 'function') throw unavailable();
      const probe = {
        path: ZROK_PROOF_PREFIX + randomBytes(24).toString('base64url'),
        response: randomBytes(32).toString('base64url'),
        served: false,
        abort: new AbortController()
      };
      pending = probe;
      try {
        if (!await stillCurrent() || !permitted()) throw unavailable();
        await verify(Object.freeze({ issuer, path: probe.path, response: probe.response }), probe.abort.signal);
        if (!probe.served || !permitted() || !await stillCurrent() || !permitted() || pending !== probe)
          throw unavailable();
        granted = true;
      } finally {
        if (pending === probe) pending = undefined;
      }
    },
    close() {
      listening = false;
      granted = false;
      pending?.abort.abort();
      pending = undefined;
    }
  };
}
