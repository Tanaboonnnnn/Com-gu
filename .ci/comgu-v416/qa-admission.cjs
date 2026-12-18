'use strict';
const assert = require('node:assert/strict');
const {lstatSync, readFileSync} = require('node:fs');
const {createHash} = require('node:crypto');
const {execFileSync} = require('node:child_process');
const repo = 'Tanaboonnnnn/Com-gu', repoId = 1350683466;
const branch = 'candidate/comgu-v416-reliability-qa';
const workflow = '.github/workflows/release.yml';
const originalRun = '50220704030', originalHead = '97287bcf215974fb7c6439775f7cb0a89799a6c5';
const paths = new Set([workflow,workflow+'@'+branch,workflow+'@refs/heads/'+branch]);
const caps = {'package-windows-x64':175000000,'package-linux-x64':350000000,'package-linux-arm64':330000000,'package-macos-arm64':360000000,'cli-package-windows-x64':62000000,'cli-package-linux-x64':62000000,'cli-package-linux-arm64':62000000};
const allowed = ['ComGu-Setup-x64.exe','ComGu-macOS-arm64.dmg','ComGu-macOS-arm64.zip','ComGu-Linux-x64.AppImage','ComGu-Linux-x64.deb','ComGu-Linux-arm64.AppImage','ComGu-Linux-arm64.deb','ComGu-CLI-windows-x64.zip','ComGu-CLI-linux-x64.tar.gz','ComGu-CLI-linux-arm64.tar.gz','install.sh','install.ps1'];
const fullHex = /^[a-f0-9]{40}$/;
const digits = /^[1-9][0-9]{0,17}$/;
const fileHash = /^sha256:[a-f0-9]{64}$/;
const marker = '[stage-win-x64-comgu-4.1.6-recovery-once]';
const date = (v)=> Date.parse(v);
const git = (...a)=>execFileSync('git',a,{encoding:'utf8',maxBuffer:65536}).trim();
const qaJobSlots = Object.freeze({
  'package-windows-x64': ['package', 'Package Windows x64'],
  'package-macos-arm64': ['package', 'Package macOS arm64'],
  'package-linux-x64': ['package', 'Package Linux x64'],
  'package-linux-arm64': ['package', 'Package Linux arm64'],
  'cli-package-windows-x64': ['cli-package', 'Package CLI Windows x64'],
  'cli-package-linux-x64': ['cli-package', 'Package CLI Linux x64'],
  'cli-package-linux-arm64': ['cli-package', 'Package CLI Linux arm64']
});
const stageStep = 'Re-check recorded original and unique current run before artifact staging';
const preflightStep = 'Verify sealed read-only gate and previous Stable before allocating runners';
const receiptStep = 'Record seven exact archive digests and sizes, no aggregate upload';
const gateReasons = new Set(['run-not-active', 'expected-job-scope', 'attempt-job-ambiguous',
  'attempt-job-identity', 'attempt-job-not-active', 'attempt-step-ambiguous',
  'attempt-step-not-active', 'queued-job-not-proven', 'github-read-unavailable',
  'github-read-denied', 'github-read-not-ok', 'github-read-invalid']);
function need(ok, reason) {
  if (!ok) { const e = new Error(); e.qaGateReason = reason; throw e; }
}
function expectedJob(mode, env) {
  const slot = env.COMGU_QA_RELEASE_SLOT;
  const row = mode === 'staging' && Object.hasOwn(qaJobSlots, slot) ? qaJobSlots[slot] :
    mode === 'receipt' ? ['assemble', 'Assemble release candidate'] :
    mode === 'preflight' ? ['admit', 'Prove exact product/QA and current baseline, no packaging'] : null;
  need((mode === 'preflight' || (mode === 'staging' && slot === 'package-windows-x64')) && row && env.GITHUB_JOB === row[0], 'expected-job-scope');
  return { name: row[1], step: mode === 'staging' ? stageStep : mode === 'preflight' ? preflightStep : receiptStep };
}
function validateRunIdentity(r, id, sha) {
  assert.equal(String(r.id),id); assert.equal(r.run_attempt,1);
  assert.ok(paths.has(r.path)); assert.equal(r.head_sha,sha); assert.equal(r.head_branch,branch);
  assert.equal(r.repository.id,repoId); assert.equal(r.head_repository.id,repoId);
  assert.equal(r.repository.full_name,repo); assert.equal(r.event,'push');
  assert.equal(r.actor.id,160036858); assert.equal(r.triggering_actor.id,160036858);
}
function validateRun(r, id, sha) {
  validateRunIdentity(r,id,sha);
  need(r.status === 'in_progress', 'run-not-active');
}
const noValue = value => value === null || value === undefined;
function proveAttemptJob(result, id, sha, expected) {
  need(Array.isArray(result?.jobs) && Number.isSafeInteger(result.total_count) &&
    result.total_count === result.jobs.length && result.total_count <= 100, 'attempt-job-ambiguous');
  const jobs = result.jobs.filter(j => j?.name === expected.name);
  need(jobs.length <= 1, 'attempt-job-ambiguous');
  if (jobs.length === 0) return false;
  const j = jobs[0];
  // GitHub also echoes the attempt and branch in a live attempt-1 result.
  need(String(j.run_id) === id && j.head_sha === sha && j.head_branch === branch &&
    j.run_attempt === 1 && Number.isSafeInteger(j.id) && j.id > 0, 'attempt-job-identity');
  need(noValue(j.completed_at) && noValue(j.conclusion), 'attempt-job-not-active');
  if (j.status === 'queued') return false;
  need(j.status === 'in_progress', 'attempt-job-not-active');
  need(Array.isArray(j.steps), 'attempt-step-ambiguous');
  const steps = j.steps.filter(s => s?.name === expected.step);
  need(steps.length <= 1, 'attempt-step-ambiguous');
  if (steps.length === 0) return false;
  const step = steps[0];
  need(noValue(step.completed_at) && noValue(step.conclusion), 'attempt-step-not-active');
  if (step.status === 'queued' || step.status === 'pending') return false;
  need(step.status === 'in_progress' && Number.isSafeInteger(step.number) && step.number > 0 &&
    typeof step.started_at === 'string' && Number.isFinite(date(step.started_at)), 'attempt-step-not-active');
  return true;
}
async function validateCurrentSnapshot(api, id, sha, expected, wait = ms => new Promise(resolve => setTimeout(resolve, ms))) {
  for (let i = 0; i < 3; i++) {
    const [r,ref,dups,latest]=await Promise.all([api('/actions/runs/'+id),api('/git/ref/heads/'+branch),api('/actions/runs?head_sha='+sha+'&event=push&per_page=100'),api('/releases/latest')]);
    validateRunIdentity(r,id,sha); assert.equal(ref.object.sha,sha);
    const matches=dups.workflow_runs.filter(x=>paths.has(x.path)); assert.equal(matches.length,1); assert.equal(String(matches[0].id),id);
    assert.equal(latest.id,487066418); assert.equal(latest.tag_name,'v4.1.5');
    if (r.status === 'in_progress') return;
    need(r.status === 'queued', 'run-not-active');
    const jobs = await api('/actions/runs/'+id+'/attempts/1/jobs?per_page=100');
    if (proveAttemptJob(jobs,id,sha,expected)) return;
    if (i < 2) await wait(1500);
  }
  need(false, 'queued-job-not-proven');
}
function validateArtifacts(all, id, sha, now) {
  assert.equal(all.length,Object.keys(caps).length);
  const names = new Set(), ids = new Set();
  let total = 0;
  for (const a of all) {
    assert.ok(Object.hasOwn(caps,a.name) && !names.has(a.name)); names.add(a.name);
    assert.ok(digits.test(String(a.id)) && !ids.has(a.id)); ids.add(a.id);
    assert.ok(Number.isSafeInteger(a.size_in_bytes) && a.size_in_bytes > 0 && a.size_in_bytes <= caps[a.name]);
    assert.ok(fileHash.test(a.digest)); assert.equal(a.expired,false);
    assert.ok(date(a.created_at) <= now && now < date(a.expires_at));
    assert.ok(date(a.expires_at)-date(a.created_at) >= 86_380_000 && date(a.expires_at)-date(a.created_at) <= 86_400_000);
    {
      assert.ok(a.workflow_run); assert.equal(a.workflow_run.head_branch,branch);
      assert.equal(String(a.workflow_run.id),id); assert.equal(a.workflow_run.head_sha,sha);
      assert.equal(a.workflow_run.repository_id,repoId); assert.equal(a.workflow_run.head_repository_id,repoId);
    }
    total += a.size_in_bytes;
  }
  assert.ok(total <= 1401000000); return total;
}
async function validateOriginal(api) {
  const [run, jobs, list]=await Promise.all([api('/actions/runs/'+originalRun),
    api('/actions/runs/'+originalRun+'/attempts/1/jobs?per_page=100'),
    api('/actions/runs/'+originalRun+'/artifacts?per_page=100')]);
  validateRunIdentity(run,originalRun,originalHead);
  assert.equal(run.status,'completed'); assert.equal(run.conclusion,'failure');
  assert.ok(Array.isArray(jobs.jobs) && jobs.total_count===jobs.jobs.length && jobs.total_count===9);
  const row = (id,name,want) => {
    const matches=jobs.jobs.filter(j=>j?.id===id || j?.name===name); assert.equal(matches.length,1);
    const j=matches[0]; assert.equal(j.id,id); assert.equal(j.name,name);
    assert.equal(String(j.run_id),originalRun); assert.equal(j.head_sha,originalHead);
    assert.equal(j.head_branch,branch); assert.equal(j.run_attempt,1);
    assert.equal(j.status,'completed'); assert.equal(j.conclusion,want); return j;
  };
  row(154887281783,'Prove exact product/QA and current baseline, no packaging','success');
  const w=row(154887390299,'Package Windows x64','failure');
  assert.ok(w.steps.some(s=>s.name==='Package'&&s.status==='completed'&&s.conclusion==='failure'));
  const assemble=jobs.jobs.filter(j=>j?.name==='Assemble release candidate'); assert.equal(assemble.length,1);
  row(assemble[0].id,'Assemble release candidate','skipped');
  const expected={"package-linux-x64":[154887390338,"Package Linux x64"],"package-linux-arm64":[154887390347,"Package Linux arm64"],"package-macos-arm64":[154887390350,"Package macOS arm64"],"cli-package-windows-x64":[154887390374,"Package CLI Windows x64"],"cli-package-linux-x64":[154887390289,"Package CLI Linux x64"],"cli-package-linux-arm64":[154887390369,"Package CLI Linux arm64"]};
  const now=Date.now();
  assert.ok(Array.isArray(list.artifacts)&&list.total_count===list.artifacts.length&&list.total_count===6);
  const seen=new Set(), ids=new Set(); let total=0;
  for(const item of list.artifacts) {
    assert.ok(Object.hasOwn(expected,item.name)&&!seen.has(item.name)); seen.add(item.name);
    const [jobId,jobName]=expected[item.name]; const j=row(jobId,jobName,'success');
    assert.ok(j.steps.some(s=>s.name===(item.name.startsWith('cli-')?'Stage qualified CLI package for one day, not a release':'Stage qualified desktop package for one day, not a release')&&s.status==='completed'&&s.conclusion==='success'));
    assert.ok(digits.test(String(item.id))&&!ids.has(item.id)); ids.add(item.id);
    assert.ok(item.expired===false&&fileHash.test(item.digest)&&Number.isSafeInteger(item.size_in_bytes)&&item.size_in_bytes>0&&item.size_in_bytes<=caps[item.name]);
    assert.ok(date(item.created_at)<=now&&now<date(item.expires_at));
    assert.ok(date(item.expires_at)-date(item.created_at)>=86_380_000&&date(item.expires_at)-date(item.created_at)<=86_400_000);
    assert.equal(String(item.workflow_run.id),originalRun); assert.equal(item.workflow_run.head_sha,originalHead);
    assert.equal(item.workflow_run.head_branch,branch); assert.equal(item.workflow_run.repository_id,repoId);
    assert.equal(item.workflow_run.head_repository_id,repoId); total+=item.size_in_bytes;
  }
  assert.ok(total<=1401000000-caps['package-windows-x64']);
  console.log(JSON.stringify({scope:'unchanged-original-comgu-v4.1.6-archives',runId:originalRun,head:originalHead,archives:list.artifacts.map(item=>({id:item.id,name:item.name,bytes:item.size_in_bytes,sha256:item.digest,expires:item.expires_at}))}));
}
function validateManifest(raw) {
  assert.ok(raw.length > 100 && raw.length <= 8192);
  const lines = raw.toString('ascii').trimEnd().split('\n'), names = new Set();
  assert.equal(lines.length,allowed.length);
  for (const line of lines) {
    const m = /^([0-9a-f]{64})  ([A-Za-z0-9.-]+)$/.exec(line);
    assert.ok(m && allowed.includes(m[2]) && !names.has(m[2])); names.add(m[2]);
    const f = lstatSync('release/'+m[2]); assert.ok(f.isFile()&&!f.isSymbolicLink()&&f.size>0);
  }
}
async function main() {
  const e=process.env, mode=process.argv[2], id=e.GITHUB_RUN_ID, sha=e.GITHUB_SHA;
  assert.ok(['preflight','staging'].includes(mode));
  assert.equal(e.GITHUB_REPOSITORY,repo); assert.equal(e.GITHUB_REPOSITORY_ID,String(repoId));
  assert.equal(e.GITHUB_REF,'refs/heads/'+branch); assert.equal(e.GITHUB_RUN_ATTEMPT,'1');
  assert.equal(e.GITHUB_REF_TYPE,'branch'); assert.equal(e.GITHUB_EVENT_NAME,'push'); assert.equal(e.GITHUB_ACTOR_ID,'160036858');
  assert.equal(e.GITHUB_TRIGGERING_ACTOR,'Tanaboonnnnn'); assert.equal(e.RUNNER_ENVIRONMENT,'github-hosted');
  assert.ok(digits.test(id)&&fullHex.test(sha)&&fullHex.test(e.COMGU_V416_BUILD_SHA)&&fullHex.test(e.COMGU_V416_PRODUCT_TREE));
  assert.equal(git('rev-parse','HEAD'),e.COMGU_V416_BUILD_SHA); assert.equal(git('rev-parse','HEAD^{tree}'),e.COMGU_V416_PRODUCT_TREE);
  assert.ok(git('show','-s','--format=%B',sha).endsWith(marker));
  const tk=mode==='receipt'?e.COMGU_QA_ARTIFACTS_READ_TOKEN:e.COMGU_QA_OBSERVE_READ_TOKEN; assert.ok(typeof tk==='string'&&tk.length>20);
  const api=async p=>{
    const res=await fetch('https://api.github.com/repos/'+repo+p,{headers:{Authorization:'Bearer '+tk,Accept:'application/vnd.github+json'},redirect:'error',signal:AbortSignal.timeout(20000)})
      .catch(()=>need(false,'github-read-unavailable'));
    need(res.status !== 401 && res.status !== 403, 'github-read-denied');
    need(res.status === 200, 'github-read-not-ok');
    const body=await res.text().catch(()=>need(false,'github-read-unavailable'));
    need(body.length<2000000,'github-read-invalid');
    try { return JSON.parse(body); } catch { need(false,'github-read-invalid'); }
  };
  await validateCurrentSnapshot(api,id,sha,expectedJob(mode,e));
  await validateOriginal(api);
  if(mode==='preflight') { console.log('Exact single branch qualification admitted; artifact staging remains gated'); return; }
  if(mode==='staging') { assert.ok(Object.hasOwn(caps,e.COMGU_QA_RELEASE_SLOT)); return; }
  const row=await api('/actions/runs/'+id+'/artifacts?per_page=100'); assert.equal(row.total_count,7);
  const size=validateArtifacts(row.artifacts,id,sha,Date.now());
  const manifest=readFileSync('release/SHA256SUMS.txt'); validateManifest(manifest);
  console.log(JSON.stringify({scope:'comgu-v4.1.6-reliability-qa-not-release',source:e.COMGU_V416_BUILD_SHA,tree:e.COMGU_V416_PRODUCT_TREE,runId:id,workflowSha:sha,sha256sums:manifest.toString('ascii'),checksumSHA256:createHash('sha256').update(manifest).digest('hex'),totalArchiveBytes:size,archives:row.artifacts.map(a=>({id:a.id,name:a.name,bytes:a.size_in_bytes,sha256:a.digest,expires:a.expires_at}))}));
}
if (require.main === module) main().catch(e=>{
  const reason = gateReasons.has(e?.qaGateReason) ? e.qaGateReason : 'identity-or-artifact-guard';
  console.error('Full QA artifact admission refused: '+reason);
  process.exitCode=1;
});
module.exports = {validateRun,validateArtifacts,validateManifest,validateCurrentSnapshot,expectedJob};
