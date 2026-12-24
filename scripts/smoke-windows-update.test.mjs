import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mkdir, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { load as loadYaml } from 'js-yaml';
import { digest, pairingFrom410, setupProbe, stableUpdater, throughUpdater } from './smoke-windows-update.mjs';

const candidateVersion = JSON.parse(await readFile(new URL('../package.json', import.meta.url), 'utf8')).version;
for (const arch of ['x64', 'arm64']) {
  test('stable Windows updater accepts the exact ' + arch + ' fixture, blocks bad bytes and refuses downgrade', async t => {
    const dir = await mkdtemp(path.join(tmpdir(), 'comgu-updater-synthetic-'));
    t.after(() => rm(dir, { recursive: true, force: true }));
    const artifact = path.join(dir, 'example.txt');
    const stage = path.join(dir, 'staging path');
    await writeFile(artifact, 'inert candidate ' + arch);
    const updater = await stableUpdater();
    const expected = await digest(artifact);
    let calls = 0;
    const launch = async file => {
      calls++;
      assert.equal(path.basename(file), 'ComGu-Setup-' + arch + '.exe');
      assert.equal(await digest(file), expected);
    };
    const options = { updater, artifact, stage, arch, expected, version: candidateVersion, launch };
    await assert.rejects(throughUpdater({ ...options, version: '3.3.11' }), /did not offer/);
    await assert.rejects(throughUpdater({ ...options, expected: '0'.repeat(64) }), /refused candidate bytes/);
    assert.equal(calls, 0);
    await throughUpdater(options);
    assert.equal(calls, 1);
    await writeFile(artifact, 'wrong file');
    await assert.rejects(throughUpdater(options), /refused candidate bytes/);
    assert.equal(calls, 1);
  });
}

test('pre-pair QA cannot substitute for the native consent job or run on a release ref', () => {
  const native = 'refs/heads/candidate/gemini-setup-windows-qa';
  const combined = 'refs/heads/candidate/gemini-combined-windows-qa';
  assert.equal(setupProbe([], 'refs/tags/v1.2.3'), null);
  assert.equal(setupProbe(['--gemini-setup-qa'], native), 'native');
  assert.equal(setupProbe(['--gemini-prepair-qa'], combined), 'prepair');
  assert.throws(() => setupProbe(['--gemini-prepair-qa'], native));
  assert.throws(() => setupProbe(['--gemini-setup-qa'], combined));
  assert.throws(() => setupProbe(['--gemini-prepair-qa'], 'refs/tags/v1.2.3'));
  assert.throws(() => setupProbe(['--gemini-setup-qa', '--gemini-prepair-qa'], native));
  assert.throws(() => setupProbe(['--unknown-qa'], combined));
});

test('pinned 4.0.0 updater refuses an equal-version candidate, only hands off a genuine upgrade', async t => {
  const dir = await mkdtemp(path.join(tmpdir(), 'comgu-lean-updater-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const arch = 'x64', probe = 'prepair';
  const updater = await stableUpdater(probe);
  const artifact = path.join(dir, 'inert-content.txt');
  await writeFile(artifact, 'synthetic bytes, no installer');
  const expected = await digest(artifact);
  let calls = 0;
  const launch = async file => {
    calls++;
    assert.equal(await digest(file), expected);
  };
  const options = { arch, probe, updater, artifact, expected, stage: path.join(dir, 'stage'), launch };
  assert.equal(await throughUpdater({ ...options, version: '4.0.0' }), 'same-version-not-offered');
  await assert.rejects(throughUpdater({ ...options, version: '3.9.9' }), /did not offer/);
  await assert.rejects(throughUpdater({ ...options, version: '4.0.1', expected: '0'.repeat(64) }), /refused candidate bytes/);
  assert.equal(calls, 0);
  assert.equal(await throughUpdater({ ...options, version: '4.0.1' }), 'updater');
  assert.equal(calls, 1);
});

const stableRef = 'refs/heads/candidate/v4.1.0-stable-qa';
const upgradeFlag = '--stable-upgrade-qa';

test('stable upgrade QA cannot cross branches or opt into Gemini Setup', () => {
  assert.equal(setupProbe([], stableRef), null); // Keep the original 3.3.12 check too.
  assert.equal(setupProbe([upgradeFlag], stableRef), 'upgrade');
  for (const ref of [undefined, 'refs/heads/main', 'refs/tags/v4.1.0',
    'refs/heads/candidate/gemini-setup-windows-qa', 'refs/heads/candidate/gemini-combined-windows-qa']) {
    assert.throws(() => setupProbe([upgradeFlag], ref));
  }
  for (const flag of ['--gemini-setup-qa', '--gemini-prepair-qa']) {
    assert.throws(() => setupProbe([flag], stableRef));
    assert.throws(() => setupProbe([upgradeFlag, flag], stableRef));
  }
});

test('both update gates consume the same Windows package job without rebuilding', async () => {
  const workflow = loadYaml(await readFile(new URL('../.github/workflows/release.yml', import.meta.url), 'utf8'));
  const { steps, strategy } = workflow.jobs.package;
  const windows = strategy.matrix.include.filter(row => row.platform === 'win32');
  assert.deepEqual(windows.map(row => row.arch).sort(), ['x64']);
  const script = 'node scripts/smoke-windows-update.mjs';
  const build = steps.findIndex(step => step.run === 'npm run ${{ matrix.script }}');
  const receipt = steps.findIndex(step => step.id === 'built_windows_installer');
  const legacy = steps.findIndex(step => step.run?.trim() === script);
  const upgrade = steps.findIndex(step => step.run?.trim() === script + ' ' + upgradeFlag);
  assert.ok(build >= 0 && receipt === build + 1 && legacy > receipt && upgrade > legacy);
  assert.equal(steps[legacy].if, "runner.os == 'Windows'");
  assert.equal(steps[receipt].if, "runner.os == 'Windows' && (" + releaseReceiptRefs + ")");
  assert.equal(steps[upgrade].if, "runner.os == 'Windows' && github.ref == '" + stableRef + "'");
  for (const i of [receipt, legacy, upgrade]) assert.equal(steps[i]['continue-on-error'], undefined);
  assert.equal(steps[legacy].env.COMGU_BUILT_INSTALLER_SHA256, '${{ steps.built_windows_installer.outputs.sha256 }}');
  assert.equal(steps[receipt].shell, 'pwsh');
  assert.match(steps[receipt].run, /Get-FileHash .* -Algorithm SHA256/);
  assert.ok(steps[receipt].run.includes('"sha256=$hash" >> $env:GITHUB_OUTPUT'));
  assert.ok(steps[receipt].run.includes('release/ComGu-Setup-${{ matrix.arch }}.exe'));
  assert.equal(steps[upgrade].env.COMGU_BUILT_INSTALLER_SHA256, '${{ steps.built_windows_installer.outputs.sha256 }}');
  assert.equal(steps.filter(s => s.run === steps[build].run).length, 1);
  assert.ok(!steps.slice(receipt, upgrade).some(s => s.uses?.includes('-artifact@') || s.run?.includes('npm run dist')));
  assertFinalQualification(workflow);
});

for (const arch of ['x64', 'arm64']) {
  test('stable QA requires the actual 4.0.0 updater and a matching 4.1.0 build receipt on ' + arch, async t => {
    const dir = await mkdtemp(path.join(tmpdir(), 'comgu-stable-updater-'));
    t.after(() => rm(dir, { recursive: true, force: true }));
    const artifact = path.join(dir, 'inert.txt');
    await writeFile(artifact, 'inert package ' + arch);
    const expected = await digest(artifact);
    const probe = setupProbe([upgradeFlag], stableRef);
    const pinned = await stableUpdater(probe);
    assert.equal(pinned, await stableUpdater('prepair')); // Same pinned 4.0.0 source module.
    let calls = 0;
    const options = {
      probe, arch, artifact, expected, builtDigest: expected, version: '4.1.0', stage: path.join(dir, 'staging'),
      updater: { ...pinned, checkForUpdate: args => {
        assert.equal(args.currentVersion, '4.0.0');
        assert.deepEqual(args.target, { platform: 'win32', arch });
        return pinned.checkForUpdate(args);
      } },
      launch: async file => {
        calls++;
        assert.equal(file, path.join(dir, 'staging', 'ComGu-Setup-' + arch + '.exe'));
        assert.equal(await digest(file), expected);
      }
    };
    for (const version of ['3.9.9', '4.0.0', '4.0.1', '4.1.0-rc.1', '4.1.1']) {
      await assert.rejects(throughUpdater({ ...options, version }), /4\.0\.0 to 4\.1\.0/);
    }
    for (const builtDigest of [undefined, '0'.repeat(64)]) {
      await assert.rejects(throughUpdater({ ...options, builtDigest }), /package digest/);
    }
    assert.equal(calls, 0);
    assert.equal(await throughUpdater(options), 'updater');
    await writeFile(artifact, 'wrong package');
    await assert.rejects(throughUpdater(options), /refused candidate bytes/);
    assert.equal(calls, 1);
  });
}

const handoffParent = 'ec587c5421c7943e3fb4adb3db7f4a9e7c4b0471';
const handoffRepo = 'Tanaboonnnnn/Com-gu';
const handoffMarker = '[retain-once-v4.1.0]';

test('the pinned legacy upgrade on this QA ref refuses a missing or different build receipt before the updater', async () => {
  let calls = 0;
  const options = { probe: null, ref: stableRef, arch: 'x64', version: '4.1.0', expected: 'a'.repeat(64),
    updater: { checkForUpdate() { calls++; throw new Error('reached updater'); } } };
  for (const builtDigest of [undefined, 'b'.repeat(64)]) {
    await assert.rejects(throughUpdater({ ...options, builtDigest }), /same-job package digest/);
  }
  assert.equal(calls, 0);
  await assert.rejects(throughUpdater({ ...options, builtDigest: options.expected }), /reached updater/);
  await assert.rejects(throughUpdater({ ...options, ref: 'refs/heads/candidate/v4.0.0-lean-qa' }), /reached updater/);
  assert.equal(calls, 2);
});

test('the Windows-only first-attempt handoff retains just its exact two files', async () => {
  const workflow = loadYaml(await readFile(new URL('../.github/workflows/release.yml', import.meta.url), 'utf8'));
  const { package: pkg } = workflow.jobs;
  const legacy = pkg.steps.find(step => step.id === 'legacy_windows_update');
  const upgrade = pkg.steps.find(step => step.id === 'stable_windows_update');
  const stage = pkg.steps.find(step => step.id === 'stage_windows_upgrade_handoff');
  const retention = pkg.steps.at(-1);
  const source = '${{ steps.built_windows_installer.outputs.sha256 }}';
  assert.equal(legacy?.run.trim(), 'node scripts/smoke-windows-update.mjs');
  assert.equal(upgrade?.run.trim(), 'node scripts/smoke-windows-update.mjs --stable-upgrade-qa');
  assert.ok(pkg.steps.indexOf(legacy) < pkg.steps.indexOf(upgrade) &&
    pkg.steps.indexOf(upgrade) < pkg.steps.indexOf(stage) && pkg.steps.indexOf(stage) === pkg.steps.length - 2);
  for (const step of [legacy, upgrade, stage]) {
    assert.equal(step.env.COMGU_BUILT_INSTALLER_SHA256, source);
    assert.equal(step['continue-on-error'], undefined);
  }
  assert.equal(stage.env.TARGET_ARCH, '${{ matrix.arch }}');
  assert.equal(stage.run, 'node scripts/stage-windows-upgrade-handoff.mjs');
  assert.equal(stage.if.trim(), [
    'success()', "runner.os == 'Windows'", "matrix.platform == 'win32'",
    "steps.legacy_windows_update.outcome == 'success'", "steps.stable_windows_update.outcome == 'success'",
    "github.repository == '" + handoffRepo + "'", "github.event_name == 'push'", "github.ref == '" + stableRef + "'",
    "github.event.before == '" + handoffParent + "'", "github.run_attempt == '1'",
    "contains(github.event.head_commit.message, '[native-qa]')", "contains(github.event.head_commit.message, '" + handoffMarker + "')"
  ].join(' && '));
  assert.equal(retention.if, "success() && steps.stage_windows_upgrade_handoff.outcome == 'success'");
  assert.equal(retention.uses.split(' ')[0], 'actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02');
  assert.deepEqual(retention.with, {
    name: 'NOT-RELEASE-comgu-v4.1.0-windows-${{ matrix.arch }}-${{ github.run_id }}-${{ github.run_attempt }}',
    path: '${{ runner.temp }}/comgu-v410-windows-handoff/ComGu-Setup-${{ matrix.arch }}.exe\n' +
      '${{ runner.temp }}/comgu-v410-windows-handoff/manifest.json\n',
    'if-no-files-found': 'error', 'retention-days': 1, 'compression-level': 0, overwrite: false
  });
  assert.equal(retention['continue-on-error'], undefined);
  assert.deepEqual(workflow.permissions, { contents: 'read' });
  assertFinalQualification(workflow);
});

function fixtureHandoff(arch = 'x64', hash = 'a'.repeat(64)) {
  const sha = 'b'.repeat(40);
  const commit = { id: sha, message: 'Windows upgrade QA [native-qa] ' + handoffMarker };
  return {
    platform: 'win32', arch, version: '4.1.0',
    git: { head: sha, parents: handoffParent, tree: 'c'.repeat(40) },
    env: {
      GITHUB_ACTIONS: 'true', RUNNER_ENVIRONMENT: 'github-hosted', GITHUB_REPOSITORY: handoffRepo,
      GITHUB_REF: stableRef, GITHUB_EVENT_NAME: 'push', GITHUB_RUN_ID: '42', GITHUB_RUN_ATTEMPT: '1', GITHUB_SHA: sha,
      TARGET_ARCH: arch, COMGU_BUILT_INSTALLER_SHA256: hash
    },
    event: {
      repository: { full_name: handoffRepo }, ref: stableRef, before: handoffParent, after: sha,
      forced: false, deleted: false, created: false, commits: [commit], head_commit: commit
    }
  };
}

test('retention receipt fails closed for reruns, wrong repo/ref/parent/runner, markers or build', async () => {
  const { handoffReceipt } = await import('./stage-windows-upgrade-handoff.mjs');
  const cases = [
    c => c.platform = 'linux',
    c => c.arch = 'ia32',
    c => c.env.TARGET_ARCH = 'arm64',
    c => c.env.GITHUB_ACTIONS = 'false',
    c => c.env.GITHUB_REPOSITORY = 'someone/Com-gu',
    c => c.env.RUNNER_ENVIRONMENT = 'self-hosted',
    c => c.env.GITHUB_EVENT_NAME = 'workflow_dispatch',
    c => c.env.GITHUB_REF = 'refs/tags/v4.1.0',
    c => c.env.GITHUB_RUN_ATTEMPT = '2',
    c => c.env.GITHUB_RUN_ID = '',
    c => c.env.COMGU_BUILT_INSTALLER_SHA256 = '0'.repeat(63),
    c => c.event.head_commit.message = 'native-qa missing marker [native-qa]',
    c => c.event.head_commit.message = handoffMarker,
    c => c.event.before = 'e'.repeat(40),
    c => c.event.forced = true,
    c => c.event.deleted = true,
    c => c.event.created = true,
    c => c.event.head_commit.id = 'e'.repeat(40),
    c => c.event.commits = [],
    c => c.event.commits.push({ id: 'e'.repeat(40) }),
    c => c.git.head = 'e'.repeat(40),
    c => c.git.parents += ' ' + 'e'.repeat(40),
    c => c.git.tree = '',
    c => c.version = '4.1.1'
  ];
  for (const tweak of cases) {
    const context = fixtureHandoff();
    tweak(context);
    assert.throws(() => handoffReceipt(context));
  }
  for (const arch of ['x64', 'arm64']) {
    assert.deepEqual(handoffReceipt(fixtureHandoff(arch)), {
      scope: 'windows-upgrade-manual-qa-only-not-release', version: '4.1.0', target: 'win32-' + arch,
      file: 'ComGu-Setup-' + arch + '.exe', sha256: 'a'.repeat(64),
      commit: 'b'.repeat(40), tree: 'c'.repeat(40), runId: '42', runAttempt: '1'
    });
  }
});

for (const arch of ['x64', 'arm64']) {
  test('handoff for ' + arch + ' keeps only the rehashed exact installer and receipt, never overwrites', async t => {
    const { stageWindowsHandoff } = await import('./stage-windows-upgrade-handoff.mjs');
    const dir = await mkdtemp(path.join(tmpdir(), 'comgu-windows-handoff-test-'));
    t.after(() => rm(dir, { recursive: true, force: true }));
    const releaseDir = path.join(dir, 'release'), runnerTemp = path.join(dir, 'runner');
    await mkdir(releaseDir);
    await mkdir(runnerTemp);
    const file = 'ComGu-Setup-' + arch + '.exe';
    const input = path.join(releaseDir, file);
    const staged = path.join(runnerTemp, 'comgu-v410-windows-handoff');
    await writeFile(input, 'inert installer fixture for ' + arch);
    await writeFile(path.join(releaseDir, 'other-platform.zip'), 'not eligible');
    await writeFile(path.join(releaseDir, 'arbitrary.log'), 'not eligible');
    const hash = await digest(input);
    const args = { releaseDir, runnerTemp, context: fixtureHandoff(arch, hash) };
    await writeFile(input, 'changed bytes');
    await assert.rejects(stageWindowsHandoff(args), /does not match the built SHA-256/);
    assert.deepEqual(await readdir(runnerTemp), []);
    await writeFile(input, 'inert installer fixture for ' + arch);
    const receipt = await stageWindowsHandoff(args);
    assert.deepEqual((await readdir(staged)).sort(), [file, 'manifest.json'].sort());
    assert.equal(await digest(path.join(staged, file)), hash);
    assert.deepEqual(JSON.parse(await readFile(path.join(staged, 'manifest.json'), 'utf8')), receipt);
    await assert.rejects(stageWindowsHandoff(args), { code: 'EEXIST' });
    assert.equal(await digest(path.join(staged, file)), hash);
  });
}

const finalCaptureParent = 'cca95348c63b40ff196a37015b48efe0b5062b9a';
const finalCaptureMarker = '[stage-full-release-public-4.1.0-once]';
const releaseRef = 'refs/heads/feature/gemini-unified-mcp';
const releaseReceiptRefs = "github.ref == '" + stableRef + "' || github.ref == '" + releaseRef + "'";
const releaseOwner = "github.repository == 'Tanaboonnnnn/Com-gu'";
const historicalCapture = [
  "github.ref == 'refs/heads/candidate/v4.1.0-stable-qa'",
  "github.event_name == 'push'",
  "github.run_attempt == '1'",
  "github.event.before == 'cca95348c63b40ff196a37015b48efe0b5062b9a'",
  "github.event.after == github.sha",
  "github.event.head_commit.id == github.sha",
  "github.event.commits[0].id == github.sha",
  "!github.event.commits[1]",
  "toJSON(github.event.forced) == 'false'",
  "toJSON(github.event.created) == 'false'",
  "toJSON(github.event.deleted) == 'false'",
  "contains(github.event.head_commit.message, '[native-qa]')",
  "contains(github.event.head_commit.message, '[stage-full-release-public-4.1.0-once]')"
].join(' && ');
const fullCapture = releaseOwner + ' && ' + historicalCapture;
const qualificationRetention = 1;

function assertFinalQualification(workflow) {
  const { package: pkg, 'cli-package': cli, assemble } = workflow.jobs;
  const upload = job => job.steps.filter(s => s.uses?.includes('upload-artifact@'));
  const pkgUploads = upload(pkg), cliUploads = upload(cli), assembledUploads = upload(assemble);
  assert.deepEqual(workflow.permissions, { contents: 'read' });
  assert.equal(pkgUploads.length, 2);
  assert.equal(cliUploads.length, 1);
  assert.equal(assembledUploads.length, 1);
  const plain = "github.ref != '" + stableRef + "'";
  const expectedFull = plain + ' || (' + fullCapture + ')';
  const expectPackage = plain + " || (" + fullCapture +
    " && (runner.os != 'Windows' || steps.stable_release_installer_receipt.outcome == 'success'))";
  assert.equal(pkgUploads[0].if.trim(), expectPackage);
  assert.equal(cliUploads[0].if.trim(), expectedFull);
  assert.equal(assemble.if.trim(), expectedFull);
  for (const step of [pkgUploads[0], cliUploads[0], ...assembledUploads]) {
    assert.equal(step.with['retention-days'], qualificationRetention);
    assert.equal(step.with['if-no-files-found'], 'error');
  }
  assert.equal(pkgUploads[0].with.path,
    '${{ matrix.files }}\n${{ steps.stable_release_installer_receipt.outputs.receipt }}\n');
  assert.equal(cliUploads[0].with.path, '${{ matrix.file }}');

  const receipt = pkg.steps.find(s => s.id === 'stable_release_installer_receipt');
  assert.ok(receipt && pkg.steps.indexOf(receipt) + 1 === pkg.steps.indexOf(pkgUploads[0]));
  assert.equal(receipt.if.trim(), [
    'success()', "runner.os == 'Windows'", "steps.legacy_windows_update.outcome == 'success'", releaseOwner,
    "((github.ref == '" + releaseRef + "' && github.event_name == 'workflow_dispatch') || " +
      "(steps.stable_windows_update.outcome == 'success' && " + historicalCapture + '))'
  ].join(' && '));
  assert.equal(receipt.env.COMGU_BUILT_INSTALLER_SHA256, '${{ steps.built_windows_installer.outputs.sha256 }}');
  assert.equal(receipt.shell, 'pwsh');
  assert.match(receipt.run, /Get-FileHash.*-Algorithm SHA256/);
  assert.ok(receipt.run.includes('release/comgu-verified-windows-') &&
    receipt.run.includes('receipt=$receipt') &&
    receipt.run.includes('$actual -cne $expected'));
  assert.equal(receipt['continue-on-error'], undefined);
  const compare = assemble.steps.find(s => s.name === 'Verify same-job Windows installer receipts');
  assert.ok(compare && assemble.steps.indexOf(compare) < assemble.steps.indexOf(assembledUploads[0]));
  assert.equal(compare.if, releaseReceiptRefs);
  assert.match(compare.run, /sha256sum --/);
  assert.match(compare.run, /^for arch in x64; do$/m);
  assert.equal(compare['continue-on-error'], undefined);
  const files = assembledUploads[0].with.path.trim().split('\n').map(p => p.trim());
  assert.deepEqual(files, [
    'release/ComGu-Setup-x64.exe',
    'release/ComGu-macOS-arm64.dmg', 'release/ComGu-macOS-arm64.zip',
    'release/ComGu-Linux-x64.AppImage', 'release/ComGu-Linux-x64.deb',
    'release/ComGu-Linux-arm64.AppImage', 'release/ComGu-Linux-arm64.deb',
    'release/ComGu-CLI-windows-x64.zip',
    'release/ComGu-CLI-linux-x64.tar.gz', 'release/ComGu-CLI-linux-arm64.tar.gz',
    'release/install.sh', 'release/install.ps1', 'release/SHA256SUMS.txt'
  ]);
}

test('final qualification is limited to one marked successor, never the preceding Windows-only handoff', async () => {
  const workflow = loadYaml(await readFile(new URL('../.github/workflows/release.yml', import.meta.url), 'utf8'));
  assertFinalQualification(workflow);
  const firstStage = workflow.jobs.package.steps.find(s => s.id === 'stage_windows_upgrade_handoff');
  assert.ok(firstStage.if.includes("github.event.before == 'ec587c5421c7943e3fb4adb3db7f4a9e7c4b0471'"));
  assert.ok(!firstStage.if.includes(finalCaptureParent) && !firstStage.if.includes(finalCaptureMarker));
});

const geminiUpgradeRef = 'refs/heads/candidate/gemini-upgrade-windows-qa';
const geminiUpgradeFlag = '--gemini-upgrade-qa';

test('4.1.0 upgrade QA is opt-in on a dedicated branch, not a native consent or publishing lane', async () => {
  const { from410 } = await import('./gemini-upgrade-fixture.mjs');
  assert.equal(typeof await pairingFrom410(), 'function');
  assert.equal(from410.pin, '855c499efe894fee65d4534ab28f704daede83b3');
  assert.deepEqual(from410.stableDigest, {
    x64: '5e16cfc5670b536dd8f2340037c240aa57f6613546ec3ebdd229284c9f8fb6b9',
    arm64: '062983e514f46f606c10135b68db2521e1d16c1f31df5356d441e2eaf3fac86c'
  });
  assert.equal(setupProbe([geminiUpgradeFlag], geminiUpgradeRef), 'gemini-upgrade');
  for (const ref of ['refs/heads/main', 'refs/tags/v4.1.1', stableRef,
    'refs/heads/candidate/gemini-setup-windows-qa', 'refs/heads/candidate/gemini-combined-windows-qa']) {
    assert.throws(() => setupProbe([geminiUpgradeFlag], ref));
  }
  for (const flag of [upgradeFlag, '--gemini-setup-qa', '--gemini-prepair-qa']) {
    assert.throws(() => setupProbe([flag], geminiUpgradeRef));
    assert.throws(() => setupProbe([flag, geminiUpgradeFlag], geminiUpgradeRef));
  }
  const workflow = loadYaml(await readFile(new URL('../.github/workflows/gemini-native-qa.yml', import.meta.url), 'utf8'));
  const { windows } = workflow.jobs;
  assert.deepEqual(workflow.permissions, { contents: 'read' });
  assert.ok(workflow.on.push.branches.includes('candidate/gemini-upgrade-windows-qa'));
  assert.ok(windows.if.includes("github.ref == '" + geminiUpgradeRef +
    "' && contains(github.event.head_commit.message, '[gemini-upgrade-qa]')"));
  assert.deepEqual(windows.strategy.matrix.include.map(row => row.arch).sort(), ['arm64', 'x64']);
  const { steps } = windows;
  const branch = "github.ref == '" + geminiUpgradeRef + "'";
  const ancestor = steps.find(s => s.run === 'git merge-base --is-ancestor ' + from410.pin + ' HEAD');
  assert.equal(ancestor?.if, branch);
  const build = steps.findIndex(s => s.run?.startsWith('npm run dist:'));
  const pin = steps.findIndex(s => s.id === 'upgrade_installer');
  const check = steps.findIndex(s => s.run === 'node scripts/smoke-windows-update.mjs ' + geminiUpgradeFlag);
  assert.ok(build > 0 && pin === build + 1 && check > pin);
  assert.match(steps[pin].run, /Get-FileHash .* -Algorithm SHA256/);
  assert.equal(steps[check].env.COMGU_BUILT_INSTALLER_SHA256, '$' + '{{ steps.upgrade_installer.outputs.sha256 }}');
  for (const i of [pin, check]) {
    assert.equal(steps[i].if, branch);
    assert.equal(steps[i]['continue-on-error'], undefined);
  }
  assert.ok(!steps.slice(pin, check).some(s => s.run?.includes('npm run dist') || s.uses?.includes('-artifact@')));
});

for (const arch of ['x64', 'arm64']) {
  test('4.1.0 updater only stages higher stable versions from this job: ' + arch, async t => {
    const dir = await mkdtemp(path.join(tmpdir(), 'comgu-410-updater-'));
    t.after(() => rm(dir, { recursive: true, force: true }));
    const artifact = path.join(dir, 'fixture.txt');
    await writeFile(artifact, 'inert package ' + arch);
    const expected = await digest(artifact);
    const probe = setupProbe([geminiUpgradeFlag], geminiUpgradeRef);
    const pinned = await stableUpdater(probe);
    let calls = 0;
    const options = {
      probe, ref: geminiUpgradeRef, arch, artifact, expected, builtDigest: expected, version: '4.1.1', stage: path.join(dir, 'stage'),
      updater: { ...pinned, checkForUpdate: args => {
        assert.equal(args.currentVersion, '4.1.0');
        assert.deepEqual(args.target, { platform: 'win32', arch });
        return pinned.checkForUpdate(args);
      } },
      launch: async file => {
        calls++;
        assert.equal(file, path.join(dir, 'stage', 'ComGu-Setup-' + arch + '.exe'));
        assert.equal(await digest(file), expected);
      }
    };
    for (const version of ['4.0.0', '4.1.0', '4.1.1-rc.1', '4.01.1']) {
      await assert.rejects(throughUpdater({ ...options, version }), /stable upgrade from 4\.1\.0/);
    }
    for (const builtDigest of [undefined, 'f'.repeat(64)]) {
      await assert.rejects(throughUpdater({ ...options, builtDigest }), /same-job package digest/);
    }
    assert.equal(calls, 0);
    assert.equal(await throughUpdater(options), 'updater');
    await writeFile(artifact, 'changed fixture bytes');
    await assert.rejects(throughUpdater(options), /refused candidate bytes/);
    assert.equal(calls, 1);
  });
}

const pathUpgradeRef = 'refs/heads/candidate/gemini-path-v4.1.2-qa';
const pathUpgradeFlag = '--gemini-path-upgrade-qa';

test('path upgrade requires the real 4.1.1 release and a separate opt-in QA ref', async () => {
  const { from411 } = await import('./gemini-upgrade-fixture.mjs');
  const { pairingFrom411 } = await import('./smoke-windows-update.mjs');
  assert.equal(setupProbe([pathUpgradeFlag], pathUpgradeRef), 'gemini-path-upgrade');
  for (const ref of [undefined, 'refs/heads/main', 'refs/tags/v4.1.2', stableRef, geminiUpgradeRef]) {
    assert.throws(() => setupProbe([pathUpgradeFlag], ref));
  }
  for (const flag of [geminiUpgradeFlag, upgradeFlag, '--gemini-setup-qa', '--gemini-prepair-qa']) {
    assert.throws(() => setupProbe([flag], pathUpgradeRef));
    assert.throws(() => setupProbe([flag, pathUpgradeFlag], pathUpgradeRef));
  }
  assert.equal(from411.pin, '5b79b5d4c063827a766b1979bb67a79f786d021f');
  assert.deepEqual(from411.stableDigest, {
    x64: 'd37879b9f8455fd6426b597bf314c3b14490d4c08663bc075e6cc8fdda7def96',
    arm64: '32a4a0e8ba78073b8cfa580cd3c159f6687c43a8cf2713fd30de3d641a1afba6'
  });
  assert.equal(typeof await pairingFrom411(), 'function');
});

for (const arch of ['x64', 'arm64']) {
  test('4.1.1 to 4.1.2 requires same-job installer bytes, including on ' + arch, async t => {
    const dir = await mkdtemp(path.join(tmpdir(), 'comgu-411-updater-'));
    t.after(() => rm(dir, { recursive: true, force: true }));
    const artifact = path.join(dir, 'fixture.txt');
    await writeFile(artifact, 'inert package ' + arch);
    const expected = await digest(artifact);
    const probe = setupProbe([pathUpgradeFlag], pathUpgradeRef);
    const pinned = await stableUpdater(probe);
    let calls = 0;
    const options = {
      probe, ref: pathUpgradeRef, arch, artifact, expected, builtDigest: expected, version: '4.1.2',
      stage: path.join(dir, 'stage'),
      updater: { ...pinned, checkForUpdate: args => {
        assert.equal(args.currentVersion, '4.1.1');
        assert.deepEqual(args.target, { platform: 'win32', arch });
        return pinned.checkForUpdate(args);
      } },
      launch: async file => {
        calls++;
        assert.equal(file, path.join(dir, 'stage', 'ComGu-Setup-' + arch + '.exe'));
        assert.equal(await digest(file), expected);
      }
    };
    for (const version of ['4.1.0', '4.1.1', '4.1.2-rc.1', '4.01.2', '4.1.3']) {
      await assert.rejects(throughUpdater({ ...options, version }), /4\.1\.1 to 4\.1\.2/);
    }
    await assert.rejects(throughUpdater({ ...options, ref: geminiUpgradeRef }), /4\.1\.1 to 4\.1\.2/);
    for (const builtDigest of [undefined, 'f'.repeat(64)]) {
      await assert.rejects(throughUpdater({ ...options, builtDigest }), /same-job package digest/);
    }
    assert.equal(calls, 0);
    assert.equal(await throughUpdater(options), 'updater');
    await writeFile(artifact, 'changed fixture bytes');
    await assert.rejects(throughUpdater(options), /refused candidate bytes/);
    assert.equal(calls, 1);
  });
}
