import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const configPath = path.join(repoRoot, 'native', 'rustfmt.toml');

function runGit(args, encoding = 'utf8') {
  const result = spawnSync('git', args, {
    cwd: repoRoot,
    encoding,
    maxBuffer: 64 * 1024 * 1024,
    windowsHide: true,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    const detail = String(result.stderr ?? '').trim();
    throw new Error(`git ${args[0] ?? ''} failed${detail ? `: ${detail}` : ''}`);
  }
  return result.stdout;
}

function stagedRustFiles() {
  const raw = runGit(['diff', '--cached', '--name-only', '-z', '--diff-filter=ACMR'], 'buffer');
  return raw
    .toString('utf8')
    .split('\0')
    .filter((file) => file.length > 0 && file.endsWith('.rs'));
}

function checkFile(file) {
  const blob = runGit(['show', `:${file}`], 'buffer');
  const args = ['--edition', '2024', '--emit', 'stdout'];
  if (existsSync(configPath)) args.push('--config-path', configPath);
  const result = spawnSync('rustfmt', args, {
    cwd: repoRoot,
    input: blob,
    maxBuffer: 64 * 1024 * 1024,
    windowsHide: true,
  });
  if (result.error) {
    if (result.error.code === 'ENOENT') {
      return { file, reason: 'rustfmt is not available on PATH' };
    }
    return { file, reason: `rustfmt could not run: ${result.error.message}` };
  }
  if (result.status !== 0) {
    const detail = String(result.stderr ?? '').trim().split(/\r?\n/)[0] ?? '';
    return { file, reason: `rustfmt failed${detail ? `: ${detail}` : ''}` };
  }
  if (!result.stdout.equals(blob)) {
    return { file, reason: 'formatting differs' };
  }
  return null;
}

function main() {
  const files = stagedRustFiles();
  if (files.length === 0) return 0;

  const failures = [];
  for (const file of files) {
    const failure = checkFile(file);
    if (failure) failures.push(failure);
  }
  if (failures.length === 0) return 0;

  console.error('rustfmt check failed for staged .rs file(s):');
  for (const failure of failures) console.error(`- ${failure.file} (${failure.reason})`);
  const nativeFailures = failures.filter((failure) => failure.file.startsWith('native/'));
  const otherFailures = failures.filter((failure) => !failure.file.startsWith('native/'));
  console.error('Fix with:');
  if (nativeFailures.length > 0) {
    console.error('  cargo fmt --manifest-path native/Cargo.toml --all');
  }
  for (const failure of otherFailures) {
    console.error(`  rustfmt --edition 2024 ${failure.file}`);
  }
  console.error('Then re-stage the formatted file(s).');
  return 1;
}

try {
  process.exitCode = main();
} catch (error) {
  console.error(`rustfmt check could not run: ${error instanceof Error ? error.message : String(error)}`);
  process.exitCode = 1;
}
