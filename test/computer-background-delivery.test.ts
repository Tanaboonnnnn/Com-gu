import { afterAll, describe, expect, it, vi } from 'vitest';

const fake = vi.hoisted(() => ({
  requests: [] as Array<Record<string, unknown>>,
  actReply: { ok: true, routes: ['post_message'], cursor: { x: 10, y: 10 }, completed_count: 1 } as Record<string, unknown>,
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
                await writeFile(String(request.file), 'mock pixel data');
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
                  elements: []
                };
              }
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

import { act, screenshot, stopComputerHelper } from '../src/main/computer/index.js';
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
