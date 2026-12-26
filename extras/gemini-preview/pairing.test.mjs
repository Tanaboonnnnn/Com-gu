import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash,randomBytes } from 'node:crypto';
import {mkdtemp,readFile,rm,writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
test('single-client pairing, exact callback, PKCE, one-use code, durable tokens with stable refresh, restart and revocation',async(t)=>{
 const {createPairing}=await import('./pairing.mjs');
 const dir=await mkdtemp(join(tmpdir(),'comgu-oauth-test-'));
 t.after(()=>rm(dir,{recursive:true,force:true}));
 const opt={db:join(dir,'state.json'),issuer:'https://bridge.example.test',redirect:'https://gemini.example.test/oauth/callback'};
 const g=await createPairing(opt);
 const d=await g.arm();
 await assert.rejects(g.register({...d,redirect:'https://wrong.example.test/oauth/callback'}));
 const c=await g.register({redirect:opt.redirect,authMethod:'client_secret_post'});
 const verifier=randomBytes(32).toString('base64url');
 const challenge=createHash('sha256').update(verifier).digest('base64url');
 const req={client:c.client,redirect:opt.redirect,challenge,method:'S256',state:'test-state',resource:opt.issuer+'/mcp'};
 await assert.rejects(g.authorize({...req,redirect:opt.redirect+'/extra'},d.pin));
 await assert.rejects(g.authorize(req,'invalid'));
 const code=await g.authorize(req,d.pin);
 await assert.rejects(g.register({redirect:opt.redirect,authMethod:'client_secret_post'}));
 await assert.rejects(g.exchange({...req,secret:c.secret,code,verifier:'x'.repeat(43)}));
 const tok=await g.exchange({...req,secret:c.secret,code,verifier});
 await assert.rejects(g.exchange({...req,secret:c.secret,code,verifier}));
 assert.equal(await g.verify(tok.access_token),true);
 assert.equal(await g.verify(tok.refresh_token),false);
 const pairedPrincipal=await g.principal(tok.access_token);
 assert.match(pairedPrincipal,/^[A-Za-z0-9_-]{43}$/);
 assert.equal(await g.principal(tok.refresh_token),null);
 const next=await createPairing(opt);
 assert.equal(await next.verify(tok.access_token),true);
 // Access rotates on every refresh; refresh stays stable so a lost response or
 // a client replaying a cached refresh token never forces a full re-pair.
 const rotated=await next.refresh({client:c.client,secret:c.secret,token:tok.refresh_token});
 assert.equal(rotated.refresh_token,undefined);
 assert.equal(await next.verify(rotated.access_token),true);
 const again=await next.refresh({client:c.client,secret:c.secret,token:tok.refresh_token});
 assert.equal(await next.verify(again.access_token),true);
 assert.notEqual(again.access_token,rotated.access_token);
 await assert.rejects(next.refresh({client:c.client,secret:c.secret,token:tok.access_token}),{reason:'refreshInvalid'});
 assert.equal(await next.principal(tok.access_token),null);
 assert.equal(await next.principal(again.access_token),pairedPrincipal);
 assert.equal(await next.isCurrentPrincipal(pairedPrincipal),true);
 const restarted=await createPairing(opt);
 assert.equal(await restarted.verify(again.access_token),true);
 assert.equal((await restarted.refresh({client:c.client,secret:c.secret,token:tok.refresh_token})).expires_in,3600);
 await next.revoke();
 assert.equal(await next.verify(rotated.access_token),false);
 assert.equal(await next.isCurrentPrincipal(pairedPrincipal),false);
});
test('manual client uses its own secret, validates callback and keeps PIN separate',async(t)=>{
 const {createPairing}=await import('./pairing.mjs');
 const dir=await mkdtemp(join(tmpdir(),'comgu-manual-test-'));
 t.after(()=>rm(dir,{recursive:true,force:true}));
 const issuer='https://bridge.example.test',redirect='https://oauth-redirect.googleusercontent.com/r/test-app';
 const g=await createPairing({db:join(dir,'state.json'),issuer,acceptRedirect:x=>x===redirect});
 const {pin,client,secret}=await g.arm({manual:true});
 assert.notEqual(pin,secret);assert.notEqual(client,secret);
 await assert.rejects(g.register({redirect,authMethod:'none'}));
 const verifier=randomBytes(32).toString('base64url');
 const challenge=createHash('sha256').update(verifier).digest('base64url');
 const auth={client,redirect,challenge,method:'S256',state:'state',resource:issuer+'/mcp'};
 await assert.rejects(g.authorize({...auth,redirect:'https://untrusted.test/cb'},pin));
 await assert.rejects(g.authorize(auth,secret));
 const code=await g.authorize(auth,pin);
 await assert.rejects(g.exchange({...auth,code,verifier,secret:pin,authMethod:'client_secret_basic'}));
 const t1=await g.exchange({...auth,code,verifier,secret,authMethod:'client_secret_basic'});
 assert.equal(await g.verify(t1.access_token),true);
 const t2=await g.refresh({client,secret,token:t1.refresh_token,authMethod:'client_secret_post'});
 assert.equal(await g.verify(t2.access_token),true);
});

for (const phase of ['pending exchange', 'expired refresh']) {
  test('local manual setup can recover after ' + phase + ' without replacing a live pairing', async t => {
    const { createPairing } = await import('./pairing.mjs');
    const dir = await mkdtemp(join(tmpdir(), 'comgu-pairing-clock-'));
    t.after(() => rm(dir, {recursive:true,force:true}));
    let now = Date.now();
    t.mock.method(Date, 'now', () => now);
    const settings = {
      db: join(dir, 'pairing.json'), issuer: 'https://bridge.example.test',
      redirect: 'https://client.example.test/callback', pinStyle: 'grouped'
    };
    const initial = await createPairing(settings);
    const first = await initial.arm({manual:true});
    const verifier = randomBytes(32).toString('base64url');
    const request = {
      client: first.client, redirect: settings.redirect, state: 'test', method: 'S256',
      challenge: createHash('sha256').update(verifier).digest('base64url'),
      resource: settings.issuer + '/mcp'
    };
    const code = await initial.authorize(request, first.pin);
    const exchange = { ...request, code, verifier, secret: first.secret };
    const issued = phase === 'expired refresh' ? await initial.exchange(exchange) : null;
    const restarted = await createPairing(settings);
    now += issued ? 365 * 86400000 - 1 : 90000 - 1;
    assert.equal(await restarted.canResume(), Boolean(issued));
    await assert.rejects(restarted.arm({manual:true}));
    now++;
    assert.equal(await restarted.canResume(), false);
    await assert.rejects(restarted.arm()); // A server start must not replace credentials.
    const next = await restarted.arm({manual:true});
    assert.ok(next.client !== first.client && next.pin !== first.pin && next.secret !== first.secret);
    await assert.rejects(restarted.exchange(exchange));
    if (issued) {
      await assert.rejects(restarted.refresh({ client: first.client, secret: first.secret, token: issued.refresh_token }));
    }
    const nextRequest = { ...request, client: next.client };
    const freshCode = await restarted.authorize(nextRequest, next.pin);
    const fresh = await restarted.exchange({ ...nextRequest, code: freshCode, verifier, secret: next.secret });
    assert.equal(await restarted.verify(fresh.access_token), true);
  });
}

test('incomplete persisted expiry is not permission to overwrite a client', async t => {
  const { createPairing } = await import('./pairing.mjs');
  const dir = await mkdtemp(join(tmpdir(), 'comgu-pairing-malformed-'));
  t.after(() => rm(dir, {recursive:true,force:true}));
  const db = join(dir, 'pairing.json');
  const issuer = 'https://bridge.example.test', redirect = 'https://client.example.test/callback';
  const pairing = await createPairing({db, issuer, redirect});
  const state = JSON.stringify({
    version: 1, issuer, redirect, paired: true,
    client: { id: 'c'.repeat(43), secret: 's'.repeat(43) },
    tokens: { access: 'a'.repeat(43), refresh: 'b'.repeat(43), accessUntil: 1 }
  });
  await writeFile(db, state);
  await assert.rejects(pairing.arm({manual:true}));
  assert.ok((await readFile(db,'utf8')) === state);
});

test('a five-minute desktop code expires on the boundary; retry consumes only the new code once', async t => {
  const { createPairing } = await import('./pairing.mjs');
  const dir = await mkdtemp(join(tmpdir(), 'comgu-desktop-expiry-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  let now = Date.now();
  t.mock.method(Date, 'now', () => now);
  const issuer = 'https://desktop.example.test', redirect = 'https://client.example.test/callback';
  const options = { db: join(dir, 'pairing.json'), issuer, redirect, pinStyle: 'grouped' };
  const pairing = await createPairing(options);
  const first = await pairing.arm({ manual: true });
  const fields = {
    client: first.client, redirect, state: 'desktop-qa', resource: issuer + '/mcp',
    method: 'S256', challenge: createHash('sha256').update(randomBytes(32)).digest('base64url')
  };
  now += 299_999;
  assert.equal((await pairing.inspectAuthorization(fields)).windowActive, true);
  now++;
  const restarted = await createPairing(options);
  assert.equal((await restarted.inspectAuthorization(fields)).windowActive, false);
  await assert.rejects(restarted.authorize(fields, first.pin));
  const fresh = await restarted.arm({ manual: true });
  const request = { ...fields, client: fresh.client };
  assert.ok(await restarted.authorize(request, fresh.pin));
  await assert.rejects(restarted.authorize(request, fresh.pin));
});
