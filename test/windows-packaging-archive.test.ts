import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { promises as fs, realpathSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { expect, it } from 'vitest';
// @ts-expect-error Build-only ESM module has no declarations.
import { extractWindowsPackagingArchive, inspectWindowsArchiveMembers, verifiedWindowsArchiveTool } from '../scripts/windows-packaging-archive.mjs';

const entry = (name: string, mode = '-rw-r--r--') => mode + '  0 0 0 5 Dec 14 12:00 ' + name;
const lines = (...members: string[]) => members.join('\r\n') + '\r\n';

it('allows regular files and explicit or implicit directories without changing their names', () => {
  const names = ['bundle/', 'bundle/docs/README.txt', 'bundle/One File.txt'] as const;
  const listing = inspectWindowsArchiveMembers(lines(...names), lines(
    entry(names[0], 'drwxr-xr-x'), entry(names[1]), entry(names[2])
  ));
  expect([...listing.values()]).toEqual([
    { member: 'bundle', isDirectory: true },
    { member: 'bundle/docs', isDirectory: true },
    { member: 'bundle/docs/README.txt', isDirectory: false },
    { member: 'bundle/One File.txt', isDirectory: false }
  ]);
});

// These checks use inert header text only. No executable or invalid archive is constructed.
it.each([
  ['drive-qualified name', 'D:/fixture.txt'],
  ['absolute path', '/fixture.txt'],
  ['parent component', 'bundle/../fixture.txt'],
  ['backslash', 'bundle\\fixture.txt'],
  ['device alias', 'bundle/NUL.txt'],
  ['alternate stream separator', 'bundle/fixture.txt:other'],
  ['ambiguous trailing dot', 'bundle/fixture.txt.']
])('refuses %s metadata before admitting extraction', (_kind, name) => {
  expect(() => inspectWindowsArchiveMembers(lines(name), lines(entry(name)))).toThrow(/unsafe or unsupported/);
});

it.each([
  ['symbolic link', entry('bundle/fixture.txt -> marker', 'lrwxrwxrwx')],
  ['regular-mode hard-link record', entry('bundle/fixture.txt link to marker')],
  ['inconsistent names', entry('bundle/another.txt')],
  ['special member', entry('bundle/fixture.txt', 'prw-r--r--')]
])('refuses %s metadata without a materialized link or special file', (_kind, detail) => {
  expect(() => inspectWindowsArchiveMembers(lines('bundle/fixture.txt'), lines(detail))).toThrow(/unsafe or unsupported/);
});

it('refuses case aliases, duplicate headers and a file used as a directory', () => {
  for (const names of [
    ['bundle/first.txt', 'BUNDLE/second.txt'],
    ['bundle/first.txt', 'bundle/first.txt'],
    ['bundle/first.txt', 'bundle/first.txt/second.txt']
  ]) expect(() => inspectWindowsArchiveMembers(lines(...names), lines(...names.map(name => entry(name))))).toThrow(/unsafe or unsupported/);
});

it('rejects a snapshot with the wrong digest before inspecting any Windows executable or output path', async () => {
  await expect(extractWindowsPackagingArchive(Buffer.from('benign fixture'), 'unused',
    'sha256', '0'.repeat(64))).rejects.toThrow(/expected digest or bounds/);
});

it.skipIf(process.platform !== 'win32')('uses the signed Windows archive tool for ordinary ZIP and tar.gz bytes in a working directory with spaces', async () => {
  const created = await fs.mkdtemp(path.join(os.tmpdir(), 'comgu archive with spaces '));
  try {
    // The production extractor deliberately rejects aliases. Prepare the
    // test-owned directory using the same native resolver, including on Windows.
    const tmp = realpathSync.native(created);
    const { executable, systemRoot } = verifiedWindowsArchiveTool();
    await fs.mkdir(path.join(tmp, 'package'));
    await fs.writeFile(path.join(tmp, 'package', 'A harmless file.txt'), 'fixture bytes\n');
    for (const [name, createArgs, algorithm] of [
      ['fixture.zip', ['-a', '-cf'], 'sha256'],
      ['fixture.tar.gz', ['-czf'], 'sha512']
    ] as const) {
      execFileSync(executable, [...createArgs, './' + name, 'package'], {
        cwd: tmp, shell: false, windowsHide: true, env: { SystemRoot: systemRoot, windir: systemRoot }
      });
      const bytes = await fs.readFile(path.join(tmp, name));
      const digest = createHash(algorithm).update(bytes).digest('hex');
      const createdOutput = path.join(tmp, 'output for ' + name);
      await fs.mkdir(createdOutput);
      const output = realpathSync.native(createdOutput);
      await extractWindowsPackagingArchive(bytes, output, algorithm, digest);
      expect(await fs.readdir(output)).toEqual(['package']);
      expect(await fs.readFile(path.join(output, 'package', 'A harmless file.txt'), 'utf8')).toBe('fixture bytes\n');
    }
  } finally {
    await fs.rm(created, { recursive: true, force: true });
  }
}, 45_000);
