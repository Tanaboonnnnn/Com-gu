/** Types shared between the main process and the renderer. No runtime logic here. */

import type { Locale } from './i18n/types.js';

/**
 * One capability per user-facing checkbox. Tools are only registered on the MCP
 * server when their capability is enabled, so a disabled capability is invisible
 * to the model rather than merely refused.
 */
/*
 * Two permissions were removed when the tools were consolidated, because no tool could
 * honour them any more and a checkbox that grants nothing — or worse, less than its
 * label promises — is a lie about the security boundary:
 *
 * - `powershell` and `command` were one tool each. `exec_command` replaced both, and it
 *   runs PowerShell by default, so leaving the pair in place meant "Run executable" was
 *   silently also "Run PowerShell" while the PowerShell checkbox granted nothing at all.
 *   One permission for running commands is what the single tool can actually enforce.
 * - `deleteFolder` had no implementation left: `apply_patch` deletes files, and the patch
 *   format has no way to express removing a directory. Deleting a folder now needs
 *   `exec_command`, which is a permission the user grants deliberately.
 *
 * `config.ts` migrates both keys off existing configs; see the note there.
 */
export const CAPABILITIES = [
  'browse',
  'search',
  'read',
  'metadata',
  'create',
  'edit',
  'move',
  'deleteFile',
  'command',
  'screen',
  'control',
  'clipboardRead',
  'clipboardWrite'
] as const;

export type Capability = (typeof CAPABILITIES)[number];

/** Model-facing Desktop permissions. The macOS/Linux port intentionally leaves these out. */
export const DESKTOP_CAPABILITIES: readonly Capability[] = [
  'screen',
  'control',
  'clipboardRead',
  'clipboardWrite'
];

/**
 * Capabilities that change something outside this app — files on disk, code that
 * runs, or the desktop itself. Blocked outright by read-only mode.
 *
 * `screen` is not here: looking at the screen changes nothing. `control` is, because
 * driving the mouse and keyboard can do anything the user can.
 */
export const WRITE_CAPABILITIES: readonly Capability[] = [
  'create',
  'edit',
  'move',
  'deleteFile',
  'command',
  'control',
  'clipboardWrite'
];

export type Capabilities = Record<Capability, boolean>;

/** Host family reported to the renderer. Desktop automation is capability-gated per host/session. */
export type PlatformFamily = 'windows' | 'macos' | 'linux' | 'other';

export interface PlatformInfo {
  family: PlatformFamily;
  /** Friendly operating-system name for setup/help copy. */
  name: string;
  /** Whether the model-facing Desktop connector can be used on this host. */
  desktopAutomation: boolean;
}

/** Whether this host can protect the credentials/tokens the app persists. */
export interface SecureStorageInfo {
  available: boolean;
  reason:
    | 'available'
    | 'provider_unavailable'
    | 'insecure_linux_fallback'
    | 'credential_access_retryable'
    | 'stored_credentials_unreadable';
  /** Actionable explanation when unavailable; null when the backend is safe to use. */
  detail: string | null;
}

/** OS-owned launch-at-login registration. This is deliberately not part of Config. */
export interface LaunchAtLoginState {
  supported: boolean;
  enabled: boolean;
}

export interface Root {
  /** Virtual name exposed to the model, e.g. "project" for /project. */
  name: string;
  /** Absolute host path. Never sent to the model. */
  path: string;
  /** GPT authority. Missing means enabled for pre-3.3 configs. */
  enabled?: boolean;
  /** Missing only on legacy roots; `read` and `edit` are now one unified Gemini tier. */
  gemini?: 'off' | 'read' | 'edit';
  /** Local grant generations. Off/on between two requests cannot revive the old client. */
  geminiGrantId?: string;
  /** Kept only so legacy paired profiles keep the same pairing filename on upgrade. */
  geminiEditId?: string;
}

// Local Setup only: a non-secret HTTPS origin and port may be shown to the trusted
// main window. Never include OAuth credentials, raw CLI output or filesystem errors.
export interface GeminiRouteInput {
  selectedRoot: string;
  issuer: string;
  port: number;
}

// These labels identify the first cause found by the read-only check, not raw Serve data.
export type GeminiRouteReason = 'foreground-443' | 'other-host-443' | 'incompatible-443' | 'private-443' |
  'root-fallback' | 'ambiguous-mount' | 'namespace-conflict' | 'partial-namespace' |
  'local-port-reserved' | 'unsupported-config' | 'funnel-policy';

export interface GeminiRouteCheck {
  state: 'available' | 'mapped' | 'conflict' | 'not-installed' | 'not-running' |
    'wrong-host' | 'port-busy' | 'invalid' | 'unavailable';
  reason?: GeminiRouteReason;
  issuer?: string;
  /** An exact match owned by a foreground process, not a persistent mapping. */
  foreground?: true;
  /** Advisory only. Main must attest and bind a same-origin reservation before writing. */
  reservationRequired?: true;
}

export interface GeminiAccounts {
  paired: number;
  pending: number;
  limit: number;
}

export interface GeminiSetupStatus {
  state: 'missing' | 'unreadable' | 'invalid' | 'workspace' | 'permissions' | 'ready' | 'restart';
  configPath: string;
  root?: string;
  issuer?: string;
  port?: number;
  listening?: boolean;
  paired?: boolean;
  readSucceeded?: boolean;
  accounts?: GeminiAccounts;
}

/** A managed zrok share is independent of the saved Tailscale setup. */
export interface GeminiZrokInput {
  selectedRoot: string;
  issuer: string;
}

export interface GeminiZrokStatus {
  saved?: GeminiZrokInput;
  listening: boolean;
  autoResume?: boolean;
  resumePending?: boolean;
  paired?: boolean;
  readSucceeded?: boolean;
  accounts?: GeminiAccounts;
  unavailable?: boolean;
  tailscaleActive?: boolean;
  scopeChanged?: boolean;
}

export type TunnelKind = 'openai' | 'cloudflared' | 'manual';

export interface TunnelSettings {
  kind: TunnelKind;
  /**
   * OpenAI tunnel id for the Core connector, format tunnel_<32 hex>. Not a secret.
   *
   * Named without a surface prefix because it predates the split and every existing
   * config on disk carries it; it is migrated to mean Core, which is what it always was.
   */
  tunnelId: string;
  /**
   * OpenAI tunnel id for the optional Desktop connector. Empty when the user has not set
   * one up, which is the normal case.
   *
   * A second id rather than a second channel on the first: `tunnel-client` really does
   * multiplex channels, but ChatGPT's connector UI addresses a tunnel id and normalises
   * everything to the `main` channel, so the extra channels are reachable only from Codex
   * and the API (`docs/tool-surface.md` §6.5). One id per connector is what actually works.
   */
  desktopTunnelId: string;
  /** Opt-in only for a private, single-owner Linux Core connector. */
  linuxDesktopOnCore?: boolean;
  /** Optional explicit path to tunnel-client / cloudflared. */
  binaryPath: string;
}

export interface UiPrefs {
  minimizeToTray: boolean;
  autoConnect: boolean;
  /** Default screenshots to the active window instead of the whole primary monitor. */
  privacyScreenshots: boolean;
  /** Explicit choice, never inherited from the OS: the window looks how you left it. */
  theme: 'light' | 'dark';
  locale: Locale;
}

/**
 * Session recording. On by default: unlike the diagnostics log this one writes what
 * happened to disk and keeps it, but the timeline, Compact & resume and the agent
 * features are all reads of that record, so an app with it off is an app with its
 * reason for existing switched off. It stays a switch, and an explicit `false` is
 * never overridden.
 *
 * The same switch starts the local bridge the Chrome extension talks to: recording
 * without the extension only sees our own tool calls, and the extension has nothing
 * to report to if nothing is recording.
 */
export interface SessionSettings {
  record: boolean;
  /** Days of history kept. 0 keeps everything. */
  retainDays: number;
  /** Estimated tokens at which the app starts suggesting a compaction. */
  advisoryTokens: number;
  /** Estimated tokens at which that suggestion becomes urgent. */
  limitTokens: number;
}

/**
 * Automatic Compact & Resume.
 *
 * The whole of it: whether it fires, and at what size. There is no provider to choose and
 * no model to configure, because there is one way a session is compacted — the chat writes
 * its own brief and the app moves the session to a fresh chat carrying it.
 */
export interface CompactionSettings {
  /**
   * Compact without being asked, once a conversation grows past `autoTokens`.
   *
   * On, at the ceiling. Compaction ends the chat someone is working in and opens a fresh
   * one; that is the right trade when the alternative is hitting the ceiling mid-thought.
   */
  auto: boolean;
  /** Estimated recorded tokens at which automatic compaction fires. */
  autoTokens: number;
}

/**
 * The reasoning budget asked of the goal model, in OpenRouter's own vocabulary.
 *
 * `default` sends no `reasoning` block at all, which is what the provider's own default
 * means. Every other value is passed through as `reasoning: { effort }` — a model that has
 * no reasoning mode ignores it, so the setting is safe to leave alone.
 */
export const GOAL_REASONING_LEVELS = ['default', 'minimal', 'low', 'medium', 'high'] as const;
export type GoalReasoning = (typeof GOAL_REASONING_LEVELS)[number];

/**
 * The goal loop: a second model, standing in for the user, that keeps a chat going.
 *
 * When ChatGPT finishes a turn, the recorded conversation — every user message and every
 * final ChatGPT answer, and nothing else — is sent to an OpenRouter model with an editable
 * continuation-gate instruction. A completion claim produces `NO_REPLY`; only a concrete
 * requested item the final answer explicitly leaves unfinished becomes a user message.
 *
 * Off by default, and useless without an OpenRouter API key: the key is the credential the
 * whole feature runs on, so the UI says so rather than failing quietly at the first turn.
 */
export interface GoalSettings {
  enabled: boolean;
  /** An OpenRouter model id, exactly as its `/models` listing spells it. */
  model: string;
  reasoning: GoalReasoning;
  /** Editable continuation-gate instruction sent as the OpenRouter system message. */
  prompt: string;
  /**
   * Editable driver instruction used instead of `prompt` once a chat carries its own goal.
   *
   * Two prompts rather than one switch, because the two jobs disagree about where the finish
   * line comes from: the gate infers it from the conversation, the driver is handed it. Both
   * are editable for the same reason the gate always was — the shipped wording is a starting
   * point, and the person whose chat gets typed into is the one who should own it.
   */
  objectivePrompt: string;
}

/**
 * Experimental multi-agent mode. Disabled by default and deliberately hard to turn on
 * by accident: several ChatGPT tabs driving the same filesystem is a real risk.
 */
export interface MultiAgentSettings {
  enabled: boolean;
  /** Upper bound on workers the prime agent may create. */
  maxWorkers: number;
}

export const BROWSER_FAMILIES = ['brave', 'chrome', 'edge', 'chromium'] as const;
export type BrowserFamily = (typeof BROWSER_FAMILIES)[number];
export type BrowserPreference = 'prime' | BrowserFamily;

export interface BrowserSettings {
  preference: BrowserPreference;
}

export interface Config {
  roots: Root[];
  capabilities: Capabilities;
  readOnly: boolean;
  browser: BrowserSettings;
  tunnel: TunnelSettings;
  ui: UiPrefs;
  sessions: SessionSettings;
  compaction: CompactionSettings;
  multiAgent: MultiAgentSettings;
  goal: GoalSettings;
}

export type ConnectionState =
  | 'disconnected'
  | 'starting-server'
  | 'connecting-tunnel'
  | 'connected'
  /** Server and tunnel are up, but this PC currently cannot reach OpenAI. */
  | 'offline'
  | 'auth-failed'
  | 'tunnel-unavailable';

/**
 * What the tunnel program reports about itself, refreshed on the same 15s tick that
 * decides connected-vs-offline. Every field is null when it could not be read, so the
 * UI can say "unknown" instead of inventing a number.
 */
export interface TunnelHealth {
  /** Failed control-plane polls since the tunnel started. */
  pollErrors: number | null;
  uptimeSeconds: number | null;
  /** Where and how it reaches OpenAI, e.g. "api.openai.com · direct". */
  route: string | null;
  /** Whether the tunnel can reach our own local server: "ok" or a failure word. */
  probe: string | null;
  clientVersion: string | null;
}

export interface ConnectionStatus {
  state: ConnectionState;
  /** Short human-readable explanation, safe to display. Never contains secrets. */
  detail: string;
  /** Public URL to paste into ChatGPT, for the cloudflared/manual paths only. */
  publicUrl: string | null;
  /** Loopback URL of the local MCP endpoint, shown for the manual path. */
  localUrl: string | null;
  /**
   * Epoch ms of the last round trip to OpenAI the tunnel actually completed, or null
   * when nothing has been proven yet. This is what separates "we think we are
   * connected" from "we know we were connected N seconds ago".
   */
  handshakeAt: number | null;
  /** Epoch ms of the last request ChatGPT sent to this app, end-to-end proof. */
  lastRequestAt: number | null;
  /**
   * Epoch ms of the last tool ChatGPT actually ran. Requests arriving with no tool
   * call ever following is the signature of Developer mode being off in ChatGPT.
   */
  lastToolCallAt: number | null;
  /** The tunnel's own view of itself, or null when no tunnel is running. */
  health: TunnelHealth | null;
  /**
   * One entry per model-facing connector, in setup order.
   *
   * This app publishes more than one MCP server — a required coding connector and an
   * optional desktop one — and the user has to create each in ChatGPT by hand. So the
   * status carries everything that setup needs as data rather than as prose the user has
   * to reconstruct: the exact name to type, the exact description to paste, the URL, and
   * whether that particular connector is currently live.
   */
  surfaces: SurfaceStatus[];
}

/** The identifiers of the connectors this app publishes. Mirrors `mcp/surfaces.ts`. */
export type SurfaceId = 'core' | 'desktop';

export interface SurfaceStatus {
  id: SurfaceId;
  /** Exactly what the user should name the connector in ChatGPT. */
  connectorName: string;
  /** Exactly what the user should paste as its description. */
  description: string;
  /** One line in the app's own voice, for the setup card. */
  cardSummary: string;
  /** False for a connector the app cannot work without. */
  optional: boolean;
  /**
   * Whether this connector can do anything under the current permissions. A Desktop
   * connector with neither screen nor control access would advertise an empty tool list,
   * which is worse for the user than not being offered at all.
   */
  available: boolean;
  /** Loopback URL of this surface's MCP endpoint, or null when the server is stopped. */
  localUrl: string | null;
  /** Public URL to paste into ChatGPT, when the transport in use produces one. */
  publicUrl: string | null;
  /** Tools this connector will advertise right now. */
  tools: string[];
  state: SurfaceConnectionState;
  /** Short human-readable explanation. Never contains secrets. */
  detail: string;
  /**
   * When ChatGPT last reached *this* connector, and last ran one of its tools.
   *
   * `state` is only ever our side of the wire — whether we published it. These two are the
   * other side: proof the user really created this connector in ChatGPT and that the model
   * is allowed to call it. With an optional second connector the difference matters, since
   * a healthy Core says nothing about whether Desktop was ever added.
   */
  lastRequestAt: number | null;
  lastToolCallAt: number | null;
}

export type SurfaceConnectionState =
  /** Not being published: unavailable, or optional and not configured. */
  | 'off'
  | 'starting'
  | 'live'
  | 'error';

/** One link in the chain from ChatGPT to this PC, as reported by the self-test. */
export interface Check {
  name: string;
  /** Explicit execution state; unknown is never presented as a pass. */
  status: 'pass' | 'fail' | 'skipped' | 'not-run';
  /** Backward-compatible boolean projection used by older renderer/test consumers. */
  ok: boolean | null;
  detail: string;
}

export interface Diagnosis {
  checks: Check[];
  /** One-line verdict for the top of the UI. */
  summary: string;
}

/** A local display receipt, intentionally incapable of carrying argv, paths, I/O or handles. */
export interface DeviceAction {
  id: number;
  source: 'core' | 'desktop' | 'gemini';
  action: 'exec_command' | 'write_stdin' | 'apply_patch' | 'files_patch_v1' | 'read' | 'find' | 'view_image' | 'observe' | 'computer';
  phase: 'launch_unconfirmed' | 'running' | 'exited' | 'completed' | 'not_started' | 'failed' | 'unknown';
  actor?: string;
  requested?: string;
  batchSize?: number;
  shell?: 'zsh' | 'bash' | 'powershell' | 'sh' | 'cmd';
  launcher?: 'shell' | 'sandbox';
  startedAt?: number;
  elapsedMs?: number;
  exitCode?: number;
  signal?: string | number;
  /** Only the patch implementation can supply a positive observed count. Omitted is unknown. */
  changedFiles?: number;
}

export const ACTIVITY_LIMIT = 500;

export interface LogEntry {
  time: number;
  /** Monotonic within this main process, to merge a snapshot with concurrent live entries. */
  sequence?: number;
  deviceAction?: DeviceAction;
  level: 'info' | 'warn' | 'error';
  message: string;
  /** Agent that caused this line, in multi-agent mode only. Absent otherwise. */
  agent?: string;
}

export interface ExtensionPairingView {
  approvedOrigin: string | null;
  pendingOrigin: string | null;
}

/** What the renderer needs to know about the extension bridge, without any secrets. */
export interface BridgeStatus {
  running: boolean;
  port: number | null;
  /** Durable authorization: true once a browser extension has been issued this app's token. */
  paired: boolean;
  /** Live presence: true only while this app process has heard from the extension recently. */
  present: boolean;
  /** Epoch ms of the last message from the extension, or null. */
  lastSeenAt: number | null;
}

export type CanonicalHealthState =
  | 'healthy'
  | 'starting'
  | 'degraded'
  | 'disconnected'
  | 'recovering'
  | 'failed';

export type SystemHealthComponentId =
  | 'desktop'
  | 'mcp-core'
  | 'tunnel'
  | 'browser-bridge'
  | 'extension'
  | 'prime'
  | 'workers';

export interface SystemHealthComponent {
  id: SystemHealthComponentId;
  state: CanonicalHealthState;
  detail: string;
}

export type UpdateArch = 'x64' | 'arm64';
export type UpdatePlatform = 'win32' | 'darwin' | 'linux';
export type UpdateLinuxFormat = 'appimage' | 'deb';
export type UpdateTarget =
  | { platform: 'win32'; arch: UpdateArch }
  | { platform: 'darwin'; arch: 'arm64' }
  | { platform: 'linux'; arch: UpdateArch; linuxFormat: UpdateLinuxFormat };

export interface UpdateAsset {
  name: string;
  url: string;
}

export type UpdateCheckResult =
  | { status: 'current'; currentVersion: string; latestVersion: string }
  | {
      status: 'available';
      currentVersion: string;
      latestVersion: string;
      releaseName: string;
      releaseNotes: string;
      releaseUrl: string;
      /** Exact installer for this host plus SHA256SUMS.txt; no arbitrary release assets. */
      assets: UpdateAsset[];
    }
  | { status: 'error'; currentVersion: string; message: string };

export type UpdateDownloadResult =
  | { status: 'downloaded'; version: string; installerPath: string; sha256: string }
  | { status: 'error'; message: string };

/** Compatibility helper: legacy settings cannot enable a retired companion. */
export function browserExtensionRequired(_config: Pick<Config, 'sessions' | 'multiAgent'>): boolean {
  return false;
}

export interface AppState {
  config: Pick<Config, 'roots' | 'capabilities' | 'readOnly' | 'tunnel' | 'ui'>;
  status: ConnectionStatus;
  platform: PlatformInfo;
  secureStorage: SecureStorageInfo;
  /** True only after the main process observed an encrypted blob the available OS provider cannot open. */
  storedCredentialsUnreadable: boolean;
  /** A decrypt attempt failed ambiguously; retry/unlock OS storage before offering reset/recovery. */
  storedCredentialsAccessFailed: boolean;
  /** True when an OpenAI control-plane API key is stored. The key itself never leaves the main process. */
  hasApiKey: boolean;
  /** Resolved path of the tunnel binary we would run, or null if we cannot find one. */
  resolvedBinary: string | null;
  /** Version of the tunnel-client copy shipped inside the app, for diagnostics. */
  bundledTunnelVersion: string | null;
  /** Canonical component health projection; transport details stay in status. */
  systemHealth: SystemHealthComponent[];
  /** Renderer-safe OS command-confinement readiness; never includes native helper/root paths. */
  commandSandbox?: CommandSandboxRuntimeStatus;
}

export type CommandSandboxUnavailableReason =
  | 'windows_backend_unavailable'
  | 'windows_host_preparation_required'
  | 'unsupported_platform';

export type CommandSandboxHostPreparationStep = 'prepare-system-drive' | 'prepare-null-device';

export interface CommandSandboxRuntimeStatus {
  available: boolean;
  filesystemConfinement: 'os-enforced' | 'unavailable';
  backend: string | null;
  reason: CommandSandboxUnavailableReason | null;
  hostPreparation: {
    required: boolean;
    steps: CommandSandboxHostPreparationStep[];
  };
}

export const DEFAULT_CAPABILITIES: Capabilities = {
  browse: true,
  search: true,
  read: true,
  metadata: true,
  create: false,
  edit: false,
  move: false,
  deleteFile: false,
  command: false,
  screen: false,
  control: false,
  clipboardRead: false,
  clipboardWrite: false
};

export const CAPABILITY_LABELS: Record<Capability, string> = {
  browse: 'Browse folders',
  search: 'Search files',
  read: 'Read files',
  metadata: 'File metadata',
  create: 'Create files',
  edit: 'Edit files',
  move: 'Move / rename',
  deleteFile: 'Delete files',
  command: 'Run commands',
  screen: 'See the screen',
  control: 'Control mouse and keyboard',
  clipboardRead: 'Read clipboard',
  clipboardWrite: 'Write clipboard'
};

/**
 * One short line per capability, shown under its checkbox when the group is expanded.
 *
 * A clause, not a paragraph. Which MCP tools a permission actually turns on is a separate
 * fact and is listed separately — see CAPABILITY_TOOLS — because that list is the part
 * that goes stale when the tool surface is consolidated, and a sentence with the tool name
 * buried in it is a sentence nobody rewrites when the tool is renamed.
 */
export const CAPABILITY_DETAILS: Record<Capability, string> = {
  browse: 'List what is inside an approved folder.',
  search: 'Find files by name or glob, and text inside them.',
  read: 'Read text in ranges, and open local images into vision.',
  metadata: 'Size, dates and line count, without the contents.',
  create: 'Add new files, and the folders they need.',
  edit: 'Exact edits, applied atomically across files.',
  move: 'Move or rename, both ends inside approved folders.',
  deleteFile: 'Permanent — there is no Recycle Bin.',
  command: 'Ordinary ChatGPT shell commands run as your local user and can access files outside approved folders. Only Run-scoped commands are confined by the OS to WorkspaceScope.',
  screen: 'Screenshots, open windows, and the controls on them.',
  control: 'Moves the pointer, clicks, types and presses keys, as you.',
  clipboardRead: 'Read the current clipboard text.',
  clipboardWrite: 'Replace the clipboard without focus or keystrokes.'
};

/**
 * The MCP tools each permission actually exposes.
 *
 * Kept beside the capability list rather than written into the prose above, so the tool
 * selector shows what this build really registers. `read` carries `view_image` as well as
 * `read`; `find` exists only where running commands is switched off, which is why it is
 * marked rather than listed flatly (see SurfaceRegistrar.findExposed).
 */
export const CAPABILITY_TOOLS: Record<Capability, readonly string[]> = {
  browse: ['read'],
  search: ['read', 'find'],
  read: ['read', 'view_image'],
  metadata: ['read'],
  create: ['apply_patch'],
  edit: ['apply_patch'],
  move: ['apply_patch'],
  deleteFile: ['apply_patch'],
  command: ['exec_command', 'write_stdin'],
  screen: ['observe'],
  control: ['computer'],
  clipboardRead: ['computer'],
  clipboardWrite: ['computer']
};
