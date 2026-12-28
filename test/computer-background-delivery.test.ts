import { afterAll, describe, expect, it, vi } from 'vitest';

const fake = vi.hoisted(() => ({
  requests: [] as Array<Record<string, unknown>>,
  actReply: { ok: true, routes: ['post_message'], cursor: { x: 10, y: 10 }, completed_count: 1 } as Record<string, unknown>,
  findUiReply: {
    ok: true,
    window: 70,
    snapshotId: 5,
    elements: [],
    visited: 1,
    truncated: false,
    delta: { added: ['1.2'], changed: [], removed: ['1.3'], unchanged: 4 }
  } as Record<string, unknown>,
  snapshotDelta: null as Record<string, unknown> | null,
  child: undefined as undefined | { exitCode: number | null; emit(event: string): void }
}));

vi.mock('node:child_process', async () => {
  const { EventEmitter } = await import('node:events');
  const { writeFile } = await import('node:fs/promises');
  return {
    spawn() {
      const child = Object.assign(new EventEmitter(), {
        pid: 10500,
        exitCode: null as number | null,
        stdout: new EventEmitter(),
        stderr: new EventEmitter(),
        stdin: {
          write(line: string, _encoding: string, callback: (error?: Error | null) => void) {
            const request = JSON.parse(line) as Record<string, unknown>;
            fake.requests.push(request);
            callback(null);
            void (async () => {
              if (request.op === 'capture' || request.op === 'snapshot') {
                if (request.file) await writeFile(String(request.file), 'mock pixel data');
                return {
                  ok: true,
                  region: { x: 10, y: 10, width: 60, height: 40 },
                  image: { width: 60, height: 40 },
                  focused: true,
                  captureMode: 'window',
                  window: {
                    id: request.id,
                    identity: '12:638090000000000000:34',
                    state: 'foreground',
                    title: 'App',
                    process: 'app',
                    x: 10,
                    y: 10,
                    width: 60,
                    height: 40
                  },
                  snapshotId: 4,
                  elements: [],
                  ...(fake.snapshotDelta ? { delta: fake.snapshotDelta } : {})
                };
              }
              if (request.op === 'find_ui') return fake.findUiReply;
              if (request.op === 'act') return fake.actReply;
              return { ok: true, cursor: { x: 10, y: 10 } };
            })().then((reply) => child.stdout.emit('data', Buffer.from(JSON.stringify(reply) + '\n')));
            return true;
          },
          end() {}
        }
      });
      fake.child = child;
      queueMicrotask(() => child.emit('spawn'));
      return child;
    }
  };
});
vi.mock('../src/main/env.js', () => ({
  ensureUsablePath: vi.fn(),
  normalizeEnvironment: (env: NodeJS.ProcessEnv) => ({ ...env }),
  setEnvValue: (env: NodeJS.ProcessEnv, key: string, value: string) => {
    env[key] = value;
  }
}));
vi.mock('../src/main/exec.js', () => ({
  findWindowsPowerShell: () => 'powershell.exe',
  async terminateProcessTree() {
    if (fake.child) {
      fake.child.exitCode = 0;
      fake.child.emit('close');
    }
  }
}));
vi.mock('../src/main/logger.js', () => ({ logInfo: vi.fn(), logWarn: vi.fn() }));

import { act, findUi, getWindowState, screenshot, stopComputerHelper } from '../src/main/computer/index.js';
import { HELPER_SCRIPT } from '../src/main/computer/helper.js';
import { createWindowsDesktopDriver } from '../src/main/desktop/windows.js';

afterAll(async () => {
  await stopComputerHelper();
});

describe('background-first pointer delivery contract', () => {
  it('ships UIA hit-test, PostMessage and structured background refusals in the helper', () => {
    expect(HELPER_SCRIPT).toContain('PostMessage');
    expect(HELPER_SCRIPT).toContain('AutomationElement]::FromPoint');
    expect(HELPER_SCRIPT).toContain('BACKGROUND_OCCLUDED');
    expect(HELPER_SCRIPT).toContain('BACKGROUND_UNAVAILABLE');
    expect(HELPER_SCRIPT).toContain('post_message');
    expect(HELPER_SCRIPT).toContain('delivery');
    expect(HELPER_SCRIPT).toContain('CAPTURE_UNAVAILABLE');
    expect(HELPER_SCRIPT).toContain('IsBlank');
  });

  it('ships background typing, window management, menu invocation and UIA deltas in the helper', () => {
    expect(HELPER_SCRIPT).toContain('FocusedChild');
    expect(HELPER_SCRIPT).toContain('PostText');
    expect(HELPER_SCRIPT).toContain('PostKeys');
    expect(HELPER_SCRIPT).toContain('WM_CHAR');
    expect(HELPER_SCRIPT).toContain('WM_KEYDOWN');
    expect(HELPER_SCRIPT).toContain('SetFrame');
    expect(HELPER_SCRIPT).toContain('WINDOW_FRAME_FAILED');
    expect(HELPER_SCRIPT).toContain('Launch');
    expect(HELPER_SCRIPT).toContain('APP_NOT_FOUND');
    expect(HELPER_SCRIPT).toContain('Invoke-MenuPath');
    expect(HELPER_SCRIPT).toContain('MENU_NOT_FOUND');
    expect(HELPER_SCRIPT).toContain('fingerprints');
    expect(HELPER_SCRIPT).toContain('STALE_UI_SNAPSHOT');
  });
});

describe('background-first pointer delivery protocol', () => {
  it('sends delivery with coordinate actions and reports the post_message route', async () => {
    const frame = await screenshot({ window: 70 });
    fake.actReply = { ok: true, routes: ['post_message'], cursor: { x: 10, y: 10 }, completed_count: 1 };
    const result = await act([{ type: 'click', x: 2, y: 3, delivery: 'background' }], { frameId: frame.frameId });
    expect(result.routes).toEqual(['post_message']);
    expect(fake.requests.at(-1)).toMatchObject({
      op: 'act',
      actions: [{ type: 'click', x: 12, y: 13, button: 'left', delivery: 'background' }]
    });
  });

  it('defaults delivery to auto and reports the uia route', async () => {
    const frame = await screenshot({ window: 70 });
    fake.actReply = { ok: true, routes: ['uia'], cursor: { x: 10, y: 10 }, completed_count: 1 };
    const result = await act([{ type: 'click', x: 2, y: 3 }], { frameId: frame.frameId });
    expect(result.routes).toEqual(['uia']);
    expect(fake.requests.at(-1)).toMatchObject({ actions: [{ type: 'click', delivery: 'auto' }] });
  });

  it('carries delivery through scroll and drag', async () => {
    const frame = await screenshot({ window: 70 });
    fake.actReply = { ok: true, routes: ['post_message', 'post_message'], cursor: { x: 10, y: 10 }, completed_count: 2 };
    const result = await act(
      [
        { type: 'scroll', x: 2, y: 3, scroll_y: 1, delivery: 'background' },
        { type: 'drag', path: [{ x: 2, y: 3 }, { x: 5, y: 6 }], delivery: 'foreground' }
      ],
      { frameId: frame.frameId }
    );
    expect(result.routes).toEqual(['post_message', 'post_message']);
    expect(fake.requests.at(-1)).toMatchObject({
      actions: [
        { type: 'scroll', x: 12, y: 13, scroll_x: 0, scroll_y: 1, delivery: 'background' },
        { type: 'drag', xs: [12, 15], ys: [13, 16], button: 'left', delivery: 'foreground' }
      ]
    });
  });

  it('surfaces structured background refusals with their hint', async () => {
    const frame = await screenshot({ window: 70 });
    fake.actReply = {
      ok: false,
      error_code: 'BACKGROUND_OCCLUDED',
      message:
        "another window covers the requested point; no input was sent. hint: retry with delivery='foreground' to activate the window first, or capture a fresh frame.",
      completed_count: 0,
      failed_index: 0,
      routes: []
    };
    await expect(
      act([{ type: 'click', x: 2, y: 3, delivery: 'background' }], { frameId: frame.frameId })
    ).rejects.toThrow(
      /BACKGROUND_OCCLUDED: another window covers the requested point.*hint: retry with delivery='foreground'/
    );
  });

  it('passes window and delivery for background typing and maps post_message', async () => {
    fake.actReply = { ok: true, routes: ['post_message', 'post_message'], cursor: { x: 10, y: 10 }, completed_count: 2 };
    const result = await act([
      { type: 'type', text: 'hi', window: 70, delivery: 'background' },
      { type: 'keypress', keys: ['enter'], window: 70 }
    ]);
    expect(result.routes).toEqual(['post_message', 'post_message']);
    expect(fake.requests.at(-1)).toMatchObject({
      op: 'act',
      actions: [
        { type: 'type', text: 'hi', window: 70, delivery: 'background' },
        { type: 'keypress', keys: ['enter'], window: 70, delivery: 'auto' }
      ]
    });
  });

  it('maps launch_app, set_window_frame and invoke_menu with their routes', async () => {
    fake.actReply = { ok: true, routes: ['process', 'window', 'uia'], cursor: { x: 10, y: 10 }, completed_count: 3 };
    const result = await act([
      { type: 'launch_app', path: 'C:\\Windows\\notepad.exe', args: ['a.txt'] },
      { type: 'set_window_frame', window: 70, x: 10, y: 20, width: 800, height: 600 },
      { type: 'invoke_menu', window: 70, path: ['File', 'Save'] }
    ]);
    expect(result.routes).toEqual(['process', 'window', 'uia']);
    expect(fake.requests.at(-1)).toMatchObject({
      op: 'act',
      actions: [
        { type: 'launch_app', path: 'C:\\Windows\\notepad.exe', args: ['a.txt'], cwd: '' },
        { type: 'set_window_frame', window: 70, x: 10, y: 20, width: 800, height: 600, hasX: true, hasY: true, hasW: true, hasH: true },
        { type: 'invoke_menu', window: 70, path: ['File', 'Save'] }
      ]
    });
  });

  it('rejects set_window_frame without any geometry before calling the helper', async () => {
    const before = fake.requests.length;
    await expect(act([{ type: 'set_window_frame', window: 70 }])).rejects.toThrow(/INVALID_ARGUMENT: set_window_frame/);
    expect(fake.requests).toHaveLength(before);
  });

  it('passes since to find_ui and returns the delta', async () => {
    const result = await findUi({ window: 70, since: 4 });
    expect(fake.requests.at(-1)).toMatchObject({ op: 'find_ui', id: 70, since: 4 });
    expect(result.delta).toEqual({ added: ['1.2'], changed: [], removed: ['1.3'], unchanged: 4 });
  });

  it('passes since to get_window_state and returns the delta', async () => {
    fake.snapshotDelta = { added: ['1.2'], changed: ['1.4'], removed: [], unchanged: 2 };
    const state = await getWindowState({ window: 70, includeScreenshot: false, since: 4 });
    expect(fake.requests.at(-1)).toMatchObject({ op: 'snapshot', id: 70, since: 4 });
    expect(state.delta).toEqual({ added: ['1.2'], changed: ['1.4'], removed: [], unchanged: 2 });
    fake.snapshotDelta = null;
  });

  it('refuses background delivery for restricted window input before calling the helper', async () => {
    const driver = createWindowsDesktopDriver();
    const state = await driver.observe({ kind: 'state', window: 70, includeUi: false, withIdentity: true });
    const frameId = state.screenshot!.frameId;
    const before = fake.requests.length;
    await expect(
      driver.act({
        frameId,
        strictWindowId: 70,
        strictWindowIdentity: '12:638090000000000000:34',
        revalidate: () => {},
        actions: [{ type: 'click', x: 2, y: 3, delivery: 'background' }]
      })
    ).rejects.toThrow(/WINDOW_SCOPE: restricted input requires foreground delivery/);
    expect(fake.requests).toHaveLength(before);
    await driver.dispose();
  });
});
