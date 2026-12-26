import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import type { DesktopActionRequest, DesktopDriver } from '../src/main/desktop/driver.js';
import type { Capabilities } from '../src/shared/types.js';
// This isolated suite can run without native GUI, Vitest, or installed app dependencies.
const test: (title: string, body: () => Promise<void>) => unknown =
  process.env.VITEST ? (await import('vitest')).test : (await import('node:test')).test;
const adapterPath = '../src/main/gemini-desktop-tools.ts';
const { createGeminiDesktopTools } = await import(adapterPath) as typeof import('../src/main/gemini-desktop-tools.js');
const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/aFEAAAAASUVORK5CYII=';
const windowIdentity = '123:638090000000000000:456';
const baseCaps: Capabilities = {
  browse: false, search: false, read: false, metadata: false, create: false, edit: false, move: false,
  deleteFile: false, command: false, screen: true, control: true, clipboardRead: true, clipboardWrite: true
};
function setup(overrides: Partial<Capabilities> = {}) {
  const seen: unknown[] = [], acts: DesktopActionRequest[] = [];
  const window = { id: 7, identity: windowIdentity, state: 'foreground', title: 'Demo', process: 'app', x: 0, y: 0, width: 100, height: 100 };
  const screen = { x: 0, y: 0, width: 100, height: 100 };
  const driver = {
    capabilities: async () => ({ available: true, capture: true, pointer: true, keyboard: true, clipboardRead: true, clipboardWrite: true, windows: true, uiElements: true, focus: true }),
    observe: async (req: { kind: string }) => {
      seen.push(req);
      if (req.kind === 'active') return { kind: 'active', window, screen };
      if (req.kind === 'windows') return { kind: 'windows', windows: [window], screen };
      return {
        kind: 'state', window, snapshotId: 1,
        elements: [{ ref: 'a', enabled: true, offscreen: false, role: 'Edit', name: 'name', imageCenter: { x: 1, y: 1 }, bounds: { x: 0, y: 0, width: 10, height: 10 } }],
        screenshot: { data: png, frameId: 99, windowId: 7, captureMode: 'window', focused: true, width: 1, height: 1 }
      };
    },
    act: async (req: DesktopActionRequest) => {
      acts.push(req);
      return { completedCount: req.actions.length, cursor: null, clipboard: [], routes: ['local'], verification: null, screenshot: null };
    },
    dispose: async () => {}
  } as unknown as DesktopDriver;
  const state = { caps: { ...baseCaps, ...overrides }, privacy: false };
  const adapter = createGeminiDesktopTools({ driver: () => driver, caps: () => state.caps, privacyScreenshots: () => state.privacy });
  return { adapter, seen, acts, state };
}

test('lists the same observe and computer tools GPT Desktop registers, following host permissions', async () => {
  const s = setup();
  assert.deepEqual((await s.adapter.listTools()).map(t => t.name), ['observe', 'computer']);
  const computer = (await s.adapter.listTools()).find(t => t.name === 'computer');
  const schema = JSON.stringify(computer?.inputSchema);
  for (const action of ['click_ref', 'set_value', 'click', 'double_click', 'move', 'drag', 'scroll', 'type', 'keypress', 'focus', 'wait', 'read_clipboard', 'write_clipboard']) {
    assert.ok(schema.includes(action), action);
  }
  s.state.caps = { ...baseCaps, screen: false };
  assert.deepEqual((await s.adapter.listTools()).map(t => t.name), ['computer']);
  s.state.caps = { ...baseCaps, control: false, clipboardRead: false, clipboardWrite: false };
  assert.deepEqual((await s.adapter.listTools()).map(t => t.name), ['observe']);
  s.state.caps = { ...baseCaps, screen: false, control: false, clipboardRead: false, clipboardWrite: false };
  assert.deepEqual(await s.adapter.listTools(), []);
});

test('observe returns the window text and native PNG without any local consent step', async () => {
  const s = setup();
  const observed = await s.adapter.callTool('observe', {});
  assert.ok(!observed.isError);
  assert.equal(observed.content[0]?.type, 'text');
  assert.deepEqual(observed.content[1], { type: 'image', mimeType: 'image/png', data: png });
  const windows = await s.adapter.callTool('observe', { what: 'windows' });
  assert.ok(!windows.isError);
  assert.match(JSON.stringify(windows), /Demo/);
  assert.ok(s.seen.some(req => (req as { kind: string }).kind === 'windows'));
});

test('computer accepts the full GPT action set, including keys, typing and clipboard', async () => {
  const s = setup();
  const result = await s.adapter.callTool('computer', {
    frameId: 1,
    actions: [
      { type: 'keypress', keys: ['ctrl', 's'] },
      { type: 'type', text: 'hello' },
      { type: 'read_clipboard' },
      { type: 'write_clipboard', text: 'copied' }
    ]
  });
  assert.ok(!result.isError, JSON.stringify(result));
  assert.deepEqual(s.acts[0]?.actions, [
    { type: 'keypress', keys: ['ctrl', 's'] },
    { type: 'type', text: 'hello' },
    { type: 'read_clipboard' },
    { type: 'write_clipboard', text: 'copied' }
  ]);
});

test('invalid arguments and disabled permissions are refused before any native call', async () => {
  const s = setup();
  assert.match(JSON.stringify(await s.adapter.callTool('computer', { frameId: 'bad', actions: [] })), /INVALID_ARGUMENTS/);
  assert.match(JSON.stringify(await s.adapter.callTool('observe', { what: 'nope' })), /INVALID_ARGUMENTS/);
  assert.match(JSON.stringify(await s.adapter.callTool('shell', {})), /UNKNOWN_TOOL/);
  s.state.caps = { ...baseCaps, screen: false };
  assert.match(JSON.stringify(await s.adapter.callTool('observe', {})), /TOOL_DISABLED/);
  assert.equal(s.acts.length, 0);
  assert.ok(!s.seen.some(req => (req as { kind: string }).kind === 'state'));
});

test('clipboard actions need their own permission even when control is on', async () => {
  const s = setup({ clipboardRead: false, clipboardWrite: false });
  const read = await s.adapter.callTool('computer', { actions: [{ type: 'read_clipboard' }] });
  assert.match(JSON.stringify(read), /TOOL_DISABLED/);
  const write = await s.adapter.callTool('computer', { actions: [{ type: 'write_clipboard', text: 'x' }] });
  assert.match(JSON.stringify(write), /TOOL_DISABLED/);
  assert.equal(s.acts.length, 0);
});

test('native strict dispatch checks actual pixel ownership, never activates a window, and refuses semantic fallback', async () => {
  const script = await readFile(new URL('../src/main/computer/helper.ts', import.meta.url), 'utf8');
  const pointChecks = script.split('static void AssertStrictPoint')[1]?.split('public static void PointStrict')[0];
  assert.ok(pointChecks);
  assert.match(pointChecks, /WindowFromPoint\(p\)/);
  assert.match(pointChecks, /GetAncestor\(hit, GA_ROOT\) != target/);
  const point = script.split('public static void PointStrict')[1]?.split('public static void Drag')[0];
  assert.match(point ?? '', /AssertStrictPoint\(id, identity, intended,[\s\S]+Move\(x, y\);[\s\S]+AssertStrictPoint\(id, identity, actual,[\s\S]+Send\(events\);/);
  const frame = script.split('function Assert-CoordinateFrame')[1]?.split('function Invoke-')[0];
  assert.match(frame ?? '', /\[Clf\]::AssertStrictForeground\(\$strictWindowId, \$strictWindowIdentity\)\s+return\s+}\s+Assert-Focused \$id/);
  const ui = script.split('function Act-UiElement')[1]?.split('function Find-UiElements')[0];
  assert.match(ui ?? '', /AssertStrictForeground\(\$strict, \$identity\) }\s+\$value.SetValue/);
  assert.match(ui ?? '', /AssertStrictForeground\(\$strict, \$identity\) }\s+\(\[System.Windows.Automation.InvokePattern\]\$pattern\).Invoke/);
  assert.match(ui ?? '', /if \(\$strict -gt 0\) { throw "UI_INVOKE_UNSUPPORTED:[\s\S]+Assert-Focused \$id/);
});
