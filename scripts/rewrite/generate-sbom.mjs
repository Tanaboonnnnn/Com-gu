// Deterministic CycloneDX-style SBOM generator for the ComGu 5 product.
// Reads only local lockfiles and packaging metadata; never uses the network.
import { createHash } from 'node:crypto';
import { existsSync, lstatSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const GENERATOR_VERSION = '1';
const SPEC_VERSION = '1.5';
const CRATES_IO = 'registry+https://github.com/rust-lang/crates.io-index';
const LOCKFILES = [
  { path: 'native/Cargo.lock', role: 'core' },
  { path: 'apps/desktop-linux-v5/Cargo.lock', role: 'desktop-linux' },
  { path: 'apps/desktop-windows-v5/Cargo.lock', role: 'desktop-windows' },
];
const ROOT_PACKAGES = {
  'native/Cargo.lock': ['comgu-linux-core-entry'],
  'apps/desktop-linux-v5/Cargo.lock': ['comgu-v5-desktop'],
  'apps/desktop-windows-v5/Cargo.lock': ['comgu-v5-desktop'],
};
const LINUX_PACKAGING = 'native/packaging/linux-v5/ubuntu24-amd64';
const WINDOWS_PACKAGING = 'native/packaging/windows-v5';
const MSI_SOURCE_FILES = [
  'apps/desktop-windows-v5/icons/icon.ico',
  `${WINDOWS_PACKAGING}/ComGu5.wxs`,
  `${WINDOWS_PACKAGING}/ComGu5Core.exe.manifest`,
  `${WINDOWS_PACKAGING}/ProductCabinetMember.cs`,
  `${WINDOWS_PACKAGING}/ProductMsiPrototypeTools.cs`,
  `${WINDOWS_PACKAGING}/ReadProductMsiEvidence.cs`,
  `${WINDOWS_PACKAGING}/stage_product_payloads.psm1`,
  `${WINDOWS_PACKAGING}/verify_product_msi_readback.mjs`,
  `${WINDOWS_PACKAGING}/verify_static_evidence.mjs`,
  'scripts/rewrite/windows-product-msi-prototype.ps1',
];
const LINUX_METADATA_FILES = [
  'apps/desktop-linux-v5/icons/icon.png',
  `${LINUX_PACKAGING}/control.in`,
  `${LINUX_PACKAGING}/comgu5.desktop.in`,
  `${LINUX_PACKAGING}/copyright`,
  `${LINUX_PACKAGING}/role_contract.json`,
];
const NAME = /^[A-Za-z0-9_-]+$/;
const VERSION = /^[0-9A-Za-z.+-]+$/;
const SHA256 = /^[0-9a-f]{64}$/;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-5[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

class SbomError extends Error {}

function refuse(message) {
  throw new SbomError(message);
}

export function sha256(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

function readLocal(root, relative) {
  const absolute = path.join(root, relative);
  let stat;
  try {
    stat = lstatSync(absolute);
  } catch {
    refuse(`missing local input: ${relative}`);
  }
  if (!stat.isFile() || stat.isSymbolicLink()) {
    refuse(`local input is not a regular file: ${relative}`);
  }
  return readFileSync(absolute);
}

function readText(root, relative) {
  const bytes = readLocal(root, relative);
  if (bytes.includes(0x0d) || bytes.subarray(0, 3).equals(Buffer.from([0xef, 0xbb, 0xbf]))) {
    refuse(`local input is not LF-only UTF-8: ${relative}`);
  }
  return bytes.toString('utf8');
}

function parseStringArray(text, label) {
  const match = /^dependencies\s*=\s*\[([\s\S]*)\]$/.exec(text.trim());
  if (!match) refuse(`${label}: malformed dependencies array`);
  const body = match[1];
  const values = [];
  let index = 0;
  const skipSpace = () => {
    while (index < body.length && /\s/.test(body[index])) index += 1;
  };
  skipSpace();
  while (index < body.length) {
    if (body[index] !== '"') refuse(`${label}: malformed dependency entry`);
    index += 1;
    let value = '';
    while (index < body.length && body[index] !== '"') {
      if (body[index] === '\\') {
        index += 1;
        if (index >= body.length) refuse(`${label}: malformed escape`);
        const escape = body[index];
        if (escape === '"' || escape === '\\') value += escape;
        else if (escape === 'n') value += '\n';
        else if (escape === 't') value += '\t';
        else refuse(`${label}: unsupported escape`);
        index += 1;
      } else {
        value += body[index];
        index += 1;
      }
    }
    if (index >= body.length) refuse(`${label}: unterminated dependency string`);
    index += 1;
    values.push(value);
    skipSpace();
    if (index >= body.length) break;
    if (body[index] !== ',') refuse(`${label}: missing dependency separator`);
    index += 1;
    skipSpace();
  }
  return values;
}

export function parseDependencyString(value) {
  if (typeof value !== 'string' || value.length === 0) refuse('dependency shape');
  let match = /^([A-Za-z0-9_-]+)$/.exec(value);
  if (match) return { name: match[1], version: null, source: null };
  match = /^([A-Za-z0-9_-]+) ([0-9A-Za-z.+-]+)$/.exec(value);
  if (match) return { name: match[1], version: match[2], source: null };
  match = /^([A-Za-z0-9_-]+) ([0-9A-Za-z.+-]+) \(([^()]+)\)$/.exec(value);
  if (match) return { name: match[1], version: match[2], source: match[3] };
  refuse(`dependency shape: ${JSON.stringify(value)}`);
}

export function parseCargoLock(text, label = 'Cargo.lock') {
  if (typeof text !== 'string' || text.includes('\r') || text.startsWith('\uFEFF')) {
    refuse(`${label}: lockfile must be LF-only UTF-8`);
  }
  const lines = text.split('\n');
  const packages = [];
  let current = null;
  let dependencyLines = null;
  for (const line of lines) {
    const trimmed = line.trim();
    if (dependencyLines !== null) {
      dependencyLines.push(line);
      if (trimmed.endsWith(']')) {
        current.dependencies = parseStringArray(dependencyLines.join('\n'), label);
        dependencyLines = null;
      }
      continue;
    }
    if (trimmed === '[[package]]') {
      current = { name: null, version: null, source: null, checksum: null, dependencies: [] };
      packages.push(current);
      continue;
    }
    if (current === null) continue;
    if (/^dependencies\s*=\s*\[/.test(trimmed)) {
      if (trimmed.endsWith(']') && trimmed.indexOf('[') < trimmed.length - 1) {
        current.dependencies = parseStringArray(trimmed, label);
      } else {
        dependencyLines = [line];
      }
      continue;
    }
    const match = /^([a-z_]+)\s*=\s*"([^"]*)"$/.exec(trimmed);
    if (!match) continue;
    const [, key, value] = match;
    if (key === 'name') current.name = value;
    else if (key === 'version') current.version = value;
    else if (key === 'source') current.source = value;
    else if (key === 'checksum') current.checksum = value;
  }
  if (dependencyLines !== null) refuse(`${label}: unterminated dependencies array`);
  if (packages.length === 0) refuse(`${label}: no packages`);
  const seen = new Set();
  for (const entry of packages) {
    if (typeof entry.name !== 'string' || !NAME.test(entry.name)) {
      refuse(`${label}: invalid package name`);
    }
    if (typeof entry.version !== 'string' || !VERSION.test(entry.version)) {
      refuse(`${label}: invalid package version`);
    }
    if (entry.source !== null && (typeof entry.source !== 'string' || entry.source.length === 0)) {
      refuse(`${label}: invalid package source`);
    }
    if (entry.checksum !== null && !SHA256.test(entry.checksum)) {
      refuse(`${label}: invalid package checksum`);
    }
    const key = `${entry.name}@${entry.version}|${entry.source ?? 'workspace'}`;
    if (seen.has(key)) refuse(`${label}: duplicate package ${entry.name}@${entry.version}`);
    seen.add(key);
    for (const dependency of entry.dependencies) parseDependencyString(dependency);
  }
  return packages;
}

function readPackageField(manifestPath, field) {
  const lines = readFileSync(manifestPath, 'utf8').split('\n');
  let inPackage = false;
  for (const line of lines) {
    const trimmed = line.trim();
    if (trimmed.startsWith('[')) {
      inPackage = trimmed === '[package]';
      continue;
    }
    if (!inPackage) continue;
    const match = new RegExp(`^${field}\\s*=\\s*"([^"]+)"$`).exec(trimmed);
    if (match) return match[1];
  }
  return null;
}

function nativeWorkspaceMap(root) {
  const map = new Map();
  const crates = path.join(root, 'native/crates');
  if (!existsSync(crates)) return map;
  for (const entry of readdirSync(crates, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))) {
    if (!entry.isDirectory()) continue;
    const manifest = path.join(crates, entry.name, 'Cargo.toml');
    if (!existsSync(manifest)) continue;
    const name = readPackageField(manifest, 'name');
    if (name === null) refuse(`native/crates/${entry.name}/Cargo.toml: missing package name`);
    if (map.has(name)) refuse(`duplicate native workspace package: ${name}`);
    map.set(name, `native/crates/${entry.name}`);
  }
  return map;
}

function workspaceMapFor(root, lockfilePath, nativeMap) {
  const map = new Map(nativeMap);
  const match = /^(apps\/[^/]+)\/Cargo\.lock$/.exec(lockfilePath);
  if (match) {
    const app = match[1];
    const manifest = path.join(root, app, 'Cargo.toml');
    if (!existsSync(manifest)) refuse(`missing app manifest: ${app}/Cargo.toml`);
    const name = readPackageField(manifest, 'name');
    if (name === null) refuse(`${app}/Cargo.toml: missing package name`);
    map.set(name, app);
  }
  return map;
}

function encode(value) {
  return encodeURIComponent(value);
}

function componentIdentity(entry, workspacePath) {
  if (entry.source === null) {
    if (workspacePath === undefined) refuse(`unknown workspace package: ${entry.name}`);
    return {
      key: `ws:${entry.name}@${entry.version}|${workspacePath}`,
      purl: `pkg:cargo/${encode(entry.name)}@${encode(entry.version)}?path=${encode(workspacePath)}`,
      source: 'workspace',
      workspacePath,
    };
  }
  if (entry.source === CRATES_IO) {
    return {
      key: `ext:${entry.name}@${entry.version}|${entry.source}`,
      purl: `pkg:cargo/${encode(entry.name)}@${encode(entry.version)}`,
      source: 'crates.io',
      workspacePath: null,
    };
  }
  return {
    key: `ext:${entry.name}@${entry.version}|${entry.source}`,
    purl: `pkg:cargo/${encode(entry.name)}@${encode(entry.version)}?source=${encode(entry.source)}`,
    source: entry.source,
    workspacePath: null,
  };
}

function resolveDependency(packages, dependency, label) {
  const candidates = packages.filter(
    (entry) =>
      entry.name === dependency.name &&
      (dependency.version === null || entry.version === dependency.version) &&
      (dependency.source === null || entry.source === dependency.source),
  );
  if (candidates.length === 0) {
    refuse(`${label}: missing dependency ${dependency.name}`);
  }
  if (candidates.length > 1) {
    refuse(`${label}: ambiguous dependency ${dependency.name}`);
  }
  return candidates[0];
}

export function collectComponents(root, lockfiles = LOCKFILES) {
  const nativeMap = nativeWorkspaceMap(root);
  const records = new Map();
  const dependencies = new Map();
  const rootRefs = new Set();
  for (const lockfile of lockfiles) {
    const label = lockfile.path;
    const packages = parseCargoLock(readText(root, lockfile.path), label);
    const workspaceMap = workspaceMapFor(root, lockfile.path, nativeMap);
    const byPackage = new Map();
    for (const entry of packages) {
      const workspacePath = entry.source === null ? workspaceMap.get(entry.name) : undefined;
      const identity = componentIdentity(entry, workspacePath);
      byPackage.set(entry, identity.key);
      let record = records.get(identity.key);
      if (record === undefined) {
        record = {
          type: 'library',
          'bom-ref': identity.purl,
          name: entry.name,
          version: entry.version,
          purl: identity.purl,
          hashes: null,
          lockfiles: new Set(),
          roles: new Set(),
          source: identity.source,
          workspacePath: identity.workspacePath,
        };
        records.set(identity.key, record);
      }
      if (record.name !== entry.name || record.version !== entry.version || record.purl !== identity.purl) {
        refuse(`${label}: component identity collision for ${entry.name}`);
      }
      if (entry.checksum !== null) {
        if (record.hashes === null) record.hashes = entry.checksum;
        else if (record.hashes !== entry.checksum) {
          refuse(`${label}: checksum conflict for ${entry.name}@${entry.version}`);
        }
      }
      record.lockfiles.add(lockfile.path);
      record.roles.add(lockfile.role);
      if (!dependencies.has(identity.key)) dependencies.set(identity.key, new Set());
    }
    for (const entry of packages) {
      const key = byPackage.get(entry);
      for (const raw of entry.dependencies) {
        const dependency = parseDependencyString(raw);
        const target = resolveDependency(packages, dependency, label);
        dependencies.get(key).add(byPackage.get(target));
      }
    }
    for (const rootName of ROOT_PACKAGES[lockfile.path] ?? []) {
      const matches = packages.filter((entry) => entry.name === rootName);
      if (matches.length !== 1) refuse(`${label}: missing or ambiguous root package ${rootName}`);
      rootRefs.add(byPackage.get(matches[0]));
    }
  }
  const keyToRef = new Map();
  for (const [key, record] of records) keyToRef.set(key, record['bom-ref']);
  const components = [...records.values()]
    .map((record) => {
      const properties = [
        { name: 'comgu:lockfiles', value: [...record.lockfiles].sort().join(',') },
        { name: 'comgu:roles', value: [...record.roles].sort().join(',') },
        { name: 'comgu:source', value: record.source },
      ];
      if (record.workspacePath !== null) {
        properties.push({ name: 'comgu:workspace-path', value: record.workspacePath });
      }
      properties.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
      const component = {
        type: record.type,
        'bom-ref': record['bom-ref'],
        name: record.name,
        version: record.version,
        purl: record.purl,
      };
      if (record.hashes !== null) {
        component.hashes = [{ alg: 'SHA-256', content: record.hashes }];
      }
      component.properties = properties;
      return component;
    })
    .sort((a, b) => (a['bom-ref'] < b['bom-ref'] ? -1 : a['bom-ref'] > b['bom-ref'] ? 1 : 0));
  const dependencyRows = [
    {
      ref: 'comgu5',
      dependsOn: [...rootRefs].map((key) => keyToRef.get(key)).sort(),
    },
    ...[...records.keys()].map((key) => ({
      ref: keyToRef.get(key),
      dependsOn: [...dependencies.get(key)].map((target) => keyToRef.get(target)).sort(),
    })),
  ].sort((a, b) => (a.ref < b.ref ? -1 : a.ref > b.ref ? 1 : 0));
  return { components, dependencies: dependencyRows };
}

function productVersion(root) {
  const versions = new Map();
  for (const rel of ['apps/desktop-linux-v5/Cargo.toml', 'apps/desktop-windows-v5/Cargo.toml']) {
    const version = readPackageField(path.join(root, rel), 'version');
    if (version === null) refuse(`${rel}: missing package version`);
    versions.set(rel, version);
  }
  for (const rel of ['apps/desktop-linux-v5/tauri.conf.json', 'apps/desktop-windows-v5/tauri.conf.json']) {
    let parsed;
    try {
      parsed = JSON.parse(readText(root, rel));
    } catch {
      refuse(`${rel}: invalid JSON`);
    }
    if (typeof parsed.version !== 'string') refuse(`${rel}: missing version`);
    versions.set(rel, parsed.version);
  }
  const unique = new Set(versions.values());
  if (unique.size !== 1) refuse('product version mismatch across desktop manifests');
  const version = [...unique][0];
  if (!/^[0-9][0-9A-Za-z.+~:-]{0,63}$/.test(version)) refuse('product version shape');
  return version;
}

export function parseWxs(text) {
  if (typeof text !== 'string' || text.includes('\r')) refuse('WXS must be LF-only');
  const product = /<Product\b[^>]*>/.exec(text);
  if (!product) refuse('WXS product element missing');
  const name = /\bName="([^"]+)"/.exec(product[0]);
  const upgrade = /\bUpgradeCode="(\{[0-9A-F]{8}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{12}\})"/.exec(product[0]);
  if (!name || !upgrade) refuse('WXS product identity missing');
  const payloads = [...text.matchAll(/<File\b[^>]*\bName="([^"]+)"/g)].map((match) => match[1]).sort();
  if (payloads.length === 0) refuse('WXS payloads missing');
  return { productName: name[1], upgradeCode: upgrade[1], payloads };
}

const PROVIDER_VERSION = 'v0.0.12';
const PROVIDER_PINS = 'scripts/rewrite/openai-provider-v0012.json';
const PROVIDER_ROLES = {
  'tunnel-client': 'openai-client', cloudflared: 'openai-cloudflared',
  'cloudflared-manifest.json': 'openai-cloudflared-manifest', 'openai-provider-notices.txt': 'openai-provider-notices',
};
const cmp = (left, right) => left < right ? -1 : left > right ? 1 : 0;
const linuxProviderPaths = Object.fromEntries(Object.entries(PROVIDER_ROLES)
  .map(([name, role]) => [role, '/usr/lib/comgu5/provider/' + name]));

// These are files from the pinned tunnel-client distribution, not four
// independent products with the same version or license. The shipped
// notices include the per-platform LICENSE, NOTICE, license list and SPDX.
export function providerComponents(root, platform) {
  if (!['windows-amd64','linux-amd64'].includes(platform)) refuse('provider platform');
  const manifest = JSON.parse(readText(root, PROVIDER_PINS));
  if (manifest.version !== PROVIDER_VERSION || manifest.schema !== 1) refuse('provider provenance');
  const payloads = manifest.targets?.[platform]?.payloads;
  if (!payloads || Object.keys(payloads).length !== 4) refuse('provider payload count');
  return Object.entries(PROVIDER_ROLES).map(([base,role]) => {
    const name = platform === 'windows-amd64' && ['tunnel-client','cloudflared'].includes(base) ? base+'.exe' : base;
    const data = payloads[name];
    if (!Number.isSafeInteger(data?.bytes) || data.bytes <= 0 || !SHA256.test(data.sha256)) refuse('provider pin');
    const ref = 'pkg:generic/comgu-openai-provider/'+name+'@0.0.12?platform='+platform;
    return {type:'file', 'bom-ref':ref, name, version:PROVIDER_VERSION, purl:ref,
      hashes:[{alg:'SHA-256',content:data.sha256}],
      properties:[
        {name:'comgu:bytes',value:String(data.bytes)},
        {name:'comgu:distribution',value:'openai/tunnel-client@'+PROVIDER_VERSION},
        {name:'comgu:license-notices',value:'provider/openai-provider-notices.txt'},
        {name:'comgu:platform',value:platform},
        {name:'comgu:role',value:role},
      ]};
  });
}

export function verifyProviderReceipt(root, receipt) {
  const expected=providerComponents(root,'linux-amd64');
  const roleNames = Object.keys(receipt?.roles || {}).sort();
  if (roleNames.join(',') !== ['desktop','cua-driver',...Object.values(PROVIDER_ROLES)].sort().join(',')) refuse('provider receipt roles');
  const pf=(receipt.files || []).filter(f => typeof f?.path==='string' && f.path.startsWith('/usr/lib/comgu5/provider/'));
  if (pf.length !== 4) refuse('provider receipt files');
  for(const c of expected){
    const role=c.properties.find(p=>p.name==='comgu:role').value;
    const bytes=Number(c.properties.find(p=>p.name==='comgu:bytes').value);
    const digest=c.hashes[0].content, r=receipt.roles[role];
    const file=pf.find(f=>f.path===linuxProviderPaths[role]);
    const mode=['openai-client','openai-cloudflared'].includes(role)?'0755':'0644';
    if(r?.component!=='openai/tunnel-client'||r.version!==PROVIDER_VERSION||r.sha256!==digest||r.bytes!==bytes ||
      file?.bytes!==bytes || file.sha256!==digest || file.mode!==mode) refuse('provider receipt identity '+role);
  }
}

export function parseRoleContract(contract) {
  if (contract?.format !== 'comgu-provisional-deb-role-metadata-v1') refuse('role contract format');
  const packageName = contract.package?.provisionalName;
  const architecture = contract.package?.architecture;
  const depends = contract.package?.depends;
  if (packageName !== 'comgu5' || architecture !== 'amd64') refuse('role contract package identity');
  if (typeof depends !== 'string' || depends.length === 0) refuse('role contract depends');
  const files = contract.archive?.files;
  if (!Array.isArray(files)) refuse('role contract files');
  const roles = files
    .filter((entry) => ['desktop','cua-driver','core'].includes(entry.role) || entry.role?.startsWith('openai-'))
    .map((entry) => entry.role)
    .sort();
  const expected=['desktop','cua-driver',...Object.values(PROVIDER_ROLES)].sort();
  if (roles.join(',') !== expected.join(',') || Object.entries(linuxProviderPaths).some(([role,p])=>!files.some(f=>f.role===role && f.path===p))) {
    refuse('role contract roles');
  }
  const desktop = files.find((entry) => entry.role === 'desktop-entry');
  if (!desktop || typeof desktop.path !== 'string') refuse('role contract desktop entry');
  const desktopEntry = path.posix.basename(desktop.path);
  if (desktopEntry !== 'com.comgu.v5.desktop') refuse('role contract desktop entry name');
  return { packageName, architecture, depends, roles, desktopEntry };
}

export function buildPackagingMetadata(root, options = {}) {
  const contract = JSON.parse(readText(root, `${LINUX_PACKAGING}/role_contract.json`));
  const linux = parseRoleContract(contract);
  const wxs = parseWxs(readText(root, `${WINDOWS_PACKAGING}/ComGu5.wxs`));
  const properties = [
    { name: 'comgu:linux:package', value: linux.packageName },
    { name: 'comgu:linux:architecture', value: linux.architecture },
    { name: 'comgu:linux:roles', value: linux.roles.join(',') },
    { name: 'comgu:linux:desktop-entry', value: linux.desktopEntry },
    { name: 'comgu:linux:depends', value: linux.depends },
    { name: 'comgu:windows:msi:product', value: wxs.productName },
    { name: 'comgu:windows:msi:upgrade-code', value: wxs.upgradeCode },
    { name: 'comgu:windows:msi:payloads', value: wxs.payloads.join(',') },
  ];
  for (const relative of LINUX_METADATA_FILES) {
    properties.push({
      name: `comgu:linux:source:${relative}`,
      value: sha256(readLocal(root, relative)),
    });
  }
  for (const relative of MSI_SOURCE_FILES) {
    properties.push({
      name: `comgu:windows:msi:source:${relative}`,
      value: sha256(readLocal(root, relative)),
    });
  }
  if (options.debReceipt !== undefined) {
    const receipt = options.debReceipt;
    if (receipt?.format !== 'comgu5-deb-build-receipt-v1' || receipt.package !== 'comgu5') {
      refuse('deb receipt format');
    }
    verifyProviderReceipt(root, receipt);
    if (typeof receipt.depends !== 'string' || receipt.depends.length === 0) refuse('deb receipt depends');
    if (!SHA256.test(receipt.deb?.sha256 ?? '') || !Number.isSafeInteger(receipt.deb?.bytes) || receipt.deb.bytes <= 0) {
      refuse('deb receipt deb identity');
    }
    properties.push({ name: 'comgu:linux:depends', value: receipt.depends });
    properties.push({ name: 'comgu:linux:deb:sha256', value: receipt.deb.sha256 });
    properties.push({ name: 'comgu:linux:deb:bytes', value: String(receipt.deb.bytes) });
  }
  if (options.msiSha256 !== undefined || options.msiBytes !== undefined) {
    if (!SHA256.test(options.msiSha256 ?? '') || !Number.isSafeInteger(options.msiBytes) || options.msiBytes <= 0) {
      refuse('MSI identity');
    }
    properties.push({ name: 'comgu:windows:msi:sha256', value: options.msiSha256 });
    properties.push({ name: 'comgu:windows:msi:bytes', value: String(options.msiBytes) });
  }
  const unique = new Map();
  for (const property of properties) unique.set(property.name, property.value);
  return [...unique.entries()]
    .map(([name, value]) => ({ name, value }))
    .sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
}

export function deterministicUuid(hex) {
  if (!SHA256.test(hex)) refuse('UUID input');
  const chars = hex.slice(0, 32).split('');
  chars[12] = '5';
  chars[16] = ((Number.parseInt(chars[16], 16) & 0x3) | 0x8).toString(16);
  const value = chars.join('');
  return `${value.slice(0, 8)}-${value.slice(8, 12)}-${value.slice(12, 16)}-${value.slice(16, 20)}-${value.slice(20, 32)}`;
}

export function buildSbom(options = {}) {
  const root = options.root ?? repoRoot;
  const version = productVersion(root);
  const { components, dependencies } = collectComponents(root, options.lockfiles ?? LOCKFILES);
  const properties = buildPackagingMetadata(root, options);
  // Source-only inventory covers both targets. Published SBOMs only claim
  // provider files for the installer whose identity was supplied.
  const platforms = options.debReceipt && options.msiSha256 ? ['linux-amd64','windows-amd64']
    : options.debReceipt ? ['linux-amd64'] : options.msiSha256 ? ['windows-amd64'] : ['linux-amd64','windows-amd64'];
  const rootEdge=dependencies.find(edge=>edge.ref==='comgu5');
  for(const platform of platforms) for(const file of providerComponents(root,platform)){
    components.push(file);dependencies.push({ref:file.purl,dependsOn:[]});rootEdge.dependsOn.push(file.purl);
  }
  components.sort((a,b)=>cmp(a.purl,b.purl));dependencies.sort((a,b)=>cmp(a.ref,b.ref));rootEdge.dependsOn.sort();
  if (options.debReceipt !== undefined && options.debReceipt.version !== version) {
    refuse('deb receipt version mismatch');
  }
  const metadata = {
    tools: [{ vendor: 'ComGu', name: 'generate-sbom.mjs', version: GENERATOR_VERSION }],
    component: {
      type: 'application',
      'bom-ref': 'comgu5',
      name: 'comgu5',
      version,
      purl: `pkg:generic/comgu5@${encode(version)}`,
      properties,
    },
  };
  const body = {
    bomFormat: 'CycloneDX',
    specVersion: SPEC_VERSION,
    version: 1,
    metadata,
    components,
    dependencies,
  };
  const serialNumber = `urn:uuid:${deterministicUuid(sha256(JSON.stringify(body)))}`;
  return {
    bomFormat: 'CycloneDX',
    specVersion: SPEC_VERSION,
    serialNumber,
    version: 1,
    metadata,
    components,
    dependencies,
  };
}

export function renderSbom(bom) {
  return `${JSON.stringify(bom, null, 2)}\n`;
}

export function validateSbom(bom) {
  if (bom?.bomFormat !== 'CycloneDX' || bom.specVersion !== SPEC_VERSION || bom.version !== 1) {
    refuse('SBOM header');
  }
  if (typeof bom.serialNumber !== 'string' || !bom.serialNumber.startsWith('urn:uuid:')
    || !UUID.test(bom.serialNumber.slice('urn:uuid:'.length))) {
    refuse('SBOM serial number');
  }
  const component = bom.metadata?.component;
  if (!component || component['bom-ref'] !== 'comgu5' || component.name !== 'comgu5'
    || typeof component.version !== 'string' || typeof component.purl !== 'string'
    || !Array.isArray(component.properties)) {
    refuse('SBOM metadata component');
  }
  const propertyNames = (properties) => {
    if (!Array.isArray(properties)) refuse('SBOM properties');
    const names = properties.map((property) => property.name);
    const sorted = [...names].sort();
    if (names.some((name, index) => name !== sorted[index]) || new Set(names).size !== names.length) {
      refuse('SBOM properties order');
    }
    for (const property of properties) {
      if (typeof property.name !== 'string' || typeof property.value !== 'string') refuse('SBOM property');
    }
  };
  propertyNames(component.properties);
  if (!Array.isArray(bom.components) || bom.components.length === 0) refuse('SBOM components');
  const refs = new Set(['comgu5']);
  let previous = '';
  for (const entry of bom.components) {
    if (!entry || typeof entry['bom-ref'] !== 'string' || typeof entry.name !== 'string'
      || typeof entry.version !== 'string' || typeof entry.purl !== 'string' || !(entry.type === 'library' || (entry.type==='file' && entry.purl.startsWith('pkg:generic/comgu-openai-provider/') && entry.hashes?.length===1))) {
      refuse('SBOM component shape');
    }
    if (entry['bom-ref'] <= previous) refuse('SBOM component order');
    previous = entry['bom-ref'];
    if (refs.has(entry['bom-ref'])) refuse('SBOM duplicate component');
    refs.add(entry['bom-ref']);
    propertyNames(entry.properties);
    if (entry.hashes !== undefined) {
      if (!Array.isArray(entry.hashes) || entry.hashes.length !== 1
        || entry.hashes[0].alg !== 'SHA-256' || !SHA256.test(entry.hashes[0].content)) {
        refuse('SBOM component hash');
      }
    }
  }
  if (!Array.isArray(bom.dependencies) || bom.dependencies.length !== bom.components.length + 1) {
    refuse('SBOM dependencies');
  }
  const seenRefs = new Set();
  previous = '';
  for (const row of bom.dependencies) {
    if (!row || typeof row.ref !== 'string' || !Array.isArray(row.dependsOn)) refuse('SBOM dependency row');
    if (row.ref <= previous) refuse('SBOM dependency order');
    previous = row.ref;
    if (seenRefs.has(row.ref) || !refs.has(row.ref)) refuse('SBOM dependency ref');
    seenRefs.add(row.ref);
    const sorted = [...row.dependsOn].sort();
    if (row.dependsOn.some((ref, index) => ref !== sorted[index]) || new Set(row.dependsOn).size !== row.dependsOn.length) {
      refuse('SBOM dependency order');
    }
    for (const ref of row.dependsOn) {
      if (!refs.has(ref)) refuse('SBOM unknown dependency');
    }
  }
  if (seenRefs.size !== refs.size) refuse('SBOM missing dependency row');
  const body = {
    bomFormat: bom.bomFormat,
    specVersion: bom.specVersion,
    version: bom.version,
    metadata: bom.metadata,
    components: bom.components,
    dependencies: bom.dependencies,
  };
  if (bom.serialNumber !== `urn:uuid:${deterministicUuid(sha256(JSON.stringify(body)))}`) {
    refuse('SBOM serial number mismatch');
  }
  return {
    components: bom.components.length,
    dependencies: bom.dependencies.length,
    sha256: sha256(renderSbom(bom)),
  };
}

function parseArgs(argv) {
  const options = { root: repoRoot, out: null, check: false, debReceipt: null, msiSha256: null, msiBytes: null };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    const value = () => {
      if (index + 1 >= argv.length) refuse(`missing value for ${arg}`);
      index += 1;
      return argv[index];
    };
    if (arg === '--root') options.root = path.resolve(value());
    else if (arg === '--out') options.out = path.resolve(value());
    else if (arg === '--check') options.check = true;
    else if (arg === '--deb-receipt') options.debReceipt = path.resolve(value());
    else if (arg === '--msi-sha256') options.msiSha256 = value();
    else if (arg === '--msi-bytes') {
      const raw = value();
      if (!/^[1-9][0-9]{0,9}$/.test(raw)) refuse('MSI bytes');
      options.msiBytes = Number(raw);
    } else if (arg === '--help' || arg === '-h') options.help = true;
    else refuse(`unknown argument: ${arg}`);
  }
  if ((options.msiSha256 === null) !== (options.msiBytes === null)) refuse('MSI identity needs both sha256 and bytes');
  return options;
}

function main() {
  const options = parseArgs(process.argv.slice(2));
  if (options.help) {
    console.log('Usage: node scripts/rewrite/generate-sbom.mjs [--root DIR] [--out FILE] [--check]');
    console.log('       [--deb-receipt FILE] [--msi-sha256 HEX --msi-bytes N]');
    console.log('  --check  verify determinism/invariants, or compare with --out when given');
    return 0;
  }
  const buildOptions = { root: options.root };
  if (options.debReceipt !== null) {
    let receipt;
    try {
      receipt = JSON.parse(readFileSync(options.debReceipt, 'utf8'));
    } catch {
      refuse('deb receipt unreadable');
    }
    buildOptions.debReceipt = receipt;
  }
  if (options.msiSha256 !== null) {
    buildOptions.msiSha256 = options.msiSha256;
    buildOptions.msiBytes = options.msiBytes;
  }
  const bom = buildSbom(buildOptions);
  const summary = validateSbom(bom);
  const text = renderSbom(bom);
  if (options.check) {
    const second = renderSbom(buildSbom(buildOptions));
    if (second !== text) refuse('SBOM generation is not deterministic');
    if (options.out !== null) {
      let existing;
      try {
        existing = readFileSync(options.out);
      } catch {
        refuse(`SBOM check file unreadable: ${options.out}`);
      }
      if (!existing.equals(Buffer.from(text, 'utf8'))) {
        console.error(`SBOM check failed: ${options.out} differs from generated SBOM`);
        return 1;
      }
      console.log(`SBOM check passed: ${options.out} components=${summary.components} dependencies=${summary.dependencies} sha256=${summary.sha256}`);
    } else {
      console.log(`SBOM check passed: components=${summary.components} dependencies=${summary.dependencies} sha256=${summary.sha256}`);
    }
    return 0;
  }
  if (options.out !== null) {
    writeFileSync(options.out, text, 'utf8');
    console.error(`SBOM written: ${options.out} components=${summary.components} dependencies=${summary.dependencies} sha256=${summary.sha256}`);
  } else {
    process.stdout.write(text);
  }
  return 0;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    process.exitCode = main();
  } catch (error) {
    if (error instanceof SbomError) {
      console.error(`SBOM_REFUSED: ${error.message}`);
      process.exitCode = 1;
    } else {
      throw error;
    }
  }
}
