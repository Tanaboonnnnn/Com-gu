import {
  ACTIONS, ACTIVITY_LIMIT, LAUNCHERS, LEVELS, PHASES, SHELLS, SOURCES,
  STAGES, STATUS_KEYS, safeActor, safePreview, safeSignal, v4ReceiptSemantics, type Activity, type ReadState,
} from './model.js';

/** Internal wire metadata for ordering only; not added to legacy AppState or MCP schemas. */
export type Snapshot = Readonly<{
  generation: number; revision: number; sequence: number;
  state: ReadState; activity: readonly Activity[];
}>;
export type Update =
  | Readonly<{ kind: 'state'; generation: number; revision: number; state: ReadState }>
  | Readonly<{ kind: 'activity'; generation: number; entry: Activity }>;
export const READ_COMMAND = 'comgu_read_snapshot' as const;
export const READ_EVENT = 'comgu-read-update' as const;

type RecordData = Record<string, unknown>;
type Decoder<T> = (value: unknown) => value is T;
/** Expect ordinary JSON data; reject extra keys, inherited properties, accessors and symbols. */
function exact(value: unknown, required: readonly string[], optional: readonly string[] = []): value is RecordData {
  if (!value || typeof value !== 'object' || Array.isArray(value) ||
      ![Object.prototype, null].includes(Object.getPrototypeOf(value))) return false;
  const keys = Reflect.ownKeys(value);
  return keys.length <= required.length + optional.length &&
    required.every(k => Object.hasOwn(value, k)) &&
    keys.every(k => typeof k === 'string' && (required.includes(k) || optional.includes(k)) &&
      typeof Object.getOwnPropertyDescriptor(value, k)?.get === 'undefined' &&
      Object.hasOwn(Object.getOwnPropertyDescriptor(value, k) ?? {}, 'value') &&
      Object.getOwnPropertyDescriptor(value, k)?.enumerable === true);
}
const counter = (value: unknown): value is number =>
  typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
const positive = (value: unknown): value is number => counter(value) && value > 0;
const clock = (value: unknown) => value === null || (counter(value) && value <= 8_640_000_000_000_000);
const bool = (value: unknown): value is boolean => typeof value === 'boolean';
function oneOf<const T extends readonly string[]>(value: unknown, values: T): value is T[number] {
  return typeof value === 'string' && values.includes(value);
}
function dense<T>(value: unknown, max: number, item: Decoder<T>): value is readonly T[] {
  if (!Array.isArray(value) || Object.getPrototypeOf(value) !== Array.prototype || value.length > max ||
      Reflect.ownKeys(value).length !== value.length + 1) return false;
  for (let i = 0; i < value.length; i++) {
    const d = Object.getOwnPropertyDescriptor(value, String(i));
    if (!d?.enumerable || !Object.hasOwn(d, 'value') || !item(d.value)) return false;
  }
  return true;
}
const clocks = (value: RecordData) => clock(value.lastRequestAt) && clock(value.lastToolCallAt);
const surface: Decoder<ReadState['status']['surfaces'][number]> = (v): v is ReadState['status']['surfaces'][number] =>
  exact(v, ['id', 'state', 'optional', 'available', 'lastRequestAt', 'lastToolCallAt']) &&
  oneOf(v.id, ['core', 'desktop']) && oneOf(v.state, STAGES) &&
  bool(v.optional) && bool(v.available) && clocks(v);
const root: Decoder<ReadState['config']['roots'][number]> = (v): v is ReadState['config']['roots'][number] =>
  exact(v, ['name'], ['enabled']) && typeof v.name === 'string' && /^[a-z0-9][a-z0-9._-]{0,31}$/.test(v.name) &&
  (!Object.hasOwn(v, 'enabled') || bool(v.enabled));
export function isReadState(v: unknown): v is ReadState {
  if (!exact(v, ['status', 'config'])) return false;
  const { status: s, config: p } = v;
  return exact(s, ['state', 'handshakeAt', 'lastRequestAt', 'lastToolCallAt', 'surfaces']) &&
    typeof s.state === 'string' && Object.hasOwn(STATUS_KEYS, s.state) && clock(s.handshakeAt) && clocks(s) &&
    dense(s.surfaces, 2, surface) && new Set(s.surfaces.map(x => x.id)).size === s.surfaces.length &&
    exact(p, ['readOnly', 'roots', 'tunnel', 'ui']) && bool(p.readOnly) &&
    dense(p.roots, 128, root) && new Set(p.roots.map(x => x.name)).size === p.roots.length &&
    exact(p.tunnel, ['kind']) && oneOf(p.tunnel.kind, ['openai', 'cloudflared', 'manual']) &&
    exact(p.ui, ['theme', 'locale']) && oneOf(p.ui.theme, ['light', 'dark']) && oneOf(p.ui.locale, ['en', 'th']);
}
const ACTION_REQUIRED = ['id', 'source', 'action', 'phase'] as const;
const ACTION_OPTIONAL = ['requested', 'batchSize', 'actor', 'shell', 'launcher', 'startedAt',
  'elapsedMs', 'exitCode', 'signal', 'changedFiles'] as const;
const checks: Record<typeof ACTION_OPTIONAL[number], (v: unknown) => boolean> = {
  requested: safePreview,
  batchSize: v => positive(v) && v <= 20,
  actor: safeActor,
  shell: v => oneOf(v, SHELLS),
  launcher: v => oneOf(v, LAUNCHERS),
  startedAt: v => v !== null && clock(v),
  elapsedMs: counter,
  exitCode: v => typeof v === 'number' && Number.isSafeInteger(v),
  signal: safeSignal,
  changedFiles: positive,
};
export function isActivity(v: unknown): v is Activity {
  if (!exact(v, ['time', 'sequence', 'level', 'deviceAction'])) return false;
  const d = v.deviceAction;
  return v.time !== null && clock(v.time) && positive(v.sequence) && oneOf(v.level, LEVELS) &&
    exact(d, ACTION_REQUIRED, ACTION_OPTIONAL) && positive(d.id) &&
    oneOf(d.source, SOURCES) && oneOf(d.action, ACTIONS) && oneOf(d.phase, PHASES) &&
    ACTION_OPTIONAL.every(k => !Object.hasOwn(d, k) || checks[k](d[k])) &&
    (!Object.hasOwn(d, 'requested') || (d.action === 'exec_command' && !Object.hasOwn(d, 'batchSize'))) &&
    v4ReceiptSemantics({
      action: d.action, phase: d.phase, exitCode: d.exitCode, signal: d.signal,
      changedFiles: d.changedFiles, batchSize: d.batchSize, requested: d.requested,
      shell: d.shell, launcher: d.launcher,
    });
}

export function decodeSnapshot(v: unknown): Snapshot | undefined {
  if (!exact(v, ['generation', 'revision', 'sequence', 'state', 'activity']) ||
      !positive(v.generation) || !counter(v.revision) || !counter(v.sequence) ||
      !isReadState(v.state) || !dense(v.activity, ACTIVITY_LIMIT, isActivity)) return;
  const sequence = v.sequence;
  if (new Set(v.activity.map(x => x.deviceAction.id)).size !== v.activity.length ||
      new Set(v.activity.map(x => x.sequence)).size !== v.activity.length ||
      v.activity.some(x => x.sequence > sequence)) return;
  return freezeCopy({ generation: v.generation, revision: v.revision,
    sequence, state: v.state, activity: v.activity });
}
export function decodeEvent(event: unknown): Update | undefined {
  if (!exact(event, ['event', 'id', 'payload']) || event.event !== READ_EVENT || !counter(event.id)) return;
  const v = event.payload;
  if (exact(v, ['kind', 'generation', 'revision', 'state']) && v.kind === 'state' &&
      positive(v.generation) && counter(v.revision) && isReadState(v.state)) {
    return freezeCopy({ kind: 'state', generation: v.generation, revision: v.revision, state: v.state });
  }
  if (exact(v, ['kind', 'generation', 'entry']) && v.kind === 'activity' &&
      positive(v.generation) && isActivity(v.entry)) {
    return freezeCopy({ kind: 'activity', generation: v.generation, entry: v.entry });
  }
}
/** All callers validate bounded JSON-only inputs before reaching this clone. */
function freezeCopy<T>(valid: T): T {
  function deepFreeze(input: unknown) {
    if (input && typeof input === 'object') {
      for (const child of Object.values(input)) deepFreeze(child);
      Object.freeze(input);
    }
  }
  const copy: T = JSON.parse(JSON.stringify(valid));
  deepFreeze(copy);
  return copy;
}
