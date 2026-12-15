// One-time handoff of this job's tested Windows installer, not release approval.
// Never copy the release directory, test profiles, logs, or connection details.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { constants, createReadStream } from 'node:fs';
import { copyFile, lstat, mkdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const repo = 'Tanaboonnnnn/Com-gu';
const ref = 'refs/heads/candidate/v4.1.0-stable-qa';
const parent = 'ec587c5421c7943e3fb4adb3db7f4a9e7c4b0471';
const version = '4.1.0';

function required(value, reason) {
  if (!value) throw new Error(reason);
}

function checkRunner(env, platform, arch) {
  required(platform === 'win32' && ['x64', 'arm64'].includes(arch) && env.TARGET_ARCH === arch &&
    env.GITHUB_ACTIONS === 'true' && env.RUNNER_ENVIRONMENT === 'github-hosted' &&
    env.GITHUB_REPOSITORY === repo && env.GITHUB_REF === ref && env.GITHUB_EVENT_NAME === 'push' &&
    env.GITHUB_RUN_ATTEMPT === '1' && /^[1-9][0-9]*$/.test(env.GITHUB_RUN_ID ?? ''),
  'Windows handoff requires the authorized first-attempt GitHub-hosted Windows runner');
}

export function handoffReceipt({ env, event, platform, arch, git, version: candidateVersion }) {
  checkRunner(env, platform, arch);
  const commit = env.GITHUB_SHA;
  required(/^[a-f0-9]{40}$/.test(commit ?? '') && git.head === commit &&
    git.parents === parent && /^[a-f0-9]{40}$/.test(git.tree ?? ''),
  'Windows handoff checkout is not a single successor of the reviewed tree');
  const message = event.head_commit?.message;
  required(event.repository?.full_name === repo && event.ref === ref && event.before === parent &&
    event.after === commit && event.forced === false && event.deleted === false && event.created === false &&
    event.commits?.length === 1 && event.commits[0].id === commit && event.head_commit?.id === commit &&
    typeof message === 'string' && message.includes('[native-qa]') && message.includes('[retain-once-v4.1.0]'),
  'Windows handoff requires the specifically marked, one-commit fast-forward');
  const sha256 = env.COMGU_BUILT_INSTALLER_SHA256;
  required(candidateVersion === version && /^[a-f0-9]{64}$/.test(sha256 ?? ''),
    'Windows handoff requires a verified 4.1.0 build receipt');
  return { scope: 'windows-upgrade-manual-qa-only-not-release', version, target: 'win32-' + arch,
    file: 'ComGu-Setup-' + arch + '.exe', sha256, commit, tree: git.tree,
    runId: env.GITHUB_RUN_ID, runAttempt: env.GITHUB_RUN_ATTEMPT };
}

async function digest(file) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(file)) hash.update(chunk);
  return hash.digest('hex');
}

export async function stageWindowsHandoff({ context, releaseDir, runnerTemp }) {
  const receipt = handoffReceipt(context);
  required(path.isAbsolute(releaseDir) && path.isAbsolute(runnerTemp) &&
    (await lstat(releaseDir)).isDirectory() && (await lstat(runnerTemp)).isDirectory(),
  'Windows handoff requires real package and runner directories');
  const source = path.join(releaseDir, receipt.file);
  const stats = await lstat(source);
  required(stats.isFile() && stats.size > 0, 'Windows handoff requires one regular installer');
  required(await digest(source) === receipt.sha256, 'Tested installer does not match the built SHA-256');
  const stage = path.join(runnerTemp, 'comgu-v410-windows-handoff');
  await mkdir(stage, { mode: 0o700 });
  const target = path.join(stage, receipt.file);
  await copyFile(source, target, constants.COPYFILE_EXCL);
  required(await digest(target) === receipt.sha256, 'Staged installer does not match the built SHA-256');
  await writeFile(path.join(stage, 'manifest.json'), JSON.stringify(receipt) + '\n', { flag: 'wx', mode: 0o600 });
  return receipt;
}

async function main() {
  const { env, platform, arch } = process;
  checkRunner(env, platform, arch);
  required(process.argv.length === 2 && path.isAbsolute(env.GITHUB_EVENT_PATH ?? ''),
    'Windows handoff requires the runner event file and no arguments');
  const event = JSON.parse(await readFile(env.GITHUB_EVENT_PATH, 'utf8'));
  const [head, parents, tree] = execFileSync('git', ['show', '-s', '--format=%H%n%P%n%T', 'HEAD'],
    { encoding: 'utf8' }).trim().split(/\r?\n/);
  const candidateVersion = JSON.parse(await readFile('package.json', 'utf8')).version;
  const receipt = await stageWindowsHandoff({
    context: { env, event, platform, arch, git: { head, parents, tree }, version: candidateVersion },
    releaseDir: path.resolve('release'),
    runnerTemp: env.RUNNER_TEMP ?? ''
  });
  console.log('Verified 24-hour Windows QA handoff:', receipt.target, receipt.sha256);
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main().catch(error => {
    console.error(error instanceof Error ? error.message : 'Windows QA handoff failed');
    process.exitCode = 1;
  });
}
