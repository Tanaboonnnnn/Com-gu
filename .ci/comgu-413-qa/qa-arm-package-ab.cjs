'use strict';
const assert = require('node:assert/strict');
const { spawn } = require('node:child_process');
const { createHash } = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { performance } = require('node:perf_hooks');
const seen = new Set();
let phase = 'admission';
const pinBranch = 'refs/heads/candidate/gemini-activity-v4.1.3-qa';
const first = 'fc6b32039990ca1d7752f5d2208f96575b3d97d1';
const roles = ['stable', 'candidate'];
const files = Object.freeze({
  'cli-owner.test.ts': ['1070125797bcf7992dcee3b12296fe9558153770', 10],
  'computer.test.ts': ['881a992434bacd2a3fdb7bd5a0888e4f655d7ffe', 20],
  'computer-frame-bounds.test.ts': ['dae03c91284ee6e74308b740bee3127791bc9464', 1],
  'exec-hints.test.ts': ['b19e8d922c03f71420c0010ed3af6eefdf067e3b', 94]
});
const suitePins = Object.freeze({
  'vitest.config.ts':'e6a3fa29b87a580095735facb5f922b8bc5b9352',
  'src/main/runtime/control.ts':'dce01ca46c16bf11f2c0eb44737fa144b6742c79',
  'src/cli/owner.ts':'de97b2af82414cad4472e419429831c4d40ca450',
  'src/main/computer/index.ts':'63e68ca231901f56683cb007edb4b4eae06d9dcc'
});
const controls = Object.freeze({
  stable: ['6c0ae78610b1c7d1994d4bbdca9d3d3000728445', '2da110fe3261317a98615a20872556b38e2a9e0b', 'dc63ec9f24d4076206b72499d3feb76c07ab3785a510c542ee446575a425a26a'],
  candidate: ['866b7f6e4de71c28de06db6250a5d15104191713', '293115a9f3c1c4a239bfda262239b66125fd35fc', '155e58fe75b85fd8dfce5ac086f9d332e4dcf4db187b919e9b54672a7bdac504']
});
const targets = Object.freeze([
  ['owner-start', 'cli-owner.test.ts', 'lets only the profile owner create the first machine identity and keeps memory equal to disk'],
  ['desktop-start', 'computer.test.ts', 'starts once and serves repeated window queries'],
  ['desktop-active', 'computer.test.ts', 'reports the active window without a screenshot'],
  ['desktop-focus', 'computer.test.ts', 'reports a failed focus instead of claiming success'],
  ['desktop-capture', 'computer.test.ts', 'captures a window that will not come forward, but refuses one that does not exist'],
  ['desktop-no-focus', 'computer.test.ts', 'does not move foreground focus while observing a background window'],
  ['desktop-crop', 'computer.test.ts', 'crops using coordinates from the most recent returned frame'],
  ['desktop-wait', 'computer.test.ts', 'waits for an existing visible window without a fixed sleep'],
  ['frame-bounds', 'computer-frame-bounds.test.ts', 'refuses points outside the image instead of converting them into off-frame desktop input'],
  ['powershell-cut', 'exec-hints.test.ts', 'is what the shell really does with a cut pipeline']
]);
const outcomes = new Set(['passed','failed']);
const real = fs.realpathSync.native;
const hash = (b) => createHash('sha256').update(b).digest('hex');
const gitBlob = (b) => createHash('sha1').update('blob ' + b.length + '\0').update(b).digest('hex');
const limit = 16 * 1024 * 1024;
function bucket(ms) {
  if(typeof ms !== 'number' || !Number.isFinite(ms) || ms < 0) return 'unknown';
  return ms < 1000 ? 'lt1s' : ms < 5000 ? '1-5s' : ms < 10000 ? '5-10s' : ms < 30000 ? '10-30s' : 'ge30s';
}
function reason(which, rows) {
  const text = Array.isArray(rows) && rows.every(x => typeof x === 'string') ? rows.join('\n').slice(0, 64 * 1024) : '';
  if (which === 'owner-start' && /ENOENT[^\r\n]*control\.auth/i.test(text)) return 'owner-auth-not-ready';
  if (which === 'powershell-cut' && /PowerShell cut-pipeline probe did not terminate within 10 seconds/.test(text)) return 'inbox-shell-timeout';
  if (which.startsWith('desktop-') || which === 'frame-bounds') {
    if (/desktop helper did not answer in time/i.test(text)) return 'desktop-helper-no-response';
    if (/Test timed out in 30000ms/i.test(text)) return 'desktop-test-timeout';
  }
  if (/Test timed out/i.test(text)) return 'test-timeout';
  return 'other-assertion';
}
function classify(report, exit, work) {
  if (!report || typeof report !== 'object' || !Array.isArray(report.testResults) ||
      report.testResults.length !== 4 || ![0,1].includes(exit)) throw Error('report');
  const rows = new Map();
  for (const suite of report.testResults) {
    if (!suite || typeof suite.name !== 'string' || typeof suite.status !== 'string' || !Array.isArray(suite.assertionResults)) throw Error('report');
    const wire = p => p.replaceAll('\\','/').replace(/^[A-Za-z]:/, d=>d.toUpperCase());
    const full = wire(suite.name);
    const name = full.split('/').at(-1);
    const expectedPath = wire(work)+'/test/'+name;
    if (!Object.hasOwn(files,name) || full!==expectedPath || rows.has(name) || suite.assertionResults.length !== files[name][1] ||
        !outcomes.has(suite.status) || suite.assertionResults.some(x => !x || typeof x.title !== 'string' || !outcomes.has(x.status))) throw Error('suite');
    rows.set(name,suite.assertionResults);
  }
  const all = [...rows.values()].flat();
  const failed = all.filter(r => r.status === 'failed').length;
  if (all.length !== 125 || report.numTotalTests !== 125 || report.numFailedTests !== failed || report.numPassedTests !== 125-failed ||
      report.numPendingTests !== 0 || report.numTodoTests !== 0 ||
      typeof report.success !== 'boolean' || (exit===0)!==report.success || (exit===0)!==(failed===0)) throw Error('totals');
  return {pass: failed === 0, failed, targets:targets.map(([kind,file,title]) => {
    const a = rows.get(file).filter(x => x.title === title);
    if (a.length !== 1) throw Error('target');
    const q=a[0];
    return {case:kind, outcome:q.status==='passed'?'pass':reason(kind,q.failureMessages), elapsed:bucket(q.duration)};
  })};
}
function getVolumeString(p) { return /^[A-Za-z]:[\\/]/.test(p) && !/[\r\n\0]/.test(p); }
function physicalDir(p) {
  if (!getVolumeString(p)) throw Error('path');
  const x=real(p);
  if (!getVolumeString(x) || !fs.lstatSync(x).isDirectory()) throw Error('path');
  return x;
}
function regular(p,max) {
  const a=fs.lstatSync(p);
  if (!a.isFile() || a.isSymbolicLink() || a.size < 1 || a.size > max || real(p) !== p) throw Error('path');
  return a;
}
function tinyGitArg(v) { return typeof v==='string' && v.length>0 && v.length<400 && !/[\0\r\n]/.test(v); }
const ctx=process.env;
function runBound(file,args,{cwd,ms,bound=1024*1024,env=ctx}={}) {
  return new Promise((resolve,reject) => {
    if (!args.every(v=>typeof v==='string' && v.length>0 && v.length<2048 && !/[\0\r\n]/.test(v))) return reject(new Error('arg'));
    let frames=[], 
        rec=0, stderr=0, outcome='complete';
    let stopTimer;
    const live=spawn(file,args,{cwd,env,shell:false,windowsHide:true,stdio:['ignore','pipe','pipe']});
    function stop(trigger) {
      if (outcome!=='complete') return;
      outcome=trigger;
      if (live.exitCode===null) live.kill();
      // Do not start another trial if the exact launched child has not closed.
      stopTimer=setTimeout(()=>reject(new Error('cleanup')),4000);
    }
    const start=performance.now();
    const deadline=setTimeout(()=>stop('timeout'),ms);
    live.stdout.on('data', b => {
      rec+=b.length;
      if (rec+stderr>bound) stop('overflow');
      else if (outcome==='complete') frames.push(b);
    });
    live.stderr.on('data', b => { stderr+=b.length; if (rec+stderr>bound) stop('overflow'); });
    live.on('error',()=>{clearTimeout(deadline);clearTimeout(stopTimer);reject(new Error('launch'));});
    live.on('close',(code,signal)=>{clearTimeout(deadline);clearTimeout(stopTimer);resolve({
      outcome,code,signal,stderr,stdout:outcome==='complete'?Buffer.concat(frames).toString('utf8'):'',ms:performance.now()-start
    });});
  });
}
async function boot() {
  phase='admission-github-actions';
  assert.equal(ctx.GITHUB_ACTIONS,'true');
  phase='admission-repository';
  assert.equal(ctx.GITHUB_REPOSITORY,'Tanaboonnnnn/Com-gu');
  phase='admission-actor';
  assert.equal(ctx.GITHUB_ACTOR,'Tanaboonnnnn');
  phase='admission-ref';
  assert.equal(ctx.GITHUB_REF,pinBranch);
  phase='admission-event';
  assert.equal(ctx.GITHUB_EVENT_NAME,'push');
  phase='admission-attempt';
  assert.equal(ctx.GITHUB_RUN_ATTEMPT,'1');
  phase='admission-job';
  assert.equal(ctx.GITHUB_JOB,'arm64-package-ab');
  phase='admission-runner-kind';
  assert.equal(ctx.RUNNER_ENVIRONMENT,'github-hosted');
  phase='admission-runner-os';
  assert.equal(ctx.RUNNER_OS,'Windows');
  phase='admission-runner-arch';
  assert.equal(ctx.RUNNER_ARCH,'ARM64');
  phase='admission-loopback-pin';
  assert.equal(ctx.COMGU_TEST_LOCAL_FETCH,'1');
  phase='admission-worker-pin';
  assert.equal(ctx.VITEST_MAX_WORKERS,'1');
  phase='admission-platform';
  assert.equal(process.platform,'win32');
  phase='admission-process-arch';
  assert.equal(process.arch,'arm64');
  phase='admission-node-version';
  assert.equal(process.version,'v22.24.0');
  phase='admission-workspace-directory';
  const cwd=physicalDir(ctx.GITHUB_WORKSPACE);
  phase='admission-workspace-cwd';
  if(real(process.cwd())!==cwd)throw Error('workdir');
  phase='admission-toolcache-directory';
  const root=physicalDir(ctx.RUNNER_TOOL_CACHE);
  const node=path.join(root,'node','22.24.0','arm64','node.exe');
  phase='admission-node-physical-file';
  regular(node,128*1024*1024);
  phase='admission-node-running-path';
  if(real(process.execPath)!==node)throw Error('node');
  const npm=path.join(path.dirname(node),'node_modules','npm','bin','npm-cli.js');
  phase='admission-npm-physical-file';
  regular(npm,1024*1024);
  phase='admission-git-stock-directory';
  const declaredGit=path.join(physicalDir(ctx.ProgramFiles),'Git');
  const gitBase=physicalDir(declaredGit);
  phase='admission-git-stock-installation';
  if(gitBase!==declaredGit || fs.lstatSync(declaredGit).isSymbolicLink())throw Error('git');
  const expectedGit=path.join(gitBase,'bin','git.exe');
  phase='admission-git-native-resolution';
  const git=real(expectedGit);
  phase='admission-git-stock-relative-path';
  if(git!==expectedGit || path.relative(gitBase,git)!=='bin\\git.exe')throw Error('git');
  phase='admission-git-physical-file';
  regular(git,32*1024*1024);
  const command=async(args,dir=cwd)=>{
    if(!args.every(tinyGitArg)) throw Error('git-arg');
    const r=await runBound(git,args,{cwd:dir,ms:25_000,bound:4*1024*1024,env:ctx});
    if(r.outcome!=='complete'||r.code!==0||r.signal)throw Error('git');
    return r.stdout.trim().replaceAll('\r\n','\n');
  };
  phase='ordered-projection';
  if(!/^[a-f0-9]{40}$/.test(ctx.GITHUB_SHA)||await command(['rev-parse','HEAD'])!==ctx.GITHUB_SHA||
     await command(['rev-parse','HEAD^'])!==first||await command(['show','-s','--format=%P','HEAD'])!==first)throw Error('ancestry');
  if(await command(['diff','--no-renames','--name-status','HEAD^','HEAD'])!==
     'M\t.ci/comgu-413-qa/qa-arm-package-ab.cjs\nM\t.github/workflows/comgu-v413-qualification.yml')throw Error('overlay');
  const image=ctx.ImageVersion||ctx.IMAGE_VERSION||'unknown';
  const release=os.release();
  console.log('ARM AB environment: image='+(/^[0-9]{8}\.[0-9]{1,5}\.[0-9]{1,4}$/.test(image)?image:'unknown')+
    ' os='+(/^[0-9.]{3,24}$/.test(release)?release:'unknown')+' node=22.24.0 arch=arm64 workers=1');
  const both=[];
  const inbox=[];
  let dirRoot;
  try {
    // Match the workspace volume used by the package tests; retain inherited TEMP/TMP.
    phase='ephemeral-workspace';
    dirRoot=fs.mkdtempSync(path.join(path.dirname(cwd),'comgu-arm-ab-'));
    if(real(dirRoot)!==dirRoot||path.parse(dirRoot).root!==path.parse(cwd).root)throw Error('scratch');
    for(const label of roles) {
      phase=label+'-fixture-pins';
      const [sha,tree,lockHash]=controls[label];
      const work=path.join(dirRoot,label);
      if(fs.existsSync(work)||await command(['rev-parse',sha+'^{tree}'])!==tree)throw Error('source');
      await command(['worktree','add','--detach',work,sha]);
      seen.add(work);
      if(real(work)!==work||await command(['rev-parse','HEAD'],work)!==sha)throw Error('worktree');
      for(const [f,expected] of Object.entries(suitePins)) {
        const target=path.join(work,...f.split('/'));regular(target,1024*1024);
        if(gitBlob(fs.readFileSync(target))!==expected)throw Error('source');
      }
      for(const [f,[expected]] of Object.entries(files)) {
        const target=path.join(work,'test',f);regular(target,1024*1024);
        if(gitBlob(fs.readFileSync(target))!==expected)throw Error('source');
      }
      const lock=path.join(work,'package-lock.json');regular(lock,1024*1024);
      if(hash(fs.readFileSync(lock))!==lockHash)throw Error('lock');
      const env={...ctx,CI:'true',COMGU_TEST_LOCAL_FETCH:'1',VITEST_MAX_WORKERS:'1'};
      phase=label+'-locked-install';
      const installed=await runBound(node,[npm,'ci','--no-audit','--no-fund'],{cwd:work,ms:240_000,env});
      if(installed.outcome!=='complete'||installed.code!==0||installed.signal||hash(fs.readFileSync(lock))!==lockHash)throw Error('deps');
      const vitest=path.join(work,'node_modules','vitest','vitest.mjs');regular(vitest,1024*1024);
      const report=path.join(dirRoot,label+'.json');
      if(fs.existsSync(report))throw Error('report');
      console.log('ARM AB '+label+' exact scope: four original suites, limits unchanged');
      phase=label+'-original-suite';
      const result=await runBound(node,[vitest,'run',...Object.keys(files).map(x=>'test/'+x),'--maxWorkers=1','--reporter=json','--outputFile='+report],{cwd:work,ms:420_000,env});
      if(result.outcome!=='complete'||result.signal||![0,1].includes(result.code))throw Error('test-process');
      phase=label+'-bounded-report';
      regular(report,limit);
      const summary=classify(JSON.parse(fs.readFileSync(report,'utf8')),result.code,work);
      fs.unlinkSync(report);
      for(const x of summary.targets) console.log('ARM AB '+label+' '+x.case+' '+x.outcome+' elapsed='+x.elapsed);
      console.log('ARM AB '+label+' total=125 failed='+summary.failed);
      both.push(summary);
      phase=label+'-source-clean';
      if(await command(['status','--porcelain','--untracked-files=normal'],work)!=='')throw Error('source-mutated');
    }
    phase='inbox-probe';
    const box=physicalDir(ctx.SystemRoot);
    const ps=path.join(box,'System32','WindowsPowerShell','v1.0','powershell.exe');
    regular(ps,32*1024*1024);
    // Run the harmless inbox probes after the unchanged trials to avoid warming them.
    const probes={
      'version-layout':"$ErrorActionPreference='Stop';$ver=$PSVersionTable.PSVersion;$o=Get-ItemProperty -LiteralPath 'HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion';$wd=[IO.DriveInfo]::new([IO.Path]::GetPathRoot($env:GITHUB_WORKSPACE));$td=[IO.DriveInfo]::new([IO.Path]::GetPathRoot([IO.Path]::GetTempPath()));if($ver.Major -ne 5 -or $ver.Minor -ne 1){exit 7};Write-Output ('ABI5 '+$o.CurrentBuildNumber+'.'+$o.UBR+' '+$wd.DriveFormat+' '+$td.DriveFormat)",
      'own-pid-stamp':"$ErrorActionPreference='Stop';$p=Get-Process -Id $PID -ErrorAction Stop;if($null -eq $p.StartTime){exit 7};Write-Output 'ABI5 PID-READY'",
      'minimal-csharp':"$ErrorActionPreference='Stop';Add-Type -TypeDefinition 'public class ComguAbReady { public static int Get() { return 7; } }';if([ComguAbReady]::Get() -ne 7){exit 7};Write-Output 'ABI5 CSHARP-READY'"
    };
    for(const [kind,program] of Object.entries(probes)) {
      const result=await runBound(ps,['-NoLogo','-NoProfile','-NonInteractive','-Command',program],{cwd,ms:10_000,bound:64*1024});
      const line=result.stdout.trim();
      const match=kind==='version-layout'?line.match(/^ABI5 (\d{4,6}\.\d{1,7}) (NTFS|ReFS|FAT32|exFAT) (NTFS|ReFS|FAT32|exFAT)$/):line===(kind==='own-pid-stamp'?'ABI5 PID-READY':'ABI5 CSHARP-READY');
      const ok=result.outcome==='complete'&&result.code===0&&!result.signal&&result.stderr===0&&Boolean(match);
      inbox.push(ok);
      console.log('ARM AB inbox '+kind+' '+(ok?'pass':result.outcome==='timeout'?'timeout':'refused')+' elapsed='+bucket(result.ms)+(ok&&kind==='version-layout'?' osRevision='+match[1]+' workspaceFS='+match[2]+' tempFS='+match[3]:''));
    }
  } finally {
    // Only our two exact worktrees, in an otherwise unused ephemeral runner directory.
    const original=phase;
    phase='ephemeral-cleanup';
    for(const work of seen) await command(['worktree','remove','--force',work]);
    if(dirRoot && fs.existsSync(dirRoot)) {
      if(real(dirRoot)!==dirRoot || path.dirname(dirRoot)!==path.dirname(cwd) || !path.basename(dirRoot).startsWith('comgu-arm-ab-')) throw Error('cleanup-boundary');
      fs.rmSync(dirRoot,{recursive:true,force:true});
    }
    phase=original;
  }
  if(both.length!==2) throw Error('unfinished');
  if(inbox.length!==3||!inbox.every(Boolean)) {
    console.log('ARM AB DIAGNOSTIC ONLY: inbox probes did not all pass; no package or promotion evidence');
    process.exitCode=1;
  } else if(!both.every(x=>x.pass)) {
    console.log('ARM AB DIAGNOSTIC ONLY: at least one original check failed; no package or promotion evidence');
    process.exitCode=1;
  } else {
    console.log('ARM AB DIAGNOSTIC ONLY: both isolated trials passed; no package or promotion evidence');
  }
}
if(require.main===module) {
  boot().catch(()=>{console.error('ARM AB refused; stage='+phase+'; no package or promotion evidence');process.exitCode=1;});
}
module.exports={classify,bucket,targets,files,reason};
