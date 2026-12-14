/**
 * Run only on a disposable, clean GitHub-hosted Windows runner.
 * No production feed changes, credentials or app flags to weaken verification.
 * The stable updater gets an in-memory release via its existing Fetcher seam.
 * Both installers and the persisted MCP profile are real. The explicit launch
 * callback uses silent NSIS, not an interactive click or shell.openPath.
 */
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { createReadStream, createWriteStream } from 'node:fs';
import { cp, mkdir, mkdtemp, readFile, stat, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { Readable } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { pathToFileURL } from 'node:url';
import { extractFile, uncache } from '@electron/asar';
import { stripTypeScriptTypes } from 'node:module';
import { RawMcpClient } from './mcp-http-client.mjs';
import { coreSmokeConfig, launchApp, terminateTree, waitForExit } from './smoke-packaged-core.mjs';

const repo = 'Tanaboonnnnn/Com-gu';
const stable = '3.3.12';
const pin = '5c4eb5c08e4a97b8859ee6f05cf4105d65db7232';
// Public GitHub release asset digests. Never trust a latest/ redirect for the baseline.
const stableDigest = {
  x64: '4339a0744b22bce1f8e4d400355a8f84cf003f0352c729913fa685bbedef769b',
  arm64: '623029b1fac49256299fc652e25c246ca62f49c74c0e4acbd1388b28181c10bf'
};
const sourceDigest = '33b4106520f4f106ec714d3e94152cdec90afffbe44f6201ae0214848ab18202';
const site = 'https://github.com/' + repo + '/releases';
const api = 'https://api.github.com/repos/' + repo + '/releases/latest';
const sha = bytes => createHash('sha256').update(bytes).digest('hex');

function required(value, message) {
  if (!value) throw new Error(message);
}
export async function digest(file) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(file)) hash.update(chunk);
  return hash.digest('hex');
}

export async function stableUpdater() {
  const src = execFileSync('git', ['show', pin + ':src/main/updater.ts']);
  required(sha(src) === sourceDigest, 'Stable updater source does not match pinned release');
  // The release module imports Node builtins plus type-only declarations.
  const js = stripTypeScriptTypes(src.toString(), { mode: 'strip' });
  return import('data:text/javascript;base64,' + Buffer.from(js).toString('base64'));
}

// Deliberately receives a callback: local tests can prove the full integrity
// path with inert fixture bytes and never have permission to invoke an installer.
export async function throughUpdater({ updater, arch, version, artifact, expected, stage, launch }) {
  const target = { platform: 'win32', arch };
  const name = 'ComGu-Setup-' + arch + '.exe';
  const tag = 'v' + version;
  const prefix = site + '/download/' + tag + '/';
  const assets = [name, 'SHA256SUMS.txt'].map(name => ({ name, browser_download_url: prefix + name }));
  const seen = [];
  const fetcher = async url => {
    if (url === api) {
      seen.push('metadata');
      return Response.json({ draft: false, prerelease: false, tag_name: tag, html_url: site + '/tag/' + tag, assets });
    }
    if (url === prefix + 'SHA256SUMS.txt') {
      seen.push('manifest');
      return new Response(expected + '  ' + name + '\n');
    }
    if (url === prefix + name) {
      seen.push('installer');
      return new Response(Readable.toWeb(createReadStream(artifact)), {
        headers: { 'content-length': String((await stat(artifact)).size) }
      });
    }
    throw new Error('Unrecognized URL in synthetic feed');
  };
  const result = await updater.checkForUpdate({ currentVersion: stable, target, fetcher });
  required(result.status === 'available' && result.latestVersion === version, 'Stable updater did not offer this release');
  const download = await updater.downloadUpdate({ target, version: result.latestVersion, assets: result.assets, stagingDir: stage, fetcher });
  required(download.status === 'downloaded' && download.sha256 === expected, 'Stable updater refused candidate bytes');
  required(download.installerPath === path.join(stage, name), 'Wrong staged installer path');
  required(seen.join() === 'metadata,manifest,installer', 'Unexpected updater request sequence');
  let calls = 0;
  await updater.installDownloadedUpdate({
    installerPath: download.installerPath, sha256: download.sha256,
    launch: async file => {
      required(++calls === 1 && file === download.installerPath && await digest(file) === expected, 'Unexpected installer launch');
      await launch(file);
    }
  });
  required(calls === 1, 'Verified installer was not handed off');
}

// Diagnostic only. The clock stops before the OS counter query; do not
// mistake a single main process for Electron's full process tree, or a CI
// observation (cold first install versus subsequent starts) for a benchmark.
function observeMainProcess(phase, pid, firstReadMs) {
  let counters = null;
  try {
    required(Number.isSafeInteger(pid) && pid > 0, 'Invalid MCP fixture pid');
    const shell = path.join(process.env.SystemRoot, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
    const sample = JSON.parse(execFileSync(shell, [
      '-NoLogo', '-NoProfile', '-NonInteractive', '-Command',
      'Get-Process -Id ' + pid + ' -ErrorAction Stop | Select-Object WorkingSet64,PrivateMemorySize64 | ConvertTo-Json -Compress'
    ], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'], windowsHide: true, timeout: 3_000 }));
    if (Number.isSafeInteger(sample.WorkingSet64) && Number.isSafeInteger(sample.PrivateMemorySize64)) {
      counters = { workingSetBytes: sample.WorkingSet64, privateBytes: sample.PrivateMemorySize64 };
    }
  } catch { /* A missing diagnostic must not conceal an otherwise useful acceptance result. */ }
  console.log('Windows single launch sample:', JSON.stringify({ phase, firstReadMs: Math.round(firstReadMs), main: counters }));
}

async function verifyProfile(phase, exe, profile, marker, previous) {
  const started = performance.now();
  const { child, url } = await launchApp(exe, profile, marker, 60_000);
  try {
    const client = new RawMcpClient(url);
    try {
      const result = await client.callTool({ name: 'read', arguments: { paths: ['/fixture/kept.txt'] } });
      required(!result.isError && JSON.stringify(result.content).includes('updater-workspace-ok'), 'Workspace was not retained');
    } catch {
      // No MCP URLs, credentials, or raw tool responses in the public build log.
      throw new Error('Installed Core failed the isolated workspace round trip');
    } finally { await client.close(); }
    observeMainProcess(phase, child.pid, performance.now() - started);
    const fingerprint = await digest(path.join(profile, 'mcp-credentials.json'));
    required(!previous || previous === fingerprint, 'Core credentials changed during update or rollback');
    required(await readFile(path.join(profile, 'sessions', 'preserve.txt'), 'utf8') === 'legacy', 'Old local record changed');
    return fingerprint;
  } finally {
    terminateTree(child);
    required(await waitForExit(child, 15_000), 'Test app did not exit');
  }
}

async function main() {
  const { GITHUB_ACTIONS, GITHUB_REPOSITORY, RUNNER_ENVIRONMENT, RUNNER_TEMP } = process.env;
  const arch = process.arch;
  required(process.platform === 'win32' && Object.hasOwn(stableDigest, arch) && GITHUB_ACTIONS === 'true' &&
    GITHUB_REPOSITORY === repo && RUNNER_ENVIRONMENT === 'github-hosted' && RUNNER_TEMP && path.isAbsolute(RUNNER_TEMP),
  'Refusing to install outside an isolated GitHub-hosted Windows runner');
  const version = JSON.parse(await readFile('package.json', 'utf8')).version;
  required(/^\d+\.\d+\.\d+$/.test(version), 'Expected a stable target version');
  const updater = await stableUpdater();
  const name = 'ComGu-Setup-' + arch + '.exe';
  const root = await mkdtemp(path.join(RUNNER_TEMP, 'comgu-upgrade-'));
  const stableFile = path.join(root, name);
  const target = path.join(root, 'app');
  const exe = path.join(target, 'ComGu.exe');
  const archive = path.join(target, 'resources', 'app.asar');
  const artifact = path.resolve('release', name);
  const expected = await digest(artifact);
  const profile = path.join(root, 'profile');
  const backup = path.join(root, 'pre-upgrade-snapshot');
  const marker = path.join(root, 'ready.json');
  const workspace = path.join(root, 'workspace');
  const response = await fetch(site + '/download/v' + stable + '/' + name, { signal: AbortSignal.timeout(240_000) });
  required(response.ok && response.body, 'Stable release installer unavailable');
  await pipeline(Readable.fromWeb(response.body), createWriteStream(stableFile, { flags: 'wx' }));
  required(await digest(stableFile) === stableDigest[arch], 'Incorrect stable release digest');
  console.log('Stable baseline pinned:', pin, arch, stableDigest[arch]);
  const install = async (file, wanted, hash) => {
    required(await digest(file) === hash, 'Installer changed before execution');
    // /D must be last and unquoted for NSIS, including paths with spaces.
    execFileSync(file, ['/S', '/currentuser', '/D=' + target], {
      stdio: 'ignore', windowsHide: true, windowsVerbatimArguments: true, timeout: 180_000
    });
    uncache(archive);
    const actual = JSON.parse(extractFile(archive, 'package.json').toString()).version;
    required(actual === wanted, 'Unexpected installed app version: ' + actual);
    console.log('Installed version:', actual);
  };
  await install(stableFile, stable, stableDigest[arch]);
  await mkdir(workspace);
  await mkdir(path.join(profile, 'sessions'), { recursive: true });
  await writeFile(path.join(workspace, 'kept.txt'), 'updater-workspace-ok');
  await writeFile(path.join(profile, 'sessions', 'preserve.txt'), 'legacy');
  await writeFile(path.join(profile, 'config.json'), JSON.stringify(coreSmokeConfig(workspace, false)));
  const previous = await verifyProfile('baseline', exe, profile, marker);
  await cp(profile, backup, { recursive: true, force: false, errorOnExist: true });
  await throughUpdater({
    updater, arch, version, artifact, expected, stage: path.join(root, 'updates', 'v' + version),
    launch: file => install(file, version, expected)
  });
  const rollback = async () => {
    // Binary-only rollback against the pre-upgrade snapshot. Never reuse a
    // migrated profile as proof that downgrade is supported.
    await install(stableFile, stable, stableDigest[arch]);
    await verifyProfile('rollback', exe, backup, marker, previous);
    console.log('PASS stable version reopened the pre-upgrade snapshot; workspace and Core identity preserved');
  };
  try {
    await verifyProfile('candidate', exe, profile, marker, previous);
    console.log('PASS stable updater, staged SHA-256, silent handoff, installed profile; candidate:', expected);
    if (process.argv.includes('--gemini-setup-qa')) {
      const { checkGeminiSetup } = await import('./smoke-windows-gemini-setup.mjs');
      await checkGeminiSetup({ exe, profile });
      await verifyProfile('after Gemini Setup', exe, profile, marker, previous);
    }
  } catch (error) {
    // Preserve the first failing check even if the rollback probe also fails.
    await rollback().catch(() => console.error('The rollback probe also failed'));
    throw error;
  }
  await rollback();
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main().catch(error => {
    console.error(error instanceof Error ? error.message : 'Windows upgrade acceptance failed');
    process.exitCode = 1;
  });
}
