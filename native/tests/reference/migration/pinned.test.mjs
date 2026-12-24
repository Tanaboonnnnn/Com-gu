// Build-time reference characterization only; nothing in this file is shipped with ComGu.
import assert from 'node:assert/strict';
import { before, after, test } from 'node:test';
import { execFileSync } from 'node:child_process';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createRequire } from 'node:module';
import { copyFile, lstat, mkdir, mkdtemp, readFile, readdir, rename, rm } from 'node:fs/promises';
import { matrix, dummy, names, zrok, materialize } from './fixtures.mjs';
const require = createRequire(import.meta.url);
let scratch, legacy;
before(async ()=>{
  assert.ok(process.env.COMGU_V4_REPO && process.env.COMGU_TEST_MODULES,'Set COMGU_V4_REPO and COMGU_TEST_MODULES');
  const repo=resolve(process.env.COMGU_V4_REPO), mods=resolve(process.env.COMGU_TEST_MODULES);
  const pin=matrix.baseCommit, git=(...args)=>execFileSync('git',['-C',repo,...args],{maxBuffer:64*1024*1024});
  assert.equal(git('rev-parse','v4.1.7^{commit}').toString().trim(),pin);
  const lock=JSON.parse(git('show',pin+':package-lock.json'));
  for(const name of ['esbuild','zod']) assert.equal(JSON.parse(await readFile(join(mods,name,'package.json'))).version,lock.packages['node_modules/'+name].version);
  scratch=await mkdtemp(join(dirname(fileURLToPath(import.meta.url)),'.synthetic-run-'));
  const ref=join(scratch,'pinned-source'), bundle=join(scratch,'legacy.cjs'); await mkdir(ref);
  // Query immutable commit objects instead of importing the working tree (may be dirty).
  const bytes=git('archive','--format=tar',pin,'src/main','src/shared','extras/gemini-preview');
  execFileSync('tar',['-xf','-','-C',ref],{input:bytes});
  const esbuild=require(join(mods,'esbuild'));
  const forbiddenIO=['openGeminiFunnel','authorizeGeminiPathReservation','classifyPathMapping','serveConfig','revokeStoredGeminiPairing','startGeminiConnection'].map(x=>'export function '+x+'(){ throw new Error("No external effects in tests"); }').join('\n');
  await esbuild.build({bundle:true,platform:'node',format:'cjs',target:'node22',nodePaths:[mods],outfile:bundle,logLevel:'silent',
    stdin:{resolveDir:ref,contents:`
      export {initConfigPath,loadConfig,enabledRoots,effectiveCapabilities} from './src/main/config.ts';
      export {geminiMode,geminiRoots} from './src/shared/gemini-roots.ts';
      export {loadOrCreateMcpSecrets} from './src/main/mcp/credential.ts';
      export {zrokResumeSchema,zrokRouteSchema} from './src/main/gemini-zrok-route.ts';
      export {createGeminiSetup} from './src/main/gemini-setup.ts';`},
    plugins:[{name:'deny-connector-effects',setup(build){
      build.onResolve({filter:/^\.\/gemini-(connection|funnel|path|serve-client)\.js$/},x=>({path:x.path,namespace:'test-no-io'}));
      build.onLoad({filter:/.*/,namespace:'test-no-io'},()=>({contents:forbiddenIO}));
    }}]});
  legacy=require(bundle);
});
after(async()=>{ if(scratch) await rm(scratch,{recursive:true,force:true}); });
async function snapshot(dir){
  const map={};
  for(const name of (await readdir(dir)).sort()) map[name]=await readFile(join(dir,name));
  return map;
}
function setup(profile,settings,allowSynthetic=false){
  const calls={}; const hit=(key)=>{calls[key]=(calls[key]||0)+1;};
  const blocked=(key)=>async()=>{hit(key); throw new Error('External work forbidden');};
  const mockStart=async(opts)=>{
    hit('start'); assert.ok(allowSynthetic); assert.equal(opts.provider,'zrok');
    return {close:async()=>hit('close'),canResume:async()=>(hit('canResume'),true),status:async()=>({paired:false}),
      begin:async()=>(hit('begin'),{mcpUrl:zrok.issuer+'/mcp'}),proveZrok:async(valid)=>{hit('proof');assert.equal(await valid(),true);}};
  };
  return {calls,api:legacy.createGeminiSetup(profile,allowSynthetic?async()=>(hit('consent'),true):blocked('consent'),()=>settings,
    mockStart,blocked('probe'),blocked('funnel'),blocked('reservation'),blocked('browser'))};
}
for(const rule of matrix.cases) test(rule.id,async()=>{
  const {profile,settings}=await materialize(scratch,rule), original=await snapshot(profile);
  // Any materialized root, including unapproved roots, is under this test run.
  for(const r of settings.roots) assert.equal(dirname(dirname(r.path)),scratch);
  const publicBytes=[names.cfg,names.route,names.resume,names.tail].filter(n=>original[n]).map(n=>original[n].toString()).join('\n');
  for(const v of Object.values(dummy)) assert.ok(!publicBytes.includes(v));
  assert.ok(!publicBytes.includes('NOT A REAL'));
  // This is v4 behavior used to qualify the input. v5 must separately handle prior profile
  // evidence even when config.json is absent; v4 loadConfig alone can't distinguish that case.
  legacy.initConfigPath(profile);
  const c=await legacy.loadConfig();
  if(rule.config==='absent'){
    assert.equal(c.readOnly,false); assert.deepEqual(c.roots,[]);
    assert.equal(rule.import,Object.keys(original).length===0?'clean-install-control':'recovery-not-clean');
  }else if(['malformed','invalid'].includes(rule.config)){
    assert.equal(rule.import,'recovery'); assert.equal(c.readOnly,true); assert.deepEqual(c.roots,[]);
    assert.equal(c.capabilities.command,false); assert.equal(c.capabilities.edit,false);
  }else{
    const legacySelection=rule.config==='legacy';
    assert.equal(rule.import,legacySelection?'retain-legacy-selection':'retain-scopes');
    assert.deepEqual(c.ui,settings.ui); assert.deepEqual(c.tunnel,settings.tunnel);
    assert.deepEqual(c.sessions,settings.sessions); assert.deepEqual(c.capabilities,settings.capabilities); assert.deepEqual(c.roots,settings.roots);
    assert.deepEqual(legacy.enabledRoots(c.roots).map(r=>r.name),['core-only','shared-edit']);
    if(legacySelection){
      const saved=JSON.parse(original[names.tail]);
      assert.deepEqual(legacy.geminiRoots(c.roots,saved.selectedRoot).map(r=>[r.name,legacy.geminiMode(r,saved.selectedRoot)]),[['core-only','edit']]);
      assert.deepEqual(legacy.geminiRoots(c.roots,'missing'),[]);
    }else{
      assert.deepEqual(legacy.geminiRoots(c.roots,'gemini-read').map(r=>[r.name,legacy.geminiMode(r,'gemini-read')]),[['gemini-read','read'],['shared-edit','edit']]);
      assert.deepEqual(legacy.geminiRoots(c.roots,'core-only'),[]);
    }
    assert.equal(legacy.effectiveCapabilities(c,'win32').edit,rule.config==='writable'); // pure projection, not a Windows run
    assert.equal(legacy.effectiveCapabilities(c,'linux').command,false);
  }
  if(rule.credentials==='pair'){
    assert.equal(rule.publishedCredentials,'unchanged');
    assert.deepEqual(await legacy.loadOrCreateMcpSecrets(profile),dummy); assert.notEqual(dummy.core,dummy.desktop);
  }else if(rule.credentials==='absent'){
    assert.ok(!original[names.cred]);
    assert.equal(rule.publishedCredentials,rule.import==='clean-install-control'?'none-before-initialization':'repair-no-rotation');
    // Deliberately don't call v4 loadOrCreate: it would mint on absence. v5 must gate this.
  }else{
    assert.equal(rule.publishedCredentials,'repair-no-rotation');
    await assert.rejects(legacy.loadOrCreateMcpSecrets(profile),/refusing to rotate/);
  }
  if(rule.vault==='opaque'){
    assert.ok(original['credentials.key'] && original['credentials.vault']);
    for(const n of ['credentials.key','credentials.vault']) assert.ok(!publicBytes.includes(original[n].toString().trim()));
  }
  assert.deepEqual(await snapshot(profile),original,'Reading the legacy profile must not change original bytes or file inventory');
  if(rule.route==='none') return;
  assert.deepEqual(legacy.zrokRouteSchema.parse(JSON.parse(original[names.route])),zrok);
  if(rule.route==='bad-marker') assert.equal(legacy.zrokResumeSchema.safeParse(JSON.parse(original[names.resume])).success,false);
  if(rule.route==='stopped') assert.deepEqual(legacy.zrokResumeSchema.parse(JSON.parse(original[names.resume])),{schema:1,active:false});
  const file=join(profile,names.route);
  if(rule.route==='copy-active'){
    // Positive control: the actual pinned local marker writer on a synthetic, never-networked route.
    const control=setup(profile,c,true);
    await control.api.connectZrok(zrok);
    assert.equal((await control.api.zrokStatus()).autoResume,true);
    assert.equal(control.calls.proof,1); await control.api.close();
    const first=setup(profile,c,true);
    await first.api.restoreZrok();
    assert.equal((await first.api.zrokStatus()).listening,true);
    assert.equal(first.calls.start,1); assert.equal(first.calls.proof,1); assert.equal(first.calls.begin,undefined); await first.api.close();
    const replacement=join(profile,'route-copy.new');
    const before=await lstat(file,{bigint:true});
    await copyFile(file,replacement);
    assert.equal((await readFile(replacement)).equals(await readFile(file)),true);
    const after=await lstat(replacement,{bigint:true});
    assert.notDeepEqual([after.dev,after.ino],[before.dev,before.ino]);
    await rename(replacement,file);
  }
  const beforeRestore=await snapshot(profile), offline=setup(profile,c);
  await offline.api.restoreZrok();
  const status=await offline.api.zrokStatus(); await offline.api.close();
  assert.deepEqual(status.saved,zrok); assert.equal(status.listening,false); assert.notEqual(status.autoResume,true);
  assert.deepEqual(offline.calls,{},'No listener, proof, consent, browser, reservation or remote probe');
  assert.deepEqual(await snapshot(profile),beforeRestore);
});
