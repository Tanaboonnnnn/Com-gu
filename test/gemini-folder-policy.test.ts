import { afterEach, beforeEach, expect, test } from 'vitest';
import { createHash } from 'node:crypto';
import { mkdir, mkdtemp, readFile, realpath, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { defaultConfig, enabledRoots, getConfig, initConfigPath, loadConfig, saveConfig, updateConfig } from '../src/main/config.js';
import { createGeminiWorkspaceCore, geminiPairingPath, revokeStoredGeminiPairing } from '../src/main/gemini-connection.js';
import type { Root } from '../src/shared/types.js';

let dir: string;
let roots: Root[];
let opened: Awaited<ReturnType<typeof createGeminiWorkspaceCore>>[];
beforeEach(async () => {
  dir = await realpath(await mkdtemp(path.join(tmpdir(), 'comgu-folder-policy-')));
  roots = ['docs', 'code', 'private'].map(name => ({ name, path: path.join(dir, name) }));
  for (const root of roots) {
    await mkdir(root.path);
    await writeFile(path.join(root.path, 'note.txt'), root.name + ' original');
  }
  opened = [];
  initConfigPath(dir);
  await saveConfig({ ...defaultConfig(), roots, readOnly: false });
});
afterEach(async () => {
  await Promise.all(opened.map(entry => entry.close()));
  await rm(dir, { recursive: true, force: true });
});
async function pair() {
  const inner = await createGeminiWorkspaceCore('docs');
  opened.push(inner);
  return inner;
}
async function set(name: string, gemini: 'off' | 'read' | 'edit', enabled = true) {
  return updateConfig(cfg => ({ ...cfg, roots: cfg.roots.map(r => r.name === name ? { ...r, enabled, gemini } : r) }));
}
const edit = (workspace: string) => ({
  workspace, path: 'note.txt', expected_sha256: createHash('sha256').update(workspace+' original').digest('hex'),
  patch: { old_text: 'original', new_text: 'edited' }
});

test('legacy retains only the pre-existing selected folder; explicit off wins even when GPT is enabled', async () => {
  const legacy = await pair();
  const once = legacy.workspaceGrant.storageKey;
  expect(JSON.stringify(await legacy.workspaceCore.callTool('read', { paths: ['note.txt'] }))).toContain('docs original');
  expect(JSON.stringify(await legacy.workspaceCore.callTool('read', { paths: ['*.txt'] }))).not.toContain('/code/');
  await loadConfig();
  expect((await pair()).workspaceGrant.storageKey).toBe(once);
  await set('docs', 'off');
  await expect(pair()).rejects.toThrow();
  expect((await legacy.workspaceCore.callTool('read', { paths: ['note.txt'] })).isError).toBe(true);
  expect(enabledRoots(getConfig().roots).map(r => r.name)).toEqual(['docs', 'code', 'private']);
});

test('one unified Gemini scope keeps GPT access independent and exposes the full tool set', async () => {
  await set('docs', 'edit', false);
  await loadConfig();
  expect(enabledRoots(getConfig().roots).map(r => r.name)).toEqual(['code', 'private']);
  const { workspaceCore: core } = await pair();
  expect((await core.listTools()).map((t: {name:string}) => t.name)).toEqual(['read', 'view_image', 'apply_patch', 'files_patch_v1', 'exec_command', 'write_stdin']);
  expect(JSON.stringify(await core.callTool('read', { paths: ['note.txt'] }))).toContain('docs original');
  await set('docs', 'edit', true);
  expect(JSON.stringify(await core.callTool('read', { paths: ['note.txt'] }))).toContain('docs original');
});

test('a multi-folder request is one explicit root, never a default, union or parent', async () => {
  await set('docs', 'edit', false);
  await set('code', 'edit');
  const { workspaceCore: core, workspaceGrant } = await pair();
  expect(workspaceGrant.root.name).toBe('docs, code');
  const tools = await core.listTools();
  expect(tools.map((t: {name:string}) => t.name)).toEqual(['read', 'view_image', 'apply_patch', 'files_patch_v1', 'exec_command', 'write_stdin']);
  for (const t of tools) {
    expect(t.inputSchema.required).toContain('workspace');
    expect(t.inputSchema.properties.workspace).toMatchObject({ enum: ['docs', 'code'] });
    expect(JSON.stringify(t)).not.toContain(dir);
  }
  for (const workspace of [undefined, 'private', 'unknown']) {
    expect((await core.callTool('read', { workspace, paths:['note.txt'] })).isError).toBe(true);
    expect((await core.callTool('read', { workspace, paths:['*.txt'] })).isError).toBe(true);
  }
  const results = await Promise.all(['docs','code'].map(workspace => core.callTool('read', { workspace, paths:['note.txt'] })));
  expect(JSON.stringify(results[0])).toContain('docs original');
  expect(JSON.stringify(results[1])).toContain('code original');
  expect(JSON.stringify(await core.callTool('read', { workspace:'docs', paths:['/code/note.txt'] }))).not.toContain('code original');
  expect(JSON.stringify(await core.callTool('read', { workspace:'code', paths:['*.txt'] }))).not.toContain('/docs/');
  expect((await core.callTool('files_patch_v1', edit('docs'))).isError ?? false).toBe(false);
  expect((await core.callTool('files_patch_v1', edit('code'))).isError ?? false).toBe(false);
  expect(await readFile(path.join(dir, 'docs/note.txt'), 'utf8')).toBe('docs edited');
  expect(await readFile(path.join(dir, 'code/note.txt'), 'utf8')).toBe('code edited');
});

test('revoking a folder invalidates cached calls through off/on, without losing the other grant', async () => {
  await set('docs', 'edit');
  await set('code', 'edit');
  const { workspaceCore: core, workspaceGrant } = await pair();
  const before = workspaceGrant.storageKey;
  await loadConfig();
  expect((await pair()).workspaceGrant.storageKey).toBe(before);
  await set('code', 'off');
  await set('code', 'edit');
  expect((await core.callTool('read', { workspace:'code', paths:['note.txt'] })).isError).toBe(true);
  expect((await core.callTool('files_patch_v1', edit('code'))).isError).toBe(true);
  expect((await core.callTool('read', { paths:['note.txt'] })).isError).toBe(true);
  expect(JSON.stringify(await core.callTool('read', { workspace:'docs', paths:['note.txt'] }))).toContain('docs original');
  expect((await core.listTools()).map((t: {name:string}) => t.name)).toEqual(['read', 'view_image', 'apply_patch', 'files_patch_v1', 'exec_command', 'write_stdin']);
  expect((await pair()).workspaceGrant.storageKey).not.toBe(before);
});

test('off/on revocation invalidates cached writes before fresh approval', async () => {
  await set('docs', 'edit');
  const { workspaceCore: core } = await pair();
  await set('docs', 'off');
  await set('docs', 'edit');
  expect((await core.callTool('read', { paths:['note.txt'] })).isError).toBe(true);
  const { workspace: _, ...args } = edit('docs');
  expect((await core.callTool('files_patch_v1', args)).isError).toBe(true);
  expect(await readFile(path.join(dir, 'docs/note.txt'), 'utf8')).toBe('docs original');
});

test('a revoked primary cannot be selected by a cached call; the other folder retains its own tools', async () => {
  await set('docs', 'edit');
  await set('code', 'edit', false);
  const { workspaceCore: core, unchanged } = await pair();
  await set('docs', 'off');
  expect(unchanged()).toBe(false);
  for (const tool of await core.listTools()) {
    expect(tool.inputSchema.properties.workspace).toMatchObject({ enum: ['code'] });
  }
  expect((await core.callTool('read', { workspace: 'docs', paths: ['note.txt'] })).isError).toBe(true);
  expect((await core.callTool('read', { paths: ['note.txt'] })).isError).toBe(true);
  expect(JSON.stringify(await core.callTool('read', { workspace: 'code', paths: ['note.txt'] }))).toContain('code original');
  expect((await core.callTool('files_patch_v1', edit('code'))).isError ?? false).toBe(false);
});

test('a stored disconnect only clears this profile, issuer and exact set, never creates a missing file', async () => {
  await set('docs', 'edit', false);
  const options = { selectedRoot: 'docs', issuer: 'https://issuer.example.test', profileDirectory: dir };
  const { workspaceGrant } = await pair();
  const db = geminiPairingPath(dir, options.issuer, workspaceGrant.storageKey);
  await revokeStoredGeminiPairing(options);
  await expect(readFile(db)).rejects.toMatchObject({ code: 'ENOENT' });
  const original = { version: 1, issuer: options.issuer, redirect: null, pair: { tries: 0 } };
  await writeFile(db, JSON.stringify(original));
  await expect(revokeStoredGeminiPairing({ ...options, profileDirectory: path.join(dir, 'private') })).rejects.toThrow();
  await revokeStoredGeminiPairing({ ...options, issuer: 'https://other.example.test' });
  expect(JSON.parse(await readFile(db, 'utf8'))).toEqual(original);
  await set('code', 'edit');
  await revokeStoredGeminiPairing(options);
  expect(JSON.parse(await readFile(db, 'utf8'))).toEqual(original);
  await set('code', 'off');
  await revokeStoredGeminiPairing(options);
  expect(JSON.parse(await readFile(db, 'utf8'))).toEqual({ version: 1, issuer: options.issuer, redirect: null });
  const wrong = { ...original, issuer: 'https://other.example.test' };
  await writeFile(db, JSON.stringify(wrong));
  await expect(revokeStoredGeminiPairing(options)).rejects.toThrow();
  expect(JSON.parse(await readFile(db, 'utf8'))).toEqual(wrong);
});
