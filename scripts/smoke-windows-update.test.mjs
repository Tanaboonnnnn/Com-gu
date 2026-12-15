import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { load as loadYaml } from 'js-yaml';
import { digest, setupProbe, stableUpdater, throughUpdater } from './smoke-windows-update.mjs';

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

test('both update gates consume the Windows package job without a second build or artifact handoff', async () => {
  const workflow = loadYaml(await readFile(new URL('../.github/workflows/release.yml', import.meta.url), 'utf8'));
  const { steps, strategy } = workflow.jobs.package;
  const windows = strategy.matrix.include.filter(row => row.platform === 'win32');
  assert.deepEqual(windows.map(row => row.arch).sort(), ['arm64', 'x64']);
  const script = 'node scripts/smoke-windows-update.mjs';
  const build = steps.findIndex(step => step.run === 'npm run ${{ matrix.script }}');
  const receipt = steps.findIndex(step => step.id === 'built_windows_installer');
  const legacy = steps.findIndex(step => step.run?.trim() === script);
  const upgrade = steps.findIndex(step => step.run?.trim() === script + ' ' + upgradeFlag);
  assert.ok(build >= 0 && receipt === build + 1 && legacy > receipt && upgrade > legacy);
  assert.equal(steps[legacy].if, "runner.os == 'Windows'");
  for (const i of [receipt, upgrade]) {
    assert.equal(steps[i].if, "runner.os == 'Windows' && github.ref == '" + stableRef + "'");
    assert.equal(steps[i]['continue-on-error'], undefined);
  }
  assert.equal(steps[receipt].shell, 'pwsh');
  assert.match(steps[receipt].run, /Get-FileHash .* -Algorithm SHA256/);
  assert.ok(steps[receipt].run.includes('"sha256=$hash" >> $env:GITHUB_OUTPUT'));
  assert.ok(steps[receipt].run.includes('release/ComGu-Setup-${{ matrix.arch }}.exe'));
  assert.equal(steps[upgrade].env.COMGU_BUILT_INSTALLER_SHA256, '${{ steps.built_windows_installer.outputs.sha256 }}');
  assert.equal(steps.filter(s => s.run === steps[build].run).length, 1);
  assert.ok(!steps.slice(receipt, upgrade).some(s => s.uses?.includes('-artifact@') || s.run?.includes('npm run dist')));
  const notStable = "github.ref != '" + stableRef + "'";
  for (const job of [workflow.jobs.package, workflow.jobs['cli-package']]) {
    for (const step of job.steps.filter(s => s.uses?.includes('upload-artifact@'))) assert.equal(step.if, notStable);
  }
  assert.equal(workflow.jobs.assemble.if, notStable);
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
