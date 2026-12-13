import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { digest, stableUpdater, throughUpdater } from './smoke-windows-update.mjs';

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
