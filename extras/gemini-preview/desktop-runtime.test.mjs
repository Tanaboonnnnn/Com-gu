import assert from 'node:assert/strict';
import { access, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

test('the desktop lifecycle starts isolated OAuth on loopback, arms on demand, and fails closed after stop', async () => {
  const target = new URL('./desktop-runtime.mjs', import.meta.url);
  assert.equal(await access(target).then(()=>true,()=>false), true, 'desktop lifecycle is missing');
  const { startDesktopCandidate } = await import(target);
  const dir = await mkdtemp(join(tmpdir(), 'gemini-desktop-runtime-'));
  try {
    const issuer = 'https://gemini-candidate.example.test';
    const candidate = await startDesktopCandidate({issuer, db: join(dir,'oauth.json'), workspaceLabel:'Only a test', readFixture: async()=> 'demo'});
    try {
      const base = 'http://127.0.0.1:'+candidate.port;
      assert.equal((await fetch(base+'/mcp',{method:'POST',body:'{}'})).status,401);
      const form = await candidate.begin();
      assert.equal(form.workspaceLabel,'Only a test');
      assert.equal(form.mcpUrl,issuer+'/mcp');
      assert.ok(form.pin && form.clientId && form.clientSecret);
    } finally { await candidate.close(); }
    await assert.rejects(candidate.begin(),{message:'GEMINI_CANDIDATE_NOT_READY'});
  } finally { await rm(dir,{recursive:true,force:true}); }
});

test('desktop pairing codes are grouped, accept pasted formatting, and still lock after five wrong attempts',async(t)=>{
 const {createPairing}=await import('./pairing.mjs');
 const dir=await mkdtemp(join(tmpdir(),'gemini-desktop-pin-'));
 t.after(()=>rm(dir,{recursive:true,force:true}));
 const issuer='https://gemini-ui.example.test', redirect='https://oauth-redirect.googleusercontent.com/r/demo';
 const pairing=await createPairing({issuer,db:join(dir,'desktop.json'),redirect,pinStyle:'grouped'});
 const first=await pairing.arm({manual:true});
 assert.match(first.pin,/^[23456789A-HJ-NP-Z]{4}(?:-[23456789A-HJ-NP-Z]{4}){2}$/);
 const request={client:first.client,redirect,challenge:'a'.repeat(43),method:'S256',state:'example',resource:issuer+'/mcp'};
 await assert.rejects(pairing.authorize(request,first.secret));
 const pasted='  '+first.pin.toLowerCase().replaceAll('-',' ')+'\n';
 assert.match(await pairing.authorize(request,pasted),/^[A-Za-z0-9_-]{43}$/);
 await pairing.revoke();
 const second=await pairing.arm({manual:true});
 const wrongRequest={...request,client:second.client};
 for(let i=0;i<5;i++)await assert.rejects(pairing.authorize(wrongRequest,second.secret));
 await assert.rejects(pairing.authorize(wrongRequest,second.pin));
 const legacy=await createPairing({issuer,db:join(dir,'legacy.json'),redirect});
 assert.match((await legacy.arm()).pin,/^[A-Za-z0-9_-]{43}$/);
});

test('an explicitly assigned loopback port is stable and never falls back if occupied', async (t) => {
  const { startDesktopCandidate } = await import('./desktop-runtime.mjs');
  const dir = await mkdtemp(join(tmpdir(), 'gemini-desktop-stable-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const settings = { issuer: 'https://gemini-candidate.example.test', db: join(dir, 'oauth.json'),
    workspaceLabel: 'Only a test', readFixture: async () => 'demo' };
  const initial = await startDesktopCandidate(settings);
  const listeningPort = initial.port;
  try {
    await assert.rejects(async () => {
      const fallback = await startDesktopCandidate({ ...settings, listenPort: listeningPort });
      await fallback.close();
    }, { code: 'EADDRINUSE' });
  } finally {
    await initial.close();
  }
  for (let count = 0; count < 2; count++) {
    const current = await startDesktopCandidate({ ...settings, listenPort: listeningPort });
    try {
      assert.equal(current.port, listeningPort);
      const response = await fetch('http://127.0.0.1:' + current.port + '/mcp', { method: 'POST', body: '{}' });
      assert.equal(response.status, 401);
    } finally {
      await current.close();
    }
  }
});

test('local revoke invalidates the existing pairing even after a restart', async (t) => {
  const { startDesktopCandidate } = await import('./desktop-runtime.mjs');
  const { createPairing } = await import('./pairing.mjs');
  const dir = await mkdtemp(join(tmpdir(), 'gemini-desktop-revoke-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const issuer = 'https://gemini-candidate.example.test', db = join(dir, 'oauth.json');
  const settings = { issuer, db, workspaceLabel: 'Only a test', readFixture: async () => 'demo' };
  const runtime = await startDesktopCandidate(settings);
  try {
    const armed = await runtime.begin();
    const redirect = 'https://oauth-redirect.googleusercontent.com/r/demo';
    const params = { client: armed.clientId, redirect, challenge: 'a'.repeat(43), method: 'S256', state: 'example', resource: issuer + '/mcp' };
    const first = await createPairing({ issuer, db, acceptRedirect: value => value === redirect, pinStyle: 'grouped' });
    assert.match(await first.authorize(params, armed.pin), /^[A-Za-z0-9_-]{43}$/);
    await runtime.revoke();
    const restarted = await createPairing({ issuer, db, acceptRedirect: value => value === redirect, pinStyle: 'grouped' });
    await assert.rejects(restarted.authorize(params, armed.pin));
  } finally {
    await runtime.close();
  }
});

test('reopening Setup after restart reuses a working pairing without arming or returning secrets', async t => {
  const { createHash } = await import('node:crypto');
  const { createPairing } = await import('./pairing.mjs');
  const { startDesktopCandidate } = await import('./desktop-runtime.mjs');
  const dir = await mkdtemp(join(tmpdir(), 'gemini-desktop-reuse-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const issuer = 'https://gemini-candidate.example.test', db = join(dir, 'oauth.json');
  const redirect = 'https://oauth-redirect.googleusercontent.com/r/demo';
  const settings = { issuer, db, workspaceLabel: 'Only a test', workspaceCore: {
    listTools: async () => [{ name: 'read', inputSchema: {} }],
    callTool: async (_name, args) => ({ isError: args.paths[0] === 'missing', content: [{ type: 'text', text: 'demo' }] })
  } };
  const first = await startDesktopCandidate(settings);
  let authorized, armed;
  try {
    armed = await first.begin();
    assert.deepEqual(await first.status(), { paired: false, readSucceeded: false, accounts: { paired: 0, pending: 1, limit: 8 } });
    const pairing = await createPairing({ issuer, db, acceptRedirect: x => x === redirect, pinStyle: 'grouped' });
    const verifier = 'a'.repeat(43);
    const challenge = createHash('sha256').update(verifier).digest('base64url');
    const request = { client: armed.clientId, redirect, challenge, method: 'S256', state: 'demo', resource: issuer+'/mcp' };
    const code = await pairing.authorize(request, armed.pin);
    assert.deepEqual(await first.status(), { paired: false, readSucceeded: false, accounts: { paired: 0, pending: 0, limit: 8 } });
    authorized = await pairing.exchange({ ...request, code, verifier, secret: armed.clientSecret });
    assert.deepEqual(await first.status(), { paired: true, readSucceeded: false, accounts: { paired: 1, pending: 0, limit: 8 } });
    const read = async path => {
      const sent = await fetch('http://127.0.0.1:' + first.port + '/mcp', {
        method: 'POST', headers: { 'content-type': 'application/json', authorization: 'Bearer ' + authorized.access_token },
        body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call',
          params: { name: 'read', arguments: { paths: [path] } } })
      });
      assert.equal(sent.status, 200);
      return (await sent.json()).result;
    };
    assert.equal((await read('missing')).isError, true);
    assert.equal((await read('*.txt')).isError, false);
    assert.deepEqual(await first.status(), { paired: true, readSucceeded: false, accounts: { paired: 1, pending: 0, limit: 8 } });
    assert.equal((await read('fixture.txt')).isError, false);
    assert.deepEqual(await first.status(), { paired: true, readSucceeded: true, accounts: { paired: 1, pending: 0, limit: 8 } });
  } finally {
    await first.close();
  }
  const resumed = await startDesktopCandidate({ ...settings, listenPort: first.port });
  try {
    assert.deepEqual(await resumed.begin(), { mcpUrl: issuer+'/mcp', workspaceLabel:'Only a test', reused:true });
    assert.deepEqual(await resumed.status(), { paired: true, readSucceeded: false, accounts: { paired: 1, pending: 0, limit: 8 } });
    const pairing = await createPairing({ issuer, db, acceptRedirect: x => x === redirect, pinStyle: 'grouped' });
    assert.equal(await pairing.verify(authorized.access_token), true);
    await assert.rejects(pairing.arm({manual:true}));
    const fresh = await pairing.refresh({client:armed.clientId,secret:armed.clientSecret,token:authorized.refresh_token,resource:issuer+'/mcp'});
    assert.ok(await pairing.verify(fresh.access_token));
    await resumed.revoke();
    assert.deepEqual(await resumed.status(), { paired: false, readSucceeded: false, accounts: { paired: 0, pending: 0, limit: 8 } });
    assert.equal(await pairing.verify(fresh.access_token), false);
    assert.ok((await resumed.begin()).pin);
  } finally {
    await resumed.close();
  }
});
