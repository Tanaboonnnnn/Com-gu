import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, rename, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { approveWorkspace } from './workspace-grant.mjs';

async function fixture(t) {
  const base = await mkdtemp(path.join(tmpdir(), 'comgu-grant-'));
  t.after(() => rm(base, { recursive: true, force: true }));
  const target = await mkdir(path.join(base, 'approved'), { recursive: true });
  const other = await mkdir(path.join(base, 'other'), { recursive: true });
  let state = { roots: [{ name: 'chosen', path: target }, { name: 'other', path: other }], allowedTools: ['read', 'find', 'view_image', 'files_patch_v1', 'apply_patch', 'exec_command', 'write_stdin', 'computer', 'agents', 'session'] };
  const getState = () => state;
  return { base, target, other, getState, set: patch => { state = { ...state, ...patch }; } };
}

test('only an explicit existing approved root and the verified workspace tools can be chosen', async t => {
  const f = await fixture(t);
  for (const selection of [undefined, 'missing', f.target]) {
    await assert.rejects(approveWorkspace({ selection, getState: f.getState }), /not approved/i);
  }
  const a = await approveWorkspace({ selection: 'chosen', getState: f.getState });
  assert.deepEqual(await a.allowedTools(), ['read','view_image','find','apply_patch','files_patch_v1','exec_command','write_stdin']);
  assert.equal((await a.requireTool('read')).name, 'chosen');
  assert.equal((await a.requireWorkspace()).name, 'chosen');
  await assert.rejects(a.requireTool('computer'), /not approved/i);
});

test('removed permissions cannot be used; newly granted permissions require fresh approval', async t => {
  const f = await fixture(t);
  f.set({ allowedTools: ['read', 'exec_command', 'write_stdin'] });
  const a = await approveWorkspace({ selection: 'chosen', getState: f.getState });
  f.set({ allowedTools: ['read', 'files_patch_v1', 'write_stdin'] });
  assert.deepEqual(await a.allowedTools(), ['read', 'write_stdin']);
  await assert.rejects(a.requireTool('files_patch_v1'), /not approved/i);
  await assert.rejects(a.requireTool('exec_command'), /not approved/i);
  assert.equal((await a.requireTool('write_stdin')).name, 'chosen');
});

test('no fallback when the selected root was disabled, duplicated, or remapped', async t => {
  const f = await fixture(t);
  const roots = f.getState().roots;
  for (const replacement of [
    [roots[1]], [{ ...roots[0], enabled: false }, roots[1]], [...roots, roots[0]],
    [{ name: 'chosen', path: f.other }, roots[1]],
  ]) {
    f.set({ roots });
    const a = await approveWorkspace({ selection: 'chosen', getState: f.getState });
    f.set({ roots: replacement });
    assert.deepEqual(await a.allowedTools(), []);
    f.set({ roots });
    await assert.rejects(a.requireTool('read'), /not approved/i);
  }
});

test('recreated directory at an identical path needs fresh approval', async t => {
  const f = await fixture(t);
  const a = await approveWorkspace({ selection: 'chosen', getState: f.getState });
  await rename(f.target, path.join(f.base, 'previous'));
  await mkdir(f.target);
  await assert.rejects(a.requireTool('read'), /not approved/i);
  const fresh = await approveWorkspace({ selection: 'chosen', getState: f.getState });
  assert.equal((await fresh.requireTool('read')).name, 'chosen');
  assert.match(a.storageKey, /^[a-f0-9]{64}$/);
  assert.notEqual(fresh.storageKey, a.storageKey);
  const same = await approveWorkspace({ selection: 'chosen', getState: f.getState });
  assert.equal(fresh.storageKey, same.storageKey);
});
