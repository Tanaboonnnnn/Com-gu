/**
 * Renderer. No Node, no filesystem, no network — everything goes through window.api.
 *
 * The DOM skeleton lives in index.html; this fills it in and never rebuilds a control
 * the user might be typing into. The permission rows are the one exception: they are
 * generated from CAPABILITIES so a new capability appears without touching markup.
 *
 * Two rules the layout depends on. The window is a fixed frame, so nothing here may
 * change the height of anything outside its own scroll pane — that is why only one
 * permission group is expanded at a time. And the two live numbers tick locally every
 * second, so "verified 8s ago" keeps counting between the 15s reports from the main
 * process instead of freezing at a number that is quietly going stale.
 */

import type { AppApi, SettingsPatch, UpdateUiState } from '../preload/index.js';
import { geminiMode } from '../shared/gemini-roots.js';
import { requiresApprovedFilesystemRoot } from '../shared/capabilities.js';
import type { AppState, Capability, GeminiSetupStatus, LaunchAtLoginState, LogEntry, SurfaceStatus } from '../shared/types.js';
import {
  ACTIVITY_LIMIT,
  CAPABILITY_DETAILS,
  CAPABILITY_LABELS,
  CAPABILITY_TOOLS,
  DESKTOP_CAPABILITIES,
  WRITE_CAPABILITIES
} from '../shared/types.js';
import { t, type Locale, type MessageKey } from '../shared/i18n/index.js';
import { $, el, icon, run, toast, type IpcFailure } from './dom.js';
import { applyStaticTranslations } from './i18n.js';
import { createGeminiRouteEditor } from './gemini-route-editor.js';
import { createGeminiZrokEditor } from './gemini-zrok-editor.js';
import { paintDeviceReceipt, runningReceipt } from './device-activity.js';

declare global {
  interface Window {
    api: AppApi;
  }
}

const api = window.api;

function tr(key: MessageKey, values?: Record<string, string | number>): string {
  const locale: Locale = state?.config.ui.locale === 'th' ? 'th' : 'en';
  return t(locale, key, values);
}

function displayAgo(atMs: number | null, short = false): string {
  if (atMs === null) return short ? '—' : tr('common.never');
  const seconds = Math.max(0, Math.round((Date.now() - atMs) / 1000));
  if (seconds < 3) return tr(short ? 'common.now' : 'common.justNow');
  if (seconds < 90) return tr(short ? 'common.secondsShort' : 'common.secondsAgo', { count: seconds });
  const minutes = Math.round(seconds / 60);
  if (minutes < 90) return tr(short ? 'common.minutesShort' : 'common.minutesAgo', { count: minutes });
  return tr(short ? 'common.hoursShort' : 'common.hoursAgo', { count: Math.round(minutes / 60) });
}
let latestUpdateState: UpdateUiState | null = null;
let updatePanelRequested = false;

function paintUpdate(next: UpdateUiState): void {
  latestUpdateState = next;
  const button = $<HTMLButtonElement>('versionBtn');
  button.disabled = next.status === 'checking' || next.status === 'downloading';
  button.classList.toggle('has-update', next.status === 'available');
  button.textContent = next.status === 'available'
    ? tr('update.availableVersion', { version: next.latestVersion })
    : `v${next.currentVersion}`;

  if (!updatePanelRequested) return;
  const panel = $('updatePanel');
  panel.hidden = false;
  const install = $<HTMLButtonElement>('updateInstall');
  install.hidden = next.status !== 'available';
  install.disabled = next.status === 'downloading';
  $('updateTitle').textContent = next.status === 'available' ? next.releaseName : tr('update.title');
  $('updateNotes').textContent = next.status === 'available' ? next.releaseNotes : '';
  $('updateSummary').textContent =
    next.status === 'available' ? tr('update.installedReady', { current: next.currentVersion, latest: next.latestVersion }) :
    next.status === 'checking' ? tr('update.checking') :
    next.status === 'current' ? tr('update.current', { version: next.currentVersion }) :
    next.status === 'downloading' ? tr('update.downloading', { version: next.latestVersion }) :
    next.status === 'launched' ? tr('update.launched') :
    next.status === 'unsupported' ? tr('update.unsupported') :
    next.status === 'error' ? next.message : tr('update.installed', { version: next.currentVersion });
}

/** Same shape the platform uses; mirrored here only to grey out step 2 until it is valid. */
const TUNNEL_ID_PATTERN = /^tunnel_[0-9a-f]{32}$/;

interface Group {
  id: string;
  title: string;
  /** Sprite id from index.html. */
  icon: string;
  blurb: string;
  caps: Capability[];
}

const GROUPS: Group[] = [
  {
    id: 'read',
    title: 'Look at files',
    icon: 'i-eye',
    blurb: 'Read and search inside the folders you approved.',
    caps: ['browse', 'search', 'read', 'metadata']
  },
  {
    id: 'write',
    title: 'Change files',
    icon: 'i-pencil',
    blurb: 'Create, edit, move and delete, inside those folders only.',
    caps: ['create', 'edit', 'move', 'deleteFile']
  },
  {
    id: 'desktop',
    title: 'See and use the desktop',
    icon: 'i-monitor',
    blurb: 'Screenshots, the list of open windows, and the mouse and keyboard.',
    caps: ['screen', 'control', 'clipboardRead', 'clipboardWrite']
  },
  {
    id: 'run',
    title: 'Run programs',
    icon: 'i-terminal',
    blurb: 'Start commands as you. The most powerful setting here.',
    caps: ['command']
  }
];

const GROUP_TITLE_KEYS: Record<string, MessageKey> = {
  read: 'permissions.lookFiles.title',
  write: 'permissions.changeFiles.title',
  desktop: 'permissions.desktop.title',
  run: 'permissions.command.title'
};

let state: AppState | null = null;
/** Guards against saving while we are writing values into the controls. */
let applying = false;

/**
 * Applies persisted form state without erasing a value the user is currently editing.
 *
 * `state:changed` is primarily a live status push, but it carries the whole config object. A
 * focused field can therefore differ from the last persisted config for several seconds before
 * its `change` event saves it. Only that exact dirty case is protected; an idle/focused-but-clean
 * field still follows persisted state normally.
 */
function applyValue(control: HTMLInputElement | HTMLSelectElement, next: string, previous?: string): void {
  const dirty = document.activeElement === control && previous !== undefined && control.value !== previous;
  if (!dirty) control.value = next;
}

function applyChecked(control: HTMLInputElement, next: boolean, previous?: boolean): void {
  const dirty = document.activeElement === control && previous !== undefined && control.checked !== previous;
  if (!dirty) control.checked = next;
}
/** The one expanded permission group, or null. One at a time keeps the layout still. */
let openGroup: string | null = null;
/** Whether the finished setup steps are unfolded again. Reset on every app start. */
let showAllSteps = false;

// ------------------------------------------------------------------- tabs

function showTab(name: string): void {
  for (const tab of document.querySelectorAll<HTMLElement>('nav button')) {
    tab.classList.toggle('is-sel', tab.dataset.tab === name);
  }
  for (const panel of document.querySelectorAll<HTMLElement>('.panel')) {
    panel.classList.toggle('is-active', panel.dataset.panel === name);
  }
  // A feed that was appended to while its panel was hidden could not be scrolled then —
  // a hidden element has no scroll height. Pin it now that it has one, so a panel always
  // opens on the newest line rather than on whatever was oldest in the buffer.
  for (const id of FEEDS) stickToNewest(id);
}

$('tabs').addEventListener('click', (event) => {
  const button = (event.target as HTMLElement).closest<HTMLButtonElement>('[data-tab]');
  if (button?.dataset.tab) showTab(button.dataset.tab);
});

// ------------------------------------------------------------ permissions

/**
 * Builds the permission rows once: a name that expands the group, and a switch that
 * turns the whole group on or off. Expanding scrolls the row just into view rather
 * than pushing the cards below it, because the window cannot grow.
 */
/** The head of a permission row: the expander, its title, and its switch. */
function groupShell(id: string, title: string, iconId: string, box?: HTMLInputElement): HTMLElement {
  const root = el('div', 'perm');
  root.dataset.group = id;

  const main = document.createElement('button');
  main.className = 'perm-main';
  main.type = 'button';
  const text = el('span');
  text.append(el('b', '', title), el('em', 'group-count'));
  main.append(icon('i-chev', 'ico chev'), icon(iconId), text);
  main.addEventListener('click', () => {
    openGroup = openGroup === id ? null : id;
    paintGroups();
    if (openGroup === id) root.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
  });

  const head = el('div', 'perm-head');
  head.append(main);
  if (box) {
    const sw = el('span', 'sw');
    sw.append(box, el('i'));
    head.append(sw);
  }
  root.append(head);
  return root;
}

/**
 * The tools this group hands ChatGPT, named exactly as the model sees them.
 *
 * The permission copy used to carry the tool names inside its prose, which is where they
 * went stale: the surface was consolidated to `read` / `apply_patch` / `exec_command` and
 * a sentence in a different file kept describing the old one. Here the names come from
 * CAPABILITY_TOOLS, so a renamed tool is renamed once.
 */
function toolNames(names: readonly string[]): HTMLElement {
  const row = el('div', 'tool-names');
  for (const name of names) row.append(el('code', '', name));
  return row;
}

function buildGroups(): void {
  const permissionGroups = GROUPS.map((group) => {
    const box = document.createElement('input');
    box.type = 'checkbox';
    box.className = 'group-box';
    box.title = tr('permissions.toggleGroup', { name: group.title });
    box.addEventListener('change', () => {
      for (const cap of group.caps) {
        const input = capInput(cap);
        if (!input.disabled) input.checked = box.checked;
      }
      void save();
    });
    const root = groupShell(group.id, group.title, group.icon, box);

    const tools = el('div', 'tools');
    for (const cap of group.caps) {
      const label = el('label', 'tool');
      const input = document.createElement('input');
      input.type = 'checkbox';
      input.dataset.cap = cap;
      input.addEventListener('change', () => void save());
      const body = el('span');
      body.append(el('strong', '', CAPABILITY_LABELS[cap]), el('em', '', CAPABILITY_DETAILS[cap]));
      label.append(input, body);
      tools.append(label);
    }
    tools.append(toolNames([...new Set(group.caps.flatMap((cap) => CAPABILITY_TOOLS[cap]))]));

    root.append(tools);
    return root;
  });

  $('groups').replaceChildren(...permissionGroups);
}

function capInput(cap: Capability): HTMLInputElement {
  return document.querySelector<HTMLInputElement>(`[data-cap="${cap}"]`)!;
}

/** Refreshes counts, the tri-state switches, and what read-only mode has locked. */
function paintGroups(): void {
  if (!state) return;
  const { readOnly } = state.config;
  const desktopSupported = state.platform?.desktopAutomation ?? true;

  for (const group of GROUPS) {
    const root = document.querySelector<HTMLElement>(`[data-group="${group.id}"]`)!;
    const supported = group.id !== 'desktop' || desktopSupported;
    root.hidden = !supported;
    if (!supported) {
      for (const cap of group.caps) capInput(cap).disabled = true;
      continue;
    }
    root.classList.toggle('is-open', openGroup === group.id);
    const translatedTitle = tr(GROUP_TITLE_KEYS[group.id]!);
    root.querySelector<HTMLElement>('.perm-main b')!.textContent = translatedTitle;
    const groupBox = root.querySelector<HTMLInputElement>('.group-box')!;
    groupBox.title = tr('permissions.toggleGroup', { name: translatedTitle });
    for (const cap of group.caps) {
      const row = root.querySelector<HTMLElement>(`[data-cap="${cap}"]`)?.closest<HTMLElement>('.tool');
      if (!row) continue;
      row.querySelector<HTMLElement>('strong')!.textContent = tr(`permissions.cap.${cap}.label` as MessageKey);
      row.querySelector<HTMLElement>('em')!.textContent = tr(`permissions.cap.${cap}.detail` as MessageKey);
    }

    const usable = group.caps.filter((cap) => !(readOnly && WRITE_CAPABILITIES.includes(cap)));
    const on = group.caps.filter((cap) => capInput(cap).checked);

    const box = groupBox;
    box.checked = usable.length > 0 && usable.every((cap) => capInput(cap).checked);
    box.indeterminate = !box.checked && on.length > 0;
    box.disabled = usable.length === 0;

    root.querySelector<HTMLElement>('.group-count')!.textContent =
      usable.length === 0
        ? tr('permissions.offReadOnly')
        : on.length === 0
          ? tr('permissions.off')
          : on.length === group.caps.length
            ? tr('permissions.enabledCount', { count: on.length })
            : tr('permissions.enabledOfCount', { count: on.length, total: group.caps.length });

    root.classList.toggle('is-on', on.length > 0);
    root.classList.toggle('is-locked', usable.length === 0);
  }

  for (const cap of WRITE_CAPABILITIES) capInput(cap).disabled = readOnly;
}

/**
 * How many MCP tools ChatGPT can currently discover, across both connectors.
 *
 * Taken from the surfaces the main process reports rather than recomputed from the
 * checkboxes, so this number cannot drift away from what the servers actually register.
 */
function toolsOn(next: AppState): number {
  return next.status.surfaces
    .filter((surface) => surface.available)
    .reduce((sum, surface) => sum + surface.tools.length, 0);
}

// ------------------------------------------------------------------ save

// A settings save is a full snapshot, even though the main process applies it as a patch.
// Capture each requested snapshot immediately, but derive it from the latest *requested* state
// rather than only the latest acknowledged state. Then serialize IPC delivery. This handles both
// halves of the race: a later save cannot inherit stale readOnly/theme, and the first save's reply
// cannot repaint a control before the later save has captured what the user changed there.
let settingsSaveQueue: Promise<void> = Promise.resolve();
let requestedSettings: SettingsPatch | null = null;

function save(over: { readOnly?: boolean; theme?: 'light' | 'dark'; locale?: Locale } = {}): Promise<void> {
  if (applying || !state) return Promise.resolve();

  const previous: AppState['config'] = requestedSettings
    ? { ...state.config, ...requestedSettings }
    : state.config;
  const capabilities = { ...previous.capabilities };
  for (const input of document.querySelectorAll<HTMLInputElement>('[data-cap]')) {
    const capability = input.dataset.cap as Capability;
    // The macOS/Linux port deliberately hides Desktop automation while preserving any
    // Windows choices stored in this config. A hidden disabled checkbox is presentation,
    // not a user edit: copying its forced-false value into every unrelated settings save
    // would erase those choices merely because the config was opened on another OS.
    if (!(state.platform?.desktopAutomation ?? true) && DESKTOP_CAPABILITIES.includes(capability)) continue;
    capabilities[capability] = input.checked;
  }
  const readOnly = over.readOnly ?? previous.readOnly;
  const patch: SettingsPatch = {
    capabilities,
    readOnly,
    tunnel: {
      kind: $<HTMLSelectElement>('tunnelKind').value as 'openai' | 'cloudflared' | 'manual',
      tunnelId: $<HTMLInputElement>('tunnelId').value.trim(),
      desktopTunnelId: $<HTMLInputElement>('desktopTunnelId').value.trim(),
      linuxDesktopOnCore: state.platform?.family === 'linux' ? $<HTMLInputElement>('linuxDesktopOnCore').checked : previous.tunnel.linuxDesktopOnCore,
      binaryPath: $<HTMLInputElement>('binaryPath').value.trim()
    },
    ui: {
      autoConnect: $<HTMLInputElement>('autoConnect').checked,
      minimizeToTray: $<HTMLInputElement>('minimizeToTray').checked,
      privacyScreenshots: $<HTMLInputElement>('privacyScreenshots').checked,
      theme: over.theme ?? previous.ui.theme,
      locale: over.locale ?? previous.ui.locale ?? 'en'
    },
  };
  requestedSettings = patch;

  const work = settingsSaveQueue.then(
    () => saveSnapshot(patch, previous),
    () => saveSnapshot(patch, previous)
  );
  settingsSaveQueue = work.then(
    () => undefined,
    () => undefined
  );
  return work;
}

async function saveSnapshot(patch: SettingsPatch, previous: AppState['config']): Promise<void> {
  const toolSurfaceChanged =
    (Object.keys(patch.capabilities) as Capability[]).some((cap) => {
      const before = previous.capabilities[cap] && !(previous.readOnly && WRITE_CAPABILITIES.includes(cap));
      const after = patch.capabilities[cap] && !(patch.readOnly && WRITE_CAPABILITIES.includes(cap));
      return before !== after;
    });
  const base: SettingsPatch = {
    capabilities: previous.capabilities,
    readOnly: previous.readOnly,
    tunnel: previous.tunnel,
    ui: previous.ui
  };
  const next = await run(api.saveSettings(patch, base));
  if (next) {
    apply(next);
    if (toolSurfaceChanged) {
      toast(tr('home.toolsChangedToast'));
    }
  } else await refresh();
  // Do not erase the desired state of a newer queued save when an older one completes.
  if (requestedSettings === patch) requestedSettings = null;
}

// ---------------------------------------------------------------- helpers

const STATUS_KEYS: Record<AppState['status']['state'], MessageKey> = {
  disconnected: 'status.notConnected',
  'starting-server': 'status.starting',
  'connecting-tunnel': 'status.connecting',
  connected: 'status.connected',
  offline: 'status.offline',
  'auth-failed': 'status.authFailed',
  'tunnel-unavailable': 'status.tunnelUnavailable'
};

const METHOD_HINT_KEYS: Record<string, MessageKey> = {
  openai: 'setup.openaiHint',
  cloudflared: 'setup.cloudflaredHint',
  manual: 'setup.manualHint'
};

function duration(seconds: number | null): string {
  if (seconds === null) return '—';
  if (seconds < 90) return `${Math.round(seconds)}s`;
  const minutes = Math.round(seconds / 60);
  return minutes < 90 ? `${minutes}m` : `${Math.round(minutes / 60)}h`;
}

/**
 * True while the bridge is up and Disconnect is the meaningful action. Offline
 * counts: the tunnel is still alive and retrying, it just cannot reach OpenAI.
 */
function isRunning(value: AppState['status']['state']): boolean {
  return (
    value === 'connected' ||
    value === 'offline' ||
    value === 'starting-server' ||
    value === 'connecting-tunnel'
  );
}

/** What still has to happen before connecting can work, in the order of the wizard. */
function missingStep(next: AppState): { step: string; text: string } | null {
  const { config } = next;
  // This is the same capability rule as the main-process admission gate. Desktop and
  // clipboard may legitimately be rootless; enabling one must not hide a root still needed
  // by an effective file/patch/command capability on Core.
  if (!config.roots.some(r => r.enabled !== false) && requiresApprovedFilesystemRoot(config)) {
    return { step: 'folder', text: tr('setup.chooseFolderStep') };
  }
  if (config.tunnel.kind === 'openai') {
    if (!TUNNEL_ID_PATTERN.test(config.tunnel.tunnelId)) {
      return { step: 'tunnel', text: tr('setup.createTunnelStep') };
    }
    if (!(next.secureStorage?.available ?? true) && !next.hasApiKey) {
      return { step: 'key', text: next.secureStorage?.detail ?? tr('setup.secureStorageUnavailable') };
    }
    if (!next.hasApiKey) {
    return { step: 'key', text: tr('setup.addApiKeyStep') };
    }
  } else if (!next.resolvedBinary && config.tunnel.kind === 'cloudflared') {
    return { step: 'connect', text: tr('setup.cloudflaredMissing') };
  }
  return null;
}

interface RootRenameState {
  targetName: string;
  targetPath: string;
  draft: string;
  selectionStart: number | null;
  selectionEnd: number | null;
  selectionDirection: 'forward' | 'backward' | 'none' | null;
  focused: boolean;
  committing: boolean;
}

let rootRename: RootRenameState | null = null;
let repaintingRoots = false;

/**
 * The rename editor is transient DOM, but the draft is user state. Whole-state pushes repaint
 * the folder list, so capture that state before the old input is detached and recreate the
 * editor only while the exact authoritative root still exists unchanged.
 */
function captureRootRenameInput(input: HTMLInputElement, rename: RootRenameState): void {
  if (rootRename !== rename) return;
  rename.draft = input.value;
  rename.focused = document.activeElement === input;
  if (rename.focused) {
    rename.selectionStart = input.selectionStart;
    rename.selectionEnd = input.selectionEnd;
    rename.selectionDirection = input.selectionDirection;
  }
}

function cancelRootRename(): void {
  rootRename = null;
  if (state) paintRoots(state.config.roots);
}

async function commitRootRename(input: HTMLInputElement, rename: RootRenameState): Promise<void> {
  if (rootRename !== rename || rename.committing) return;
  captureRootRenameInput(input, rename);
  const nextName = rename.draft.trim().toLowerCase();
  if (!nextName || nextName === rename.targetName) {
    cancelRootRename();
    return;
  }

  rename.committing = true;
  input.disabled = true;
  const result = await run(api.renameRoot(rename.targetName, nextName));
  // An authoritative state push can remove or rename the target while IPC is in flight. Never
  // resurrect that cancelled editor when this older request finishes.
  if (rootRename !== rename) return;
  if (result) {
    rootRename = null;
    apply(result);
    return;
  }

  // Failure is retryable user input, not a reason to throw the draft away.
  rename.committing = false;
  paintRoots(state?.config.roots ?? []);
}

function providerControls(root: AppState['config']['roots'][number]): HTMLElement {
  const providers = el('div', 'root-providers');
  providers.setAttribute('role', 'group');
  providers.setAttribute('aria-label', '/' + root.name);
  const gpt = root.enabled !== false;
  const mode = geminiMode(root, geminiStatus?.root);

  async function save(patch: Parameters<AppApi['setRootProviders']>[1]) {
    for (const item of providers.querySelectorAll<HTMLInputElement | HTMLButtonElement>('input,button')) {
      item.disabled = true;
    }
    const next = await run(api.setRootProviders(root, patch)) ?? await run(api.getState());
    if (next) apply(next);
    else paintRoots(state?.config.roots ?? []);
  }

  function toggle(name: string, label: string, checked: boolean, change: (on: boolean) => void) {
    const item = el('label');
    const input = document.createElement('input');
    input.type = 'checkbox';
    input.checked = checked;
    input.className = name;
    input.setAttribute('aria-label', label + ' /' + root.name);
    input.addEventListener('change', () => change(input.checked));
    item.append(input, label);
    providers.append(item);
    return input;
  }
  toggle('root-enabled-toggle', 'GPT', gpt, enabled => void save({ enabled }));
  toggle('root-gemini-toggle', 'Gemini', mode !== 'off', on => void save({ gemini: on ? 'edit' : 'off' }));
  if (!gpt || mode === 'off') {
    const both = document.createElement('button');
    both.type = 'button';
    both.className = 'btn root-use-both';
    both.textContent = tr('home.useBoth');
    both.addEventListener('click', () => void save(
      mode === 'off' ? { enabled: true, gemini: 'edit' } : { enabled: true }
    ));
    providers.append(both);
  }
  return providers;
}

function rootRow(root: AppState['config']['roots'][number]): HTMLElement {
  const row = el('div', 'root');
  const renameState =
    rootRename?.targetName === root.name && rootRename.targetPath === root.path ? rootRename : null;
  const name = el('b', '', `/${root.name}`);
  let label: HTMLElement = name;

  if (renameState) {
    const input = document.createElement('input');
    input.className = 'root-rename';
    input.value = renameState.draft;
    input.maxLength = 32;
    input.disabled = renameState.committing;
    input.setAttribute('aria-label', tr('home.renameFolder', { name: root.name }));
    input.addEventListener('input', () => captureRootRenameInput(input, renameState));
    input.addEventListener('keydown', (event) => {
      if (event.key === 'Enter') {
        event.preventDefault();
        void commitRootRename(input, renameState);
      } else if (event.key === 'Escape') {
        event.preventDefault();
        cancelRootRename();
      }
    });
    input.addEventListener('blur', () => {
      // replaceChildren() may itself blur the old node in a real browser. paintRoots already
      // captured its draft/focus/caret immediately before detaching it, so treating that blur
      // as user intent would both lose focus restoration and accidentally commit on a status push.
      if (repaintingRoots) return;
      captureRootRenameInput(input, renameState);
      void commitRootRename(input, renameState);
    });
    label = input;
  }

  const rename = document.createElement('button');
  rename.className = 'btn';
  rename.type = 'button';
  rename.title = tr('home.renameFolder', { name: root.name });
  rename.append(icon('i-pencil'));
  rename.addEventListener('click', () => {
    rootRename = {
      targetName: root.name,
      targetPath: root.path,
      draft: root.name,
      selectionStart: 0,
      selectionEnd: root.name.length,
      selectionDirection: 'none',
      focused: true,
      committing: false
    };
    paintRoots(state?.config.roots ?? []);
  });

  const remove = document.createElement('button');
  remove.className = 'btn';
  remove.type = 'button';
  remove.title = tr('home.stopSharing', { name: root.name });
  remove.append(icon('i-trash'));
  remove.addEventListener('click', async () => {
    const result = await run(api.removeRoot(root.name));
    if (result) apply(result);
  });
  const path = el('span', '', root.path);
  path.title = root.path;
  row.append(icon('i-folder'), label, path);
  if (state?.platform?.family === 'windows' || state?.platform?.family === 'linux') {
    row.classList.add('root-multi');
    row.append(rename, remove, providerControls(root));
    return row;
  }
  const enabled = document.createElement('input');
  enabled.type = 'checkbox';
  enabled.className = 'root-enabled-toggle';
  enabled.checked = root.enabled !== false;
  const enabledLabel = enabled.checked ? tr('home.disableFolder', { name: root.name }) : tr('home.enableFolder', { name: root.name });
  enabled.setAttribute('aria-label', enabledLabel);
  enabled.title = enabledLabel;
  enabled.addEventListener('change', async () => {
    enabled.disabled = true;
    const result = await run(api.setRootEnabled(root.name, enabled.checked));
    if (result) apply(result);
    else paintRoots(state?.config.roots ?? []);
  });
  const enabledSwitch = el('span', 'sw');
  enabledSwitch.append(enabled, el('i'));
  row.append(enabledSwitch, rename, remove);
  return row;
}

function paintRoots(roots: AppState['config']['roots']): void {
  const active = document.querySelector<HTMLInputElement>('.root-rename');
  if (active && rootRename) captureRootRenameInput(active, rootRename);

  if (
    rootRename &&
    !roots.some((root) => root.name === rootRename!.targetName && root.path === rootRename!.targetPath)
  ) {
    rootRename = null;
  }

  repaintingRoots = true;
  try {
    $('rootList').replaceChildren(...roots.map(rootRow));
  } finally {
    repaintingRoots = false;
  }

  if (!rootRename?.focused) return;
  const input = document.querySelector<HTMLInputElement>('.root-rename');
  if (!input) return;
  input.focus();
  if (rootRename.selectionStart !== null && rootRename.selectionEnd !== null) {
    input.setSelectionRange(
      rootRename.selectionStart,
      rootRename.selectionEnd,
      rootRename.selectionDirection ?? undefined
    );
  }
}

// ----------------------------------------------------------------- render

let paintedLocale: Locale | undefined;
let paintedSettings = '';
let paintedRoots = '';

function apply(next: AppState): void {
  const previousState = state;
  state = next;
  applying = true;
  const { config, status } = next;

  const connected = status.state === 'connected';
  const offline = status.state === 'offline';
  const busy = status.state === 'starting-server' || status.state === 'connecting-tunnel';
  const failed = status.state === 'auth-failed' || status.state === 'tunnel-unavailable';
  const running = isRunning(status.state);
  const missing = missingStep(next);

  // ---- theme
  const dark = config.ui.theme === 'dark';
  document.documentElement.dataset.theme = dark ? 'dark' : 'light';
  const locale: Locale = config.ui.locale === 'th' ? 'th' : 'en';
  applyValue($<HTMLSelectElement>('localeSelect'), locale, previousState?.config.ui.locale ?? 'en');
  // Paint static copy first. Dynamic status/action labels below must win over their HTML
  // placeholders; doing this at the end used to turn Connected back into Not connected and
  // Disconnect back into Connect on every state push. A status-only push keeps the same
  // locale, so the full document walk only runs on first paint or a language change.
  const localeChanged = paintedLocale !== locale;
  if (localeChanged) applyStaticTranslations(document, locale);
  else document.documentElement.lang = locale;
  paintedLocale = locale;
  if (locale !== (previousState?.config.ui.locale ?? 'en')) repaintDeviceRows();
  syncGeminiSetup(next);
  $('themeIcon').setAttribute('href', dark ? '#i-sun' : '#i-moon');
  $('themeBtn').title = dark ? tr('setup.switchLight') : tr('setup.switchDark');

  // ---- header
  const live = $('live');
  live.className = `live${
    connected ? ' is-connected' : offline ? ' is-offline' : busy ? ' is-busy' : failed ? ' is-error' : ''
  }`;
  $('liveState').textContent = tr(STATUS_KEYS[status.state]);

  const id = config.tunnel.tunnelId;
  $('headerSub').textContent =
    config.tunnel.kind === 'openai'
      ? TUNNEL_ID_PATTERN.test(id)
        ? `${id.slice(0, 11)}…${id.slice(-4)}`
        : tr('home.noTunnel')
      : (status.publicUrl ?? status.localUrl ?? config.tunnel.kind);

  const connectBtn = $<HTMLButtonElement>('connectBtn');
  connectBtn.classList.toggle('is-running', running);
  $('connectLabel').textContent = running ? tr('common.disconnect') : tr('common.connect');
  connectBtn.disabled = !running && missing !== null;
  connectBtn.title = !running && missing ? missing.text : '';

  // ---- health numbers and facts
  paintClock();
  $('facts').replaceChildren(...facts(next));

  // ---- permissions
  $('readOnlyBtn').classList.toggle('is-on', config.readOnly);
  for (const input of document.querySelectorAll<HTMLInputElement>('[data-cap]')) {
    const cap = input.dataset.cap as Capability;
    const supported = (next.platform?.desktopAutomation ?? true) || !DESKTOP_CAPABILITIES.includes(cap);
    applyChecked(input, supported && config.capabilities[cap], previousState?.config.capabilities[cap]);
  }
  // Status-only pushes arrive every tunnel tick; repaint the permission and folder
  // DOM only when the settings they render actually changed.
  const settingsKey = JSON.stringify([config.readOnly, config.capabilities, next.platform?.desktopAutomation ?? true]);
  if (localeChanged || paintedSettings !== settingsKey) {
    paintedSettings = settingsKey;
    paintGroups();
  }

  // ---- folders
  const showGeminiFolders = next.platform?.family === 'windows' || next.platform?.family === 'linux';
  $('addGeminiFolder').hidden = !showGeminiFolders;
  $('providerNote').hidden = !showGeminiFolders;
  $('addFolder').querySelector('span')!.textContent = showGeminiFolders ? 'GPT' : tr('common.add');
  const rootsKey = JSON.stringify([config.roots, next.platform?.family ?? '']);
  if (localeChanged || paintedRoots !== rootsKey) {
    paintedRoots = rootsKey;
    paintRoots(config.roots);
  }
  $('rootsEmpty').hidden = config.roots.length > 0;

  // ---- nav badge
  $('setupBadge').hidden = missing === null;

  // ---- wizard
  applyValue(
    $<HTMLSelectElement>('tunnelKind'),
    config.tunnel.kind,
    previousState?.config.tunnel.kind
  );
  const methodHintKey = METHOD_HINT_KEYS[config.tunnel.kind];
  $('methodHint').textContent = methodHintKey ? tr(methodHintKey) : '';
  applyValue($<HTMLInputElement>('tunnelId'), config.tunnel.tunnelId, previousState?.config.tunnel.tunnelId);
  applyValue(
    $<HTMLInputElement>('desktopTunnelId'),
    config.tunnel.desktopTunnelId,
    previousState?.config.tunnel.desktopTunnelId
  );
  applyValue($<HTMLInputElement>('binaryPath'), config.tunnel.binaryPath, previousState?.config.tunnel.binaryPath);
  applyChecked($<HTMLInputElement>('autoConnect'), config.ui.autoConnect, previousState?.config.ui.autoConnect);
  applyChecked(
    $<HTMLInputElement>('minimizeToTray'),
    config.ui.minimizeToTray,
    previousState?.config.ui.minimizeToTray
  );
  applyChecked(
    $<HTMLInputElement>('privacyScreenshots'),
    config.ui.privacyScreenshots,
    previousState?.config.ui.privacyScreenshots
  );
  $('privacyScreenshotsSetting').hidden = !(next.platform?.desktopAutomation ?? true);
  if (next.platform?.family === 'macos') {
    $('backgroundRunningCopy').textContent = tr('setup.backgroundMac');
    $('minimizeToTrayCopy').textContent = tr('setup.minimizeMac');
  } else {
    $('backgroundRunningCopy').textContent = tr('setup.backgroundTray');
    $('minimizeToTrayCopy').textContent = tr('setup.minimizeTray');
  }

  const openai = config.tunnel.kind === 'openai';
  step('tunnel').hidden = !openai;
  step('key').hidden = !openai;
  // Only this method needs a tunnel per connector. Cloudflare and manual publish the
  // whole address, so both connectors already ride the one tunnel on their own paths.
  const desktopSurface = status.surfaces.find((surface) => surface.id === 'desktop');
  $('linuxDesktopOnCoreField').hidden = !openai || next.platform?.family !== 'linux';
  applyChecked($<HTMLInputElement>('linuxDesktopOnCore'), config.tunnel.linuxDesktopOnCore === true, previousState?.config.tunnel.linuxDesktopOnCore);
  $('desktopTunnelField').hidden = !openai || !desktopSurface?.available;

  const gptRoots = config.roots.filter(root => root.enabled !== false);
  $('wizFolders').textContent =
    !gptRoots.length ? tr('home.noneYet') : gptRoots.map((r) => `/${r.name}`).join('  ');
  const secureStorageAvailable = next.secureStorage?.available ?? true;
  const storedCredentialsUnreadable = next.storedCredentialsUnreadable === true;
  const storedCredentialsAccessFailed = next.storedCredentialsAccessFailed === true;
  const secureStorageReason = next.secureStorage?.reason;
  const apiKey = $<HTMLInputElement>('apiKey');
  apiKey.placeholder = next.hasApiKey ? tr('setup.apiKeyStoredPlaceholder') : 'sk-…';
  apiKey.disabled = !secureStorageAvailable || storedCredentialsUnreadable || storedCredentialsAccessFailed;
  $('apiKeyState').textContent = storedCredentialsAccessFailed
    ? tr('setup.secureStorageRetryable')
    : storedCredentialsUnreadable
    ? tr('setup.secureStorageUnreadable')
    : !secureStorageAvailable
    ? secureStorageReason === 'insecure_linux_fallback'
      ? tr('setup.secureStorageInsecureFallback')
      : secureStorageReason === 'provider_unavailable'
        ? tr('setup.secureStorageProviderUnavailable')
        : (next.secureStorage?.detail ?? tr('setup.secureStorageUnavailable'))
    : next.hasApiKey
      ? tr('setup.apiKeyStored')
      : tr('setup.apiKeySafe');
  $('apiKeyState').classList.toggle('is-warn', !secureStorageAvailable || storedCredentialsUnreadable || storedCredentialsAccessFailed);
  $<HTMLButtonElement>('removeApiKey').disabled = !next.hasApiKey || !secureStorageAvailable || storedCredentialsUnreadable || storedCredentialsAccessFailed;
  $<HTMLButtonElement>('recoverStoredCredentials').hidden = !storedCredentialsUnreadable;

  const wizConnect = $<HTMLButtonElement>('wizConnect');
  wizConnect.textContent = running ? tr('common.disconnect') : tr('common.connect');
  wizConnect.disabled = connectBtn.disabled;
  $('wizStatus').textContent = running || failed ? status.detail || tr(STATUS_KEYS[status.state]) : '';

  $('chatgptConn').replaceChildren(
    openai
      ? frag(tr('setup.connectionTunnelPrefix'), tr('setup.connectionTunnelStrong'), tr('setup.connectionTunnelSuffix'))
      : frag(tr('setup.connectionUrlPrefix'), tr('setup.connectionUrlStrong'), tr('setup.connectionUrlSuffix'))
  );

  // Says plainly whether the connector has ever reached this app, because a
  // FORBIDDEN inside one ChatGPT conversation is not the same as a broken setup.
  // The middle case is the one that costs hours: ChatGPT connects and reads the tool
  // list, but the model is never allowed to call anything — Developer mode is off.
  // Every connector this app is publishing that ChatGPT has never reached. Computed here
  // because it decides three things at once: the summary line, whether step 5 counts as
  // done, and whether the cards stay on screen after the wizard tidies itself away.
  const unverified = status.surfaces.filter((surface) => surface.available && surface.lastRequestAt === null);
  const chatgptNote = $('wizChatgpt');
  chatgptNote.classList.toggle(
    'is-warn',
    status.lastRequestAt !== null && (status.lastToolCallAt === null || unverified.length > 0)
  );
  chatgptNote.textContent =
    status.lastRequestAt === null
      ? tr('setup.chatgptNotCalled')
      : status.lastToolCallAt === null
        ? tr('setup.chatgptNeverTool', { ago: displayAgo(status.lastRequestAt) })
        : unverified.length > 0
          ? // One connector working is not the whole setup. Naming the missing one is the
            // difference between "something is off" and knowing what to go and create.
            tr('setup.chatgptMissingConnectors', {
              ago: displayAgo(status.lastToolCallAt),
              connectors: unverified.map((surface) => `“${surface.connectorName}”`).join(' / ')
            })
          : tr('setup.chatgptWorks', { ago: displayAgo(status.lastToolCallAt) });

  const cards = $('connectorCards');
  // A connector the user has switched on but never created in ChatGPT is unfinished setup,
  // so its card must survive the tidy collapse instead of disappearing behind "Show all
  // steps" — otherwise a half-done Desktop setup reads as a complete one.
  cards.classList.toggle('has-unfinished', unverified.length > 0);
  cards.replaceChildren(...connectorCards(next));

  // Step marks: everything before the first unfinished step counts as done.
  const order = ['folder', 'tunnel', 'key', 'connect', 'chatgpt'];
  const done = new Set<string>();
  if (gptRoots.length > 0 || missingStep(next)?.step !== 'folder') done.add('folder');
  if (!openai || TUNNEL_ID_PATTERN.test(config.tunnel.tunnelId)) done.add('tunnel');
  if (!openai || next.hasApiKey) done.add('key');
  if (connected) done.add('connect');
  // The only honest proof step 5 is finished: ChatGPT has actually called the connectors
  // this app cannot work without. Judged per surface, because a Core request says nothing
  // about whether the Desktop connector was ever created. An optional connector never
  // blocks completion — a user may enable clipboard access and still not want a second
  // connector — but it is reported separately below rather than quietly counted as done.
  const requiredUnverified = status.surfaces.some(
    (surface) => surface.available && !surface.optional && surface.lastRequestAt === null
  );
  if (status.lastRequestAt !== null && !requiredUnverified) done.add('chatgpt');
  const current = order.find((name) => !done.has(name)) ?? null;
  for (const name of order) {
    const node = step(name);
    node.classList.toggle('is-done', done.has(name));
    node.classList.toggle('is-current', name === current);
  }

  // Setup that is finished should stop reading like a to-do list: the instructions
  // collapse away so the page fits without scrolling, and come back on request.
  const allDone = current === null;
  $('wizard').classList.toggle('is-tidy', allDone && !showAllSteps);
  const expand = $<HTMLButtonElement>('wizExpand');
  expand.hidden = !allDone;
  expand.textContent = showAllSteps ? tr('setup.hideFinishedSteps') : tr('setup.showAllSteps');

  const needsBinary = config.tunnel.kind !== 'manual';
  $('binaryState').textContent = !needsBinary
    ? tr('setup.binaryNotNeeded')
    : next.resolvedBinary
      ? tr('setup.binaryUsing', { path: next.resolvedBinary })
      : tr('setup.binaryMissing');
  $('versionLine').textContent = next.bundledTunnelVersion
    ? tr('setup.activityPrivateBundled', { version: next.bundledTunnelVersion })
    : tr('setup.activityPrivate');

  paintCommandSandbox(next);

  applying = false;
}

const SURFACE_STATE_KEYS: Record<SurfaceStatus['state'], MessageKey> = {
  off: 'connector.state.off',
  starting: 'connector.state.starting',
  live: 'connector.state.live',
  error: 'connector.state.error'
};

/** One copyable value with its own button, so nothing has to be retyped by hand. */
function copyRow(label: string, value: string, what: string, options: { id?: string; privateValue?: boolean } = {}): HTMLElement {
  const field = el('div', 'field');
  const input = document.createElement('input');
  input.type = options.privateValue ? 'password' : 'text';
  input.readOnly = true;
  input.autocomplete = 'off';
  input.spellcheck = false;
  input.setAttribute('aria-label', label);
  if (options.id) input.id = options.id;
  input.value = value;
  const button = el('button', 'btn btn-solid');
  (button as HTMLButtonElement).type = 'button';
  button.append(icon('i-copy'), document.createTextNode(tr('connector.copy')));
  button.setAttribute('aria-label', tr('connector.copyField', { what }));
  button.addEventListener('click', async () => {
    if (!input.value) return;
    const copied = await run(api.writeClipboard(input.value));
    if (copied) toast(tr('connector.copied', { what }));
  });
  const row = el('div', 'row-inline');
  row.append(input, button);
  const caption = el('label', '', label);
  if (options.id) caption.setAttribute('for', options.id);
  field.append(caption, row);
  return field;
}

/**
 * One card per connector, with the exact strings to paste into ChatGPT.
 *
 * The name and the description are offered as copyable text rather than described in
 * prose, because both are load-bearing: ChatGPT matches on the name to address the
 * connector and reads the description to decide whether to load its tools at all. A
 * connector called "my pc" with a description the user invented is one the model may
 * never reach for, and that failure looks exactly like the app being broken.
 */
function connectorCards(next: AppState): HTMLElement[] {
  const { status, config } = next;
  return status.surfaces
    .filter((surface) => surface.id !== 'desktop' || (next.platform?.desktopAutomation ?? true))
    .map((surface) => {
    const card = el('div', `connector is-${surface.state}`);

    const head = el('div', 'connector-head');
    head.append(
      el('h4', '', surface.connectorName),
      el('span', 'tag', surface.optional ? tr('connector.optional') : tr('connector.required')),
      el('span', `pill is-${surface.state}`, tr(SURFACE_STATE_KEYS[surface.state]))
    );
    card.append(head, el('p', 'hint', surface.cardSummary));

    if (!surface.available) {
      card.append(el('p', 'hint', surface.detail));
      return card;
    }

    card.append(copyRow(tr('connector.name'), surface.connectorName, tr('connector.name')));
    card.append(copyRow(tr('connector.description'), surface.description, tr('connector.description')));

    // On the OpenAI method the connector is picked from a list of tunnels instead of
    // pasted as a URL, so showing a loopback address there would only mislead.
    const url =
      surface.publicUrl ?? (config.tunnel.kind === 'manual' ? surface.localUrl : null);
    if (url) {
      card.append(copyRow(tr('connector.serverUrl'), url, 'URL'));
      card.append(
        el('p', 'hint', tr('connector.urlWarning'))
      );
    } else if (config.tunnel.kind === 'openai') {
      card.append(
        el(
          'p',
          'hint',
          surface.id === 'desktop' && !config.tunnel.desktopTunnelId
            ? tr('connector.desktopTunnelFirst')
            : tr('connector.chooseTunnel')
        )
      );
    }

    if (surface.detail && surface.state === 'error') card.append(el('p', 'hint is-warn', surface.detail));

    // Published is only half the story. "Live" says this app is serving the connector;
    // it says nothing about whether the user ever created it in ChatGPT, and with two
    // connectors a single app-wide "ChatGPT called us" line cannot tell them apart.
    if (surface.state === 'live') {
      card.append(
        surface.lastRequestAt === null
          ? el('p', 'hint is-warn', tr('connector.notCreated'))
          : el(
              'p',
              'hint',
              surface.lastToolCallAt === null
                ? tr('connector.connectedNoTool', { ago: displayAgo(surface.lastRequestAt) })
                : tr('connector.toolRan', { ago: displayAgo(surface.lastToolCallAt) })
            )
      );
    }

    if (surface.tools.length > 0) {
      card.append(el('p', 'hint', tr('connector.tools', { tools: surface.tools.join(', ') })));
    }
    return card;
    });
}

/**
 * The Health card's plain-fact list: what is actually happening in the background,
 * in the order you would ask about it. A field the tunnel could not report shows a
 * dash rather than a plausible-looking number.
 */
function facts(next: AppState): HTMLElement[] {
  const { status, config } = next;
  const rows: [string, string, boolean?][] = [];
  const health = status.health;

  // Canonical v1 component health sits above the transport-specific facts below. Keep the
  // detailed tunnel diagnostics: the canonical rows answer "which layer is unhealthy?", while
  // the existing rows answer "what exactly did that layer report?".
  for (const component of next.systemHealth ?? []) {
    rows.push([
      tr(`health.component.${component.id}` as MessageKey),
      tr(`health.state.${component.state}` as MessageKey),
      component.state === 'degraded' || component.state === 'failed'
    ]);
  }

  if (isRunning(status.state)) {
    rows.push([tr('health.route'), health?.route ?? tr('health.starting')]);
    rows.push([
      tr('health.pollErrors'),
      health?.pollErrors === null || health?.pollErrors === undefined
        ? '—'
        : String(health.pollErrors),
      (health?.pollErrors ?? 0) > 0
    ]);
    const probe = health?.probe ?? null;
    rows.push([
      tr('health.tunnelToApp'),
      probe ?? tr('health.checking'),
      probe !== null && probe !== 'ok' && probe !== 'success' && probe !== 'healthy'
    ]);
    rows.push([tr('health.uptime'), duration(health?.uptimeSeconds ?? null)]);
    // Requests but no tool call is what an account with Developer mode switched off
    // looks like from here, and it is invisible in every other number on this card.
    if (status.lastRequestAt !== null) {
      rows.push([
        tr('health.chatgptRanTool'),
        status.lastToolCallAt === null ? tr('health.neverDeveloperMode') : displayAgo(status.lastToolCallAt),
        status.lastToolCallAt === null
      ]);
    }
    if (health?.clientVersion) rows.push([tr('health.tunnelClient'), health.clientVersion]);
    if (status.localUrl) rows.push([tr('health.localServer'), status.localUrl.replace(/^https?:\/\//, '')]);
  } else {
    rows.push([tr('health.route'), tr('health.notRunning')]);
  }

  rows.push([
    tr('health.toolsVisible'),
    tr('health.availableFolders', { tools: toolsOn(next), folders: config.roots.filter((root) => root.enabled !== false).length })
  ]);

  return rows.map(([label, value, bad]) => {
    const row = el('div', 'fact');
    const code = el('code', bad ? 'is-bad' : '', value);
    // The row is cut to fit, so the full value has to stay reachable somehow.
    code.title = value;
    row.append(el('span', '', label), code);
    return row;
  });
}

/**
 * Repaints only what ages: the two numbers and the header note. Runs every second so
 * "verified 8s ago" keeps counting between reports instead of freezing.
 */
function paintClock(): void {
  if (!state) return;
  const { status } = state;
  const running = isRunning(status.state);
  const connected = status.state === 'connected';

  const handshake = $('bigHandshake');
  handshake.textContent = displayAgo(status.handshakeAt, true);
  handshake.className = connected ? '' : status.state === 'offline' ? 'is-bad' : 'is-cold';

  const request = $('bigRequest');
  request.textContent = displayAgo(status.lastRequestAt, true);
  request.className = status.lastRequestAt === null ? 'is-cold' : '';

  $('liveNote').textContent = running
    ? status.handshakeAt === null
      ? tr('home.noHandshake')
      : tr('home.verifiedAgo', { ago: displayAgo(status.handshakeAt) })
    : '';
}

window.setInterval(paintClock, 1000);

function step(name: string): HTMLElement {
  return document.querySelector<HTMLElement>(`[data-step="${name}"]`)!;
}

/** Builds "text <strong>bold</strong> text" without touching innerHTML. */
function frag(before: string, bold: string, after: string): DocumentFragment {
  const f = document.createDocumentFragment();
  f.append(before, el('strong', '', bold), after);
  return f;
}

// ------------------------------------------------------------------- log

/**
 * Anything the user might have to act on, counted so problems are never buried.
 *
 * Counted from the rows the feed still holds, not from everything that ever arrived.
 * The feed keeps 500 lines and drops the rest, so a running total drifted away from
 * what the Problems filter could actually show: "4 problems" above an empty list,
 * which reads as the filter being broken rather than as the rows having aged out.
 */
function paintProblems(): void {
  const problems = $('fullFeed').querySelectorAll('p.bad').length;
  for (const id of ['homeProblems', 'logProblems']) {
    const badge = $(id);
    badge.hidden = problems === 0;
    badge.textContent = problems === 1 ? tr('home.problemOne') : tr('home.problemCount', { count: problems });
  }
}

/**
 * Splits a log line into a short subject and the rest, so the eye can scan the left
 * column. "tunnel: no such host" and "request POST /mcp → 200" both work.
 */
function splitMessage(message: string): [string, string] {
  const colon = message.indexOf(': ');
  if (colon > 0 && colon <= 24) return [message.slice(0, colon), message.slice(colon + 2)];
  const space = message.indexOf(' ');
  if (space > 0 && space <= 24) return [message.slice(0, space), message.slice(space + 1)];
  return [message, ''];
}

function logRow(entry: LogEntry): HTMLElement {
  const [what, rest] = splitMessage(entry.message);
  const line = el('p', entry.level === 'info' ? '' : 'bad');
  if (entry.agent) line.dataset.agent = entry.agent;
  const time = document.createElement('time');
  time.textContent = new Date(entry.time).toLocaleTimeString();
  line.append(time, el('span', 'what', what), el('span', 'rest', rest));
  return line;
}

const FEEDS = ['homeFeed', 'fullFeed'];
const deviceRows = new Map<number, { entry: LogEntry; view: HTMLElement }>();
let logFilter: 'device' | 'all' | 'bad' = 'device';

function paintDevicePanel(): void {
  $('activityDeviceEmpty').hidden = logFilter !== 'device' || deviceRows.size > 0;
  $('activityDeviceScope').hidden = logFilter !== 'device';
  const count = $('activeDeviceRows').childElementCount;
  $('activityRunning').hidden = logFilter === 'bad' || count === 0;
  const liveLabel = tr('activity.activeCount', { count });
  if ($('activityRunningTitle').textContent !== liveLabel) $('activityRunningTitle').textContent = liveLabel;
}

function repaintDeviceRows(): void {
  for (const { entry, view } of deviceRows.values()) paintDeviceReceipt(view, entry, tr);
  paintDevicePanel();
}

function updateDeviceRow(entry: LogEntry): void {
  const action = entry.deviceAction!;
  const previous = deviceRows.get(action.id);
  if (previous && (previous.entry.sequence ?? 0) >= (entry.sequence ?? 0)) return;
  const view = previous?.view ?? el('p');
  paintDeviceReceipt(view, entry, tr);
  deviceRows.delete(action.id);
  deviceRows.set(action.id, { entry, view });
  $(runningReceipt(action) ? 'activeDeviceRows' : 'fullFeed').append(view);
  if (deviceRows.size > ACTIVITY_LIMIT) {
    const evict = [...deviceRows.entries()].find(([, r]) => !runningReceipt(r.entry.deviceAction!)) ?? deviceRows.entries().next().value;
    if (evict) {
      deviceRows.delete(evict[0]);
      evict[1].view.remove();
    }
  }
  paintDevicePanel();
  paintProblems();
  stickToNewest('fullFeed');
}

/**
 * Whether each feed is following the newest line.
 *
 * Remembered rather than measured on every append, because a feed inside a panel that is
 * not on screen has no geometry to measure: `clientHeight` and `scrollHeight` are both 0,
 * every arriving line looks like it was appended at the bottom, and the pin is written as
 * `scrollTop = 0`. That is exactly what the Activity panel did — every line of a session
 * arrived while Home was showing, so opening Activity landed on the oldest line in the
 * buffer and stayed there. A feed is pinned until the user scrolls it up themselves, and
 * scrolling back to the bottom re-pins it.
 */
const pinned = new Map<string, boolean>(FEEDS.map((id) => [id, true]));

function atBottom(view: HTMLElement): boolean {
  return view.scrollTop + view.clientHeight >= view.scrollHeight - 24;
}

/** Puts a feed back on its newest line. Safe on a hidden panel: it is re-applied on show. */
function stickToNewest(id: string): void {
  if (pinned.get(id) === false) return;
  const view = $(id);
  view.scrollTop = view.scrollHeight;
}

for (const id of FEEDS) {
  // Only a real user scroll may unpin. `scroll` also fires for the programmatic pin
  // above, which is harmless: that one always lands at the bottom and re-pins.
  $(id).addEventListener('scroll', () => {
    const view = $(id);
    // A hidden panel reports zeroes; never let that be read as "scrolled away".
    if (view.clientHeight === 0) return;
    pinned.set(id, atBottom(view));
  });
}

function addLogLine(entry: LogEntry): void {
  if (entry.deviceAction) return updateDeviceRow(entry);
  let evicted = false;
  for (const id of FEEDS) {
    const view = $(id);
    const row = logRow(entry);
    row.dataset.systemLog = '';
    view.append(row);
    const rows = view.querySelectorAll('p[data-system-log]');
    if (rows.length > ACTIVITY_LIMIT) {
      if (id === 'fullFeed' && rows[0]?.classList.contains('bad')) evicted = true;
      rows[0]?.remove();
    }
    stickToNewest(id);
  }
  // After the eviction above, so the badge counts what is there rather than what arrived.
  // A quiet run of 500 info lines retires old problems just as surely as a new one adds
  // to them, so both directions have to repaint.
  if (entry.level !== 'info' || evicted) paintProblems();
}

$('logFilter').addEventListener('click', (event) => {
  const button = (event.target as HTMLElement).closest<HTMLButtonElement>('[data-filter]');
  const selected = button?.dataset.filter;
  if (selected !== 'device' && selected !== 'all' && selected !== 'bad') return;
  logFilter = selected;
  for (const other of $('logFilter').querySelectorAll('button')) {
    other.classList.toggle('is-sel', other === button);
    other.setAttribute('aria-pressed', String(other === button));
  }
  $('fullFeed').classList.toggle('only-bad', selected === 'bad');
  $('fullFeed').classList.toggle('only-device', selected === 'device');
  paintDevicePanel();
  // Hiding most of the rows changes what "the bottom" is, so re-pin rather than leaving
  // the view parked at an offset that now belongs to a line the filter removed.
  stickToNewest('fullFeed');
});

function paintCommandSandbox(state: AppState): void {
  const status = state.commandSandbox;
  const line = $('commandSandboxState');
  const prepare = $<HTMLButtonElement>('commandSandboxPrepare');
  if (!status) {
    line.textContent = tr('agents.commandSandboxUnknown');
    line.classList.add('is-warn');
    prepare.hidden = true;
    return;
  }
  if (status.available) {
    line.textContent = tr('agents.commandSandboxReady', { backend: status.backend ?? 'OS' });
    line.classList.remove('is-warn');
  } else {
    const reasonKey =
      status.reason === 'windows_host_preparation_required'
        ? 'agents.commandSandboxReasonHostPrep'
        : status.reason === 'windows_backend_unavailable'
          ? 'agents.commandSandboxReasonBackend'
          : status.reason === 'unsupported_platform'
            ? 'agents.commandSandboxReasonPlatform'
            : 'agents.commandSandboxReasonUnknown';
    line.textContent = tr('agents.commandSandboxUnavailable', { reason: tr(reasonKey) });
    line.classList.add('is-warn');
  }
  prepare.hidden = !status.hostPreparation.required;
  prepare.disabled = false;
}

$('commandSandboxPrepare').addEventListener('click', async () => {
  const button = $<HTMLButtonElement>('commandSandboxPrepare');
  button.disabled = true;
  try {
    const next = await run(api.prepareCommandSandbox());
    if (next) paintCommandSandbox(next);
  } finally {
    button.disabled = false;
  }
});

// --------------------------------------------------------------- wiring

async function addFolder(): Promise<void> {
  const next = await run(api.addRoot());
  if (next) apply(next);
}

async function toggleConnection(): Promise<void> {
  if (!state) return;
  // Mirrors the button label exactly, so a click always does what it says.
  const next = await run(isRunning(state.status.state) ? api.disconnect() : api.connect());
  if (next) apply(next);
}

/** Runs the main-process self-test and lists a line per link in the chain. */
async function runChecks(): Promise<void> {
  const button = $<HTMLButtonElement>('runChecks');
  button.disabled = true;
  $('runChecksLabel').textContent = tr('home.checking');
  try {
    const result = await run(api.runDiagnostics());
    if (!result) return;
    $('checksSummary').textContent = result.summary;
    $('checkList').replaceChildren(
      ...result.checks.map((check) => {
        const li = el(
          'li',
          check.status === 'pass'
            ? 'check is-ok'
            : check.status === 'fail'
              ? 'check is-bad'
              : `check is-${check.status}`
        );
        const mark = el(
          'span',
          'check-mark',
          check.status === 'pass' ? '✓' : check.status === 'fail' ? '!' : check.status === 'skipped' ? '–' : '…'
        );
        const body = el('div');
        body.append(el('strong', '', check.name), el('p', '', check.detail));
        li.append(mark, body);
        return li;
      })
    );
    $('checksBox').hidden = false;
    $('checksBox').scrollIntoView({ block: 'nearest', behavior: 'smooth' });
  } finally {
    button.disabled = false;
    $('runChecksLabel').textContent = tr('home.runChecks');
  }
}

$('runChecks').addEventListener('click', () => void runChecks());
$('closeChecks').addEventListener('click', () => {
  $('checksBox').hidden = true;
});

$('localeSelect').addEventListener('change', () => {
  if (!state) return;
  const locale: Locale = $<HTMLSelectElement>('localeSelect').value === 'th' ? 'th' : 'en';
  applyStaticTranslations(document, locale);
  if (latestUpdateState) paintUpdate(latestUpdateState);
  void save({ locale });
});

$('versionBtn').addEventListener('click', async () => {
  updatePanelRequested = true;
  paintUpdate(latestUpdateState ?? { status: 'checking', currentVersion: '' });
  const next = await run(api.checkForUpdate());
  if (next) paintUpdate(next);
});

$('updateCancel').addEventListener('click', () => {
  updatePanelRequested = false;
  $('updatePanel').hidden = true;
});

$('updateInstall').addEventListener('click', async () => {
  if (latestUpdateState?.status !== 'available') return;
  const next = await run(api.installUpdate());
  if (next) paintUpdate(next);
});

$('themeBtn').addEventListener('click', () => {
  if (!state) return;
  // A save can still be waiting on main-process lifecycle work. Toggle from the latest
  // requested value, not merely the last acknowledged state, or two quick clicks both choose
  // the same target and behave like one click.
  const current = requestedSettings?.ui.theme ?? state.config.ui.theme;
  const next = current === 'dark' ? 'light' : 'dark';
  // Applied immediately so the click feels instant; the save confirms it.
  document.documentElement.dataset.theme = next;
  void save({ theme: next });
});

$('readOnlyBtn').addEventListener('click', () => {
  if (!state) return;
  const current = requestedSettings?.readOnly ?? state.config.readOnly;
  void save({ readOnly: !current });
});

$('addFolder').addEventListener('click', () => void addFolder());
$('addGeminiFolder').addEventListener('click', async () => {
  if (state?.platform?.family !== 'windows' && state?.platform?.family !== 'linux') return;
  const next = await run(api.addGeminiRoot());
  if (next) apply(next);
});
$('wizAddFolder').addEventListener('click', () => void addFolder());

$('wizExpand').addEventListener('click', () => {
  showAllSteps = !showAllSteps;
  if (state) apply(state);
});
$('connectBtn').addEventListener('click', () => void toggleConnection());
$('wizConnect').addEventListener('click', () => void toggleConnection());
const geminiFields = ['geminiMcpUrl', 'geminiClientId', 'geminiClientSecret', 'geminiPin'] as const;
const geminiPairButton = $<HTMLButtonElement>('geminiPair');
const geminiCheckButton = $<HTMLButtonElement>('geminiCheck');
const geminiMessages: Record<GeminiSetupStatus['state'] | 'checking' | 'error', MessageKey> = {
  checking: 'setup.geminiChecking', missing: 'setup.geminiMissing', unreadable: 'setup.geminiUnreadable',
  invalid: 'setup.geminiInvalid', workspace: 'setup.geminiWorkspace', permissions: 'setup.geminiPermissions',
  restart: 'setup.geminiRestart', ready: 'setup.geminiReady', error: 'setup.geminiError'
};
let geminiClearTimer: number | undefined;
let geminiStatus: GeminiSetupStatus | null = null;
let geminiGeneration = 0;
let geminiSettings = '';
let geminiChecking = false;
let geminiPairing = false;
let geminiNotice: MessageKey | undefined;

const geminiDisconnectButton = $<HTMLButtonElement>('geminiDisconnect');
const geminiAddAccountButton = $<HTMLButtonElement>('geminiAddAccount');
let geminiDisconnecting = false;
let geminiAdding = false;
const routeEditor = createGeminiRouteEditor({
  api, tr, changed: paintGeminiSetup,
  unverified() {
    geminiNotice = 'setup.geminiLostFunnel';
    clearGeminiCandidateDetails();
  },
  saved(status) {
    geminiNotice = undefined;
    applyGeminiStatus(status);
  }
});

const zrokEditor = createGeminiZrokEditor({
  document, api, tr, copyRow, changed: paintGeminiSetup,
  tailscaleActive: () => geminiStatus?.listening === true
});

function paintGeminiStages() {
  const status = geminiStatus;
  const valid = status?.state === 'ready';
  const active = valid && status.listening === true;
  const paired = active && status.paired === true;
  const read = paired && status.readSucceeded === true;
  $('geminiStages').hidden = !valid;
  const mapped = routeEditor.mapped;
  const stage = (id: string, key: MessageKey, complete: boolean, confirmed: MessageKey = 'setup.geminiConfirmed') => {
    const label = $(id);
    label.dataset.complete = String(complete);
    label.textContent = tr(key) + ': ' + tr(complete ? confirmed : 'setup.geminiPending');
  };
  stage('geminiLocalStage', 'setup.geminiLocalStage', active);
  // Reading the local route does not prove Gemini can reach or authorize it.
  stage('geminiHttpsStage', 'setup.geminiHttpsStage', mapped, 'setup.geminiMappingCheckedLocally');
  stage('geminiOAuthStage', 'setup.geminiOAuthStage', paired);
  stage('geminiReadStage', 'setup.geminiReadStage', read);

  let next: MessageKey | undefined;
  if (active) {
    if (!mapped && !(routeEditor.legacy && paired)) next = 'setup.geminiRoutePublished';
    else if (!paired) next = $('geminiCandidateDetails').hidden ? 'setup.geminiOAuthDetailsMissing' : 'setup.geminiOAuthNext';
    else if (read) next = 'setup.geminiReadComplete';
    else if (!state?.config.capabilities.read) next = 'setup.geminiNeedRead';
    else next = 'setup.geminiFirstRead';
  }
  const guide = $('geminiFirstRead');
  guide.hidden = !next;
  const text = next ? tr(next, { root: status?.root ?? '' }) : '';
  if (guide.textContent !== text) guide.textContent = text;
}

function paintGeminiSetup(): void {
  const local = geminiChecking ? 'checking' : geminiStatus?.state ?? 'error';
  const details = !$('geminiCandidateDetails').hidden;
  const busy = geminiChecking || geminiPairing || geminiDisconnecting;
  routeEditor.paint(busy);
  geminiPairButton.disabled = busy || routeEditor.busy || details || zrokEditor.listening() ||
    (!routeEditor.reservationDraft && (local !== 'ready' || routeEditor.dirty));
  geminiCheckButton.disabled = busy || routeEditor.busy;
  geminiDisconnectButton.hidden = !geminiStatus?.listening && local !== 'ready';
  geminiDisconnectButton.disabled = busy || routeEditor.busy;
  const accounts = geminiStatus?.listening ? geminiStatus.accounts : undefined;
  geminiAddAccountButton.hidden = !(accounts && geminiStatus?.paired && accounts.paired < accounts.limit);
  geminiAddAccountButton.disabled = busy || routeEditor.busy || details || zrokEditor.listening();
  const accountsHint = $('geminiAccounts');
  accountsHint.hidden = !accounts;
  if (accounts) accountsHint.textContent = tr(accounts.paired >= accounts.limit
    ? 'setup.geminiAccountsFull' : 'setup.geminiAccounts', { count: accounts.paired, limit: accounts.limit });
  $('geminiScope').textContent = geminiStatus?.root ? '/' + geminiStatus.root : '';
  const label = tr('setup.geminiConfigPath');
  const file = document.getElementById('geminiConfigPath') as HTMLInputElement | null;
  const path = geminiStatus?.configPath;
  if (!path) $('geminiConfigFile').replaceChildren();
  else if (file?.value !== path || file.getAttribute('aria-label') !== label) {
    $('geminiConfigFile').replaceChildren(copyRow(label, path, label, { id: 'geminiConfigPath' }));
  }
  const message = geminiChecking ? geminiMessages.checking : geminiNotice ??
    (zrokEditor.listening() ? 'setup.geminiZrokBusy' :
      local !== 'ready' ? geminiMessages[local] : geminiPairing ? (geminiAdding ? 'setup.geminiAddingAccount' : 'setup.geminiPairing')
      : routeEditor.dirty ? 'setup.geminiRouteDirty' : geminiStatus?.listening && geminiStatus.paired
        ? geminiStatus.readSucceeded ? 'setup.geminiReadDone' : 'setup.geminiAuthorized'
        : details && !routeEditor.mapped ? 'setup.geminiDetails'
        : geminiStatus?.listening ? 'setup.geminiActive' : geminiMessages.ready);
  const status = $('geminiStatus');
  status.dataset.state = local;
  const text = tr(message, { root: geminiStatus?.root ?? '' });
  if (status.textContent !== text) status.textContent = text;
  paintGeminiStages();
  zrokEditor.paint();
}

function clearGeminiCandidateDetails(): void {
  window.clearTimeout(geminiClearTimer);
  for (const id of geminiFields) {
    const input = document.getElementById(id) as HTMLInputElement | null;
    if (input) input.value = '';
  }
  $('geminiCopyFields').replaceChildren();
  $('geminiPinField').replaceChildren();
  $('geminiCandidateWorkspace').textContent = '';
  $('geminiCandidateDetails').hidden = true;
  paintGeminiSetup();
}

function applyGeminiStatus(next: GeminiSetupStatus | null) {
  const previous = geminiStatus;
  geminiStatus = next;
  routeEditor.load(next, state?.config.roots ?? []);
  if (state && previous?.root !== next?.root) paintRoots(state.config.roots);
  // A status refresh is not a new authorization. Keep pending, masked fields
  // only for the same route, until the first exchange or the original timeout.
  if (!next || next.state !== 'ready' || next.listening === false || (!next.listening && (previous?.listening || next.issuer))
    || previous?.configPath !== next.configPath
    || previous?.root !== next.root || previous?.issuer !== next.issuer || previous?.port !== next.port
    || (next.paired && !(next.accounts && next.accounts.pending > 0) && document.getElementById('geminiPin'))) clearGeminiCandidateDetails();
  else paintGeminiSetup();
}

async function checkGeminiSetup(notice?: MessageKey, explicit = false): Promise<void> {
  const generation = ++geminiGeneration;
  geminiChecking = true;
  geminiNotice = notice;
  routeEditor.invalidate();
  if (explicit) paintGeminiSetup();
  else clearGeminiCandidateDetails();
  const reply = await api.getGeminiCandidateSetup().catch(() => null);
  if (generation !== geminiGeneration) return;
  geminiChecking = false;
  applyGeminiStatus(reply?.ok ? reply.data : null);
  if (explicit) routeEditor.verifyActive();
}

function syncGeminiSetup(next: AppState): void {
  const supported = next.platform?.family === 'windows' || next.platform?.family === 'linux';
  $('geminiCandidateSetup').hidden = !supported;
  if (!supported) {
    if (geminiSettings) {
      geminiGeneration++;
      geminiSettings = '';
      routeEditor.invalidate();
      clearGeminiCandidateDetails();
    }
    zrokEditor.sync(false, [], '');
    return;
  }
  // Unrelated tunnel status pushes must not clear pairing data or keep reading the disk.
  const { roots, capabilities, readOnly } = next.config;
  const settings = JSON.stringify([roots, capabilities.read, capabilities.search, capabilities.edit, readOnly]);
  zrokEditor.sync(true, roots, settings);
  if (geminiSettings === settings) return paintGeminiSetup();
  geminiSettings = settings;
  void checkGeminiSetup();
}

$('geminiManageFolders').addEventListener('click', () => {
  showTab('home');
  $('rootList').scrollIntoView({ block: 'nearest' });
});
$('geminiClear').addEventListener('click', clearGeminiCandidateDetails);
geminiCheckButton.addEventListener('click', () => void checkGeminiSetup(undefined, true));
geminiDisconnectButton.addEventListener('click', async () => {
  if (geminiDisconnectButton.disabled || geminiDisconnectButton.hidden || (state?.platform?.family !== 'windows' && state?.platform?.family !== 'linux')) return;
  const generation = geminiGeneration;
  geminiDisconnecting = true;
  paintGeminiSetup();
  const reply = await api.disconnectGemini().catch(() => null);
  geminiDisconnecting = false;
  if (generation !== geminiGeneration) return paintGeminiSetup();
  const cancelled = reply?.ok === false && reply.error === 'GEMINI_CANCELLED';
  await checkGeminiSetup(reply?.ok ? 'setup.geminiDisconnected'
    : reply?.error === 'GEMINI_PATH_UNCERTAIN' ? 'setup.geminiPathUncertain'
    : cancelled ? 'setup.geminiDisconnectCancelled' : 'setup.geminiDisconnectFailed', cancelled);
});
async function beginGeminiPairing(add: boolean): Promise<void> {
  const draft = add ? undefined : routeEditor.reservationDraft;
  const button = add ? geminiAddAccountButton : geminiPairButton;
  if (button.disabled || (!draft && geminiStatus?.state !== 'ready') || (state?.platform?.family !== 'windows' && state?.platform?.family !== 'linux')) return;
  const generation = geminiGeneration;
  geminiPairing = true;
  geminiAdding = add;
  geminiNotice = undefined;
  paintGeminiSetup();
  const reply = await (draft ? api.connectGeminiDraft(draft) : add ? api.beginGeminiCandidateSetup({ add: true }) : api.beginGeminiCandidateSetup()).catch(() => null);
  geminiPairing = false;
  geminiAdding = false;
  if (generation !== geminiGeneration) return paintGeminiSetup();
  if (!reply?.ok) {
    await checkGeminiSetup(reply?.error === 'GEMINI_CANCELLED' ? 'setup.geminiCancelled'
      : reply?.error === 'GEMINI_EXTERNAL_FUNNEL' ? 'setup.geminiExternalFunnel'
      : reply?.error === 'GEMINI_PATH_UNCERTAIN' ? 'setup.geminiPathUncertain'
      : reply?.error === 'GEMINI_ZROK_BUSY' ? 'setup.geminiZrokBusy'
      : reply?.error === 'GEMINI_PAIRING_LIMIT' ? 'setup.geminiPairingLimit'
      : reply?.error === 'GEMINI_ROUTE_NOT_READY' ? 'setup.geminiRouteUnknown' : 'setup.geminiFailed');
    return;
  }
  const next = reply.data;
  if (draft) {
    if (!next.setup || next.setup.state !== 'ready' || !next.setup.listening ||
        next.setup.issuer !== draft.issuer || next.setup.port !== draft.port || next.setup.root !== draft.selectedRoot) {
      await checkGeminiSetup('setup.geminiRouteUnknown');
      return;
    }
    // Advance the local profile view before showing credentials for a new URL.
    applyGeminiStatus(next.setup);
  }
  const reused = next.reused === true;
  $('geminiReuseHint').hidden = !reused;
  $('geminiNewClientHint').hidden = reused;
  $('geminiNewPinHint').hidden = reused;
  $('geminiCandidateWorkspace').textContent = next.workspaceLabel;
  $('geminiCandidateDetails').hidden = false;
  paintGeminiSetup();
  if (reused) {
    const label = tr('setup.geminiUrl');
    $('geminiCopyFields').replaceChildren(copyRow(label, next.mcpUrl, label, { id: 'geminiMcpUrl' }));
    $('geminiPinField').replaceChildren();
    await checkGeminiSetup(undefined, true);
    return;
  }
  const values = [next.mcpUrl, next.clientId, next.clientSecret, next.pin];
  const names: MessageKey[] = ['setup.geminiUrl', 'setup.geminiClientId', 'setup.geminiClientSecret', 'setup.geminiPin'];
  const rows = geminiFields.map((id, index) => {
    const label = tr(names[index]!);
    return copyRow(label, values[index] ?? '', label, {
      id, privateValue: id === 'geminiClientSecret' || id === 'geminiPin' || id === 'geminiClientId'
    });
  });
  $('geminiCopyFields').replaceChildren(...rows.slice(0,3));
  $('geminiPinField').replaceChildren(rows[3]!);
  geminiClearTimer = window.setTimeout(() => {
    geminiNotice = 'setup.geminiExpired';
    clearGeminiCandidateDetails();
  }, 300_000);
  await checkGeminiSetup(undefined, true);
}
geminiPairButton.addEventListener('click', () => void beginGeminiPairing(false));
geminiAddAccountButton.addEventListener('click', () => void beginGeminiPairing(true));

$('pickBinary').addEventListener('click', async () => {
  const next = await run(api.pickBinary());
  if (next) apply(next);
});

function paintLaunchAtLogin(next: LaunchAtLoginState): void {
  const input = $<HTMLInputElement>('launchAtLogin');
  input.checked = next.enabled;
  input.disabled = !next.supported;
  $('launchAtLoginSetting').toggleAttribute('hidden', !next.supported);
}

$('launchAtLogin').addEventListener('change', async () => {
  const next = await run(api.setLaunchAtLogin($<HTMLInputElement>('launchAtLogin').checked));
  if (next) paintLaunchAtLogin(next);
});


for (const id of ['copyLog', 'copyLogText']) {
  $(id).addEventListener('click', async () => {
    const text = await run(api.getLogText(id === 'copyLogText' && logFilter === 'device' ? 'device' : 'all'));
    if (text === null) return;
    const copied = await run(api.writeClipboard(text));
    if (copied) toast(tr('home.activityCopied'));
  });
}

$('copyLogJson').addEventListener('click', async () => {
  const text = await run(api.getLogJson(logFilter === 'device' ? 'device' : 'all'));
  if (text === null) return;
  const copied = await run(api.writeClipboard(text));
  if (copied) toast(tr('home.activityJsonCopied'));
});

function secretFailureText(failure: IpcFailure): string {
  if (failure.errorCode === 'secure_storage_unavailable') return tr('setup.secureStorageUnavailable');
  if (failure.errorCode === 'stored_credentials_unreadable') return tr('setup.secureStorageUnreadable');
  return failure.error;
}

// The API key is written on blur so it is not saved keystroke by keystroke.
$('apiKey').addEventListener('blur', async () => {
  const input = $<HTMLInputElement>('apiKey');
  const submitted = input.value;
  if (submitted === '') return;
  const next = await run(api.setApiKey(submitted), secretFailureText);
  if (next) {
    // Do not erase a newer value typed while safeStorage/IPC was still resolving the previous
    // blur. On failure keep the submitted value too, so the user can retry instead of losing it.
    if (input.value === submitted) input.value = '';
    apply(next);
    toast(tr('home.apiKeyStoredToast'));
  }
});

$('removeApiKey').addEventListener('click', async () => {
  const next = await run(api.setApiKey(''), secretFailureText);
  if (next) {
    apply(next);
    toast(tr('home.apiKeyRemovedToast'));
  }
});

$('recoverStoredCredentials').addEventListener('click', async () => {
  const next = await run(api.resetUnreadableSecrets(), secretFailureText);
  if (!next) return;
  apply(next);
  toast(tr('setup.recoveredStoredCredentials'));
});

for (const id of [
  'autoConnect',
  'minimizeToTray',
  'privacyScreenshots',
  'tunnelKind',
  'tunnelId',
  'desktopTunnelId',
  'linuxDesktopOnCore'
]) {
  $(id).addEventListener('change', () => void save());
}

document.addEventListener('click', (event) => {
  const link = (event.target as HTMLElement).closest<HTMLElement>('[data-link]');
  if (link?.dataset.link) void run(api.openLink(link.dataset.link));
});

api.onStateChanged(apply);
// A renderer can receive live updates while loading its initial snapshot.
// Apply the snapshot once, then only newer observations so a running row
// cannot reappear after its exit was already delivered.
let earlyLogs: LogEntry[] | null = [];
api.onLogEntry(entry => {
  if (earlyLogs === null) return addLogLine(entry);
  earlyLogs.push(entry);
  if (earlyLogs.length > ACTIVITY_LIMIT * 2) earlyLogs.shift();
});
api.onUpdateStateChanged(paintUpdate);

async function refresh(): Promise<void> {
  const next = await run(api.getState());
  if (next) apply(next);
}

buildGroups();

void (async () => {
  await refresh();
  const startup = await run(api.getLaunchAtLogin());
  if (startup) paintLaunchAtLogin(startup);
  const update = await run(api.getUpdateState());
  if (update) paintUpdate(update);
  // A first run has nothing set up, so open on the wizard rather than an empty Home.
  if (state && missingStep(state)?.step === 'folder') showTab('setup');
  try {
    const entries = await run(api.getLog());
    for (const entry of entries ?? []) addLogLine(entry);
    const latestSequence = entries?.at(-1)?.sequence ?? 0;
    for (const entry of earlyLogs ?? []) {
      if ((entry.sequence ?? Infinity) > latestSequence) addLogLine(entry);
    }
  } finally {
    earlyLogs = null;
  }
})();
