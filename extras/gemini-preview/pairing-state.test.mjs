import assert from 'node:assert/strict';
import { createHash, randomBytes } from 'node:crypto';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { createPairing } from './pairing.mjs';

// Use only an ephemeral local profile and synthetic client. Corrupt copies of
// its stored state must not grant authority or be silently rewritten.
async function fixture(t) {
  const dir = await mkdtemp(join(tmpdir(), 'comgu-oauth-state-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const db = join(dir, 'pairing.json');
  const issuer = 'https://demo.example.test';
  const redirect = 'https://client.example.test/callback';
  const pairing = await createPairing({ db, issuer, redirect, pinStyle: 'grouped' });
  const { client, pin, secret } = await pairing.arm({ manual: true });
  const verifier = randomBytes(32).toString('base64url');
  const request = {
    client, redirect, method: 'S256', state: 'local-fixture', resource: issuer + '/mcp',
    challenge: createHash('sha256').update(verifier).digest('base64url')
  };
  const snapshot = async () => JSON.parse(await readFile(db, 'utf8'));
  async function check(state, action) {
    const data = JSON.stringify(state);
    await writeFile(db, data);
    await action();
    assert.ok((await readFile(db, 'utf8')) === data, 'rejection must preserve the original profile');
  }
  return { pairing, request, pin, secret, verifier, snapshot, check };
}

test('an incomplete pairing window is not active or approvable', async t => {
  const { pairing, request, pin, snapshot, check } = await fixture(t);
  const state = await snapshot();
  for (const invalid of [{ until: undefined }, { until: String(state.pair.until) }, { tries: undefined }, { tries: -1 }]) {
    await check({ ...state, pair: { ...state.pair, ...invalid } }, async () => {
      assert.equal((await pairing.inspectAuthorization(request)).windowActive, false);
      await assert.rejects(pairing.authorize(request, pin));
    });
  }
});

test('an incomplete authorization lifetime cannot be exchanged or automatically replaced', async t => {
  const { pairing, request, pin, secret, verifier, snapshot, check } = await fixture(t);
  const code = await pairing.authorize(request, pin);
  const state = await snapshot();
  for (const until of [undefined, String(state.code.until)]) {
    await check({ ...state, code: { ...state.code, until } }, async () => {
      await assert.rejects(pairing.exchange({ ...request, code, verifier, secret }));
      await assert.rejects(pairing.arm({ manual: true }));
    });
  }
});

test('only complete token state resumes; expired access still permits a valid refresh', async t => {
  const { pairing, request, pin, secret, verifier, snapshot, check } = await fixture(t);
  const code = await pairing.authorize(request, pin);
  const issued = await pairing.exchange({ ...request, code, secret, verifier });
  const state = await snapshot();
  const refresh = () => pairing.refresh({ client: request.client, secret, token: issued.refresh_token });
  for (const invalid of [
    { client: { ...state.client, secret: undefined } },
    { tokens: { ...state.tokens, accessUntil: undefined } },
    { tokens: { ...state.tokens, refreshUntil: undefined } },
    { tokens: { ...state.tokens, accessUntil: String(state.tokens.accessUntil) } },
    { tokens: { ...state.tokens, refreshUntil: String(state.tokens.refreshUntil) } },
    { paired: false }
  ]) {
    await check({ ...state, ...invalid }, async () => {
      assert.equal(await pairing.canResume(), false);
      assert.equal(await pairing.verify(issued.access_token), false);
      await assert.rejects(refresh());
      await assert.rejects(pairing.arm({ manual: true }));
    });
  }
  state.tokens.accessUntil = Date.now() - 1;
  await check(state, async () => {
    assert.equal(await pairing.verify(issued.access_token), false);
    assert.equal(await pairing.canResume(), true);
  });
  const renewed = await refresh();
  assert.equal(await pairing.verify(renewed.access_token), true);
});
