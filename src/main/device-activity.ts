import type { DeviceAction } from '../shared/types.js';
import { logDeviceAction } from './logger.js';

const actions = new Set<DeviceAction['action']>([
  'exec_command', 'write_stdin', 'apply_patch', 'files_patch_v1', 'read', 'find', 'view_image', 'observe', 'computer'
]);
export const isDeviceTool = (name: string): name is DeviceAction['action'] => actions.has(name as DeviceAction['action']);

const commands = new Map<string, readonly string[]>([
  ['git', ['status', 'diff', 'log', 'show', 'add', 'commit', 'switch', 'checkout', 'fetch', 'pull', 'push']],
  ['npm', ['test', 'run', 'ci', 'install', 'uninstall']], ['pnpm', ['test', 'run', 'install']],
  ['python', []], ['python3', []], ['node', []], ['rg', []], ['ls', []], ['cat', []],
  ['dotnet', ['test', 'build', 'run']], ['cargo', ['test', 'build', 'check']],
  ['docker', ['build', 'run', 'compose', 'ps']], ['Get-ChildItem', []], ['Get-Content', []],
  ['Set-Content', []], ['Copy-Item', []], ['Move-Item', []], ['Remove-Item', []]
]);

/** A statement about the submitted script, not about PATH resolution or side effects. */
export function commandPreview(script: unknown): string | undefined {
  if (typeof script !== 'string' || script.length > 4096 || /[\r\n;|&<>`$%\\]/.test(script)) return;
  const match = /^[ \t]*([A-Za-z][A-Za-z0-9-]*)(?:[ \t]+([A-Za-z][A-Za-z0-9-]*)(?=[ \t]|$))?(?=[ \t]|$)/.exec(script);
  if (!match?.[1]) return;
  const program = match[1];
  const verbs = commands.get(program);
  if (!verbs) return;
  // Both returned words must have matched the finite application-owned vocabulary.
  return match[2] && verbs.includes(match[2]) ? program + ' ' + match[2] : program;
}

type Launcher = { shell: NonNullable<DeviceAction['shell']>; launcher: NonNullable<DeviceAction['launcher']> };
export type ProcessActivity =
  | (Launcher & { phase: 'launch_unconfirmed' | 'running' })
  | (Partial<Launcher> & { phase: 'exited'; exitCode: number | null; signal?: string | number | null })
  | { phase: 'unknown' };
export type ProcessObserver = (event: ProcessActivity) => void;

/** Bound to one dispatched call, never to a recyclable OS PID or terminal handle. */
export interface DeviceActionRecorder {
  observeProcess: ProcessObserver;
  workStarted(): void;
  confirmWrites(count: number): void;
  finish(failed: boolean): void;
}

let lastId = 0;
const signals = new Set(['SIGINT', 'SIGTERM', 'SIGKILL', 'SIGHUP', 'SIGQUIT', 'SIGABRT', 'SIGSEGV', 'SIGPIPE']);

export function createDeviceAction(
  source: DeviceAction['source'], name: string, args: unknown, exactAgent?: string | null
): DeviceActionRecorder | undefined {
  if (!isDeviceTool(name)) return;
  const input = args && typeof args === 'object' ? args as Record<string, unknown> : {};
  // Output/status polls don't run a new command or write to the terminal.
  if (name === 'write_stdin' && (typeof input.chars !== 'string' || !input.chars)) return;
  const batchSize = name === 'exec_command' && Array.isArray(input.cmds) ? Math.min(input.cmds.length, 20) : undefined;
  const requested = name === 'exec_command' && !batchSize ? commandPreview(input.cmd) : undefined;
  const actor = exactAgent && /^(?:prime|worker-[1-8])$/.test(exactAgent) ? exactAgent : undefined;
  const id = ++lastId;
  const action = name;
  let phase: DeviceAction['phase'] | undefined;
  let startedAt: number | undefined;
  let startTick: number | undefined;
  let launcher: Launcher | undefined;
  let changedFiles: number | undefined;
  let hasProcess = false;
  let terminal = false;

  function push(next: DeviceAction['phase'], detail: Pick<DeviceAction, 'exitCode' | 'signal'> = {}) {
    const verifiedLater = phase === 'unknown' && (next === 'exited' || (next === 'running' && hasProcess));
    if ((terminal && !verifiedLater) || phase === next) return;
    phase = next;
    terminal = next !== 'running' && next !== 'launch_unconfirmed';
    if (next === 'running') {
      startedAt = Date.now();
      startTick = performance.now();
    }
    const elapsedMs = terminal && startTick !== undefined ? Math.max(0, Math.round(performance.now() - startTick)) : undefined;
    logDeviceAction({ id, source, action, phase: next, ...launcher,
      ...(actor ? { actor } : {}),
      ...(startedAt !== undefined ? { startedAt } : {}),
      ...(elapsedMs !== undefined ? { elapsedMs } : {}),
      ...(changedFiles !== undefined ? { changedFiles } : {}),
      ...(requested ? { requested } : {}),
      ...(batchSize ? { batchSize } : {}),
      ...(detail.exitCode !== undefined ? { exitCode: detail.exitCode } : {}),
      ...(detail.signal !== undefined ? { signal: detail.signal } : {})
    });
  }

  return {
    observeProcess(event) {
      hasProcess = true;
      if (event.phase === 'running' || event.phase === 'launch_unconfirmed') {
        launcher = { shell: event.shell, launcher: event.launcher };
        push(event.phase);
      } else if (event.phase === 'exited') {
        if (!launcher && event.shell && event.launcher) launcher = { shell: event.shell, launcher: event.launcher };
        const exitCode = Number.isSafeInteger(event.exitCode) && event.exitCode !== null ? event.exitCode : undefined;
        const signal = typeof event.signal === 'string' && signals.has(event.signal) ? event.signal
          : typeof event.signal === 'number' && Number.isInteger(event.signal) && event.signal > 0 && event.signal <= 128
            ? event.signal : undefined;
        push(exitCode === undefined && signal === undefined ? 'unknown' : 'exited', { exitCode, signal });
      } else {
        push('unknown');
      }
    },
    workStarted() { push('running'); },
    confirmWrites(count) {
      if (Number.isSafeInteger(count) && count > 0) changedFiles = count;
    },
    finish(failed) {
      // An MCP yield/error is not a process exit. Wait for native observations.
      if (hasProcess) return;
      if (action === 'exec_command' && phase !== 'running') {
        push(failed ? 'not_started' : 'unknown');
      } else if (failed && (action === 'apply_patch' || action === 'files_patch_v1') && phase !== 'running') {
        push('not_started');
      } else {
        push(failed ? 'failed' : 'completed');
      }
    }
  };
}
