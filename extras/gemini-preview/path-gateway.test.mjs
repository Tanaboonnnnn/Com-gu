import assert from 'node:assert/strict';
import { createHash, randomBytes } from 'node:crypto';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { request as httpRequest } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { prepareDesktopPairing } from './desktop-pairing.mjs';
import { startDesktopCandidate } from './desktop-runtime.mjs';
import { createPairing } from './pairing.mjs';

const origin = 'https://fixture.tailnet.ts.net';
const issuer = origin + '/comgu';
const resource = issuer + '/mcp';
const prm = '/.well-known/oauth-protected-resource';
const as = '/.well-known/oauth-authorization-server';

async function fixture(t, route = issuer) {
  const dir = await mkdtemp(join(tmpdir(), 'comgu-path-'));
  const options = { issuer: route, db: join(dir, 'pair.json'), workspaceLabel: 'fixture', readFixture: async () => 'ok' };
  let gateway;
  t.after(async () => {
    await gateway?.close();
    await rm(dir, { recursive: true, force: true });
  });
  gateway = await startDesktopCandidate(options);
  const base = 'http://127.0.0.1:' + gateway.port;
  const request = (path, init) => fetch(base + path, { ...init, redirect: 'error', signal: AbortSignal.timeout(5000) });
  // Model Tailscale's http.StripPrefix(mount) and its proxy target path.
  const throughMount = (path, init) => {
    for (const [mount, target] of [['/comgu', ''], [prm + '/comgu/mcp', prm + '/mcp'], [as + '/comgu', as]]) {
      if (path === mount || path.startsWith(mount + '/') || path.startsWith(mount + '?')) return request(target + path.slice(mount.length), init);
    }
    throw Error('not a configured mount');
  };
  return { gateway, request, throughMount, options };
}

test('the desktop accepts only the exact 443 Gemini mount in addition to legacy origins', async () => {
  const candidate = {
    workspaceLabel: 'fixture', loopbackReady: async () => true,
    pairing: { arm: async () => { throw Error('unexpected re-arm'); }, canResume: async () => true }
  };
  for (const invalid of [issuer + '/', issuer + '?q', issuer + '#', issuer + '/mcp', origin + '/other',
    origin + ':8443/comgu', origin + '/other/../comgu', 'https://user@fixture.tailnet.ts.net/comgu']) {
    await assert.rejects(prepareDesktopPairing({ ...candidate, issuer: invalid }));
    await assert.rejects(createPairing({ issuer: invalid, db: 'unused', acceptRedirect: () => false }));
  }
  const resumed = await prepareDesktopPairing({ ...candidate, issuer });
  assert.deepEqual(resumed, { mcpUrl: resource, reused: true, workspaceLabel: 'fixture' });
});

test('shared 443 discovery uses RFC 9728 and RFC 8414 paths, including stripped loopback targets', async t => {
  const { throughMount } = await fixture(t);
  const r = await throughMount('/comgu/mcp');
  assert.equal(r.status, 401);
  assert.equal(r.headers.get('www-authenticate'), 'Bearer resource_metadata="' + origin + prm + '/comgu/mcp"');
  for (const suffix of ['', '/']) {
    const pr = await throughMount(prm + '/comgu/mcp' + suffix);
    assert.equal(pr.status, 200);
    const m = await pr.json();
    assert.equal(m.resource, resource);
    assert.deepEqual(m.authorization_servers, [issuer]);
    const authority = await throughMount(as + '/comgu' + suffix);
    assert.equal(authority.status, 200);
    const a = await authority.json();
    assert.equal(a.issuer, issuer);
    assert.equal(a.authorization_endpoint, issuer + '/authorize');
    assert.equal(a.token_endpoint, issuer + '/token');
    assert.equal(a.registration_endpoint, undefined);
    assert.deepEqual(a.token_endpoint_auth_methods_supported, ['client_secret_basic', 'client_secret_post']);
    assert.deepEqual(a.code_challenge_methods_supported, ['S256']);
  }
  for (const path of ['/comgu/register', '/comgu/other/mcp', '/comgu/comgu/mcp', '/comgu/comgu/authorize',
    '/comgu/comgu/token', as + '/comgu/authorize', as + '/comgu/token', as + '/comgu/comgu',
    prm + '/comgu/mcp/mcp', prm + '/comgu/mcp?x', '/comgu/authorize/', '/comgu/mcp/', '/comgu/mcp?x',
    '/comgu/mcp%2f', '/comgu/.well-known/oauth-authorization-server/comgu']) {
    const method = /(?:register|token)$/.test(path) ? 'POST' : 'GET';
    assert.equal((await throughMount(path, { method })).status, 404, path);
  }
});

test('shared listener accepts only loopback or its forwarded public Host and blocks browser API calls', async t => {
  const { gateway } = await fixture(t);
  // Use raw HTTP headers, since fetch normalizes duplicates and Host.
  const probe = (path, headers, method = 'GET') => new Promise((resolve, reject) => {
    const request = httpRequest({
      hostname: '127.0.0.1', port: gateway.port, path, headers, method,
      agent: false, signal: AbortSignal.timeout(3000)
    }, response => {
      response.resume();
      resolve(response.statusCode);
    });
    request.on('error', reject);
    request.end();
  });
  const host = new URL(issuer).host;
  assert.equal(await probe(as, { host }), 200);
  assert.equal(await probe(as, { host: host + ':443' }), 200);
  assert.equal(await probe(as, { host: 'other.example.test' }), 403);
  assert.equal(await probe('/mcp', { host: host + ':8443' }), 403);
  assert.equal(await probe('/mcp', { host, origin: 'https://other.example.test' }), 403);
  assert.equal(await probe('/token', { host, origin }, 'POST'), 403);
  assert.equal(await probe('/token?', { host, origin }, 'POST'), 403);
  assert.equal(await probe('/authorize', { host, origin: [origin, origin] }, 'POST'), 403);
  for (const path of ['/mcp', '/token']) {
    assert.equal(await probe(path, { host, authorization: ['test-only', 'test-only'] }, 'POST'), 403);
  }
});

test('manual mounted OAuth remains bound to the path through approval, code, token and MCP', async t => {
  const { throughMount, gateway, options } = await fixture(t);
  const { mcpUrl, clientId, clientSecret, pin } = await gateway.begin();
  assert.equal(mcpUrl, resource);
  const verifier = randomBytes(32).toString('base64url');
  const redirect = 'https://oauth-redirect.googleusercontent.com/r/example';
  const fields = { response_type: 'code', redirect_uri: redirect, client_id: clientId, state: 'fixture-state',
    code_challenge: createHash('sha256').update(verifier).digest('base64url'), code_challenge_method: 'S256', resource };
  const snapshot = await readFile(options.db, 'utf8');
  for (const probe of [{}, { ...fields, client_id: '' }, { ...fields, state: '' },
    { ...fields, code_challenge: '' }, { ...fields, resource: origin + '/mcp' }]) {
    const r = await throughMount('/comgu/authorize?' + new URLSearchParams(probe));
    assert.equal(r.status, 400);
    assert.deepEqual(await r.json(), { error: 'invalid_request' });
  }
  assert.ok(snapshot === await readFile(options.db, 'utf8'));
  const form = await throughMount('/comgu/authorize?' + new URLSearchParams(fields));
  assert.equal(form.status, 200);
  const html = await form.text();
  assert.match(html, /action="\/comgu\/authorize"/);
  const confirmation = html.match(/name="confirmation" value="([^"]+)"/)?.[1];
  assert.ok(confirmation);
  const post = (path, body, headers = {}) => throughMount(path, { method: 'POST', body: new URLSearchParams(body), headers });
  const approval = { ...fields, confirmation, pin };
  assert.equal((await post('/comgu/authorize', approval, { origin: 'https://other.example.test' })).status, 400);
  assert.equal((await post('/comgu/authorize', { ...approval, state: 'tampered' }, { origin })).status, 400);
  const approved = await post('/comgu/authorize', approval, { origin });
  assert.equal(approved.status, 200);
  const callback = new URL((await approved.text()).match(/id="continue" href="([^"]+)"/)[1].replaceAll('&amp;', '&'));
  assert.equal(callback.origin + callback.pathname, redirect);
  assert.equal(callback.searchParams.get('state'), fields.state);
  const basic = { authorization: 'Basic ' + Buffer.from(clientId + ':' + clientSecret).toString('base64') };
  const grant = { grant_type: 'authorization_code', code: callback.searchParams.get('code'),
    code_verifier: verifier, redirect_uri: redirect, resource };
  assert.equal((await post('/comgu/token', { ...grant, resource: origin + '/mcp' }, basic)).status, 400);
  assert.equal((await post('/comgu/token', { ...grant, code_verifier: 'x'.repeat(43) }, basic)).status, 400);
  const exchange = await post('/comgu/token', grant, basic);
  assert.equal(exchange.status, 200);
  assert.equal((await post('/comgu/token', grant, basic)).status, 400);
  const tokens = await exchange.json();
  const call = await throughMount('/comgu/mcp', { method: 'POST',
    headers: { 'content-type': 'application/json', authorization: 'Bearer ' + tokens.access_token },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'read_fixture' } }) });
  assert.equal((await call.json()).result.content[0].text, 'ok');
  const refresh = { grant_type: 'refresh_token', refresh_token: tokens.refresh_token,
    client_id: clientId, client_secret: clientSecret, resource };
  assert.equal((await post('/comgu/token', { ...refresh, resource: origin + '/mcp' })).status, 400);
  assert.equal((await post('/comgu/token', { ...refresh, resource: '' })).status, 400);
  assert.equal((await post('/comgu/token', refresh)).status, 200);
  assert.deepEqual(await gateway.begin(), { mcpUrl: resource, reused: true, workspaceLabel: 'fixture' });
});

test('legacy dedicated desktop routes keep their original URLs and registration metadata', async t => {
  for (const port of ['8443', '10000']) {
    const legacy = origin + ':' + port;
    const { request, gateway } = await fixture(t, legacy);
    assert.equal((await gateway.begin()).mcpUrl, legacy + '/mcp');
    assert.equal((await (await request(as)).json()).registration_endpoint, legacy + '/register');
    assert.equal((await request('/comgu/mcp')).status, 404);
    assert.equal((await request(as + '/comgu')).status, 404);
    assert.equal((await request('/authorize')).status, 400);
  }
});
