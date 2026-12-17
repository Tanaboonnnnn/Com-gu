'use strict';
const assert = require('node:assert/strict');
const {lstatSync, readFileSync} = require('node:fs');
const {createHash} = require('node:crypto');
const {execFileSync} = require('node:child_process');
const repo = 'Tanaboonnnnn/Com-gu', repoId = 1350683466;
const branch = 'candidate/zrok-v413-windows-x64-qa';
const workflow = '.github/workflows/comgu-v415-full-qa.yml';
const paths = new Set([workflow,workflow+'@'+branch,workflow+'@refs/heads/'+branch]);
const caps = {'package-windows-x64':175000000,'package-linux-x64':350000000,'package-linux-arm64':330000000,'package-macos-arm64':360000000,'cli-package-windows-x64':62000000,'cli-package-linux-x64':62000000,'cli-package-linux-arm64':62000000};
const allowed = ['ComGu-Setup-x64.exe','ComGu-macOS-arm64.dmg','ComGu-macOS-arm64.zip','ComGu-Linux-x64.AppImage','ComGu-Linux-x64.deb','ComGu-Linux-arm64.AppImage','ComGu-Linux-arm64.deb','ComGu-CLI-windows-x64.zip','ComGu-CLI-linux-x64.tar.gz','ComGu-CLI-linux-arm64.tar.gz','install.sh','install.ps1'];
const fullHex = /^[a-f0-9]{40}$/;
const digits = /^[1-9][0-9]{0,17}$/;
const fileHash = /^sha256:[a-f0-9]{64}$/;
const marker = '[stage-full-comgu-4.1.5-windows-x64-once]';
const date = (v)=> Date.parse(v);
const git = (...a)=>execFileSync('git',a,{encoding:'utf8',maxBuffer:65536}).trim();
function validateRun(r, id, sha) {
  assert.equal(String(r.id),id); assert.equal(r.run_attempt,1);
  assert.ok(paths.has(r.path)); assert.equal(r.head_sha,sha); assert.equal(r.head_branch,branch);
  assert.equal(r.repository.id,repoId); assert.equal(r.head_repository.id,repoId);
  assert.equal(r.repository.full_name,repo); assert.equal(r.event,'push');
  assert.equal(r.actor.id,160036858); assert.equal(r.triggering_actor.id,160036858);
  assert.equal(r.status,'in_progress');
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
  assert.ok(['staging','receipt'].includes(mode));
  assert.equal(e.GITHUB_REPOSITORY,repo); assert.equal(e.GITHUB_REPOSITORY_ID,String(repoId));
  assert.equal(e.GITHUB_REF,'refs/heads/'+branch); assert.equal(e.GITHUB_RUN_ATTEMPT,'1');
  assert.equal(e.GITHUB_EVENT_NAME,'push'); assert.equal(e.GITHUB_ACTOR_ID,'160036858');
  assert.equal(e.GITHUB_TRIGGERING_ACTOR,'Tanaboonnnnn'); assert.equal(e.RUNNER_ENVIRONMENT,'github-hosted');
  assert.ok(digits.test(id)&&fullHex.test(sha)&&fullHex.test(e.COMGU_V415_BUILD_SHA)&&fullHex.test(e.COMGU_V415_PRODUCT_TREE));
  assert.equal(git('rev-parse','HEAD'),e.COMGU_V415_BUILD_SHA); assert.equal(git('rev-parse','HEAD^{tree}'),e.COMGU_V415_PRODUCT_TREE);
  assert.ok(git('show','-s','--format=%B',sha).endsWith(marker));
  const tk=mode==='staging'?e.COMGU_QA_OBSERVE_READ_TOKEN:e.COMGU_QA_ARTIFACTS_READ_TOKEN; assert.ok(typeof tk==='string'&&tk.length>20);
  const api=async p=>{
    const res=await fetch('https://api.github.com/repos/'+repo+p,{headers:{Authorization:'Bearer '+tk,Accept:'application/vnd.github+json'},redirect:'error',signal:AbortSignal.timeout(20000)});
    assert.equal(res.status,200); const body=await res.text(); assert.ok(body.length<2000000); return JSON.parse(body);
  };
  const [r,ref,dups,latest]=await Promise.all([api('/actions/runs/'+id),api('/git/ref/heads/'+branch),api('/actions/runs?head_sha='+sha+'&event=push&per_page=100'),api('/releases/latest')]);
  validateRun(r,id,sha); assert.equal(ref.object.sha,sha);
  const matches=dups.workflow_runs.filter(x=>paths.has(x.path)); assert.equal(matches.length,1); assert.equal(String(matches[0].id),id);
  assert.equal(latest.id,486657103); assert.equal(latest.tag_name,'v4.1.4');
  if(mode==='staging') { assert.ok(Object.hasOwn(caps,e.COMGU_QA_RELEASE_SLOT)); return; }
  const row=await api('/actions/runs/'+id+'/artifacts?per_page=100'); assert.equal(row.total_count,7);
  const size=validateArtifacts(row.artifacts,id,sha,Date.now());
  const manifest=readFileSync('release/SHA256SUMS.txt'); validateManifest(manifest);
  console.log(JSON.stringify({scope:'comgu-v4.1.5-full-qa-not-release',source:e.COMGU_V415_BUILD_SHA,tree:e.COMGU_V415_PRODUCT_TREE,runId:id,workflowSha:sha,sha256sums:manifest.toString('ascii'),checksumSHA256:createHash('sha256').update(manifest).digest('hex'),totalArchiveBytes:size,archives:row.artifacts.map(a=>({id:a.id,name:a.name,bytes:a.size_in_bytes,sha256:a.digest,expires:a.expires_at}))}));
}
if (require.main === module) main().catch(()=>{console.error('Full QA artifact admission or assembly identity failed.'); process.exitCode=1;});
module.exports = {validateRun,validateArtifacts,validateManifest};
