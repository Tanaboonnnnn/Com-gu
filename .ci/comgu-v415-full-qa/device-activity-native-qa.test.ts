import { promises as fs } from 'node:fs';
import path from 'node:path';
import { afterAll, beforeAll, expect, it, vi } from 'vitest';
import { unifiedExecManager } from '../src/main/codex/manager.js';
import { defaultConfig, initConfigPath, saveConfig } from '../src/main/config.js';
import { commandPreview, createDeviceAction } from '../src/main/device-activity.js';
import { formatLogAsJson, formatLogForClipboard, getLog, logInfo, onLog } from '../src/main/logger.js';
import { startMcpServer, type McpEndpoint } from '../src/main/mcp/server.js';
import { makeTempDir, removeTempDir } from './helpers.js';

let home = '';
let dir = '';
let endpoint: McpEndpoint;
let requestId = 0;
beforeAll(async () => {
  home = await makeTempDir('comgu-device-activity-');
  dir = path.join(home, 'workspace');
  await fs.mkdir(dir);
  initConfigPath(home);
  const config = defaultConfig();
  const roots = [{ name: 'workspace', path: dir }];
  const caps = { ...config.capabilities, command: true, create: true };
  await saveConfig({ ...config, capabilities: caps, roots, readOnly: false });
  endpoint = await startMcpServer(() => ({
    roots, caps, readOnly: false, sessionTools: false, agentTools: false, runtimeProfile: 'desktop-app'
  }));
});
afterAll(async () => {
  await endpoint?.stop();
  await unifiedExecManager.terminateAllProcesses();
  if (home) await removeTempDir(home);
});

async function call(name: string, args: Record<string, unknown>) {
  const response = await fetch(endpoint.urls.core, {
    method: 'POST',
    headers: { 'content-type': 'application/json', accept: 'application/json, text/event-stream',
      'x-request-id': 'wfr_not_an_agent_identity' },
    body: JSON.stringify({ jsonrpc: '2.0', id: ++requestId, method: 'tools/call', params: { name, arguments: args } })
  });
  expect(response.status).toBe(200);
  const body = await response.text();
  return JSON.parse(body.split(/\r?\n/).find(line => line.startsWith('data:'))?.slice(5) ?? body).result;
}

const events = () => getLog().flatMap(entry => entry.deviceAction ? [entry.deviceAction] : []);
const afterEvent = (last: number) => events().filter(e => e.id > last);

// QA-only failure categories. They do not expose paths, arguments, child
// output, session handles, raw errors, or the actual process ID.
const activityStages = [
  'setup', 'shell-selection', 'mcp-call', 'session-result', 'session-redaction', 'spawn-count', 'spawn-identity', 'launcher-receipt', 'command-preview', 'running-redaction', 'running-retention', 'release-write', 'waiting', 'child-timeout', 'child-not-started', 'child-not-released', 'terminal-missing', 'terminal-code-one', 'terminal-code-three', 'terminal-code-other', 'terminal-identity', 'terminal-redaction', 'cleanup',
  'session-conflicting-fields', 'session-exit-five', 'session-exit-four', 'session-exit-one', 'session-exit-one-access-output', 'session-exit-one-command-output', 'session-exit-one-node-output', 'session-exit-one-parser-output', 'session-exit-other', 'session-exit-three', 'session-exit-zero', 'session-invalid-exit', 'session-invalid-id', 'session-mcp-child-create', 'session-mcp-child-failed', 'session-mcp-identity-policy', 'session-mcp-refused', 'session-mcp-shell-not-found', 'session-mcp-workspace-policy', 'session-missing-fields', 'session-missing-structure', 'session-wire-invalid',
  'session-exit-six', 'session-exit-seven', 'session-exit-eight', 'session-shell-entered-zero', 'session-shell-missing-zero', 'shell-child-entry', 'shell-entry-absent', 'shell-node-not-started',
  'terminal-code-zero', 'terminal-code-five', 'terminal-code-six', 'terminal-code-seven', 'terminal-code-eight', 'terminal-signal-without-code', 'terminal-code-missing', 'terminal-code-four-native-mismatch'
] as const;
type ActivityStage = typeof activityStages[number];
const fixedNativeKinds = ['zero', 'one', 'three', 'four', 'five', 'six', 'seven', 'eight', 'other', 'unavailable'] as const;
type QaNativeKind = typeof fixedNativeKinds[number];
const activityMarker = (stage: ActivityStage, native?: QaNativeKind) =>
  new Error('COMGU_QA_ACTIVITY_STAGE:' + stage + (native ? '|native-' + native : ''));
function classifyLifecycleWait(e: {
  childStarted: boolean; childReleased: boolean; childTimedOut: boolean;
  sameAction: boolean; phase: string | undefined; exitCode: number | undefined;
  signalNoted: boolean; requireNativeProof: boolean; nativeReturn: QaNativeKind | undefined;
}): ActivityStage {
  if (e.childTimedOut) return 'child-timeout';
  if (!e.childStarted) return 'child-not-started';
  if (!e.childReleased) return 'child-not-released';
  if (!e.sameAction) return 'terminal-identity';
  if (e.phase !== 'exited') return 'terminal-missing';
  if (!Number.isSafeInteger(e.exitCode)) {
    return e.signalNoted ? 'terminal-signal-without-code' : 'terminal-code-missing';
  }
  if (e.exitCode === 0) return 'terminal-code-zero';
  if (e.exitCode === 1) return 'terminal-code-one';
  if (e.exitCode === 3) return 'terminal-code-three';
  if (e.exitCode === 5) return 'terminal-code-five';
  if (e.exitCode === 6) return 'terminal-code-six';
  if (e.exitCode === 7) return 'terminal-code-seven';
  if (e.exitCode === 8) return 'terminal-code-eight';
  if (e.exitCode !== 4) return 'terminal-code-other';
  if (e.requireNativeProof && e.nativeReturn !== 'four') return 'terminal-code-four-native-mismatch';
  return 'terminal-identity';
}
// Record only a fixed first-wire outcome in this disposable private test.
// No raw output, handles, physical paths, or arbitrary status values leave it.
function classifyFirstMcpSession(value: unknown): ActivityStage | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return 'session-wire-invalid';
  const reply = value as { isError?: unknown; content?: unknown; structuredContent?: unknown };
  if (reply.isError !== undefined && typeof reply.isError !== 'boolean') return 'session-wire-invalid';
  if (reply.isError) {
    const item = Array.isArray(reply.content) ? reply.content[0] : null;
    const summary = item?.type === 'text' && typeof item.text === 'string' ? item.text.slice(0, 2048) : '';
    if (/^(?:INVALID_COMMAND_PATH\b|WORKSPACE_SCOPE_REQUIRED:|WORKSPACE_SESSION_STALE:)/.test(summary)) return 'session-mcp-workspace-policy';
    if (summary.startsWith('CALLER_IDENTITY_REQUIRED:')) return 'session-mcp-identity-policy';
    if (summary.startsWith('SHELL_NOT_FOUND:')) return 'session-mcp-shell-not-found';
    if (/^exec_command failed for [^\r\n]{1,1400}: CreateProcess \{ message: /.test(summary)) return 'session-mcp-child-create';
    if (/^exec_command failed for [^\r\n]{1,1400}: ProcessFailed \{ message: /.test(summary)) return 'session-mcp-child-failed';
    return 'session-mcp-refused';
  }
  const valueOfResult = reply.structuredContent;
  if (!valueOfResult || typeof valueOfResult !== 'object' || Array.isArray(valueOfResult)) return 'session-missing-structure';
  const s = valueOfResult as Record<string, unknown>;
  const hasId = Object.hasOwn(s, 'session_id'), hasExit = Object.hasOwn(s, 'exit_code');
  if (hasId && hasExit) return 'session-conflicting-fields';
  if (hasId) return typeof s.session_id === 'number' && Number.isSafeInteger(s.session_id) && s.session_id > 0 ? null : 'session-invalid-id';
  if (!hasExit) return 'session-missing-fields';
  if (typeof s.exit_code !== 'number' || !Number.isSafeInteger(s.exit_code)) return 'session-invalid-exit';
  if (s.exit_code === 0) return 'session-exit-zero';
  if (s.exit_code === 1) {
    const head = typeof s.output === 'string' ? s.output.slice(0, 4096).replace(/\x1b\[[0-9;]{0,24}m/g, '') : '';
    if (/(?:^|\r?\n)[\t ]*ParserError(?::|\b)/m.test(head)) return 'session-exit-one-parser-output';
    if (/\bCommandNotFoundException\b/.test(head)) return 'session-exit-one-command-output';
    if (/(?:^|\r?\n)[\t ]*code:[\t ]*['"](?:MODULE_NOT_FOUND|ERR_MODULE_NOT_FOUND)['"](?:,|[ \t]*$)/m.test(head)) return 'session-exit-one-node-output';
    if (/(?:^|\r?\n)[\t ]*Error:[ \t]+(?:EACCES|EPERM):/.test(head)) return 'session-exit-one-access-output';
    return 'session-exit-one';
  }
  if (s.exit_code === 3) return 'session-exit-three';
  if (s.exit_code === 4) return 'session-exit-four';
  if (s.exit_code === 5) return 'session-exit-five';
  if (s.exit_code === 6) return 'session-exit-six';
  if (s.exit_code === 7) return 'session-exit-seven';
  if (s.exit_code === 8) return 'session-exit-eight';
  return 'session-exit-other';
}

function qaPowerShellLiteral(value: string): string {
  if (!value || /[\u0000-\u001f\u2018-\u201f]/.test(value)) throw new Error('Invalid fixture literal');
  return "'" + value.replaceAll("'", "''") + "'";
}
const qaWindowsNativeExitTemplate = String.raw`$ErrorActionPreference = 'Stop'
try {
  $qaWindowsRoot = __COMGU_QA_NATIVE_CWD_LITERAL__
  if ([IO.Path]::GetFullPath([Environment]::CurrentDirectory) -ine $qaWindowsRoot -or $PWD.ProviderPath -ine $qaWindowsRoot) { exit 5 }
  $qaShellPath = [IO.Path]::Combine($qaWindowsRoot, 'qa-shell-entered.txt')
  $qaShellMarker = [IO.File]::Open($qaShellPath, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
  try {
    $qaMark = [Text.Encoding]::UTF8.GetBytes('comgu-activity-shell-entered')
    $qaShellMarker.Write($qaMark, 0, $qaMark.Length)
  } finally { $qaShellMarker.Dispose() }
  $qaPinnedExecutable = __COMGU_QA_NATIVE_NODE_LITERAL__
  $qaPinnedEntry = [IO.Path]::Combine($qaWindowsRoot, 'wait.cjs')
  if (![IO.File]::Exists($qaPinnedExecutable) -or ![IO.File]::Exists($qaPinnedEntry)) { exit 8 }
  $qaStart = [System.Diagnostics.ProcessStartInfo]::new($qaPinnedExecutable)
  $qaStart.WorkingDirectory = $qaWindowsRoot
  $qaStart.UseShellExecute = $false
  $qaStart.CreateNoWindow = $true
  $qaStart.RedirectStandardOutput = $true
  $qaStart.RedirectStandardError = $true
  $qaStart.ArgumentList.Add($qaPinnedEntry)
  $qaStart.ArgumentList.Add('testArgNotForActivity')
  $qaChild = [System.Diagnostics.Process]::new()
  $qaChild.StartInfo = $qaStart
  $qaStarted = $false
  $qaCaptured = $false
  $qaNativeExit = $null
  $qaOutput = ''
  try {
    $qaStarted = $qaChild.Start()
    if ($qaStarted) {
      $qaOutBuf = [char[]]::new(257)
      $qaErrBuf = [char[]]::new(257)
      $qaOutRead = $qaChild.StandardOutput.ReadBlockAsync($qaOutBuf, 0, $qaOutBuf.Length)
      $qaErrRead = $qaChild.StandardError.ReadBlockAsync($qaErrBuf, 0, $qaErrBuf.Length)
      if ($qaChild.WaitForExit(16000) -and $qaOutRead.Wait(1200) -and $qaErrRead.Wait(1200)) {
        $qaNativeExit = $qaChild.ExitCode
        if ($qaOutRead.Result -lt $qaOutBuf.Length -and $qaErrRead.Result -eq 0) {
          $qaOutput = [string]::new($qaOutBuf, 0, $qaOutRead.Result)
          $qaCaptured = $true
        }
      }
    }
  } finally {
    try {
      if ($qaStarted -and !$qaChild.HasExited) {
        try { $qaChild.Kill() } catch { if (!$qaChild.HasExited) { throw } }
        if (!$qaChild.WaitForExit(2200)) { throw 'Fixture child cleanup did not complete' }
      }
    } finally { $qaChild.Dispose() }
  }
  if (!$qaCaptured -or $qaNativeExit -isnot [int]) { exit 6 }
  if ($qaNativeExit -eq 4) {
    if ($qaOutput -cne 'testOutputNotForActivity') { exit 7 }
    [Console]::Out.Write('testOutputNotForActivity')
  } elseif ($qaOutput -cne '') { exit 7 }
  $qaReturnKind = switch -Exact ($qaNativeExit) { 0 { 'zero' } 1 { 'one' } 3 { 'three' } 4 { 'four' } 5 { 'five' } 6 { 'six' } 7 { 'seven' } 8 { 'eight' } default { 'other' } }
  $qaReturnPath = [IO.Path]::Combine($qaWindowsRoot, 'qa-native-return.txt')
  $qaReturnMarker = [IO.File]::Open($qaReturnPath, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
  try {
    $qaReturnMark = [Text.Encoding]::UTF8.GetBytes('comgu-activity-native-' + $qaReturnKind)
    $qaReturnMarker.Write($qaReturnMark, 0, $qaReturnMark.Length)
  } finally { $qaReturnMarker.Dispose() }
  exit $qaNativeExit
} catch { exit 7 }`;

function qaOrdinalOnce(source: string, token: string, literal: string): string {
  const split = source.split(token);
  if (split.length !== 2) throw new Error('Expected exactly one fixture literal placeholder');
  return split.join(literal);
}
function qaGuardedNativeInvocation(bin: string, root: string): string {
  if (!/^[A-Za-z]:\\/.test(bin) || !/(?:^|\\)node\.exe$/i.test(bin) || !/^[A-Za-z]:\\[^\\]/.test(root)) {
    throw new Error('Expected verified native fixture paths');
  }
  // Keep the real approved shell launch and workspace; read the pinned test
  // child's own native process exit rather than ambient PowerShell state.
  return qaOrdinalOnce(
    qaOrdinalOnce(qaWindowsNativeExitTemplate, '__COMGU_QA_NATIVE_CWD_LITERAL__', qaPowerShellLiteral(root)),
    '__COMGU_QA_NATIVE_NODE_LITERAL__', qaPowerShellLiteral(bin)
  );
}

function samePinnedNode(first: string, running: string): boolean {
  const normalized = (s: string) => s.replaceAll('/', '\\').toLowerCase();
  return /^[A-Za-z]:\\/.test(first) && !/[\u0000-\u001f]/.test(first) &&
    normalized(first) === normalized(running) && normalized(first).endsWith('\\node.exe');
}

async function exactChildMarker(dir: string, file: string, expected: string): Promise<boolean> {
  try { return await fs.readFile(path.join(dir, file), 'utf8') === expected; }
  catch { return false; }
}

// This receipt records only a fixed class chosen after the real native return.
// Read at most 65 bytes from a fresh regular file in this same test directory.
async function readQaNativeReturn(dir: string): Promise<QaNativeKind> {
  const markerPath = path.join(dir, 'qa-native-return.txt');
  try {
    const item = await fs.lstat(markerPath);
    if (!item.isFile() || item.isSymbolicLink() || item.size < 1 || item.size > 64) return 'unavailable';
    const opened = await fs.open(markerPath, 'r');
    try {
      const stat = await opened.stat();
      if (!stat.isFile() || stat.dev !== item.dev || stat.ino !== item.ino || stat.size !== item.size) return 'unavailable';
      const bytes = Buffer.alloc(65);
      const read = await opened.read(bytes, 0, bytes.length, 0);
      if (read.bytesRead !== item.size) return 'unavailable';
      const prefix = 'comgu-activity-native-';
      const raw = bytes.subarray(0, read.bytesRead).toString('utf8');
      if (!raw.startsWith(prefix)) return 'unavailable';
      const kind = fixedNativeKinds.find(value => raw === prefix + value);
      return kind ?? 'unavailable';
    } finally { await opened.close(); }
  } catch { return 'unavailable'; }
}

it('links a real shell start to a later nonzero exit even when no client polls the yielded process', async () => {
  const last = events().at(-1)?.id ?? 0;
  const windows = process.platform === 'win32';
  // This copy is only used by the disposable native QA driver. Keep the
  // installed shell's real event and propagate the synthetic child's exact
  // exit status through PowerShell's -Command boundary.
  const qaPowerShell = process.env.COMGU_QA_ACTIVITY_PWSH;
  let stage: ActivityStage = 'shell-selection';
  let expectedTerminal: { id: number; startedAt: number | undefined } | undefined;
  let nativeDiagnostic: QaNativeKind | undefined;
  try {
    if (windows && (!qaPowerShell || !path.isAbsolute(qaPowerShell) ||
        path.basename(qaPowerShell).toLowerCase() !== 'pwsh.exe')) {
      throw activityMarker('shell-selection');
    }
    const plain = 'node wait.cjs testArgNotForActivity';
    let command = plain;
    let pinnedNodeForRedaction: string | undefined;
    let fixtureDirForRedaction: string | undefined;
    if (windows) {
      const selected = process.env.COMGU_QA_NODE;
      if (!selected || !path.win32.isAbsolute(selected)) throw activityMarker('shell-selection');
      const pinned = await fs.realpath(selected);
      const running = await fs.realpath(process.execPath);
      if (!samePinnedNode(pinned, running)) throw activityMarker('shell-selection');
      // The driver already verifies the physical Node SHA. Start, CWD and
      // real Node exit must be proven in the normal approved PowerShell process.
      const root = await fs.realpath(dir);
      command = qaGuardedNativeInvocation(pinned, root);
      pinnedNodeForRedaction = pinned;
      fixtureDirForRedaction = root;
    }
    stage = 'setup';
    await fs.writeFile(path.join(dir, 'wait.cjs'), `
    const fs = require('node:fs');
    const compare = p => process.platform === 'win32' ? p.toLowerCase() : p;
    if (compare(fs.realpathSync(process.cwd())) !== compare(fs.realpathSync(__dirname))) process.exit(5);
    fs.writeFileSync('child-started.txt', 'comgu-activity-child-started', { flag: 'wx' });
    const deadline = setTimeout(() => {
      try { fs.writeFileSync('child-timedout.txt', 'comgu-activity-child-timeout', { flag: 'wx' }); }
      finally { process.exit(3); }
    }, 12000);
    deadline.unref();
    const poll = setInterval(() => {
      if (fs.existsSync('release.txt')) {
        clearInterval(poll);
        clearTimeout(deadline);
        fs.writeFileSync('release-observed.txt', 'comgu-native-activity-released', { flag: 'wx' });
        process.stdout.write('testOutputNotForActivity');
        process.exitCode = 4;
      }
    }, 25);
    `);
    stage = 'mcp-call';
    const reply = await call('exec_command', {
      cmd: command, workdir: '/workspace', login: false, yield_time_ms: 250,
      ...(windows ? { shell: qaPowerShell } : {})
    });
    stage = 'session-result';
    const firstFailure = classifyFirstMcpSession(reply);
    if (firstFailure !== null) {
      stage = firstFailure;
      if (windows && firstFailure === 'session-exit-zero') {
        stage = await exactChildMarker(dir, 'qa-shell-entered.txt', 'comgu-activity-shell-entered')
          ? 'session-shell-entered-zero' : 'session-shell-missing-zero';
      }
      throw activityMarker(stage);
    }
    expect(typeof reply.structuredContent.session_id).toBe('number');
    stage = 'session-redaction';
    expect(formatLogForClipboard()).not.toContain(' -> ' + reply.structuredContent.session_id);
    stage = 'spawn-count';
    const beforeExit = afterEvent(last);
    expect(beforeExit).toHaveLength(1);
    const started = beforeExit[0]!;
    stage = 'spawn-identity';
    expect(started).toMatchObject({ action: 'exec_command', phase: 'running', source: 'core' });
    expect(Number.isSafeInteger(started.startedAt)).toBe(true);
    expectedTerminal = { id: started.id, startedAt: started.startedAt };
    stage = 'command-preview';
    expect(commandPreview(plain)).toBe('node');
    if (windows) {
      stage = 'launcher-receipt';
      expect(started).toMatchObject({ shell: 'powershell', launcher: 'shell' });
      stage = 'command-preview';
      expect(commandPreview(command)).toBeUndefined();
      expect(started).not.toHaveProperty('requested');
    } else expect(started).toHaveProperty('requested', 'node');
    stage = 'running-redaction';
    expect(started).not.toHaveProperty('actor');
    expect(started).not.toHaveProperty('changedFiles');
    stage = 'running-retention';
    for (let i = 0; i < 501; i++) logInfo('fixture system noise ' + i);
    expect(JSON.parse(formatLogAsJson('device'))).toMatchObject([{ deviceAction: { id: started.id, phase: 'running' } }]);
    expect(formatLogForClipboard('device')).not.toContain('system noise');
    if (windows) {
      stage = 'shell-child-entry';
      // Only read scoped local witness files. The client never polls MCP.
      await vi.waitFor(async () => {
        expect(await exactChildMarker(dir, 'qa-shell-entered.txt', 'comgu-activity-shell-entered')).toBe(true);
        expect(await exactChildMarker(dir, 'child-started.txt', 'comgu-activity-child-started')).toBe(true);
      }, { timeout: 4000 });
    }
    stage = 'release-write';
    await fs.writeFile(path.join(dir, 'release.txt'), '', { flag: 'wx' });
    stage = 'waiting';
    await vi.waitFor(async () => {
      // A timeout cannot satisfy the release proof, even if a shell reports
      // the same nonzero status. Only this actual child writes the sentinel.
      expect(await fs.readFile(path.join(dir, 'release-observed.txt'), 'utf8'))
        .toBe('comgu-native-activity-released');
      expect(afterEvent(last)).toMatchObject([
        { id: started.id, phase: 'exited', exitCode: 4, startedAt: started.startedAt, elapsedMs: expect.any(Number) }
      ]);
      if (windows) expect(await readQaNativeReturn(dir)).toBe('four');
    }, { timeout: 6000 });
    stage = 'terminal-redaction';
    for (const rendered of [JSON.stringify(getLog()), formatLogAsJson(), formatLogForClipboard()])
      for (const privateValue of ['testOutputNotForActivity', 'testArgNotForActivity', 'wfr_not_an_agent_identity',
        reply.structuredContent.terminal_handle ?? 'fixture_no_handle',
        ...(pinnedNodeForRedaction ? [pinnedNodeForRedaction, JSON.stringify(pinnedNodeForRedaction).slice(1, -1),
          pinnedNodeForRedaction.replaceAll('\\', '/')] : []),
        ...(fixtureDirForRedaction ? [fixtureDirForRedaction, JSON.stringify(fixtureDirForRedaction).slice(1, -1),
          fixtureDirForRedaction.replaceAll('\\', '/')] : [])])
        expect(rendered).not.toContain(privateValue);
  } catch {
    if (stage === 'shell-child-entry') {
      const entered = await exactChildMarker(dir, 'qa-shell-entered.txt', 'comgu-activity-shell-entered');
      const childStarted = await exactChildMarker(dir, 'child-started.txt', 'comgu-activity-child-started');
      if (!entered) stage = 'shell-entry-absent';
      else if (!childStarted) stage = 'shell-node-not-started';
    }
    if (stage === 'waiting') {
      // Observe only local fixture markers and the existing server audit;
      // this is deliberately not an MCP session/status poll.
      const candidates = afterEvent(last);
      // Match identity first. A different or duplicate action is not our result.
      const event = candidates.length === 1 && expectedTerminal &&
        candidates[0]?.id === expectedTerminal.id && candidates[0].startedAt === expectedTerminal.startedAt
        ? candidates[0] : undefined;
      if (windows && event?.phase === 'exited') nativeDiagnostic = await readQaNativeReturn(dir);
      stage = classifyLifecycleWait({
        childStarted: await exactChildMarker(dir, 'child-started.txt', 'comgu-activity-child-started'),
        childReleased: await exactChildMarker(dir, 'release-observed.txt', 'comgu-native-activity-released'),
        childTimedOut: await exactChildMarker(dir, 'child-timedout.txt', 'comgu-activity-child-timeout'),
        sameAction: !!event, phase: event?.phase, exitCode: event?.exitCode,
        signalNoted: event?.signal !== undefined, requireNativeProof: windows, nativeReturn: nativeDiagnostic
      });
    }
    throw activityMarker(stage, stage.startsWith('terminal-') ? nativeDiagnostic : undefined);
  } finally {
    try { await unifiedExecManager.terminateAllProcesses(); }
    catch { throw activityMarker('cleanup'); }
  }
});

it('reports a refusal before an invalid workdir spawns anything without returning launcher details in Activity', async () => {
  const last = events().at(-1)?.id ?? 0;
  const reply = await call('exec_command', {
    cmd: 'node testDeniedArgument', workdir: '/workspace/testSensitiveDirectory', login: false
  });
  expect(reply.isError).toBe(true);
  expect(afterEvent(last)).toMatchObject([{ action: 'exec_command', phase: 'not_started', source: 'core' }]);
  const audit = JSON.stringify(getLog().slice(-5));
  expect(audit).not.toContain('testSensitiveDirectory');
  expect(audit).not.toContain('testDeniedArgument');
});

it('states a file change only when the patch execution has observed it, without copying the path or content', async () => {
  const last = events().at(-1)?.id ?? 0;
  const file = 'testPrivateFilename.txt';
  const patch = ['*** Begin Patch', '*** Add File: /workspace/' + file, '+testContentNotForActivity', '*** End Patch'].join('\n');
  const transitions: Array<{ id: number; phase: string }> = [];
  const unsub = onLog(entry => { if (entry.deviceAction) transitions.push(entry.deviceAction); });
  try {
    const reply = await call('apply_patch', { patch });
    expect(reply.isError).not.toBe(true);
  } finally { unsub(); }
  expect(await fs.readFile(path.join(dir, file), 'utf8')).toContain('testContentNotForActivity');
  expect(afterEvent(last)).toMatchObject([{ action: 'apply_patch', phase: 'completed', changedFiles: 1 }]);
  expect(transitions).toMatchObject([
    { phase: 'running', id: last + 1 }, { phase: 'completed', id: last + 1, changedFiles: 1 }
  ]);
  for (const exported of [formatLogAsJson(), formatLogForClipboard()]) {
    expect(exported).not.toContain(file);
    expect(exported).not.toContain('testContentNotForActivity');
  }
});


it.each([
  ['git status --porcelain', 'git status'],
  ['npm run arbitraryPrivateScriptName', 'npm run'],
  ['node script.cjs objectTokenValue', 'node'],
  ['arbitraryExeName argument', undefined],
  ['git status; another command', undefined],
  ['git status && another command', undefined],
  ['git status | another command', undefined],
  ['git status > file', undefined],
  ['node $secret', undefined],
  ["& 'C:\\private\\script.exe'", undefined]
] as const)('exposes only safe operation vocabulary from %s', (command, expected) => {
  expect(commandPreview(command)).toBe(expected);
});

it('does not turn a lost exit into success and lets later observed signal replace uncertainty for the same id', () => {
  const recorder = createDeviceAction('core', 'exec_command', { cmd: 'node hidden.js' })!;
  recorder.observeProcess({ phase: 'launch_unconfirmed', shell: 'powershell', launcher: 'sandbox' });
  const id = events().at(-1)!.id;
  recorder.finish(false);
  expect(events().at(-1)).toMatchObject({ id, phase: 'launch_unconfirmed' });
  recorder.observeProcess({ phase: 'running', shell: 'powershell', launcher: 'sandbox' });
  recorder.observeProcess({ phase: 'unknown' });
  expect(events().at(-1)).toMatchObject({ id, phase: 'unknown', launcher: 'sandbox' });
  expect(events().at(-1)).not.toHaveProperty('exitCode');
  recorder.observeProcess({ phase: 'exited', exitCode: null, signal: 'SIGTERM' });
  expect(events().filter(entry => entry.id === id)).toMatchObject([{ id, phase: 'exited', signal: 'SIGTERM' }]);
  expect(formatLogForClipboard('device')).not.toContain('hidden.js');
});

it('keeps virtual image names out of both Device and legacy Activity diagnostics', async () => {
  const privateFile = 'fixtureActivityImagePath.png';
  await fs.writeFile(path.join(dir, privateFile), Buffer.from(
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=', 'base64'));
  const reply = await call('view_image', { path: '/workspace/' + privateFile });
  expect(reply.isError).not.toBe(true);
  expect(reply.content[0].type).toBe('image');
  for (const scope of ['all','device'] as const) {
    expect(formatLogAsJson(scope)).not.toContain(privateFile);
    expect(formatLogForClipboard(scope)).not.toContain(privateFile);
  }
});
