import { describe, expect, it, vi } from 'vitest';
import { probeLinuxDesktop } from '../src/main/desktop/linux/index.js';
import { createX11DesktopDriver } from '../src/main/desktop/linux/x11.js';

const png1x1 = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=', 'base64');

describe('Linux Desktop runtime probe', () => {
  it('reports headless sessions as unavailable without loading a graphical adapter', async () => {
    const loadX11 = vi.fn();
    const loadWayland = vi.fn();
    const result = await probeLinuxDesktop({ platform: 'linux', env: {}, commandExists: async () => true, loadX11, loadWayland });
    expect(result.kind).toBe('headless');
    expect(result.driver).toBeNull();
    expect(loadX11).not.toHaveBeenCalled();
    expect(loadWayland).not.toHaveBeenCalled();
  });

  it('selects X11 lazily only when DISPLAY and required tools are present', async () => {
    const driver = { capabilities: vi.fn() } as never;
    const loadX11 = vi.fn(async () => driver);
    const result = await probeLinuxDesktop({
      platform: 'linux', env: { DISPLAY: ':0', XDG_SESSION_TYPE: 'x11' },
      commandExists: async (name) => ['xdotool', 'import'].includes(name), loadX11, loadWayland: vi.fn()
    });
    expect(result.kind).toBe('x11');
    expect(result.driver).toBe(driver);
    expect(loadX11).toHaveBeenCalledTimes(1);
  });

  it('reports missing X11 dependencies truthfully', async () => {
    const result = await probeLinuxDesktop({
      platform: 'linux', env: { DISPLAY: ':0', XDG_SESSION_TYPE: 'x11' },
      commandExists: async (name) => name === 'xdotool', loadX11: vi.fn(), loadWayland: vi.fn()
    });
    expect(result).toMatchObject({ kind: 'unavailable', driver: null });
    expect(result.reason).toMatch(/import/i);
  });

  it('refuses a Wayland claim when the portal client is unavailable', async () => {
    const loadWayland = vi.fn();
    const result = await probeLinuxDesktop({
      platform: 'linux',
      env: { WAYLAND_DISPLAY: 'wayland-0', XDG_SESSION_TYPE: 'wayland' },
      commandExists: async () => false,
      loadX11: vi.fn(),
      loadWayland
    });
    expect(result).toMatchObject({ kind: 'unavailable', driver: null });
    expect(result.reason).toMatch(/gdbus/i);
    expect(loadWayland).not.toHaveBeenCalled();
  });
});

describe('Linux X11 DesktopDriver', () => {
  it('reports partial capabilities from the proven helper set', async () => {
    const driver = createX11DesktopDriver({
      commands: new Set(['xdotool', 'import']),
      run: vi.fn(async () => ({ code: 0, stdout: Buffer.from('') }))
    });
    expect(await driver.capabilities()).toMatchObject({ available: true, capture: true, pointer: true, keyboard: true, clipboardRead: false, clipboardWrite: false, windows: true, uiElements: false, focus: true });
  });

  it('captures the X11 root screen and returns a coordinate frame', async () => {
    const run = vi.fn(async (command: string, args: string[]) => {
      if (command === 'xdotool' && args[0] === 'getdisplaygeometry') return { code: 0, stdout: Buffer.from('1920 1080\n') };
      if (command === 'import') return { code: 0, stdout: png1x1 };
      return { code: 0, stdout: Buffer.from('') };
    });
    const driver = createX11DesktopDriver({ commands: new Set(['xdotool', 'import']), run });
    const result = await driver.observe({ kind: 'screenshot', maxWidth: 320 });
    expect(result.kind).toBe('screenshot');
    expect(result.screenshot.frameId).toBeGreaterThan(0);
    expect(result.screenshot.data.length).toBeGreaterThan(0);
    expect(result.screenshot.captureMode).toBe('screen');
  });

  it('reports a failed background window screenshot without capturing the whole screen', async () => {
    const run = vi.fn(async (command: string, args: string[]) => {
      if (command === 'import') return { code: 1, stdout: Buffer.from('') };
      if (args[0] === 'getactivewindow') return { code: 0, stdout: Buffer.from('7') };
      if (args[0] === 'getwindowname') return { code: 0, stdout: Buffer.from('Fixture') };
      if (args[0] === 'getwindowgeometry') return { code: 0, stdout: Buffer.from('X=5\nY=10\nWIDTH=80\nHEIGHT=50\n') };
      return { code: 0, stdout: Buffer.from('') };
    });
    const driver = createX11DesktopDriver({ commands: new Set(['xdotool', 'import']), run });
    const result = await driver.observe({ kind: 'state', window: 42 });
    expect(result).toMatchObject({
      window: { id: 42, title: 'Fixture' }, screenshot: null,
      screenshotUnavailable: expect.stringContaining('bring the target window into view')
    });
    expect(run.mock.calls.filter(([command]) => command === 'import')).toEqual([['import', ['-window', '42', 'png:-'], undefined]]);
  });

  it('maps coordinates from a scaled screenshot frame back to X11 desktop coordinates', async () => {
    const image = await (await import('sharp')).default({ create: { width: 1920, height: 1080, channels: 4, background: { r: 0, g: 0, b: 0, alpha: 1 } } }).png().toBuffer();
    const run = vi.fn(async (command: string, args: string[]) => {
      if (command === 'xdotool' && args[0] === 'getdisplaygeometry') return { code: 0, stdout: Buffer.from('1920 1080\n') };
      if (command === 'import') return { code: 0, stdout: image };
      return { code: 0, stdout: Buffer.from('') };
    });
    const driver = createX11DesktopDriver({ commands: new Set(['xdotool', 'import']), run });
    const frame = await driver.observe({ kind: 'screenshot', maxWidth: 960 });
    await driver.act({
      frameId: frame.screenshot.frameId,
      actions: [
        { type: 'move', x: 480, y: 270 },
        { type: 'click', x: 480, y: 270 },
        { type: 'drag', path: [{ x: 0, y: 0 }, { x: 480, y: 270 }] }
      ]
    });
    expect(run).toHaveBeenCalledWith('xdotool', ['mousemove', '960', '540'], undefined);
    expect(run).toHaveBeenCalledWith('xdotool', ['mousemove', '960', '540', 'click', '1'], undefined);
    expect(run).toHaveBeenCalledWith('xdotool', ['mousemove', '960', '540'], undefined);
  });

  it('rejects coordinates tied to a stale X11 screenshot frame', async () => {
    const image = await (await import('sharp')).default({ create: { width: 640, height: 480, channels: 4, background: { r: 0, g: 0, b: 0, alpha: 1 } } }).png().toBuffer();
    const run = vi.fn(async (command: string, args: string[]) => {
      if (command === 'xdotool' && args[0] === 'getdisplaygeometry') return { code: 0, stdout: Buffer.from('640 480\n') };
      if (command === 'import') return { code: 0, stdout: image };
      return { code: 0, stdout: Buffer.from('') };
    });
    const driver = createX11DesktopDriver({ commands: new Set(['xdotool', 'import']), run });
    const old = await driver.observe({ kind: 'screenshot' });
    await driver.observe({ kind: 'screenshot' });
    await expect(driver.act({ frameId: old.screenshot.frameId, actions: [{ type: 'click', x: 10, y: 10 }] })).rejects.toThrow(/STALE_FRAME/);
  });
  it('passes clipboard text to xclip over stdin rather than argv', async () => {
    const run = vi.fn(async (_command: string, _args: string[], _input?: Buffer | string) => ({ code: 0, stdout: Buffer.from('') }));
    const driver = createX11DesktopDriver({ commands: new Set(['xdotool', 'import', 'xclip']), run });
    await driver.act({ actions: [{ type: 'write_clipboard', text: 'secret clipboard text' }] });
    expect(run).toHaveBeenCalledWith('xclip', ['-selection', 'clipboard'], 'secret clipboard text');
    expect(run.mock.calls.flatMap((call) => call[1]).join(' ')).not.toContain('secret clipboard text');
  });
  it('fails semantic UI refs explicitly instead of pretending X11 supports them', async () => {
    const driver = createX11DesktopDriver({ commands: new Set(['xdotool', 'import']), run: vi.fn(async () => ({ code: 0, stdout: Buffer.from('') })) });
    await expect(driver.observe({ kind: 'ui' })).rejects.toThrow(/semantic UI/i);
    await expect(driver.act({ actions: [{ type: 'click_ref', ref: 'x' }] })).rejects.toThrow(/semantic UI/i);
  });

  it('rejects unsupported verification before sending any X11 input', async () => {
    const run = vi.fn(async () => ({ code: 0, stdout: Buffer.from('') }));
    const driver = createX11DesktopDriver({ commands: new Set(['xdotool', 'import']), run });

    await expect(driver.act({
      actions: [{ type: 'move', x: 10, y: 20 }],
      verify: { until: 'foreground', window: 42 }
    })).rejects.toThrow(/verification.*unsupported/i);
    expect(run).not.toHaveBeenCalled();
  });

  it('reports exact partial execution metadata when an X11 batch action fails', async () => {
    let moves = 0;
    const run = vi.fn(async (command: string, args: string[]) => {
      if (command === 'xdotool' && args[0] === 'mousemove') {
        moves += 1;
        if (moves === 3) return { code: 1, stdout: Buffer.from('') };
      }
      return { code: 0, stdout: Buffer.from('') };
    });
    const driver = createX11DesktopDriver({ commands: new Set(['xdotool', 'import']), run });

    await expect(driver.act({ actions: [
      { type: 'move', x: 1, y: 1 },
      { type: 'move', x: 2, y: 2 },
      { type: 'move', x: 3, y: 3 }
    ] })).rejects.toMatchObject({ name: 'ComputerError', completedCount: 2, failedIndex: 2 });
  });

  it('releases the X11 mouse button when a drag move fails after mousedown', async () => {
    const calls: string[][] = [];
    const run = vi.fn(async (command: string, args: string[]) => {
      if (command === 'xdotool') calls.push(args);
      if (command === 'xdotool' && args[0] === 'mousemove' && !args.includes('mousedown')) {
        return { code: 1, stdout: Buffer.from('') };
      }
      return { code: 0, stdout: Buffer.from('') };
    });
    const driver = createX11DesktopDriver({ commands: new Set(['xdotool', 'import']), run });

    await expect(driver.act({ actions: [{ type: 'drag', path: [{ x: 1, y: 1 }, { x: 2, y: 2 }] }] })).rejects.toThrow();
    expect(calls).toContainEqual(['mouseup', '1']);
  });

  it('captures only the active X11 window when the desktop action prefers it', async () => {
    const image = await (await import('sharp')).default({
      create: { width: 10, height: 10, channels: 4, background: 'white' }
    }).png().toBuffer();
    const run = vi.fn(async (command: string, args: string[]) => {
      const output = args[0] === 'getactivewindow' ? '42\n'
        : args[0] === 'getwindowgeometry' ? 'X=5\nY=10\nWIDTH=10\nHEIGHT=10\n' : '100 100';
      return { code: 0, stdout: command === 'import' ? image : Buffer.from(output) };
    });
    const driver = createX11DesktopDriver({ commands: new Set(['xdotool', 'import']), run });
    const result = await driver.act({ actions: [], capture: { preferActiveWindow: true } });
    expect(result.screenshot).toMatchObject({ captureMode: 'window', windowId: 42 });
    expect(run).toHaveBeenCalledWith('import', ['-window', '42', 'png:-'], undefined);
  });

  it('does not widen a preferred X11 capture if the active window is unavailable', async () => {
    const run = vi.fn(async () => ({ code: 0, stdout: Buffer.from('0\n') }));
    const driver = createX11DesktopDriver({ commands: new Set(['xdotool', 'import']), run });
    await expect(driver.act({ actions: [], capture: { preferActiveWindow: true } })).rejects.toThrow('active X11 window');
    expect(run).not.toHaveBeenCalledWith('import', expect.anything(), expect.anything());
  });

  it('maps a scaled X11 window screenshot from its real desktop origin', async () => {
    const image = await (await import('sharp')).default({
      create: { width: 1000, height: 800, channels: 4, background: { r: 0, g: 0, b: 0, alpha: 1 } }
    }).png().toBuffer();
    const run = vi.fn(async (command: string, args: string[]) => {
      if (command === 'import') return { code: 0, stdout: image };
      if (command === 'xdotool' && args[0] === 'getwindowgeometry') {
        return { code: 0, stdout: Buffer.from('X=800\nY=200\nWIDTH=1000\nHEIGHT=800\n') };
      }
      return { code: 0, stdout: Buffer.from('') };
    });
    const driver = createX11DesktopDriver({ commands: new Set(['xdotool', 'import']), run });
    const frame = await driver.observe({ kind: 'screenshot', window: 42, maxWidth: 500 });

    await driver.act({ frameId: frame.screenshot.frameId, actions: [{ type: 'click', x: 250, y: 200 }] });
    expect(run).toHaveBeenCalledWith('xdotool', ['mousemove', '1300', '600', 'click', '1'], undefined);
  });
});
