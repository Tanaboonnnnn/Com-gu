/** Windows-host staging of already pinned project archives. No shell, PATH search or fallback. */
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { lstatSync, realpathSync } from 'node:fs';
import { mkdir, mkdtemp, open, readdir, rename, rm, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { tarExecutableForPlatform } from './packaging-targets.mjs';

const maxSourceBytes = 256 * 1024 * 1024;
const memberLimit = 4096;
const archive = './pinned.archive';
const destination = './unpack';
const reserved = /^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\.|$)/i;

function physical(target, isDirectory) {
  const st = lstatSync(target);
  const actual = realpathSync.native(target);
  if (st.isSymbolicLink() || (isDirectory ? !st.isDirectory() : !st.isFile()) ||
      actual.toLowerCase() !== path.normalize(target).toLowerCase()) {
    throw new Error('Windows packaging requires canonical physical archive paths');
  }
  return st;
}

function run(executable, args, cwd, root, operation, options = {}) {
  try {
    return execFileSync(executable, args, {
      cwd, shell: false, windowsHide: true, encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'], timeout: options.timeout ?? 60_000,
      maxBuffer: options.maxBuffer ?? 4 * 1024 * 1024,
      // Do not inherit PATH, archive options, profile modules or any project secrets.
      env: { SystemRoot: root, windir: root, ...options.env }
    });
  } catch {
    throw new Error('Windows system archive tool failed: ' + operation);
  }
}

const validateSignature = [
  "$ErrorActionPreference='Stop'",
  "Import-Module ([IO.Path]::Combine($PSHOME,'Modules','Microsoft.PowerShell.Security','Microsoft.PowerShell.Security.psd1'))",
  "$sig=Microsoft.PowerShell.Security\\Get-AuthenticodeSignature -LiteralPath $env:COMGU_VERIFY_WINDOWS_ARCHIVER",
  "if($sig.Status -ne 'Valid' -or $null -eq $sig.SignerCertificate -or $sig.SignerCertificate.Subject -notmatch '(?i)(?:^|,\\s*)O=Microsoft Corporation(?:,|$)'){exit 4}",
  "[Console]::Write('comgu-microsoft-archive-signature-valid')"
].join(';');

export function verifiedWindowsArchiveTool() {
  if (process.platform !== 'win32') throw new Error('Windows system archive tool called on another host');
  const executable = tarExecutableForPlatform('win32');
  const system = path.dirname(executable);
  const root = path.dirname(system);
  physical(root, true);
  physical(system, true);
  // An inbox Windows file can legitimately be catalog-signed and hard-linked into WinSxS.
  physical(executable, false);
  const powershell = path.join(system, 'WindowsPowerShell', 'v1.0', 'powershell.exe');
  physical(powershell, false);
  const proof = run(powershell, ['-NoLogo', '-NoProfile', '-NonInteractive', '-Command', validateSignature],
    system, root, 'Microsoft Authenticode verification', {
      timeout: 15_000, maxBuffer: 64 * 1024, env: { COMGU_VERIFY_WINDOWS_ARCHIVER: executable }
    }).trim();
  if (proof !== 'comgu-microsoft-archive-signature-valid') throw new Error('Windows archive signature could not be verified');
  const identity = run(executable, ['--version'], system, root, 'inbox bsdtar identification', {
    timeout: 5000, maxBuffer: 4096
  }).trim();
  if (!/^bsdtar\b[^\r\n]*\blibarchive\b/i.test(identity)) throw new Error('Windows System32 does not provide bsdtar');
  return Object.freeze({ executable, systemRoot: root });
}

const refused = () => new Error('Pinned Windows archive has an unsafe or unsupported member listing');
function listingLines(listing) {
  if (typeof listing !== 'string' || !listing.endsWith('\n')) throw refused();
  const rows = listing.slice(0, -1).split(/\r?\n/).map(line => line.endsWith('\r') ? line.slice(0, -1) : line);
  if (rows.length > memberLimit || rows.some(line => !line)) throw refused();
  return rows;
}

/** Header allowlist. No archive member is written before type, paths and aliases pass. */
export function inspectWindowsArchiveMembers(names, details) {
  const bare = listingLines(names);
  const verbose = listingLines(details);
  if (bare.length !== verbose.length) throw refused();
  const expected = new Map();
  const declared = new Set();
  for (let i = 0; i < bare.length; i++) {
    const entry = bare[i];
    const mode = verbose[i];
    // A hard link can print an ordinary file mode followed by "link to ...".
    if (!/^[d-][rwxstST-]{9}[+@.]?[ \t]/.test(mode) || /\s(?:link to|->)\s/.test(mode) ||
        !mode.endsWith(' ' + entry)) throw refused();
    const directory = mode[0] === 'd';
    if (entry.endsWith('/') && !directory) throw refused();
    const canonical = entry.replace(/^\.\//, '').replace(/\/$/, '');
    const components = canonical.split('/');
    if (canonical.length > 1024 || components.length > 32 || components.some(part =>
      !/^[A-Za-z0-9._+@ -]{1,255}$/.test(part) || /^[ ]|[. ]$/.test(part) || reserved.test(part)
    )) throw refused();
    const key = canonical.toLowerCase();
    if (declared.has(key)) throw refused();
    declared.add(key);
    for (let depth = 1; depth <= components.length; depth++) {
      const member = components.slice(0, depth).join('/');
      const isDirectory = depth < components.length || directory;
      const id = member.toLowerCase();
      const previous = expected.get(id);
      if (previous && (previous.member !== member || previous.isDirectory !== isDirectory)) throw refused();
      expected.set(id, { member, isDirectory });
      if (expected.size > memberLimit) throw refused();
    }
  }
  if (![...expected.values()].some(member => !member.isDirectory)) throw refused();
  return expected;
}

async function inspectExtracted(dir, expected, prefix = '') {
  for (const name of await readdir(dir)) {
    const relative = prefix + name;
    const key = relative.toLowerCase();
    const entry = expected.get(key);
    if (entry?.member !== relative) throw refused();
    const target = path.join(dir, name);
    const st = physical(target, entry.isDirectory);
    expected.delete(key);
    if (entry.isDirectory) await inspectExtracted(target, expected, relative + '/');
    else if (st.nlink !== 1) throw refused();
  }
}

function matches(bytes, algorithm, digest) {
  return createHash(algorithm).update(bytes).digest('hex') === digest;
}

/** Staging always uses an untouched output directory and seekable local archive operand. */
export async function extractWindowsPackagingArchive(bytes, outDir, algorithm, digest) {
  if (!Buffer.isBuffer(bytes) || !bytes.length || bytes.length > maxSourceBytes ||
      (algorithm !== 'sha256' && algorithm !== 'sha512') || !matches(bytes, algorithm, digest)) {
    throw new Error('Windows packaging source archive does not match its expected digest or bounds');
  }
  const { executable, systemRoot } = verifiedWindowsArchiveTool();
  const out = path.normalize(outDir);
  if (!/^[A-Za-z]:\\/.test(out)) throw refused();
  physical(out, true);
  if ((await readdir(out)).length !== 0) throw refused();
  const workspace = await mkdtemp(path.join(out, 'comgu-archive-'));
  try {
    physical(workspace, true);
    const inputPath = path.join(workspace, archive);
    const extracted = path.join(workspace, destination);
    await writeFile(inputPath, bytes, { flag: 'wx', mode: 0o600 });
    await mkdir(extracted);
    const assertInput = async () => {
      const st = physical(inputPath, false);
      if (st.nlink !== 1 || st.size !== bytes.length) throw refused();
      const file = await open(inputPath, 'r');
      try {
        const bound = await file.stat();
        if (bound.ino !== st.ino || bound.dev !== st.dev || bound.nlink !== 1 ||
            bound.size !== bytes.length || !bound.isFile()) throw refused();
        const hash = createHash(algorithm);
        const chunk = Buffer.allocUnsafe(Math.min(1024 * 1024, bytes.length));
        for (let offset = 0; offset < bytes.length;) {
          const { bytesRead } = await file.read(chunk, 0, Math.min(chunk.length, bytes.length - offset), offset);
          if (!bytesRead) throw refused();
          hash.update(chunk.subarray(0, bytesRead));
          offset += bytesRead;
        }
        if ((await file.read(chunk, 0, 1, bytes.length)).bytesRead || hash.digest('hex') !== digest) throw refused();
      } finally {
        await file.close();
      }
    };
    // A seekable file is important for ZIP: the libarchive pipe reader cannot see
    // the central-directory member types. No absolute/drive path goes in tar's argv.
    await assertInput();
    const names = run(executable, ['-tf', archive], workspace, systemRoot, 'listing names');
    const details = run(executable, ['-tvf', archive], workspace, systemRoot, 'listing types');
    const expected = inspectWindowsArchiveMembers(names, details);
    await assertInput();
    run(executable, ['--no-same-owner', '--no-same-permissions', '-k', '-xf', archive, '-C', destination],
      workspace, systemRoot, 'extracting the verified archive');
    await assertInput();
    physical(extracted, true);
    await inspectExtracted(extracted, expected);
    if (expected.size !== 0) throw refused();
    const contents = await readdir(out);
    if (contents.length !== 1 || contents[0] !== path.basename(workspace)) throw refused();
    for (const name of await readdir(extracted)) await rename(path.join(extracted, name), path.join(out, name));
  } finally {
    await rm(workspace, { recursive: true, force: true });
  }
}
