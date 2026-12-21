/** Narrow projections of v4 AppState/ConnectionStatus/SurfaceStatus and LogEntry/DeviceAction.
 * No URLs, raw messages, file paths, tokens, config writes, or per-permission controls. */
export const STATUS_KEYS = {
  disconnected: 'status.notConnected',
  'starting-server': 'status.starting',
  'connecting-tunnel': 'status.connecting',
  connected: 'status.connected',
  offline: 'status.offline',
  'auth-failed': 'status.authFailed',
  'tunnel-unavailable': 'status.tunnelUnavailable',
} as const;
export type ConnectionState = keyof typeof STATUS_KEYS;
export const STAGES = ['off', 'starting', 'live', 'error'] as const;
export const SOURCES = ['core', 'desktop', 'gemini'] as const;
export const ACTIONS = [
  'exec_command', 'write_stdin', 'apply_patch', 'files_patch_v1', 'read', 'find',
  'view_image', 'observe', 'computer',
] as const;
export const PHASES = ['launch_unconfirmed', 'running', 'exited', 'completed', 'not_started', 'failed', 'unknown'] as const;
export const LEVELS = ['info', 'warn', 'error'] as const;
export const SHELLS = ['powershell', 'cmd', 'bash', 'sh', 'zsh'] as const;
export const LAUNCHERS = ['shell', 'sandbox'] as const;
export const SIGNALS = ['SIGINT', 'SIGTERM', 'SIGKILL', 'SIGHUP', 'SIGQUIT', 'SIGABRT', 'SIGSEGV', 'SIGPIPE'] as const;

export const safeActor = (v: unknown): v is string =>
  typeof v === 'string' && /^(?:prime|worker-[1-8])$/.test(v);
export const safeSignal = (v: unknown): v is typeof SIGNALS[number] | number =>
  (typeof v === 'string' && (SIGNALS as readonly string[]).includes(v)) ||
  (typeof v === 'number' && Number.isSafeInteger(v) && v > 0 && v <= 128);

type Clocks = Readonly<{ lastRequestAt: number | null; lastToolCallAt: number | null }>;
export type ReadState = Readonly<{
  status: Clocks & Readonly<{
    state: ConnectionState;
    handshakeAt: number | null;
    surfaces: readonly (Clocks & Readonly<{
      id: 'core' | 'desktop'; state: typeof STAGES[number]; optional: boolean; available: boolean;
    }>)[];
  }>;
  config: Readonly<{
    readOnly: boolean;
    roots: readonly Readonly<{ name: string; enabled?: boolean }>[];
    tunnel: Readonly<{ kind: 'openai' | 'cloudflared' | 'manual' }>;
    ui: Readonly<{ theme: 'light' | 'dark'; locale: 'en' | 'th' }>;
  }>;
}>;
export type Device = Readonly<{
  id: number; source: typeof SOURCES[number]; action: typeof ACTIONS[number]; phase: typeof PHASES[number];
  requested?: string; batchSize?: number; actor?: string; shell?: typeof SHELLS[number];
  launcher?: typeof LAUNCHERS[number]; startedAt?: number; elapsedMs?: number;
  exitCode?: number; signal?: typeof SIGNALS[number] | number; changedFiles?: number;
}>;
export type Activity = Readonly<{
  time: number; sequence: number; level: typeof LEVELS[number]; deviceAction: Device;
}>;
type Evidence = Readonly<{
  action: Device['action']; phase: Device['phase'];
  exitCode?: unknown; signal?: unknown; changedFiles?: unknown; batchSize?: unknown;
  requested?: unknown; shell?: unknown; launcher?: unknown;
}>;
const positive = (v: unknown): v is number =>
  typeof v === 'number' && Number.isSafeInteger(v) && v > 0;
export function v4ReceiptSemantics(d: Evidence): boolean {
  if (d.phase === 'exited') {
    // Only exec_command receives native process observations in v4.
    if (d.action !== 'exec_command' || (d.exitCode === undefined && d.signal === undefined) ||
        (d.exitCode !== undefined && !Number.isSafeInteger(d.exitCode)) ||
        (d.signal !== undefined && !safeSignal(d.signal))) return false;
  } else if (d.exitCode !== undefined || d.signal !== undefined) {
    return false;
  }
  if (d.batchSize !== undefined &&
      (d.action !== 'exec_command' || !positive(d.batchSize) || d.batchSize > 20 ||
       d.requested !== undefined || d.phase === 'completed' || d.phase === 'failed')) return false;

  if (d.changedFiles !== undefined) {
    // Counts describe observed patch writes, not a terminal command's output.
    // A single exec_command can take the no-shell, intercepted apply_patch path.
    if (!positive(d.changedFiles) || (d.phase !== 'completed' && d.phase !== 'failed') ||
        d.shell !== undefined || d.launcher !== undefined) return false;
    if (d.action === 'files_patch_v1') return d.changedFiles === 1;
    if (d.action === 'apply_patch') return true;
    return d.action === 'exec_command' && d.batchSize === undefined && d.requested === undefined;
  }
  return true;
}
export const ACTIVITY_LIMIT = 500;
export function homeStatus(state: ConnectionState) {
  return {
    labelKey: STATUS_KEYS[state],
    running: state === 'connected' || state === 'offline' ||
      state === 'starting-server' || state === 'connecting-tunnel',
    connected: state === 'connected',
  } as const;
}
export function enabledFolders(state: ReadState) {
  return state.config.roots.filter(root => root.enabled !== false).map(root => root.name);
}
export function activeReceipt(entry: Activity) {
  return entry.deviceAction.phase === 'running' || entry.deviceAction.phase === 'launch_unconfirmed';
}

// From the finite app-owned vocabulary in v4 src/main/device-activity.ts.
// Never recognize free-form argv, raw text, input documents, or filesystem/service paths.
const PREVIEWS = new Set([
  'git', 'git status', 'git diff', 'git log', 'git show', 'git add', 'git commit', 'git switch',
  'git checkout', 'git fetch', 'git pull', 'git push', 'npm', 'npm test', 'npm run', 'npm ci',
  'npm install', 'npm uninstall', 'pnpm', 'pnpm test', 'pnpm run', 'pnpm install',
  'python', 'python3', 'node', 'rg', 'ls', 'cat', 'dotnet', 'dotnet test', 'dotnet build',
  'dotnet run', 'cargo', 'cargo test', 'cargo build', 'cargo check', 'docker', 'docker build',
  'docker run', 'docker compose', 'docker ps', 'Get-ChildItem', 'Get-Content', 'Set-Content',
  'Copy-Item', 'Move-Item', 'Remove-Item',
]);
export const safePreview = (s: unknown): s is string => typeof s === 'string' && PREVIEWS.has(s);

type V4ActivityInput = {
  time: number; sequence?: number; level: Activity['level'];
  deviceAction?: Omit<Device, 'signal'> & Readonly<{ signal?: string | number }>;
};
/** Trusted producer projection draft; do not put full AppState/LogEntry on the Tauri wire. */
export function projectLegacyState(legacy: ReadState): ReadState {
  const { status, config } = legacy;
  return {
    status: {
      state: status.state, handshakeAt: status.handshakeAt, lastRequestAt: status.lastRequestAt,
      lastToolCallAt: status.lastToolCallAt,
      surfaces: status.surfaces.map(s => ({
        id: s.id, available: s.available, optional: s.optional, state: s.state,
        lastRequestAt: s.lastRequestAt, lastToolCallAt: s.lastToolCallAt,
      })),
    },
    config: {
      readOnly: config.readOnly, tunnel: { kind: config.tunnel.kind },
      ui: { theme: config.ui.theme, locale: config.ui.locale },
      roots: config.roots.map(r => ({
        name: r.name, ...(r.enabled === undefined ? {} : { enabled: r.enabled }),
      })),
    },
  };
}
export function projectLegacyActivity(entry: V4ActivityInput): Activity | undefined {
  const d = entry.deviceAction;
  if (entry.sequence === undefined || !d) return; // no raw logs and no fabricated order.
  const { id, source, action, phase, requested, batchSize, actor, shell, launcher, startedAt,
    elapsedMs, exitCode, signal, changedFiles } = d;
  const projected: Activity = {
    time: entry.time, sequence: entry.sequence, level: entry.level,
    deviceAction: {
      id, source, action, phase,
      ...(action === 'exec_command' && safePreview(requested) && batchSize === undefined ? { requested } : {}),
      ...(batchSize === undefined ? {} : { batchSize }),
      ...(safeActor(actor) ? { actor } : {}),
      ...(shell === undefined ? {} : { shell }),
      ...(launcher === undefined ? {} : { launcher }),
      ...(startedAt === undefined ? {} : { startedAt }),
      ...(elapsedMs === undefined ? {} : { elapsedMs }),
      ...(exitCode === undefined ? {} : { exitCode }),
      ...(safeSignal(signal) ? { signal } : {}),
      ...(changedFiles === undefined ? {} : { changedFiles }),
    },
  };
  return v4ReceiptSemantics(projected.deviceAction) ? projected : undefined;
}
