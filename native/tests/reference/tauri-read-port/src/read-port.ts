import { ACTIVITY_LIMIT, activeReceipt, type Activity, type ReadState } from './model.js';
import { READ_COMMAND, READ_EVENT, decodeEvent, decodeSnapshot, type Snapshot, type Update } from './wire.js';

type Stop = () => void | Promise<void>;
type Visible = Readonly<{ state: ReadState; activity: readonly Activity[] }>;
type Outcome = 'ready' | 'stale' | 'unavailable';
type RetiredOutcome = Exclude<Outcome, 'ready'>;
const MAX_RESERVATIONS = 2;
/** Only trusted composition code injects these fixed-name Tauri runner bindings. */
export type TauriReadBindings = Readonly<{
  invoke: (command: typeof READ_COMMAND) => Promise<unknown>;
  listen: (event: typeof READ_EVENT, handle: (value: unknown) => void) => Promise<Stop>;
}>;
type Session = {
  stop?: Stop;
  resolveOpen?: (outcome: Outcome) => void;
  retired: boolean;
  bootstrapping: boolean;
  listenerUnconfirmed: boolean;
  reserved: boolean;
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
  let reservations = 0;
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
  function releaseIfSettled(session: Session) {
    if (!session.reserved || !session.retired || session.bootstrapping || session.listenerUnconfirmed) return;
    session.reserved = false;
    reservations--;
  }
  function settleOpen(session: Session, outcome: Outcome) {
    const resolve = session.resolveOpen;
    delete session.resolveOpen;
    resolve?.(outcome);
  }
  function detach(session: Session) {
    const stop = session.stop;
    delete session.stop; // no replay, including under synchronous reentry.
    if (!stop) return;
    const confirmed = () => {
      session.listenerUnconfirmed = false;
      releaseIfSettled(session);
    };
    try {
      const completion = stop();
      if (completion === undefined) confirmed();
      else void completion.then(confirmed, () => { /* native cleanup unknown */ });
    } catch { /* native cleanup unknown */ }
  }
  function retire(session: Session | undefined, outcome: RetiredOutcome = 'stale') {
    if (!session || session.retired) return;
    session.retired = true;
    settleOpen(session, outcome);
    session.initial = [];
    session.rows.clear();
    delete session.snapshot;
    detach(session);
    releaseIfSettled(session);
  }

  function clear(outcome: RetiredOutcome) {
    const previous = active;
    active = undefined; // invalidate in-flight callbacks before detach.
    retire(previous, outcome);
    if (previous && !active) publish(null);
  }
  function close() {
    clear('stale');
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
  function open(): Promise<Outcome> {
    // Bound both unfinished native calls and listeners not confirmed removed.
    // Refusal at the cap must not revoke a current view or subscribe again.
    if (reservations >= MAX_RESERVATIONS) return Promise.resolve('unavailable');
    const previous = active;
    const session: Session = {
      retired: false, bootstrapping: true, listenerUnconfirmed: false, reserved: true,
      initial: [], maxGeneration: 0, overflow: false, activityFloor: 0, rows: new Map(),
    };
    const outcome = new Promise<Outcome>(resolve => { session.resolveOpen = resolve; });
    reservations++;
    active = session;
    void bootstrap(session, previous).then(
      result => settleOpen(session, result),
      () => settleOpen(session, 'unavailable'),
    );
    return outcome;
  }

  async function bootstrap(session: Session, previous: Session | undefined): Promise<Outcome> {
    try {
      retire(previous);
      if (previous && active === session) publish(null);
      if (active !== session) return 'stale';
      // Subscribe first. A rejected registration does not prove no native handler exists.
      session.listenerUnconfirmed = true;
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
      session.stop = stop;
      if (active !== session) {
        detach(session);
        return 'stale';
      }
      const startup = await bindings.invoke(READ_COMMAND);
      if (active !== session) return 'stale';
      const snapshot = decodeSnapshot(startup);
      // Verify the same-owner base before replay: a higher buffered sequence for
      // receipt B cannot repair an old base that resurrects exited receipt A.
      if (!snapshot || session.overflow || snapshot.generation < maxGenerationSeen ||
          (snapshot.generation === maxGenerationSeen &&
           (snapshot.revision < lastVisibleRevision || snapshot.sequence < lastVisibleSequence))) {
        clear('unavailable');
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
        clear('unavailable');
        return 'unavailable';
      }
      return active === session ? 'ready' : 'stale';
    } catch {
      if (active !== session) return 'stale';
      clear('unavailable');
      return 'unavailable';
    } finally {
      session.bootstrapping = false;
      releaseIfSettled(session);
    }
  }
  return Object.freeze({ open, close });
}
