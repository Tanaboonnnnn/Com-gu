// Authorized Windows-only helper output verification; QA-only, never packaged.
import { createHash } from 'node:crypto';
import { lstatSync, readFileSync, readdirSync, realpathSync } from 'node:fs';
import path from 'node:path';

export const helperExe = 'comgu-tailscale-localapi.exe';
export const metadataName = 'build.json';
export const helperNotice = 'THIRD-PARTY-NOTICES.txt';
export const archiveRelative = ['out', 'main', 'tailscale-localapi', metadataName];
const manifestSHA = '34cc988093cb6f50b6b92470955e8231aa1cc5acdc746a88fe80a270cb6d5ca7';
const sha = /^[0-9a-f]{64}$/;
const machines = Object.freeze({ x64: 0x8664, arm64: 0xaa64 });
const closed = () => new Error('Exact packaged LocalAPI helper/manifest binding failed');
export const fileDigest = b => createHash('sha256').update(b).digest('hex');
const same = (a,b) => a.toLowerCase() === b.toLowerCase();

export function readExactQAFile(file, cap) {
  if (!path.isAbsolute(file)) throw closed();
  const stated = lstatSync(file);
  if (!stated.isFile() || stated.isSymbolicLink() || stated.size < 1 || stated.size > cap ||
      !same(realpathSync(file), file)) throw closed();
  const data = readFileSync(file);
  if (data.length !== stated.size) throw closed();
  return data;
}
export function stageDirectory(arch) {
  requireNative(arch);
  return path.resolve('resources', 'packaging', 'tailscale-localapi', 'win32', arch);
}
function requireNative(arch) {
  if (process.platform !== 'win32' || !Object.hasOwn(machines, arch) ||
      process.env.RUNNER_ENVIRONMENT !== 'github-hosted' || process.env.GITHUB_ACTIONS !== 'true' ||
      process.env.GITHUB_REPOSITORY !== 'Tanaboonnnnn/Com-gu' ||
      process.env.GITHUB_REF !== 'refs/heads/candidate/gemini-activity-v4.1.3-qa' ||
      process.env.GITHUB_EVENT_NAME !== 'push' || process.env.GITHUB_RUN_ATTEMPT !== '1') throw closed();
}
function bind(loose, pin, arch) {
  requireNative(arch);
  if (!Buffer.isBuffer(pin) || pin.length < 1 || pin.length > 4096) throw closed();
  const exe = readExactQAFile(path.join(loose, helperExe), 32 * 1024 * 1024);
  const notice = readExactQAFile(path.join(loose, helperNotice), 4 * 1024 * 1024);
  const tag = JSON.parse(pin.toString('utf8'));
  if (exe.length < 70 || exe.readUInt16LE(0) !== 0x5a4d) throw closed();
  const pe = exe.readUInt32LE(60);
  const exeSHA = fileDigest(exe), noticeSHA = fileDigest(notice);
  if (pe < 64 || pe + 6 > exe.length || exe.readUInt32LE(pe) !== 0x00004550 ||
      exe.readUInt16LE(pe + 4) !== machines[arch] ||
      tag.protocol !== 1 || tag.platform !== 'win32' || tag.arch !== arch ||
      tag.go !== 'go1.27.5' || tag.tailscale !== 'v1.106.6' || tag.size !== exe.length ||
      tag.sha256 !== exeSHA || tag.manifest_sha256 !== manifestSHA || tag.notices_sha256 !== noticeSHA) {
    throw closed();
  }
  return { arch, sha256: exeSHA, size: exe.length, manifestSha256: fileDigest(pin), noticesSha256: noticeSHA };
}
export function verifyStage(arch) {
  const base = stageDirectory(arch);
  return bind(base, readExactQAFile(path.join(base, metadataName), 4096), arch);
}
export function explicitlyExpected(receipt, want, pinSHA) {
  if (!sha.test(want ?? '') || !sha.test(pinSHA ?? '') ||
      receipt.sha256 !== want || receipt.manifestSha256 !== pinSHA) throw closed();
  return receipt;
}
export async function verifyArchived(resources, arch) {
  requireNative(arch);
  if (!path.isAbsolute(resources) || !same(realpathSync(resources), resources)) throw closed();
  const archive = path.join(resources, 'app.asar');
  const info = lstatSync(archive);
  if (!info.isFile() || info.isSymbolicLink() || info.size < 1 || !same(realpathSync(archive), archive)) throw closed();
  const loose = path.join(resources, 'tailscale-localapi');
  if (readdirSync(loose).sort().join('|') !== [helperExe, helperNotice].sort().join('|')) throw closed();
  const { extractFile, statFile } = await import('@electron/asar');
  // Stat each exact named component without following links; do not accept
  // any externally unpacked sidecar as the installer manifest proof.
  for (let depth = 1; depth < archiveRelative.length; depth++) {
    const parent = statFile(archive, archiveRelative.slice(0, depth).join(path.sep), false);
    if (!parent || !Object.hasOwn(parent, 'files') || parent.unpacked === true || Object.hasOwn(parent, 'link')) throw closed();
  }
  const name = archiveRelative.join(path.sep);
  const cached = statFile(archive, name, false);
  if (!cached || Object.hasOwn(cached, 'link') || Object.hasOwn(cached, 'files') || cached.unpacked === true ||
      typeof cached.offset !== 'string' || !/^(0|[1-9][0-9]{0,15})$/.test(cached.offset) ||
      !Number.isSafeInteger(cached.size) || cached.size < 1 || cached.size > 4096 ||
      BigInt(cached.offset) + BigInt(cached.size) >= BigInt(info.size)) throw closed();
  const pin = Buffer.from(extractFile(archive, name, false));
  if (pin.length !== cached.size) throw closed();
  return bind(loose, pin, arch);
}
export function unpackedResources(arch) {
  requireNative(arch);
  const base = path.resolve('release');
  const allowed = arch === 'x64' ? ['win-unpacked', 'win-x64-unpacked'] : ['win-arm64-unpacked'];
  const dirs = readdirSync(base, { withFileTypes: true }).filter(x => x.isDirectory() && allowed.includes(x.name));
  if (dirs.length !== 1) throw closed();
  return path.join(base, dirs[0].name, 'resources');
}

const entry = process.argv[1] ? path.resolve(process.argv[1]) : '';
if (entry && entry.toLowerCase() === path.resolve(import.meta.filename).toLowerCase()) {
  try {
    const [operation, arch, extra] = process.argv.slice(2);
    if (extra || !['stage', 'unpacked'].includes(operation) || !Object.hasOwn(machines, arch)) throw closed();
    const receipt = operation === 'stage' ? verifyStage(arch) :
      explicitlyExpected(await verifyArchived(unpackedResources(arch), arch),
        process.env.COMGU_QA_EXPECT_HELPER_SHA256, process.env.COMGU_QA_EXPECT_PIN_SHA256);
    process.stdout.write(JSON.stringify(receipt) + '\n');
  } catch {
    process.stderr.write('Reviewed LocalAPI helper binding rejected.\n');
    process.exitCode = 1;
  }
}
