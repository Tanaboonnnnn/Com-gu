import { spawnSync } from 'node:child_process';
import { mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import {
  architecture, assertLocalAPIArch, fileHash, LOCALAPI_EXE, LOCALAPI_GO,
  LOCALAPI_MANIFEST, LOCALAPI_NOTICES, LOCALAPI_TAILSCALE, verifyLocalAPIResources
} from './tailscale-localapi-resource.mjs';

const args = process.argv.slice(2);
if (args.length !== 2 || args[0] !== '--arch' || !Object.hasOwn(architecture, args[1]))
  throw new Error('Usage: node scripts/build-tailscale-localapi.mjs --arch x64|arm64');
const arch = args[1];
const root = path.resolve(import.meta.dirname, '..');
const moduleDirectory = path.join(root, 'packages', 'tailscale-localapi');
const resourceDirectory = path.join(root, 'resources', 'packaging', 'tailscale-localapi', 'win32', arch);
const override = process.env.COMGU_LOCALAPI_GO;
if (override && !path.isAbsolute(override)) throw new Error('COMGU_LOCALAPI_GO must be an absolute trusted compiler path');
const compiler = override || 'go';
const environment = {
  ...process.env, GOENV: 'off', GOTOOLCHAIN: 'local', GOWORK: 'off', GOFLAGS: '',
  GOOS: 'windows', GOARCH: architecture[arch].goarch, CGO_ENABLED: '0',
  GOAMD64: 'v1', GOARM64: 'v8.0', GOEXPERIMENT: ''
};

function runGo(env, ...command) {
  const result = spawnSync(compiler, command, {
    cwd: moduleDirectory, env, shell: false, windowsHide: true,
    encoding: 'utf8', maxBuffer: 4 * 1024 * 1024, timeout: 300_000
  });
  if (result.error || result.status !== 0) {
    throw new Error(`LocalAPI Go ${command[0]} failed: ${result.error?.code ?? result.stderr?.trim() ?? result.status}`);
  }
  return result.stdout;
}
const go = (...args) => runGo(environment, ...args);

if (go('version').trim().split(/\s+/)[2] !== LOCALAPI_GO)
  throw new Error(`Windows LocalAPI requires the verified Go ${LOCALAPI_GO} toolchain`);

mkdirSync(resourceDirectory, { recursive: true });
const binary = path.join(resourceDirectory, LOCALAPI_EXE);
const [hostOs, hostArch] = go('env', 'GOHOSTOS', 'GOHOSTARCH').trim().split(/\s+/);
const host = { ...environment, GOOS: hostOs, GOARCH: hostArch };
const goarch = architecture[arch].goarch;
const manifestObject = path.join(moduleDirectory, `execution_windows_${goarch}.syso`);
const manifestTool = (operation, file) => runGo(host, 'run', '-mod=readonly', '-trimpath', './cmd/manifest', operation, goarch, file).trim();
manifestTool('object', manifestObject);
go('build', '-mod=readonly', '-trimpath', '-buildvcs=false', '-ldflags=-s -w', '-o', binary, '.');
const bytes = readFileSync(binary);
assertLocalAPIArch(bytes, arch);
const manifest_sha256 = manifestTool('verify', binary);
const manifestSource = readFileSync(path.join(moduleDirectory, 'cmd', 'manifest', 'application.manifest'));
if (manifest_sha256 !== fileHash(manifestSource)) throw new Error('LocalAPI manifest is not the pinned asInvoker resource');

// License notices follow the actual linked dependency closure, not every
// unrelated platform dependency in go.sum. A missing notice fails packaging.
const linked = new Map();
for (const raw of go('version', '-m', binary).split(/\r?\n/)) {
  const [kind, name, version, checksum] = raw.trim().split(/\s+/);
  if (kind === '=>') throw new Error('LocalAPI must not use replacement Go modules');
  if (kind === 'dep') {
    if (!/^h1:[A-Za-z0-9+/]+=$/.test(checksum ?? '')) throw new Error('LocalAPI module has no Go checksum');
    linked.set(name, version);
  }
}
if (linked.get('tailscale.com') !== LOCALAPI_TAILSCALE)
  throw new Error('LocalAPI was built against an unexpected vendor module');
const modules = go('list', '-mod=readonly', '-deps', '-f', '{{with .Module}}{{.Path}}|{{.Version}}|{{.Dir}}{{end}}', '.');
const notes = [`ComGu Windows LocalAPI (${LOCALAPI_GO}; vendor module ${LOCALAPI_TAILSCALE})\n`];
function license(file) {
  if (statSync(file).size > 1024 * 1024) throw new Error('LocalAPI dependency notice exceeds size limit');
  return readFileSync(file,'utf8').trimEnd();
}
notes.push('----- Go standard library LICENSE -----', license(path.join(go('env', 'GOROOT').trim(), 'LICENSE')));
const recorded = new Set();
for (const row of modules.trim().split(/\r?\n/)) {
  const [name, version, directory] = row.split('|');
  if (!linked.has(name) || recorded.has(name)) continue;
  if (linked.get(name) !== version || !directory) throw new Error('Unexpected LocalAPI module notice');
  recorded.add(name);
  const noticeNames = readdirSync(directory, { withFileTypes: true })
    .filter(f => f.isFile() && /^(?:LICEN[CS]E|COPYING|NOTICE)(?:[-_.].+)?$/i.test(f.name))
    .map(f => f.name).sort();
  if (!noticeNames.length) throw new Error(`LocalAPI module has no root license notice: ${name}`);
  for (const filename of noticeNames) {
    notes.push(`----- ${name} ${version} ${filename} -----`, license(path.join(directory, filename)));
  }
}
if (recorded.size !== linked.size) throw new Error('Incomplete LocalAPI dependency notices');
const notices = Buffer.from(notes.join('\n\n') + '\n');
const metadata = {
  protocol: 1, platform: 'win32', arch, go: LOCALAPI_GO, tailscale: LOCALAPI_TAILSCALE,
  size: bytes.length, sha256: fileHash(bytes), manifest_sha256, notices_sha256: fileHash(notices)
};
writeFileSync(path.join(resourceDirectory, LOCALAPI_NOTICES), notices);
const pin = Buffer.from(JSON.stringify(metadata, null, 2) + '\n');
writeFileSync(path.join(resourceDirectory, LOCALAPI_MANIFEST), pin);
verifyLocalAPIResources(resourceDirectory, arch, pin);
process.stdout.write(`LocalAPI win32-${arch}: ${bytes.length} bytes SHA-256 ${metadata.sha256}\n`);
