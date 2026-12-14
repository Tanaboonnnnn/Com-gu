import { spawn, spawnSync } from 'node:child_process';
import { promises as fs } from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const args = process.argv.slice(2);
const dirIndex = args.indexOf('--dir');
const dir = dirIndex >= 0 ? path.resolve(args[dirIndex + 1]) : null;
if (!dir) throw new Error('Usage: node scripts/smoke-cli.mjs --dir <unpacked ComGu-CLI directory>');
const entry = path.join(dir, 'bin', 'comgu.mjs');
const bundleFiles = [];
const walk = async (directory) => {
  for (const item of await fs.readdir(directory, { withFileTypes: true })) {
    const target = path.join(directory, item.name);
    if (item.isDirectory()) await walk(target);
    else if (item.isFile() && target.endsWith('.mjs')) bundleFiles.push(target);
  }
};
await walk(path.join(dir, 'bin'));
for (const file of bundleFiles) {
  const source = await fs.readFile(file, 'utf8');
  for (const forbidden of [
    'from "electron"',
    'import("electron")',
    'setAgentBinder(',
    'restoreSwarm(',
    'startBridge(',
    'BrowserWindow'
  ]) {
    if (source.includes(forbidden)) throw new Error(`CLI bundle ${path.basename(file)} unexpectedly contains ${forbidden}`);
  }
}
const manifest = JSON.parse(await fs.readFile(path.join(dir, 'package.json'), 'utf8'));
if (manifest.dependencies?.electron || manifest.devDependencies?.electron) throw new Error('CLI package must not depend on Electron');

const profile = await fs.mkdtemp(path.join(os.tmpdir(), 'comgu-cli-smoke-'));
const run = (argv, timeout = 15_000) => spawnSync(process.execPath, [entry, ...argv], { cwd: dir, encoding: 'utf8', timeout });
try {
  const setup = run(['setup', '--profile', profile, '--name', 'smoke-machine', '--json']);
  if (setup.status !== 0) throw new Error(`CLI setup smoke failed: ${setup.stderr}`);
  const owner = spawn(process.execPath, [entry, 'start', '--profile', profile], { cwd: dir, stdio: 'ignore' });
  const ownerExit = new Promise((resolve) => {
    owner.once('error', () => resolve({ code: null, signal: 'process error' }));
    owner.once('exit', (code, signal) => resolve({ code, signal }));
  });
  const waitForExit = async (timeout) => {
    let timer;
    try {
      return await Promise.race([ownerExit, new Promise((resolve) => {
        timer = setTimeout(() => resolve(null), timeout);
      })]);
    } finally {
      clearTimeout(timer);
    }
  };
  try {
    let lastFailure = 'no response';
    let running = false;
    const deadline = Date.now() + 10_000;
    while (Date.now() < deadline) {
      const status = run(['status', '--profile', profile, '--json'], Math.max(1, deadline - Date.now()));
      if (Date.now() >= deadline) throw new Error('CLI owner/status smoke failed: readiness timed out');
      if (status.status === 0) {
        // The control socket owns the profile before initialization resolves. A successful
        // status can therefore say "starting" with no machine yet, not "running".
        const parsed = JSON.parse(status.stdout);
        const loadingMachine = parsed.runtime === 'starting' && parsed.machine === null;
        if (parsed.mode !== 'cli' || (!loadingMachine && parsed.machine?.name !== 'smoke-machine')) {
          throw new Error('CLI status returned the wrong owner identity');
        }
        if (parsed.runtime === 'running') {
          running = true;
          break;
        }
        if (parsed.runtime !== 'starting') throw new Error('CLI status returned an unexpected runtime state');
        lastFailure = 'runtime still starting';
      } else {
        lastFailure = status.stderr || 'no response';
      }
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    if (!running) throw new Error(`CLI owner/status smoke failed: ${lastFailure}`);
    const stop = run(['stop', '--profile', profile]);
    if (stop.status !== 0) throw new Error(`CLI stop smoke failed: ${stop.stderr}`);
    const exit = await waitForExit(10_000);
    if (!exit || exit.code !== 0 || exit.signal !== null) {
      throw new Error('CLI owner did not exit cleanly: ' + (exit?.signal ?? exit?.code ?? 'timeout'));
    }
  } finally {
    if (owner.exitCode === null && owner.signalCode === null) {
      owner.kill();
      if (!await waitForExit(5_000)) {
        owner.kill('SIGKILL');
        if (!await waitForExit(5_000)) throw new Error('CLI smoke owner failed to terminate');
      }
    }
  }
} finally {
  await fs.rm(profile, { recursive: true, force: true });
}
console.log('comgu-cli-smoke-ok');
