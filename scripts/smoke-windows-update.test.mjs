import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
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
