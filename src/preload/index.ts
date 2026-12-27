/**
 * The entire renderer-facing API.
 *
 * Each function maps to exactly one named IPC channel. No channel name is ever taken
 * from the caller, so the renderer cannot reach a handler that is not listed here, and
 * ipcRenderer itself is never exposed.
 */

import { contextBridge, ipcRenderer } from 'electron';
import type { AppState, Capabilities, Config, Diagnosis, GeminiRouteCheck, GeminiRouteInput, GeminiSetupStatus, GeminiZrokInput, GeminiZrokStatus, LaunchAtLoginState, LogEntry } from '../shared/types.js';

type Reply<T> = { ok: true; data: T } | { ok: false; error: string; errorCode?: string };

const call = <T>(channel: string, payload?: unknown): Promise<Reply<T>> =>
  ipcRenderer.invoke(channel, payload) as Promise<Reply<T>>;

export interface SettingsPatch {
  capabilities: Capabilities;
  readOnly: boolean;
  tunnel: Config['tunnel'];
  ui: Config['ui'];
}

export type UpdateUiState =
  | { status: 'idle' | 'checking' | 'unsupported'; currentVersion: string }
  | { status: 'current'; currentVersion: string; latestVersion: string }
  | { status: 'available'; currentVersion: string; latestVersion: string; releaseName: string; releaseNotes: string }
  | { status: 'downloading' | 'launched'; currentVersion: string; latestVersion: string }
  | { status: 'error'; currentVersion: string; message: string };

export type RecoveryOperation = 'restart-tunnel';
export interface RecoveryUiResult {
  operation: RecoveryOperation;
  outcome: 'recovered' | 'degraded' | 'failed' | 'requires-user';
  attempts: number;
  reason: 'authority-changed' | 'retry-budget-exhausted' | null;
}

const api = {
  getState: () => call<AppState>('state:get'),
  getLaunchAtLogin: () => call<LaunchAtLoginState>('startup:get'),
  setLaunchAtLogin: (enabled: boolean) => call<LaunchAtLoginState>('startup:set', { enabled }),
  getUpdateState: () => call<UpdateUiState>('update:get'),
  checkForUpdate: () => call<UpdateUiState>('update:check'),
  installUpdate: () => call<UpdateUiState>('update:install'),
  saveSettings: (patch: SettingsPatch, base: SettingsPatch) => call<AppState>('settings:save', { patch, base }),
  addRoot: () => call<AppState>('roots:add'),
  addGeminiRoot: () => call<AppState>('roots:addGemini'),
  setRootProviders: (
    root: Config['roots'][number], patch: { enabled?: boolean; gemini?: 'off' | 'read' | 'edit' }
  ) => call<AppState>('roots:setProviders', { root, patch }),
  removeRoot: (name: string) => call<AppState>('roots:remove', { name }),
  renameRoot: (name: string, newName: string) => call<AppState>('roots:rename', { name, newName }),
  setRootEnabled: (name: string, enabled: boolean) => call<AppState>('roots:setEnabled', { name, enabled }),
  setApiKey: (value: string) => call<AppState>('secret:set', { value }),
  resetUnreadableSecrets: () => call<AppState>('secret:resetUnreadable'),
  pickBinary: () => call<AppState>('binary:pick'),
  connect: () => call<AppState>('connection:connect'),
  disconnect: () => call<AppState>('connection:disconnect'),
  runDiagnostics: () => call<Diagnosis>('diagnostics:run'),
  recoverSystem: (operation: RecoveryOperation) => call<RecoveryUiResult>('recovery:run', operation),
  getLog: () => call<LogEntry[]>('log:get'),
  getLogText: (scope?: 'all' | 'device') => call<string>('log:text', scope),
  getLogJson: (scope?: 'all' | 'device') => call<string>('log:json', scope),
  writeClipboard: (text: string) => call<boolean>('clipboard:write', { text }),
  openLink: (url: string) => call<boolean>('link:open', { url }),
  getGeminiCandidateSetup: () => call<GeminiSetupStatus | null>('gemini-candidate:status'),
  checkGeminiRoute: (route: GeminiRouteInput) => call<GeminiRouteCheck>('gemini-candidate:check-route', route),
  saveGeminiRoute: (route: GeminiRouteInput) => call<GeminiSetupStatus>('gemini-candidate:save-route', route),
  disconnectGemini: () => call<void>('gemini-candidate:disconnect'),
  connectGeminiDraft: (route: GeminiRouteInput) => call<{
    mcpUrl: string; workspaceLabel: string; clientId?: string; clientSecret?: string; pin?: string; reused?: boolean;
    setup: GeminiSetupStatus;
  }>('gemini-candidate:connect-draft', route),
  beginGeminiCandidateSetup: (options?: { add: true }) => call<{
    mcpUrl: string; workspaceLabel: string; clientId?: string; clientSecret?: string; pin?: string; reused?: boolean;
    setup?: never;
  }>('gemini-candidate:begin', options),

  getGeminiZrokStatus: () => call<GeminiZrokStatus | null>('gemini-zrok:status'),
  connectGeminiZrok: (route: GeminiZrokInput) => call<{
    mcpUrl: string; workspaceLabel: string; clientId?: string; clientSecret?: string; pin?: string; reused?: boolean;
    setup: GeminiZrokStatus;
  }>('gemini-zrok:connect', route),
  renewGeminiZrokPairing: () => call<{
    mcpUrl: string; workspaceLabel: string; clientId?: string; clientSecret?: string; pin?: string; reused?: boolean;
    setup: GeminiZrokStatus;
  }>('gemini-zrok:renew'),
  addGeminiZrokAccount: () => call<{
    mcpUrl: string; workspaceLabel: string; clientId?: string; clientSecret?: string; pin?: string; reused?: boolean;
    setup: GeminiZrokStatus;
  }>('gemini-zrok:add-account'),
  stopGeminiZrok: () => call<void>('gemini-zrok:stop'),

  prepareCommandSandbox: () => call<AppState>('commandSandbox:prepare'),

  onStateChanged: (listener: (state: AppState) => void): (() => void) => {
    const wrapped = (_event: unknown, state: AppState): void => listener(state);
    ipcRenderer.on('state:changed', wrapped);
    return () => ipcRenderer.removeListener('state:changed', wrapped);
  },
  onUpdateStateChanged: (listener: (state: UpdateUiState) => void): (() => void) => {
    const wrapped = (_event: unknown, state: UpdateUiState): void => listener(state);
    ipcRenderer.on('update:changed', wrapped);
    return () => ipcRenderer.removeListener('update:changed', wrapped);
  },
  onLogEntry: (listener: (entry: LogEntry) => void): (() => void) => {
    const wrapped = (_event: unknown, entry: LogEntry): void => listener(entry);
    ipcRenderer.on('log:entry', wrapped);
    return () => ipcRenderer.removeListener('log:entry', wrapped);
  }
};

export type AppApi = typeof api;

contextBridge.exposeInMainWorld('api', api);
