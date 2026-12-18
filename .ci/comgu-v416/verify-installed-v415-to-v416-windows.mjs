// Isolated same-installer lifecycle/rollback fixture. Never runs outside the exact native QA job.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { createReadStream, realpathSync } from 'node:fs';
import { cp, lstat, mkdir, mkdtemp, readFile, readdir, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { stripTypeScriptTypes } from 'node:module';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const repo = 'Tanaboonnnnn/Com-gu';
const branch = 'refs/heads/candidate/comgu-v416-reliability-qa';
const stableCommit = '2110f517d8f0e5486886dc1f3023466ab8fedb58';
const stableSha = 'd64c899fc9d581ccb68365bcc25277c17a781502fddbc78849aa452009c00c57';
const hashPattern = /^[a-f0-9]{64}$/;
const shaPattern = /^[a-f0-9]{40}$/;
const keep = 'comgu-safe-lifecycle-fixture';
const same = (a,b) => path.resolve(a).toLowerCase() === path.resolve(b).toLowerCase();
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
let phase = 'admission';

async function regular(file) {
  const info = await lstat(file);
  assert.ok(info.isFile() && !info.isSymbolicLink() && info.size > 0 &&
    same(file, realpathSync.native(file)));
}
async function digest(file) {
  await regular(file);
  const h = createHash('sha256');
  for await (const b of createReadStream(file)) h.update(b);
  return h.digest('hex');
}
function git(...args) {
  return execFileSync('git', args, { stdio: ['ignore', 'pipe', 'ignore'], encoding: 'utf8', timeout: 8_000 }).trim();
}
function repoModule(workspace, name) {
  return import(pathToFileURL(path.join(workspace, name)).href);
}
async function installedCandidateArchive() {
  const installs = (await readdir('release', { withFileTypes: true }))
    .filter(d => d.isDirectory() && /^win(?:-x64)?-unpacked$/.test(d.name));
  assert.equal(installs.length, 1);
  return digest(path.resolve('release', installs[0].name, 'resources', 'app.asar'));
}

async function main() {
  const env = process.env;
  assert.ok(process.platform === 'win32' && process.arch === 'x64');
  assert.equal(env.RUNNER_ENVIRONMENT, 'github-hosted');
  assert.equal(env.GITHUB_ACTIONS, 'true');
  assert.equal(env.GITHUB_REPOSITORY, repo);
  assert.equal(env.GITHUB_REPOSITORY_ID, '1350683466');
  assert.equal(env.GITHUB_ACTOR_ID, '160036858');
  assert.equal(env.GITHUB_TRIGGERING_ACTOR, 'Tanaboonnnnn');
  assert.equal(env.GITHUB_EVENT_NAME, 'push');
  assert.equal(env.GITHUB_RUN_ATTEMPT, '1');
  assert.equal(env.GITHUB_JOB, 'package');
  assert.equal(env.GITHUB_REF, branch);
  assert.equal(env.COMGU_PREVIOUS_VERSION, '4.1.5');
  assert.equal(env.COMGU_PREVIOUS_INSTALLER_SHA256, stableSha);
  assert.equal(env.COMGU_QUALIFIED_CANDIDATE, '4.1.6');
  assert.ok(shaPattern.test(env.COMGU_V416_BUILD_SHA) && hashPattern.test(env.COMGU_BUILT_INSTALLER_SHA256));
  assert.equal(git('rev-parse', 'HEAD'), env.COMGU_V416_BUILD_SHA);
  assert.equal(git('rev-parse', 'refs/tags/v4.1.5^{commit}'), stableCommit);
  git('merge-base', '--is-ancestor', stableCommit, 'HEAD');

  const workspace = realpathSync.native(process.cwd());
  assert.ok(path.isAbsolute(env.RUNNER_TEMP) && path.isAbsolute(env.GITHUB_WORKSPACE));
  assert.ok(same(workspace, realpathSync.native(env.GITHUB_WORKSPACE)));
  const runTemp = realpathSync.native(env.RUNNER_TEMP);
  const tempInfo = await lstat(runTemp);
  assert.ok(tempInfo.isDirectory() && !tempInfo.isSymbolicLink());

  const [oldInstaller, installer] = process.argv.slice(2);
  assert.equal(process.argv.length, 4);
  assert.ok(path.isAbsolute(oldInstaller) && path.isAbsolute(installer));
  assert.ok(same(oldInstaller, path.join(runTemp, 'comgu-release-v415-baseline-x64.exe')));
  assert.ok(same(installer, path.resolve('release', 'ComGu-Setup-x64.exe')));
  const candidateSha = env.COMGU_BUILT_INSTALLER_SHA256;
  assert.equal(await digest(oldInstaller), stableSha);
  assert.equal(await digest(installer), candidateSha);
  assert.notEqual(candidateSha, stableSha);

  phase = 'fixture modules';
  const require = createRequire(path.join(workspace, 'package.json'));
  const { extractFile, uncache } = require('@electron/asar');
  const { coreSmokeConfig, launchApp, terminateTree, waitForExit } =
    await repoModule(workspace, 'scripts/smoke-packaged-core.mjs');
  const { RawMcpClient } = await repoModule(workspace, 'scripts/mcp-http-client.mjs');
  // Use the candidate's actual local administrative client. No test-specific token or wire format.
  const candidateClient = path.resolve('src/main/runtime/control.ts');
  await regular(candidateClient);
  const source = stripTypeScriptTypes(await readFile(candidateClient, 'utf8'));
  const { runtimeControlEndpoint, sendRuntimeControlRequest } =
    await import('data:text/javascript;base64,' + Buffer.from(source).toString('base64'));

  phase = 'create disposable profile';
  const root = await mkdtemp(path.join(runTemp, 'comgu-v416-lifecycle-'));
  const target = path.join(root, 'app');
  const exe = path.join(target, 'ComGu.exe');
  const asar = path.join(target, 'resources', 'app.asar');
  const profile = path.join(root, 'profile');
  const snapshot = path.join(root, 'snapshot');
  const approved = path.join(root, 'workspace');
  const workspaceFile = path.join(approved, 'kept.txt');
  await mkdir(approved);
  await mkdir(path.join(profile, 'sessions'), { recursive: true });
  await writeFile(workspaceFile, keep, { flag: 'wx' });
  await writeFile(path.join(profile, 'sessions', 'keep.txt'), keep, { flag: 'wx' });
  await writeFile(path.join(profile, 'config.json'),
    JSON.stringify(coreSmokeConfig(realpathSync.native(approved), false)), { flag: 'wx' });

  const candidateAsar = await installedCandidateArchive();
  async function install(file, wantVersion, wantDigest) {
    assert.equal(await digest(file), wantDigest);
    // Same stock NSIS route: /D is the final verbatim argument for the owned scratch directory.
    execFileSync(file, ['/S', '/currentuser', '/D=' + target],
      { stdio: 'ignore', windowsHide: true, windowsVerbatimArguments: true, timeout: 180_000 });
    await regular(exe);
    await regular(asar);
    uncache(asar);
    assert.equal(JSON.parse(extractFile(asar, 'package.json').toString()).version, wantVersion);
    return digest(asar);
  }

  async function verifyProfile(label, dataDir, priorFingerprint) {
    phase = label + ' launch';
    assert.ok(dataDir === profile || dataDir === snapshot);
    assert.ok(runtimeControlEndpoint(dataDir, 'win32').startsWith('\\\\.\\pipe\\comgu-'));
    const marker = path.join(root, label + '-ready.json');
    const { child, url } = await launchApp(exe, dataDir, marker, 60_000);
    try {
      phase = label + ' status';
      let active = false;
      const deadline = Date.now() + 8_000;
      do {
        // An ordinary status retry until startup has finished; no retry of shutdown.
        const status = await sendRuntimeControlRequest(dataDir, 'status').catch(() => null);
        active = status?.mode === 'desktop' && status.runtime === 'running';
        if (!active) await delay(100);
      } while (!active && Date.now() < deadline);
      assert.ok(active);
      if (label === 'candidate') {
        // Ordinary independent read-only clients on the corrected installer only.
        const batch = await Promise.all(Array.from({ length: 4 }, () => sendRuntimeControlRequest(dataDir, 'status')));
        assert.ok(batch.every(status => status?.mode === 'desktop' && status.runtime === 'running'));
      }

      phase = label + ' read existing profile';
      const client = new RawMcpClient(url);
      try {
        const response = await client.callTool({ name: 'read', arguments: { paths: ['/fixture/kept.txt'] } });
        assert.ok(!response.isError && JSON.stringify(response.content).includes(keep));
      } finally { await client.close(); }
      const fingerprint = {
        core: await digest(path.join(dataDir, 'mcp-credentials.json')),
        control: await digest(path.join(dataDir, 'control.auth'))
      };
      if (priorFingerprint) assert.deepEqual(fingerprint, priorFingerprint);
      assert.equal(await readFile(path.join(dataDir, 'sessions', 'keep.txt'), 'utf8'), keep);
      assert.equal(await readFile(workspaceFile, 'utf8'), keep);

      phase = label + ' native orderly shutdown';
      assert.equal(await sendRuntimeControlRequest(dataDir, 'shutdown'), null);
      assert.ok(await waitForExit(child, 85_000));
      assert.equal(child.exitCode, 0);
      assert.equal(child.signalCode, null);
      // Forced app.exit(0) is not a successful handoff. A clean owner retires this
      // record before exit without the fixture repairing or claiming a stale lease.
      await assert.rejects(lstat(path.join(dataDir, '.comgu-control.owner')), { code: 'ENOENT' });
      return fingerprint;
    } finally {
      // Known disposable child only. Forced cleanup is never counted as success.
      if (child.exitCode === null && child.signalCode === null) {
        terminateTree(child);
        await waitForExit(child, 15_000);
      }
    }
  }

  phase = 'install exact previous Stable';
  const previousAsar = await install(oldInstaller, '4.1.5', stableSha);
  assert.notEqual(previousAsar, candidateAsar);
  const baseline = await verifyProfile('baseline', profile);
  await cp(profile, snapshot, { recursive: true, force: false, errorOnExist: true });

  phase = 'install the exact candidate';
  assert.equal(await install(installer, '4.1.6', candidateSha), candidateAsar);
  await verifyProfile('candidate', profile, baseline);
  await verifyProfile('candidate-restart', profile, baseline);

  phase = 'rollback to exact prior binary and preserved snapshot';
  assert.equal(await install(oldInstaller, '4.1.5', stableSha), previousAsar);
  await verifyProfile('rollback', snapshot, baseline);

  phase = 'final same-installer receipt';
  assert.equal(await digest(installer), candidateSha);
  assert.equal(await digest(oldInstaller), stableSha);
  console.log(JSON.stringify({ oldVersion: '4.1.5', newVersion: '4.1.6', installerSha256: candidateSha,
    positiveLifecycle: true, namedPipe: true, rollback: true, profilePreserved: true, liveProvider: false }));
}
main().catch(() => {
  // Fixed phase labels only, never paths, responses, runtime credentials, or exception detail.
  console.error('Native reliability acceptance refused: ' + phase);
  process.exitCode = 1;
});
