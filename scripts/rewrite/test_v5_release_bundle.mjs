// Pure local tests for scripts/rewrite/v5-release-bundle.mjs.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { BundleError, assembleBundle } from './v5-release-bundle.mjs';

const scriptPath = fileURLToPath(new URL('./v5-release-bundle.mjs', import.meta.url));
const tempBase = process.env.TMP || process.env.TEMP || os.tmpdir();
const roots = [];
const passed = [];

function sha256(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

function tempRoot(label) {
  const root = mkdtempSync(path.join(tempBase, `comgu-bundle-${label}-`));
  roots.push(root);
  return root;
}

function write(root, relative, data) {
  const target = path.join(root, relative);
  mkdirSync(path.dirname(target), { recursive: true });
  writeFileSync(target, data);
}

function fixture(label) {
  const root = tempRoot(label);
  const downloaded = path.join(root, 'downloaded');
  const msi = Buffer.from('fixture-msi-bytes');
  const deb = Buffer.from('fixture-deb-bytes');
  const msiSha = sha256(msi);
  const debSha = sha256(deb);
  const windows = path.join(downloaded, 'comgu5-windows-x64-msi');
  const linux = path.join(downloaded, 'comgu5-linux-x64-deb');
  const macos = path.join(downloaded, 'comgu5-macos-arm64-not-run');
  const windowsSbom = {
    bomFormat: 'CycloneDX',
    specVersion: '1.5',
    version: 1,
    metadata: {
      component: {
        'bom-ref': 'comgu5',
        name: 'comgu5',
        properties: [
          { name: 'comgu:windows:msi:bytes', value: String(msi.length) },
          { name: 'comgu:windows:msi:sha256', value: msiSha },
        ],
      },
    },
  };
  const linuxSbom = {
    bomFormat: 'CycloneDX',
    specVersion: '1.5',
    version: 1,
    metadata: {
      component: {
        'bom-ref': 'comgu5',
        name: 'comgu5',
        properties: [
          { name: 'comgu:linux:deb:bytes', value: String(deb.length) },
          { name: 'comgu:linux:deb:sha256', value: debSha },
        ],
      },
    },
  };
  const receipt = {
    format: 'comgu5-deb-build-receipt-v1',
    package: 'comgu5',
    version: '5.0.0',
    architecture: 'amd64',
    roles: {
      desktop: { bytes: 111, sha256: '1'.repeat(64) },
      'cua-driver': { bytes: 222, sha256: '2'.repeat(64) },
    },
    files: [
      { path: '/usr/bin/comgu5-desktop' },
      { path: '/usr/bin/comgu-cua-driver' },
      { path: '/usr/share/applications/com.comgu.v5.desktop' },
      { path: '/usr/share/doc/comgu5/copyright' },
    ],
    deb: { sha256: debSha, bytes: deb.length },
  };
  const windowsSbomBytes = Buffer.from(`${JSON.stringify(windowsSbom, null, 2)}\n`);
  const linuxSbomBytes = Buffer.from(`${JSON.stringify(linuxSbom, null, 2)}\n`);
  const receiptBytes = Buffer.from(`${JSON.stringify(receipt, null, 2)}\n`);
  const log = [
    `Product role binding desktop_bytes=5678 desktop_sha256=${'b'.repeat(64)}`,
    `Product role binding cua_driver_bytes=9012 cua_driver_sha256=${'c'.repeat(64)}`,
    `PRODUCT_MSI_STATIC_PASS msi_bytes=${msi.length} msi_sha256=${msiSha} role_count=2 ICE=NOT_RUN install=NOT_RUN app_pair=NOT_RUN`,
    '',
  ].join('\r\n');
  write(windows, 'ComGu5.msi', msi);
  write(windows, 'ComGu5.msi.sha256', `${msiSha}  ComGu5.msi\n`);
  write(windows, 'comgu5-windows-x64.cdx.json', windowsSbomBytes);
  write(windows, 'SHA256SUMS.windows-x64', `${msiSha}  ComGu5.msi\n${sha256(windowsSbomBytes)}  comgu5-windows-x64.cdx.json\n`);
  write(windows, 'comgu5-msi-prototype.log', log);
  write(linux, 'comgu5_5.0.0_amd64.deb', deb);
  write(linux, 'comgu5_5.0.0_amd64.deb.sha256', `${debSha}  comgu5_5.0.0_amd64.deb\n`);
  write(linux, 'comgu5-linux-x64.cdx.json', linuxSbomBytes);
  write(linux, 'comgu5_5.0.0_amd64.receipt.json', receiptBytes);
  write(
    linux,
    'SHA256SUMS.linux-x64',
    `${debSha}  comgu5_5.0.0_amd64.deb\n${sha256(linuxSbomBytes)}  comgu5-linux-x64.cdx.json\n${sha256(receiptBytes)}  comgu5_5.0.0_amd64.receipt.json\n`,
  );
  write(macos, 'NOT_RUN-macos-arm64.txt', 'NOT_RUN: macOS arm64 packaging\nmacOS is Core-only V1.\n');
  const notes = path.join(root, 'RELEASE_NOTES_V5.md');
  write(root, 'RELEASE_NOTES_V5.md', '# ComGu 5.0.0 draft\n\nDraft notes.\n');
  return {
    root,
    downloaded,
    notes,
    outDir: path.join(root, 'dist'),
    options: {
      downloaded,
      notes,
      tag: 'comgu5-5.0.0-draft',
      sha: 'c'.repeat(40),
      runId: '123456',
      runUrl: 'https://github.com/Tanaboonnnnn/Com-gu/actions/runs/123456',
      outDir: path.join(root, 'dist'),
    },
    msi,
    deb,
    msiSha,
    debSha,
  };
}

function expectRefusal(name, mutate, pattern) {
  const f = fixture(name);
  mutate(f);
  try {
    assembleBundle(f.options);
  } catch (error) {
    if (error instanceof BundleError && pattern.test(error.message)) {
      passed.push(name);
      return;
    }
    throw error;
  }
  throw new Error(`${name}: invalid bundle accepted`);
}

function expectSuccess(name, mutate = () => {}) {
  const f = fixture(name);
  mutate(f);
  const result = assembleBundle(f.options);
  if (result.assets.length !== 6) throw new Error(`${name}: expected six assets`);
  const sums = readFileSync(path.join(f.outDir, 'SHA256SUMS.txt'), 'utf8');
  const lines = sums.trimEnd().split('\n');
  if (lines.length !== 6) throw new Error(`${name}: expected six checksum lines`);
  for (const line of lines) {
    const match = /^([a-f0-9]{64})  ([A-Za-z0-9][A-Za-z0-9._-]+)$/.exec(line);
    if (!match) throw new Error(`${name}: malformed checksum line`);
    const bytes = readFileSync(path.join(f.outDir, match[2]));
    if (sha256(bytes) !== match[1]) throw new Error(`${name}: checksum mismatch for ${match[2]}`);
  }
  const body = readFileSync(path.join(f.outDir, 'release-body.md'), 'utf8');
  if (
    !body.includes('# ComGu 5.0.0 draft') ||
    !body.includes('## Build record (generated by v5-release.yml)') ||
    !body.includes(
      `- Release tag: \`${f.options.tag}\` (created as a draft by this workflow; publishing is a manual owner step)`,
    )
  ) {
    throw new Error(`${name}: release body missing sections`);
  }
  if (body.includes('Draft build record') || body.includes('Draft release tag') || body.includes('draft only')) {
    throw new Error(`${name}: release body still contains draft wording`);
  }
  if (!body.includes('macOS arm64: NOT_RUN') || !body.includes(f.msiSha) || !body.includes(f.debSha)) {
    throw new Error(`${name}: release body missing build record facts`);
  }
  passed.push(name);
  return { f, result, sums, body };
}

try {
  const first = expectSuccess('valid bundle');
  const second = expectSuccess('valid bundle repeat');
  if (first.sums !== second.sums || first.body !== second.body) {
    throw new Error('bundle output is not deterministic');
  }
  passed.push('deterministic output');

  expectRefusal('tag starting with v refused', (f) => {
    f.options.tag = 'v5.0.0-draft';
  }, /must not start with v/);
  expectRefusal('malformed tag refused', (f) => {
    f.options.tag = 'Bad Tag';
  }, /release tag shape/);
  expectRefusal('msi checksum mismatch refused', (f) => {
    writeFileSync(path.join(f.downloaded, 'comgu5-windows-x64-msi', 'ComGu5.msi'), Buffer.from('tampered-msi'));
  }, /does not match the MSI/);
  expectRefusal('deb receipt mismatch refused', (f) => {
    const dir = path.join(f.downloaded, 'comgu5-linux-x64-deb');
    const receiptPath = path.join(dir, 'comgu5_5.0.0_amd64.receipt.json');
    const receipt = JSON.parse(readFileSync(receiptPath, 'utf8'));
    receipt.deb.sha256 = 'd'.repeat(64);
    const receiptBytes = Buffer.from(`${JSON.stringify(receipt, null, 2)}\n`);
    writeFileSync(receiptPath, receiptBytes);
    const sbomBytes = readFileSync(path.join(dir, 'comgu5-linux-x64.cdx.json'));
    writeFileSync(
      path.join(dir, 'SHA256SUMS.linux-x64'),
      `${f.debSha}  comgu5_5.0.0_amd64.deb\n${sha256(sbomBytes)}  comgu5-linux-x64.cdx.json\n${sha256(receiptBytes)}  comgu5_5.0.0_amd64.receipt.json\n`,
    );
  }, /does not match the \.deb/);
  expectRefusal('sbom property mismatch refused', (f) => {
    const dir = path.join(f.downloaded, 'comgu5-windows-x64-msi');
    const sbomPath = path.join(dir, 'comgu5-windows-x64.cdx.json');
    const sbom = JSON.parse(readFileSync(sbomPath, 'utf8'));
    sbom.metadata.component.properties = sbom.metadata.component.properties.filter(
      (property) => property.name !== 'comgu:windows:msi:sha256',
    );
    const sbomBytes = Buffer.from(`${JSON.stringify(sbom, null, 2)}\n`);
    writeFileSync(sbomPath, sbomBytes);
    writeFileSync(
      path.join(dir, 'SHA256SUMS.windows-x64'),
      `${f.msiSha}  ComGu5.msi\n${sha256(sbomBytes)}  comgu5-windows-x64.cdx.json\n`,
    );
  }, /property comgu:windows:msi:sha256/);
  expectRefusal('prototype log mismatch refused', (f) => {
    const logPath = path.join(f.downloaded, 'comgu5-windows-x64-msi', 'comgu5-msi-prototype.log');
    writeFileSync(logPath, 'PRODUCT_MSI_STATIC_PASS msi_bytes=1 msi_sha256=' + 'e'.repeat(64) + ' role_count=2 ICE=NOT_RUN install=NOT_RUN app_pair=NOT_RUN\n');
  }, /prototype log/);
  expectRefusal('three-role prototype log refused', (f) => {
    const logPath = path.join(f.downloaded, 'comgu5-windows-x64-msi', 'comgu5-msi-prototype.log');
    writeFileSync(
      logPath,
      [
        `Product role binding desktop_bytes=5678 desktop_sha256=${'b'.repeat(64)}`,
        `Product role binding cua_driver_bytes=9012 cua_driver_sha256=${'c'.repeat(64)}`,
        `PRODUCT_MSI_STATIC_PASS msi_bytes=${f.msi.length} msi_sha256=${f.msiSha} role_count=3 ICE=NOT_RUN install=NOT_RUN app_pair=NOT_RUN`,
        '',
      ].join('\n'),
    );
  }, /PRODUCT_MSI_STATIC_PASS/);
  expectRefusal('prototype log missing role binding refused', (f) => {
    const logPath = path.join(f.downloaded, 'comgu5-windows-x64-msi', 'comgu5-msi-prototype.log');
    writeFileSync(
      logPath,
      `PRODUCT_MSI_STATIC_PASS msi_bytes=${f.msi.length} msi_sha256=${f.msiSha} role_count=2 ICE=NOT_RUN install=NOT_RUN app_pair=NOT_RUN\n`,
    );
  }, /role binding/);
  expectRefusal('prototype log missing cua_driver binding refused', (f) => {
    const logPath = path.join(f.downloaded, 'comgu5-windows-x64-msi', 'comgu5-msi-prototype.log');
    writeFileSync(
      logPath,
      [
        `Product role binding desktop_bytes=5678 desktop_sha256=${'b'.repeat(64)}`,
        `PRODUCT_MSI_STATIC_PASS msi_bytes=${f.msi.length} msi_sha256=${f.msiSha} role_count=2 ICE=NOT_RUN install=NOT_RUN app_pair=NOT_RUN`,
        '',
      ].join('\n'),
    );
  }, /cua_driver role binding/);
  expectRefusal('deb receipt missing cua-driver role refused', (f) => {
    const dir = path.join(f.downloaded, 'comgu5-linux-x64-deb');
    const receiptPath = path.join(dir, 'comgu5_5.0.0_amd64.receipt.json');
    const receipt = JSON.parse(readFileSync(receiptPath, 'utf8'));
    delete receipt.roles['cua-driver'];
    const receiptBytes = Buffer.from(`${JSON.stringify(receipt, null, 2)}\n`);
    writeFileSync(receiptPath, receiptBytes);
    const sbomBytes = readFileSync(path.join(dir, 'comgu5-linux-x64.cdx.json'));
    writeFileSync(
      path.join(dir, 'SHA256SUMS.linux-x64'),
      `${f.debSha}  comgu5_5.0.0_amd64.deb\n${sha256(sbomBytes)}  comgu5-linux-x64.cdx.json\n${sha256(receiptBytes)}  comgu5_5.0.0_amd64.receipt.json\n`,
    );
  }, /desktop and cua-driver roles/);
  expectRefusal('missing macos record refused', (f) => {
    rmSync(path.join(f.downloaded, 'comgu5-macos-arm64-not-run', 'NOT_RUN-macos-arm64.txt'));
  }, /unexpected member set/);
  expectRefusal('extra artifact directory refused', (f) => {
    mkdirSync(path.join(f.downloaded, 'unexpected-artifact'));
  }, /unexpected member set/);
  expectRefusal('directory in place of artifact refused', (f) => {
    const target = path.join(f.downloaded, 'comgu5-windows-x64-msi', 'ComGu5.msi');
    rmSync(target);
    mkdirSync(target);
  }, /not a regular file/);
  expectRefusal('crlf notes refused', (f) => {
    writeFileSync(f.notes, '# ComGu 5.0.0 draft\r\n\r\nDraft notes.\r\n');
  }, /LF-only/);
  expectRefusal('non-empty out dir refused', (f) => {
    mkdirSync(f.outDir, { recursive: true });
    writeFileSync(path.join(f.outDir, 'stale.txt'), 'stale');
  }, /out-dir is not empty/);

  const cli = fixture('cli');
  const ok = spawnSync(
    process.execPath,
    [
      scriptPath,
      '--downloaded', cli.downloaded,
      '--notes', cli.notes,
      '--tag', cli.options.tag,
      '--sha', cli.options.sha,
      '--run-id', cli.options.runId,
      '--run-url', cli.options.runUrl,
      '--out-dir', cli.outDir,
    ],
    { encoding: 'utf8' },
  );
  if (ok.status !== 0 || !/^V5_RELEASE_BUNDLE_OK assets=6 sha256sums=[a-f0-9]{64} body=[a-f0-9]{64}\n$/.test(ok.stdout)) {
    throw new Error(`cli success failed: ${ok.status} ${ok.stdout} ${ok.stderr}`);
  }
  passed.push('cli success');
  const bad = spawnSync(
    process.execPath,
    [
      scriptPath,
      '--downloaded', cli.downloaded,
      '--notes', cli.notes,
      '--tag', 'v5.0.0',
      '--sha', cli.options.sha,
      '--run-id', cli.options.runId,
      '--run-url', cli.options.runUrl,
      '--out-dir', path.join(cli.root, 'dist-bad'),
    ],
    { encoding: 'utf8' },
  );
  if (bad.status !== 1 || !/^V5_RELEASE_BUNDLE_REFUSED: /.test(bad.stderr)) {
    throw new Error(`cli refusal failed: ${bad.status} ${bad.stdout} ${bad.stderr}`);
  }
  passed.push('cli refusal');
  const help = spawnSync(process.execPath, [scriptPath, '--help'], { encoding: 'utf8' });
  if (help.status !== 0 || !help.stdout.includes('never publishes')) {
    throw new Error('cli help failed');
  }
  passed.push('cli help');

  console.log(`V5_RELEASE_BUNDLE_TESTS_PASS ${passed.length} cases`);
  for (const name of passed) console.log(`  ok ${name}`);
} finally {
  for (const root of roots) rmSync(root, { recursive: true, force: true });
}
