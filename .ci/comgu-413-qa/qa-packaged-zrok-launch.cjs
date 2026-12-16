'use strict';

// QA only: PowerShell backgrounds a GUI executable at the end of a
// pipeline. Wait for the real packaged process through bounded Node stdio.
const fs = require('node:fs');
const { spawnSync } = require('node:child_process');
const { createHash } = require('node:crypto');
const path = require('node:path').win32;

const branch = 'refs/heads/candidate/gemini-activity-v4.1.3-qa';
const sourceTree = 'f43bd6a44b4acfe63e380203a193ce58bef3758f';
const fixtureDigest = '0a35644b356baeea0ca06dab46be0cfe9baf8f8de2de6e7f8497db1161a8a5ff';
const pass = 'PASS packaged zrok2 local gateway, confidential PKCE, issuer isolation and revocation. No hosted zrok or Gemini.';
const phases = ['admission', 'packaged-dependencies', 'pre-admission', 'local-admission', 'local-confidential-pkce', 'cross-provider-scope'];
const timeout = 30_000;
const maxBuffer = 4096;
const drive = /^[a-z]:[\\/]/i;
const hash40 = /^[a-f0-9]{40}$/;
const native = {
  real: fs.realpathSync.native,
  stat: fs.lstatSync,
  names: dir => fs.readdirSync(dir, { withFileTypes: true }),
  exists: fs.existsSync,
  read(p, size) {
    const fd = fs.openSync(p, 'r');
    try {
      const buffer = Buffer.alloc(size + 1);
      let offset = 0, n;
      while (offset < buffer.length && (n = fs.readSync(fd, buffer, offset, buffer.length - offset, offset)) > 0)
        offset += n;
      return buffer.subarray(0, offset);
    } finally { fs.closeSync(fd); }
  },
  spawnSync
};

class Refusal extends Error {}
function must(condition, stage) { if (!condition) throw new Refusal(stage); }
function bound(stage, step) {
  try { return step(); }
  catch (error) { throw error instanceof Refusal ? error : new Refusal(stage); }
}
const same = (a, b) => a.toLowerCase() === b.toLowerCase();
function directory(p, io, stage, exact = false) {
  must(typeof p === 'string' && drive.test(p), stage);
  const real = io.real(p);
  const stat = io.stat(exact ? p : real);
  must(drive.test(real) && stat.isDirectory() && !stat.isSymbolicLink() && (!exact || same(real, p)), stage);
  return real;
}
function regular(p, io, stage, cap = Infinity) {
  const stat = io.stat(p);
  must(stat.isFile() && !stat.isSymbolicLink() && stat.size > 0 && stat.size <= cap && same(io.real(p), p), stage);
  return stat.size;
}

function plan(proc, scriptDir, io = native) {
  const e = proc.env;
  const arch = proc.arch;
  must(e.GITHUB_ACTIONS === 'true' && e.GITHUB_JOB === 'package' && e.GITHUB_REF === branch &&
    e.GITHUB_REPOSITORY === 'Tanaboonnnnn/Com-gu' && e.GITHUB_REPOSITORY_ID === '1350683466' &&
    e.GITHUB_ACTOR === 'Tanaboonnnnn' && e.GITHUB_ACTOR_ID === '160036858' && e.GITHUB_TRIGGERING_ACTOR === 'Tanaboonnnnn' &&
    e.GITHUB_EVENT_NAME === 'push' && e.GITHUB_RUN_ATTEMPT === '1' && /^[1-9]\d{0,17}$/.test(e.GITHUB_RUN_ID ?? '') &&
    e.RUNNER_ENVIRONMENT === 'github-hosted' && e.RUNNER_OS === 'Windows' &&
    e.COMGU_STAGE_413_SOURCE_TREE === sourceTree && hash40.test(e.COMGU_STAGE_413_SOURCE_SHA ?? '') &&
    hash40.test(e.GITHUB_SHA ?? '') && e.COMGU_TEST_LOCAL_FETCH === '1' && !e.ELECTRON_RENDERER_URL &&
    e.ELECTRON_RUN_AS_NODE === undefined, 'runner-context');
  must(proc.platform === 'win32' && proc.version === 'v22.24.0' && ['x64', 'arm64'].includes(arch) &&
    e.RUNNER_ARCH === arch.toUpperCase() && proc.argv.length === 2, 'node-runtime');
  bound('node-cache', () => {
    const cache = directory(e.RUNNER_TOOL_CACHE, io, 'node-cache');
    const expected = path.join(cache, 'node', '22.24.0', arch, 'node.exe');
    regular(expected, io, 'node-cache', 128 * 1024 * 1024);
    must(same(io.real(proc.execPath), expected), 'node-cache');
  });
  const fixture = bound('fixture-pin', () => {
    const temp = directory(e.RUNNER_TEMP, io, 'fixture-pin');
    const parent = path.join(temp, 'comgu-v413-qa', '.ci', 'comgu-413-qa');
    must(same(directory(scriptDir, io, 'fixture-pin'), directory(parent, io, 'fixture-pin', true)), 'fixture-pin');
    const entry = path.join(parent, 'packaged-zrok-smoke.mjs');
    const size = regular(entry, io, 'fixture-pin', 32_768);
    const bytes = io.read(entry, size);
    must(bytes.length === size && createHash('sha256').update(bytes).digest('hex') === fixtureDigest, 'fixture-pin');
    return entry;
  });
  return bound('package-layout', () => {
    const workspace = directory(e.GITHUB_WORKSPACE, io, 'package-layout');
    must(same(io.real(proc.cwd()), workspace), 'package-layout');
    const release = directory(path.join(workspace, 'release'), io, 'package-layout', true);
    const candidates = io.names(release).filter(entry => entry.isDirectory() && /^win.*-unpacked$/i.test(entry.name) &&
      io.exists(path.join(release, entry.name, 'ComGu.exe')));
    const allowed = arch === 'x64' ? ['win-unpacked', 'win-x64-unpacked'] : ['win-arm64-unpacked'];
    must(candidates.length === 1 && allowed.includes(candidates[0].name), 'package-layout');
    const cwd = directory(path.join(release, candidates[0].name), io, 'package-layout', true);
    const exe = path.join(cwd, 'ComGu.exe');
    regular(exe, io, 'package-layout');
    const resources = directory(path.join(cwd, 'resources'), io, 'package-layout', true);
    const gateway = directory(path.join(resources, 'gemini-preview'), io, 'package-layout', true);
    return { exe, cwd, args: [fixture, gateway], env: { ...e, ELECTRON_RUN_AS_NODE: '1' } };
  });
}

const exactLine = (bytes, line) => bytes.equals(Buffer.from(line + '\n')) || bytes.equals(Buffer.from(line + '\r\n'));
function observe(p, io = native) {
  const result = bound('child-launch', () => io.spawnSync(p.exe, p.args, {
    cwd: p.cwd, env: p.env, shell: false, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'], timeout, maxBuffer
  }));
  if (result.error) {
    const code = result.error.code;
    throw new Refusal(code === 'ETIMEDOUT' ? 'child-timeout' : code === 'ENOBUFS' ? 'child-output-cap' : 'child-launch');
  }
  must(!result.signal, 'child-signal');
  const { stdout, stderr, status } = result;
  must(Buffer.isBuffer(stdout) && Buffer.isBuffer(stderr), 'receipt-invalid');
  must(stdout.length <= maxBuffer && stderr.length <= maxBuffer, 'child-output-cap');
  if (status !== 0) {
    const phase = !stdout.length && phases.find(tag => exactLine(stderr, 'Packaged zrok fixture failed: ' + tag));
    throw new Refusal(phase ? 'fixture-' + phase : 'child-exit');
  }
  must(stdout.length > 0 || stderr.length > 0, 'receipt-missing');
  must(stderr.length === 0 && exactLine(stdout, pass), 'receipt-invalid');
  return pass;
}
if (require.main === module) {
  try { console.log(observe(plan(process, __dirname))); }
  catch (error) {
    console.log('Packaged zrok QA refused: ' + (error instanceof Refusal ? error.message : 'unexpected'));
    process.exitCode = 1;
  }
}
module.exports = { plan, observe, pass };
