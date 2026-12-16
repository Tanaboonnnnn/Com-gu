'use strict';

// QA-only reader for the pinned Vitest 4.1.10 JSON reporter. This process
// emits only fixed labels, never messages, assertions, titles, or paths.
const limit = 65_536;
const pass = 'activity-pass';
const categories = new Map([
  ['links a real shell start to a later nonzero exit even when no client polls the yielded process', 'activity-shell-lifecycle'],
  ['reports a refusal before an invalid workdir spawns anything without returning launcher details in Activity', 'activity-invalid-path-refusal'],
  ['states a file change only when the patch execution has observed it, without copying the path or content', 'activity-file-receipt'],
  ['does not turn a lost exit into success and lets later observed signal replace uncertainty for the same id', 'activity-lost-exit'],
  ['keeps virtual image names out of both Device and legacy Activity diagnostics', 'activity-image-redaction'],
]);
const lifecycleStages = new Set([
  'setup', 'shell-selection', 'mcp-call', 'session-result', 'session-redaction', 'spawn-count', 'spawn-identity', 'launcher-receipt', 'command-preview', 'running-redaction', 'running-retention', 'release-write', 'waiting', 'child-timeout', 'child-not-started', 'child-not-released', 'terminal-missing', 'terminal-code-one', 'terminal-code-three', 'terminal-code-other', 'terminal-identity', 'terminal-redaction', 'cleanup',
  'session-conflicting-fields', 'session-exit-five', 'session-exit-four', 'session-exit-one', 'session-exit-one-access-output', 'session-exit-one-command-output', 'session-exit-one-node-output', 'session-exit-one-parser-output', 'session-exit-other', 'session-exit-three', 'session-exit-zero', 'session-invalid-exit', 'session-invalid-id', 'session-mcp-child-create', 'session-mcp-child-failed', 'session-mcp-identity-policy', 'session-mcp-refused', 'session-mcp-shell-not-found', 'session-mcp-workspace-policy', 'session-missing-fields', 'session-missing-structure', 'session-wire-invalid',
  'session-exit-six', 'session-exit-seven', 'session-exit-eight', 'session-shell-entered-zero', 'session-shell-missing-zero', 'shell-child-entry', 'shell-entry-absent', 'shell-node-not-started',
  'terminal-code-zero', 'terminal-code-five', 'terminal-code-six', 'terminal-code-seven', 'terminal-code-eight', 'terminal-signal-without-code', 'terminal-code-missing', 'terminal-code-four-native-mismatch'
]);
const nativeReturnKinds = new Set(['zero', 'one', 'three', 'four', 'five', 'six', 'seven', 'eight', 'other', 'unavailable']);
function lifecycleCategory(entry, category) {
  if (category !== 'activity-shell-lifecycle' || !Array.isArray(entry.failureMessages) ||
      typeof entry.failureMessages[0] !== 'string') return [category];
  // Only re-emit fixed first-line markers, never actual output, values or stack.
  const first = entry.failureMessages[0].split('\n', 1)[0].replace(/\r$/, '');
  const match = /^(?:Error: )?COMGU_QA_ACTIVITY_STAGE:([a-z-]{1,40})(?:\|native-([a-z-]{1,12}))?$/.exec(first);
  if (!match || !lifecycleStages.has(match[1])) return [category];
  const outcome = 'activity-lifecycle-' + match[1];
  if (match[2] === undefined) return [outcome];
  return match[1].startsWith('terminal-') && nativeReturnKinds.has(match[2])
    ? [outcome, 'activity-native-return-' + match[2]] : [category];
}
const vocabulary = 'exposes only safe operation vocabulary from ';
const statuses = new Set(['passed', 'failed', 'skipped', 'pending', 'todo', 'disabled']);
const counters = ['numTotalTests', 'numPassedTests', 'numFailedTests', 'numPendingTests', 'numTodoTests'];
const record = x => !!x && typeof x === 'object' && !Array.isArray(x);

function canonicalWindows(value) {
  if (typeof value !== 'string' || value.length > 1024 || /[\x00-\x1f]/.test(value)) return null;
  const s = value.replaceAll('/', '\\');
  if (!/^[A-Za-z]:\\[^\\]/.test(s) ||
      s.slice(3).split('\\').some(p => !p || /[:*?"<>|]/.test(p) || /[ .]$/.test(p))) return null;
  return s.toLowerCase();
}
function classify(raw, exit, exact) {
  if (!Number.isSafeInteger(exit)) return 'activity-report-invalid';
  if (!(raw instanceof Uint8Array) || !raw.byteLength || raw.byteLength > limit) return 'activity-report-container';
  let value;
  try { value = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(raw)); }
  catch { return 'activity-report-invalid'; }
  if (!record(value) || typeof value.success !== 'boolean' || !Array.isArray(value.testResults) ||
      counters.some(key => !Number.isSafeInteger(value[key]) || value[key] < 0 || value[key] > 15)) return 'activity-report-invalid';
  if (!value.testResults.length && counters.every(key => value[key] === 0)) return 'activity-required-absent';
  const suite = value.testResults[0];
  if (value.testResults.length !== 1 || !record(suite) || !['passed', 'failed'].includes(suite.status) ||
      !Array.isArray(suite.assertionResults) || suite.assertionResults.length !== value.numTotalTests) return 'activity-report-invalid';
  const wanted = canonicalWindows(exact);
  if (!wanted || canonicalWindows(suite.name) !== wanted) return 'activity-report-id-mismatch';

  const seen = new Set(), failures = new Set();
  let vocabCount = 0, passed = 0, failed = 0, pending = 0, todo = 0, disabled = 0;
  for (const entry of suite.assertionResults) {
    if (!record(entry) || typeof entry.title !== 'string' || entry.title.length > 512 ||
        !statuses.has(entry.status) || seen.has(entry.title)) return 'activity-report-invalid';
    seen.add(entry.title);
    let category = categories.get(entry.title);
    if (!category && entry.title.startsWith(vocabulary) && entry.title.length > vocabulary.length) {
      vocabCount++;
      category = 'activity-command-vocabulary';
    }
    if (!category || vocabCount > 10) return 'activity-unexpected-inventory';
    if (entry.status === 'passed') passed++;
    else if (entry.status === 'failed') {
      failed++;
      for (const outcome of lifecycleCategory(entry, category)) failures.add(outcome);
    }
    else if (entry.status === 'todo') todo++;
    else if (entry.status === 'disabled') disabled++;
    else pending++;
  }
  if (passed !== value.numPassedTests || failed !== value.numFailedTests ||
      pending !== value.numPendingTests || todo !== value.numTodoTests ||
      (failed && (value.success || suite.status !== 'failed' || exit === 0))) return 'activity-report-invalid';
  if (failures.size) return [...failures].sort().join(',');
  if (pending || todo || disabled) return 'activity-required-skipped';
  if (vocabCount !== 10 || [...categories.keys()].some(t => !seen.has(t))) return 'activity-required-absent';
  if (exit !== 0) return suite.status === 'failed' ? 'activity-suite-hook-failed' : 'activity-runner-nonzero';
  return suite.status === 'passed' && value.success && passed === 15 ? pass : 'activity-report-invalid';
}

function readLocal(fs, file, scratch) {
  const target = canonicalWindows(file), directory = canonicalWindows(scratch);
  if (!target || !directory || target !== directory + '\\native-result.json') return { code: 'activity-report-container' };
  let first, fd;
  try {
    const dir = fs.lstatSync(scratch);
    if (!dir.isDirectory() || dir.isSymbolicLink() ||
        canonicalWindows(fs.realpathSync.native(scratch)) !== directory) return { code: 'activity-report-container' };
    try { first = fs.lstatSync(file); }
    catch (e) { return { code: e?.code === 'ENOENT' ? 'activity-report-missing' : 'activity-report-container' }; }
    if (!first.isFile() || first.isSymbolicLink() || first.size < 1 || first.size > limit ||
        canonicalWindows(fs.realpathSync.native(file)) !== target) return { code: 'activity-report-container' };
    fd = fs.openSync(file, 'r');
    const same = s => s.isFile() && s.dev === first.dev && s.ino === first.ino &&
      s.size === first.size && s.mtimeMs === first.mtimeMs && s.ctimeMs === first.ctimeMs;
    if (!same(fs.fstatSync(fd))) return { code: 'activity-report-container' };
    const result = Buffer.alloc(first.size + 1);
    let read = 0;
    while (read < result.length) {
      const n = fs.readSync(fd, result, read, result.length - read, read);
      if (!n) break;
      read += n;
    }
    return read === first.size && same(fs.fstatSync(fd))
      ? { bytes: result.subarray(0, read) } : { code: 'activity-report-container' };
  } catch { return { code: 'activity-report-container' }; }
  finally { if (fd !== undefined) fs.closeSync(fd); }
}

function selfCheck() {
  const path = 'C:\\runner\\work\\test\\device-activity-native-qa.test.ts';
  const dummy = 'DUMMY_PRIVATE_MARKER_NEVERSHARE';
  const sample = () => ({
    success: true, numTotalTests: 15, numPassedTests: 15, numFailedTests: 0, numPendingTests: 0, numTodoTests: 0,
    testResults: [{ name: path.replaceAll('\\', '/'), status: 'passed', message: dummy,
      assertionResults: [...categories.keys(), ...Array.from({length: 10}, (_, n) => vocabulary + n)]
        .map(title => ({ title, status: 'passed', failureMessages: [dummy] })) }],
  });
  const encoder = new TextEncoder();
  const raw = x => encoder.encode(JSON.stringify(x));
  let checked = 0;
  const assert = (got, want) => {
    checked++;
    if (got !== want || got.includes(dummy)) throw Error('Activity report self-check failed');
  };
  const run = (change, exit = 1) => { const value = sample(); change(value); return classify(raw(value), exit, path); };
  assert(classify(raw(sample()), 0, path), pass);
  assert(classify(raw(sample()), 1, path), 'activity-runner-nonzero');
  assert(classify(encoder.encode('{"' + dummy), 1, path), 'activity-report-invalid');
  assert(classify(new Uint8Array(limit + 1), 1, path), 'activity-report-container');
  assert(classify(Uint8Array.from([194, 32]), 1, path), 'activity-report-invalid');
  assert(run(r => { r.testResults[0].name = dummy; }), 'activity-report-id-mismatch');
  assert(run(r => { r.testResults[0].name = path.replace('test\\', 'test\\..\\test\\'); }), 'activity-report-id-mismatch');
  assert(run(r => { r.testResults[0].assertionResults.pop(); r.numTotalTests--; r.numPassedTests--; }), 'activity-required-absent');
  assert(run(r => { r.testResults[0].assertionResults[0].status = 'skipped'; r.numPassedTests--; r.numPendingTests++; }), 'activity-required-skipped');
  assert(run(r => { r.testResults[0].assertionResults[0].status = 'skipped'; }), 'activity-report-invalid');
  assert(run(r => { r.testResults[0].assertionResults[0].title = dummy; }), 'activity-unexpected-inventory');
  assert(run(r => { r.testResults[0].assertionResults[1].title = r.testResults[0].assertionResults[0].title; }), 'activity-report-invalid');
  const fail = r => {
    r.success = false; r.testResults[0].status = 'failed';
    r.testResults[0].assertionResults[0].status = 'failed'; r.numPassedTests--; r.numFailedTests++;
  };
  assert(run(fail), 'activity-shell-lifecycle');
  assert(run(fail, 0), 'activity-report-invalid');
  const marker = 'COMGU_QA_ACTIVITY_STAGE:';
  const markFailed = (r, s) => { fail(r); r.testResults[0].assertionResults[0].failureMessages = [s]; };
  assert(run(r => markFailed(r, 'Error: ' + marker + 'spawn-count\n at ' + dummy)), 'activity-lifecycle-spawn-count');
  assert(run(r => markFailed(r, marker + 'terminal-code-one\r\n at ' + dummy)), 'activity-lifecycle-terminal-code-one');
  assert(run(r => markFailed(r, marker + 'child-timeout')), 'activity-lifecycle-child-timeout');
  assert(run(r => markFailed(r, marker + dummy)), 'activity-shell-lifecycle');
  assert(run(r => markFailed(r, dummy + '\nError: ' + marker + 'mcp-call')), 'activity-shell-lifecycle');
  for (const shape of ['session-conflicting-fields', 'session-exit-five', 'session-exit-four', 'session-exit-one', 'session-exit-one-access-output', 'session-exit-one-command-output', 'session-exit-one-node-output', 'session-exit-one-parser-output', 'session-exit-other', 'session-exit-three', 'session-exit-zero', 'session-invalid-exit', 'session-invalid-id', 'session-mcp-child-create', 'session-mcp-child-failed', 'session-mcp-identity-policy', 'session-mcp-refused', 'session-mcp-shell-not-found', 'session-mcp-workspace-policy', 'session-missing-fields', 'session-missing-structure', 'session-wire-invalid', 'session-exit-six', 'session-exit-seven', 'session-exit-eight', 'session-shell-entered-zero', 'session-shell-missing-zero', 'shell-child-entry', 'shell-entry-absent', 'shell-node-not-started']) {
    assert(run(r => markFailed(r, 'Error: ' + marker + shape + '\n at ' + dummy)), 'activity-lifecycle-' + shape);
  }
  for (const e of ['terminal-code-zero', 'terminal-code-five', 'terminal-code-six', 'terminal-code-seven', 'terminal-code-eight', 'terminal-signal-without-code', 'terminal-code-missing', 'terminal-code-four-native-mismatch']) {
    assert(run(r => markFailed(r, 'Error: ' + marker + e + '\n at ' + dummy)), 'activity-lifecycle-' + e);
  }
  for (const v of ['zero', 'one', 'three', 'four', 'five', 'six', 'seven', 'eight', 'other', 'unavailable']) {
    assert(run(r => markFailed(r, marker + 'terminal-code-zero|native-' + v + '\n at ' + dummy)),
      'activity-lifecycle-terminal-code-zero,activity-native-return-' + v);
  }
  assert(run(r => markFailed(r, marker + 'terminal-code-zero|native-' + dummy)), 'activity-shell-lifecycle');
  assert(run(r => markFailed(r, marker + 'shell-entry-absent|native-four')), 'activity-shell-lifecycle');
  assert(run(r => markFailed(r, marker + 'terminal-code-zero|native-four|extra')), 'activity-shell-lifecycle');
  assert(run(r => {
    markFailed(r, marker + 'session-result');
    const list = r.testResults[0].assertionResults; list[2].status = 'failed';
    list[2].failureMessages = [marker + 'spawn-count']; r.numPassedTests--; r.numFailedTests++;
  }), 'activity-file-receipt,activity-lifecycle-session-result');
  assert(run(r => { fail(r); r.testResults[0].assertionResults[2].status = 'failed'; r.numPassedTests--; r.numFailedTests++; }),
    'activity-file-receipt,activity-shell-lifecycle');
  assert(run(r => { r.success = false; r.testResults[0].status = 'failed'; }), 'activity-suite-hook-failed');

  const dir = 'C:\\runner\\isolated', filename = dir + '\\native-result.json', bytes = raw(sample());
  const stat = (shape, size) => ({ isFile: () => shape === 'file', isDirectory: () => shape === 'dir',
    isSymbolicLink: () => shape === 'link', dev: 1, ino: 2, size, mtimeMs: 3, ctimeMs: 4 });
  const mock = shape => ({
    lstatSync(p) {
      if (p === dir) return stat('dir', 0);
      if (shape === 'missing') { const e = Error(dummy); e.code = 'ENOENT'; throw e; }
      return stat(shape === 'link' ? 'link' : 'file', shape === 'large' ? limit + 1 : bytes.length);
    },
    realpathSync: { native: p => p }, openSync: () => 1, closeSync() {},
    fstatSync: () => stat('file', shape === 'swap' ? bytes.length + 1 : bytes.length),
    readSync(fd, target, off, size, pos) {
      const part = bytes.subarray(pos, pos + size); target.set(part, off); return part.length;
    },
  });
  assert(readLocal(mock('missing'), filename, dir).code, 'activity-report-missing');
  for (const shape of ['link', 'large', 'swap']) {
    assert(readLocal(mock(shape), filename, dir).code, 'activity-report-container');
  }
  assert(readLocal(mock('file'), filename + '-elsewhere', dir).code, 'activity-report-container');
  assert(classify(readLocal(mock('file'), filename, dir).bytes, 0, path), pass);
  return checked;
}

module.exports = { classify, readLocal, selfCheck };
if (require.main === module) {
  try {
    if (process.argv.length === 3 && process.argv[2] === '--self-check') {
      if (selfCheck() !== 79) throw Error('Unexpected self-check inventory');
      process.stdout.write('Activity report classifier: 79 redaction and receipt checks passed.\n');
    } else {
      const [, , mode, report, scratch, exact, child] = process.argv;
      if (process.platform !== 'win32' || process.argv.length !== 7 || mode !== 'read' ||
          !/^-?[0-9]{1,12}$/.test(child)) throw Error('Activity report CLI admission denied');
      const local = readLocal(require('node:fs'), report, scratch);
      const result = local.code || classify(local.bytes, Number(child), exact);
      process.stdout.write(result + '\n');
      process.exitCode = result === pass ? 0 : 1;
    }
  } catch {
    process.stdout.write('activity-report-invalid\n');
    process.exitCode = 1;
  }
}
