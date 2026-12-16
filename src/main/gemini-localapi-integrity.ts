import { app } from 'electron';
import { createHash } from 'node:crypto';
import { promises as archiveFS, type BigIntStats } from 'node:fs';
import { arch, platform } from 'node:os';
import path from 'node:path';

const maxPinBytes = 4096;
const maxHelperBytes = 32 * 1024 * 1024;
const invokerManifest = '34cc988093cb6f50b6b92470955e8231aa1cc5acdc746a88fe80a270cb6d5ca7';
const unavailable = () => new Error('GEMINI_ROUTE_NOT_READY');
type Target = 'x64' | 'arm64';
type Pin = { size: number; sha256: string };

function pinFor(raw: Buffer, target: Target): Pin {
  if (!raw.length || raw.length > maxPinBytes) throw unavailable();
  const meta = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(raw)) as Record<string, unknown> | null;
  if (!meta || Array.isArray(meta) || meta.protocol !== 1 || meta.platform !== 'win32' ||
      meta.arch !== target || meta.go !== 'go1.27.5' || meta.tailscale !== 'v1.106.6' ||
      meta.manifest_sha256 !== invokerManifest ||
      typeof meta.sha256 !== 'string' || meta.sha256.length !== 64 || !/^[0-9a-f]+$/.test(meta.sha256) ||
      typeof meta.size !== 'number' || !Number.isSafeInteger(meta.size) ||
      meta.size < 70 || meta.size > maxHelperBytes) throw unavailable();
  return { size: meta.size, sha256: meta.sha256 };
}

function sameFile(a: BigIntStats, b: BigIntStats): boolean {
  return b.isFile() && !b.isSymbolicLink() && a.nlink === 1n && b.nlink === 1n &&
    a.ino > 0n && a.dev === b.dev && a.ino === b.ino && a.size === b.size &&
    a.mtimeNs === b.mtimeNs && a.ctimeNs === b.ctimeNs;
}

function rightPE(bytes: Buffer, target: Target): boolean {
  if (bytes.length < 70 || bytes.readUInt16LE(0) !== 0x5a4d) return false;
  const offset = bytes.readUInt32LE(0x3c);
  return offset >= 64 && offset + 6 <= bytes.length &&
    bytes.readUInt32LE(offset) === 0x00004550 &&
    bytes.readUInt16LE(offset + 4) === (target === 'x64' ? 0x8664 : 0xaa64);
}

async function verify(deadline: number): Promise<string> {
  const target = arch();
  if (platform() !== 'win32' || (target !== 'x64' && target !== 'arm64') || !app.isPackaged ||
      !path.isAbsolute(process.resourcesPath)) throw unavailable();
  const base = path.normalize(process.resourcesPath);
  const archive = path.join(base, 'app.asar');
  if (base.startsWith('\\\\') || path.normalize(app.getAppPath()) !== archive) throw unavailable();
  // original-fs sees the physical archive, unlike Electron's archive view.
  const disk = (await import('node:original-fs')).promises;
  const current = () => { if (performance.now() >= deadline) throw unavailable(); };
  const directory = async (file: string) => {
    const observed = await disk.lstat(file, { bigint: true });
    if (!observed.isDirectory() || observed.isSymbolicLink() || await disk.realpath(file) !== file)
      throw unavailable();
  };
  const regular = async (file: string) => {
    const observed = await disk.lstat(file, { bigint: true });
    if (!sameFile(observed, observed) || await disk.realpath(file) !== file) throw unavailable();
    return observed;
  };
  current();
  await directory(base);
  const archiveStat = await regular(archive);
  // Trust only metadata bundled into the packaged app. A mutable sibling
  // build.json is not an execution anchor.
  const pinPath = ['out', 'main', 'tailscale-localapi', 'build.json'];
  const unpacked = path.join(archive + '.unpacked', ...pinPath);
  try {
    await disk.lstat(unpacked);
    throw unavailable();
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error;
  }
  const expected = path.join(archive, ...pinPath);
  const metaStat = await archiveFS.lstat(expected);
  if (!metaStat.isFile() || metaStat.isSymbolicLink() || !metaStat.size || metaStat.size > maxPinBytes)
    throw unavailable();
  const rawPin = await archiveFS.readFile(expected);
  if (rawPin.length !== metaStat.size) throw unavailable();
  const pin = pinFor(rawPin, target);

  const helper = path.join(base, 'tailscale-localapi');
  await directory(helper);
  const executable = path.join(helper, 'comgu-tailscale-localapi.exe');
  const before = await regular(executable);
  if (before.size !== BigInt(pin.size)) throw unavailable();
  current();
  const descriptor = await disk.open(executable, 'r');
  try {
    if (!sameFile(before, await descriptor.stat({ bigint: true }))) throw unavailable();
    const bytes = Buffer.alloc(pin.size);
    for (let at = 0; at < bytes.length;) {
      current();
      const { bytesRead } = await descriptor.read(bytes, at, bytes.length - at, at);
      if (!bytesRead) throw unavailable();
      at += bytesRead;
    }
    const trailing = await descriptor.read(Buffer.alloc(1), 0, 1, bytes.length);
    if (trailing.bytesRead || !rightPE(bytes, target) ||
        createHash('sha256').update(bytes).digest('hex') !== pin.sha256 ||
        !sameFile(before, await descriptor.stat({ bigint: true }))) throw unavailable();
    await directory(base);
    await directory(helper);
    if (!sameFile(archiveStat, await regular(archive))) throw unavailable();
  } finally {
    await descriptor.close();
  }
  // Recheck an observable replacement even when it occurred through a
  // canonical path. Windows spawn is still by path, not an atomic FD launch.
  if (!sameFile(before, await regular(executable))) throw unavailable();
  current();
  return executable;
}

export async function verifiedLocalAPIExecutable(deadline: number): Promise<string> {
  const remaining = deadline - performance.now();
  if (remaining <= 0) throw unavailable();
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([verify(deadline), new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(unavailable()), remaining);
    })]);
  } finally {
    clearTimeout(timer);
  }
}
