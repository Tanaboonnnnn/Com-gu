import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { createJobRegistry } from './job-registry.mjs';

const scope = { principal: 'gemini:paired-A', grantId: 'grant-epoch-2' };
const startArgs = { requestId: 'request-001', spec: { task: 'test' } };
async function until(f) {
  for (let n=0;n<200;n++) { const v=await f(); if (v) return v; await sleep(5); }
  assert.fail('condition timed out');
}
function fixture(t, extra={}) {
  const dir=mkdtempSync(join(tmpdir(),'comgu-job-'));
  const file=join(dir,'jobs.sqlite');
  let allow=true, calls=0, done, control;
  const args={file,closeWaitMs:35,authorize:async()=>allow,run:async(payload)=>{
    calls++; control=payload;
    return await new Promise(resolve=>{done=resolve;});
  }, ...extra};
  const db=createJobRegistry(args);
  t.after(async()=>{await db.close();rmSync(dir,{recursive:true,force:true});});
  return {db,file,args,setAllow(v){allow=v;},calls:()=>calls,done:r=>done(r),control:()=>control};
}
test('concurrent duplicate starts return one launch, output is read with replayable cursor, actual exit decides result',async t=>{
  const f=fixture(t,{redact:s=>s.replaceAll('verysecret','[redacted]')});
  const [a,b]=await Promise.all([f.db.start(scope,startArgs),f.db.start(scope,startArgs)]);
  assert.equal(a.job_id,b.job_id);
  await until(()=>f.calls()===1);
  f.control().onOutput('verysecret output');
  const log=await f.db.logs(scope,a.job_id,0);
  assert.deepEqual(log.entries,['[redacted] output']);
  assert.deepEqual((await f.db.logs(scope,a.job_id,0)).entries,log.entries);
  assert.deepEqual((await f.db.logs(scope,a.job_id,log.next_cursor)).entries,[]);
  assert.equal((await f.db.status(scope,a.job_id)).exit_code,null);
  await assert.rejects(f.db.start(scope,{...startArgs,spec:{task:'build'}}),/CONFLICT/);
  f.done({exitCode:9});
  await until(async()=>(await f.db.status(scope,a.job_id)).state==='failed');
  assert.equal((await f.db.status(scope,a.job_id)).exit_code,9);
  assert.equal(f.calls(),1);
});
test('scope and current grant required even for a known id, retry and cancellation',async t=>{
  const f=fixture(t);
  const a=await f.db.start(scope,startArgs);
  await until(()=>f.calls()===1);
  for(const bad of [{...scope,grantId:'other'},{...scope,principal:'openai'}]) {
    for(const op of ['status','logs','cancel']) await assert.rejects(f.db[op](bad,a.job_id),/NOT_FOUND/);
  }
  f.setAllow(false);
  for(const op of ['status','logs','cancel']) await assert.rejects(f.db[op](scope,a.job_id),/DENIED/);
  await assert.rejects(f.db.start(scope,startArgs),/DENIED/);
  f.setAllow(true);
  const c=await f.db.cancel(scope,a.job_id);assert.equal(c.state,'cancelling');
  assert.equal(f.control().signal.aborted,true);
  f.done({exitCode:130,cancelled:true});
  await until(async()=>(await f.db.status(scope,a.job_id)).state==='cancelled');
});
test('restart never replays; only bounded metadata persists; private state refusal for concurrent owner',async t=>{
  const f=fixture(t);
  const job=await f.db.start(scope,{requestId:'secret-request-id',spec:{task:'secret-command-contents'}});
  await until(()=>f.calls()===1);
  assert.throws(()=>createJobRegistry(f.args),/BUSY/);
  f.control().onOutput('private-log-999');
  await f.db.close();
  assert.equal(f.control().signal.aborted,true);
  assert.ok(!readFileSync(f.file).includes('secret-command-contents'));
  assert.ok(!readFileSync(f.file).includes('private-log-999'));
  assert.ok(!readFileSync(f.file).includes('secret-request-id'));
  const fresh=createJobRegistry(f.args);try{
    const previous=await fresh.start(scope,{requestId:'secret-request-id',spec:{task:'secret-command-contents'}});
    assert.equal(previous.job_id,job.job_id);assert.equal(previous.state,'interrupted');assert.equal(previous.exit_code,null);
    assert.equal((await fresh.logs(scope,job.job_id)).logs_lost,true);
    assert.equal(f.calls(),1);
  } finally {await fresh.close();}
});
test('bounded output tail, stale cursor marked truncated; default raw logs withheld and no unknown success',async t=>{
  const f=fixture(t);
  const a=await f.db.start(scope,startArgs);
  await until(()=>f.calls()===1);
  for(let i=0;i<400;i++) f.control().onOutput('sensitive output '+i);
  const result=await f.db.logs(scope,a.job_id,0);
  assert.ok(result.truncated);assert.ok(result.entries.length<=128);
  assert.ok(!JSON.stringify(result).includes('sensitive output'));
  await assert.rejects(f.db.logs(scope,a.job_id,-1));
  f.done({});
  await until(async()=>(await f.db.status(scope,a.job_id)).state==='interrupted');
  assert.equal((await f.db.status(scope,a.job_id)).exit_code,null);
});
test('bounded live work; reject invalid scope, request key, result cursor; failed work never relaunches',async t=>{
  const f=fixture(t,{maxActive:1,run:async({spec})=>{if(spec.fail)throw Error('secret-runtime-error');return new Promise(()=>{});}});
  await assert.rejects(f.db.start({...scope,grantId:''},startArgs));
  await assert.rejects(f.db.start(scope,{...startArgs,requestId:''}));
  const badArgs={requestId:'request-fail',spec:{fail:true}};
  const fail=await f.db.start(scope,badArgs);
  await until(async()=>(await f.db.status(scope,fail.job_id)).state==='interrupted');
  assert.deepEqual((await f.db.start(scope,badArgs)).job_id,fail.job_id);
  await f.db.start(scope,startArgs);
  await assert.rejects(f.db.start(scope,{...startArgs,requestId:'request-two'}),/BUSY/);
});
for(const stage of ['running','awaiting_approval']) test('real process death during '+stage+': new worker reports interrupted without replay',async t=>{
  const {spawn}=await import('node:child_process'),{once}=await import('node:events');
  const dir=mkdtempSync(join(tmpdir(),'comgu-job-crash-'));
  t.after(()=>rmSync(dir,{recursive:true,force:true}));
  const file=join(dir,'receipts.sqlite');
  const script=`
    import {createJobRegistry} from ${JSON.stringify(new URL('./job-registry.mjs',import.meta.url).href)};
    const hold=async({jobId})=>{process.send({id:jobId});return new Promise(()=>{});};
    const r=createJobRegistry({file:process.argv[1],authorize:()=>true,
      ...(process.argv[2]==='awaiting_approval'?{approve:hold}:{}),run:hold});
    setInterval(()=>{},500);
    await r.start(${JSON.stringify(scope)},${JSON.stringify(startArgs)});
  `;
  const child=spawn(process.execPath,['--input-type=module','-e',script,file,stage],{stdio:['ignore','ignore','pipe','ipc']});
  t.after(()=>{if(child.exitCode===null&&child.signalCode===null)child.kill('SIGKILL');});
  const [msg]=await once(child,'message',{signal:AbortSignal.timeout(5000)});
  const exited=once(child,'exit');child.kill('SIGKILL');await exited;
  let launched=false,prompted=false;const recovered=createJobRegistry({file,authorize:()=>true,approve:()=>{prompted=true;return true;},run:async()=>{launched=true;return {exitCode:0};}});
  try{
    const old=await recovered.start(scope,startArgs);assert.equal(old.job_id,msg.id);
    assert.equal(old.state,'interrupted');assert.equal(old.exit_code,null);
    assert.equal(launched,false);assert.equal(prompted,false);
  }finally{recovered.close();}
});
test('revoked runtime grant requests cancellation without another client call',async t=>{
  const f=fixture(t);
  const a=await f.db.start(scope,startArgs);await until(()=>f.calls()===1);
  f.setAllow(false);
  await new Promise((resolve,reject)=>{
    const timeout=setTimeout(()=>reject(Error('revoked grant did not stop job')),2500);
    f.control().signal.addEventListener('abort',()=>{clearTimeout(timeout);resolve();},{once:true});
  });
  f.done({cancelled:true,exitCode:130});f.setAllow(true);
  await until(async()=>(await f.db.status(scope,a.job_id)).state==='cancelled');
});
test('deadline requests cooperative stop and does not free slot or pretend job is done before confirmation',async t=>{
  const f=fixture(t,{maxActive:1,maxRuntimeMs:25});
  const a=await f.db.start(scope,startArgs);await until(()=>f.control()?.signal.aborted);
  assert.equal((await f.db.status(scope,a.job_id)).state,'cancelling');
  await assert.rejects(f.db.start(scope,{...startArgs,requestId:'request-002'}),/BUSY/);
  // Normal exit won a race against stop; do not falsely report cancellation.
  f.done({exitCode:0});await until(async()=>(await f.db.status(scope,a.job_id)).state==='succeeded');
});
test('missing positive authorization verdict denies dispatch',async t=>{
  for(const verdict of [undefined,null,false,0,{},'yes']){
    const f=fixture(t,{authorize:()=>verdict});
    await assert.rejects(f.db.start(scope,startArgs),/DENIED/);
    assert.equal(f.calls(),0);
  }
});
test('awaiting human approval is not running; denied receipt is blocked and a retry never reopens prompt',async t=>{
  let answer,prompts=0;
  const f=fixture(t,{approve:async({scope:s,spec,jobId,signal})=>{
    assert.deepEqual(s,scope);assert.deepEqual(spec,startArgs.spec);assert.ok(jobId);assert.equal(signal.aborted,false);
    prompts++;return new Promise(resolve=>{answer=resolve;});
  }});
  const a=await f.db.start(scope,startArgs);
  await until(()=>prompts===1);
  assert.deepEqual((await f.db.status(scope,a.job_id)).state,'awaiting_approval');
  assert.equal((await f.db.status(scope,a.job_id)).retained_until,null);
  assert.equal((await f.db.start(scope,startArgs)).job_id,a.job_id);
  answer(false);await until(async()=>(await f.db.status(scope,a.job_id)).state==='blocked');
  assert.equal((await f.db.start(scope,startArgs)).state,'blocked');
  assert.equal(prompts,1);assert.equal(f.calls(),0);
});
test('cancelling during a dialog cannot launch even if the prompt later returns yes or ignores abort',async t=>{
  let answer,dialog;
  const f=fixture(t,{maxActive:1,approve:({signal})=>{dialog=signal;return new Promise(r=>{answer=r;});}});
  const a=await f.db.start(scope,startArgs);await until(()=>dialog);
  const lateAnswer=answer;
  await f.db.cancel(scope,a.job_id);await until(async()=>(await f.db.status(scope,a.job_id)).state==='cancelled');
  assert.ok(dialog.aborted);assert.equal(f.calls(),0);
  await f.db.start(scope,{...startArgs,requestId:'request-different'});lateAnswer(true);
  await sleep(10);assert.equal(f.calls(),0);assert.equal((await f.db.status(scope,a.job_id)).state,'cancelled');
});
test('positive prompt alone is not enough: revalidate grant before launch; approve callback failures and nonbooleans block',async t=>{
  for(const outcome of ['revoked','error',undefined,{},1]){
    let active=true,prompts=0;
    const f=fixture(t,{authorize:(_s,op)=>op!=='run'||active,approve:()=>{
      prompts++;if(outcome==='revoked'){active=false;return true;} if(outcome==='error')throw Error('local dialog failed');
      return outcome;
    }});
    const job=await f.db.start(scope,startArgs);await until(async()=>(await f.db.status(scope,job.job_id)).state==='blocked');
    assert.equal(prompts,1);assert.equal(f.calls(),0);
  }
});
test('approved job transitions to running only once and same request reuses receipt',async t=>{
  const f=fixture(t,{approve:async()=>true});
  const job=await f.db.start(scope,startArgs);await until(()=>f.calls()===1);
  assert.equal((await f.db.status(scope,job.job_id)).state,'running');
  assert.equal((await f.db.start(scope,startArgs)).job_id,job.job_id);f.done({exitCode:0});
  await until(async()=>(await f.db.status(scope,job.job_id)).state==='succeeded');
});
test('a racing pre-dispatch denial cannot relabel an already confirmed no-launch cancellation',async t=>{
  let verdict;
  const f=fixture(t,{authorize:(_s,op)=>op==='run'?new Promise(r=>{verdict=r;}):true,approve:()=>true});
  const j=await f.db.start(scope,startArgs);await until(()=>verdict);
  assert.equal((await f.db.cancel(scope,j.job_id)).state,'cancelled');
  verdict(false);await sleep(10);
  assert.equal((await f.db.status(scope,j.job_id)).state,'cancelled');assert.equal(f.calls(),0);
});
test('owner Stop waits for native settlement, and records a confirmed cancelled result only from the runner',async t=>{
  const f=fixture(t,{closeWaitMs:1000});
  const j=await f.db.start(scope,startArgs);await until(()=>f.calls()===1);
  let stopped=false;const stop=Promise.resolve(f.db.close()).then(()=>{stopped=true;});
  await sleep(15);assert.equal(f.control().signal.aborted,true);assert.equal(stopped,false);
  f.done({exitCode:130,cancelled:true});await stop;
  const next=createJobRegistry(f.args);try{
    assert.equal((await next.status(scope,j.job_id)).state,'cancelled');assert.equal((await next.status(scope,j.job_id)).exit_code,130);
  }finally{await next.close();}
});
test('owner Stop is bounded when native termination is unconfirmed; no replay or false cancellation',async t=>{
  const f=fixture(t,{closeWaitMs:30});const j=await f.db.start(scope,startArgs);await until(()=>f.calls()===1);
  const before=Date.now();await f.db.close();assert.ok(Date.now()-before>=20);assert.ok(Date.now()-before<2000);
  const next=createJobRegistry(f.args);try{
    const recovered=await next.start(scope,startArgs);assert.equal(recovered.job_id,j.job_id);assert.equal(recovered.state,'interrupted');
    f.done({exitCode:0});await sleep(10);assert.equal((await next.status(scope,j.job_id)).state,'interrupted');
  }finally{await next.close();}
});
