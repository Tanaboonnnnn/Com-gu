import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { access, mkdtemp, readFile, rm } from 'node:fs/promises';
import { request } from 'node:http';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { startDesktopCandidate } from './desktop-runtime.mjs';

const host = 'workspace-fixture.shares.zrok.io';
const issuer = 'https://' + host;
const resource = issuer + '/mcp';
const resourceMetadata = '/.well-known/oauth-protected-resource/mcp';
const issuerMetadata = '/.well-known/oauth-authorization-server';

function web(port, path, { method = 'GET', headers = {}, body } = {}) {
  return new Promise((resolve, reject) => {
    const req = request({ hostname: '127.0.0.1', port, path, method, agent: false,
      headers: { Host: host, ...headers }, signal: AbortSignal.timeout(3000) }, res => {
      let response = '';
      res.setEncoding('utf8');
      res.on('data', part => response += part);
      res.once('end', () => resolve({ status: res.statusCode, headers: res.headers, body: response }));
      res.once('error', reject);
    });
    req.once('error', reject);
    req.end(body);
  });
}

async function createFixture(t, outcome) {
  const dir = await mkdtemp(join(tmpdir(), 'comgu-zrok-admission-'));
  const db = join(dir, 'pairing.json');
  let candidate;
  t.after(async () => {
    await candidate?.close();
    await rm(dir, { recursive: true, force: true });
  });
  const start = () => startDesktopCandidate({ issuer, db, workspaceLabel: 'Synthetic', provider: 'zrok',
    readFixture: () => 'synthetic fixture',
    verifyZrok: async proof => {
      assert.equal(proof.issuer, issuer);
      const local = await web(candidate.port, proof.path);
      assert.equal(local.status, 200);
      assert.equal(local.body, proof.response);
      assert.equal((await web(candidate.port, proof.path)).status, 404, 'route proof is one-use');
      await outcome?.();
    }
  });
  candidate = await start();
  return { db, candidate, async restart() {
    await candidate.close();
    candidate = await start();
    return candidate;
  } };
}

test('operator-managed zrok exposes neither pairing nor OAuth/MCP before this listener proves its public route', async t => {
  const { candidate, db } = await createFixture(t);
  assert.equal((await web(candidate.port, '/mcp')).status, 404);
  assert.equal((await web(candidate.port, resourceMetadata)).status, 404);
  assert.equal((await web(candidate.port, issuerMetadata)).status, 404);
  await assert.rejects(candidate.begin(), /GEMINI_CANDIDATE_NOT_READY/);
  await assert.rejects(access(db), { code: 'ENOENT' });
  await candidate.proveZrok(async () => true);
  const pair = await candidate.begin();
  assert.equal(pair.mcpUrl, resource);
  assert.match(pair.clientSecret, /^[A-Za-z0-9_-]{43}$/);
  assert.ok(pair.pin);
  assert.notEqual(pair.clientSecret, pair.pin);
  assert.equal((await web(candidate.port, '/mcp')).status, 401);
  assert.equal((await web(candidate.port, '/mcp')).headers['www-authenticate'],
    'Bearer resource_metadata="' + issuer + resourceMetadata + '"');
  assert.deepEqual(JSON.parse((await web(candidate.port, resourceMetadata)).body).authorization_servers, [issuer]);
  const metadata = JSON.parse((await web(candidate.port, issuerMetadata)).body);
  assert.equal(metadata.issuer, issuer);
  assert.equal(metadata.authorization_endpoint, issuer + '/authorize');
  assert.equal(metadata.token_endpoint, issuer + '/token');
  assert.deepEqual(metadata.code_challenge_methods_supported, ['S256']);
  assert.deepEqual(new Set(metadata.token_endpoint_auth_methods_supported), new Set(['client_secret_basic', 'client_secret_post']));
  assert.equal(Object.hasOwn(metadata, 'registration_endpoint'), false);
  assert.equal((await web(candidate.port, '/register', { method: 'POST' })).status, 404);
  assert.equal((await web(candidate.port, '/mcp', { headers: { Host: '127.0.0.1:' + candidate.port, 'X-Forwarded-Host': host } })).status, 403);
  assert.equal((await web(candidate.port, '/mcp', { headers: { Origin: issuer } })).status, 403);
  assert.equal((await web(candidate.port, '/token', { method: 'POST', headers: { Origin: issuer } })).status, 403);
  assert.equal((await web(candidate.port, '/token?', { method: 'POST', headers: { Origin: issuer } })).status, 403);
  assert.equal((await web(candidate.port, '/unexpected/../token', { method: 'POST' })).status, 404);
  assert.equal((await web(candidate.port, '/%2e/token', { method: 'POST' })).status, 404);
  await assert.rejects(candidate.proveZrok(async () => true), /GEMINI_CANDIDATE_NOT_READY/);
  assert.equal((await web(candidate.port, '/mcp')).status, 401, 'rejected duplicate proof does not close the running listener');
});

test('wrong public destination or changed scope never arms a zrok pair', async t => {
  let valid = true;
  const { candidate, db } = await createFixture(t, () => { valid = false; });
  await assert.rejects(candidate.proveZrok(async () => valid), /GEMINI_CANDIDATE_NOT_READY/);
  await assert.rejects(candidate.begin(), /GEMINI_CANDIDATE_NOT_READY/);
  assert.equal((await web(candidate.port, '/mcp')).status, 404);
  await assert.rejects(access(db), { code: 'ENOENT' });
});

test('a hosted zrok address cannot fall into legacy and singular is not a hosted v2 alias', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'comgu-zrok-mode-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const settings = { issuer, db: join(dir, 'pairing.json'), workspaceLabel: 'Synthetic' };
  async function attempt(options) {
    const unexpected = await startDesktopCandidate(options);
    await unexpected.close();
  }
  await assert.rejects(attempt(settings), /Invalid|requires/);
  await assert.rejects(attempt({ ...settings, provider: 'zrok', verifyZrok: async () => {},
    issuer: 'https://workspace-fixture.share.zrok.io' }), /Invalid|requires/);
});

test('verified zrok completes confidential PKCE and reuses the same pair across a fresh verified runtime', async t => {
  const { candidate, db, restart } = await createFixture(t);
  await candidate.proveZrok(async () => true);
  const client = await candidate.begin();
  const verifier = 'X'.repeat(43);
  const redirect = 'https://oauth-redirect.googleusercontent.com/r/comgu-fixture';
  const fields = {
    response_type: 'code', client_id: client.clientId, redirect_uri: redirect,
    code_challenge: createHash('sha256').update(verifier).digest('base64url'),
    code_challenge_method: 'S256', state: 'synthetic-state', resource
  };
  const params = new URLSearchParams(fields);
  assert.equal((await web(candidate.port, '/authorize?' + new URLSearchParams({ ...fields, resource: issuer + '/else' }))).status, 400);
  const form = await web(candidate.port, '/authorize?' + params);
  assert.equal(form.status, 200);
  const confirmation = /name="confirmation" value="([^"]+)"/.exec(form.body)?.[1];
  assert.ok(confirmation);
  const post = new URLSearchParams({ ...fields, confirmation, pin: client.pin }).toString();
  const headers = { 'Content-Type': 'application/x-www-form-urlencoded', Origin: issuer };
  assert.equal((await web(candidate.port, '/authorize', { method: 'POST', headers: { ...headers, Origin: 'null' }, body: post })).status, 400);
  const consent = await web(candidate.port, '/authorize', { method: 'POST', headers, body: post });
  assert.equal(consent.status, 200);
  const href = /id="continue" href="([^"]+)"/.exec(consent.body)?.[1];
  assert.ok(href);
  const callback = new URL(href.replaceAll('&amp;', '&'));
  assert.equal(callback.origin + callback.pathname, redirect);
  assert.equal(callback.searchParams.get('state'), fields.state);
  const basic = Buffer.from(client.clientId + ':' + client.clientSecret).toString('base64');
  const token = async (secret, audience) => web(candidate.port, '/token', { method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded', ...(secret ? { Authorization: 'Basic ' + secret } : {}) },
    body: new URLSearchParams({ grant_type: 'authorization_code', code: callback.searchParams.get('code'),
      redirect_uri: redirect, code_verifier: verifier, resource: audience }).toString() });
  assert.equal((await token('', resource)).status, 400);
  assert.equal((await token(basic, issuer + '/else')).status, 400);
  assert.deepEqual(await candidate.status(), { paired: false, readSucceeded: false, accounts: { paired: 0, pending: 0, limit: 8 } });
  const exchange = await token(basic, resource);
  assert.equal(exchange.status, 200);
  const signedIn = JSON.parse(exchange.body);
  const refreshed = await web(candidate.port, '/token', { method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded' }, body: new URLSearchParams({
      grant_type: 'refresh_token', client_id: client.clientId, client_secret: client.clientSecret,
      refresh_token: signedIn.refresh_token, resource
    }).toString() });
  assert.equal(refreshed.status, 200, 'confidential client_secret_post refresh remains supported');
  const session = JSON.parse(refreshed.body).access_token;
  const rpc = { method: 'POST', headers: { 'Content-Type': 'application/json', Authorization: 'Bearer ' + session },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'read_fixture', arguments: {} } }) };
  assert.equal((await web(candidate.port, '/mcp', { ...rpc, headers: { ...rpc.headers, Host: 'another-fixture.shares.zrok.io' } })).status, 403);
  const read = await web(candidate.port, '/mcp', rpc);
  assert.equal(read.status, 200);
  assert.deepEqual(JSON.parse(read.body).result.content, [{ type: 'text', text: 'synthetic fixture' }]);
  assert.deepEqual(await candidate.status(), { paired: true, readSucceeded: false, accounts: { paired: 1, pending: 0, limit: 8 } });
  const pairBytes = await readFile(db);
  const reopened = await restart();
  assert.equal(await reopened.canResume(), true);
  assert.equal((await web(reopened.port, resourceMetadata)).status, 404);
  const closed = await web(reopened.port, '/mcp', rpc);
  assert.equal(closed.status, 404);
  assert.equal(closed.body, '');
  assert.equal((await web(reopened.port, '/mcp', {
    ...rpc, headers: { ...rpc.headers, Host: 'another-fixture.shares.zrok.io' }
  })).status, 403);
  await reopened.proveZrok(() => reopened.canResume());
  assert.equal((await web(reopened.port, resourceMetadata)).status, 200);
  assert.equal((await web(reopened.port, '/mcp', { method: 'POST' })).status, 401);
  const after = await web(reopened.port, '/mcp', rpc);
  assert.equal(after.status, 200);
  assert.deepEqual(JSON.parse(after.body).result.content, [{ type: 'text', text: 'synthetic fixture' }]);
  assert.deepEqual(await readFile(db), pairBytes, 'resume did not arm or rewrite the stored pair');
});

test('long-lived refresh survives access expiry and restart; handshake log records credential-free rejection reasons', async t => {
  let now = Date.now();
  t.mock.method(Date, 'now', () => now);
  const { candidate, db, restart } = await createFixture(t);
  const diagnostic = join(dirname(db), 'handshake-status.ndjson');
  const reasons = async () => (await readFile(diagnostic, 'utf8')).trim().split('\n')
    .map(line => JSON.parse(line)).filter(entry => entry.accepted === false);
  await candidate.proveZrok(async () => true);
  const client = await candidate.begin();
  const verifier = 'X'.repeat(43);
  const redirect = 'https://oauth-redirect.googleusercontent.com/r/comgu-fixture';
  const fields = {
    response_type: 'code', client_id: client.clientId, redirect_uri: redirect,
    code_challenge: createHash('sha256').update(verifier).digest('base64url'),
    code_challenge_method: 'S256', state: 'synthetic-state', resource
  };
  const form = await web(candidate.port, '/authorize?' + new URLSearchParams(fields));
  const confirmation = /name="confirmation" value="([^"]+)"/.exec(form.body)?.[1];
  assert.ok(confirmation);
  const consent = await web(candidate.port, '/authorize', { method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded', Origin: issuer },
    body: new URLSearchParams({ ...fields, confirmation, pin: client.pin }).toString() });
  const callback = new URL(/id="continue" href="([^"]+)"/.exec(consent.body)[1].replaceAll('&amp;', '&'));
  const basic = Buffer.from(client.clientId + ':' + client.clientSecret).toString('base64');
  const exchange = await web(candidate.port, '/token', { method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded', Authorization: 'Basic ' + basic },
    body: new URLSearchParams({ grant_type: 'authorization_code', code: callback.searchParams.get('code'),
      redirect_uri: redirect, code_verifier: verifier, resource }).toString() });
  assert.equal(exchange.status, 200);
  const issued = JSON.parse(exchange.body);
  assert.equal(issued.expires_in, 3600);
  assert.ok(issued.refresh_token);
  const stored = JSON.parse(await readFile(db, 'utf8'));
  assert.equal(stored.tokens.accessUntil, now + 3600000);
  assert.equal(stored.tokens.refreshUntil, now + 365 * 86400000);
  const post = body => web(candidate.port, '/token', { method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded' }, body: new URLSearchParams(body).toString() });
  // Failures must be diagnosable from the local log without leaking credentials.
  assert.equal((await post({ grant_type: 'refresh_token', client_id: client.clientId,
    refresh_token: issued.refresh_token, resource })).status, 400);
  assert.equal((await post({ grant_type: 'refresh_token', client_id: client.clientId,
    client_secret: client.clientSecret, refresh_token: issued.access_token, resource })).status, 400);
  assert.equal((await post({ grant_type: 'refresh_token', client_id: 'n'.repeat(43),
    client_secret: client.clientSecret, refresh_token: issued.refresh_token, resource })).status, 400);
  const logged = await reasons();
  assert.deepEqual(logged.slice(-3).map(item => item.reason),
    ['missingClientSecret', 'refreshInvalid', 'clientMismatch']);
  assert.ok(logged.slice(-3).every(item => !JSON.stringify(item).includes(client.clientSecret) &&
    !JSON.stringify(item).includes(issued.refresh_token)));
  // Access expiry and repeated renewals never invalidate the original refresh token.
  now += 3600001;
  assert.equal((await post({ grant_type: 'refresh_token', client_id: client.clientId,
    client_secret: client.clientSecret, refresh_token: issued.refresh_token, resource })).status, 200);
  const renewed = await post({ grant_type: 'refresh_token', client_id: client.clientId,
    client_secret: client.clientSecret, refresh_token: issued.refresh_token, resource });
  assert.equal(renewed.status, 200);
  const fresh = JSON.parse(renewed.body);
  assert.equal(fresh.refresh_token, undefined);
  assert.notEqual(fresh.access_token, issued.access_token);
  const pairBytes = await readFile(db);
  const reopened = await restart();
  await reopened.proveZrok(() => reopened.canResume());
  assert.equal(await reopened.canResume(), true);
  assert.deepEqual(await readFile(db), pairBytes, 'renewals and restart do not re-arm or rotate the refresh token');
  const rpc = { method: 'POST', headers: { 'Content-Type': 'application/json',
    Authorization: 'Bearer ' + fresh.access_token },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call',
      params: { name: 'read_fixture', arguments: {} } }) };
  assert.equal((await web(reopened.port, '/mcp', rpc)).status, 200);
  now += 365 * 86400000;
  const expiredRefresh = await web(reopened.port, '/token', { method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
    body: new URLSearchParams({ grant_type: 'refresh_token', client_id: client.clientId,
      client_secret: client.clientSecret, refresh_token: issued.refresh_token, resource }).toString() });
  assert.equal(expiredRefresh.status, 400);
  assert.equal((await reasons()).at(-1).reason, 'refreshExpired');
});

