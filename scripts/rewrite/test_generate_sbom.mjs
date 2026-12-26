// Pure and CLI checks for the deterministic ComGu 5 SBOM generator.
// No network, no package build, no artifact retention.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  buildPackagingMetadata,
  buildSbom,
  collectComponents,
  deterministicUuid,
  parseCargoLock,
  parseDependencyString,
  parseRoleContract,
  parseWxs,
  renderSbom,
  sha256,
  validateSbom,
  providerComponents,
} from './generate-sbom.mjs';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, '..', '..');
const generator = path.join(scriptDir, 'generate-sbom.mjs');
const tempBase = process.env.TMP || process.env.TEMP || os.tmpdir();
const passed = [];


function providerFixture() {
  const payloads=JSON.parse(readFileSync(new URL('./openai-provider-v0012.json',import.meta.url),'utf8')).targets['linux-amd64'].payloads;
  const names={'tunnel-client':'openai-client','cloudflared':'openai-cloudflared','cloudflared-manifest.json':'openai-cloudflared-manifest','openai-provider-notices.txt':'openai-provider-notices'};
  return { roles: Object.fromEntries(Object.entries(names).map(([n,r])=>[r,{...payloads[n],component:'openai/tunnel-client',version:'v0.0.12'}])),
    files:Object.keys(names).map(n=>({...payloads[n],path:'/usr/lib/comgu5/provider/'+n,mode:['tunnel-client','cloudflared'].includes(n)?'0755':'0644'}))};
}
function caseRun(name, fn) {
  fn();
  passed.push(name);
}

function tempRoot() {
  return mkdtempSync(path.join(tempBase, 'comgu-sbom-test-'));
}

function write(root, relative, text) {
  const target = path.join(root, relative);
  mkdirSync(path.dirname(target), { recursive: true });
  writeFileSync(target, text, 'utf8');
}

function runCli(args) {
  return spawnSync(process.execPath, [generator, ...args], {
    cwd: repoRoot,
    encoding: 'utf8',
    env: { ...process.env, TMP: tempBase, TEMP: tempBase },
  });
}

function syntheticRoot() {
  const root = tempRoot();
  write(root, 'native/crates/comgu-core/Cargo.toml', '[package]\nname = "comgu-core"\nversion = "0.1.0"\n');
  write(root, 'native/crates/comgu-linux-core-entry/Cargo.toml', '[package]\nname="comgu-linux-core-entry"\nversion="0.1.0"\n');
  write(root, 'native/crates/comgu-linux-location/Cargo.toml', '[package]\nname = "comgu-linux-location"\nversion = "0.1.0"\n');
  write(root, 'apps/desktop-linux-v5/Cargo.toml', '[package]\nname = "comgu-v5-desktop"\nversion = "5.0.4"\n');
  write(root, 'apps/desktop-windows-v5/Cargo.toml', '[package]\nname = "comgu-v5-desktop"\nversion = "5.0.4"\n');
  write(root, 'native/Cargo.lock', [
    'version = 4',
    '',
    '[[package]]',
    'name = "comgu-core"',
    'version = "0.1.0"',
    'dependencies = [',
    ' "serde",',
    ']',
    '',
    '[[package]]',
    'name = "comgu-linux-core-entry"',
    'version = "0.1.0"',
    'dependencies = [',
    ' "comgu-core",',
    ' "comgu-linux-location",',
    ']',
    '',
    '[[package]]',
    'name = "comgu-linux-location"',
    'version = "0.1.0"',
    '',
    '[[package]]',
    'name = "serde"',
    'version = "1.0.230"',
    'source = "registry+https://github.com/rust-lang/crates.io-index"',
    'checksum = "' + 'a'.repeat(64) + '"',
    '',
  ].join('\n'));
  write(root, 'apps/desktop-linux-v5/Cargo.lock', [
    'version = 4',
    '',
    '[[package]]',
    'name = "comgu-linux-location"',
    'version = "0.1.0"',
    '',
    '[[package]]',
    'name = "comgu-v5-desktop"',
    'version = "5.0.4"',
    'dependencies = [',
    ' "comgu-linux-location",',
    ' "serde",',
    ']',
    '',
    '[[package]]',
    'name = "serde"',
    'version = "1.0.230"',
    'source = "registry+https://github.com/rust-lang/crates.io-index"',
    'checksum = "' + 'a'.repeat(64) + '"',
    '',
  ].join('\n'));
  write(root, 'apps/desktop-windows-v5/Cargo.lock', [
    'version = 4',
    '',
    '[[package]]',
    'name = "comgu-v5-desktop"',
    'version = "5.0.4"',
    'dependencies = [',
    ' "serde",',
    ']',
    '',
    '[[package]]',
    'name = "serde"',
    'version = "1.0.230"',
    'source = "registry+https://github.com/rust-lang/crates.io-index"',
    'checksum = "' + 'a'.repeat(64) + '"',
    '',
  ].join('\n'));
  return root;
}

try {
  caseRun('parse dependency strings', () => {
    assert.deepEqual(parseDependencyString('serde'), { name: 'serde', version: null, source: null });
    assert.deepEqual(parseDependencyString('serde 1.0.230'), { name: 'serde', version: '1.0.230', source: null });
    assert.deepEqual(
      parseDependencyString('serde 1.0.230 (registry+https://github.com/rust-lang/crates.io-index)'),
      { name: 'serde', version: '1.0.230', source: 'registry+https://github.com/rust-lang/crates.io-index' },
    );
    for (const bad of ['', 'serde 1.0.230 extra', 'serde (source)', 'serde 1.0.230 ()']) {
      assert.throws(() => parseDependencyString(bad));
    }
  });

  caseRun('parse Cargo.lock packages and dependencies', () => {
    const packages = parseCargoLock([
      'version = 4',
      '',
      '[[package]]',
      'name = "alpha"',
      'version = "1.2.3"',
      'source = "registry+https://github.com/rust-lang/crates.io-index"',
      'checksum = "' + 'b'.repeat(64) + '"',
      'dependencies = [',
      ' "beta 2.0.0",',
      ' "gamma",',
      ']',
      '',
      '[[package]]',
      'name = "beta"',
      'version = "2.0.0"',
      '',
      '[[package]]',
      'name = "gamma"',
      'version = "0.1.0"',
      '',
    ].join('\n'), 'fixture');
    assert.equal(packages.length, 3);
    assert.deepEqual(packages[0].dependencies, ['beta 2.0.0', 'gamma']);
    assert.equal(packages[0].checksum, 'b'.repeat(64));
    assert.equal(packages[1].source, null);
    for (const bad of [
      'version = 4\n',
      '[[package]]\nname = "a"\nversion = "1"\n[[package]]\nname = "a"\nversion = "1"\n',
      '[[package]]\nname = "a"\nversion = "1"\nchecksum = "zz"\n',
      '[[package]]\nname = "a"\nversion = "1"\ndependencies = [\n "b",\n',
      '[[package]]\nname = "a"\nversion = "1"\ndependencies = [\n "b" "c",\n]\n',
    ]) {
      assert.throws(() => parseCargoLock(bad, 'bad'));
    }
  });

  caseRun('deterministic UUID is version 5 and variant 8-b', () => {
    const uuid = deterministicUuid('0123456789abcdef'.repeat(4));
    assert.match(uuid, /^[0-9a-f]{8}-[0-9a-f]{4}-5[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
    assert.equal(uuid, deterministicUuid('0123456789abcdef'.repeat(4)));
    assert.notEqual(uuid, deterministicUuid('fedcba9876543210'.repeat(4)));
    assert.throws(() => deterministicUuid('short'));
  });

  caseRun('parse WXS and role contract metadata', () => {
    const wxs = parseWxs([
      '<Wix xmlns="http://schemas.microsoft.com/wix/2006/wi">',
      '  <Product Id="$(var.ProductCode)" UpgradeCode="{710B4979-2448-49B2-80FB-CC89287DA7C6}"',
      '           Name="ComGu 5" Language="1033" Version="$(var.ProductVersion)" Manufacturer="ComGu">',
      '    <File Id="V5DesktopExe" Name="ComGu5Desktop.exe" Source="ComGu5Desktop.exe" DiskId="1"/>',
      '  </Product>',
      '</Wix>',
    ].join('\n'));
    assert.deepEqual(wxs, {
      productName: 'ComGu 5',
      upgradeCode: '{710B4979-2448-49B2-80FB-CC89287DA7C6}',
      payloads: ['ComGu5Desktop.exe'],
    });
    assert.throws(() => parseWxs('<Wix></Wix>'));
    const contract = parseRoleContract({
      format: 'comgu-provisional-deb-role-metadata-v1',
      package: { provisionalName: 'comgu5', architecture: 'amd64', depends: 'libc6 (>= 2.34)' },
      archive: {
        files: [
          { role: 'desktop', path: '/usr/bin/comgu5-desktop' },
          { role: 'cua-driver', path: '/usr/bin/comgu-cua-driver' },
          ...Object.keys(providerFixture().roles).map((role,i)=>({role,path:providerFixture().files[i].path})),
          { role: 'desktop-entry', path: '/usr/share/applications/com.comgu.v5.desktop' },
        ],
      },
    });
    assert.deepEqual(contract, {
      packageName: 'comgu5',
      architecture: 'amd64',
      depends: 'libc6 (>= 2.34)',
      roles: ['cua-driver','desktop',...Object.keys(providerFixture().roles)].sort(),
      desktopEntry: 'com.comgu.v5.desktop',
    });
    assert.throws(() => parseRoleContract({
      format: 'comgu-provisional-deb-role-metadata-v1',
      package: { provisionalName: 'comgu5', architecture: 'amd64', depends: 'libc6 (>= 2.34)' },
      archive: {
        files: [
          { role: 'desktop', path: '/usr/bin/comgu5-desktop' },
          { role: 'desktop-entry', path: '/usr/share/applications/com.comgu.v5.desktop' },
        ],
      },
    }));
    assert.throws(() => parseRoleContract({
      format: 'comgu-provisional-deb-role-metadata-v1',
      package: { provisionalName: 'comgu5', architecture: 'amd64', depends: 'libc6 (>= 2.34)' },
      archive: {
        files: [
          { role: 'desktop', path: '/usr/bin/comgu5-desktop' },
          { role: 'core', path: '/usr/lib/comgu5/comgu5-core' },
          { role: 'desktop-entry', path: '/usr/share/applications/com.comgu.v5.desktop' },
        ],
      },
    }));
    assert.throws(() => parseRoleContract({ format: 'other' }));
  });

  caseRun('collect components dedupes external crates and keeps distinct workspace paths', () => {
    const root = syntheticRoot();
    try {
      const { components, dependencies } = collectComponents(root);
      const byRef = new Map(components.map((entry) => [entry['bom-ref'], entry]));
      assert.equal(components.length, 6);
      assert.ok(byRef.has('pkg:cargo/serde@1.0.230'));
      assert.ok(byRef.has('pkg:cargo/comgu-core@0.1.0?path=native%2Fcrates%2Fcomgu-core'));
      assert.ok(byRef.has('pkg:cargo/comgu-linux-location@0.1.0?path=native%2Fcrates%2Fcomgu-linux-location'));
      assert.ok(byRef.has('pkg:cargo/comgu-v5-desktop@5.0.4?path=apps%2Fdesktop-linux-v5'));
      assert.ok(byRef.has('pkg:cargo/comgu-v5-desktop@5.0.4?path=apps%2Fdesktop-windows-v5'));
      const serde = byRef.get('pkg:cargo/serde@1.0.230');
      assert.deepEqual(serde.hashes, [{ alg: 'SHA-256', content: 'a'.repeat(64) }]);
      assert.equal(serde.properties.find((p) => p.name === 'comgu:roles').value, 'core,desktop-linux,desktop-windows');
      assert.equal(
        serde.properties.find((p) => p.name === 'comgu:lockfiles').value,
        'apps/desktop-linux-v5/Cargo.lock,apps/desktop-windows-v5/Cargo.lock,native/Cargo.lock',
      );
      const location = byRef.get('pkg:cargo/comgu-linux-location@0.1.0?path=native%2Fcrates%2Fcomgu-linux-location');
      assert.equal(location.properties.find((p) => p.name === 'comgu:roles').value, 'core,desktop-linux');
      const rootRow = dependencies.find((row) => row.ref === 'comgu5');
      assert.deepEqual(rootRow.dependsOn, [
        'pkg:cargo/comgu-linux-core-entry@0.1.0?path=native%2Fcrates%2Fcomgu-linux-core-entry',
        'pkg:cargo/comgu-v5-desktop@5.0.4?path=apps%2Fdesktop-linux-v5',
        'pkg:cargo/comgu-v5-desktop@5.0.4?path=apps%2Fdesktop-windows-v5',
      ]);
      const core = dependencies.find((row) => row.ref === 'pkg:cargo/comgu-core@0.1.0?path=native%2Fcrates%2Fcomgu-core');
      assert.deepEqual(core.dependsOn, ['pkg:cargo/serde@1.0.230']);
      const first = JSON.stringify({ components, dependencies });
      const second = JSON.stringify(collectComponents(root));
      assert.equal(first, second);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  caseRun('collect components refuses missing and ambiguous dependencies', () => {
    const root = tempRoot();
    try {
      write(root, 'native/Cargo.lock', [
        'version = 4',
        '',
        '[[package]]',
        'name = "comgu-linux-core-entry"',
        'version = "0.1.0"',
        'dependencies = [',
        ' "missing",',
        ']',
        '',
      ].join('\n'));
      assert.throws(() => collectComponents(root, [{ path: 'native/Cargo.lock', role: 'core' }]));
      write(root, 'native/Cargo.lock', [
        'version = 4',
        '',
        '[[package]]',
        'name = "comgu-linux-core-entry"',
        'version = "0.1.0"',
        'dependencies = [',
        ' "dup",',
        ']',
        '',
        '[[package]]',
        'name = "dup"',
        'version = "1.0.0"',
        'source = "registry+https://github.com/rust-lang/crates.io-index"',
        '',
        '[[package]]',
        'name = "dup"',
        'version = "2.0.0"',
        'source = "registry+https://github.com/rust-lang/crates.io-index"',
        '',
      ].join('\n'));
      assert.throws(() => collectComponents(root, [{ path: 'native/Cargo.lock', role: 'core' }]));
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  caseRun('real repository SBOM is valid and deterministic', () => {
    const first = buildSbom();
    const summary = validateSbom(first);
    assert.ok(summary.components > 400);
    assert.equal(summary.dependencies, summary.components + 1);
    const text = renderSbom(first);
    assert.equal(text, renderSbom(buildSbom()));
    const byRef = new Map(first.components.map((entry) => [entry['bom-ref'], entry]));
    assert.ok(byRef.has('pkg:cargo/serde@1.0.228'));
    assert.ok(byRef.has('pkg:cargo/comgu-linux-core-entry@0.1.0?path=native%2Fcrates%2Fcomgu-linux-core-entry'));
    assert.ok(byRef.has('pkg:cargo/comgu-v5-desktop@5.0.4?path=apps%2Fdesktop-linux-v5'));
    assert.ok(byRef.has('pkg:cargo/comgu-v5-desktop@5.0.4?path=apps%2Fdesktop-windows-v5'));
    const properties = new Map(first.metadata.component.properties.map((p) => [p.name, p.value]));
    assert.equal(properties.get('comgu:linux:package'), 'comgu5');
    assert.equal(properties.get('comgu:linux:architecture'), 'amd64');
    assert.equal(properties.get('comgu:linux:roles'), ['cua-driver','desktop',...Object.keys(providerFixture().roles)].sort().join(','));
    assert.equal(properties.get('comgu:linux:desktop-entry'), 'com.comgu.v5.desktop');
    assert.equal(
      properties.get('comgu:windows:msi:source:apps/desktop-windows-v5/icons/icon.ico'),
      sha256(readFileSync(path.join(repoRoot, 'apps/desktop-windows-v5/icons/icon.ico'))),
    );
    assert.equal(
      properties.get('comgu:linux:source:apps/desktop-linux-v5/icons/icon.png'),
      sha256(readFileSync(path.join(repoRoot, 'apps/desktop-linux-v5/icons/icon.png'))),
    );
    assert.match(properties.get('comgu:linux:depends'), /^libc6 \(>= 2\.39\), .*libwebkit2gtk-4\.1-0 \(>= 2\.39\.91\)$/);
    assert.equal(properties.get('comgu:windows:msi:product'), 'ComGu 5');
    assert.equal(properties.get('comgu:windows:msi:upgrade-code'), '{710B4979-2448-49B2-80FB-CC89287DA7C6}');
    assert.equal(properties.get('comgu:windows:msi:payloads'), ['ComGu5Desktop.exe','comgu-cua-driver.exe',...providerComponents(repoRoot,'windows-amd64').map(c=>c.name)].sort().join(','));
    assert.equal(
      properties.get('comgu:windows:msi:source:native/packaging/windows-v5/ComGu5.wxs'),
      sha256(readFileSync(path.join(repoRoot, 'native/packaging/windows-v5/ComGu5.wxs'))),
    );
    assert.equal(
      properties.get('comgu:linux:source:native/packaging/linux-v5/ubuntu24-amd64/control.in'),
      sha256(readFileSync(path.join(repoRoot, 'native/packaging/linux-v5/ubuntu24-amd64/control.in'))),
    );
  });

  caseRun('packaging metadata accepts deb receipt and MSI identity', () => {
    const receipt = {
      format: 'comgu5-deb-build-receipt-v1',
      package: 'comgu5',
      version: '5.0.4',
      depends: 'libc6 (>= 2.34), libgcc-s1 (>= 4.2)',
      roles: {desktop:{}, 'cua-driver':{},...providerFixture().roles},files:providerFixture().files,
      deb: { sha256: 'c'.repeat(64), bytes: 123456 },
    };
    const properties = new Map(
      buildPackagingMetadata(repoRoot, {
        debReceipt: receipt,
        msiSha256: 'd'.repeat(64),
        msiBytes: 654321,
      }).map((p) => [p.name, p.value]),
    );
    assert.equal(properties.get('comgu:linux:depends'), 'libc6 (>= 2.34), libgcc-s1 (>= 4.2)');
    assert.equal(properties.get('comgu:linux:deb:sha256'), 'c'.repeat(64));
    assert.equal(properties.get('comgu:linux:deb:bytes'), '123456');
    assert.equal(properties.get('comgu:windows:msi:sha256'), 'd'.repeat(64));
    assert.equal(properties.get('comgu:windows:msi:bytes'), '654321');
    const {components: linux} = buildSbom({root:repoRoot,debReceipt:receipt});
    assert.equal(linux.filter(c=>c.type==='file').length,4);
    assert.ok(linux.filter(c=>c.type==='file').every(c=>c.purl.endsWith('platform=linux-amd64')));
    assert.throws(()=>buildPackagingMetadata(repoRoot,{debReceipt:{...receipt,files:receipt.files.slice(1)}}), /provider receipt/);
    assert.throws(()=>buildPackagingMetadata(repoRoot,{debReceipt:{...receipt,roles:{...receipt.roles,'openai-client':{...receipt.roles['openai-client'],bytes:1}}}}), /provider receipt/);
    assert.throws(() => buildPackagingMetadata(repoRoot, { debReceipt: { ...receipt, format: 'bad' } }));
    assert.throws(() => buildPackagingMetadata(repoRoot, { msiSha256: 'd'.repeat(64) }));
    assert.throws(() => buildPackagingMetadata(repoRoot, { msiSha256: 'short', msiBytes: 1 }));
  });

  caseRun('CLI check mode and drift detection', () => {
    const root = tempRoot();
    try {
      const out = path.join(root, 'comgu5.cdx.json');
      const self = runCli(['--check']);
      assert.equal(self.status, 0, self.stderr);
      assert.match(self.stdout, /^SBOM check passed: components=\d+ dependencies=\d+ sha256=[0-9a-f]{64}\n$/);
      const written = runCli(['--out', out]);
      assert.equal(written.status, 0, written.stderr);
      const checked = runCli(['--out', out, '--check']);
      assert.equal(checked.status, 0, checked.stderr);
      assert.match(checked.stdout, /^SBOM check passed: /);
      const original = readFileSync(out, 'utf8');
      writeFileSync(out, original.replace('"ComGu 5"', '"ComGu 6"'), 'utf8');
      const drifted = runCli(['--out', out, '--check']);
      assert.equal(drifted.status, 1);
      assert.match(drifted.stderr, /SBOM check failed/);
      const receipt = path.join(root, 'receipt.json');
      writeFileSync(receipt, JSON.stringify({
        format: 'comgu5-deb-build-receipt-v1',
        package: 'comgu5',
        version: '5.0.4',
        depends: 'libc6 (>= 2.34), libgcc-s1 (>= 4.2)',
        roles:{desktop:{},'cua-driver':{},...providerFixture().roles},files:providerFixture().files,
        deb: { sha256: 'e'.repeat(64), bytes: 222 },
      }), 'utf8');
      const wired = runCli([
        '--out', out, '--deb-receipt', receipt,
        '--msi-sha256', 'f'.repeat(64), '--msi-bytes', '333',
      ]);
      assert.equal(wired.status, 0, wired.stderr);
      const bom = JSON.parse(readFileSync(out, 'utf8'));
      const properties = new Map(bom.metadata.component.properties.map((p) => [p.name, p.value]));
      assert.equal(properties.get('comgu:linux:depends'), 'libc6 (>= 2.34), libgcc-s1 (>= 4.2)');
      assert.equal(properties.get('comgu:linux:deb:sha256'), 'e'.repeat(64));
      assert.equal(properties.get('comgu:linux:deb:bytes'), '222');
      assert.equal(properties.get('comgu:windows:msi:sha256'), 'f'.repeat(64));
      assert.equal(properties.get('comgu:windows:msi:bytes'), '333');
      const badReceipt = path.join(root, 'bad-receipt.json');
      writeFileSync(badReceipt, JSON.stringify({
        format: 'comgu5-deb-build-receipt-v1',
        package: 'comgu5',
        version: '9.9.9',
        depends: 'libc6',
        roles:{desktop:{},'cua-driver':{},...providerFixture().roles},files:providerFixture().files,
        deb: { sha256: 'e'.repeat(64), bytes: 222 },
      }), 'utf8');
      assert.equal(runCli(['--deb-receipt', badReceipt]).status, 1);
      assert.equal(runCli(['--msi-sha256', 'f'.repeat(64)]).status, 1);
      assert.equal(runCli(['--unknown']).status, 1);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  caseRun('generator source uses only local filesystem and crypto modules', () => {
    const source = readFileSync(generator, 'utf8');
    for (const item of [
      "from 'node:crypto'",
      "from 'node:fs'",
      "from 'node:path'",
      "from 'node:url'",
      'native/Cargo.lock',
      'apps/desktop-linux-v5/Cargo.lock',
      'apps/desktop-windows-v5/Cargo.lock',
      'role_contract.json',
      'ComGu5.wxs',
    ]) {
      assert.ok(source.includes(item), item);
    }
    for (const item of [
      'http://',
      'fetch(',
      'node:http',
      'node:https',
      'node:net',
      'child_process',
      'XMLHttpRequest',
      'http.request',
      'https.request',
    ]) {
      assert.ok(!source.includes(item), item);
    }
  });

  console.log(`SBOM_TESTS_PASS ${passed.length} cases`);
  for (const name of passed) console.log(`  ok ${name}`);
} catch (error) {
  console.error('SBOM_TESTS_FAIL');
  console.error(error);
  process.exitCode = 1;
}
