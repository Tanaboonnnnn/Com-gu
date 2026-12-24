import assert from 'node:assert/strict';
import { test } from 'node:test';
import { activeReceipt, enabledFolders, homeStatus, projectLegacyActivity, projectLegacyState } from '../dist/model.js';
import { READ_COMMAND, READ_EVENT, decodeEvent, decodeSnapshot } from '../dist/wire.js';
import { createReadPort } from '../dist/read-port.js';

const d = (state = 'disconnected') => ({
  status: { state, handshakeAt: null, lastRequestAt: null, lastToolCallAt: null, surfaces: [] },
  config: { readOnly: true, roots: [{ name: 'fixture' }, { name: 'disabled', enabled: false }],
    tunnel: { kind: 'openai' }, ui: { theme: 'dark', locale: 'th' } },
});
const log = (sequence, phase, id = 1) => ({
  time: sequence, sequence, level: 'info',
  deviceAction: { id, phase, source: 'core', action: 'exec_command', requested: 'git status',
    ...(phase === 'exited' ? { exitCode: 0 } : {}) },
});
const snapshot = ({ generation = 1, revision = 1, sequence = 0, state = d(), activity = [] } = {}) =>
  ({ generation, revision, sequence, state, activity });
const packet = payload => ({ event: READ_EVENT, id: 3, payload });
const statePush = (generation, revision, state) => packet({ kind: 'state', generation, revision, state });
const receipt = (generation, entry) => packet({ kind: 'activity', generation, entry });
const deferred = () => {
  let resolve, reject;
  const promise = new Promise((ok, error) => { resolve = ok; reject = error; });
  return { resolve, reject, promise };
};
const turn = () => new Promise(resolve => setImmediate(resolve));
function fixture(next = () => snapshot()) {
  const calls = [], incoming = [], views = [], stopped = [];
  let replies = 0;
  const port = createReadPort({
    async listen(name, handle) {
      calls.push(['listen', name]);
      incoming.push(handle);
      const index = incoming.length - 1;
      return () => { stopped.push(index); };
    },
    async invoke(...args) { calls.push(['invoke', ...args]); return next(replies++); },
  }, v => views.push(v));
  return { calls, incoming, views, stopped, port };
}

test('documented connection states and setup root labels preserve display semantics', () => {
  assert.deepEqual(homeStatus('disconnected'), { labelKey: 'status.notConnected', connected: false, running: false });
  assert.equal(homeStatus('offline').running, true);
  assert.equal(homeStatus('offline').connected, false);
  assert.equal(homeStatus('auth-failed').running, false);
  assert.deepEqual(enabledFolders(d()), ['fixture']);
});

test('trusted v4 projection drops private paths, URLs, raw log text and arbitrary command strings', () => {
  const wider = d();
  wider.status.localUrl = 'http://fixture.invalid/token';
  wider.config.roots[0].path = '/synthetic/private';
  wider.config.ui.privacyScreenshots = true;
  wider.hasApiKey = true;
  assert.deepEqual(projectLegacyState(wider), d());
  const original = log(1, 'running');
  assert.deepEqual(projectLegacyActivity({ ...original, message: 'synthetic private', agent: 'untrusted' }), original);
  const changed = projectLegacyActivity({ ...original, message: 'raw', deviceAction: {
    ...original.deviceAction, requested: 'git status /fixture/private', argv: ['secret'], signal: 'invalid', actor: 'path/private',
  } });
  assert.equal(changed.deviceAction.requested, undefined);
  assert.equal(changed.deviceAction.argv, undefined);
  assert.equal(changed.deviceAction.signal, undefined);
  assert.equal(changed.deviceAction.actor, undefined);
  assert.equal(projectLegacyActivity({ time: 1, level: 'info', sequence: 1, message: 'raw diagnostics' }), undefined);
});

test('only exact JSON event, nested types, and finite previews are accepted', () => {
  const good = statePush(1, 2, d());
  assert.equal(decodeEvent(good).kind, 'state');
  assert.equal(decodeEvent({ ...good, event: 'unrelated' }), undefined);
  assert.equal(decodeEvent({ ...good, extra: true }), undefined);
  assert.equal(decodeEvent(packet({ ...good.payload, generation: -1 })), undefined);
  assert.equal(decodeEvent(packet({ ...good.payload, revision: null })), undefined);
  assert.equal(decodeEvent(statePush(1, 2, { ...d(), hostPath: '/synthetic/path' })), undefined);
  assert.equal(decodeEvent(statePush(1, 2, d('future-unknown'))), undefined);
  let getterInvoked = false;
  const unsafe = { ...d(), get status() { getterInvoked = true; return d().status; } };
  assert.equal(decodeEvent(statePush(1, 2, unsafe)), undefined);
  assert.equal(getterInvoked, false);
  const a = log(2, 'running');
  assert.equal(decodeEvent(receipt(1, a)).entry.deviceAction.requested, 'git status');
  assert.equal(decodeEvent(receipt(1, { ...a, message: 'raw' })), undefined);
  assert.equal(decodeEvent(receipt(1, { ...a, deviceAction: { ...a.deviceAction, requested: 'git status /hidden' } })), undefined);
  assert.equal(decodeSnapshot(snapshot({ sequence: 1, activity: [a] })), undefined);
  const sparse = d();
  sparse.config.roots.length = 3;
  assert.equal(decodeSnapshot(snapshot({ state: sparse })), undefined);
});

test('no initial work before open, then one fixed subscription and one argument-free snapshot; latest events win', async () => {
  const pending = deferred();
  const f = fixture(() => pending.promise);
  assert.deepEqual(f.calls, []);
  const opened = f.port.open();
  await Promise.resolve();
  f.incoming[0](statePush(1, 4, d('connected')));
  f.incoming[0](statePush(1, 3, d('offline')));
  f.incoming[0](receipt(1, log(3, 'exited')));
  f.incoming[0](receipt(1, log(2, 'running')));
  pending.resolve(snapshot({ activity: [log(1, 'launch_unconfirmed')], sequence: 1 }));
  assert.equal(await opened, 'ready');
  assert.deepEqual(f.calls, [['listen', READ_EVENT], ['invoke', READ_COMMAND]]);
  assert.equal(f.views.at(-1).state.status.state, 'connected');
  assert.equal(f.views.at(-1).activity[0].deviceAction.phase, 'exited');
  assert.equal(activeReceipt(f.views.at(-1).activity[0]), false);
  const count = f.views.length;
  f.incoming[0](receipt(1, log(2, 'running')));
  f.incoming[0](statePush(1, 4, d('offline')));
  assert.equal(f.views.length, count);
  f.incoming[0](receipt(1, log(5, 'running', 3)));
  f.incoming[0](receipt(1, log(4, 'completed', 2)));
  assert.equal(f.views.at(-1).activity.length, 3);
  assert.deepEqual(f.views.at(-1).activity.map(x => x.sequence), [3, 4, 5]);
  assert.ok(Object.isFrozen(f.views.at(-1).state.status));
  assert.ok(Object.isFrozen(f.views.at(-1).activity[0].deviceAction));
  assert.deepEqual(f.calls, [['listen', READ_EVENT], ['invoke', READ_COMMAND]]);
  f.port.close();
  assert.deepEqual(f.stopped, [0]);
  assert.equal(f.views.at(-1), null);
});

test('stale client callbacks/responses ignored across reopen; newer producer invalidates without polling', async () => {
  const old = deferred();
  const f = fixture(i => i === 0 ? old.promise : snapshot({ generation: i === 3 ? 8 : 7, revision: i === 1 ? 3 : 0 }));
  const abandoned = f.port.open();
  await Promise.resolve();
  assert.equal(await f.port.open(), 'ready');
  f.incoming[0](statePush(8, 99, d('connected')));
  old.resolve(snapshot({ generation: 6, revision: 100, state: d('connected') }));
  assert.equal(await abandoned, 'stale');
  assert.equal(f.views.at(-1).state.status.state, 'disconnected');
  f.incoming[1](statePush(6, 100, d('connected')));
  assert.equal(f.views.at(-1).state.status.state, 'disconnected');
  f.incoming[1](receipt(8, log(1, 'running')));
  assert.equal(f.views.at(-1), null);
  assert.equal(f.calls.filter(x => x[0] === 'invoke').length, 2);
  assert.equal(await f.port.open(), 'unavailable'); // stale producer snapshot cannot revive old view
  assert.equal(await f.port.open(), 'ready'); // new producer generation may reset counters
  assert.deepEqual(f.stopped, [0, 1, 2]);
});

test('reopening same producer with an older status cannot roll back latest visible observation', async () => {
  const f = fixture(i => snapshot({ revision: i === 0 ? 1 : 2 }));
  assert.equal(await f.port.open(), 'ready');
  f.incoming[0](statePush(1, 3, d('connected')));
  assert.equal(f.views.at(-1).state.status.state, 'connected');
  assert.equal(await f.port.open(), 'unavailable');
  assert.equal(f.views.at(-1), null);
  assert.deepEqual(f.stopped, [0, 1]);
});

test('unrelated buffered receipt cannot hide a repeated producer snapshot that resurrects an exited receipt', async () => {
  const stale = deferred();
  const f = fixture(i => i === 0 ? snapshot({ sequence: 10, activity: [log(10, 'exited', 1)] }) : stale.promise);
  assert.equal(await f.port.open(), 'ready');
  assert.equal(f.views.at(-1).activity[0].deviceAction.phase, 'exited');
  const reopening = f.port.open();
  await Promise.resolve();
  f.incoming[1](receipt(1, log(11, 'running', 2)));
  stale.resolve(snapshot({ sequence: 5, activity: [log(5, 'running', 1)] }));
  assert.equal(await reopening, 'unavailable');
  assert.equal(f.views.at(-1), null);
  assert.equal(f.views.filter(Boolean).length, 1);
});

test('a buffered higher state revision cannot hide a stale base revision', async () => {
  const stale = deferred();
  const f = fixture(i => i === 0 ? snapshot({ revision: 10, state: d('connected') }) : stale.promise);
  assert.equal(await f.port.open(), 'ready');
  const reopening = f.port.open();
  await Promise.resolve();
  f.incoming[1](statePush(1, 12, d('connected')));
  stale.resolve(snapshot({ revision: 5, state: d('connecting-tunnel') }));
  assert.equal(await reopening, 'unavailable');
  assert.equal(f.views.at(-1), null);
  assert.equal(f.views.filter(Boolean).length, 1);
});

test('v4 device exit evidence, batch counts and changed-file observations have action/phase semantics', () => {
  const device = (action, phase, extra = {}) => ({
    ...log(1, phase), deviceAction: { id: 1, action, source: 'core', phase, ...extra },
  });
  const accepted = [
    device('exec_command', 'exited', { exitCode: 0 }),
    device('exec_command', 'exited', { signal: 'SIGKILL' }),
    device('exec_command', 'exited', { signal: 9, batchSize: 3 }),
    device('exec_command', 'not_started', { batchSize: 20 }),
    device('apply_patch', 'completed', { changedFiles: 2 }),
    device('apply_patch', 'failed', { changedFiles: 2 }),
    device('files_patch_v1', 'completed', { changedFiles: 1 }),
    // v4 intercepts a single apply_patch submitted via exec_command before launching a shell.
    device('exec_command', 'completed', { changedFiles: 3 }),
    device('exec_command', 'failed', { changedFiles: 3 }),
  ];
  for (const a of accepted) {
    assert.ok(decodeEvent(receipt(1, a)), JSON.stringify(a));
    assert.ok(projectLegacyActivity(a), JSON.stringify(a));
  }
  const rejected = [
    device('exec_command', 'exited'),
    device('exec_command', 'exited', { exitCode: 1.5 }),
    device('exec_command', 'exited', { signal: 'not-a-signal' }),
    device('exec_command', 'unknown', { exitCode: 0 }),
    device('exec_command', 'running', { signal: 'SIGKILL' }),
    device('apply_patch', 'exited', { exitCode: 0 }),
    device('find', 'completed', { batchSize: 3 }),
    device('exec_command', 'failed', { batchSize: 3 }),
    device('exec_command', 'completed', { batchSize: 3 }),
    device('exec_command', 'running', { batchSize: 3, requested: 'git status' }),
    device('read', 'completed', { changedFiles: 1 }),
    device('apply_patch', 'running', { changedFiles: 1 }),
    device('apply_patch', 'not_started', { changedFiles: 1 }),
    device('files_patch_v1', 'completed', { changedFiles: 2 }),
    device('exec_command', 'exited', { exitCode: 0, changedFiles: 1 }),
    device('exec_command', 'completed', { changedFiles: 1, launcher: 'sandbox' }),
  ];
  for (const a of rejected) assert.equal(decodeEvent(receipt(1, a)), undefined, JSON.stringify(a));
  assert.equal(projectLegacyActivity(device('exec_command', 'exited')), undefined);
  assert.equal(projectLegacyActivity(device('read', 'completed', { changedFiles: 1 })), undefined);
});

test('early event overflow is an explicit unavailable bootstrap, not retry or partial history', async () => {
  const pending = deferred();
  const f = fixture(() => pending.promise);
  const opened = f.port.open();
  await Promise.resolve();
  for (let i = 1; i <= 501; i++) f.incoming[0](receipt(1, log(i, 'completed', i)));
  pending.resolve(snapshot());
  assert.equal(await opened, 'unavailable');
  assert.equal(f.views.at(-1), null);
  assert.equal(f.calls.length, 2);
  assert.deepEqual(f.stopped, [0]);
});

test('close settles the logical open before listen resolves, then unlistens once without a snapshot', async () => {
  const pending = deferred();
  const outcomes = [], views = [];
  let called = 0, closed = 0;
  const port = createReadPort({ listen: () => pending.promise, invoke: async () => { called++; } }, v => views.push(v));
  void port.open().then(outcome => outcomes.push(outcome));
  port.close();
  await turn();
  assert.deepEqual(outcomes, ['stale']);
  assert.deepEqual([called, closed], [0, 0]);
  pending.resolve(() => { closed++; });
  await turn();
  port.close();
  assert.deepEqual([called, closed], [0, 1]);
  assert.deepEqual(views, [null]);
});

test('a stale snapshot holds its raw reservation until settlement while at most two boots overlap', async () => {
  const old = deferred(), current = deferred(), outcomes = [];
  const f = fixture(i => i === 0 ? old.promise : i === 1 ? current.promise : snapshot({ revision: 3 }));
  void f.port.open().then(outcome => outcomes.push(outcome));
  await turn();
  const second = f.port.open();
  await turn();
  assert.deepEqual(outcomes, ['stale']);
  for (let i = 0; i < 4; i++) assert.equal(await f.port.open(), 'unavailable');
  assert.deepEqual(f.calls, [
    ['listen', READ_EVENT], ['invoke', READ_COMMAND],
    ['listen', READ_EVENT], ['invoke', READ_COMMAND],
  ]);
  current.resolve(snapshot({ revision: 2, state: d('connected') }));
  assert.equal(await second, 'ready');
  const visible = f.views.at(-1);
  assert.equal(await f.port.open(), 'unavailable');
  assert.equal(f.views.at(-1), visible);

  old.resolve(snapshot({ generation: 20, state: d('auth-failed') }));
  await turn();
  assert.equal(f.views.at(-1), visible);
  assert.equal(await f.port.open(), 'ready');
  assert.deepEqual(f.stopped, [0, 1]);
  f.port.close();
  assert.deepEqual(f.stopped, [0, 1, 2]);
});

test('asynchronous unlisten retains a credit, refuses reentrant reopen, then releases once', async () => {
  const removed = deferred(), handlers = [], stops = [], views = [];
  let reentered;
  const port = createReadPort({
    async listen(_name, handle) {
      const id = handlers.push(handle) - 1;
      return () => {
        stops.push(id);
        if (id === 0) {
          reentered = port.open();
          return removed.promise;
        }
      };
    },
    async invoke() { return snapshot({ revision: handlers.length }); },
  }, v => views.push(v));

  assert.equal(await port.open(), 'ready');
  assert.equal(await port.open(), 'ready');
  assert.equal(await reentered, 'unavailable');
  const visible = views.at(-1);
  handlers[0](statePush(100, 99, d('auth-failed')));
  assert.equal(await port.open(), 'unavailable');
  assert.equal(views.at(-1), visible);
  assert.deepEqual(stops, [0]);
  assert.equal(handlers.length, 2);

  removed.resolve();
  await turn();
  assert.equal(await port.open(), 'ready');
  port.close();
  assert.deepEqual(stops, [0, 1, 2]);
});

test('unknown unlisten retains capacity and is not retried or allowed to revoke the current view', async () => {
  const removed = deferred(), stops = [], views = [];
  let listens = 0;
  const port = createReadPort({
    async listen() {
      const id = listens++;
      return () => {
        stops.push(id);
        if (id === 0) return removed.promise;
      };
    },
    async invoke() { return snapshot({ revision: listens }); },
  }, v => views.push(v));

  assert.equal(await port.open(), 'ready');
  assert.equal(await port.open(), 'ready');
  const visible = views.at(-1);
  removed.reject(new Error('unlisten result unknown'));
  await turn();
  assert.equal(await port.open(), 'unavailable');
  assert.equal(views.at(-1), visible);
  assert.equal(listens, 2);
  assert.deepEqual(stops, [0]);
  port.close();
  assert.equal(await port.open(), 'ready');
  assert.equal(await port.open(), 'unavailable');
  port.close();
  assert.deepEqual(stops, [0, 1, 2]);
});

test('an unconfirmed listen rejection does not create unlimited retries or snapshot requests', async () => {
  let listens = 0, snapshots = 0;
  const port = createReadPort({
    async listen() { listens++; throw new Error('registration result unknown'); },
    async invoke() { snapshots++; return snapshot(); },
  }, () => {});
  for (let i = 0; i < 5; i++) assert.equal(await port.open(), 'unavailable');
  assert.deepEqual([listens, snapshots], [2, 0]);
});
