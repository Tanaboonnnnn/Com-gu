import { spawn } from 'node:child_process';
import sharp from 'sharp';
import type { Action, Rect, Screenshot, WindowInfo } from '../../computer/index.js';
import { DesktopError, type DesktopActionRequest, type DesktopCapabilities, type DesktopDriver, type DesktopObserveRequest, type DesktopObserveResult } from '../driver.js';

export interface X11RunResult { code: number; stdout: Buffer; }
export type X11Runner = (command: string, args: string[], input?: Buffer | string) => Promise<X11RunResult>;

export function createX11ProcessRunner(env: NodeJS.ProcessEnv = process.env): X11Runner {
  return (command, args, input) => new Promise((resolve) => {
    const child = spawn(command, args, { windowsHide: true, stdio: ['pipe', 'pipe', 'ignore'], env });
    const chunks: Buffer[] = [];
    let bytes = 0;
    let settled = false;
    const finish = (code: number): void => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve({ code, stdout: Buffer.concat(chunks) });
    };
    const timer = setTimeout(() => { child.kill(); finish(1); }, 15_000);
    timer.unref?.();
    child.stdout.on('data', (chunk: Buffer) => {
      bytes += chunk.length;
      if (bytes <= 16 * 1024 * 1024) chunks.push(chunk);
      else { child.kill(); finish(1); }
    });
    child.once('error', () => finish(1));
    child.once('close', (code) => finish(code ?? 1));
    child.stdin.end(input ?? '');
  });
}
function unsupported(message: string): never { throw new DesktopError(message); }
function button(value?: string): string {
  if (!value || value === 'left') return '1';
  if (value === 'middle') return '2';
  if (value === 'right') return '3';
  return unsupported(`Unsupported X11 mouse button: ${value}`);
}

export function createX11DesktopDriver(options: { commands: Set<string>; run: X11Runner }): DesktopDriver {
  const has = (name: string) => options.commands.has(name);
  let frame = 0;
  let lastFrame: { id: number; scale: number; region: Rect } | null = null;

  const caps = (): DesktopCapabilities => ({
    available: has('xdotool') && has('import'),
    capture: has('import'), pointer: has('xdotool'), keyboard: has('xdotool'),
    clipboardRead: has('xclip'), clipboardWrite: has('xclip'), windows: has('xdotool'),
    uiElements: false, focus: has('xdotool'),
    ...(!(has('xdotool') && has('import')) ? { reason: 'X11 requires xdotool and ImageMagick import.' } : {})
  });

  const runOk = async (command: string, args: string[], input?: Buffer | string): Promise<Buffer> => {
    const result = await options.run(command, args, input);
    if (result.code !== 0) throw new DesktopError(`X11 command failed: ${command}`);
    return result.stdout;
  };

  const displayGeometry = async (): Promise<Rect> => {
    const text = (await runOk('xdotool', ['getdisplaygeometry'])).toString('utf8').trim();
    const [width, height] = text.split(/\s+/).map(Number);
    if (!Number.isFinite(width) || !Number.isFinite(height)) throw new DesktopError('Could not determine X11 display geometry.');
    return { x: 0, y: 0, width: width!, height: height! };
  };

  const windowGeometry = async (id: number): Promise<Rect> => {
    const geoBuf = await runOk('xdotool', ['getwindowgeometry', '--shell', String(id)]);
    const geo = Object.fromEntries(
      geoBuf.toString('utf8').split(/\r?\n/).map((row) => row.split('=', 2)).filter((x) => x.length === 2)
    );
    const region = {
      x: Number(geo.X ?? 0),
      y: Number(geo.Y ?? 0),
      width: Number(geo.WIDTH ?? 0),
      height: Number(geo.HEIGHT ?? 0)
    };
    if (![region.x, region.y, region.width, region.height].every(Number.isFinite) || region.width <= 0 || region.height <= 0) {
      throw new DesktopError('Could not determine X11 window geometry.');
    }
    return region;
  };

  const activeWindowId = async (): Promise<number | null> => {
    if (!has('xdotool')) return null;
    const raw = (await runOk('xdotool', ['getactivewindow'])).toString('utf8').trim();
    const id = Number(raw);
    return Number.isSafeInteger(id) && id > 0 ? id : null;
  };

  const capture = async (request: NonNullable<DesktopActionRequest['capture']>): Promise<Screenshot> => {
    if (!has('import')) unsupported('X11 screenshot capture is unavailable.');
    let window = request.window;
    if (window === undefined && request.preferActiveWindow && request.full !== true && request.crop === undefined) {
      window = await activeWindowId().catch(() => null) ?? undefined;
      if (window === undefined) throw new DesktopError('Could not identify the active X11 window for this capture.');
    }
    const target = window === undefined ? 'root' : String(window);
    let image = await runOk('import', ['-window', target, 'png:-']);
    let metadata = await sharp(image).metadata();
    const sourceWidth = metadata.width ?? 0;
    const sourceHeight = metadata.height ?? 0;
    if (!sourceWidth || !sourceHeight) throw new DesktopError('X11 screenshot returned invalid image data.');
    let region: Rect = window === undefined ? await displayGeometry() : await windowGeometry(window);
    if (request.crop) {
      const left = Math.max(0, Math.floor(request.crop.x));
      const top = Math.max(0, Math.floor(request.crop.y));
      const width = Math.max(1, Math.min(sourceWidth - left, Math.floor(request.crop.width)));
      const height = Math.max(1, Math.min(sourceHeight - top, Math.floor(request.crop.height)));
      image = await sharp(image).extract({ left, top, width, height }).png().toBuffer();
      region = { x: region.x + left, y: region.y + top, width, height };
      metadata = await sharp(image).metadata();
    }
    const maxWidth = request.maxWidth ? Math.max(1, Math.floor(request.maxWidth)) : 1280;
    if ((metadata.width ?? 0) > maxWidth) image = await sharp(image).resize({ width: maxWidth, withoutEnlargement: true }).png().toBuffer();
    const final = await sharp(image).metadata();
    const width = final.width ?? 0;
    const height = final.height ?? 0;
    const frameId = ++frame;
    const scale = region.width > 0 ? width / region.width : 1;
    lastFrame = { id: frameId, scale, region };
    return {
      data: image.toString('base64'), frameId, width, height, region, scale,
      focused: null,
      captureMode: window === undefined ? 'screen' : 'window', windowId: window ?? null
    };
  };

  const windowInfo = async (id: number, foreground = false): Promise<WindowInfo> => {
    const [titleBuf, geoBuf, pidBuf] = await Promise.all([
      runOk('xdotool', ['getwindowname', String(id)]),
      runOk('xdotool', ['getwindowgeometry', '--shell', String(id)]),
      runOk('xdotool', ['getwindowpid', String(id)]).catch(() => Buffer.from(''))
    ]);
    const geo = Object.fromEntries(geoBuf.toString('utf8').split(/\r?\n/).map((row) => row.split('=', 2)).filter((x) => x.length === 2));
    return { id, title: titleBuf.toString('utf8').trim(), process: pidBuf.toString('utf8').trim(), x: Number(geo.X ?? 0), y: Number(geo.Y ?? 0), width: Number(geo.WIDTH ?? 0), height: Number(geo.HEIGHT ?? 0), state: foreground ? 'foreground' : 'open' };
  };

  const observe = async (request: DesktopObserveRequest): Promise<DesktopObserveResult> => {
    if (request.kind === 'ui') unsupported('X11 semantic UI refs are unsupported; use screenshots and coordinates.');
    if (request.kind === 'state') {
      const activeId = await activeWindowId().catch(() => null);
      const window = request.window ?? activeId;
      if (window === null) throw new DesktopError('WINDOW_NOT_FOUND: no active X11 window.');
      const info = await windowInfo(window, window === activeId);
      try {
        const screenshot = request.includeScreenshot === false ? null : await capture({ window, maxWidth: request.maxWidth });
        return { kind: 'state', window: info, snapshotId: null, screenshot, elements: [], delta: null };
      } catch (error) {
        if (window === activeId || !(error instanceof DesktopError) || error.message !== 'X11 command failed: import') throw error;
        // X11 cannot reliably capture a covered window. Return only its metadata:
        // a screen fallback could include unrelated windows and mint unsafe coordinates.
        return {
          kind: 'state', window: info, snapshotId: null, screenshot: null, elements: [], delta: null,
          screenshotUnavailable: 'X11 could not capture this background window. If permitted, bring the target window into view and observe it again. No coordinate frame was issued.'
        };
      }
    }
    if (request.kind === 'active') {
      const screen = await displayGeometry();
      const id = await activeWindowId();
      return { kind: 'active', window: id === null ? null : await windowInfo(id, true), screen };
    }
    if (request.kind === 'windows') {
      const screen = await displayGeometry();
      const ids = (await runOk('xdotool', ['search', '--onlyvisible', '--name', '.'])).toString('utf8').trim().split(/\s+/).filter(Boolean).slice(0, 100).map(Number).filter(Number.isFinite);
      return { kind: 'windows', windows: await Promise.all(ids.map((id) => windowInfo(id))), screen };
    }
    if (request.kind === 'wait-window') {
      const deadline = Date.now() + (request.timeoutMs ?? 5000);
      while (Date.now() <= deadline) {
        const out = await options.run('xdotool', ['search', '--onlyvisible', '--name', request.title ?? '.']);
        const id = Number(out.stdout.toString('utf8').trim().split(/\s+/)[0]);
        if (out.code === 0 && Number.isFinite(id)) return { kind: 'wait-window', window: await windowInfo(id) };
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
      throw new DesktopError('WINDOW_NOT_FOUND: no matching X11 window appeared before timeout.');
    }
    return { kind: 'screenshot', screenshot: await capture(request) };
  };

  const point = (x: number, y: number): { x: number; y: number } => {
    const current = lastFrame;
    if (!current || current.scale <= 0) return { x: Math.round(x), y: Math.round(y) };
    return {
      x: Math.round(current.region.x + x / current.scale),
      y: Math.round(current.region.y + y / current.scale)
    };
  };

  const actOne = async (action: Action, clipboard: string[]): Promise<'sendinput' | 'focus' | 'local'> => {
    switch (action.type) {
      case 'click_ref': case 'set_value': unsupported('X11 semantic UI refs are unsupported; use coordinates or typing.');
      case 'move': { const p = point(action.x, action.y); await runOk('xdotool', ['mousemove', String(p.x), String(p.y)]); return 'sendinput'; }
      case 'click': { const p = point(action.x, action.y); await runOk('xdotool', ['mousemove', String(p.x), String(p.y), 'click', button(action.button)]); return 'sendinput'; }
      case 'double_click': { const p = point(action.x, action.y); await runOk('xdotool', ['mousemove', String(p.x), String(p.y), 'click', '--repeat', '2', '--delay', '100', button(action.button)]); return 'sendinput'; }
      case 'type': await runOk('xdotool', ['type', '--delay', '1', '--', action.text]); return 'sendinput';
      case 'keypress': await runOk('xdotool', ['key', action.keys.join('+')]); return 'sendinput';
      case 'focus': await runOk('xdotool', ['windowactivate', '--sync', String(action.window)]); return 'focus';
      case 'launch_app': unsupported('X11 app launch is unsupported; start the program from a shell instead.');
      case 'set_window_frame': unsupported('X11 window frame changes are unsupported; use xdotool from a shell instead.');
      case 'invoke_menu': unsupported('X11 menu invocation is unsupported; use screenshots and coordinates.');
      case 'wait': await new Promise((resolve) => setTimeout(resolve, action.ms ?? 100)); return 'local';
      case 'read_clipboard': if (!has('xclip')) unsupported('X11 clipboard access requires xclip.'); clipboard.push((await runOk('xclip', ['-selection', 'clipboard', '-o'])).toString('utf8')); return 'local';
      case 'write_clipboard': if (!has('xclip')) unsupported('X11 clipboard access requires xclip.'); await runOk('xclip', ['-selection', 'clipboard'], action.text); return 'local';
      case 'scroll': {
        const p = point(action.x, action.y); await runOk('xdotool', ['mousemove', String(p.x), String(p.y)]);
        const vertical = action.scroll_y ?? 0; const horizontal = action.scroll_x ?? 0;
        const clicks: Array<[number, string]> = [[vertical, vertical < 0 ? '4' : '5'], [horizontal, horizontal < 0 ? '6' : '7']];
        for (const [delta, key] of clicks) for (let i = 0; i < Math.min(50, Math.abs(Math.round(delta / 120))); i++) await runOk('xdotool', ['click', key]);
        return 'sendinput';
      }
      case 'drag': {
        const [first, ...rest] = action.path; if (!first) return 'sendinput';
        const start = point(first.x, first.y);
        const mouseButton = button(action.button);
        await runOk('xdotool', ['mousemove', String(start.x), String(start.y), 'mousedown', mouseButton]);
        try {
          for (const item of rest) { const p = point(item.x, item.y); await runOk('xdotool', ['mousemove', String(p.x), String(p.y)]); }
        } finally {
          await runOk('xdotool', ['mouseup', mouseButton]);
        }
        return 'sendinput';
      }
    }
  };

  return {
    capabilities: async () => caps(), observe: observe as DesktopDriver['observe'],
    async act(request) {
      if (request.frameId !== undefined && request.frameId !== lastFrame?.id) {
        throw new DesktopError('STALE_FRAME: the X11 screenshot frame is no longer current.');
      }
      if (request.verify) unsupported('X11 verification waits for semantic UI state are unsupported in V1.');
      const clipboard: string[] = []; const routes: Array<'sendinput' | 'focus' | 'local'> = [];
      let completedCount = 0;
      for (let index = 0; index < request.actions.length; index++) {
        const action = request.actions[index]!;
        try {
          routes.push(await actOne(action, clipboard));
          completedCount += 1;
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error);
          throw new DesktopError(
            `PARTIAL_BATCH: completed_count=${completedCount} failed_index=${index}. ${message}`,
            { completedCount, failedIndex: index }
          );
        }
      }
      const screenshot = request.capture ? await capture(request.capture) : null;
      return { cursor: null, clipboard, completedCount, routes, screenshot, verification: null };
    },
    async dispose() {}
  };
}
