import { execFileSync } from 'node:child_process';
import { access, chmod, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  UnifiedExecError,
  UnifiedExecProcessManager,
  applyUnifiedExecEnv,
  execCommandResponseText,
  execCommandStructuredOutput,
  type ExecCommandToolOutput
} from '../src/main/codex/unified-exec.js';
import {
  DEFAULT_MAX_BACKGROUND_TERMINAL_TIMEOUT_MS,
  MAX_YIELD_TIME_MS,
  MIN_YIELD_TIME_MS,
  clampYieldTime
} from '../src/main/codex/unified-exec-constants.js';
import {
  defaultUserShell,
  deriveExecArgs,
  getShell,
  getShellByModelProvidedPath,
  posixShellPreference,
  shlexJoin
} from '../src/main/codex/shell.js';
import { terminateProcessTree } from '../src/main/exec.js';
import { composeCommandBatch, parseCommandBatchSections } from '../src/main/codex/command-batch.js';

const truncationPolicy = { kind: 'tokens' as const, tokens: 10_000 };

function manager(): UnifiedExecProcessManager {
  return new UnifiedExecProcessManager(DEFAULT_MAX_BACKGROUND_TERMINAL_TIMEOUT_MS);
}

async function waitForProcess(instance: UnifiedExecProcessManager, processId: number): Promise<void> {
  const deadline = Date.now() + 2_000;
  while (Date.now() < deadline) {
    if (instance.listProcesses().some((item) => item.processId === processId)) return;
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
  throw new Error(`process ${processId} was not stored as live`);
}

async function waitForFile(file: string): Promise<void> {
  const deadline = Date.now() + 2_000;
  while (Date.now() < deadline) {
    try {
      await access(file);
      return;
    } catch {
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
  }
  throw new Error(`file was not created: ${file}`);
}

async function waitForProcessExit(pid: number, timeoutMs = 4_000): Promise<boolean> {
  const deadline = performance.now() + timeoutMs;
  do {
    try {
      process.kill(pid, 0);
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === 'ESRCH') return true;
      throw error;
    }
    if (performance.now() >= deadline) return false;
    await new Promise((resolve) => setTimeout(resolve, 25));
  } while (true);
}

describe('Codex unified exec runtime parity', () => {
  const managers: UnifiedExecProcessManager[] = [];
  const tempRoots: string[] = [];

  afterEach(async () => {
    await Promise.all(managers.splice(0).map((item) => item.terminateAllProcesses()));
    await Promise.all(tempRoots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
  });

  /**
   * The failing command is quoted back to the model to retry, so the quoting has to survive
   * being read back. shlex ends the run, escapes the apostrophe and reopens: `'\''`. Spelled
   * as a double-quoted JavaScript string that collapses to three apostrophes, which is not a
   * longer way of writing the same thing — it leaves a quote open.
   */
  it('quotes an apostrophe the way shlex does, so the command reads back', () => {
    expect(shlexJoin(['rg', "it's"])).toBe("rg 'it'\\''s'");
    expect(shlexJoin(['rg', "it's"])).not.toContain("'''");
    // Our own glob expansion quotes every name it substitutes, so a script reaching this
    // function with apostrophes in it is the ordinary case, not a corner one.
    expect(shlexJoin(['powershell.exe', '-Command', "rg foo 'a.ts'"])).toBe(
      "powershell.exe -Command 'rg foo '\\''a.ts'\\'''"
    );
    expect(shlexJoin(['rg', 'plain-token'])).toBe('rg plain-token');
    expect(shlexJoin(['rg', ''])).toBe("rg ''");
    expect(shlexJoin(['rg', 'a\0b'])).toBe('<command included NUL byte>');
  });

  it('uses Codex login-shell argv semantics for PowerShell', () => {
    const shell = { shellType: 'powershell' as const, shellPath: 'powershell.exe' };
    expect(deriveExecArgs(shell, "Write-Output 'x'", true)).toEqual([
      'powershell.exe',
      '-Command',
      "Write-Output 'x'"
    ]);
    expect(deriveExecArgs(shell, "Write-Output 'x'", false)).toEqual([
      'powershell.exe',
      '-NoProfile',
      '-Command',
      "Write-Output 'x'"
    ]);
  });

  it.runIf(process.platform === 'win32')('keeps explicit powershell and pwsh names distinct', () => {
    // Both executables share the internal `powershell` shell type, but they do not share a
    // grammar. An explicit Windows PowerShell request must never be upgraded to pwsh merely
    // because pwsh happens to appear first in the default-shell preference order.
    const windowsPowerShell = getShellByModelProvidedPath('powershell');
    expect(windowsPowerShell).not.toBeNull();
    expect(path.basename(windowsPowerShell!.shellPath).toLowerCase()).toBe('powershell.exe');

    const windowsPowerShellExe = getShellByModelProvidedPath('powershell.exe');
    expect(windowsPowerShellExe).not.toBeNull();
    expect(path.basename(windowsPowerShellExe!.shellPath).toLowerCase()).toBe('powershell.exe');

    const pwsh = getShellByModelProvidedPath('pwsh');
    if (pwsh) expect(path.basename(pwsh.shellPath).toLowerCase()).toBe('pwsh.exe');
  });

  it('resolves a relative explicit shell path against the command cwd, not the app cwd', async () => {
    const root = await mkdtemp(path.join(tmpdir(), 'clf-shell-cwd-'));
    tempRoots.push(root);
    const tools = path.join(root, 'tools');
    await mkdir(tools, { recursive: true });
    const shellFile = path.join(tools, process.platform === 'win32' ? 'powershell.exe' : 'bash');
    await writeFile(shellFile, 'placeholder', 'utf8');
    if (process.platform !== 'win32') await chmod(shellFile, 0o755);

    const relative = process.platform === 'win32' ? '.\\tools\\powershell.exe' : './tools/bash';
    const resolved = getShellByModelProvidedPath(relative, root);
    expect(resolved).not.toBeNull();
    expect(path.normalize(resolved!.shellPath)).toBe(path.normalize(shellFile));
  });

  it.runIf(process.platform !== 'win32')('requires the POSIX executable bit for an explicit shell', async () => {
    const root = await mkdtemp(path.join(tmpdir(), 'clf-shell-executable-'));
    tempRoots.push(root);
    const shellFile = path.join(root, 'bash');
    await writeFile(shellFile, '#!/bin/sh\n', { encoding: 'utf8', mode: 0o644 });
    expect(getShellByModelProvidedPath(shellFile)).toBeNull();

    await chmod(shellFile, 0o755);
    expect(getShellByModelProvidedPath(shellFile)).toMatchObject({ shellType: 'bash', shellPath: shellFile });
  });

  it('classifies a launch failure as CreateProcess, matching Codex', async () => {
    const instance = manager();
    managers.push(instance);
    const processId = instance.allocateProcessId();

    await expect(
      instance.execCommand({
        command: ['__codex_missing_executable_for_parity_test__'],
        shellType: process.platform === 'win32' ? 'powershell' : 'bash',
        hookCommand: '__codex_missing_executable_for_parity_test__',
        processId,
        yieldTimeMs: 250,
        maxOutputTokens: undefined,
        truncationPolicy,
        cwd: process.cwd(),
        displayCwd: process.cwd(),
        env: applyUnifiedExecEnv(process.env),
        tty: false
      })
    ).rejects.toMatchObject({ kind: 'create_process' } satisfies Partial<UnifiedExecError>);
  });

  it('forces Codex pager/color environment defaults over inherited values', () => {
    const env = applyUnifiedExecEnv({
      PATH: 'sentinel-path',
      NO_COLOR: '0',
      TERM: 'xterm-256color',
      PAGER: 'less'
    });

    expect(env.PATH).toBe('sentinel-path');
    expect(env.NO_COLOR).toBe('1');
    expect(env.TERM).toBe('dumb');
    expect(env.PAGER).toBe('cat');
    expect(env.CODEX_CI).toBe('1');
  });

  it('keeps structured exec output under the same model budget as the text representation', () => {
    const output: ExecCommandToolOutput = {
      chunkId: 'cap-test',
      wallTimeMs: 1,
      rawOutput: Buffer.from('x'.repeat(240_000), 'utf8'),
      truncationPolicy,
      maxOutputTokens: undefined,
      processId: null,
      exitCode: 0,
      originalTokenCount: 60_000,
      outputOmittedBytes: null
    };
    const text = execCommandResponseText(output);
    const structured = execCommandStructuredOutput(output) as { output: string };
    expect(structured.output.length).toBeLessThan(output.rawOutput.length);
    expect(structured.output).toContain('truncated');
    expect(text).toContain(structured.output);
  });

  it('keeps the Codex bounds but honours an explicit short initial yield on Windows', () => {
    expect(clampYieldTime(0)).toBe(MIN_YIELD_TIME_MS);
    expect(clampYieldTime(250)).toBe(250);
    expect(clampYieldTime(Number.MAX_SAFE_INTEGER)).toBe(MAX_YIELD_TIME_MS);
  });

  it('keeps default shell resolution stable while its environment inputs are unchanged', () => {
    expect(defaultUserShell()).toBe(defaultUserShell());
  });

  it('uses Codex login-shell argv semantics for POSIX shells', () => {
    const bash = { shellType: 'bash' as const, shellPath: '/bin/bash' };
    expect(deriveExecArgs(bash, "printf '%s\\n' x", true)).toEqual([
      '/bin/bash',
      '-lc',
      "printf '%s\\n' x"
    ]);
    expect(deriveExecArgs(bash, "printf '%s\\n' x", false)).toEqual([
      '/bin/bash',
      '-c',
      "printf '%s\\n' x"
    ]);
  });

  it.runIf(process.platform !== 'win32')('restores packaged tool discovery after POSIX login startup rewrites PATH', async () => {
    const temp = await mkdtemp(path.join(tmpdir(), 'comgu-login-path-'));
    try {
      const packaged = path.join(temp, "app's packaged tools");
      const profile = path.join(temp, 'login-env');
      await mkdir(packaged);
      await writeFile(path.join(packaged, 'rg'), '#!/bin/sh\nexit 0\n', { mode: 0o755 });
      await writeFile(profile, 'export PATH=/usr/bin:/bin\nexport COMGU_TEST_PROFILE=loaded\n');
      const shell = { shellType: 'bash' as const, shellPath: '/bin/bash' };
      const [file, ...args] = deriveExecArgs(shell, 'printf "%s\\n" "$COMGU_TEST_PROFILE"; command -v rg; printf "%s\\n" "$PATH"', true, packaged);
      const output = execFileSync(file!, args, { encoding: 'utf8', env: { ...process.env, BASH_ENV: profile } });
      expect(output.trim().split('\n')).toEqual(['loaded', path.join(packaged, 'rg'), `${packaged}:/usr/bin:/bin`]);
    } finally {
      await rm(temp, { recursive: true, force: true });
    }
  });

  it('models macOS/Linux shell fallback policy without inventing a Windows shell', () => {
    expect(posixShellPreference('darwin', null)).toEqual(['zsh', 'bash']);
    expect(posixShellPreference('linux', null)).toEqual(['bash', 'zsh']);
    expect(posixShellPreference('darwin', 'bash')).toEqual(['bash', 'zsh']);
    expect(posixShellPreference('linux', 'zsh')).toEqual(['zsh', 'bash']);
    expect(posixShellPreference('darwin', null)).not.toContain('powershell');
    expect(posixShellPreference('linux', null)).not.toContain('cmd');
  });

  it('does not let batch command output impersonate wrapper exit markers', () => {
    const batch = composeCommandBatch(['Write-Output one', 'Write-Output two'], 'powershell');
    const marker = /clf-batch:([0-9a-f]{24})/.exec(batch)?.[1];
    expect(marker).toBeDefined();

    const output = [
      `--- command 1/2 --- [clf-batch:${marker}]`,
      '--- exit code 0 ---',
      'real failure',
      `--- exit code 5 --- [clf-batch:${marker}]`,
      `--- command 2/2 --- [clf-batch:${marker}]`,
      'no matches',
      `--- exit code 1 --- [clf-batch:${marker}]`
    ].join('\n');

    expect(parseCommandBatchSections(output)).toEqual([
      { index: 1, exitCode: 5, text: '--- exit code 0 ---\nreal failure' },
      { index: 2, exitCode: 1, text: 'no matches' }
    ]);
  });

  it('preserves a completed pipe command exit code and drains both output streams', async () => {
    const instance = manager();
    managers.push(instance);
    const processId = instance.allocateProcessId();
    const initial = await instance.execCommand({
      command: [
        process.execPath,
        '-e',
        "process.stdout.write('stdout-marker\\n'); process.stderr.write('stderr-marker\\n'); process.exit(17)"
      ],
      shellType: process.platform === 'win32' ? 'powershell' : 'bash',
      hookCommand: 'pipe exit-code parity child',
      processId,
      yieldTimeMs: 10_000,
      maxOutputTokens: undefined,
      truncationPolicy,
      cwd: process.cwd(),
      displayCwd: process.cwd(),
      env: applyUnifiedExecEnv(process.env),
      tty: false
    });

    // A heavily loaded Windows/ARM runner can deliver both pipe streams before the child exit
    // notification reaches Node. That is still a live managed session, not a lost exit code.
    // If the initial yield returns during that narrow window, poll the exact same session to its
    // terminal state and verify the combined bytes/exit status there.
    const terminal =
      initial.processId === null
        ? initial
        : await instance.writeStdin({
            processId: initial.processId,
            input: '',
            yieldTimeMs: 30_000,
            maxOutputTokens: undefined,
            truncationPolicy
          });
    const combinedOutput = Buffer.concat([initial.rawOutput, terminal === initial ? Buffer.alloc(0) : terminal.rawOutput]);

    expect(terminal.processId).toBeNull();
    expect(terminal.exitCode).toBe(17);
    expect(combinedOutput.toString('utf8')).toContain('stdout-marker');
    expect(combinedOutput.toString('utf8')).toContain('stderr-marker');
  });

  it('returns an empty write_stdin poll as soon as the first output arrives', async () => {
    const instance = manager();
    managers.push(instance);
    const processId = instance.allocateProcessId();
    const initial = await instance.execCommand({
      command: [
        process.execPath,
        '-e',
        "setTimeout(() => process.stdout.write('first-poll-output\\n'), 600); setInterval(() => {}, 1_000)"
      ],
      shellType: process.platform === 'win32' ? 'powershell' : 'bash',
      hookCommand: 'delayed poll output child',
      processId,
      yieldTimeMs: 250,
      maxOutputTokens: undefined,
      truncationPolicy,
      cwd: process.cwd(),
      displayCwd: process.cwd(),
      env: applyUnifiedExecEnv(process.env),
      tty: false
    });
    expect(initial.processId).toBe(processId);
    expect(initial.rawOutput.toString('utf8')).not.toContain('first-poll-output');

    const polled = await instance.writeStdin({
      processId,
      input: '',
      yieldTimeMs: 5_000,
      maxOutputTokens: undefined,
      truncationPolicy
    });
    expect(polled.rawOutput.toString('utf8')).toContain('first-poll-output');
    // This runs beside process-heavy Windows suites in CI. Under scheduler contention the
    // child's own 600 ms timer can fire a couple of seconds late even though write_stdin wakes
    // immediately on that first byte. The contract we need to distinguish is "first output"
    // versus "wait the whole 5 s poll window", so keep a real margin below that deadline without
    // treating host scheduling latency as a runtime regression.
    expect(polled.wallTimeMs).toBeLessThan(4_500);
    expect(polled.processId).toBe(processId);
  });

  it.runIf(process.platform === 'win32')('forces UTF-8 for PowerShell pipe output like Codex', async () => {
    const shell = getShell('powershell');
    expect(shell).not.toBeNull();
    const instance = manager();
    managers.push(instance);
    const processId = instance.allocateProcessId();
    const marker = 'héllo 中文 😀';
    const output = await instance.execCommand({
      command: deriveExecArgs(shell!, `Write-Output '${marker}'`, false),
      shellType: 'powershell',
      hookCommand: `Write-Output '${marker}'`,
      processId,
      // This test is about the encoding of what PowerShell writes, not about yield timing.
      // It used to pass 250 ms and observe an exit anyway, because the Windows floor silently
      // raised every initial yield to ten seconds. With that floor gone the 250 ms is real, and
      // a loaded machine starts PowerShell more slowly than that — so the call would return a
      // session id and no exit code. Ask for the window the floor used to grant it.
      yieldTimeMs: 10_000,
      maxOutputTokens: undefined,
      truncationPolicy,
      cwd: process.cwd(),
      displayCwd: process.cwd(),
      env: applyUnifiedExecEnv(process.env),
      tty: false
    });

    expect(output.exitCode).toBe(0);
    expect(output.rawOutput.toString('utf8')).toContain(marker);
  });

  it.each([false, true])('drains a launch still resolving during shutdown (reuse id: %s)', async reuse => {
    const instance = manager();
    managers.push(instance);
    const allocate = () => {
      const random = vi.spyOn(Math, 'random').mockReturnValueOnce(0);
      try { return instance.allocateProcessId(); }
      finally { random.mockRestore(); }
    };
    // Real Windows tree cleanup can spend 12 s enumerating descendants.
    // Neither child may exit merely because the other child's drain is slow.
    // A file handshake controls normal exit; the unref'ed timer only prevents
    // a stray process if the test worker itself is forcibly stopped.
    const root = await mkdtemp(path.join(tmpdir(), 'comgu-id-reuse-'));
    tempRoots.push(root);
    const marker = path.join(root, 'release');
    const script = [
      "const fs = require('node:fs')",
      "const poll = setInterval(() => { if (fs.existsSync(process.argv[1])) { clearInterval(poll); console.log('released-' + process.argv[2]); } }, 40)",
      'setTimeout(() => process.exit(2), 90000).unref()'
    ].join(';');
    const launch = (processId: number, hookCommand: string) => instance.execCommand({
      command: [process.execPath, '-e', script, marker, hookCommand],
      shellType: 'bash', hookCommand, processId, yieldTimeMs: 250,
      maxOutputTokens: undefined, truncationPolicy, cwd: process.cwd(), displayCwd: '/workspace',
      env: applyUnifiedExecEnv(process.env), tty: false
    });
    const processId = allocate();
    const pending = launch(processId, 'pending');
    // No microtask between launch and shutdown: spawn has not handed off ownership.
    const shutdown = instance.terminateAllProcesses();
    const replacement = reuse ? launch(allocate(), 'replacement') : null;
    try {
      const [old, fresh, drained] = await Promise.allSettled([pending, replacement, shutdown]);
      expect(drained.status).toBe('fulfilled');
      expect(old).toMatchObject({ status: 'fulfilled', value: { processId: null } });
      if (replacement) {
        expect(fresh).toMatchObject({ status: 'fulfilled', value: { processId } });
        const live = instance.listProcesses();
        expect(live).toMatchObject([{ processId, command: 'replacement' }]);
        await writeFile(marker, 'release');
        const response = await instance.writeStdin({
          processId, input: '', yieldTimeMs: 5_000, maxOutputTokens: undefined, truncationPolicy
        });
        expect(response.rawOutput.toString()).toContain('released-replacement');
        expect(await waitForProcessExit(live[0]!.pid)).toBe(true);
      } else {
        expect(instance.listProcesses()).toEqual([]);
      }
    } finally {
      await writeFile(marker, 'release');
    }
  });

  it('lets the initial exec response observe concurrent termination, matching Codex', async () => {
    const instance = manager();
    managers.push(instance);
    const processId = instance.allocateProcessId();
    const initial = instance.execCommand({
      command: [process.execPath, '-e', 'setInterval(() => {}, 1_000)'],
      shellType: process.platform === 'win32' ? 'powershell' : 'bash',
      hookCommand: 'long-running parity child',
      processId,
      yieldTimeMs: 30_000,
      maxOutputTokens: undefined,
      truncationPolicy,
      cwd: process.cwd(),
      displayCwd: process.cwd(),
      env: applyUnifiedExecEnv(process.env),
      tty: false
    });

    await waitForProcess(instance, processId);
    expect(await instance.terminateProcess(processId)).toBe(true);

    await expect(initial).resolves.toMatchObject({ processId: null });
    expect(instance.listProcesses()).toEqual([]);
  });

  it('finishes the original command without reporting or releasing a reused process id', async () => {
    const root = await mkdtemp(path.join(tmpdir(), 'clf-initial-exec-race-'));
    tempRoots.push(root);
    const exitTrigger = path.join(root, 'exit-original');
    const instance = manager();
    managers.push(instance);
    const allocate = (...values: number[]) => {
      const random = vi.spyOn(Math, 'random');
      for (const value of values) random.mockReturnValueOnce(value);
      try {
        return instance.allocateProcessId();
      } finally {
        random.mockRestore();
      }
    };
    const processId = allocate(0);
    let releaseInitial!: () => void;
    const initialGate = new Promise<void>((resolve) => { releaseInitial = resolve; });
    // Block only the original output collector's exit wakeup, not the OS child or
    // subsequent write_stdin call. This makes the order independent of runner timing.
    type Notifier = { notified(): { promise: Promise<void>; dispose(): void } };
    type Held = { process: { cancelNotify: Notifier } };
    const processes = (instance as unknown as { processes: Map<number, Held> }).processes;
    const store = processes.set.bind(processes);
    const gate = vi.spyOn(processes, 'set').mockImplementationOnce((id, entry) => {
      const notifier = entry.process.cancelNotify;
      const notified = notifier.notified.bind(notifier);
      vi.spyOn(notifier, 'notified').mockImplementationOnce(() => {
        const wait = notified();
        return { ...wait, promise: wait.promise.then(() => initialGate) };
      });
      return store(id, entry);
    });
    const launch = (id: number, script: string, yieldTimeMs: number) =>
      instance.execCommand({
        command: [process.execPath, '-e', script],
        shellType: process.platform === 'win32' ? 'powershell' : 'bash',
        hookCommand: script,
        processId: id,
        yieldTimeMs,
        maxOutputTokens: undefined,
        truncationPolicy,
        cwd: root,
        displayCwd: root,
        env: applyUnifiedExecEnv(process.env),
        tty: false
      });
    const initial = launch(processId, `setInterval(() => { if (require('node:fs').existsSync(${JSON.stringify(exitTrigger)})) process.exit(7); }, 10)`, 30_000);
    void initial.catch(() => {});
    try {
      await waitForProcess(instance, processId);
      await writeFile(exitTrigger, 'done');
      await expect.poll(() => instance.listProcesses(), { timeout: 5_000 }).toEqual([]);
      const completedPoll = await instance.writeStdin({ processId, input: '', yieldTimeMs: 250, maxOutputTokens: undefined, truncationPolicy });
      expect(completedPoll).toMatchObject({ processId: null, exitCode: 7 });

      const reservationProbe = allocate(0, 0.5);
      instance.releaseProcessId(reservationProbe);
      // Force an exceptional release/reuse to verify completion still uses the exact
      // captured child, even when the numeric ID already denotes another live command.
      instance.releaseProcessId(processId);
      expect(allocate(0)).toBe(processId);
      await expect(launch(processId, 'setInterval(() => {}, 1000)', 250)).resolves.toMatchObject({ processId });

      releaseInitial();
      await expect(initial).resolves.toMatchObject({ processId: null, exitCode: 7 });
      expect(reservationProbe).not.toBe(processId);
      expect(instance.listProcesses().map((entry) => entry.processId)).toEqual([processId]);
    } finally {
      releaseInitial();
      gate.mockRestore();
      await instance.terminateAllProcesses();
      await initial.catch(() => {});
    }
  });

  it.runIf(process.platform === 'win32')('Ctrl-C on a Windows pipe session terminates the whole process tree', async () => {
    const root = await mkdtemp(path.join(tmpdir(), 'clf-pipe-interrupt-parity-'));
    tempRoots.push(root);
    const ready = path.join(root, 'grandchild.pid');
    const probe = path.join(root, 'post-cancel-probe');
    const survived = path.join(root, 'grandchild-survived.txt');
    // A slow runner must not make the leaf report success before cancellation even starts.
    const grandchildScript = `const fs = require('node:fs'); setInterval(() => { if (fs.existsSync(${JSON.stringify(probe)})) fs.writeFileSync(${JSON.stringify(survived)}, 'survived'); }, 25);`;
    const parentScript = `const {spawn}=require('node:child_process'); const fs=require('node:fs'); const child=spawn(${JSON.stringify(process.execPath)}, ['-e', ${JSON.stringify(grandchildScript)}], {stdio:'ignore'}); const ready = ${JSON.stringify(ready)}; fs.writeFileSync(ready + '.tmp', String(child.pid)); fs.renameSync(ready + '.tmp', ready); setInterval(() => {}, 1000);`;

    const instance = manager();
    managers.push(instance);
    const processId = instance.allocateProcessId();
    const initial = instance.execCommand({
      command: [process.execPath, '-e', parentScript],
      shellType: 'powershell',
      hookCommand: 'pipe process-tree parity child',
      processId,
      yieldTimeMs: 30_000,
      maxOutputTokens: undefined,
      truncationPolicy,
      cwd: root,
      displayCwd: root,
      env: applyUnifiedExecEnv(process.env),
      tty: false
    });

    await waitForProcess(instance, processId);
    await waitForFile(ready);
    const grandchildPid = Number((await readFile(ready, 'utf8')).trim());
    if (!Number.isSafeInteger(grandchildPid) || grandchildPid <= 0) throw new Error('invalid grandchild PID');
    let grandchildExited = false;
    try {
      process.kill(grandchildPid, 0);
      const interrupted = await instance.writeStdin({
        processId,
        input: String.fromCharCode(3),
        yieldTimeMs: 250,
        maxOutputTokens: undefined,
        truncationPolicy
      });
      expect(interrupted.processId).toBeNull();
      await expect(initial).resolves.toMatchObject({ processId: null });
      // Trigger the harmless marker only after both tool calls have returned. The liveness
      // assertion catches a surviving leaf even if its JavaScript never gets scheduled.
      await writeFile(probe, 'check after cancellation', 'utf8');
      grandchildExited = await waitForProcessExit(grandchildPid);
      const wroteAfterCancellation = await access(survived).then(
        () => true,
        (error: NodeJS.ErrnoException) => {
          if (error.code === 'ENOENT') return false;
          throw error;
        }
      );
      expect({ grandchildExited, wroteAfterCancellation }, `grandchild PID ${grandchildPid}`).toEqual({
        grandchildExited: true,
        wroteAfterCancellation: false
      });
    } finally {
      if (!grandchildExited) {
        await terminateProcessTree(grandchildPid, true).catch(() => undefined);
      }
    }
  });

  it.runIf(process.platform !== 'win32')('Ctrl-C on a POSIX pipe session terminates the whole process group', async () => {
    const root = await mkdtemp(path.join(tmpdir(), 'clf-posix-pipe-interrupt-parity-'));
    tempRoots.push(root);
    const ready = path.join(root, 'grandchild.pid');
    const survived = path.join(root, 'grandchild-survived.txt');
    const grandchildScript = `setTimeout(() => require('node:fs').writeFileSync(${JSON.stringify(survived)}, 'survived'), 900); setInterval(() => {}, 1000);`;
    const parentScript = `const {spawn}=require('node:child_process'); const fs=require('node:fs'); const child=spawn(${JSON.stringify(process.execPath)}, ['-e', ${JSON.stringify(grandchildScript)}], {stdio:'ignore'}); fs.writeFileSync(${JSON.stringify(ready)}, String(child.pid)); setInterval(() => {}, 1000);`;

    const instance = manager();
    managers.push(instance);
    const processId = instance.allocateProcessId();
    const initial = instance.execCommand({
      command: [process.execPath, '-e', parentScript],
      shellType: 'bash',
      hookCommand: 'POSIX pipe process-group parity child',
      processId,
      yieldTimeMs: 30_000,
      maxOutputTokens: undefined,
      truncationPolicy,
      cwd: root,
      displayCwd: root,
      env: applyUnifiedExecEnv(process.env),
      tty: false
    });

    await waitForProcess(instance, processId);
    await waitForFile(ready);
    const grandchildPid = Number.parseInt(await readFile(ready, 'utf8'), 10);
    try {
      const interrupted = await instance.writeStdin({
        processId,
        input: String.fromCharCode(3),
        yieldTimeMs: 250,
        maxOutputTokens: undefined,
        truncationPolicy
      });
      expect(interrupted.processId).toBeNull();
      await expect(initial).resolves.toMatchObject({ processId: null });
      await new Promise((resolve) => setTimeout(resolve, 1_200));
      await expect(access(survived)).rejects.toBeDefined();
    } finally {
      if (Number.isInteger(grandchildPid) && grandchildPid > 0) {
        await terminateProcessTree(grandchildPid, true).catch(() => undefined);
      }
    }
  });

  it.runIf(process.platform !== 'win32')('terminating a POSIX PTY session kills descendants in its process group', async () => {
    const root = await mkdtemp(path.join(tmpdir(), 'clf-posix-pty-tree-parity-'));
    tempRoots.push(root);
    const ready = path.join(root, 'grandchild.pid');
    const survived = path.join(root, 'grandchild-survived.txt');
    const grandchildScript = `setTimeout(() => require('node:fs').writeFileSync(${JSON.stringify(survived)}, 'survived'), 900); setInterval(() => {}, 1000);`;
    const parentScript = `const {spawn}=require('node:child_process'); const fs=require('node:fs'); const child=spawn(${JSON.stringify(process.execPath)}, ['-e', ${JSON.stringify(grandchildScript)}], {stdio:'ignore'}); fs.writeFileSync(${JSON.stringify(ready)}, String(child.pid)); setInterval(() => {}, 1000);`;

    const instance = manager();
    managers.push(instance);
    const processId = instance.allocateProcessId();
    const initial = instance.execCommand({
      command: [process.execPath, '-e', parentScript],
      shellType: 'bash',
      hookCommand: 'POSIX PTY process-group parity child',
      processId,
      yieldTimeMs: 250,
      maxOutputTokens: undefined,
      truncationPolicy,
      cwd: root,
      displayCwd: root,
      env: applyUnifiedExecEnv(process.env),
      tty: true
    });

    await waitForProcess(instance, processId);
    await waitForFile(ready);
    const grandchildPid = Number.parseInt(await readFile(ready, 'utf8'), 10);
    try {
      expect(await instance.terminateProcess(processId)).toBe(true);
      await expect(initial).resolves.toMatchObject({ processId: null });
      await new Promise((resolve) => setTimeout(resolve, 1_200));
      await expect(access(survived)).rejects.toBeDefined();
    } finally {
      if (Number.isInteger(grandchildPid) && grandchildPid > 0) {
        await terminateProcessTree(grandchildPid, true).catch(() => undefined);
      }
    }
  });
});
