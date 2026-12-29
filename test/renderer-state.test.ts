import { promises as fs } from 'node:fs';
import path from 'node:path';
import { JSDOM } from 'jsdom';
import { afterEach, expect, it, vi } from 'vitest';
import { DEFAULT_GOAL_SYSTEM_PROMPT } from '../src/shared/goal.js';
import { t } from '../src/shared/i18n/index.js';
import type { LogEntry } from '../src/shared/types.js';

let dom: JSDOM | null = null;
afterEach(() => {
  dom?.window.close();
  dom = null;
  vi.resetModules();
});

it('does not overwrite a focused dirty settings field on an unsolicited state push', async () => {
  const html = await fs.readFile(path.join(process.cwd(), 'src', 'renderer', 'index.html'), 'utf8');
  dom = new JSDOM(html, { url: 'https://local.test/', pretendToBeVisual: true });
  const w = dom.window;
  Object.assign(globalThis, {
    window: w,
    document: w.document,
    HTMLElement: w.HTMLElement,
    Element: w.Element,
    Node: w.Node,
    DocumentFragment: w.DocumentFragment,
    HTMLInputElement: w.HTMLInputElement,
    HTMLSelectElement: w.HTMLSelectElement,
    HTMLTextAreaElement: w.HTMLTextAreaElement,
    HTMLButtonElement: w.HTMLButtonElement
  });
  if (!(w.HTMLElement.prototype as any).scrollIntoView) (w.HTMLElement.prototype as any).scrollIntoView = () => {};

  let stateListener: (state: any) => void = () => undefined;
  const baseConfig = {
    roots: [{ name: 'repo', path: 'C:\\repo' }],
    readOnly: true,
    capabilities: {
      browse: true, search: true, read: true, metadata: true,
      create: false, edit: false, move: false, deleteFile: false, command: false,
      screen: false, control: false, clipboardRead: false, clipboardWrite: false
    },
    tunnel: { kind: 'openai', tunnelId: 'tunnel_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', desktopTunnelId: '', binaryPath: '' },
    ui: { minimizeToTray: true, autoConnect: false, privacyScreenshots: false, theme: 'light', locale: 'en' as const },
    sessions: { record: true, retainDays: 30, advisoryTokens: 300000, limitTokens: 400000 },
    compaction: { auto: true, autoTokens: 300000 },
    multiAgent: { enabled: false, maxWorkers: 2 },
    goal: {
      enabled: false,
      model: 'deepseek/deepseek-v4-flash',
      reasoning: 'default' as const,
      prompt: DEFAULT_GOAL_SYSTEM_PROMPT
    }
  };
  const state = {
    config: baseConfig,
    status: { state: 'disconnected', detail: '', publicUrl: null, localUrl: null, handshakeAt: null, lastRequestAt: null, lastToolCallAt: null, health: null, surfaces: [] },
    hasApiKey: false,
    hasGoalKey: false,
    resolvedBinary: null,
    bundledTunnelVersion: null,
    bridge: { running: true, port: 8765, paired: false, present: false, lastSeenAt: null }
  };
  const ok = (data: any) => Promise.resolve({ ok: true, data });
  const api: any = new Proxy({
    getState: () => ok(state),
    getLog: () => ok([]),
    getSwarm: () => ok({ running: false, runId: null, agents: [], maxWorkers: 2, pendingReports: 0 }),
    onStateChanged: (fn: any) => { stateListener = fn; return () => undefined; },
    onLogEntry: () => () => undefined,
    onSwarmChanged: () => () => undefined,
    onSessionChanged: () => () => undefined,
    listSessions: () => ok({ sessions: [], activeId: null, pressure: [] })
  }, { get(target, prop) { if (prop in target) return (target as any)[prop]; return (..._args: any[]) => ok(null); } });
  Object.defineProperty(w, 'api', { value: api, configurable: true });

  await import('../src/renderer/main.js');
  await new Promise((resolve) => setTimeout(resolve, 0));

  const field = w.document.getElementById('tunnelId') as HTMLInputElement;
  expect(field.value).toBe(baseConfig.tunnel.tunnelId);
  field.focus();
  field.value = 'tunnel_USER_IS_STILL_TYPING';

  stateListener(structuredClone(state));

  expect(w.document.activeElement).toBe(field);
  expect(field.value).toBe('tunnel_USER_IS_STILL_TYPING');

  expect(w.document.querySelector('#homeMaEnabled, #autoCompactTokens, #goalPrompt')).toBeNull();

  // Locale is a normal persisted UI setting. A focused select is user intent just like a
  // focused text field: an unrelated state push must not snap it back underneath the user.
  const locale = w.document.getElementById('localeSelect') as HTMLSelectElement;
  locale.focus();
  locale.value = 'th';
  stateListener(structuredClone(state));
  expect(w.document.activeElement).toBe(locale);
  expect(locale.value).toBe('th');

  // Once it is no longer dirty/focused, the app state is authoritative and switching locale
  // must repaint the already-open renderer without a reload.
  locale.blur();
  const thaiState = structuredClone(state) as any;
  thaiState.config.ui.locale = 'th';
  thaiState.status.state = 'connected';
  stateListener(thaiState);
  expect(locale.value).toBe('th');
  expect(w.document.documentElement.lang).toBe('th');
  expect(w.document.getElementById('liveState')!.textContent).toBe(t('th', 'status.connected'));
  expect(w.document.querySelector('[data-panel="home"] h2')!.textContent).toContain(t('th', 'home.permissions'));
  expect(w.document.querySelector('[data-step="folder"] h3')!.textContent).toBe(t('th', 'setup.pickFolder'));
  expect(w.document.querySelector('[data-panel="chat"]')).toBeNull();
  expect(w.document.querySelector('[data-panel="activity"] h2')!.textContent).toContain(t('th', 'activity.title'));
  const readGroup = w.document.querySelector('[data-group="read"]')!;
  const runGroup = w.document.querySelector('[data-group="run"]')!;
  expect(readGroup.querySelector('.perm-main b')!.textContent).toBe(t('th', 'permissions.lookFiles.title'));
  expect(runGroup.querySelector('.perm-main b')!.textContent).toBe(t('th', 'permissions.command.title'));
  expect(runGroup.textContent).toContain(t('th', 'permissions.cap.command.label'));
  expect(runGroup.textContent).toContain(t('th', 'permissions.cap.command.detail'));
  expect(readGroup.querySelector('.group-count')!.textContent).toBe(t('th', 'permissions.enabledCount', { count: 4 }));
  expect(w.document.getElementById('connectLabel')!.textContent).toBe(t('th', 'common.disconnect'));
  expect(w.document.getElementById('wizFolders')!.textContent).toContain('/repo');

  const englishState = structuredClone(state) as any;
  englishState.config.ui.locale = 'en';
  englishState.status.state = 'connected';
  stateListener(englishState);
  expect(locale.value).toBe('en');
  expect(w.document.documentElement.lang).toBe('en');
  expect(w.document.getElementById('liveState')!.textContent).toBe('Connected');

  // The health card reports the live surface projection rather than a hand-maintained
  // denominator. Tool consolidation/additions should never leave the UI saying "of 9"
  // when nine is no longer the product's actual maximum.
  const withTools = structuredClone(state) as any;
  withTools.status.surfaces = [
    {
      id: 'core', connectorName: 'Core', description: '', cardSummary: '', optional: false,
      available: true, localUrl: null, publicUrl: null, tools: ['read', 'apply_patch'],
      state: 'off', detail: '', lastRequestAt: null, lastToolCallAt: null
    },
    {
      id: 'desktop', connectorName: 'Desktop', description: '', cardSummary: '', optional: true,
      available: true, localUrl: null, publicUrl: null, tools: ['observe'],
      state: 'off', detail: '', lastRequestAt: null, lastToolCallAt: null
    }
  ];
  stateListener(withTools);
  expect(w.document.getElementById('facts')!.textContent).toContain('3 available');
  expect(w.document.getElementById('facts')!.textContent).not.toContain('of 9');

  const withCanonicalHealth = structuredClone(withTools) as any;
  withCanonicalHealth.systemHealth = [
    { id: 'desktop', state: 'healthy', detail: 'Desktop runtime is running.' },
    { id: 'mcp-core', state: 'healthy', detail: 'Core live.' },
    { id: 'tunnel', state: 'degraded', detail: 'Offline.' },
  ];
  stateListener(withCanonicalHealth);
  const healthFacts = w.document.getElementById('facts')!.textContent!;
  expect(healthFacts).toContain('Desktop');
  expect(healthFacts).toContain('healthy');
  expect(healthFacts).toContain('degraded');
  expect(healthFacts).not.toContain('Extension');
  expect(healthFacts).not.toContain('Workers');
});

it('serializes settings intent so rapid toggles and later UI changes cannot undo each other', async () => {
  const html = await fs.readFile(path.join(process.cwd(), 'src', 'renderer', 'index.html'), 'utf8');
  dom = new JSDOM(html, { url: 'https://local.test/', pretendToBeVisual: true });
  const w = dom.window;
  Object.assign(globalThis, {
    window: w,
    document: w.document,
    HTMLElement: w.HTMLElement,
    Element: w.Element,
    Node: w.Node,
    DocumentFragment: w.DocumentFragment,
    HTMLInputElement: w.HTMLInputElement,
    HTMLSelectElement: w.HTMLSelectElement,
    HTMLTextAreaElement: w.HTMLTextAreaElement,
    HTMLButtonElement: w.HTMLButtonElement
  });
  if (!(w.HTMLElement.prototype as any).scrollIntoView) (w.HTMLElement.prototype as any).scrollIntoView = () => {};

  const baseConfig = {
    roots: [{ name: 'repo', path: 'C:\\repo' }],
    readOnly: false,
    capabilities: {
      browse: true, search: true, read: true, metadata: true,
      create: true, edit: true, move: true, deleteFile: true, command: true,
      screen: true, control: true, clipboardRead: true, clipboardWrite: true
    },
    tunnel: { kind: 'openai', tunnelId: 'tunnel_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', desktopTunnelId: '', binaryPath: '' },
    ui: {
      minimizeToTray: true,
      autoConnect: false,
      privacyScreenshots: false,
      theme: 'light' as 'light' | 'dark',
      locale: 'en' as 'en' | 'th'
    },
    sessions: { record: true, retainDays: 30, advisoryTokens: 300000, limitTokens: 400000 },
    compaction: { auto: true, autoTokens: 300000 },
    multiAgent: { enabled: false, maxWorkers: 2 },
    goal: {
      enabled: false,
      model: 'deepseek/deepseek-v4-flash',
      reasoning: 'default' as const,
      prompt: DEFAULT_GOAL_SYSTEM_PROMPT
    }
  };
  const appState = (config: typeof baseConfig) => ({
    config,
    status: { state: 'disconnected', detail: '', publicUrl: null, localUrl: null, handshakeAt: null, lastRequestAt: null, lastToolCallAt: null, health: null, surfaces: [] },
    hasApiKey: false,
    hasGoalKey: false,
    resolvedBinary: null,
    bundledTunnelVersion: null,
    bridge: { running: true, port: 8765, paired: false, present: false, lastSeenAt: null }
  });
  let current = appState(baseConfig);
  const calls: any[] = [];
  const pending: Array<(reply: any) => void> = [];
  const ok = (data: any) => Promise.resolve({ ok: true as const, data });
  const saveSettings = (patch: any) => {
    calls.push(structuredClone(patch));
    return new Promise<any>((resolve) => pending.push(resolve));
  };
  const api: any = new Proxy({
    getState: () => ok(current),
    getLog: () => ok([]),
    getSwarm: () => ok({ running: false, runId: null, agents: [], maxWorkers: 2, pendingReports: 0 }),
    saveSettings,
    onStateChanged: () => () => undefined,
    onLogEntry: () => () => undefined,
    onSwarmChanged: () => () => undefined,
    onSessionChanged: () => () => undefined,
    listSessions: () => ok({ sessions: [], activeId: null, pressure: [] })
  }, { get(target, prop) { if (prop in target) return (target as any)[prop]; return (..._args: any[]) => ok(null); } });
  Object.defineProperty(w, 'api', { value: api, configurable: true });

  await import('../src/renderer/main.js');
  await new Promise((resolve) => setTimeout(resolve, 0));

  // First save toggles a value that has no form control of its own. Keep the IPC unresolved,
  // matching a real save that is waiting for bridge/tunnel lifecycle work in the main process.
  (w.document.getElementById('readOnlyBtn') as HTMLButtonElement).click();
  await vi.waitFor(() => expect(calls).toHaveLength(1));
  expect(calls[0].readOnly).toBe(true);

  // A second click before the first acknowledgement means "back off". The old handler derived
  // both clicks from state.config.readOnly=false, so both snapshots requested true and the two
  // clicks behaved like one.
  (w.document.getElementById('readOnlyBtn') as HTMLButtonElement).click();

  // While both are queued, change an unrelated checkbox. It must inherit the latest requested
  // read-only intent rather than the stale acknowledged state.
  const auto = w.document.getElementById('autoConnect') as HTMLInputElement;
  auto.checked = true;
  auto.dispatchEvent(new w.Event('change', { bubbles: true }));
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(calls).toHaveLength(1);

  current = appState({ ...baseConfig, readOnly: true });
  pending.shift()!({ ok: true, data: current });
  await vi.waitFor(() => expect(calls).toHaveLength(2));
  expect(calls[1].readOnly).toBe(false);
  expect(calls[1].ui.autoConnect).toBe(false);

  current = appState({ ...baseConfig, readOnly: false });
  pending.shift()!({ ok: true, data: current });
  await vi.waitFor(() => expect(calls).toHaveLength(3));
  expect(calls[2].readOnly).toBe(false);
  expect(calls[2].ui.autoConnect).toBe(true);

  current = appState({ ...baseConfig, readOnly: false, ui: { ...baseConfig.ui, autoConnect: true } });
  pending.shift()!({ ok: true, data: current });
  await new Promise((resolve) => setTimeout(resolve, 0));

  // Theme has the same no-form-control shape. Two rapid clicks must request dark then light,
  // even though the first dark save has not answered yet.
  const theme = w.document.getElementById('themeBtn') as HTMLButtonElement;
  theme.click();
  await vi.waitFor(() => expect(calls).toHaveLength(4));
  expect(calls[3].ui.theme).toBe('dark');
  theme.click();
  expect(calls).toHaveLength(4);

  current = appState({ ...baseConfig, readOnly: false, ui: { ...baseConfig.ui, autoConnect: true, theme: 'dark' } });
  pending.shift()!({ ok: true, data: current });
  await vi.waitFor(() => expect(calls).toHaveLength(5));
  expect(calls[4].ui.theme).toBe('light');

  current = appState({ ...baseConfig, readOnly: false, ui: { ...baseConfig.ui, autoConnect: true, theme: 'light' } });
  pending.shift()!({ ok: true, data: current });
  await new Promise((resolve) => setTimeout(resolve, 0));
});

interface DesktopMount {
  window: JSDOM['window'];
  calls: any[];
  keys: Array<{ method: string; value: string }>;
  push(state: any): void;
  state: any;
}

async function mountDesktop(
  overrides: Record<string, unknown> = {},
  apiOverrides: Record<string, (...args: any[]) => any> = {}
): Promise<DesktopMount> {
  const html = await fs.readFile(path.join(process.cwd(), 'src', 'renderer', 'index.html'), 'utf8');
  dom = new JSDOM(html, { url: 'https://local.test/', pretendToBeVisual: true });
  const w = dom.window;
  Object.assign(globalThis, {
    window: w,
    document: w.document,
    HTMLElement: w.HTMLElement,
    Element: w.Element,
    Node: w.Node,
    DocumentFragment: w.DocumentFragment,
    HTMLInputElement: w.HTMLInputElement,
    HTMLSelectElement: w.HTMLSelectElement,
    HTMLTextAreaElement: w.HTMLTextAreaElement,
    HTMLButtonElement: w.HTMLButtonElement
  });
  if (!(w.HTMLElement.prototype as any).scrollIntoView) (w.HTMLElement.prototype as any).scrollIntoView = () => {};

  const config = {
    roots: [{ name: 'repo', path: 'C:\\repo' }],
    readOnly: false,
    capabilities: {
      browse: true, search: true, read: true, metadata: true,
      create: true, edit: true, move: true, deleteFile: true, command: true,
      screen: true, control: true, clipboardRead: true, clipboardWrite: true
    },
    tunnel: { kind: 'openai', tunnelId: 'tunnel_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', desktopTunnelId: '', binaryPath: '' },
    ui: { minimizeToTray: true, autoConnect: false, privacyScreenshots: false, theme: 'light' as const, locale: 'en' as const },
    sessions: { record: true, retainDays: 30, advisoryTokens: 300000, limitTokens: 400000 },
    compaction: { auto: true, autoTokens: 300000 },
    multiAgent: { enabled: false, maxWorkers: 2 },
    goal: {
      enabled: false,
      model: 'deepseek/deepseek-v4-flash',
      reasoning: 'default' as const,
      prompt: DEFAULT_GOAL_SYSTEM_PROMPT
    }
  };
  const state: any = {
    config,
    status: { state: 'disconnected', detail: '', publicUrl: null, localUrl: null, handshakeAt: null, lastRequestAt: null, lastToolCallAt: null, health: null, surfaces: [] },
    hasApiKey: false,
    hasGoalKey: false,
    storedCredentialsUnreadable: false,
    storedCredentialsAccessFailed: false,
    resolvedBinary: null,
    bundledTunnelVersion: null,
    bridge: { running: true, port: 8765, paired: false, present: false, lastSeenAt: null },
    ...overrides
  };
  let listener: (next: any) => void = () => undefined;
  const calls: any[] = [];
  const keys: Array<{ method: string; value: string }> = [];
  const ok = (data: any) => Promise.resolve({ ok: true as const, data });
  const api: any = new Proxy(
    {
      getState: () => ok(state),
      getLog: () => ok([]),
      onStateChanged: (fn: any) => {
        listener = fn;
        return () => undefined;
      },
      onLogEntry: () => () => undefined,
      // Answers with the config it just stored, the way the real handler does. The panel
      // paints from the app's answer rather than from what it just clicked, so a fake that
      // replied with the old config would be testing a revert.
      saveSettings: (patch: any) => {
        calls.push(structuredClone(patch));
        state.config = { ...state.config, ...structuredClone(patch) };
        return ok(state);
      },
      setApiKey: (value: string) => {
        keys.push({ method: 'setApiKey', value });
        return ok(state);
      },
      ...apiOverrides
    },
    {
      get(target, prop) {
        if (prop in target) return (target as any)[prop];
        return (..._args: any[]) => ok(null);
      }
    }
  );
  Object.defineProperty(w, 'api', { value: api, configurable: true });
  await import('../src/renderer/main.js');
  await new Promise((resolve) => setTimeout(resolve, 0));
  return { window: w, calls, keys, state, push: (next) => listener(next) };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

it('does not request history, pairing or workers when restoring old settings', async () => {
  const removed = vi.fn(() => Promise.resolve({ ok: true, data: null }));
  const mounted = await mountDesktop({}, {
    getExtensionPairing: removed,
    getSwarm: removed,
    listSessions: removed,
    getBrowserFamilies: removed,
    getPendingChatWorkspaces: removed
  });
  const legacy = structuredClone(mounted.state);
  legacy.config.sessions.record = true;
  legacy.config.multiAgent.enabled = true;
  legacy.config.goal.enabled = true;
  mounted.push(legacy);
  const doc = mounted.window.document;
  for (const tab of doc.querySelectorAll<HTMLButtonElement>('[data-tab]')) tab.click();
  await settle();
  expect(removed).not.toHaveBeenCalled();
  expect(doc.querySelector('[data-tab="chat"], [data-step="browser"], #chatWorkspaceFallback, #bridgeDownload, #goalKey, #homeMaEnabled')).toBeNull();
  expect(doc.getElementById('geminiCandidateSetup')).not.toBeNull();
  expect(doc.getElementById('commandSandboxPrepare')).not.toBeNull();
});

it('keeps the ordinary shell warning visible regardless of sandbox readiness or locale', async () => {
  const mounted = await mountDesktop();
  const doc = mounted.window.document;
  for (const locale of ['en', 'th'] as const) {
    const next = structuredClone(mounted.state);
    next.config.ui.locale = locale;
    for (const status of [
      undefined,
      { available: true, backend: 'MXC', hostPreparation: { required: false } },
      { available: false, reason: 'unsupported_platform', hostPreparation: { required: false } }
    ]) {
      next.commandSandbox = status;
      mounted.push(next);
      const scope = doc.querySelector('.command-sandbox #commandSandboxScope')?.textContent;
      expect(scope).toMatch(locale === 'en' ? /local user.*outside approved folders/i : /สิทธิ์บัญชี.*นอกโฟลเดอร์ที่อนุญาต/);
      expect(scope).toContain('ChatGPT');
      expect(scope).toContain('WorkspaceScope');
      expect(doc.querySelector('[data-group="run"] .tool em')?.textContent).toBe(scope);
      expect(doc.getElementById('commandSandboxState')?.textContent).toContain('Run');
      expect((doc.getElementById('commandSandboxPrepare') as HTMLButtonElement).hidden).toBe(true);
    }
  }
});

it('keeps Run scope selection out of the UI and exposes explicit sandbox preparation', async () => {
  let prepares = 0;
  const mounted = await mountDesktop(
    {
      commandSandbox: {
        available: false,
        filesystemConfinement: 'unavailable',
        backend: null,
        reason: 'windows_host_preparation_required',
        hostPreparation: { required: true, steps: ['prepare-system-drive'] }
      }
    },
    {
      prepareCommandSandbox: () => {
        prepares += 1;
        return Promise.resolve({ ok: true, data: mounted.state });
      }
    }
  );
  const doc = mounted.window.document;
  (doc.querySelector('[data-tab="setup"]') as HTMLButtonElement).click();
  await settle();
  await settle();

  expect(doc.getElementById('runPrimaryRoot')).toBeNull();
  expect(doc.getElementById('runSharedRoots')).toBeNull();
  expect(doc.getElementById('commandSandboxState')!.textContent).toMatch(/unavailable|not ready|fail closed/i);
  expect(doc.getElementById('commandSandboxState')!.textContent).not.toContain('windows_host_preparation_required');
  const prepare = doc.getElementById('commandSandboxPrepare') as HTMLButtonElement;
  expect(prepare.hidden).toBe(false);
  expect(prepare.getAttribute('aria-describedby')).toContain('commandSandboxScope');

  prepare.click();
  await settle();
  expect(prepares).toBe(1);
});

it('preserves Windows-only Desktop permissions when saving unrelated settings on Linux', async () => {
  const mounted = await mountDesktop({
    platform: { family: 'linux', name: 'Linux', desktopAutomation: false }
  });
  const w = mounted.window;

  const desktopGroup = w.document.querySelector<HTMLElement>('[data-group="desktop"]')!;
  expect(desktopGroup.hidden).toBe(true);

  const autoConnect = w.document.getElementById('autoConnect') as HTMLInputElement;
  autoConnect.checked = true;
  autoConnect.dispatchEvent(new w.Event('change', { bubbles: true }));
  await settle();

  expect(mounted.calls).toHaveLength(1);
  expect(mounted.calls[0].ui.autoConnect).toBe(true);
  expect(mounted.calls[0].capabilities).toMatchObject({
    screen: true,
    control: true,
    clipboardRead: true,
    clipboardWrite: true
  });
});

it('uses native menu-bar/Dock wording on macOS instead of Windows tray copy', async () => {
  const mounted = await mountDesktop({
    platform: { family: 'macos', name: 'macOS', desktopAutomation: false }
  });
  const doc = mounted.window.document;

  expect(doc.getElementById('backgroundRunningCopy')!.textContent).toContain('menu bar and Dock');
  expect(doc.getElementById('backgroundRunningCopy')!.textContent).not.toContain('tray');
  expect(doc.getElementById('minimizeToTrayCopy')!.textContent).toBe('Hide the window to the menu bar when closed');
});

it('surfaces the existing root rename API in the folder row', async () => {
  const renames: Array<[string, string]> = [];
  const mounted = await mountDesktop({}, {
    renameRoot: (name: string, newName: string) => {
      renames.push([name, newName]);
      return Promise.resolve({ ok: false, error: 'test stops before mutation' });
    }
  });
  const doc = mounted.window.document;
  const button = doc.querySelector<HTMLButtonElement>('.root button[title="Rename /repo"]');
  expect(button).not.toBeNull();

  button!.click();
  const input = doc.querySelector<HTMLInputElement>('.root .root-rename')!;
  input.value = 'New-Repo';
  input.dispatchEvent(new mounted.window.KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
  await settle();

  expect(renames).toEqual([['repo', 'new-repo']]);
});

it('toggles folder authority from the Home row and repaints only from the main-process reply', async () => {
  const writes: Array<[string, boolean]> = [];
  let mountedState: any;
  const mounted = await mountDesktop(
    {
      config: {
        roots: [{ name: 'repo', path: 'C:\\repo', enabled: true }],
        readOnly: false,
        capabilities: { browse: true, search: true, read: true, metadata: true, create: true, edit: true, move: true, deleteFile: true, command: true, screen: true, control: true, clipboardRead: true, clipboardWrite: true },
        tunnel: { kind: 'openai', tunnelId: 'tunnel_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', desktopTunnelId: '', binaryPath: '' },
        ui: { minimizeToTray: true, autoConnect: false, privacyScreenshots: false, theme: 'light', locale: 'en' },
        sessions: { record: true, retainDays: 30, advisoryTokens: 300000, limitTokens: 400000 },
        compaction: { auto: true, autoTokens: 300000 },
        multiAgent: { enabled: false, maxWorkers: 2 },
        goal: { enabled: false, model: 'deepseek/deepseek-v4-flash', reasoning: 'default', prompt: DEFAULT_GOAL_SYSTEM_PROMPT }
      }
    },
    {
      setRootEnabled: (name: string, enabled: boolean) => {
        writes.push([name, enabled]);
        mountedState.config.roots = mountedState.config.roots.map((root: any) =>
          root.name === name ? { ...root, enabled } : root
        );
        return Promise.resolve({ ok: true, data: structuredClone(mountedState) });
      }
    }
  );
  mountedState = mounted.state;
  const doc = mounted.window.document;
  const toggle = doc.querySelector<HTMLInputElement>('.root .sw input.root-enabled-toggle');
  expect(toggle).not.toBeNull();
  expect(toggle!.checked).toBe(true);
  expect(toggle!.nextElementSibling?.tagName).toBe('I');

  toggle!.checked = false;
  toggle!.dispatchEvent(new mounted.window.Event('change', { bubbles: true }));
  await settle();

  expect(writes).toEqual([['repo', false]]);
  expect(doc.querySelector<HTMLInputElement>('.root .sw input.root-enabled-toggle')!.checked).toBe(false);
});

it('offers one unified Gemini toggle and independent GPT control on Windows and Linux', async () => {
  const writes: object[] = [];
  let remote: any;
  const mounted = await mountDesktop({ platform: { family: 'windows', desktopAutomation: true } }, {
    getGeminiCandidateSetup: async () => ({ ok: true, data: { state: 'missing', configPath: 'fixture' } }),
    setRootProviders: async (root: object, patch: object) => {
      writes.push(patch);
      remote.config.roots = [{ ...root, ...patch }];
      return { ok: true, data: structuredClone(remote) };
    }
  });
  remote = structuredClone(mounted.state);
  const doc = mounted.window.document;
  const control = (name: string) => doc.querySelector<HTMLInputElement>('.root-' + name)!;
  expect(doc.getElementById('addGeminiFolder')!.hidden).toBe(false);
  expect(control('enabled-toggle').checked).toBe(true);
  expect(control('gemini-toggle').checked).toBe(false);
  expect(control('gemini-edit-toggle')).toBeNull();
  control('gemini-toggle').click();
  await settle();
  expect(writes).toEqual([{ gemini: 'edit' }]);
  control('enabled-toggle').click();
  await settle();
  expect(writes.at(-1)).toEqual({ enabled: false });
  expect(control('gemini-toggle').checked).toBe(true);
  expect(doc.getElementById('wizFolders')!.textContent).not.toContain('/repo');
  control('gemini-toggle').click();
  await settle();
  expect(writes.at(-1)).toEqual({ gemini: 'off' });
  control('use-both').click();
  await settle();
  expect(writes.at(-1)).toEqual({ enabled: true, gemini: 'edit' });
  remote.platform.family = 'linux';
  mounted.push(structuredClone(remote));
  expect(doc.getElementById('addGeminiFolder')!.hidden).toBe(false);
  expect(control('gemini-toggle')).not.toBeNull();
  remote.platform.family = 'macos';
  mounted.push(structuredClone(remote));
  expect(doc.getElementById('addGeminiFolder')!.hidden).toBe(true);
  expect(control('gemini-toggle')).toBeNull();
});

it('preserves an in-progress root rename across unrelated state pushes and cancels it if the root disappears', async () => {
  const renames: Array<[string, string]> = [];
  const mounted = await mountDesktop({}, {
    renameRoot: (name: string, newName: string) => {
      renames.push([name, newName]);
      return Promise.resolve({ ok: false, error: 'rename failed for retry test' });
    }
  });
  const doc = mounted.window.document;
  doc.querySelector<HTMLButtonElement>('.root button[title="Rename /repo"]')!.click();

  const original = doc.querySelector<HTMLInputElement>('.root .root-rename')!;
  original.value = 'new-name';
  original.setSelectionRange(3, 7);

  const unrelated = structuredClone(mounted.state) as any;
  unrelated.status.detail = 'unrelated live status push';
  mounted.push(unrelated);

  const preserved = doc.querySelector<HTMLInputElement>('.root .root-rename')!;
  expect(preserved).not.toBeNull();
  expect(doc.activeElement).toBe(preserved);
  expect(preserved.value).toBe('new-name');
  expect(preserved.selectionStart).toBe(3);
  expect(preserved.selectionEnd).toBe(7);

  preserved.dispatchEvent(new mounted.window.KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
  await settle();
  expect(renames).toEqual([['repo', 'new-name']]);
  const retry = doc.querySelector<HTMLInputElement>('.root .root-rename')!;
  expect(retry.value).toBe('new-name');
  retry.dispatchEvent(new mounted.window.KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
  await settle();
  expect(renames).toEqual([['repo', 'new-name'], ['repo', 'new-name']]);

  const escape = doc.querySelector<HTMLInputElement>('.root .root-rename')!;
  escape.dispatchEvent(new mounted.window.KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
  expect(doc.querySelector('.root-rename')).toBeNull();

  doc.querySelector<HTMLButtonElement>('.root button[title="Rename /repo"]')!.click();
  expect(doc.querySelector('.root-rename')).not.toBeNull();

  const removed = structuredClone(unrelated) as any;
  removed.config.roots = [];
  mounted.push(removed);
  expect(doc.querySelector('.root-rename')).toBeNull();
  expect(doc.querySelector('.root')).toBeNull();
});

it('guides rootless setup from the capabilities that actually need a filesystem root', async () => {
  const mounted = await mountDesktop({ hasApiKey: true });
  const mixed = structuredClone(mounted.state) as any;
  mixed.hasApiKey = true;
  mixed.config.roots = [];
  mixed.config.readOnly = false;
  for (const capability of Object.keys(mixed.config.capabilities)) mixed.config.capabilities[capability] = false;
  mixed.config.capabilities.browse = true;
  mixed.config.capabilities.screen = true;
  mixed.status.surfaces = [
    {
      id: 'core', connectorName: 'Core', description: '', cardSummary: '', optional: false,
      available: true, localUrl: null, publicUrl: null, tools: ['read'], state: 'off', detail: '',
      lastRequestAt: null, lastToolCallAt: null
    },
    {
      id: 'desktop', connectorName: 'Desktop', description: '', cardSummary: '', optional: true,
      available: true, localUrl: null, publicUrl: null, tools: ['observe'], state: 'off', detail: '',
      lastRequestAt: null, lastToolCallAt: null
    }
  ];

  mounted.push(mixed);
  const connect = mounted.window.document.getElementById('connectBtn') as HTMLButtonElement;
  expect(connect.disabled).toBe(true);
  expect(connect.title).toContain('Choose a folder');
  expect(mounted.window.document.querySelector('[data-step="folder"]')?.classList.contains('is-current')).toBe(true);

  const commandAndDesktop = structuredClone(mixed) as any;
  commandAndDesktop.config.capabilities.browse = false;
  commandAndDesktop.config.capabilities.command = true;
  mounted.push(commandAndDesktop);
  expect(connect.disabled).toBe(true);
  expect(connect.title).toContain('Choose a folder');

  const desktopOnly = structuredClone(mixed) as any;
  desktopOnly.config.capabilities.browse = false;
  mounted.push(desktopOnly);
  expect(connect.disabled).toBe(false);
  expect(connect.title).toBe('');

  const clipboardOnly = structuredClone(desktopOnly) as any;
  clipboardOnly.config.capabilities.screen = false;
  clipboardOnly.config.capabilities.clipboardRead = true;
  clipboardOnly.status.surfaces[1].tools = ['computer'];
  mounted.push(clipboardOnly);
  expect(connect.disabled).toBe(false);
});

it('keeps secret-key input on secure-storage failure', async () => {
  const failed = await mountDesktop({}, {
    setApiKey: () => Promise.resolve({ ok: false, error: 'safeStorage unavailable' })
  });
  const apiFailed = failed.window.document.getElementById('apiKey') as HTMLInputElement;
  apiFailed.value = 'sk-retry-me';
  apiFailed.dispatchEvent(new failed.window.Event('blur'));
  await settle();
  expect(apiFailed.value).toBe('sk-retry-me');

  const thai = structuredClone(failed.state);
  thai.config.ui.locale = 'th';
  failed.push(thai);
  await settle();
  (failed.window.document.querySelector('.toast') as HTMLElement | null)?.remove();
  const thaiApi = failed.window.document.getElementById('apiKey') as HTMLInputElement;
  thaiApi.value = 'sk-retry-thai';
  (failed.window as any).api.setApiKey = () => Promise.resolve({
    ok: false,
    error: 'Secure operating-system credential storage is unavailable on this machine.',
    errorCode: 'secure_storage_unavailable'
  });
  thaiApi.dispatchEvent(new failed.window.Event('blur'));
  await settle();
  expect(failed.window.document.querySelector('.toast')?.textContent).toBe(t('th', 'setup.secureStorageUnavailable'));
});

it('explains provider, insecure-fallback, and retryable credential failures precisely', async () => {
  const provider = await mountDesktop({
    secureStorage: { available: false, reason: 'provider_unavailable', detail: 'provider unavailable' }
  });
  const doc = provider.window.document;
  expect(doc.getElementById('apiKeyState')!.textContent).toBe(
    t('en', 'setup.secureStorageProviderUnavailable')
  );

  provider.push({
    ...provider.state,
    secureStorage: { available: false, reason: 'insecure_linux_fallback', detail: 'fallback' }
  });
  await settle();
  expect(doc.getElementById('apiKeyState')!.textContent).toBe(
    t('en', 'setup.secureStorageInsecureFallback')
  );

  provider.push({
    ...provider.state,
    secureStorage: { available: true, reason: 'available', detail: null },
    storedCredentialsAccessFailed: true
  });
  await settle();
  expect(doc.getElementById('apiKeyState')!.textContent).toBe(
    t('en', 'setup.secureStorageRetryable')
  );
});

it('offers explicit recovery for an unreadable cross-platform credential store before accepting a replacement key', async () => {
  let recoverCalls = 0;
  const mounted = await mountDesktop(
    {
      secureStorage: { available: true, reason: 'available', detail: null },
      storedCredentialsUnreadable: true
    },
    {
      resetUnreadableSecrets: () => {
        recoverCalls += 1;
        return Promise.resolve({
          ok: true,
          data: { ...mounted.state, storedCredentialsUnreadable: false, hasApiKey: false, hasGoalKey: false }
        });
      }
    }
  );
  const doc = mounted.window.document;
  const apiKey = doc.getElementById('apiKey') as HTMLInputElement;
  const recover = doc.getElementById('recoverStoredCredentials') as HTMLButtonElement;

  expect(apiKey.disabled).toBe(true);
  expect(recover.hidden).toBe(false);
  expect(doc.getElementById('apiKeyState')!.textContent).toBe(t('en', 'setup.secureStorageUnreadable'));

  recover.click();
  await settle();
  await settle();
  expect(recoverCalls).toBe(1);
  expect(apiKey.disabled).toBe(false);
  expect(recover.hidden).toBe(true);
});

it('never lets an older secret save erase a newer value typed while IPC is in flight', async () => {
  let releaseApi!: (value: any) => void;
  const deferred = await mountDesktop({}, {
    setApiKey: () => new Promise((resolve) => (releaseApi = resolve))
  });
  const api = deferred.window.document.getElementById('apiKey') as HTMLInputElement;
  api.value = 'sk-old';
  api.dispatchEvent(new deferred.window.Event('blur'));
  api.value = 'sk-new';

  releaseApi({ ok: true, data: { ...deferred.state, hasApiKey: true } });
  await settle();
  await settle();
  expect(api.value).toBe('sk-new');
});

it('keeps the Windows Gemini card outside the GPT wizard, actionable and disabled until locally ready', async () => {
  const configPath = 'C:/Test/chat-on-steroids/gemini-route.json';
  let status = 'missing';
  const getGeminiCandidateSetup = vi.fn(async () => ({ ok: true, data: { state: status, configPath, root: 'repo' } }));
  const beginGeminiCandidateSetup = vi.fn().mockResolvedValueOnce({ ok: false, error: 'GEMINI_CANCELLED' })
    .mockResolvedValue({ ok: true, data: { reused: true, workspaceLabel: 'repo', mcpUrl: 'synthetic' } });
  const mounted = await mountDesktop({ platform: { family: 'windows', desktopAutomation: true } },
    { getGeminiCandidateSetup, beginGeminiCandidateSetup });
  const doc = mounted.window.document;
  const card = doc.getElementById('geminiCandidateSetup')!;
  const pair = doc.getElementById('geminiPair') as HTMLButtonElement;
  const info = () => doc.getElementById('geminiStatus')!.textContent;
  const check = doc.getElementById('geminiCheck') as HTMLButtonElement;
  expect(card.hidden).toBe(false);
  expect(card.closest('#wizard')).toBeNull();
  expect(pair.disabled).toBe(true);
  expect((doc.getElementById('geminiConfigPath') as HTMLInputElement).value).toBe(configPath);
  expect(info()).toContain('gemini-route.json');
  mounted.state.config.ui.locale = 'th';
  mounted.push(mounted.state);
  expect(info()).toContain('ไม่พบ');
  for (status of ['invalid', 'unreadable', 'workspace', 'permissions', 'restart']) {
    check.click();
    await settle();
    expect(pair.disabled).toBe(true);
    expect(info()).toMatch(/[ก-๙]/);
    doc.getElementById('geminiClear')!.click();
    pair.click();
    expect(beginGeminiCandidateSetup).not.toHaveBeenCalled();
  }
  status = 'ready';
  check.click();
  await settle();
  expect(pair.disabled).toBe(false);
  expect(beginGeminiCandidateSetup).not.toHaveBeenCalled();
  pair.click();
  pair.click();
  await settle();
  expect(beginGeminiCandidateSetup).toHaveBeenCalledOnce();
  expect(pair.disabled).toBe(false);
  expect(doc.getElementById('geminiCandidateDetails')!.hidden).toBe(true);
  pair.click();
  await settle();
  expect(doc.getElementById('geminiReuseHint')!.hidden).toBe(false);
  expect(doc.getElementById('geminiPin')).toBeNull();
  status = 'workspace';
  mounted.state.config.roots[0].enabled = false;
  mounted.push(mounted.state);
  expect(pair.disabled).toBe(true);
  await settle();
  expect(doc.getElementById('geminiCandidateDetails')!.hidden).toBe(true);
  expect(doc.getElementById('geminiMcpUrl')).toBeNull();
  expect(info()).toContain('repo');
  expect(mounted.calls).toHaveLength(0);
});

it('fails closed on status errors and ignores a slow Gemini status after permissions change', async () => {
  let finish!: (reply: unknown) => void;
  const getGeminiCandidateSetup = vi.fn().mockReturnValueOnce(new Promise(resolve => { finish = resolve; }))
    .mockRejectedValueOnce(new Error('raw socket details'));
  const mounted = await mountDesktop({ platform: { family: 'windows', desktopAutomation: true } },
    { getGeminiCandidateSetup });
  const doc = mounted.window.document;
  const card = doc.getElementById('geminiCandidateSetup')!;
  expect(card.hidden).toBe(false);
  mounted.state.config.capabilities.read = false;
  mounted.state.config.capabilities.search = false;
  mounted.push(structuredClone(mounted.state));
  await settle();
  finish({ ok: true, data: { state: 'ready', configPath: 'outdated' } });
  await settle();
  expect(card.hidden).toBe(false);
  expect(card.textContent).not.toContain('raw socket details');
  expect((doc.getElementById('geminiPair') as HTMLButtonElement).disabled).toBe(true);
  expect((doc.getElementById('geminiCheck') as HTMLButtonElement).disabled).toBe(false);
});

it('does not offer or inspect Gemini pairing on macOS', async () => {
  const getGeminiCandidateSetup = vi.fn(async () => ({ ok: true, data: true }));
  const mounted = await mountDesktop({ platform: { family: 'macos', desktopAutomation: false } },
    { getGeminiCandidateSetup });
  expect(mounted.window.document.getElementById('geminiCandidateSetup')!.hidden).toBe(true);
  expect(getGeminiCandidateSetup).not.toHaveBeenCalled();
});

it('offers and inspects Gemini pairing on Linux', async () => {
  const getGeminiCandidateSetup = vi.fn(async () => ({ ok: true, data: { state: 'missing', configPath: 'fixture' } }));
  const mounted = await mountDesktop({ platform: { family: 'linux', desktopAutomation: true } },
    { getGeminiCandidateSetup });
  expect(mounted.window.document.getElementById('geminiCandidateSetup')!.hidden).toBe(false);
  expect(getGeminiCandidateSetup).toHaveBeenCalled();
});

it('drops a late pairing reply if the approved folder changed while waiting', async () => {
  let finish!: (reply: unknown) => void;
  const reply = new Promise(resolve => { finish = resolve; });
  const getGeminiCandidateSetup = vi.fn(async () => ({ ok: true, data: { state: 'ready', root: 'repo', configPath: 'fixture' } }));
  const mounted = await mountDesktop({ platform: { family: 'windows', desktopAutomation: true } },
    { getGeminiCandidateSetup, beginGeminiCandidateSetup: () => reply });
  const doc = mounted.window.document;
  const pair = doc.getElementById('geminiPair') as HTMLButtonElement;
  pair.click();
  const changed = structuredClone(mounted.state);
  changed.config.roots[0].path = 'C:/changed';
  mounted.push(changed);
  await settle();
  expect(pair.disabled).toBe(true);
  finish({ ok: true, data: { workspaceLabel: 'repo', mcpUrl: 'old', clientSecret: 'synthetic', pin: 'synthetic' } });
  await settle();
  expect(doc.getElementById('geminiCandidateDetails')!.hidden).toBe(true);
  expect(doc.getElementById('geminiClientSecret')).toBeNull();
  expect(pair.disabled).toBe(false);
});

const windowsSetup = { platform: { family: 'windows', desktopAutomation: true } };
const sampleRoute = { selectedRoot: 'sample', issuer: 'https://machine.example.ts.net:8443', port: 43827 };
const validRoute = { state: 'ready', configPath: 'fixture/gemini-route.json', root: sampleRoute.selectedRoot,
  issuer: sampleRoute.issuer, port: sampleRoute.port };
const okRoute = (data: unknown) => Promise.resolve({ ok: true, data });
async function setupCard(api: Record<string, (...args: any[]) => any>) {
  const app = await mountDesktop(windowsSetup, api);
  app.state.config.roots.push(
    { name: 'sample', path: 'C:/sample', gemini: 'read', enabled: false },
    { name: 'off', path: 'C:/off', gemini: 'off' }
  );
  app.push(app.state);
  await settle();
  const get = (id: string) => app.window.document.getElementById(id) as HTMLInputElement;
  return { ...app, get };
}

it('guides Gemini first setup using explicit folders, read-only checks, and an exact local save', async () => {
  const checkGeminiRoute = vi.fn(async () => okRoute({ state: 'available', issuer: sampleRoute.issuer }));
  const saveGeminiRoute = vi.fn(async () => okRoute(validRoute));
  const beginGeminiCandidateSetup = vi.fn();
  const { get, state, push, window } = await setupCard({
    getGeminiCandidateSetup: () => okRoute({ state: 'missing', configPath: validRoute.configPath }),
    checkGeminiRoute, saveGeminiRoute, beginGeminiCandidateSetup
  });
  expect(get('geminiFolder')).toBeTruthy();
  expect(Array.from(get('geminiFolder').querySelectorAll('option'), o => o.value).filter(Boolean)).toEqual(['sample']);
  expect(checkGeminiRoute).not.toHaveBeenCalled();
  expect(get('geminiRouteSave').disabled).toBe(true);
  get('geminiRouteCheck').click();
  await settle();
  expect(checkGeminiRoute).toHaveBeenCalledExactlyOnceWith({ ...sampleRoute, issuer: '' });
  expect(get('geminiIssuer').value).toBe(sampleRoute.issuer);
  expect(saveGeminiRoute).not.toHaveBeenCalled();
  expect(get('geminiRouteSave').disabled).toBe(false);
  get('geminiPort').value = '43830';
  get('geminiPort').dispatchEvent(new window.Event('input'));
  expect(get('geminiRouteSave').disabled).toBe(true);
  state.config.ui.locale = 'th';
  push(state);
  expect(get('geminiPort').value).toBe('43830');
  get('geminiPort').value = '43827';
  get('geminiPort').dispatchEvent(new window.Event('input'));
  expect(get('geminiRouteSave').disabled).toBe(true);
  get('geminiRouteCheck').click();
  await settle();
  expect(get('geminiRouteFeedback').textContent).toMatch(/[ก-๙]/);
  get('geminiRouteSave').click();
  get('geminiRouteSave').click();
  await settle();
  expect(saveGeminiRoute).toHaveBeenCalledExactlyOnceWith(sampleRoute);
  expect(get('geminiPair').disabled).toBe(false);
  expect(beginGeminiCandidateSetup).not.toHaveBeenCalled();
});

it('never submits a stale Gemini check after permission or local-configuration changes', async () => {
  let complete!: (result: unknown) => void;
  const checkGeminiRoute = vi.fn().mockReturnValueOnce(new Promise(resolve => { complete = resolve; }))
    .mockResolvedValue({ ok: true, data: { state: 'conflict', issuer: sampleRoute.issuer } });
  const saveGeminiRoute = vi.fn();
  const { get, state, push } = await setupCard({
    getGeminiCandidateSetup: () => okRoute({ state: 'missing', configPath: validRoute.configPath }),
    checkGeminiRoute, saveGeminiRoute
  });
  expect(get('geminiRouteCheck')).toBeTruthy();
  get('geminiRouteCheck').click();
  state.config.roots[1].gemini = 'off';
  push(state);
  await settle();
  complete({ ok: true, data: { state: 'available', issuer: sampleRoute.issuer } });
  await settle();
  expect(get('geminiIssuer').value).toBe('');
  expect(get('geminiRouteSave').disabled).toBe(true);
  state.config.roots[1].gemini = 'read';
  push(state);
  await settle();
  get('geminiRouteCheck').click();
  await settle();
  expect(get('geminiRouteFeedback').textContent).toMatch(/route|port/i);
  expect(get('geminiRouteSave').disabled).toBe(true);
  get('geminiRouteSave').click();
  expect(saveGeminiRoute).not.toHaveBeenCalled();
});

it('keeps Gemini registration details private and distinguishes local, mapping, OAuth, read and disconnect', async () => {
  const route = { ...validRoute, listening: false, paired: false, readSucceeded: false };
  const beginGeminiCandidateSetup = vi.fn(async () => {
    route.listening = true;
    return okRoute({ mcpUrl: sampleRoute.issuer + '/mcp', workspaceLabel: 'sample', clientId: 'fixture',
      clientSecret: 'private-example', pin: 'sample-pin' });
  });
  const disconnectGemini = vi.fn(async () => {
    route.listening = false;
    route.paired = false;
    route.readSucceeded = false;
    return okRoute(undefined);
  });
  const saveGeminiRoute = vi.fn();
  const { get, state, push } = await setupCard({
    getGeminiCandidateSetup: () => okRoute({ ...route }), beginGeminiCandidateSetup, disconnectGemini,
    checkGeminiRoute: () => okRoute({ state: 'mapped', issuer: sampleRoute.issuer }), saveGeminiRoute
  });
  expect(get('geminiStages')).toBeTruthy();
  expect(get('geminiFirstRead').hidden).toBe(true);
  get('geminiPair').click();
  await settle();
  expect(get('geminiClientSecret').type).toBe('password');
  expect(get('geminiPin').type).toBe('password');
  expect(get('geminiClientId').type).toBe('password');
  expect(get('geminiNewClientHint').textContent).toContain('Show more');
  expect(get('geminiNewPinHint').textContent).toContain('5');
  expect(get('geminiStages').textContent).not.toContain('private-example');
  expect(get('geminiStages').textContent).not.toContain('sample-pin');
  expect(get('geminiDisconnect').hidden).toBe(false);
  get('geminiCheck').click();
  await settle();
  expect(get('geminiClientSecret')).toBeTruthy();
  expect(get('geminiOAuthStage').dataset.complete).toBe('false');
  expect(get('geminiReadStage').dataset.complete).toBe('false');
  expect(get('geminiHttpsStage').textContent).toContain('Checked locally');
  expect(get('geminiFirstRead').textContent).toMatch(/authorize.+Gemini/i);
  expect(get('geminiFirstRead').textContent).not.toContain('hello.txt');
  route.paired = true;
  get('geminiCheck').click();
  await settle();
  expect(get('geminiOAuthStage').dataset.complete).toBe('true');
  expect(get('geminiReadStage').dataset.complete).toBe('false');
  expect(get('geminiClientSecret')).toBeNull();
  expect(get('geminiFirstRead').textContent).toContain('/sample/hello.txt');
  state.config.capabilities.read = false;
  push(state);
  await settle();
  get('geminiCheck').click();
  await settle();
  expect(get('geminiFirstRead').textContent).toContain('Read files');
  expect(get('geminiFirstRead').textContent).not.toContain('hello.txt');
  state.config.capabilities.read = true;
  push(state);
  await settle();
  route.readSucceeded = true;
  get('geminiCheck').click();
  await settle();
  expect(get('geminiReadStage').dataset.complete).toBe('true');
  expect(get('geminiFirstRead').textContent).toMatch(/successful read was recorded/i);
  expect(get('geminiFirstRead').textContent).not.toContain('hello.txt');
  expect(saveGeminiRoute).not.toHaveBeenCalled();
  expect(disconnectGemini).not.toHaveBeenCalled();
  state.config.ui.locale = 'th';
  push(state);
  expect(get('geminiHttpsStage').textContent).toContain('ตรวจในเครื่อง');
  expect(get('geminiFirstRead').textContent).toContain('อ่านไฟล์สำเร็จ');
  get('geminiDisconnect').click();
  get('geminiDisconnect').click();
  await settle();
  expect(disconnectGemini).toHaveBeenCalledTimes(1);
  expect(get('geminiOAuthStage').dataset.complete).toBe('false');
  expect(get('geminiReadStage').dataset.complete).toBe('false');
  expect(beginGeminiCandidateSetup).toHaveBeenCalledTimes(1);
});

it('connects a dedicated Gemini origin without a shell handoff, and hides details if the mapping changes', async () => {
  let listening = false;
  let result = 'available';
  const route = { ...validRoute, issuer: 'https://host.example.ts.net:10000', port: 43830 };
  const checkGeminiRoute = vi.fn(async () => okRoute({ state: result, issuer: route.issuer }));
  const { get } = await setupCard({
    getGeminiCandidateSetup: () => okRoute({ ...route, ...(listening ? { listening } : {}) }),
    checkGeminiRoute,
    beginGeminiCandidateSetup: () => {
      listening = true;
      return okRoute({ mcpUrl: route.issuer + '/mcp', workspaceLabel: 'sample',
        clientId: 'client', clientSecret: 'fixture', pin: 'sample-pin' });
    },
    disconnectGemini: async () => ({ ok: false, error: 'GEMINI_CANCELLED' })
  });
  get('geminiRouteCheck').click();
  await settle();
  expect(get('geminiManualRoute')).toBeNull();
  expect(get('geminiPublication').hidden).toBe(false);
  expect(get('geminiPublication').textContent).toMatch(/public Tailscale Funnel/i);
  expect(get('geminiPair').disabled).toBe(false);
  result = 'mapped';
  get('geminiPair').click();
  await settle();
  expect(get('geminiCandidateSetup').textContent).not.toMatch(/PowerShell|tailscale funnel --|Ctrl\+C/i);
  expect(get('geminiMcpUrl').value).toBe(route.issuer + '/mcp');
  expect(get('geminiPublication').hidden).toBe(true);
  expect(get('geminiHttpsStage').dataset.complete).toBe('true');
  get('geminiDisconnect').click();
  await settle();
  expect(get('geminiStatus').textContent).toMatch(/cancelled/i);
  expect(get('geminiClientSecret').type).toBe('password');
  result = 'conflict';
  get('geminiCheck').click();
  await settle();
  expect(get('geminiHandoff')).toBeNull();
  expect(get('geminiStatus').textContent).toMatch(/no longer verified/i);
  expect(get('geminiClientSecret')).toBeNull();
  expect(get('geminiHttpsStage').dataset.complete).toBe('false');
  listening = false;
  get('geminiCheck').click();
  await settle();
  expect(get('geminiClientSecret')).toBeNull();
  expect(get('geminiLocalStage').dataset.complete).toBe('false');
});

it('preserves a detected port conflict and requires a second explicit check before saving any alternative', async () => {
  const alternative = sampleRoute.issuer.replace(':8443', ':10000');
  const checkGeminiRoute = vi.fn()
    .mockResolvedValueOnce({ ok: true, data: { state: 'conflict', issuer: sampleRoute.issuer } })
    .mockResolvedValueOnce({ ok: true, data: { state: 'available', issuer: alternative } });
  const saveGeminiRoute = vi.fn(async () => okRoute({ ...validRoute, issuer: alternative }));
  const { get, window } = await setupCard({
    getGeminiCandidateSetup: () => okRoute({ state: 'missing', configPath: validRoute.configPath }),
    checkGeminiRoute, saveGeminiRoute
  });
  get('geminiRouteCheck').click();
  await settle();
  expect(get('geminiIssuer').value).toBe(sampleRoute.issuer);
  expect(get('geminiRouteFeedback').textContent).toContain(':10000');
  expect(get('geminiRouteSave').disabled).toBe(true);
  expect(get('geminiManualRoute')).toBeNull();
  get('geminiIssuer').value = alternative;
  get('geminiIssuer').dispatchEvent(new window.Event('input'));
  get('geminiRouteSave').click();
  expect(checkGeminiRoute).toHaveBeenCalledTimes(1);
  expect(saveGeminiRoute).not.toHaveBeenCalled();
  get('geminiRouteCheck').click();
  await settle();
  expect(checkGeminiRoute).toHaveBeenLastCalledWith({ ...sampleRoute, issuer: alternative });
  expect(get('geminiRouteSave').disabled).toBe(false);
  get('geminiRouteSave').click();
  await settle();
  expect(saveGeminiRoute).toHaveBeenCalledExactlyOnceWith({ ...sampleRoute, issuer: alternative });
  expect(get('geminiManualRoute')).toBeNull();
});

it('describes legacy HTTPS as unmanaged without a false conflict or proof of mapping', async () => {
  const checkGeminiRoute = vi.fn(async () => okRoute({ state: 'conflict' }));
  const saveGeminiRoute = vi.fn();
  const { get } = await setupCard({
    getGeminiCandidateSetup: () => okRoute({ ...validRoute, issuer: 'https://machine.example.ts.net',
      listening: true, paired: true }), checkGeminiRoute, saveGeminiRoute
  });
  get('geminiCheck').click();
  await settle();
  expect(get('geminiRouteFeedback').textContent).toMatch(/legacy.+443/i);
  expect(get('geminiHttpsStage').dataset.complete).toBe('false');
  expect(get('geminiFirstRead').textContent).toContain('/sample/hello.txt');
  expect(get('geminiRouteSave').disabled).toBe(true);
  expect(get('geminiManualRoute')).toBeNull();
  expect(checkGeminiRoute).not.toHaveBeenCalled();
  expect(saveGeminiRoute).not.toHaveBeenCalled();
});

it('explains how to re-grant a legacy Gemini folder without enabling it or saving an edited route', async () => {
  const alternative = sampleRoute.issuer.replace(':8443', ':10000');
  const saveGeminiRoute = vi.fn(async () => okRoute({ ...validRoute, issuer: alternative }));
  const setRootProviders = vi.fn();
  const disconnectGemini = vi.fn();
  const { get, window, state, push } = await setupCard({
    getGeminiCandidateSetup: () => okRoute(validRoute),
    checkGeminiRoute: (input) => okRoute({ state: 'available', issuer: input.issuer }),
    saveGeminiRoute, setRootProviders, disconnectGemini
  });
  // Upgraded profile: the primary is enabled without an explicit provider mode.
  state.config.roots = [{ name: 'sample', path: 'C:/sample', enabled: true }];
  push(state);
  await settle();
  expect(get('geminiFolder').disabled).toBe(true);
  expect(get('geminiFolder').value).toBe('');
  expect(get('geminiFolderHint').textContent).toMatch(/legacy.+\/sample/i);
  get('geminiRouteCheck').click();
  await settle();
  expect(get('geminiPair').disabled).toBe(false);
  expect(get('geminiRouteSave').disabled).toBe(true);
  const edit = () => {
    get('geminiIssuer').value = alternative;
    get('geminiIssuer').dispatchEvent(new window.Event('input'));
    get('geminiRouteCheck').click();
  };
  edit();
  await settle();
  expect(get('geminiPair').disabled).toBe(true);
  expect(get('geminiRouteFeedback').textContent).toMatch(/legacy.+turn Gemini off.+on.+read.+check/i);
  expect(get('geminiRouteSave').disabled).toBe(true);
  state.config.ui.locale = 'th';
  push(state);
  expect(get('geminiFolderHint').textContent).toContain('/sample');
  expect(get('geminiRouteFeedback').textContent).toMatch(/ปิด Gemini.+เปิด.+อ่าน.+ตรวจ/);
  expect(saveGeminiRoute).not.toHaveBeenCalled();
  expect(setRootProviders).not.toHaveBeenCalled();
  expect(disconnectGemini).not.toHaveBeenCalled();

  state.config.roots[0].gemini = 'off';
  push(state);
  await settle();
  expect(get('geminiFolderHint').textContent).not.toContain('/sample');
  state.config.roots[0].gemini = 'read';
  push(state);
  await settle();
  expect(get('geminiFolder').value).toBe('sample');
  expect(get('geminiRouteSave').disabled).toBe(true);
  edit();
  await settle();
  expect(get('geminiRouteSave').disabled).toBe(false);
  get('geminiRouteSave').click();
  await settle();
  expect(saveGeminiRoute).toHaveBeenCalledExactlyOnceWith({ ...sampleRoute, issuer: alternative });
});


it('explains an existing external foreground session without taking control or issuing a replacement command', async () => {
  const { get, state, push } = await setupCard({
    getGeminiCandidateSetup: () => okRoute(validRoute),
    beginGeminiCandidateSetup: async () => ({ ok: false, error: 'GEMINI_EXTERNAL_FUNNEL' })
  });
  get('geminiPair').click();
  await settle();
  expect(get('geminiStatus').textContent).toMatch(/another process.+old ComGu command/i);
  expect(get('geminiClientSecret')).toBeNull();
  expect(get('geminiMcpUrl')).toBeNull();
  expect(get('geminiPair').disabled).toBe(false);
  state.config.ui.locale = 'th';
  push(state);
  expect(get('geminiStatus').textContent).toContain('หยุดเฉพาะคำสั่งนั้น');
  expect(get('geminiPublication').textContent).toContain('ไม่ต้องเปิดเทอร์มินัล');
  expect(get('geminiCandidateSetup').textContent).not.toMatch(/PowerShell|tailscale funnel --/i);
});

it.each([8443, 10000])('offers explicit migration from :%i to /comgu, never disconnects, and copies only the approved URL', async oldPort => {
  const old = { ...validRoute, issuer: sampleRoute.issuer.replace('8443', String(oldPort)) };
  const next = { ...old, issuer: sampleRoute.issuer.replace(':8443', '/comgu'), port: 43828 };
  let current = old;
  let listening = false;
  const checkGeminiRoute = vi.fn(async () => okRoute({ state: listening ? 'mapped' : 'available', issuer: next.issuer }));
  const saveGeminiRoute = vi.fn(async () => okRoute(current = next));
  const disconnectGemini = vi.fn();
  const beginGeminiCandidateSetup = vi.fn(async () => {
    listening = true;
    return okRoute({ workspaceLabel: 'sample', mcpUrl: current.issuer + '/mcp',
      clientId: 'fixture', clientSecret: 'fixture', pin: 'synthetic' });
  });
  const { get } = await setupCard({
    getGeminiCandidateSetup: () => okRoute({ ...current, listening }),
    checkGeminiRoute, saveGeminiRoute, beginGeminiCandidateSetup, disconnectGemini
  });
  expect(get('geminiMigration').hidden).toBe(false);
  expect(get('geminiIssuer').value).toBe(old.issuer);
  expect(checkGeminiRoute).not.toHaveBeenCalled();
  get('geminiUsePath').click();
  get('geminiUsePath').click();
  await settle();
  expect(checkGeminiRoute).toHaveBeenCalledExactlyOnceWith({ selectedRoot: 'sample', issuer: '', port: 43828 });
  expect(saveGeminiRoute).toHaveBeenCalledExactlyOnceWith({ selectedRoot: 'sample', issuer: next.issuer, port: next.port });
  expect(get('geminiMigration').hidden).toBe(true);
  expect(get('geminiIssuer').value).toBe(next.issuer);
  expect(beginGeminiCandidateSetup).not.toHaveBeenCalled();
  expect(get('geminiPair').disabled).toBe(false);
  get('geminiPair').click();
  await settle();
  expect(get('geminiMcpUrl').value).toBe('https://machine.example.ts.net/comgu/mcp');
  expect(get('geminiHttpsStage').dataset.complete).toBe('true');
  expect(disconnectGemini).not.toHaveBeenCalled();
});

it('never auto-switches or publishes over a private 443 and requires an inactive listener to switch', async () => {
  const saveGeminiRoute = vi.fn();
  const checkGeminiRoute = vi.fn(async () => okRoute({ state: 'conflict', issuer: 'https://machine.example.ts.net/comgu' }));
  let listening = true;
  const { get } = await setupCard({
    getGeminiCandidateSetup: () => okRoute({ ...validRoute, listening }),
    checkGeminiRoute, saveGeminiRoute
  });
  expect(get('geminiUsePath').disabled).toBe(true);
  get('geminiUsePath').click();
  expect(checkGeminiRoute).not.toHaveBeenCalled();
  expect(get('geminiMigrationHint').textContent).toMatch(/Quit/i);
  listening = false;
  get('geminiCheck').click();
  await settle();
  get('geminiUsePath').click();
  await settle();
  expect(get('geminiRouteFeedback').textContent).toMatch(/conflict/i);
  expect(get('geminiRouteSave').disabled).toBe(true);
  expect(saveGeminiRoute).not.toHaveBeenCalled();
});

it('diagnostic Check explains the blocked switch by Connect and can restore the saved route without IPC', async () => {
  const saveGeminiRoute = vi.fn();
  const beginGeminiCandidateSetup = vi.fn();
  const disconnectGemini = vi.fn();
  const checkGeminiRoute = vi.fn(async () => okRoute({
    state: 'conflict', issuer: 'https://machine.example.ts.net/comgu', reason: 'root-fallback'
  }));
  const { get, state, push, window } = await setupCard({
    getGeminiCandidateSetup: () => okRoute(validRoute), checkGeminiRoute,
    saveGeminiRoute, disconnectGemini, beginGeminiCandidateSetup
  });
  get('geminiPort').value = '443';
  get('geminiPort').dispatchEvent(new window.Event('input'));
  expect(get('geminiMigration').hidden).toBe(false);
  expect(get('geminiUsePath').disabled).toBe(true);
  expect(get('geminiMigrationHint').textContent).toMatch(/unsaved/i);
  expect(get('geminiDiscardDraft').hidden).toBe(false);
  get('geminiDiscardDraft').click();
  expect(get('geminiPort').value).toBe(String(validRoute.port));
  expect(get('geminiUsePath').disabled).toBe(false);
  expect(checkGeminiRoute).not.toHaveBeenCalled();

  get('geminiUsePath').click();
  await settle();
  expect(checkGeminiRoute).toHaveBeenCalledExactlyOnceWith({ selectedRoot: 'sample', issuer: '', port: 43828 });
  const feedback = get('geminiRouteFeedback');
  expect(feedback.hidden).toBe(false);
  expect(feedback.textContent).toMatch(/route at \/ could already use/i);
  expect(feedback.textContent).not.toMatch(/\.ts\.net|43828|root-fallback/);
  expect(get('geminiPair').getAttribute('aria-describedby')?.split(' ')).toContain('geminiRouteFeedback');
  expect(get('geminiPair').parentElement?.nextElementSibling).toBe(feedback);
  expect(get('geminiPair').disabled).toBe(true);
  expect(get('geminiRouteSave').disabled).toBe(true);
  expect(get('geminiMigration').hidden).toBe(false);
  state.config.ui.locale = 'th';
  push(state);
  expect(feedback.textContent).toMatch(/เส้นทาง \/.+อาจใช้/);
  get('geminiDiscardDraft').click();
  expect(get('geminiIssuer').value).toBe(validRoute.issuer);
  expect(get('geminiPort').value).toBe(String(validRoute.port));
  expect(get('geminiPair').disabled).toBe(false);
  expect(get('geminiRouteFeedback').hidden).toBe(true);
  expect(get('geminiDiscardDraft').hidden).toBe(true);
  expect(checkGeminiRoute).toHaveBeenCalledTimes(1);
  expect(saveGeminiRoute).not.toHaveBeenCalled();
  expect(beginGeminiCandidateSetup).not.toHaveBeenCalled();
  expect(disconnectGemini).not.toHaveBeenCalled();
});

it.each(['__proto__', 'constructor', 'private-looking-fixture', 'funnel-policy'])(
  'diagnostic Check renders only a recognized reason for its own state (%s)', async reason => {
    const checkGeminiRoute = vi.fn(async () => okRoute({
      state: 'conflict', issuer: 'https://machine.example.ts.net/comgu', reason
    }));
    const { get } = await setupCard({ getGeminiCandidateSetup: () => okRoute(validRoute), checkGeminiRoute });
    get('geminiUsePath').click();
    await settle();
    const feedback = get('geminiRouteFeedback').textContent ?? '';
    expect(feedback).toMatch(/conflicts with another service or a private port/i);
    expect(feedback).not.toContain(reason);
  }
);

it('stages a public-root reservation for Connect instead of saving or replacing the legacy route', async () => {
  const staged = { selectedRoot: 'sample', issuer: 'https://machine.example.ts.net/comgu', port: 43828 };
  const next = { ...validRoute, root: staged.selectedRoot, issuer: staged.issuer, port: staged.port, listening: true };
  let settings = validRoute;
  const beginGeminiCandidateSetup = vi.fn();
  const saveGeminiRoute = vi.fn();
  const disconnectGemini = vi.fn();
  const connectGeminiDraft = vi.fn().mockResolvedValueOnce({ ok: false, error: 'GEMINI_CANCELLED' })
    .mockImplementationOnce(() => {
      settings = next;
      return okRoute({ setup: next, mcpUrl: staged.issuer + '/mcp', workspaceLabel: 'sample',
        clientId: 'synthetic-client', clientSecret: 'synthetic-secret', pin: 'sample-pin' });
    });
  const { get } = await setupCard({
    getGeminiCandidateSetup: () => okRoute(settings),
    checkGeminiRoute: () => okRoute({ state: settings === next ? 'mapped' : 'available',
      issuer: staged.issuer, reservationRequired: true }),
    beginGeminiCandidateSetup, saveGeminiRoute, disconnectGemini, connectGeminiDraft
  });
  const stage = async () => {
    get('geminiUsePath').click();
    await settle();
    expect(get('geminiRouteFeedback').textContent).toMatch(/existing public app.+reserve the paths/i);
    expect(get('geminiRouteSave').disabled).toBe(true);
    expect(get('geminiPair').disabled).toBe(false);
    expect(get('geminiIssuer').value).toBe(staged.issuer);
    expect(get('geminiPort').value).toBe('43828');
    expect(get('geminiClientSecret')).toBeNull();
    expect(saveGeminiRoute).not.toHaveBeenCalled();
  };
  await stage();
  expect(connectGeminiDraft).not.toHaveBeenCalled();
  get('geminiPair').click();
  await settle();
  expect(connectGeminiDraft).toHaveBeenCalledExactlyOnceWith(staged);
  expect(get('geminiIssuer').value).toBe(validRoute.issuer);
  expect(get('geminiPort').value).toBe(String(validRoute.port));
  expect(get('geminiStatus').textContent).toMatch(/cancelled/i);
  expect(get('geminiClientSecret')).toBeNull();

  await stage();
  get('geminiPair').click();
  await settle();
  expect(connectGeminiDraft).toHaveBeenCalledTimes(2);
  expect(connectGeminiDraft).toHaveBeenLastCalledWith(staged);
  expect(get('geminiClientSecret').type).toBe('password');
  expect(get('geminiMcpUrl').value).toBe(staged.issuer + '/mcp');
  expect(get('geminiHttpsStage').textContent).toContain('Checked locally');
  expect(get('geminiOAuthStage').dataset.complete).toBe('false');
  expect(beginGeminiCandidateSetup).not.toHaveBeenCalled();
  expect(disconnectGemini).not.toHaveBeenCalled();
  expect(saveGeminiRoute).not.toHaveBeenCalled();
});

it('ignores a late successful reservation reply after the approved folder selection changes', async () => {
  const draft = { selectedRoot: 'sample', issuer: 'https://machine.example.ts.net/comgu', port: 43828 };
  const next = { ...validRoute, root: draft.selectedRoot, issuer: draft.issuer, port: draft.port, listening: true };
  let resolve!: (value: unknown) => void;
  const connectGeminiDraft = vi.fn(() => new Promise(resolveReply => { resolve = resolveReply; }));
  const { get, state, push } = await setupCard({
    getGeminiCandidateSetup: () => okRoute(validRoute),
    checkGeminiRoute: () => okRoute({ state: 'available', issuer: draft.issuer, reservationRequired: true }),
    connectGeminiDraft
  });
  get('geminiUsePath').click();
  await settle();
  get('geminiPair').click();
  expect(connectGeminiDraft).toHaveBeenCalledExactlyOnceWith(draft);
  state.config.roots[0].gemini = 'off';
  push(state);
  await settle();
  resolve(await okRoute({ setup: next, mcpUrl: draft.issuer + '/mcp', workspaceLabel: 'sample',
    clientId: 'new-client', clientSecret: 'late-synthetic-secret', pin: 'late-synthetic-pin' }));
  await settle();
  expect(get('geminiClientSecret')).toBeNull();
  expect(get('geminiPin')).toBeNull();
  expect(get('geminiMcpUrl')).toBeNull();
  expect(get('geminiIssuer').value).toBe(validRoute.issuer);
});


it.each(['en', 'th'] as const)('shows the same %s command run and exact outcome first in Activity, with no Chat or duplicate row', async locale => {
  let deliver: (entry: LogEntry) => void = () => undefined;
  const surface = await mountDesktop({}, {
    onLogEntry: (listener: (entry: LogEntry) => void) => {
      deliver = listener;
      return () => undefined;
    }
  });
  const next = structuredClone(surface.state);
  next.config.ui.locale = locale;
  surface.push(next);
  const doc = surface.window.document;
  doc.querySelector<HTMLButtonElement>('[data-tab="activity"]')!.click();
  const active = doc.getElementById('activeDeviceRows')!;
  const history = doc.getElementById('fullFeed')!;
  const start: LogEntry = {
    time: 100, sequence: 10, level: 'info', message: 'private-output-fixture-not-for-activity',
    deviceAction: { id: 314, source: 'core', action: 'exec_command', phase: 'running',
      requested: 'git status', shell: 'powershell', launcher: 'shell', startedAt: 100 }
  };
  deliver(start);
  const row = active.querySelector('[data-device-action="314"]')!;
  const shown = () => row.querySelector('.rest')!.textContent!.split(' · ');
  const safePreview = t(locale, 'activity.commandPreview', { command: 'git status' });
  expect(shown().slice(0, 2)).toEqual([t(locale, 'activity.running'), safePreview]);
  expect(shown()).toContain('ComGu Core');
  expect(row.textContent).not.toContain(start.message);
  expect(doc.querySelector('[data-panel="chat"]')).toBeNull();

  deliver({
    ...start, time: 150, sequence: 11, level: 'warn',
    deviceAction: { ...start.deviceAction!, phase: 'exited', exitCode: 7, elapsedMs: 50 }
  });
  expect(history.querySelector('[data-device-action="314"]')).toBe(row);
  expect(active.querySelector('[data-device-action="314"]')).toBeNull();
  expect(shown().slice(0, 3)).toEqual([
    t(locale, 'activity.exited'), t(locale, 'activity.exitCode', { code: 7 }), safePreview
  ]);
  // A stale push cannot roll the same row back or expose its raw log message.
  deliver(start);
  expect(doc.querySelectorAll('[data-device-action="314"]')).toHaveLength(1);
  expect(shown()[1]).toBe(t(locale, 'activity.exitCode', { code: 7 }));

  deliver({
    ...start, time: 151, sequence: 12,
    deviceAction: { id: 315, source: 'desktop', action: 'observe', phase: 'completed' }
  });
  const desktop = history.querySelector('[data-device-action="315"] .rest')!.textContent;
  expect(desktop).toContain(t(locale, 'activity.completed'));
  expect(desktop).toContain('ComGu Desktop');
});
