/**
 * Non-elevated and official stock Windows Tailscale service; fake, loopback
 * control plane. Tests production route code over the real protected pipe.
 * No Gemini request, consent bypass, TLS proof, stock ComGu UI launch or release.
 */
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { appendFileSync, mkdirSync, readFileSync, realpathSync, statSync, writeFileSync } from 'node:fs';
import { dirname, isAbsolute, join } from 'node:path';
import { createHash } from 'node:crypto';
import { app } from 'electron';
import { createRequire, syncBuiltinESMExports } from 'node:module';

const localRequire = createRequire(__filename);
const physicalFs = localRequire('original-fs') as typeof import('node:fs');
const childProcesses = localRequire('node:child_process') as {spawn: typeof import('node:child_process').spawn};

const gates = ['standard-sid', 'helper-bound', 'wrong-pe-no-spawn', 'changed-sha-no-spawn', 'helper-restored',
  'empty-get', 'seed-post', 'raw-get-nonempty', 'decline-unchanged',
  'private-unchanged', 'invalidated-proof', 'exact-three-mounts', 'stale-412', 'sibling-cleanup'] as const;
const phase = (description: typeof gates[number]) => {
  const file = join(process.env.TEMP ?? '', 'native-phases.txt');
  assert.equal(process.env.COMGU_QA_PHASE_FILE, file);
  appendFileSync(file, description + '\n', { encoding: 'ascii' });
};
const deny = () => new Error('Requires the one approved ephemeral Windows test job');
const source = process.env.COMGU_STAGE_413_SOURCE_SHA ?? '';
const branch = 'refs/heads/candidate/gemini-activity-v4.1.3-qa';
const controlled = process.env.COMGU_QA_NATIVE === '1';
if (!controlled || (process.env.GITHUB_ACTIONS !== 'true' ||
    process.env.RUNNER_ENVIRONMENT !== 'github-hosted' ||
    process.env.GITHUB_REPOSITORY !== 'Tanaboonnnnn/Com-gu' ||
    process.env.GITHUB_REF !== branch || process.env.GITHUB_EVENT_NAME !== 'push' ||
    process.env.GITHUB_RUN_ATTEMPT !== '1' ||
    process.platform !== 'win32' || !['x64', 'arm64'].includes(process.arch) ||
    process.arch.toUpperCase() !== process.env.RUNNER_ARCH || !/^[a-f0-9]{40}$/.test(source))) throw deny();


const boot = process.env.COMGU_QA_BOOT_FILE ?? '';
const result = process.env.COMGU_QA_ELECTRON_RESULT ?? '';
const nonce = process.env.COMGU_QA_ELECTRON_NONCE ?? '';
const qaScratch = process.env.TEMP ?? '';
if (!/^[a-f0-9]{32}$/.test(nonce) || !isAbsolute(qaScratch) ||
    boot !== join(qaScratch, 'native-electron-boot.txt') ||
    result !== join(qaScratch, 'native-electron-result.txt')) throw deny();
const sidBootFailures = ['sid-pwsh-pin', 'sid-child-missing', 'sid-child-access', 'sid-child-launch', 'sid-child-timeout', 'sid-child-output-limit', 'sid-child-signal', 'sid-token-mismatch', 'sid-token-privileged', 'sid-runtime-mismatch', 'sid-token-query', 'sid-child-exit', 'sid-child-stderr', 'sid-child-receipt', 'sid-receipt-write'] as const;
type SidBootFailure = typeof sidBootFailures[number];
class SidProbeRefusal extends Error {
  constructor(readonly receipt: SidBootFailure) { super('Native SID attestation refused'); }
}
const bootStages = ['electron-ready', 'sid-check-start', 'sid-check-passed', 'repo-check-start', 'repo-check-passed',
  'stock-check-start', 'stock-check-passed', 'assertions-passed', 'completion-written', 'app-gate-failed', ...sidBootFailures] as const;
const bootPhase = (marker: typeof bootStages[number]) => {
  appendFileSync(boot, marker + '\n', {encoding:'ascii'});
};

const host = 'comgu-native-fixture.comgu-fixture-invalid.ts.net';
const issuer = 'https://' + host + '/comgu';
const hostPort = `${host}:443` as const;
const localPort = 43828;
const route = { issuer, port: localPort, selectedRoot: 'fixture' };
const fakeForward = (port: number, suffix = '') => ({ Proxy: 'http://127.0.0.1:' + port + suffix });
const methods = {
  '/comgu': fakeForward(localPort),
  '/.well-known/oauth-protected-resource/comgu/mcp': fakeForward(localPort, '/.well-known/oauth-protected-resource/mcp'),
  '/.well-known/oauth-authorization-server/comgu': fakeForward(localPort, '/.well-known/oauth-authorization-server'),
};
const baseline = (root: string, allowFunnel = true) => ({
  TCP: { '443': { HTTPS: true } },
  Web: {
    [hostPort]: {
      Handlers: {
        '/': fakeForward(44201, root),
        '/creative-mcp': fakeForward(44202),
        '/tesseract-gemini': fakeForward(44203),
        '/.well-known/oauth-protected-resource/tesseract-gemini/mcp': fakeForward(44203, '/.well-known/oauth-protected-resource/mcp'),
        '/.well-known/oauth-authorization-server/tesseract-gemini': fakeForward(44203, '/.well-known/oauth-authorization-server'),
      },
    },
  },
  ...(allowFunnel ? { AllowFunnel: { [hostPort]: true } } : {}),
});

const maxWire = 65 + 1024 * 1024;
const digest = (b: Buffer) => createHash('sha256').update(b).digest('hex');
function pinnedResources() {
  const fixture = process.env.TEMP ?? '';
  const resources = process.env.COMGU_QA_LOCALAPI_RESOURCES ?? '';
  assert.ok(isAbsolute(fixture) && isAbsolute(resources) &&
    resources.toLowerCase() === join(dirname(fixture), 'native-electron', 'resources').toLowerCase() &&
    resources.toLowerCase() === process.resourcesPath.toLowerCase() && app.isPackaged &&
    app.getAppPath().toLowerCase() === join(resources, 'app.asar').toLowerCase(), 'Requires actual synthetic Electron archive and runtime');
  const archive = physicalFs.lstatSync(app.getAppPath());
  assert.ok(archive.isFile() && !archive.isSymbolicLink(), 'Synthetic ASAR is not a physical regular archive');
  const directory = join(resources, 'tailscale-localapi');
  const exe = join(directory, 'comgu-tailscale-localapi.exe');
  assert.equal(realpathSync(exe).toLowerCase(), exe.toLowerCase(), 'Native helper path changed');
  const file = statSync(exe);
  assert.ok(file.isFile() && file.size > 0 && file.size < 32 * 1024 * 1024, 'Native helper is not bounded');
  const metadataPath = join(resources, 'app.asar', 'out', 'main', 'tailscale-localapi', 'build.json');
  assert.ok(statSync(metadataPath).size <= 4096, 'Native helper manifest is not bounded');
  const rawPin = readFileSync(metadataPath);
  const expectedPin = process.env.COMGU_QA_LOCALAPI_PIN_SHA256 ?? '';
  assert.ok(/^[a-f0-9]{64}$/.test(expectedPin) && digest(rawPin) === expectedPin, 'Actual embedded pin is not the exact native receipt');
  const metadata = JSON.parse(new TextDecoder('utf-8', {fatal: true}).decode(rawPin));
  const bytes = readFileSync(exe);
  const want = process.env.COMGU_QA_LOCALAPI_SHA256 ?? '';
  const pe = bytes.readUInt32LE(0x3c);
  assert.ok(/^([a-f0-9]{64})$/.test(want) && metadata.protocol === 1 &&
    metadata.platform === 'win32' && metadata.arch === process.arch && bytes.length === file.size &&
    metadata.size === bytes.length && digest(bytes) === want && metadata.sha256 === want &&
    bytes.readUInt16LE(0) === 0x5a4d && pe >= 64 && pe + 6 <= bytes.length &&
    bytes.readUInt32LE(pe) === 0x00004550 &&
    bytes.readUInt16LE(pe + 4) === (process.arch === 'x64' ? 0x8664 : 0xaa64),
    'Native installed-shape helper failed its architecture/digest gate');
  return { exe, resources, bytes, want };
}
function readActualHelper(exe: string): Buffer {
  const reply = spawnSync(exe, ['read'], {
    input: Buffer.alloc(0), timeout: 4600, maxBuffer: maxWire, shell: false, windowsHide: true,
    env: process.env.SystemRoot ? { SystemRoot: process.env.SystemRoot } : {}, stdio: ['pipe', 'pipe', 'ignore'],
  });
  if (reply.error || reply.signal || reply.status !== 0 || !Buffer.isBuffer(reply.stdout))
    throw new Error('Real LocalAPI helper did not produce its exact expected bounded native result');
  return reply.stdout;
}
function checkExactRawRead(exe: string, observed: { config: unknown; etag: string }) {
  const frame = readActualHelper(exe);
  assert.ok(frame.length > 65 && frame.length <= maxWire && frame[64] === 10, 'Native read frame is not bounded');
  const tag = frame.subarray(0, 64).toString('ascii');
  const raw = frame.subarray(65);
  assert.ok(/^([a-f0-9]{64})$/.test(tag) && digest(raw) === tag, 'Native read changed the wire bytes');
  assert.equal(tag, observed.etag, 'App adapter lost the daemon snapshot tag');
  assert.deepEqual(JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(raw)), observed.config);
}
const sidChildScript = `$ErrorActionPreference = 'Stop'; try { $u=[Security.Principal.WindowsIdentity]::GetCurrent(); $p=[Security.Principal.WindowsPrincipal]::new($u); if($u.User.Value -cne $env:COMGU_QA_SID){exit 71}; if($u.IsSystem -or $p.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)){exit 72}; if($PSVersionTable.PSEdition -cne 'Core' -or $PSVersionTable.PSVersion.Major -ne 7 -or [System.Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture.ToString().ToUpperInvariant() -cne $env:RUNNER_ARCH){exit 73}; Write-Output 'standard-user'; exit 0 } catch { exit 74 }`;
function classifySidProbe(result: {error?: NodeJS.ErrnoException; status: number | null; signal: NodeJS.Signals | null;
    stderr: string; stdout: string}): SidBootFailure | null {
  if (result.error) {
    if (result.error.code === 'ENOENT') return 'sid-child-missing';
    if (result.error.code === 'EACCES' || result.error.code === 'EPERM') return 'sid-child-access';
    if (result.error.code === 'ETIMEDOUT') return 'sid-child-timeout';
    if (result.error.code === 'ENOBUFS') return 'sid-child-output-limit';
    return 'sid-child-launch';
  }
  if (result.signal !== null) return 'sid-child-signal';
  if (result.status === 71) return 'sid-token-mismatch';
  if (result.status === 72) return 'sid-token-privileged';
  if (result.status === 73) return 'sid-runtime-mismatch';
  if (result.status === 74) return 'sid-token-query';
  if (result.status !== 0) return 'sid-child-exit';
  if (result.stderr !== '') return 'sid-child-stderr';
  return result.stdout === 'standard-user\r\n' || result.stdout === 'standard-user\n'
    ? null : 'sid-child-receipt';
}
function verifyInnerSid(): void {
  const pwsh = process.env.COMGU_QA_SID_PWSH ?? '', wanted = process.env.COMGU_QA_SID_PWSH_SHA256 ?? '';
  try {
    const expected = join(process.env.ProgramFiles ?? '', 'PowerShell', '7', 'pwsh.exe');
    assert.ok(isAbsolute(expected) && isAbsolute(pwsh) && expected.toLowerCase() === pwsh.toLowerCase());
    assert.match(wanted, /^[a-f0-9]{64}$/);
    const pin = physicalFs.lstatSync(pwsh);
    assert.ok(pin.isFile() && !pin.isSymbolicLink() && pin.size > 0 && pin.size <= 4 * 1024 * 1024 &&
      physicalFs.realpathSync.native(pwsh).toLowerCase() === pwsh.toLowerCase());
    const bytes = physicalFs.readFileSync(pwsh);
    assert.ok(bytes.length === pin.size && digest(bytes) === wanted);
  } catch { throw new SidProbeRefusal('sid-pwsh-pin'); }
  // Same absolute official PowerShell 7 as the non-admin parent. Independently
  // observe the nested process's real token and Core/architecture, not a parent receipt.
  let result;
  try {
    result = spawnSync(pwsh, ['-NoLogo', '-NoProfile', '-NonInteractive', '-Command', sidChildScript],
      { encoding: 'utf8', timeout: 15000, windowsHide: true, maxBuffer: 4096, shell: false });
  } catch { throw new SidProbeRefusal('sid-child-launch'); }
  const refused = classifySidProbe(result);
  if (refused) throw new SidProbeRefusal(refused);
}
const verifyHost = () => {
  bootPhase('sid-check-start');
  verifyInnerSid();
  try { bootPhase('sid-check-passed'); }
  catch { throw new SidProbeRefusal('sid-receipt-write'); }
  bootPhase('repo-check-start');
  const repo = process.env.COMGU_QA_NATIVE_REPO ?? '';
  assert.ok(isAbsolute(repo), 'Expected exact detached synthetic checkout');
  const head = execFileSync('git', ['-c', 'safe.directory=' + repo.replaceAll('\\', '/'), 'rev-parse', 'HEAD'], {
    cwd: repo, encoding: 'utf8', timeout: 5000,
    windowsHide: true, maxBuffer: 4096,
  });
  assert.equal(head.trim(), source);
  bootPhase('repo-check-passed');
  bootPhase('stock-check-start');
  const tailscale = (process.env.ProgramW6432 || process.env.ProgramFiles) + '\\Tailscale\\tailscale.exe';
  const vendorSha = process.env.COMGU_QA_STOCK_STATUS_SHA256 ?? '';
  assert.ok(/^[a-f0-9]{64}$/.test(vendorSha) && isAbsolute(tailscale) &&
    tailscale.toLowerCase() === (process.env.COMGU_QA_STOCK_STATUS_CLI ?? '').toLowerCase() &&
    digest(readFileSync(tailscale)) === vendorSha, 'Stock CLI readiness must use the pinned installed executable');
  const self = JSON.parse(execFileSync(tailscale, ['status', '--json', '--peers=false'],
    { encoding: 'utf8', timeout: 5000, windowsHide: true, maxBuffer: 1024 * 1024 }));
  assert.equal(self.BackendState, 'Running');
  assert.equal(self.Self.DNSName, host + '.');
  assert.notEqual(self.Self.Online, false);
  bootPhase('stock-check-passed');
};
async function runActualElectronNativeFixture() {
  verifyHost();
  phase('standard-sid');
  const checked = pinnedResources();
  phase('helper-bound');

  // Transparent observation only: every real spawn is delegated. Install this
  // counter before loading the production modules. A positive real read must
  // also increment it; a disconnected counter cannot qualify a negative result.
  const original = childProcesses.spawn;
  let helperSpawns = 0;
  let lastHelper: {child: ReturnType<typeof original>; mode: unknown} | undefined;
  childProcesses.spawn = function (...args: Parameters<typeof original>) {
    const child: ReturnType<typeof original> = Reflect.apply(original, this, args);
    if (typeof args[0] === 'string' && args[0].toLowerCase() === checked.exe.toLowerCase()) {
      helperSpawns++;
      lastHelper = { child, mode: Array.isArray(args[1]) ? args[1][0] : undefined };
    }
    return child;
  } as typeof original;
  syncBuiltinESMExports();
  try {
    const { serveConfig } = await import('../src/main/gemini-serve-client.js');
    const { inspectGeminiRoute } = await import('../src/main/gemini-route.js');
    const { authorizeGeminiPathReservation, openGeminiPath } = await import('../src/main/gemini-path.js');
    const current = async () => (await serveConfig.read()).config;
    const rejectBeforeSpawn = async (bytes: Buffer) => {
      writeFileSync(checked.exe, bytes);
      assert.equal(digest(readFileSync(checked.exe)), digest(bytes), 'Actual substitution bytes do not match');
      const before = helperSpawns;
      await assert.rejects(serveConfig.read(), { message: 'GEMINI_ROUTE_NOT_READY' });
      // Valid-shaped input but a deliberately non-matching tag; even an
      // unexpected execution cannot overwrite the clean fixture.
      await assert.rejects(serveConfig.write({}, '0'.repeat(64)), { message: 'GEMINI_ROUTE_NOT_READY' });
      assert.equal(helperSpawns, before, 'Untrusted helper was invoked');
    };
    try {
      if (process.arch === 'arm64') {
        const alternate = join(dirname(process.env.TEMP ?? ''), 'negative-reviewed-x64.exe');
        const file = physicalFs.lstatSync(alternate);
        assert.ok(file.isFile() && !file.isSymbolicLink() && file.size > 64 && file.size <= 32 * 1024 * 1024);
        const bytes = readFileSync(alternate), pe = bytes.readUInt32LE(0x3c);
        const x64 = process.env.COMGU_QA_LOCALAPI_X64_SHA256 ?? '';
        assert.ok(/^[a-f0-9]{64}$/.test(x64) && digest(bytes) === x64 && pe >= 64 &&
          pe + 6 <= bytes.length && bytes.readUInt16LE(0) === 0x5a4d &&
          bytes.readUInt32LE(pe) === 0x00004550 && bytes.readUInt16LE(pe + 4) === 0x8664,
          'The supplied x64 negative is not the exact reviewed helper');
        await rejectBeforeSpawn(bytes);
        phase('wrong-pe-no-spawn');
      }
      // Preserve byte count and PE signature, change only the last stored byte.
      // A passing gate never executes either substituted fixture.
      const altered = Buffer.from(checked.bytes);
      altered[altered.length - 1] ^= 1;
      assert.equal(altered.length, checked.bytes.length);
      assert.equal(altered.readUInt16LE(altered.readUInt32LE(0x3c) + 4),
        checked.bytes.readUInt16LE(checked.bytes.readUInt32LE(0x3c) + 4));
      await rejectBeforeSpawn(altered);
      phase('changed-sha-no-spawn');
    } finally {
      writeFileSync(checked.exe, checked.bytes);
    }
    assert.equal(digest(readFileSync(checked.exe)), checked.want, 'Original exact tested helper was not restored');
    phase('helper-restored');
    const observedPositive = helperSpawns;
    const initial = await serveConfig.read();
    assert.ok(helperSpawns > observedPositive, 'Real positive process launch was not observed');
    assert.equal(initial.config, null); // no existing routes touched
    checkExactRawRead(checked.exe, initial);
    phase('empty-get');
    let lease: Awaited<ReturnType<typeof openGeminiPath>> | undefined;
    // The test explicitly authorizes only an isolated loopback fixture and an
    // inert config on this daemon. This does NOT exercise native app consent.
    const approvedFixture = () => controlled && process.env.COMGU_QA_SYNTHETIC_ONLY === '1';
    assert.ok(approvedFixture());
    const installFixture = async (mapping: ReturnType<typeof baseline>) => {
      await serveConfig.write(mapping, (await serveConfig.read()).etag);
      assert.deepEqual(await current(), mapping);
    };
    try {
      const old = baseline('');
      await installFixture(old);
      phase('seed-post');
      const before = await serveConfig.read();
      checkExactRawRead(checked.exe, before);
      phase('raw-get-nonempty');
      const blank = await inspectGeminiRoute({ ...route, issuer: '' });
      assert.deepEqual(blank, { state: 'available', issuer, reservationRequired: true });
      assert.deepEqual(await serveConfig.read(), before);
      await assert.rejects(openGeminiPath(route, approvedFixture, serveConfig), { message: 'GEMINI_ROUTE_NOT_READY' });
      const currentScope = async () => approvedFixture();
      const declined = await authorizeGeminiPathReservation(route, currentScope, async () => false, serveConfig);
      assert.equal(declined, undefined);
      assert.deepEqual(await serveConfig.read(), before);
      phase('decline-unchanged');
  
      const privateSite = baseline('', false);
      await installFixture(privateSite);
      assert.deepEqual(await inspectGeminiRoute(route), { state: 'conflict', issuer, reason: 'private-443' });
      await assert.rejects(openGeminiPath(route, approvedFixture, serveConfig), { message: 'GEMINI_ROUTE_NOT_READY' });
      assert.deepEqual(await current(), privateSite);
      phase('private-unchanged');
  
      await installFixture(old);
      const staleProof = await authorizeGeminiPathReservation(route, currentScope, async () => true, serveConfig);
      assert.ok(staleProof);
      const movedRoot = baseline('');
      movedRoot.Web[hostPort].Handlers['/'] = fakeForward(44205);
      await installFixture(movedRoot);
      await assert.rejects(openGeminiPath(route, approvedFixture, serveConfig, staleProof), { message: 'GEMINI_ROUTE_NOT_READY' });
      assert.deepEqual(await current(), movedRoot);
      await installFixture(old);
      await assert.rejects(openGeminiPath(route, approvedFixture, serveConfig, staleProof), { message: 'GEMINI_ROUTE_NOT_READY' });
      assert.deepEqual(await current(), old);
      phase('invalidated-proof');
  
      const ready = baseline('');
      const oldRead = await serveConfig.read();
      const approved = await authorizeGeminiPathReservation(route, currentScope, async () => true, serveConfig);
      assert.ok(approved);
      lease = await openGeminiPath(route, approvedFixture, serveConfig, approved);
      const result = structuredClone(ready);
      Object.assign(result.Web[hostPort].Handlers, methods);
      assert.deepEqual(await current(), result);
      assert.deepEqual(await inspectGeminiRoute(route, true), { state: 'mapped', issuer, reservationRequired: true });
      assert.equal((await inspectGeminiRoute(route, false)).reason, 'namespace-conflict'); // no adoption
      phase('exact-three-mounts');
      // Exercise a stale attempt through the actual adapter exactly once.
      // Child exit 4 maps ONLY to signed stock daemon HTTP 412 in this binary.
      const beforeStale = helperSpawns;
      await assert.rejects(serveConfig.write(old, oldRead.etag), { message: 'GEMINI_ROUTE_NOT_READY' });
      assert.equal(helperSpawns, beforeStale + 1, 'Expected exactly one real stale CAS');
      assert.ok(lastHelper?.mode === 'cas' && lastHelper.child.exitCode === 4 && lastHelper.child.signalCode === null,
        'Real stale CAS must be the authenticated stock daemon 412, not a launch or transport failure');
      assert.deepEqual(await current(), result);
      phase('stale-412');
  
      const sibling = '/qa-late-fixture';
      const withNewSibling = structuredClone(result);
      Object.assign(withNewSibling.Web[hostPort].Handlers, { [sibling]: fakeForward(44204) });
      await serveConfig.write(withNewSibling, (await serveConfig.read()).etag);
      await lease.close();
      lease = undefined;
      Object.assign(ready.Web[hostPort].Handlers, { [sibling]: fakeForward(44204) });
      assert.deepEqual(await current(), ready);
      assert.deepEqual(await inspectGeminiRoute(route), { state: 'available', issuer, reservationRequired: true });
      phase('sibling-cleanup');
    } finally {
      if (lease) await lease.close(); // whole synthetic profile is disposed by parent, no user config
    }
  } finally {
    childProcesses.spawn = original;
    syncBuiltinESMExports();
  }
}

if (!app.isPackaged || !isAbsolute(process.env.TEMP ?? '')) throw deny();
const profile = join(process.env.TEMP!, 'comgu-qa-electron-profile');
mkdirSync(profile, { recursive: true });
app.setPath('userData', profile);
app.disableHardwareAcceleration();
void app.whenReady().then(async () => {
  bootPhase('electron-ready');
  await runActualElectronNativeFixture();
  bootPhase('assertions-passed');
  // Windows GUI stdout is not a completion channel. The parent must observe
  // exact file bytes, completed ordered phase receipts and actual process exit 0.
  writeFileSync(result, ['COMGU-NATIVE-PROOF-2', nonce, source, process.arch].join('|') + '\n',
    { encoding:'ascii', flag:'wx' });
  bootPhase('completion-written');
  app.exit(0);
}).catch((error: unknown) => {
  try { bootPhase(error instanceof SidProbeRefusal ? error.receipt : 'app-gate-failed'); }
  catch { /* fixed exit only */ }
  app.exit(51);
});
