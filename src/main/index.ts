/**
 * Main process entry: window, tray, and the security posture for the renderer.
 */

import path from 'node:path';
import { app, BrowserWindow, Menu, Tray, clipboard, dialog, nativeImage, nativeTheme, screen, session, shell } from 'electron';
import { getConfig, initConfigPath, loadConfig } from './config.js';
import { checkForUpdatesInBackground, registerIpc, setGeminiCandidateSetup } from './ipc.js';
import { geminiRoots } from '../shared/gemini-roots.js';
import { isPathIssuer } from './gemini-route.js';
import { GEMINI_SHARED_MOUNTS } from './gemini-path.js';
import { createGeminiSetup } from './gemini-setup.js';
import { geminiSupported } from './platform.js';
import { offerZrokBrowserHandoff } from './gemini-zrok-handoff.js';
import { logError, logInfo, logWarn } from './logger.js';
import { writePerfReadyMarker } from './perf-marker.js';
import { unifiedExecManager } from './codex/manager.js';
import { initSecretsPath } from './secrets.js';
import { flushDurable, initDurableStore } from './durable.js';
import { configureComputerClipboard, stopComputerHelper } from './computer/index.js';
import { setGptJobConfirm } from './gpt-job-tools.js';
import { runShutdownSequence } from './shutdown.js';
import { windowLayoutForWorkArea } from './window-layout.js';
import {
  createWindowActivationGate,
  ownsAppRuntime,
  registerNativeWindowActivation,
  shouldBeginAppBootstrap,
  shouldQuitOnWindowAllClosed
} from './window-lifecycle.js';
import { trayGuidArgsForPlatform, trayImageSpec } from './tray-image.js';
import { browserWindowIconPath } from './window-icon.js';
import { migrateLegacyUserData, resolveCompatibleUserDataPath } from './migration.js';
import { t, type MessageKey } from '../shared/i18n/index.js';
import { passwordStoreForDesktop } from './linux-password-store.js';
import { runtimeProfile } from './runtime/profile.js';
import { createComGuRuntime } from './runtime/runtime.js';
import { currentMachineProfile, initMachineProfile } from './machine/profile.js';
import { createRuntimeControlServer } from './runtime/control.js';
import {
  applySettings as applyConnectionSettings,
  connect as connectConnection,
  disconnect as disconnectConnection,
  getStatus as connectionStatus,
  onStatusChange as onConnectionStatusChange,
  shutdownConnection
} from './connection.js';

const ACTIVE_RUNTIME_PROFILE = runtimeProfile('desktop-app');
const desktopRuntime = createComGuRuntime(ACTIVE_RUNTIME_PROFILE, {
  connect: connectConnection,
  disconnect: disconnectConnection,
  status: connectionStatus,
  subscribe: onConnectionStatusChange,
  shutdown: shutdownConnection
});
configureComputerClipboard({
  readText: () => clipboard.readText(),
  writeText: (text) => clipboard.writeText(text)
});
setGptJobConfirm(async (request, signal) => {
  const answer = await dialog.showMessageBox({
    type: 'warning',
    title: 'ComGu',
    buttons: ['Deny', 'Allow this task'],
    defaultId: 0,
    cancelId: 0,
    message: 'Allow this project task to run in the ComGu Windows sandbox?',
    detail: `${request.root}: ${request.task}\nThis runs the project's existing script only inside the approved Windows sandbox.`,
    ...(signal ? { signal } : {})
  });
  return answer.response === 1;
});

let window: BrowserWindow | null = null;
let geminiSetup: ReturnType<typeof createGeminiSetup> | null = null;
let tray: Tray | null = null;
let quitting = false;
let shutdownStarted = false;
let shutdownComplete = false;
let desktopControlReady = false;

// Ask Electron for GNOME Secret Service explicitly before safeStorage/OSCrypt initialises. A
// user-supplied --password-store remains authoritative, and KDE stays on Electron's native
// KWallet generation detection. ComGu still rejects any resulting v10 ciphertext later.
if (process.platform === 'linux' && !app.commandLine.hasSwitch('password-store')) {
  const store = passwordStoreForDesktop(process.env['XDG_CURRENT_DESKTOP']);
  if (store) app.commandLine.appendSwitch('password-store', store);
}

// Preserve the original Electron userData for upgraded users before Chromium/safeStorage
// initialize. The old directory contains Local State, which owns the OS-encrypted key used to
// decrypt secrets.bin. Clean installs keep Electron's normal ComGu directory.
const defaultUserData = app.getPath('userData');
const compatibleUserData = resolveCompatibleUserDataPath({
  appDataDir: path.dirname(defaultUserData),
  defaultUserDataDir: defaultUserData
});
if (compatibleUserData !== defaultUserData) app.setPath('userData', compatibleUserData);

// One instance only: two copies would fight over the tunnel and the config file.
const hasSingleInstanceLock = app.requestSingleInstanceLock();
if (!hasSingleInstanceLock) {
  // `app.quit()` does not make the rest of this module stop executing. Mark this process as a
  // terminal secondary instance immediately, so neither native activation nor the async bootstrap
  // below can touch shared config/durable state while the primary instance is still running.
  quitting = true;
  app.quit();
}

// Electron's single-instance lock only arbitrates Desktop vs Desktop. The profile control
// channel is the frontend-independent authority shared with the standalone CLI, and is acquired
// before machine/config/secrets/durable initialization. A losing Desktop process therefore never
// reaches mutable ComGu profile bootstrap.
const desktopControlServer = createRuntimeControlServer({
  profileDir: compatibleUserData,
  handlers: {
    status: async () => ({
      runtime: desktopControlReady ? 'running' : 'starting',
      mode: 'desktop',
      machine: currentMachineProfile(),
      connection: desktopRuntime.status()
    }),
    connect: async () => {
      if (!desktopControlReady) throw new Error('Desktop runtime is still starting');
      await desktopRuntime.connect();
    },
    disconnect: async () => {
      if (!desktopControlReady) throw new Error('Desktop runtime is still starting');
      await desktopRuntime.disconnect();
    },
    reload: async () => {
      if (!desktopControlReady) throw new Error('Desktop runtime is still starting');
      await loadConfig();
      await applyConnectionSettings();
    },
    shutdown: async () => {
      setImmediate(() => app.quit());
    }
  }
});
let desktopControlStartError: Error | null = null;
const desktopControlStart = hasSingleInstanceLock
  ? desktopControlServer.start().then(
      () => true,
      (error) => {
        desktopControlStartError = error instanceof Error ? error : new Error(String(error));
        return false;
      }
    )
  : Promise.resolve(false);

function createWindow(): void {
  const layout = windowLayoutForWorkArea(screen.getPrimaryDisplay().workArea);
  const icon = browserWindowIconPath(process.platform, app.isPackaged, process.resourcesPath);
  window = new BrowserWindow({
    ...layout,
    ...(icon ? { icon } : {}),
    fullscreenable: false,
    show: false,
    autoHideMenuBar: true,
    // Painted before the renderer loads, so a dark window never flashes white.
    backgroundColor: getConfig().ui.theme === 'dark' ? '#0e0e11' : '#ffffff',
    title: 'ComGu',
    webPreferences: {
      preload: path.join(__dirname, '../preload/index.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      webviewTag: false,
      // The renderer only ever loads our own local files.
      webSecurity: true
    }
  });

  window.once('ready-to-show', () => {
    // A renderer can finish loading after Cmd+Q has already entered bounded teardown. Never let
    // that late native event make the app visible again while `will-quit` is draining.
    if (!quitting) window?.show();
  });

  // A renderer that fails to load leaves a blank window with no other clue, so
  // record it where the diagnostics panel can show it.
  window.webContents.on('did-finish-load', () => logInfo('window loaded'));
  window.webContents.on('did-fail-load', (_event, code, description) =>
    logError(`window failed to load (${code}): ${description}`)
  );
  // Renderer errors are otherwise invisible from here. Only errors, and only the
  // message text — never anything the page was working with.
  window.webContents.on('console-message', (details) => {
    if (details.level === 'error') logError(`renderer: ${details.message}`);
  });

  // Nothing in this app should ever open a second window or navigate away.
  window.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
  window.webContents.on('will-navigate', (event) => event.preventDefault());
  window.webContents.on('will-redirect', (event) => event.preventDefault());
  window.webContents.on('will-attach-webview', (event) => event.preventDefault());

  window.on('close', (event) => {
    if (!quitting && getConfig().ui.minimizeToTray) {
      event.preventDefault();
      window?.hide();
    }
  });

  // Electron keeps the object after the window is gone, and every member on it throws from
  // then on. Holding that reference made `getWindow()` answer "yes, there is a window" for
  // the rest of the process, so the renderer pushes and the tray's Open both aimed at a
  // corpse. Dropping it is what makes those paths take their existing null branch.
  window.on('closed', () => {
    window = null;
  });

  if (process.env.ELECTRON_RENDERER_URL) {
    void window.loadURL(process.env.ELECTRON_RENDERER_URL);
  } else {
    void window.loadFile(path.join(__dirname, '../renderer/index.html'));
  }
}

function showWindow(): void {
  // Defense in depth for every current or future native activation source. The explicit gate
  // below additionally protects the long pre-window startup interval, while this invariant makes
  // a direct caller harmless once `before-quit` has started.
  if (quitting) return;
  if (!window) {
    createWindow();
    return;
  }
  if (window.isMinimized()) window.restore();
  window.show();
  window.focus();
}

// Electron promises `second-instance` only after its own `ready`, not after our async startup.
// Until CSP/permission handlers and IPC are installed below, a re-launch is only a focus request
// for the initial window that startup is already going to show, so do not construct one early.
const windowActivation = createWindowActivationGate(showWindow);

/** Build the native tray image from encoded PNGs, never platform-dependent bitmap bytes. */
function trayIcon(running: boolean): Electron.NativeImage {
  const spec = trayImageSpec(process.platform, running);
  const [base, ...highDpi] = spec.representations;
  const image = nativeImage.createFromBuffer(base.png, { scaleFactor: base.scaleFactor });
  for (const representation of highDpi) {
    image.addRepresentation({
      scaleFactor: representation.scaleFactor,
      dataURL: `data:image/png;base64,${representation.png.toString('base64')}`
    });
  }
  if (spec.template) image.setTemplateImage(true);
  return image;
}

function refreshTray(): void {
  if (!tray) return;
  const state = desktopRuntime.status().state;
  const locale = getConfig().ui.locale === 'th' ? 'th' : 'en';
  const tr = (key: MessageKey): string => t(locale, key);
  const connected = state === 'connected';
  const offline = state === 'offline';
  // Offline keeps the running icon: the bridge is up, the internet is not.
  const running = connected || offline;
  const label = connected ? tr('status.connected') : offline ? tr('status.offline') : tr('status.notConnected');
  tray.setImage(trayIcon(running));
  tray.setToolTip(`ComGu — ${label}`);
  tray.setContextMenu(
    Menu.buildFromTemplate([
      { label, enabled: false },
      { type: 'separator' },
      { label: tr('tray.open'), click: windowActivation.request },
      {
        label: running ? tr('common.disconnect') : tr('common.connect'),
        click: () => void (running ? desktopRuntime.disconnect() : desktopRuntime.connect())
      },
      { type: 'separator' },
      {
        label: tr('tray.quit'),
        click: () => {
          quitting = true;
          app.quit();
        }
      }
    ])
  );
}

app.on('second-instance', windowActivation.request);

let startupConnection: Promise<void> = Promise.resolve();
const desktopBootstrap = app.whenReady().then(async () => {
  // This guard is intentionally before even app.getPath/init* calls. A secondary instance, or a
  // primary that was told to quit before ready, must never touch the primary's shared userData.
  if (!shouldBeginAppBootstrap(hasSingleInstanceLock, quitting)) return;
  if (!(await desktopControlStart)) {
    logWarn(`profile already owned; Desktop runtime will not start: ${desktopControlStartError?.message ?? 'unknown owner'}`);
    quitting = true;
    app.quit();
    return;
  }
  const userData = app.getPath('userData');
  // Machine identity is non-secret and must exist before any connector metadata is constructed.
  // New/upgraded installs remain on legacy connector names until the user confirms an alias.
  await initMachineProfile(userData);
  if (windowActivation.isDisabled()) return;
  // Changing package/app identity changes Electron's default userData directory. Copy only the
  // two bootstrap files that must exist before their owners initialize; never delete the legacy
  // directory and never decrypt secrets as part of this compatibility migration.
  const legacyUserData = path.join(path.dirname(userData), 'chat-on-steroids');
  if (path.resolve(legacyUserData) !== path.resolve(userData)) {
    try {
      await migrateLegacyUserData({ legacyDir: legacyUserData, destinationDir: userData });
    } catch (error) {
      logWarn(`legacy user-data migration did not complete: ${(error as Error).message}`);
    }
  }
  initConfigPath(userData);
  initSecretsPath(userData);
  initDurableStore(userData);
  await loadConfig();
  if (windowActivation.isDisabled()) return;
  await desktopRuntime.start();
  if (windowActivation.isDisabled()) return;
  desktopControlReady = true;
  // The renderer has its own explicit light/dark palette, so native chrome must follow the same
  // user choice instead of Electron's default `system` theme. On macOS this controls the window
  // frame, application menus and OS dialogs; on Linux/Windows it covers Electron-native UI.
  nativeTheme.themeSource = getConfig().ui.theme;
  // Legacy recordings, browser pairing and worker journals stay untouched for rollback.
  // No restoration, repair, retention or extension mirroring belongs in the lean runtime.

  // Strict CSP for our own page. There is no remote content and no inline script.
  session.defaultSession.webRequest.onHeadersReceived((details, callback) => {
    callback({
      responseHeaders: {
        ...details.responseHeaders,
        'Content-Security-Policy': [
          "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'"
        ]
      }
    });
  });

  // Deny every permission request; the UI needs none of them.
  session.defaultSession.setPermissionRequestHandler((_wc, _permission, callback) => callback(false));

  // From here on a second launch may safely focus/recreate the window: renderer security policy
  // is installed and the renderer's fixed IPC methods already have handlers before it can load.
  if (geminiSupported()) {
    geminiSetup = createGeminiSetup(userData, async (route, purpose, reservation) => {
      if (!window || window.isDestroyed()) return false;
      const owner = window;
      const { roots, capabilities, readOnly, ui } = getConfig();
      const selected = geminiRoots(roots, route.selectedRoot);
      if (!purpose && !selected.length) return false;
      const endpoint = 'Public HTTPS endpoint: ' + route.issuer +
        '\nGemini only: 127.0.0.1:' + route.port;
      const thai = ui.locale === 'th';
      const reserveButton = thai ? 'ยืนยันและสงวนพาธ' : 'Trust and reserve paths';
      const reservationText = reservation === 'shared-root' ? (thai
        ? '\nคุณต้องควบคุม HTTPS สาธารณะนี้และเชื่อถือแอป สคริปต์ และ Service Worker ทั้งหมดบนโดเมนเดียวกัน รวมถึงแอปที่ /. ยืนยันว่าพาธต่อไปนี้และพาธย่อยยังไม่ถูกใช้และสงวนไว้ให้ ComGu เท่านั้น:\n'
        : '\nYou must control this public HTTPS origin and trust all apps, scripts and service workers on it, including the app at /. Confirm these paths and their subpaths are unused and reserved for ComGu only:\n')
        + GEMINI_SHARED_MOUNTS.join('\n') + (thai
          ? '\nComGu ไม่เปลี่ยนแอปที่ / หรือเส้นทางอื่น การสงวนพาธไม่ใช่การอนุญาต OAuth ใน Gemini'
          : '\nComGu does not change the / app or other routes. Reserving paths does not authorize OAuth in Gemini.') : '';
      const publication = reservation === 'zrok' ? (thai
        ? '\nยืนยันว่าคุณควบคุม Reserved Name นี้และใช้แชร์นี้กับ ComGu เท่านั้น ผู้ให้บริการ zrok จัดการ HTTPS และอาจประมวลผลข้อมูลระหว่างส่ง\nเมื่อยืนยัน ComGu จะตรวจผ่าน HTTPS หนึ่งครั้งว่าชื่อนี้ชี้มาที่ ComGu เครื่องนี้ โดยไม่ส่งรหัสหรือข้อมูลโฟลเดอร์ ผลตรวจไม่ได้ยืนยันว่าเบราว์เซอร์เข้าได้หรือ Gemini อนุญาตแล้ว หากตรวจผ่าน หน้าลงชื่อเข้าใช้จะเปิดผ่านอินเทอร์เน็ต แต่การเข้าถึงโฟลเดอร์ยังต้องขออนุญาตผ่าน Gemini\nหากการตรวจเจอหน้าเตือนหรือไม่ผ่าน จะไม่เปิด Gemini หรือบันทึกการตั้งค่าใหม่ ComGu ไม่เปลี่ยน zrok หรือ Tailscale\nหากจับคู่สำเร็จ ComGu จะตรวจที่อยู่เดิมอีกครั้งเมื่อเปิดแอปและใช้การจับคู่เดิมโดยไม่ขอรหัสใหม่ กดหยุดการเชื่อม zrok เพื่อปิดการเชื่อมใหม่อัตโนมัติ'
        : '\nConfirm that you control this Reserved Name and that this share is only for ComGu. The zrok service terminates HTTPS and may process traffic.\nApproval allows one anonymous HTTPS check that this exact name routes to this ComGu listener. That does not verify browser access or Gemini authorization. If it passes, the sign-in endpoint is public; workspace access still requires Gemini authorization.\nIf this check fails or receives a warning, Gemini stays closed and your saved setup stays unchanged. ComGu does not configure zrok or Tailscale.\nAfter pairing, ComGu will check this same address when it starts and reuse the pairing without new credentials. Stop this zrok connection turns off automatic reconnect.')
        : isPathIssuer(route.issuer)
        ? '\nAllow Gemini opens a PUBLIC Tailscale Funnel at /comgu/mcp and two scoped OAuth discovery paths on port 443. Anyone online can reach sign-in. Existing public routes share this origin. Quit or Disconnect removes only routes added by this session. An unexpected exit can leave mappings in Tailscale.'
        : selected[0]?.gemini && new URL(route.issuer).port
        ? '\nAllow Gemini starts its authenticated local listener, then opens a PUBLIC Tailscale Funnel at this exact address or uses an existing matching background route. Anyone online can reach the sign-in endpoint. ComGu stops only its own Funnel on Disconnect or Quit.'
        : '\nThis legacy setup starts only a local listener. An existing public route to this port may expose it. ComGu will not change Tailscale.';
      const list = selected.map(root => {
        const permissions = [
          capabilities.read && 'read', capabilities.search && 'find',
          capabilities.read && capabilities.edit && !readOnly && 'edit'
        ].filter(Boolean).join(', ');
        return '/' + root.name + ' (' + permissions + '): ' + root.path;
      });
      // Keep every folder and access level visible, even for a long selection.
      // A partial sequence of native confirmations never authorizes any folder.
      const pages: string[][] = [[]];
      if (!purpose) {
        for (const line of list) {
          const last = pages[pages.length - 1]!;
          if (last.length && (last.length >= 6 || last.join('\n').length + line.length > 900)) pages.push([line]);
          else last.push(line);
        }
      }
      for (const [i, page] of pages.entries()) {
        const step = pages.length > 1 ? 'Folders (' + (i + 1) + '/' + pages.length + ')\n' : '';
        const result = await dialog.showMessageBox(owner, {
          type: 'warning', defaultId: 0, cancelId: 0,
          buttons: ['Cancel', purpose === 'disconnect' ? 'Disconnect Gemini' :
            purpose === 'repair' ? 'Repair configuration' : i + 1 < pages.length ? 'Next' :
            reservation === 'shared-root' ? reserveButton :
            reservation === 'zrok' ? (thai ? 'อนุญาตตรวจลิงก์และเชื่อม' : 'Allow public-link check and connect') : 'Allow Gemini'],
          message: purpose === 'disconnect' ? 'Revoke this Gemini pairing?' :
            purpose === 'repair' ? 'Replace the invalid Gemini setup file?' :
            reservation === 'shared-root' ? (thai ? 'สงวนเส้นทาง Gemini บน HTTPS เดิมหรือไม่?' : 'Reserve Gemini paths on this public HTTPS origin?') :
            reservation === 'zrok' ? (thai ? 'อนุญาตให้ตรวจลิงก์ zrok และเปิด Gemini หรือไม่?' : 'Check this public zrok link and allow Gemini?') :
            selected.length === 1 ? 'Allow Gemini to use this workspace?' : 'Allow Gemini to use these workspaces?',
          detail: purpose === 'disconnect' ? endpoint + '\nPrimary folder: /' + route.selectedRoot +
            '\nThis revokes Gemini and stops only the Funnel started by ComGu. Other routes and ChatGPT stay unchanged.' :
            purpose === 'repair' ? endpoint + '\nPrimary folder: /' + route.selectedRoot +
            '\nThe previous local file will be preserved as a .bak file. This does not start a listener or create a public route.' :
            step + page.join('\n') + '\n\n' + endpoint + reservationText + publication +
            '\nNo image viewing, terminal, or computer control. ChatGPT permissions stay unchanged.'
        });
        if (result.response !== 1 || window !== owner || owner.isDestroyed()) return false;
      }
      return true;
    }, getConfig, undefined, undefined, undefined, undefined, async (issuer, stillCurrent) => {
      const owner = window;
      if (!owner || owner.isDestroyed()) return;
      const thai = getConfig().ui.locale === 'th';
      await offerZrokBrowserHandoff(issuer,
        async () => await stillCurrent() && window === owner && !owner.isDestroyed(),
        async origin => {
          const { response } = await dialog.showMessageBox(owner, {
            type: 'warning', defaultId: 0, cancelId: 0,
            buttons: thai ? ['ยกเลิก', 'เปิดหน้า zrok'] : ['Cancel', 'Open zrok page'],
            message: thai ? 'zrok แสดงหน้าเตือน ลิงก์นี้ยังไม่ผ่านการตรวจ' : 'zrok showed a warning. The link is not verified.',
            detail: origin + (thai
              ? '\n\nถ้าเป็นแชร์ของคุณและคุณรู้จัก ให้เปิดในเบราว์เซอร์แล้วกด Visit Share บนหน้าของ zrok เอง ห้ามใส่รหัส Gemini บนหน้าเตือน จากนั้นกลับมากดตรวจลิงก์อีกครั้ง การเปิดเบราว์เซอร์ไม่ใช่การยืนยันลิงก์'
              : '\n\nIf you recognize this as your own share, open it in your browser and choose Visit Share on zrok’s own page. Do not enter Gemini credentials on the warning page. Return to ComGu and run Verify again. Opening the browser does not verify the link.')
          });
          return response === 1;
        }, origin => shell.openExternal(origin));
    });
    setGeminiCandidateSetup(geminiSetup);
    void geminiSetup.restoreZrok();
  }
  registerIpc(() => window);
  windowActivation.enable();
  windowActivation.request();
  // macOS `activate` can fire on first launch, so do not wire it at module load where it could
  // create a BrowserWindow before Electron is ready. Once the initial window path is established,
  // Dock activation/re-launch can safely recreate or focus it.
  registerNativeWindowActivation(app, windowActivation.request);

  tray = new Tray(trayIcon(false), ...trayGuidArgsForPlatform());
  tray.on('click', windowActivation.request);
  refreshTray();
  desktopRuntime.subscribe(refreshTray);

  logInfo('app started');
  void writePerfReadyMarker(process.env).catch((error) =>
    logError(`performance ready marker failed: ${error instanceof Error ? error.message : String(error)}`)
  );

  // Policy B: learn whether an update exists once per launch, but never make startup wait
  // for GitHub and never download or launch an installer without a later explicit user action.
  void checkForUpdatesInBackground();

  if (getConfig().ui.autoConnect) {
    startupConnection = desktopRuntime.connect();
    void startupConnection.catch(() => logError('desktop startup connection failed'));
  }
});
// The shutdown fence also observes this result. Handle a boot failure during normal use.
void desktopBootstrap.catch(() => logError('desktop startup failed'));

app.on('before-quit', () => {
  if (!ownsAppRuntime(hasSingleInstanceLock)) return;
  quitting = true;
  desktopControlReady = false;
  // From this point `will-quit` owns a bounded teardown. A Dock click/relaunch arriving while
  // that sequence drains must not recreate or reveal a window after the tray has disappeared.
  windowActivation.disable();
});

app.on('window-all-closed', () => {
  if (!ownsAppRuntime(hasSingleInstanceLock)) return;
  // macOS convention: closing the last window is not quitting the application. The Dock/menu
  // bar stay alive and `activate` recreates it. Windows/Linux retain the explicit close-to-tray
  // preference; Cmd+Q / app.quit bypasses this event and still enters the shutdown sequence.
  if (shouldQuitOnWindowAllClosed(process.platform, getConfig().ui.minimizeToTray)) app.quit();
});

app.on('will-quit', (event) => {
  // A secondary instance called app.quit() only to get out of the primary's way. It must be
  // allowed to exit normally: preventing that quit and flushing/stopping the primary's shared
  // stores from a process that never initialized or owns them is both a hang and data race.
  if (!ownsAppRuntime(hasSingleInstanceLock)) return;
  if (shutdownComplete) return;
  event.preventDefault();
  if (shutdownStarted) return;
  shutdownStarted = true;
  tray?.destroy();
  tray = null;

  // Stop local control admission now, but retain the owner lease through all cleanup.
  const controlDrained = Promise.all([
    desktopBootstrap.catch(() => undefined),
    desktopControlServer.quiesce()
  ]);
  void controlDrained.catch(() => undefined);
  const writers: Promise<unknown>[] = [];
  const afterControl = (...work: Array<() => Promise<unknown>>): Promise<unknown>[] => {
    // Preserve ordering even if the shutdown budget stopped waiting for an earlier phase.
    const preceding = Promise.allSettled(writers);
    const tasks = work.map((operation) => controlDrained.then(() => preceding).then(operation));
    writers.push(...tasks);
    return tasks;
  };

  void runShutdownSequence(
    [
      // Stop admission and allow the MCP endpoint's 30s drain before process cleanup.
      { name: 'admission/drain', budgetMs: 40_000, run: () => afterControl(
        () => desktopRuntime.shutdown(), () => geminiSetup?.close() ?? Promise.resolve()
      ) },
      // Phase 2: only after request handlers are done may their owned child processes go.
      {
        name: 'process cleanup',
        budgetMs: 15_000,
        run: () => afterControl(() => unifiedExecManager.terminateAllProcesses(), () => stopComputerHelper())
      },
      { name: 'durable flush', budgetMs: 10_000, run: () => afterControl(() => flushDurable()) },
      // Release frontend-independent profile ownership only after every mutable writer is done.
      // Otherwise a CLI could acquire the same profile while Desktop is still flushing state.
      {
        name: 'profile ownership release',
        budgetMs: 5_000,
        run: () => [controlDrained.then(async () => {
          // Timed-out phases may still be active. If they outlast the final budget,
          // forced process exit keeps the generation held until the owner is dead.
          await Promise.allSettled([startupConnection, ...writers]);
          if (shutdownComplete) return;
          await desktopControlServer.close();
        })]
      }
    ],
    {
      info: logInfo,
      warn: logWarn,
      error: logError,
      // Not `app.quit()`. See the note on ShutdownHooks.exit: a quit raised from the
      // continuation that ends this sequence is dropped by Electron, and the app is left
      // running with nothing to click and the single-instance lock still held.
      exit: () => {
        shutdownComplete = true;
        app.exit(0);
      }
    }
  );
});

// Belt and braces: no web contents anywhere in this app may open a window or
// navigate. External links go through the vetted allowlist in ipc.ts instead.
app.on('web-contents-created', (_event, contents) => {
  contents.setWindowOpenHandler(() => ({ action: 'deny' }));
  contents.on('will-navigate', (event) => event.preventDefault());
  contents.on('will-redirect', (event) => event.preventDefault());
});
