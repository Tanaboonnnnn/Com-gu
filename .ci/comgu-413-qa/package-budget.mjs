import assert from 'node:assert/strict';
import { lstatSync } from 'node:fs';

const miB = 1024 * 1024;
const root = (name) => 'release/' + name;
const windows = (arch) => ['ComGu-Setup-' + arch + '.exe', 'comgu-verified-windows-' + arch + '.sha256'];
const linux = (arch) => ['ComGu-Linux-' + arch + '.AppImage', 'ComGu-Linux-' + arch + '.deb'];
const mac = ['ComGu-macOS-arm64.dmg', 'ComGu-macOS-arm64.zip'];
const cli = (platform, arch) => 'ComGu-CLI-' + platform + '-' + arch + (platform === 'windows' ? '.zip' : '.tar.gz');
const target = {
  'package-windows-x64': [175_000_000, windows('x64')],
  'package-windows-arm64': [162_000_000, windows('arm64')],
  'package-linux-x64': [350_000_000, linux('x64')],
  'package-linux-arm64': [330_000_000, linux('arm64')],
  'package-macos-arm64': [360_000_000, mac],
  'cli-package-windows-x64': [62_000_000, [cli('windows', 'x64')]],
  'cli-package-windows-arm64': [62_000_000, [cli('windows', 'arm64')]],
  'cli-package-linux-x64': [62_000_000, [cli('linux', 'x64')]],
  'cli-package-linux-arm64': [62_000_000, [cli('linux', 'arm64')]],
  'candidate': [1_675_000_000, [
    windows('x64')[0], windows('arm64')[0], ...linux('x64'), ...linux('arm64'), ...mac,
    cli('windows', 'x64'), cli('windows', 'arm64'), cli('linux', 'x64'), cli('linux', 'arm64'),
    'install.sh', 'install.ps1', 'SHA256SUMS.txt'
  ]],
};
assert.equal(Object.values(target).reduce((s, [cap]) => s + cap, 0), 3_300_000_000);
export function inspectBudget(name, paths, stat = lstatSync) {
  assert.ok(Object.hasOwn(target, name), 'Unknown upload slot');
  const [cap, names] = target[name];
  assert.deepEqual(paths.toSorted(), names.map(root).toSorted(), 'Only the authorized exact files may be uploaded');
  const dir = stat('release');
  assert.ok(dir.isDirectory() && !dir.isSymbolicLink(), 'Release path must be an ordinary directory');
  let bytes = 0;
  for (const name of paths) {
    const file = stat(name);
    assert.ok(file.isFile() && !file.isSymbolicLink(), 'Every uploaded path must be an ordinary file');
    assert.ok(Number.isSafeInteger(file.size) && file.size > 0, 'Empty or invalid release payload');
    bytes += file.size;
    assert.ok(bytes <= cap - miB, 'Upload could exceed its approved slot');
  }
  // Native upload-artifact with compression-level 0 and at most 15 short
  // fixed names uses much less than the reserved MiB for ZIP overhead.
  return { bytes, cap, count: names.length };
}
const paths = (process.env.COMGU_QA_UPLOAD_PATHS || '').split(/\r?\n/).filter(Boolean);
const { bytes, cap, count } = inspectBudget(process.argv[2], paths);
console.log('Approved ZIP slot: %s; %d exact files; %d payload bytes / %d archive cap', process.argv[2], count, bytes, cap);
