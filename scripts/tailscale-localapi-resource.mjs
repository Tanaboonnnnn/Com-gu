import { createHash } from 'node:crypto';
import { readFileSync, statSync } from 'node:fs';
import path from 'node:path';
import { extractFile, statFile } from '@electron/asar';

export const LOCALAPI_GO = 'go1.27.5';
export const LOCALAPI_TAILSCALE = 'v1.106.6';
export const LOCALAPI_EXE = 'comgu-tailscale-localapi.exe';
export const LOCALAPI_MANIFEST = 'build.json';
export const LOCALAPI_ASAR_PIN = 'out/main/tailscale-localapi/' + LOCALAPI_MANIFEST;
export const LOCALAPI_NOTICES = 'THIRD-PARTY-NOTICES.txt';
export const LOCALAPI_INVOKER_MANIFEST = '34cc988093cb6f50b6b92470955e8231aa1cc5acdc746a88fe80a270cb6d5ca7';
export const architecture = Object.freeze({
  x64: { goarch: 'amd64', pe: 0x8664 }, arm64: { goarch: 'arm64', pe: 0xaa64 }
});

export const fileHash = bytes => createHash('sha256').update(bytes).digest('hex');

export function assertLocalAPIArch(bytes, arch) {
  if (!Object.hasOwn(architecture, arch) || bytes.length < 64 || bytes.readUInt16LE(0) !== 0x5a4d)
    throw new Error('Invalid packaged LocalAPI executable');
  const header = bytes.readUInt32LE(0x3c);
  if (header < 64 || header + 6 > bytes.length || bytes.readUInt32LE(header) !== 0x00004550 ||
      bytes.readUInt16LE(header + 4) !== architecture[arch].pe)
    throw new Error('Wrong packaged LocalAPI executable target');
}

function boundedFile(file, limit) {
  const info = statSync(file);
  if (!info.isFile() || !info.size || info.size > limit) throw new Error('Invalid packaged LocalAPI resource');
  return readFileSync(file);
}

export function readPackagedLocalAPIPin(appAsar) {
  const entry = LOCALAPI_ASAR_PIN.split('/').join(path.sep);
  try {
    const info = statFile(appAsar, entry, false);
    if (info.unpacked || typeof info.offset !== 'string' || !Number.isSafeInteger(info.size) ||
        info.size < 1 || info.size > 4096) throw new Error('not a bounded packed file');
    const bytes = extractFile(appAsar, entry, false);
    if (bytes.length !== info.size) throw new Error('pin length changed');
    return bytes;
  } catch {
    throw new Error('Invalid packaged LocalAPI pin');
  }
}

export function verifyLocalAPIResources(directory, arch, trustedPin) {
  if (!Buffer.isBuffer(trustedPin) || !trustedPin.length || trustedPin.length > 4096)
    throw new Error('Invalid packaged LocalAPI pin');
  const exe = path.join(directory, LOCALAPI_EXE);
  const bytes = boundedFile(exe, 32 * 1024 * 1024);
  const notices = boundedFile(path.join(directory, LOCALAPI_NOTICES), 4 * 1024 * 1024);
  const meta = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(trustedPin));
  assertLocalAPIArch(bytes, arch);
  if (meta.protocol !== 1 || meta.platform !== 'win32' || meta.arch !== arch ||
      meta.go !== LOCALAPI_GO || meta.tailscale !== LOCALAPI_TAILSCALE ||
      meta.size !== bytes.length || meta.sha256 !== fileHash(bytes) ||
      meta.manifest_sha256 !== LOCALAPI_INVOKER_MANIFEST ||
      meta.notices_sha256 !== fileHash(notices))
    throw new Error('Packaged LocalAPI resource provenance mismatch');
  return exe;
}
