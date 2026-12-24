import { EventEmitter } from 'node:events';
import { afterEach, expect, it, vi } from 'vitest';
import { UnifiedExecProcessManager } from '../src/main/codex/unified-exec.js';
import { createDeviceAction } from '../src/main/device-activity.js';
import { getLog } from '../src/main/logger.js';

const mock = vi.hoisted(() => ({ sandbox: vi.fn(), pty: vi.fn(), terminate: vi.fn(async () => {}) }));
vi.mock('../src/main/run/command-sandbox.js', () => ({ spawnSandboxedCommand: mock.sandbox }));
vi.mock('../src/main/exec.js', () => ({ terminateProcessTree: mock.terminate }));
vi.mock('node-pty', () => ({ default: { spawn: mock.pty } }));

const receipt = () => getLog().filter(entry => entry.deviceAction).at(-1)?.deviceAction;
function exec(manager: UnifiedExecProcessManager, observeProcess: ReturnType<typeof createDeviceAction>, sandbox: boolean) {
  return manager.execCommand({
    command: ['not-an-os-executable', '-c', 'synthetic only'], shellType: 'sh',
    hookCommand: 'synthetic only', cwd: '.', displayCwd: '/fixture',
    env: {}, processId: manager.allocateProcessId(), tty: !sandbox, yieldTimeMs: 250,
    maxOutputTokens: 100, truncationPolicy: { kind: 'tokens', tokens: 100 },
    observeProcess: observeProcess?.observeProcess,
    ...(sandbox ? { sandbox: { roots: ['/fixture'], authority: { conversationId: 'fixture-chat', runId: 'test', scopeFingerprint: 'fixture' } } } : {})
  });
}

afterEach(() => {
  vi.useRealTimers();
  vi.clearAllMocks();
});

it('does not leave an already-exited sandbox launcher as an active terminal or Activity receipt', async () => {
  vi.useFakeTimers();
  const child = Object.assign(new EventEmitter(), { pid: 55_555, exitCode: 8, signalCode: null, stdout: null, stderr: null });
  // Fixture models an asynchronous SDK return after both native events already happened.
  mock.sandbox.mockResolvedValueOnce({ kind: 'child', process: child });
  const manager = new UnifiedExecProcessManager(60_000);
  const record = createDeviceAction('core', 'exec_command', { cmd: 'npm test' });
  try {
    const cmd = exec(manager, record, true);
    await vi.advanceTimersByTimeAsync(1000);
    expect(await cmd).toMatchObject({ processId: null, exitCode: 8 });
    expect(receipt()).toMatchObject({ phase: 'exited', exitCode: 8, launcher: 'sandbox' });
    expect(receipt()).not.toHaveProperty('startedAt');
    expect(manager.listProcesses()).toEqual([]);
  } finally {
    const done = manager.terminateAllProcesses();
    await vi.advanceTimersByTimeAsync(20000);
    await done;
  }
});

it('retires an unconfirmed PTY from the running view at the startup deadline; only real evidence restores it', async () => {
  vi.useFakeTimers();
  // node-pty supports multiple subscriptions (runtime and observer).
  const events = new EventEmitter();
  const pty = { pid: 0, onData: (callback: (data: string) => void) => events.on('data', callback),
    onExit: (callback: (event: { exitCode: number }) => void) => events.on('exit', callback), kill: vi.fn() };
  mock.pty.mockReturnValueOnce(pty);
  const manager = new UnifiedExecProcessManager(60_000);
  const observer = createDeviceAction('core', 'exec_command', { cmd: 'git status' });
  try {
    const cmd = exec(manager, observer, false);
    await vi.advanceTimersByTimeAsync(1000);
    expect((await cmd).processId).not.toBeNull();
    expect(receipt()).toMatchObject({ phase: 'launch_unconfirmed' });
    const started = receipt()!;
    observer?.finish(false);
    await vi.advanceTimersByTimeAsync(6000);
    expect(receipt()).toMatchObject({ id: started.id, phase: 'unknown' });
    expect(receipt()).not.toHaveProperty('startedAt');
    pty.pid = 55_556;
    events.emit('data', 'fixture output is private'); // PID observation, not payload
    expect(receipt()).toMatchObject({ id: started.id, phase: 'running', startedAt: expect.any(Number) });
    events.emit('exit', { exitCode: 0 });
    expect(receipt()).toMatchObject({ id: started.id, phase: 'exited', exitCode: 0 });
    expect(getLog().filter(entry => entry.deviceAction?.id === started.id)).toHaveLength(1);
  } finally {
    await manager.terminateAllProcesses();
  }
});
