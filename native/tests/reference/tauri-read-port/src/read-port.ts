import { ACTIVITY_LIMIT, activeReceipt, type Activity, type ReadState } from './model.js';
import { READ_COMMAND, READ_EVENT, decodeEvent, decodeSnapshot, type Snapshot, type Update } from './wire.js';

type Stop = () => void;
type Visible = Readonly<{ state: ReadState; activity: readonly Activity[] }>;
type Outcome = 'ready' | 'stale' | 'unavailable';
/** Only trusted composition code injects these fixed-name Tauri runner bindings. */
export type TauriReadBindings = Readonly<{
  invoke: (command: typeof READ_COMMAND) => Promise<unknown>;
  listen: (event: typeof READ_EVENT, handle: (value: unknown) => void) => Promise<Stop>;
}>;
type Session = {
  stop?: Stop;
  initial: Update[];
  maxGeneration: number;
  overflow: boolean;
  snapshot?: Omit<Snapshot, 'activity'>;
  activityFloor: number;
  rows: Map<number, Activity>;
};

/** Caller gets only named lifecycle actions, not a generic invoke/event bus. */
export function createReadPort(bindings: TauriReadBindings, publish: (view: Visible | null) => void) {
  let active: Session | undefined;
  let maxGenerationSeen = 0;
  let lastVisibleRevision = -1;
  let lastVisibleSequence = -1;

  function seeGeneration(generation: number) {
    if (generation > maxGenerationSeen) {
      maxGenerationSeen = generation;
      lastVisibleRevision = -1;
      lastVisibleSequence = -1;
    }
  }
  function detach(stop?: Stop) {
    // Revoke local ownership first; an unlisten failure cannot authorize this handler again.
    try { stop?.(); } catch { /* adapter is already detached locally */ }
  }
  function retire(previous: Session | undefined) {
    if (!previous) return;
    detach(previous.stop);
    previous.initial = [];
    previous.rows.clear();
    delete previous.snapshot;
  }

  function close() {
    const previous = active;
    active = undefined; // invalidate in-flight callbacks before detach.
    retire(previous);
    if (previous && !active) publish(null);
  }
  function visible(session: Session) {
    const snapshot = session.snapshot;
    if (!snapshot || snapshot.revision < lastVisibleRevision || snapshot.sequence < lastVisibleSequence) return false;
    lastVisibleRevision = snapshot.revision;
    lastVisibleSequence = snapshot.sequence;
    publish(Object.freeze({
      state: snapshot.state,
      activity: Object.freeze([...session.rows.values()].sort((a, b) => a.sequence - b.sequence)),
    }));
    return true;
  }
  function apply(session: Session, update: Update) {
    const snapshot = session.snapshot;
    if (snapshot === undefined || update.generation !== snapshot.generation) return false;
    if (update.kind === 'state') {
      if (update.revision <= snapshot.revision) return false;
      session.snapshot = { ...snapshot, state: update.state, revision: update.revision };
      return true;
    }
    const entry = update.entry;
    const previous = session.rows.get(entry.deviceAction.id);
    if (entry.sequence <= session.activityFloor || (previous && entry.sequence <= previous.sequence) ||
        [...session.rows.values()].some(row => row.sequence === entry.sequence)) return false;
    session.rows.delete(entry.deviceAction.id);
    session.rows.set(entry.deviceAction.id, entry);
    if (session.rows.size > ACTIVITY_LIMIT) {
      const order = [...session.rows.values()].sort((a, b) => a.sequence - b.sequence);
      const evict = order.find(a => !activeReceipt(a)) ?? order[0];
      if (evict) {
        session.rows.delete(evict.deviceAction.id);
        session.activityFloor = Math.max(session.activityFloor, evict.sequence);
      }
    }
    session.snapshot = { ...snapshot, sequence: Math.max(snapshot.sequence, entry.sequence) };
    return true;
  }
  async function open(): Promise<Outcome> {
    const previous = active;
    const session: Session = { initial: [], maxGeneration: 0, overflow: false, activityFloor: 0, rows: new Map() };
    active = session;
    retire(previous);
    if (previous && active === session) publish(null);
    if (active !== session) return 'stale';
    try {
      // Subscribe first. Buffer bounded early events while the one-shot snapshot is outstanding.
      const stop = await bindings.listen(READ_EVENT, wire => {
        if (active !== session) return;
        const update = decodeEvent(wire);
        if (!update || update.generation < maxGenerationSeen) return;
        seeGeneration(update.generation);
        if (session.snapshot) {
          if (update.generation > session.snapshot.generation) {
            // Never retain an old view after producer replacement. A caller may
            // explicitly reopen; no retry/poll starts from an unsolicited event.
            close();
            return;
          }
          if (apply(session, update)) visible(session);
        } else {
          if (update.generation > session.maxGeneration) {
            session.initial = [];
            session.maxGeneration = update.generation;
            session.overflow = false;
          }
          if (session.initial.length >= ACTIVITY_LIMIT) session.overflow = true;
          else session.initial.push(update);
        }
      });
      if (active !== session) {
        detach(stop);
        return 'stale';
      }
      session.stop = stop;
      const startup = await bindings.invoke(READ_COMMAND);
      if (active !== session) return 'stale';
      const snapshot = decodeSnapshot(startup);
      // Verify the same-owner base before replay: a higher buffered sequence for
      // receipt B cannot repair an old base that resurrects exited receipt A.
      if (!snapshot || session.overflow || snapshot.generation < maxGenerationSeen ||
          (snapshot.generation === maxGenerationSeen &&
           (snapshot.revision < lastVisibleRevision || snapshot.sequence < lastVisibleSequence))) {
        close();
        return 'unavailable';
      }
      seeGeneration(snapshot.generation);
      const { activity, ...cursor } = snapshot;
      session.snapshot = cursor;
      session.activityFloor = snapshot.sequence;
      session.rows = new Map([...activity].sort((a, b) => a.sequence - b.sequence)
        .map(entry => [entry.deviceAction.id, entry]));
      // State revision and activity sequence are independent existing observations.
      for (const event of session.initial.filter(e => e.kind === 'state')) apply(session, event);
      const earlyActivity = session.initial.filter(e => e.kind === 'activity');
      earlyActivity.sort((a, b) => a.entry.sequence - b.entry.sequence);
      for (const event of earlyActivity) apply(session, event);
      session.initial = [];
      if (!visible(session)) {
        close();
        return 'unavailable';
      }
      return active === session ? 'ready' : 'stale';
    } catch {
      if (active !== session) return 'stale';
      close();
      return 'unavailable';
    }
  }
  return Object.freeze({ open, close });
}
