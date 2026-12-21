// Owner-side job receipts. NOT an MCP dispatcher or a process launcher.
// The trusted bridge derives scope from the current pair + grant issuance and
// supplies an already confined runner. Losing a receipt must never spawn a retry.
import { createHash, randomUUID } from 'node:crypto';
import { closeSync, constants, fstatSync, openSync } from 'node:fs';
import path from 'node:path';

const fail = code => { throw new Error('JOB_' + code); };
const hash = parts => createHash('sha256').update(JSON.stringify(parts)).digest('hex');
const day = 86_400_000;
const active = new Set(['queued','awaiting_approval','running','cancelling']);
const LIMITS = Object.freeze({ entries:128, entryBytes:2048, logBytes:65536, warmJobs:32,
  specBytes:32768, maxAge:7*day, receipts:1024, maxActive:8, maxRuntime:2*3600000 });
const textId = value => typeof value === 'string' && value.length > 0 && value.length <= 512 && !/[\x00-\x1f\x7f]/.test(value);
const uuid = id => typeof id === 'string' && /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(id);
function scopeOf(s) {
  if (!s || !textId(s.principal) || !textId(s.grantId)) fail('DENIED');
  return Object.freeze({principal:s.principal,grantId:s.grantId});
}
function canonicalSpec(spec) {
  // Input must be an ordinary JSON object, also bounded before canonicalizing.
  if (!spec || typeof spec !== 'object' || Array.isArray(spec)) fail('BAD_SPEC');
  let seen=0, bytes=0;
  const count = s => { bytes += Buffer.byteLength(s); if(bytes > LIMITS.specBytes) fail('BAD_SPEC'); };
  const copy=(v, depth)=>{
    if (depth > 12 || ++seen > 2048) fail('BAD_SPEC');
    if (typeof v === 'string') {count(v); return v;}
    if (v===null || typeof v==='boolean' || (typeof v==='number' && Number.isFinite(v))) return v;
    if (Array.isArray(v)) { if(v.length > 2048) fail('BAD_SPEC'); return Object.freeze(v.map(x=>copy(x,depth+1))); }
    if (!v || typeof v !== 'object' || ![null,Object.prototype].includes(Object.getPrototypeOf(v))) fail('BAD_SPEC');
    const entries=Object.keys(v); if(entries.length>2048) fail('BAD_SPEC');
    return Object.freeze(Object.fromEntries(entries.sort().map(key=>{
      if (['__proto__','prototype','constructor'].includes(key)) fail('BAD_SPEC');
      count(key); return [key,copy(v[key],depth+1)];
    })));
  };
  return copy(spec,0);
}

function openJournal(file) {
  if (typeof file !== 'string' || !path.isAbsolute(file)) fail('INVALID_STORAGE');
  // Must be in the runtime-owned private profile (NOT the authorized workspace).
  const fd=openSync(file,constants.O_RDWR|constants.O_CREAT|(constants.O_NOFOLLOW||0),0o600);
  try {
    const st=fstatSync(fd);
    if(!st.isFile() || st.nlink !== 1 || (process.platform!=='win32' && (st.mode&0o077)!==0)) fail('INVALID_STORAGE');
  } finally { closeSync(fd); }
  // Lazy import: file-only legacy clients do not need a SQLite runtime.
  const DatabaseSync=process.getBuiltinModule?.('node:sqlite')?.DatabaseSync;
  if(typeof DatabaseSync!=='function') fail('STORAGE_UNAVAILABLE');
  const db=new DatabaseSync(file);
  try {
    // An exclusive OS-backed SQLite lock survives commits and is released by
    // process death, including on Windows. No PID guessing or stale lock removal.
    db.exec(`PRAGMA locking_mode=EXCLUSIVE; PRAGMA busy_timeout=0;
      PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; PRAGMA trusted_schema=OFF;
      BEGIN EXCLUSIVE;
      CREATE TABLE IF NOT EXISTS receipts(
        id TEXT PRIMARY KEY, owner TEXT NOT NULL, req TEXT NOT NULL, fingerprint TEXT NOT NULL,
        state TEXT NOT NULL, code INTEGER, created INTEGER NOT NULL, updated INTEGER NOT NULL,
        UNIQUE(owner,req));
      UPDATE receipts SET state='interrupted',code=NULL,updated=unixepoch()*1000
        WHERE state IN ('queued','awaiting_approval','running','cancelling');
      COMMIT;`);
    return db;
  } catch(e) {
    db.close();
    if (e?.errcode===5 || e?.errcode===6) fail('BUSY');
    fail('INVALID_STORAGE');
  }
}

export function createJobRegistry({file,authorize,approve,run,redact,maxActive=4,maxRuntimeMs=30*60000,closeWaitMs=7500}={}) {
  if(typeof authorize!=='function' || typeof run!=='function' || (approve!==undefined&&typeof approve!=='function') || (redact!==undefined&&typeof redact!=='function')) fail('CONFIG');
  if(!Number.isInteger(maxActive)||maxActive<1||maxActive>LIMITS.maxActive ||
    !Number.isInteger(maxRuntimeMs)||maxRuntimeMs<1||maxRuntimeMs>LIMITS.maxRuntime) fail('CONFIG');
  if(!Number.isInteger(closeWaitMs)||closeWaitMs<1||closeWaitMs>15000)fail('CONFIG');
  const db=openJournal(file);
  const live=new Map(), logs=new Map();
  let closed=false, sealed=false, unhealthy=false, shutdown;
  const open=()=>{if(closed || unhealthy) fail('UNAVAILABLE');};
  const q={
    lookup:db.prepare('SELECT * FROM receipts WHERE owner=? AND req=?'),
    get:db.prepare('SELECT * FROM receipts WHERE owner=? AND id=?'),
    update:db.prepare('UPDATE receipts SET state=?,code=?,updated=? WHERE id=?'),
    add:db.prepare("INSERT INTO receipts VALUES(?,?,?,?, 'queued',NULL,?,?)"),
    sweep:db.prepare("DELETE FROM receipts WHERE state NOT IN ('queued','awaiting_approval','running','cancelling') AND updated < ?"),
    count:db.prepare('SELECT count(*) AS n FROM receipts'),
  };
  function set(id,state,code=null) { q.update.run(state,code,Date.now(),id); }
  function unhealthyStop() {
    unhealthy=true;
    for(const entry of live.values()) entry.ctrl.abort();
  }
  async function permit(scope,op) {
    open(); let ok;
    try {ok=await authorize(scope,op);} catch {fail('DENIED');}
    if(ok!==true) fail('DENIED');
    open();
  }
  function find(scope,id) {
    if(!uuid(id)) fail('NOT_FOUND');
    return q.get.get(hash([scope.principal,scope.grantId]),id)??fail('NOT_FOUND');
  }
  const view=r=>({job_id:r.id,state:r.state,exit_code:r.code??null,created_at:r.created,updated_at:r.updated,
    // Non-terminal entries are never evicted; terminal retention starts at settlement.
    retained_until:active.has(r.state)?null:r.updated+LIMITS.maxAge});
  function addOutput(id,raw) {
    if(closed || !live.has(id) || live.get(id).ctrl.signal.aborted || typeof raw!=='string' || !raw.length)return;
    const b=logs.get(id); if(!b)return;
    // No application secrets are written to disk; a trusted adapter may supply
    // its established sanitizer. Absent that, the default emits no raw text.
    let s='[output withheld]';
    if(redact) {
      try {
        // Never truncate before redaction: a partial token is not reliably redactable.
        if(raw.length<=65536) {
          const res=redact(raw);if(typeof res==='string')s=res;
        }
      } catch { /* fail closed for a broken sanitizer */ }
    }
    s=Buffer.from(s.slice(0,LIMITS.entryBytes)).subarray(0,LIMITS.entryBytes).toString('utf8');
    const size=Buffer.byteLength(s); b.entries.push(s);b.bytes+=size;b.next++;
    while(b.entries.length>LIMITS.entries || b.bytes>LIMITS.logBytes) {
      b.bytes-=Buffer.byteLength(b.entries.shift()); b.first++;
    }
  }
  function restrictRuntime(scope,id,e) {
    e.deadline=setTimeout(()=>{if(live.get(id)===e) requestStop(id,e);},maxRuntimeMs);
    e.deadline.unref?.();
    let checking=false;
    e.watch=setInterval(async()=>{
      if(checking || closed || e.ctrl.signal.aborted)return;
      checking=true;
      try{await permit(scope,'run');}
      catch{if(!closed&&live.get(id)===e)requestStop(id,e);}
      finally{checking=false;}
    },1000);
    e.watch.unref?.();
  }
  function requestStop(id,e) {
    if(e.ctrl.signal.aborted)return;
    // Non-terminal until the injected runner confirms actual termination.
    try{set(id,e.dispatched?'cancelling':'cancelled');}catch{unhealthyStop();}
    e.ctrl.abort();
  }
  function waitApproval(scope,jobId,spec,signal) {
    return new Promise(resolve=>{
      if(signal.aborted){resolve(false);return;}
      let settled=false;
      const finish=v=>{
        if(settled)return;
        settled=true;signal.removeEventListener('abort',aborted);resolve(v===true);
      };
      const aborted=()=>finish(false);
      signal.addEventListener('abort',aborted,{once:true});
      // An expired dialog cannot consume a slot forever or later launch a job.
      // Use only an explicit boolean from the trusted local consent owner.
      try{Promise.resolve(approve({scope,jobId,spec,signal})).then(finish,()=>finish(false));}
      catch{finish(false);}
    });
  }
  async function launch(scope,id,spec,e) {
    try{
      await permit(scope,'run');
      if(closed)return;
      if(e.ctrl.signal.aborted){set(id,'cancelled');return;} // No launch occurred.
      restrictRuntime(scope,id,e); // Deadline/revocation also bound local approval.
      if(approve) {
        set(id,'awaiting_approval');
        const consent=await waitApproval(scope,id,spec,e.ctrl.signal);
        if(closed)return;
        if(e.ctrl.signal.aborted){set(id,'cancelled');return;}
        if(!consent){set(id,'blocked');return;}
        try{await permit(scope,'run');}
        catch{if(!closed)set(id,e.ctrl.signal.aborted?'cancelled':'blocked');return;}
        if(closed)return;
        if(e.ctrl.signal.aborted){set(id,'cancelled');return;}
      }
      set(id,'running');e.dispatched=true;
      const result=await run({jobId:id,scope,spec,signal:e.ctrl.signal,onOutput:raw=>addOutput(id,raw)});
      // During bounded Stop the journal remains locked to accept a real native
      // result; a late callback must never change a sealed/reopened receipt.
      if(sealed)return;
      const code=Number.isSafeInteger(result?.exitCode)?result.exitCode:null;
      if(result?.cancelled===true&&e.ctrl.signal.aborted)set(id,'cancelled',code);
      else if(code===null)set(id,'interrupted');
      else set(id,code===0?'succeeded':'failed',code);
    }catch{
      // No success or cancellation verdict on unknown process outcome; never
      // store exception text (it may include a command/environment/credentials).
      if(!closed){try{set(id,!e.dispatched&&e.ctrl.signal.aborted?'cancelled':'interrupted');}catch{unhealthyStop();}}
    }finally{
      clearTimeout(e.deadline);clearInterval(e.watch);
      if(!closed)live.delete(id);
    }
  }
  async function start(s,{requestId,spec}={}) {
    const scope=scopeOf(s);
    await permit(scope,'start');
    if(typeof requestId!=='string'||!/^[A-Za-z0-9_.:-]{8,128}$/.test(requestId))fail('BAD_REQUEST_ID');
    const canon=canonicalSpec(spec);
    const owner=hash([scope.principal,scope.grantId]),req=hash([requestId]),fp=hash([canon]);
    const now=Date.now();
    q.sweep.run(now-LIMITS.maxAge);
    const old=q.lookup.get(owner,req);
    if(old) {if(old.fingerprint!==fp)fail('IDEMPOTENCY_CONFLICT');return view(old);}
    if(live.size>=maxActive || q.count.get().n>=LIMITS.receipts)fail('BUSY');
    const id=randomUUID();
    q.add.run(id,owner,req,fp,now,now); // commit the receipt BEFORE any side effect
    const e={ctrl:new AbortController(),dispatched:false};
    live.set(id,e);
    if(logs.size>=LIMITS.warmJobs) {
      const first=[...logs.keys()].find(k=>!live.has(k));if(first)logs.delete(first);
    }
    logs.set(id,{entries:[],bytes:0,first:0,next:0});
    e.settlement=launch(scope,id,canon,e);
    return view(find(scope,id));
  }
  async function status(s,id){const scope=scopeOf(s);await permit(scope,'status');return view(find(scope,id));}
  async function readLogs(s,id,cursor=0){
    const scope=scopeOf(s);await permit(scope,'logs');find(scope,id);
    if(!Number.isSafeInteger(cursor)||cursor<0)fail('BAD_CURSOR');
    const b=logs.get(id);
    if(!b)return {job_id:id,cursor,next_cursor:cursor,entries:[],logs_lost:true,truncated:true};
    if(cursor>b.next)fail('BAD_CURSOR');
    return {job_id:id,cursor,next_cursor:b.next,entries:b.entries.slice(Math.max(0,cursor-b.first)),
      logs_lost:false,truncated:cursor<b.first};
  }
  async function cancel(s,id){
    const scope=scopeOf(s);await permit(scope,'cancel');const row=find(scope,id),e=live.get(id);
    if(e && active.has(row.state))requestStop(id,e);
    return view(find(scope,id));
  }
  function close(){
    if(closed)return shutdown??Promise.resolve();
    closed=true;
    const pending=[];
    // Stop each owned runner independently, without serially waiting on slow
    // process trees. Journal in doubt before waiting; never infer OS success.
    for(const [id,e] of live) {
      clearTimeout(e.deadline);clearInterval(e.watch);
      e.ctrl.abort();
      try{set(id,e.dispatched?'interrupted':'cancelled');}catch{unhealthy=true;}
      if(e.settlement)pending.push(e.settlement);
    }
    const seal=()=>{sealed=true;live.clear();logs.clear();db.close();};
    if(!pending.length){seal();return shutdown=Promise.resolve();}
    shutdown=new Promise((resolve,reject)=>{
      let finished=false;
      const finish=()=>{
        if(finished)return;
        finished=true;clearTimeout(timer);
        try{seal();resolve();}catch(err){reject(err);}
      };
      const timer=setTimeout(finish,closeWaitMs);
      void Promise.allSettled(pending).then(finish);
    });
    return shutdown;
  }
  return Object.freeze({start,status,logs:readLogs,cancel,close});
}
