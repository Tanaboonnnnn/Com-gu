'use strict';

const fs = require('node:fs');
const { spawn } = require('node:child_process');
const { createHash } = require('node:crypto');
const path = require('node:path').win32;
const { performance } = require('node:perf_hooks');

const scriptSha256 = 'ccfe1296a06ac91589956534b7a231ec2eb8d03576dc1276e8a3da4c447a378b';
const sourceTree = 'f43bd6a44b4acfe63e380203a193ce58bef3758f';
const branch = 'refs/heads/candidate/gemini-activity-v4.1.3-qa';
const hash40 = /^[0-9a-f]{40}$/;
const volume = /^[a-z]:[\\/]/i;
const timeout = 10_000;
const cleanupLimit = 4_000;
const maxOutput = 2048;
const native = {
  real: fs.realpathSync.native,
  stat: fs.lstatSync,
  read(p, n) {
    const fd = fs.openSync(p, 'r');
    try {
      const bytes = Buffer.alloc(n + 1);
      let len = 0, read;
      while (len < bytes.length && (read = fs.readSync(fd, bytes, len, bytes.length - len, len)) > 0) {
        len += read;
      }
      return bytes.subarray(0, len);
    } finally { fs.closeSync(fd); }
  },
  spawn,
  clock: () => Date.now(),
  mono: () => performance.now(),
  timer: setTimeout,
  clear: clearTimeout,
};

class Refusal extends Error {}
function must(condition, reason) { if (!condition) throw new Refusal(reason); }
function protect(reason, check) {
  try { return check(); }
  catch (error) { throw error instanceof Refusal ? error : new Refusal(reason); }
}
function dir(realPath, io, reason, exact = false) {
  return protect(reason, () => {
    must(typeof realPath === 'string' && volume.test(realPath), reason);
    const real = io.real(realPath);
    const stat = io.stat(real);
    must(volume.test(real) && stat.isDirectory() && !stat.isSymbolicLink() &&
      (!exact || real === realPath), reason);
    return real;
  });
}
function file(p, io, reason, maxSize) {
  return protect(reason, () => {
    const stat = io.stat(p);
    must(stat.isFile() && !stat.isSymbolicLink() && Number.isSafeInteger(stat.size) &&
      stat.size > 0 && stat.size <= maxSize && io.real(p) === p, reason);
    return stat.size;
  });
}
function plan(proc, scriptDir, io = native) {
  const e = proc.env;
  must(e.GITHUB_ACTIONS === 'true' && e.GITHUB_JOB === 'package' && e.GITHUB_REF === branch &&
    e.GITHUB_REPOSITORY === 'Tanaboonnnnn/Com-gu' && e.GITHUB_REPOSITORY_ID === '1350683466' &&
    e.GITHUB_ACTOR_ID === '160036858' && e.GITHUB_EVENT_NAME === 'push' &&
    e.GITHUB_RUN_ATTEMPT === '1' && /^[1-9]\d{0,17}$/.test(e.GITHUB_RUN_ID || '') &&
    e.RUNNER_ENVIRONMENT === 'github-hosted' && e.RUNNER_OS === 'Windows' && e.RUNNER_ARCH === 'ARM64' &&
    e.COMGU_STAGE_413_SOURCE_TREE === sourceTree && hash40.test(e.COMGU_STAGE_413_SOURCE_SHA || '') &&
    hash40.test(e.GITHUB_SHA || '') && e.COMGU_QA_ARM_INBOX_READY === undefined,
  'runner-context');
  must(proc.platform === 'win32' && proc.arch === 'arm64' && proc.version === 'v22.24.0', 'node-runtime');

  const cwd = dir(e.GITHUB_WORKSPACE, io, 'workspace');
  protect('workspace', () => must(io.real(proc.cwd()) === cwd, 'workspace'));
  const cache = dir(e.RUNNER_TOOL_CACHE, io, 'node-cache');
  const node = path.join(cache, 'node', '22.24.0', 'arm64', 'node.exe');
  file(node, io, 'node-cache', 128 * 1024 * 1024);
  protect('node-cache', () => must(io.real(proc.execPath) === node, 'node-cache'));

  let system = dir(e.SystemRoot, io, 'stock-inbox');
  for (const part of ['System32', 'WindowsPowerShell', 'v1.0']) {
    system = dir(path.join(system, part), io, 'stock-inbox', true);
  }
  const executable = path.join(system, 'powershell.exe');
  file(executable, io, 'stock-inbox', 4 * 1024 * 1024);

  const script = path.join(dir(scriptDir, io, 'probe-script'), 'qa-arm-inbox-probe.ps1');
  const size = file(script, io, 'probe-script', 4096);
  const bytes = protect('probe-script', () => io.read(script, size));
  must(bytes.length === size && createHash('sha256').update(bytes).digest('hex') === scriptSha256,
    'probe-script');
  const encoded = Buffer.from(bytes.toString('utf8'), 'utf16le').toString('base64');
  const args = ['-NoLogo', '-NoProfile', '-NonInteractive', '-EncodedCommand', encoded];
  return { cwd, executable, args,
    receipt: ['inbox-ps51', e.COMGU_STAGE_413_SOURCE_SHA, e.GITHUB_SHA, e.GITHUB_RUN_ID, '1'].join(':') };
}

function observe(p, io = native) {
  return new Promise((resolve, reject) => {
    let live;
    const wall = io.clock(), beginning = io.mono();
    try {
      live = io.spawn(p.executable, p.args, {
        cwd: p.cwd, shell: false, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe']
      });
    } catch { reject(new Refusal('probe-launch')); return; }
    let count = 0, stderr = 0, chunks = [], ended = false, stopping = null, clock, cleanup;
    function finish(reason) {
      if (ended) return;
      ended = true;
      io.clear(clock);
      io.clear(cleanup);
      if (reason) reject(new Refusal(reason));
      else resolve(p.receipt);
    }
    function stop(reason) {
      if (ended || stopping) return;
      stopping = reason;
      chunks = [];
      cleanup = io.timer(() => finish('probe-cleanup'), cleanupLimit);
      try { if (live.exitCode === null) live.kill(); } catch { /* require close */ }
    }
    function bytes(part, err) {
      count += part.length;
      if (err) stderr += part.length;
      if (count > maxOutput) stop('probe-size');
      else if (!err && !stopping) chunks.push(part);
    }
    live.stdout.on('data', b => bytes(b, false));
    live.stderr.on('data', b => bytes(b, true));
    live.on('error', () => stopping ? undefined : finish('probe-launch'));
    live.on('close', (code, signal) => {
      if (stopping) { finish(stopping); return; }
      if (io.mono() - beginning > timeout) { finish('probe-timeout'); return; }
      const output = Buffer.concat(chunks).toString('latin1');
      const m = /^COMGU-ARM-PS51 ([1-9]\d{0,10}) ([1-9]\d{12})\r?\n$/.exec(output);
      if (code !== 0 || signal || stderr !== 0 || !m || m[0] !== output || Number(m[1]) !== live.pid ||
          Number(m[2]) < wall - 1000 || Number(m[2]) > io.clock() + 1000) {
        finish('probe-result'); return;
      }
      finish();
    });
    clock = io.timer(() => stop('probe-timeout'), timeout);
  });
}

if (require.main === module) {
  Promise.resolve().then(() => {
    must(process.argv.length === 2, 'runner-context');
    return observe(plan(process, __dirname));
  }).then(receipt => console.log(receipt)).catch(error => {
    console.error('ARM64 inbox preflight refused: ' + (error instanceof Refusal ? error.message : 'unexpected'));
    process.exitCode = 1;
  });
}
module.exports = { plan, observe };
