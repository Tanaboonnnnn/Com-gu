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
import { cp, mkdir, mkdtemp, readFile, readdir, stat, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { Readable } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { pathToFileURL } from 'node:url';
import { extractFile, uncache } from '@electron/asar';
import { stripTypeScriptTypes } from 'node:module';
import { RawMcpClient } from './mcp-http-client.mjs';
import { coreSmokeConfig, expectedCoreTools, launchApp, terminateTree, waitForExit } from './smoke-packaged-core.mjs';
import { from410, from411, seedUpgradeProfile } from './gemini-upgrade-fixture.mjs';

const repo = 'Tanaboonnnnn/Com-gu';
const stableQaRef = 'refs/heads/candidate/v4.1.0-stable-qa';
const pathUpgradeRef = 'refs/heads/candidate/gemini-path-v4.1.2-qa';
const geminiUpgradeRef = 'refs/heads/candidate/gemini-upgrade-windows-qa';
// Each probe starts at its own published release. An upgrade-only check is
// not a substitute for native consent, and never changes an existing gate.
const legacy = {
  stable: '3.3.12',
  pin: '5c4eb5c08e4a97b8859ee6f05cf4105d65db7232',
  stableDigest: {
    x64: '4339a0744b22bce1f8e4d400355a8f84cf003f0352c729913fa685bbedef769b',
    arm64: '623029b1fac49256299fc652e25c246ca62f49c74c0e4acbd1388b28181c10bf'
  },
  sourceDigest: '33b4106520f4f106ec714d3e94152cdec90afffbe44f6201ae0214848ab18202'
};
const current = {
  stable: '4.0.0',
  pin: 'fa664f789334d4cf447a2162d49a71ea99e15dc3',
  stableDigest: {
    x64: '1f090e81b9c95d592ce1f26a5a79f4673dd6cf9b8ec3acf8a8b3f69ebaa82f01',
    arm64: '9c701f6cad5cce737ddccc70c149256ac2fa18e57b7e4fb314903aced7fc030d'
  },
  sourceDigest: '76fca17dcfbfd9adc10317533e8dd3f18c9d1025cfdbdbd97d5116530544f56f'
};
const baseline = probe => probe === 'gemini-path-upgrade' ? from411 :
  probe === 'gemini-upgrade' ? from410 :
  probe === 'prepair' || probe === 'upgrade' ? current : legacy;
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

export async function stableUpdater(probe) {
  const { pin, sourceDigest } = baseline(probe);
  const src = execFileSync('git', ['show', pin + ':src/main/updater.ts']);
  required(sha(src) === sourceDigest, 'Stable updater source does not match pinned release');
  // The release module imports Node builtins plus type-only declarations.
  const js = stripTypeScriptTypes(src.toString(), { mode: 'strip' });
  return import('data:text/javascript;base64,' + Buffer.from(js).toString('base64'));
}

// Seed the installed profile with the prior release's pairing implementation,
// even if the candidate later changes the file format. Only Node builtins.
export const pairingFrom410 = () => pinnedPairing(from410);
export const pairingFrom411 = () => pinnedPairing(from411);
async function pinnedPairing(release) {
  const source = execFileSync('git', ['show', release.pin + ':extras/gemini-preview/pairing.mjs']);
  required(sha(source) === '3db1db910417c3e624a15875504f8e782caff74da7f1775ef7e1c9643bfa60fb',
    'Unexpected ' + release.stable + ' pairing source');
  return (await import('data:text/javascript;base64,' + source.toString('base64'))).createPairing;
}

// Fail before touching a native installer and at the standalone updater seam.
// An equal-version replacement is never evidence for this branch's upgrade.
function needsBuildReceipt(probe, ref) {
  return probe === 'gemini-path-upgrade' || probe === 'gemini-upgrade' || probe === 'upgrade' ||
    (probe === null && (ref === stableQaRef || ref === pathUpgradeRef));
}

function checkBuildReceipt(probe, version, expected, builtDigest, ref) {
  if (!needsBuildReceipt(probe, ref)) return;
  if (probe === 'gemini-path-upgrade') {
    required(ref === pathUpgradeRef && baseline(probe).stable === '4.1.1' && version === '4.1.2',
      'Expected the 4.1.1 to 4.1.2 path upgrade on its dedicated QA branch');
  }
  if (probe === 'upgrade') {
    required(baseline(probe).stable === '4.0.0' && version === '4.1.0', 'Expected the 4.0.0 to 4.1.0 upgrade');
  }
  if (probe === 'gemini-upgrade') {
    const [major, minor, patch] = version.split('.').map(Number);
    required(ref === geminiUpgradeRef && /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(version) &&
      [major, minor, patch].every(Number.isSafeInteger) &&
      (major > 4 || (major === 4 && (minor > 1 || (minor === 1 && patch > 0)))),
    'Expected a stable upgrade from 4.1.0 on its dedicated QA branch');
  }
  required(/^[a-f0-9]{64}$/.test(expected) && expected === builtDigest, 'Installer does not match the same-job package digest');
}

// Deliberately receives a callback: local tests can prove the full integrity
// path with inert fixture bytes and never have permission to invoke an installer.
export async function throughUpdater({ updater, arch, version, artifact, expected, stage, launch, probe, builtDigest, ref }) {
  checkBuildReceipt(probe, version, expected, builtDigest, ref);
  const { stable } = baseline(probe);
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
  if (probe === 'prepair' && version === stable) {
    required(result.status === 'current' && result.latestVersion === stable && seen.join() === 'metadata',
      'An equal version must not be offered by the updater');
    return 'same-version-not-offered'; // No download, staging or launch through the updater.
  }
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
  return 'updater';
}

// Version alone cannot distinguish installed builds when candidate and stable
// metadata match. Verify the installed archive against this build's unpacked
// output, and compare the restored archive to the exact baseline again.
async function candidateArchiveDigest(arch) {
  const names = arch === 'arm64' ? ['win-arm64-unpacked'] : ['win-unpacked', 'win-x64-unpacked'];
  const dirs = (await readdir('release', { withFileTypes: true }))
    .filter(item => item.isDirectory() && names.includes(item.name));
  required(dirs.length === 1, 'Expected exactly one matching unpacked app');
  return digest(path.join('release', dirs[0].name, 'resources', 'app.asar'));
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

async function verifyProfile(phase, exe, profile, marker, previous, existing) {
  const started = performance.now();
  const { child, url } = await launchApp(exe, profile, marker, 60_000);
  try {
    const client = new RawMcpClient(url);
    try {
      const result = await client.callTool({ name: 'read', arguments: { paths: ['/fixture/kept.txt'] } });
      required(!result.isError && JSON.stringify(result.content).includes('updater-workspace-ok'), 'Workspace was not retained');
      if (existing) {
        const other = await client.callTool({ name: 'read', arguments: { paths: ['/other/kept.txt'] } });
        required(!other.isError && JSON.stringify(other.content).includes('other-workspace-ok'), 'GPT-only folder changed');
        const tools = (await client.listTools()).tools.map(tool => tool.name);
        required(JSON.stringify(tools) === JSON.stringify(expectedCoreTools(false)), 'Read-only Core permissions changed');
      }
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
    await existing?.verify(profile);
  }
}

// Never substitute an upgrade-only run for pre-pair or native consent QA.
// The original 3.3.12 updater check has no flag, including on the stable branch.
export function setupProbe(args, ref) {
  if (args.length === 0) return null;
  if (args.length === 1 && args[0] === '--gemini-setup-qa' &&
      ref === 'refs/heads/candidate/gemini-setup-windows-qa') return 'native';
  if (args.length === 1 && args[0] === '--gemini-prepair-qa' &&
      ref === 'refs/heads/candidate/gemini-combined-windows-qa') return 'prepair';
  if (args.length === 1 && args[0] === '--stable-upgrade-qa' &&
      ref === stableQaRef) return 'upgrade';
  if (args.length === 1 && args[0] === '--gemini-upgrade-qa' &&
      ref === geminiUpgradeRef) return 'gemini-upgrade';
  if (args.length === 1 && args[0] === '--gemini-path-upgrade-qa' &&
      ref === pathUpgradeRef) return 'gemini-path-upgrade';
  throw new Error('Unexpected Windows Setup QA mode or branch');
}

async function main() {
  const ref = process.env.GITHUB_REF;
  const probe = setupProbe(process.argv.slice(2), ref);
  const { stable, pin, stableDigest } = baseline(probe);
  const { GITHUB_ACTIONS, GITHUB_REPOSITORY, RUNNER_ENVIRONMENT, RUNNER_TEMP } = process.env;
  const arch = process.arch;
  required(process.platform === 'win32' && Object.hasOwn(stableDigest, arch) && GITHUB_ACTIONS === 'true' &&
    GITHUB_REPOSITORY === repo && RUNNER_ENVIRONMENT === 'github-hosted' && RUNNER_TEMP && path.isAbsolute(RUNNER_TEMP),
  'Refusing to install outside an isolated GitHub-hosted Windows runner');
  if (probe === 'gemini-upgrade' || probe === 'gemini-path-upgrade') {
    required(process.env.GITHUB_EVENT_NAME === 'push', 'Expected opt-in QA push');
    execFileSync('git', ['merge-base', '--is-ancestor', pin, 'HEAD']);
  }
  const version = JSON.parse(await readFile('package.json', 'utf8')).version;
  required(/^\d+\.\d+\.\d+$/.test(version), 'Expected a stable target version');
  const updater = await stableUpdater(probe);
  const name = 'ComGu-Setup-' + arch + '.exe';
  const root = await mkdtemp(path.join(RUNNER_TEMP, 'comgu-upgrade-'));
  const stableFile = path.join(root, name);
  const target = path.join(root, 'app');
  const exe = path.join(target, 'ComGu.exe');
  const archive = path.join(target, 'resources', 'app.asar');
  const artifact = path.resolve('release', name);
  const expected = await digest(artifact);
  const builtDigest = process.env.COMGU_BUILT_INSTALLER_SHA256;
  checkBuildReceipt(probe, version, expected, builtDigest, ref);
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
  const verifyArchives = baseline(probe) !== legacy;
  const candidateAsar = verifyArchives && await candidateArchiveDigest(arch);
  await install(stableFile, stable, stableDigest[arch]);
  const baselineAsar = verifyArchives && await digest(archive);
  required(!verifyArchives || candidateAsar !== baselineAsar, 'Expected a distinct candidate archive');
  await mkdir(workspace);
  await mkdir(path.join(profile, 'sessions'), { recursive: true });
  await writeFile(path.join(workspace, 'kept.txt'), 'updater-workspace-ok');
  await writeFile(path.join(profile, 'sessions', 'preserve.txt'), 'legacy');
  // Dormant fixture: no pairing UI, listener or public route is started here.
  const existing = probe === 'gemini-upgrade' || probe === 'gemini-path-upgrade'
    ? await seedUpgradeProfile(profile, workspace, 43827, 8443, await pinnedPairing(baseline(probe))) : null;
  if (!existing) await writeFile(path.join(profile, 'config.json'), JSON.stringify(coreSmokeConfig(workspace, false)));
  const previous = await verifyProfile('baseline', exe, profile, marker, undefined, existing);
  await cp(profile, backup, { recursive: true, force: false, errorOnExist: true });
  const rollback = async () => {
    // Binary-only rollback against the pre-upgrade snapshot. Never reuse a
    // migrated profile as proof that downgrade is supported.
    await install(stableFile, stable, stableDigest[arch]);
    required(!verifyArchives || await digest(archive) === baselineAsar, 'Wrong restored app archive');
    await verifyProfile('rollback', exe, backup, marker, previous, existing);
    console.log('PASS stable version reopened the pre-upgrade snapshot; workspace and Core identity preserved');
  };
  try {
    const mode = await throughUpdater({
      updater, arch, version, artifact, expected, probe, builtDigest, ref, stage: path.join(root, 'updates', 'v' + version),
      launch: file => install(file, version, expected)
    });
    if (mode === 'same-version-not-offered') {
      required(probe === 'prepair', 'Direct same-version replacement is restricted to pre-pair QA');
      // An explicit, digest-pinned NSIS replacement is separate from Update.
      console.log('Same version: not offered by Update. Direct installer test only.');
      await install(artifact, version, expected);
    }
    required(!verifyArchives || await digest(archive) === candidateAsar, 'Wrong installed candidate archive');
    await verifyProfile('candidate', exe, profile, marker, previous, existing);
    console.log(mode === 'updater' ? 'PASS stable updater, staged SHA-256, silent handoff, installed profile; candidate:'
      : 'PASS direct same-version replacement and installed profile, NOT an updater upgrade; candidate:', expected);
    if (probe === 'native' || probe === 'prepair') {
      const { checkGeminiSetup, checkGeminiPrePair } = await import('./smoke-windows-gemini-setup.mjs');
      if (probe === 'native') await checkGeminiSetup({ exe, profile });
      else await checkGeminiPrePair({ exe, profile });
      await verifyProfile('after Gemini Setup', exe, profile, marker, previous);
    }
  } catch (error) {
    // Preserve the first failing check even if the rollback probe also fails.
    await rollback().catch(() => console.error('The rollback probe also failed'));
    throw error;
  }
  await rollback();
  if (needsBuildReceipt(probe, ref)) {
    checkBuildReceipt(probe, version, await digest(artifact), builtDigest, ref);
  }
  if (probe === 'upgrade') {
    console.log('PASS 4.0.0 to 4.1.0 and snapshot rollback (in-memory feed, silent NSIS):', arch, expected);
  } else if (probe === 'gemini-upgrade' || probe === 'gemini-path-upgrade') {
    console.log('PASS ' + stable + ' to', version, 'and snapshot rollback; original settings, Core, machine and dormant Gemini profile preserved:', arch, expected);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main().catch(error => {
    console.error(error instanceof Error ? error.message : 'Windows upgrade acceptance failed');
    process.exitCode = 1;
  });
}
