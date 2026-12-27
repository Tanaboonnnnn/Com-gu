import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash, randomBytes } from 'node:crypto';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

async function authorize(pairing, issuer, redirect, credentials) {
  const verifier = randomBytes(32).toString('base64url');
  const request = {
    client: credentials.client, redirect, state: 'state-' + credentials.client.slice(0, 6),
    method: 'S256', challenge: createHash('sha256').update(verifier).digest('base64url'),
    resource: issuer + '/mcp'
  };
  const code = await pairing.authorize(request, credentials.pin);
  const tokens = await pairing.exchange({ ...request, code, verifier, secret: credentials.secret });
  return { ...tokens, client: credentials.client, secret: credentials.secret };
}

test('one route pairs up to eight independent Gemini accounts and refuses a ninth', async t => {
  const { createPairing, MAX_ACCOUNTS } = await import('./pairing.mjs');
  const dir = await mkdtemp(join(tmpdir(), 'comgu-accounts-test-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const issuer = 'https://accounts.example.test';
  const redirect = 'https://oauth-redirect.googleusercontent.com/r/test-app';
  const options = { db: join(dir, 'pairing.json'), issuer, acceptRedirect: x => x === redirect, pinStyle: 'grouped' };
  const pairing = await createPairing(options);
  assert.equal(MAX_ACCOUNTS, 8);
  const tokens = [];
  const principals = new Set();
  for (let i = 0; i < MAX_ACCOUNTS; i++) {
    const credentials = i === 0 ? await pairing.arm({ manual: true }) : await pairing.arm({ manual: true, add: true });
    const issued = await authorize(pairing, issuer, redirect, credentials);
    tokens.push(issued);
    const principal = await pairing.principal(issued.access_token);
    assert.match(principal, /^[A-Za-z0-9_-]{43}$/);
    principals.add(principal);
    assert.equal(await pairing.verify(issued.access_token), true);
  }
  assert.equal(principals.size, MAX_ACCOUNTS);
  assert.deepEqual(await pairing.accounts(), { paired: 8, pending: 0, limit: 8 });
  await assert.rejects(pairing.arm({ manual: true, add: true }), { reason: 'pairingLimit' });
  // Every account keeps its own refresh token and principal after a restart.
  const restarted = await createPairing(options);
  for (const issued of tokens) {
    assert.equal(await restarted.verify(issued.access_token), true);
    const renewed = await restarted.refresh({ client: issued.client, secret: issued.secret, token: issued.refresh_token });
    assert.equal(await restarted.verify(renewed.access_token), true);
  }
  // Revoking the route clears every account.
  await restarted.revoke();
  for (const issued of tokens) assert.equal(await restarted.verify(issued.access_token), false);
  assert.deepEqual(await restarted.accounts(), { paired: 0, pending: 0, limit: 8 });
});

test('adding an account never replaces a live pairing and expired windows free their slot', async t => {
  const { createPairing } = await import('./pairing.mjs');
  const dir = await mkdtemp(join(tmpdir(), 'comgu-accounts-window-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  let now = Date.now();
  t.mock.method(Date, 'now', () => now);
  const issuer = 'https://accounts.example.test';
  const options = { db: join(dir, 'pairing.json'), issuer, redirect: 'https://client.example.test/callback', pinStyle: 'grouped' };
  const pairing = await createPairing(options);
  const first = await pairing.arm({ manual: true });
  await assert.rejects(pairing.arm({ manual: true }), { reason: 'pairingActive' });
  await assert.rejects(pairing.arm({ add: true }), { reason: 'manualRequired' });
  for (let i = 1; i < 8; i++) await pairing.arm({ manual: true, add: true });
  assert.deepEqual(await pairing.accounts(), { paired: 0, pending: 8, limit: 8 });
  await assert.rejects(pairing.arm({ manual: true, add: true }), { reason: 'pairingLimit' });
  now += 300_000;
  const fresh = await pairing.arm({ manual: true, add: true });
  assert.ok(fresh.client !== first.client && fresh.pin !== first.pin && fresh.secret !== first.secret);
  assert.deepEqual(await pairing.accounts(), { paired: 0, pending: 1, limit: 8 });
});

test('an existing single-account profile stays readable and gains accounts beside it', async t => {
  const { createPairing } = await import('./pairing.mjs');
  const dir = await mkdtemp(join(tmpdir(), 'comgu-accounts-legacy-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const issuer = 'https://accounts.example.test';
  const redirect = 'https://oauth-redirect.googleusercontent.com/r/test-app';
  const options = { db: join(dir, 'pairing.json'), issuer, acceptRedirect: x => x === redirect, pinStyle: 'grouped' };
  const pairing = await createPairing(options);
  const first = await pairing.arm({ manual: true });
  const issued = await authorize(pairing, issuer, redirect, first);
  const legacy = JSON.parse(await readFile(options.db, 'utf8'));
  assert.equal(legacy.version, 1);
  assert.equal(legacy.accounts, undefined);
  assert.ok(legacy.client && legacy.tokens);
  const restarted = await createPairing(options);
  assert.equal(await restarted.verify(issued.access_token), true);
  const second = await restarted.arm({ manual: true, add: true });
  const secondIssued = await authorize(restarted, issuer, redirect, second);
  const stored = JSON.parse(await readFile(options.db, 'utf8'));
  assert.equal(stored.version, 1);
  assert.equal(stored.client.id, first.client);
  assert.equal(stored.accounts.length, 1);
  assert.equal(stored.accounts[0].client.id, second.client);
  assert.equal(await restarted.verify(issued.access_token), true);
  assert.equal(await restarted.verify(secondIssued.access_token), true);
  assert.notEqual(await restarted.principal(issued.access_token), await restarted.principal(secondIssued.access_token));
  await writeFile(options.db, JSON.stringify({ ...stored, accounts: 'not-an-array' }));
  await assert.rejects(restarted.canResume(), { reason: 'stateMismatch' });
});
