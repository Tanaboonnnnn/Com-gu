/**
 * Minimal in-memory log for the diagnostics panel.
 *
 * Nothing here is written to disk. Callers are responsible for not passing secrets;
 * as a backstop, anything that looks like an OpenAI key or a tunnel token is masked
 * before it is stored, so a mistake upstream cannot leak a credential into the UI.
 *
 * A line written while a tool call is running inherits that call's agent, which is what
 * makes the per-agent Activity filter mean anything. Lines written outside a call —
 * startup, the tunnel, the servers — stay unattributed, because they genuinely are.
 */

import { ACTIVITY_LIMIT, type DeviceAction, type LogEntry } from '../shared/types.js';
import { currentAgent } from './mcp/call-context.js';

const entries: LogEntry[] = [];
// Running device commands must not roll out of view because of tunnel health messages.
const deviceReceipts = new Map<number, LogEntry>();
let sequence = 0;
const listeners = new Set<(entry: LogEntry) => void>();

/** Masks anything shaped like a credential, wherever it appears in a message. */
export function redact(message: string): string {
  return message
    .replace(/\bsk-[A-Za-z0-9_-]{8,}/g, 'sk-***')
    .replace(/\b(ey[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,})/g, '***jwt***')
    .replace(/\b[A-Za-z0-9_-]{40,}\b/g, (match) =>
      // Long opaque strings are tokens far more often than they are prose.
      /^[A-Za-z0-9_-]+$/.test(match) ? '***' : match
    );
}

/**
 * Opt-in console echo for troubleshooting a start-up that never reaches the UI.
 * Off unless CLF_DEBUG=1, so logs are not exposed by default, and it prints the
 * redacted text so enabling it can never surface a credential.
 */
const ECHO_TO_CONSOLE = process.env['CLF_DEBUG'] === '1';

export function log(level: LogEntry['level'], message: string): void {
  const agent = currentAgent();
  const entry: LogEntry = {
    time: Date.now(),
    sequence: ++sequence,
    level,
    message: redact(message),
    ...(agent ? { agent } : {})
  };
  entries.push(entry);
  if (entries.length > ACTIVITY_LIMIT) entries.shift();
  if (ECHO_TO_CONSOLE) process.stderr.write(`[${level}] ${entry.message}\n`);
  publish(entry);
}

function publish(entry: LogEntry): void {
  for (const listener of listeners) {
    try {
      listener(entry);
    } catch {
      // Writing a log line must never be able to break the code that wrote it. Listeners run
      // synchronously on the caller's stack, and the one that matters here reaches the
      // renderer — which can already be gone while teardown is still logging its own progress.
      // A throw from there used to propagate into the shutdown step doing the logging and kill
      // it outright; that is how a force-close timer stopped forcing anything and left the app
      // draining a half-closed socket forever. There is nowhere useful to report this: the log
      // is the reporting channel.
    }
  }
}

export const logInfo = (message: string): void => log('info', message);
export const logWarn = (message: string): void => log('warn', message);
export const logError = (message: string): void => log('error', message);

export function logDeviceAction(action: DeviceAction): void {
  const { id, action: tool, source, requested, batchSize, shell, launcher, actor, phase, exitCode, signal,
    changedFiles, elapsedMs, startedAt } = action;
  // Project only declared fields, even if some future call site passes a wider object.
  const receipt: DeviceAction = Object.freeze({ id, action: tool, source, phase,
    ...(requested ? { requested } : {}), ...(batchSize ? { batchSize } : {}),
    ...(shell ? { shell } : {}), ...(launcher ? { launcher } : {}), ...(actor ? { actor } : {}),
    ...(exitCode !== undefined ? { exitCode } : {}), ...(signal !== undefined ? { signal } : {}),
    ...(changedFiles !== undefined ? { changedFiles } : {}), ...(elapsedMs !== undefined ? { elapsedMs } : {}),
    ...(startedAt !== undefined ? { startedAt } : {})
  });
  const bad = phase === 'failed' || phase === 'unknown' || phase === 'not_started' ||
    (phase === 'exited' && (exitCode !== 0 || signal !== undefined));
  const parts = [
    `#${id} ${tool}`, source + (actor ? ' / ' + actor : ' / caller not identified'),
    shell ? (launcher === 'sandbox' ? 'sandbox launcher for ' : '') + shell : null,
    requested ? 'request: ' + requested + ' (args hidden)' : batchSize ? 'request batch: ' + batchSize : null,
    phase.replaceAll('_', ' '),
    signal === undefined ? null : 'signal ' + signal,
    exitCode === undefined ? null : 'exit ' + exitCode,
    action.startedAt !== undefined && phase !== 'running' ? 'started ' + new Date(action.startedAt).toISOString() : null,
    elapsedMs === undefined ? null : elapsedMs + 'ms',
    changedFiles ? 'file changes observed: ' + changedFiles
      : tool === 'exec_command' && phase !== 'not_started' ? 'shell file changes not tracked' : null
  ];
  const entry: LogEntry = { time: Date.now(), sequence: ++sequence, level: bad ? 'warn' : 'info',
    message: parts.filter(Boolean).join(' · '), deviceAction: receipt };
  // Preserve recent terminal rows as well as in-flight ones. At an extreme
  // cap of active tool calls, the app still bounds the Activity projection.
  deviceReceipts.delete(id);
  deviceReceipts.set(id, entry);
  if (deviceReceipts.size > ACTIVITY_LIMIT) {
    const oldestFinished = [...deviceReceipts.values()].find(row =>
      row.deviceAction?.phase !== 'running' && row.deviceAction?.phase !== 'launch_unconfirmed');
    const evict = oldestFinished?.deviceAction?.id ?? deviceReceipts.keys().next().value;
    if (evict !== undefined) deviceReceipts.delete(evict);
  }
  publish(entry);
}

export function getLog(): LogEntry[] {
  return [...entries, ...deviceReceipts.values()].sort((a, b) => a.sequence! - b.sequence!);
}

export function onLog(listener: (entry: LogEntry) => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function formatLogForClipboard(scope: 'all' | 'device' = 'all'): string {
  return (scope === 'device' ? [...deviceReceipts.values()] : getLog())
    .map((e) => `${new Date(e.time).toISOString()}  ${e.level.padEnd(5)}  ${e.message}`)
    .join('\n');
}

/** Machine-readable diagnostics export. Messages are already redacted on insertion. */
export function formatLogAsJson(scope: 'all' | 'device' = 'all'): string {
  return JSON.stringify(
    (scope === 'device' ? [...deviceReceipts.values()] : getLog()).map((e) => ({
      time: new Date(e.time).toISOString(),
      level: e.level,
      ...(scope === 'all' || !e.deviceAction ? { message: e.message } : {}),
      ...(e.deviceAction ? { deviceAction: e.deviceAction } : {})
    })),
    null,
    2
  );
}
