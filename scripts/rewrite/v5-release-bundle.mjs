// Assemble the ComGu 5 draft release bundle from downloaded workflow artifacts.
// Reads only local files; never uses the network and never publishes a release.
import { createHash } from 'node:crypto';
import {
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { providerComponents, verifyProviderReceipt } from './generate-sbom.mjs';
const sourceRoot=path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');

const SHA256 = /^[a-f0-9]{64}$/;
const TAG = /^[a-z0-9][a-z0-9._-]{0,99}$/;
const COMMIT = /^[a-f0-9]{40}$/;
const RUN_ID = /^[1-9][0-9]{0,19}$/;
const RUN_URL = /^https:\/\/[A-Za-z0-9.-]+\/[A-Za-z0-9._~/-]+$/;
const MAX_MSI = 65 * 1024 * 1024;
const MAX_DEB = 300 * 1024 * 1024;
const MAX_TEXT = 16 * 1024 * 1024;
const MAX_LOG = 1024 * 1024;
const MAX_NOTES = 1024 * 1024;

const ARTIFACTS = {
  windows: {
    dir: 'comgu5-windows-x64-msi',
    files: [
      'ComGu5.msi',
      'ComGu5.msi.sha256',
      'ComGu-CLI-windows-x64.zip',
      'comgu5-windows-x64.cdx.json',
      'SHA256SUMS.windows-x64',
      'comgu5-msi-prototype.log',
    ],
  },
  linux: {
    dir: 'comgu5-linux-x64-deb',
    files: [
      'comgu5_5.0.4_amd64.deb',
      'comgu5_5.0.4_amd64.deb.sha256',
      'ComGu-CLI-linux-x64.tar.gz',
      'comgu5-linux-x64.cdx.json',
      'comgu5_5.0.4_amd64.receipt.json',
      'SHA256SUMS.linux-x64',
    ],
  },
};

const RELEASE_ASSETS = [
  'ComGu-CLI-windows-x64.zip',
  'ComGu-CLI-linux-x64.tar.gz',
  'ComGu5.msi',
  'SHA256SUMS.txt',
  'comgu5-linux-x64.cdx.json',
  'comgu5-windows-x64.cdx.json',
  'comgu5_5.0.4_amd64.deb',
  'comgu5_5.0.4_amd64.receipt.json',
];

export class BundleError extends Error {}

function refuse(message) {
  throw new BundleError(message);
}

export function sha256(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

function readRegular(root, relative, max) {
  const absolute = path.join(root, relative);
  let stat;
  try {
    stat = lstatSync(absolute);
  } catch {
    refuse(`missing artifact file: ${relative}`);
  }
  if (!stat.isFile() || stat.isSymbolicLink()) {
    refuse(`artifact is not a regular file: ${relative}`);
  }
  if (stat.size <= 0 || stat.size > max) {
    refuse(`artifact extent outside bounds: ${relative}`);
  }
  return readFileSync(absolute);
}

function listDirectory(root, label) {
  let stat;
  try {
    stat = lstatSync(root);
  } catch {
    refuse(`missing directory: ${label}`);
  }
  if (!stat.isDirectory() || stat.isSymbolicLink()) {
    refuse(`not an ordinary directory: ${label}`);
  }
  return readdirSync(root).sort();
}

function expectExact(names, expected, label) {
  const sorted = [...expected].sort();
  const actual = [...names].sort();
  if (actual.length !== sorted.length || actual.some((name, index) => name !== sorted[index])) {
    refuse(`${label}: unexpected member set`);
  }
}

function parseSums(text, label) {
  if (text.includes('\r') || !text.endsWith('\n')) refuse(`${label}: malformed line endings`);
  const entries = new Map();
  for (const line of text.slice(0, -1).split('\n')) {
    const match = /^([a-f0-9]{64})  ([A-Za-z0-9][A-Za-z0-9._-]{0,127})$/.exec(line);
    if (!match) refuse(`${label}: malformed checksum line`);
    if (entries.has(match[2])) refuse(`${label}: duplicate checksum entry`);
    entries.set(match[2], match[1]);
  }
  if (entries.size === 0) refuse(`${label}: empty checksum file`);
  return entries;
}

function verifySums(root, relative, expectedNames, maxFor) {
  const entries = parseSums(readRegular(root, relative, MAX_TEXT).toString('utf8'), relative);
  expectExact([...entries.keys()], expectedNames, relative);
  for (const name of expectedNames) {
    const actual = sha256(readRegular(root, name, maxFor(name)));
    if (entries.get(name) !== actual) refuse(`${relative}: checksum mismatch for ${name}`);
  }
  return entries;
}

function verifySbom(bytes, label, expectedProperties) {
  let bom;
  try {
    bom = JSON.parse(bytes.toString('utf8'));
  } catch {
    refuse(`${label}: invalid JSON`);
  }
  if (bom?.bomFormat !== 'CycloneDX' || bom?.specVersion !== '1.5' || bom?.version !== 1) {
    refuse(`${label}: unexpected SBOM header`);
  }
  const platform=label==='linux SBOM'?'linux-amd64':'windows-amd64';
  const providerFiles=(bom.components || []).filter(c=>c?.purl?.startsWith('pkg:generic/comgu-openai-provider/'));
  const wanted=providerComponents(sourceRoot,platform);
  if(providerFiles.length !== wanted.length || wanted.some(c=>!providerFiles.some(actual=>actual['bom-ref']===c.purl && actual.name===c.name && actual.type==='file' && actual.version===c.version && actual.hashes?.length===1 && actual.hashes[0].alg==='SHA-256' && actual.hashes[0].content===c.hashes[0].content && c.properties.every(p=>actual.properties?.some(a=>a.name===p.name && a.value===p.value))))) refuse(label+': provider component identity');
  const component = bom?.metadata?.component;
  if (
    !component ||
    component['bom-ref'] !== 'comgu5' ||
    component.name !== 'comgu5' ||
    !Array.isArray(component.properties)
  ) {
    refuse(`${label}: missing comgu5 metadata component`);
  }
  const properties = new Map();
  for (const property of component.properties) {
    if (!property || typeof property.name !== 'string' || typeof property.value !== 'string') {
      refuse(`${label}: malformed property`);
    }
    properties.set(property.name, property.value);
  }
  for (const [name, value] of Object.entries(expectedProperties)) {
    if (properties.get(name) !== value) {
      refuse(`${label}: property ${name} does not match the artifact`);
    }
  }
}

function verifyPrototypeLog(bytes, msiBytes, msiSha256) {
  const text = bytes.toString('utf8').replace(/\r\n/g, '\n');
  const lines = text.split('\n');
  const pass = lines.filter((line) =>
    /^PRODUCT_MSI_STATIC_PASS msi_bytes=[1-9][0-9]{0,8} msi_sha256=[a-f0-9]{64} role_count=6 ICE=NOT_RUN install=NOT_RUN app_pair=NOT_RUN$/.test(
      line,
    ),
  );
  if (pass.length !== 1) refuse('prototype log: expected exactly one PRODUCT_MSI_STATIC_PASS line');
  const expected = `PRODUCT_MSI_STATIC_PASS msi_bytes=${msiBytes} msi_sha256=${msiSha256} role_count=6 ICE=NOT_RUN install=NOT_RUN app_pair=NOT_RUN`;
  if (pass[0] !== expected) refuse('prototype log: readback identity differs from the MSI');
  const bindings = lines.filter((line) =>
    /^Product role binding desktop_bytes=[1-9][0-9]{2,8} desktop_sha256=[a-f0-9]{64}$/.test(
      line,
    ),
  );
  if (bindings.length !== 1) refuse('prototype log: expected exactly one desktop role binding line');
  const cuaBindings = lines.filter((line) =>
    /^Product role binding cua_driver_bytes=[1-9][0-9]{2,8} cua_driver_sha256=[a-f0-9]{64}$/.test(
      line,
    ),
  );
  if (cuaBindings.length !== 1) refuse('prototype log: expected exactly one cua_driver role binding line');
  const expectedProvider = [
    'Product provider binding file=tunnel-client.exe bytes=21031936 sha256=6649169733686805ca16cccd91774594d0c017fd729c37ad4ce1cd18323d9ae8',
    'Product provider binding file=cloudflared.exe bytes=39072256 sha256=c8405b5b4b92d2529202aeca634a3aa6ecdaa231f42238293e4a8a755bd6c1ff',
    'Product provider binding file=cloudflared-manifest.json bytes=1038 sha256=149c1b5c0095ffab41c3986d620ca18c35373e05c5b6ca0bea88ac19f6d4a7a5',
    'Product provider binding file=openai-provider-notices.txt bytes=257318 sha256=8f98d21709c814d1ad8ef8dbd68dae9cc2927f5078bd12f80a957ec102d48854',
  ];
  const providerBindings = lines.filter(line => line.startsWith('Product provider binding '));
  if (providerBindings.length !== expectedProvider.length ||
      !expectedProvider.every(line => providerBindings.includes(line))) {
    refuse('prototype log: pinned provider role bindings differ');
  }
}

function renderBody(notesText, record) {
  const rows = record.assets
    .map((asset) => `| \`${asset.name}\` | ${asset.bytes} | \`${asset.sha256}\` |`)
    .join('\n');
  const notes = notesText.endsWith('\n') ? notesText : `${notesText}\n`;
  return `${notes}
---

## Build record (generated by v5-release.yml)

- Release tag: \`${record.tag}\` (created as a draft by this workflow; publishing is a manual owner step)
- Source commit: \`${record.sha}\`
- Workflow run: ${record.runUrl}

| Asset | Bytes | SHA-256 |
| --- | ---: | --- |
${rows}
`;
}

export function assembleBundle(options) {
  const { downloaded, notes, tag, sha, runId, runUrl, outDir } = options;
  if (typeof tag !== 'string' || !TAG.test(tag)) refuse('release tag shape');
  if (tag.startsWith('v')) {
    refuse('release tag must not start with v (v* tags trigger the v4 publish workflow)');
  }
  if (typeof sha !== 'string' || !COMMIT.test(sha)) refuse('source commit shape');
  if (typeof runId !== 'string' || !RUN_ID.test(runId)) refuse('run id shape');
  if (typeof runUrl !== 'string' || !RUN_URL.test(runUrl)) refuse('run url shape');

  expectExact(listDirectory(downloaded, 'downloaded'), Object.values(ARTIFACTS).map((a) => a.dir), 'downloaded');
  for (const artifact of Object.values(ARTIFACTS)) {
    expectExact(listDirectory(path.join(downloaded, artifact.dir), artifact.dir), artifact.files, artifact.dir);
  }

  const windows = path.join(downloaded, ARTIFACTS.windows.dir);
  const linux = path.join(downloaded, ARTIFACTS.linux.dir);

  const msi = readRegular(windows, 'ComGu5.msi', MAX_MSI);
  const msiSha256 = sha256(msi);
  const msiSum = readRegular(windows, 'ComGu5.msi.sha256', MAX_TEXT).toString('utf8');
  if (msiSum !== `${msiSha256}  ComGu5.msi\n`) refuse('ComGu5.msi.sha256 does not match the MSI');
  verifySums(windows, 'SHA256SUMS.windows-x64', ['ComGu5.msi', 'comgu5-windows-x64.cdx.json', 'ComGu-CLI-windows-x64.zip'], (name) =>
    (name.endsWith('.msi') || name.startsWith('ComGu-CLI-')) ? MAX_MSI : MAX_TEXT,
  );
  const windowsCli = readRegular(windows, 'ComGu-CLI-windows-x64.zip', MAX_MSI);
  verifySbom(readRegular(windows, 'comgu5-windows-x64.cdx.json', MAX_TEXT), 'windows SBOM', {
    'comgu:cli:sha256': sha256(windowsCli),
    'comgu:cli:bytes': String(windowsCli.length),
    'comgu:windows:msi:sha256': msiSha256,
    'comgu:windows:msi:bytes': String(msi.length),
  });
  verifyPrototypeLog(readRegular(windows, 'comgu5-msi-prototype.log', MAX_LOG), msi.length, msiSha256);

  const deb = readRegular(linux, 'comgu5_5.0.4_amd64.deb', MAX_DEB);
  const debSha256 = sha256(deb);
  const debSum = readRegular(linux, 'comgu5_5.0.4_amd64.deb.sha256', MAX_TEXT).toString('utf8');
  if (debSum !== `${debSha256}  comgu5_5.0.4_amd64.deb\n`) {
    refuse('comgu5_5.0.4_amd64.deb.sha256 does not match the .deb');
  }
  verifySums(
    linux,
    'SHA256SUMS.linux-x64',
    ['comgu5_5.0.4_amd64.deb', 'ComGu-CLI-linux-x64.tar.gz', 'comgu5-linux-x64.cdx.json', 'comgu5_5.0.4_amd64.receipt.json'],
    (name) => (name.endsWith('.deb') ? MAX_DEB : name.startsWith('ComGu-CLI-') ? MAX_MSI : MAX_TEXT),
  );
  let receipt;
  try {
    receipt = JSON.parse(readRegular(linux, 'comgu5_5.0.4_amd64.receipt.json', MAX_TEXT).toString('utf8'));
  } catch (error) {
    if (error instanceof BundleError) throw error;
    refuse('deb receipt: invalid JSON');
  }
  if (
    receipt?.format !== 'comgu5-deb-build-receipt-v1' ||
    receipt?.package !== 'comgu5' ||
    receipt?.version !== '5.0.4' ||
    receipt?.architecture !== 'amd64' ||
    receipt?.deb?.sha256 !== debSha256 ||
    receipt?.deb?.bytes !== deb.length
  ) {
    refuse('deb receipt does not match the .deb');
  }
  const receiptPaths = new Set(
    Array.isArray(receipt?.files) ? receipt.files.map((entry) => entry?.path) : [],
  );
  if (
    !receipt?.roles ||
    typeof receipt.roles !== 'object' ||
    !Object.hasOwn(receipt.roles, 'desktop') ||
    !Object.hasOwn(receipt.roles, 'cua-driver') ||
    !receiptPaths.has('/usr/bin/comgu5-desktop') ||
    !receiptPaths.has('/usr/bin/comgu-cua-driver') ||
    !receipt.files.some((entry) =>
      entry?.path === '/usr/share/icons/hicolor/256x256/apps/com.comgu.v5.desktop.png' &&
      entry.mode === '0644' && entry.bytes === 86825 &&
      entry.sha256 === '0f83df33d1c0c56b6c5315663b9c931adeb7208f37e442e0d4d6ef542811c391')
  ) {
    refuse('deb receipt does not list the desktop and cua-driver roles');
  }
  try {verifyProviderReceipt(sourceRoot,receipt);} catch { refuse('deb receipt: pinned provider files differ'); }
  const linuxCli = readRegular(linux, 'ComGu-CLI-linux-x64.tar.gz', MAX_MSI);
  verifySbom(readRegular(linux, 'comgu5-linux-x64.cdx.json', MAX_TEXT), 'linux SBOM', {
    'comgu:cli:sha256': sha256(linuxCli),
    'comgu:cli:bytes': String(linuxCli.length),
    'comgu:linux:deb:sha256': debSha256,
    'comgu:linux:deb:bytes': String(deb.length),
  });

  const notesBytes = readRegular(path.dirname(notes), path.basename(notes), MAX_NOTES);
  if (notesBytes.includes(0x0d)) refuse('release notes are not LF-only');
  const notesText = notesBytes.toString('utf8');
  if (notesText.trim().length === 0) refuse('release notes are empty');

  if (existsSync(outDir)) {
    const existing = listDirectory(outDir, 'out-dir');
    if (existing.length !== 0) refuse('out-dir is not empty');
  } else {
    mkdirSync(outDir, { recursive: true });
  }

  const sources = new Map([
    ['ComGu5.msi', path.join(windows, 'ComGu5.msi')],
    ['comgu5_5.0.4_amd64.deb', path.join(linux, 'comgu5_5.0.4_amd64.deb')],
    ['ComGu-CLI-windows-x64.zip', path.join(windows, 'ComGu-CLI-windows-x64.zip')],
    ['comgu5-windows-x64.cdx.json', path.join(windows, 'comgu5-windows-x64.cdx.json')],
    ['ComGu-CLI-linux-x64.tar.gz', path.join(linux, 'ComGu-CLI-linux-x64.tar.gz')],
    ['comgu5-linux-x64.cdx.json', path.join(linux, 'comgu5-linux-x64.cdx.json')],
    ['comgu5_5.0.4_amd64.receipt.json', path.join(linux, 'comgu5_5.0.4_amd64.receipt.json')],
  ]);
  const assets = [];
  for (const name of [...sources.keys()].sort()) {
    const target = path.join(outDir, name);
    copyFileSync(sources.get(name), target);
    const bytes = readRegular(outDir, name, (name.endsWith('.msi') || name.startsWith('ComGu-CLI-')) ? MAX_MSI : name.endsWith('.deb') ? MAX_DEB : MAX_TEXT);
    assets.push({ name, bytes: bytes.length, sha256: sha256(bytes) });
  }
  const sumsText = `${assets.map((asset) => `${asset.sha256}  ${asset.name}`).join('\n')}\n`;
  writeFileSync(path.join(outDir, 'SHA256SUMS.txt'), sumsText, 'utf8');
  const bodyText = renderBody(notesText, { tag, sha, runUrl, assets });
  writeFileSync(path.join(outDir, 'release-body.md'), bodyText, 'utf8');
  const names = [...assets.map((asset) => asset.name), 'SHA256SUMS.txt'].sort();
  expectExact(names, RELEASE_ASSETS, 'release assets');
  return {
    assets,
    sumsSha256: sha256(Buffer.from(sumsText, 'utf8')),
    bodySha256: sha256(Buffer.from(bodyText, 'utf8')),
  };
}

function parseArgs(argv) {
  const options = { help: false };
  const keys = {
    '--downloaded': 'downloaded',
    '--notes': 'notes',
    '--tag': 'tag',
    '--sha': 'sha',
    '--run-id': 'runId',
    '--run-url': 'runUrl',
    '--out-dir': 'outDir',
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === '--help' || arg === '-h') {
      options.help = true;
      continue;
    }
    const key = keys[arg];
    if (!key) refuse(`unknown argument: ${arg}`);
    if (index + 1 >= argv.length) refuse(`missing value for ${arg}`);
    index += 1;
    options[key] = argv[index];
  }
  if (options.help) return options;
  for (const key of Object.values(keys)) {
    if (typeof options[key] !== 'string' || options[key].length === 0) {
      refuse(`missing required argument for ${key}`);
    }
  }
  return options;
}

function main() {
  const options = parseArgs(process.argv.slice(2));
  if (options.help) {
    console.log('Usage: node scripts/rewrite/v5-release-bundle.mjs --downloaded DIR --notes FILE');
    console.log('       --tag TAG --sha SHA --run-id ID --run-url URL --out-dir DIR');
    console.log('Assembles the draft release assets, SHA256SUMS.txt and release-body.md; never publishes.');
    return 0;
  }
  const result = assembleBundle(options);
  console.log(
    `V5_RELEASE_BUNDLE_OK assets=${result.assets.length} sha256sums=${result.sumsSha256} body=${result.bodySha256}`,
  );
  return 0;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    process.exitCode = main();
  } catch (error) {
    if (error instanceof BundleError) {
      console.error(`V5_RELEASE_BUNDLE_REFUSED: ${error.message}`);
      process.exitCode = 1;
    } else {
      throw error;
    }
  }
}
