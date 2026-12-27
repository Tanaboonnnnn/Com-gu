/**
 * The settings handler, exercised through the channel the renderer actually uses.
 */

import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

type Handler = (event: unknown, payload: unknown) => Promise<unknown>;
const handlers = new Map<string, Handler>();

vi.mock('electron', () => ({
  ipcMain: {
    handle: (channel: string, handler: Handler) => handlers.set(channel, handler),
    removeHandler: (channel: string) => handlers.delete(channel)
  },
  BrowserWindow: class {},
  clipboard: { readText: () => '', writeText: () => undefined },
  dialog: { showOpenDialog: async () => ({ canceled: true, filePaths: [] }) },
  shell: { openExternal: vi.fn(async () => undefined), openPath: vi.fn(async () => '') },
  nativeTheme: { themeSource: 'system' },
  safeStorage: {
    isAsyncEncryptionAvailable: vi.fn(async () => true),
    getSelectedStorageBackend: vi.fn(() => 'gnome_libsecret'),
    encryptStringAsync: vi.fn(async (value: string) => Buffer.from(value, 'utf8')),
    decryptStringAsync: vi.fn(async (buffer: Buffer) => ({ result: buffer.toString('utf8'), shouldReEncrypt: false }))
  },
  app: { getPath: () => '', getVersion: vi.fn(() => '0.0.0'), getAppPath: () => process.cwd(), isPackaged: false }
}));

const updaterCheck = vi.fn();
const updaterDownload = vi.fn();
const updaterInstall = vi.fn();
const recoveryRun = vi.fn();
vi.mock('../src/main/updater.js', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../src/main/updater.js')>();
  return {
    ...actual,
    checkForUpdate: updaterCheck,
    downloadUpdate: updaterDownload,
    installDownloadedUpdate: updaterInstall
  };
});

vi.mock('../src/main/recovery.js', () => ({
  recoverSystem: recoveryRun
}));

const { defaultConfig, getConfig, initConfigPath, saveConfig } = await import('../src/main/config.js');
const {
  deleteAllSecrets,
  getSecret,
  initSecretsPath,
  resetSecretsCacheForTests,
  setSecret
} = await import('../src/main/secrets.js');
const { flushDurable, initDurableStore, readDurable, writeDurableNow } = await import('../src/main/durable.js');
const { registerIpc, checkForUpdatesInBackground, setGeminiCandidateSetup } = await import('../src/main/ipc.js');
const { app, nativeTheme, safeStorage, shell } = await import('electron');
const { resetWorkspaces, setWorkspaceFor, workspaceEntries } = await import('../src/main/workspace.js');
const { makeTempDir, removeTempDir } = await import('./helpers.js');

let dir: string;

let currentWindow: {
  setBackgroundColor: ReturnType<typeof vi.fn>;
  isDestroyed: () => boolean;
  webContents: { send: ReturnType<typeof vi.fn> };
} | null = null;

const save = (patch: unknown, base: unknown = getConfig()): Promise<any> =>
  handlers.get('settings:save')!(null, { patch, base }) as Promise<any>;
const renameRoot = (payload: unknown): Promise<any> => handlers.get('roots:rename')!(null, payload) as Promise<any>;
const removeRoot = (payload: unknown): Promise<any> => handlers.get('roots:remove')!(null, payload) as Promise<any>;
const setRootEnabled = (payload: unknown): Promise<any> => handlers.get('roots:setEnabled')!(null, payload) as Promise<any>;

beforeAll(async () => {
  dir = await makeTempDir('clf-ipc-');
  initConfigPath(dir);
  initSecretsPath(dir);
  initDurableStore(dir);
  registerIpc(() => currentWindow as any);
});

afterAll(async () => {
  await flushDurable();
  await removeTempDir(dir);
});

beforeEach(async () => {
  currentWindow = null;
  nativeTheme.themeSource = 'system';
  vi.mocked(safeStorage.isAsyncEncryptionAvailable).mockResolvedValue(true);
  vi.mocked(safeStorage.encryptStringAsync).mockImplementation(async (value: string) => Buffer.from(value, 'utf8'));
  vi.mocked(safeStorage.decryptStringAsync).mockImplementation(async (buffer: Buffer) => ({
    result: buffer.toString('utf8'),
    shouldReEncrypt: false
  }));
  vi.mocked(shell.openPath).mockReset().mockResolvedValue('');
  vi.mocked(shell.openExternal).mockReset().mockResolvedValue(undefined);
  vi.mocked(app.getVersion).mockReset().mockReturnValue('0.0.0');
  updaterCheck.mockReset();
  updaterDownload.mockReset();
  updaterInstall.mockReset();
  resetWorkspaces();
  await saveConfig({
    ...defaultConfig(),
    roots: [{ name: 'ipc-workspace', path: dir }],
    sessions: { ...defaultConfig().sessions, record: true },
    multiAgent: { enabled: true, maxWorkers: 3 }
  });
});

it('keeps Gemini checks and pairing in the main window, without exposing internal failures', async () => {
  const mainFrame = {};
  const webContents = { send: vi.fn(), mainFrame };
  currentWindow = { isDestroyed: () => false, webContents, setBackgroundColor: vi.fn() };
  const getStatus = handlers.get('gemini-candidate:status')!;
  const beginPairing = handlers.get('gemini-candidate:begin')!;
  const event = { sender: webContents, senderFrame: mainFrame };
  const missing = { state: 'missing' as const, configPath: 'fixture/gemini-route.json' };
  const status = vi.fn(async () => missing);
  const begin = vi.fn().mockRejectedValueOnce(new Error('Gemini connection was not approved'))
    .mockRejectedValue(new Error('synthetic private details'));
  setGeminiCandidateSetup({ status, begin });
  try {
    for (const invalid of [{ ...event, sender: {} }, { ...event, senderFrame: {} }]) {
      await expect(getStatus(invalid, undefined)).resolves.toMatchObject({ ok: false });
      await expect(beginPairing(invalid, undefined)).resolves.toMatchObject({ ok: false });
    }
    expect(status).not.toHaveBeenCalled();
    await expect(getStatus(event, { profile: 'ignored' })).resolves.toEqual({ ok: true, data: missing });
    expect(status).toHaveBeenCalledExactlyOnceWith();
    expect(begin).not.toHaveBeenCalled();
    status.mockRejectedValueOnce(new Error('synthetic private details'));
    await expect(getStatus(event, undefined)).resolves.toEqual({ ok: false, error: 'GEMINI_STATUS_FAILED' });
    await expect(beginPairing(event, { route: 'ignored' })).resolves.toEqual({ ok: false, error: 'GEMINI_PAIR_FAILED' });
    expect(begin).not.toHaveBeenCalled();
    await expect(beginPairing(event, undefined)).resolves.toEqual({ ok: false, error: 'GEMINI_CANCELLED' });
    expect(begin).toHaveBeenCalledExactlyOnceWith();
    await expect(beginPairing(event, undefined)).resolves.toEqual({ ok: false, error: 'GEMINI_PAIR_FAILED' });
  } finally { setGeminiCandidateSetup(null); }
  await expect(getStatus(event, undefined)).resolves.toEqual({ ok: true, data: null });
  await expect(beginPairing(event, undefined)).resolves.toEqual({ ok: false, error: 'GEMINI_PAIR_FAILED' });
});

it('scopes Gemini route checks, local saves and revocation to fixed main-window operations', async () => {
  const mainFrame = {};
  const webContents = { send: vi.fn(), mainFrame };
  currentWindow = { isDestroyed: () => false, webContents, setBackgroundColor: vi.fn() };
  const event = { sender: webContents, senderFrame: mainFrame };
  const route = { selectedRoot: 'repo', issuer: 'https://pc.tailnet.ts.net:8443', port: 43827 };
  const check = handlers.get('gemini-candidate:check-route')!;
  const saveRoute = handlers.get('gemini-candidate:save-route')!;
  const revoke = handlers.get('gemini-candidate:disconnect')!;
  expect(check).toBeTypeOf('function');
  expect(saveRoute).toBeTypeOf('function');
  expect(revoke).toBeTypeOf('function');
  const checkRoute = vi.fn().mockResolvedValue({ state: 'available', issuer: route.issuer });
  const saved = { state: 'ready', configPath: 'gemini-route.json', root: 'repo' };
  const save = vi.fn().mockResolvedValue(saved);
  const disconnect = vi.fn().mockResolvedValue(undefined);
  setGeminiCandidateSetup({ status: vi.fn(), begin: vi.fn(), checkRoute, saveRoute: save, disconnect });
  try {
    for (const handler of [check, saveRoute, revoke]) {
      for (const bad of [{ ...event, senderFrame: {} }, { ...event, sender: {} }]) {
        await expect(handler(bad, handler === revoke ? undefined : route)).resolves.toMatchObject({ ok: false });
      }
    }
    for (const bad of [{ ...route, privileged: true }, { ...route, port: 443 }, { ...route, issuer: 'http://localhost' },
      { ...route, selectedRoot: '../repo' }, { ...route, issuer: '' }, null]) {
      await expect(saveRoute(event, bad)).resolves.toMatchObject({ ok: false });
    }
    expect(checkRoute).not.toHaveBeenCalled();
    expect(save).not.toHaveBeenCalled();
    expect(disconnect).not.toHaveBeenCalled();
    await expect(check(event, { ...route, issuer: '' })).resolves.toMatchObject({ ok: true });
    await expect(saveRoute(event, route)).resolves.toEqual({ ok: true, data: saved });
    expect(save).toHaveBeenCalledExactlyOnceWith(route);
    const pathRoute = { ...route, issuer: 'https://pc.tailnet.ts.net/comgu' };
    await expect(check(event, pathRoute)).resolves.toMatchObject({ ok: true });
    await expect(saveRoute(event, pathRoute)).resolves.toEqual({ ok: true, data: saved });
    expect(save).toHaveBeenLastCalledWith(pathRoute);
    for (const issuer of [pathRoute.issuer + '/mcp', route.issuer + '/comgu', 'https://pc.tailnet.ts.net/other']) {
      await expect(saveRoute(event, { ...pathRoute, issuer })).resolves.toMatchObject({ ok: false });
    }
    expect(save).toHaveBeenCalledTimes(2);
    save.mockRejectedValueOnce(new Error('synthetic private data'));
    await expect(saveRoute(event, route)).resolves.toEqual({ ok: false, error: 'GEMINI_ROUTE_FAILED' });
    await expect(revoke(event, undefined)).resolves.toMatchObject({ ok: true });
    expect(disconnect).toHaveBeenCalledExactlyOnceWith();
    disconnect.mockRejectedValueOnce(new Error('GEMINI_CANCELLED'));
    await expect(revoke(event, undefined)).resolves.toEqual({ ok: false, error: 'GEMINI_CANCELLED' });
    await expect(revoke(event, { all: true })).resolves.toEqual({ ok: false, error: 'GEMINI_DISCONNECT_FAILED' });
    expect(disconnect).toHaveBeenCalledTimes(2);
  } finally { setGeminiCandidateSetup(null); }
});

describe('updater IPC boundary', () => {
  it('returns only normalized release state and never exposes release asset URLs', async () => {
    vi.mocked(app.getVersion).mockReturnValue('2.0.2');
    registerIpc(() => currentWindow as any);
    updaterCheck.mockResolvedValueOnce({
      status: 'available',
      currentVersion: '2.0.2',
      latestVersion: '2.1.0',
      releaseName: 'ComGu 2.1.0',
      releaseNotes: 'Safe notes',
      releaseUrl: 'https://example.invalid/release',
      assets: [
        { name: 'ComGu-Setup-x64.exe', url: 'https://example.invalid/installer' },
        { name: 'SHA256SUMS.txt', url: 'https://example.invalid/sums' }
      ]
    });

    const reply = await handlers.get('update:check')!(null, undefined) as any;
    expect(reply.ok).toBe(true);
    expect(reply.data).toEqual({
      status: 'available',
      currentVersion: '2.0.2',
      latestVersion: '2.1.0',
      releaseName: 'ComGu 2.1.0',
      releaseNotes: 'Safe notes'
    });
    expect(JSON.stringify(reply.data)).not.toMatch(/https?:|ComGu-Setup|SHA256SUMS/);
  });

  it('downloads and launches only after the explicit install channel is invoked', async () => {
    vi.mocked(app.getVersion).mockReturnValue('2.0.2');
    registerIpc(() => currentWindow as any);
    updaterCheck.mockResolvedValueOnce({
      status: 'available', currentVersion: '2.0.2', latestVersion: '2.1.0',
      releaseName: 'ComGu 2.1.0', releaseNotes: '', releaseUrl: 'https://example.invalid/release',
      assets: [
        { name: 'ComGu-Setup-x64.exe', url: 'https://example.invalid/installer' },
        { name: 'SHA256SUMS.txt', url: 'https://example.invalid/sums' }
      ]
    });
    await handlers.get('update:check')!(null, undefined);
    expect(updaterDownload).not.toHaveBeenCalled();
    expect(updaterInstall).not.toHaveBeenCalled();

    updaterDownload.mockResolvedValueOnce({
      status: 'downloaded', version: '2.1.0', installerPath: 'C:\\temp\\ComGu-Setup-x64.exe', sha256: 'a'.repeat(64)
    });
    updaterInstall.mockResolvedValueOnce(undefined);
    const installed = await handlers.get('update:install')!(null, undefined) as any;
    expect(installed.ok).toBe(true);
    expect(updaterDownload).toHaveBeenCalledTimes(1);
    expect(updaterInstall).toHaveBeenCalledTimes(1);
    expect(JSON.stringify(installed.data)).not.toContain('C:\\temp');
  });

  const fixture = {
    status: 'available', currentVersion: '2.0.2', latestVersion: '2.1.0',
    releaseName: 'ComGu 2.1.0', releaseNotes: '', releaseUrl: 'https://example.invalid/release',
    assets: [
      { name: 'ComGu-Setup-x64.exe', url: 'https://example.invalid/installer' },
      { name: 'SHA256SUMS.txt', url: 'https://example.invalid/sums' }
    ]
  };
  const check = () => handlers.get('update:check')!(null, undefined) as Promise<any>;
  const install = () => handlers.get('update:install')!(null, undefined) as Promise<any>;

  it('opens a fresh background result without a second feed request, then drops it on refresh failure', async () => {
    vi.mocked(app.getVersion).mockReturnValue('2.0.2');
    registerIpc(() => currentWindow as any);
    const clock = vi.spyOn(Date, 'now').mockReturnValue(10_000);
    try {
      updaterCheck.mockResolvedValueOnce(fixture)
        .mockResolvedValueOnce({ status: 'error', currentVersion: '2.0.2', message: 'HTTP 429' });
      await checkForUpdatesInBackground();
      const opened = await check();
      expect(opened.data.status).toBe('available');
      expect(JSON.stringify(opened.data)).not.toContain('https://');
      expect(updaterCheck).toHaveBeenCalledTimes(1);
      clock.mockReturnValue(70_001);
      expect((await check()).data.status).toBe('error');
      expect(updaterCheck).toHaveBeenCalledTimes(2);
      expect((await install()).data.status).toBe('error');
      expect(updaterDownload).not.toHaveBeenCalled();
    } finally {
      clock.mockRestore();
    }
  });

  it('requires fresh review when an expired offer points to different assets, even on the same version', async () => {
    vi.mocked(app.getVersion).mockReturnValue('2.0.2');
    registerIpc(() => currentWindow as any);
    const clock = vi.spyOn(Date, 'now').mockReturnValue(10_000);
    try {
      updaterCheck.mockResolvedValueOnce(fixture).mockResolvedValueOnce({
        ...fixture, assets: fixture.assets.map(asset => ({ ...asset, url: asset.url + '-changed' }))
      });
      await check();
      clock.mockReturnValue(70_001);
      const result = await install();
      expect(updaterCheck).toHaveBeenCalledTimes(2);
      expect(result.data.status).toBe('available');
      expect(updaterDownload).not.toHaveBeenCalled();
      expect(updaterInstall).not.toHaveBeenCalled();
    } finally {
      clock.mockRestore();
    }
  });

  it('does not race a duplicate install, a concurrent check or a replay after launch', async () => {
    vi.mocked(app.getVersion).mockReturnValue('2.0.2');
    registerIpc(() => currentWindow as any);
    updaterCheck.mockResolvedValue(fixture);
    updaterDownload.mockResolvedValue({ status: 'downloaded', version: '2.1.0', installerPath: 'fixture', sha256: 'a'.repeat(64) });
    updaterInstall.mockResolvedValue(undefined);
    await check();
    const [first] = await Promise.all([install(), install(), check()]);
    expect(first.data.status).toBe('launched');
    expect((await install()).data.status).toBe('launched');
    expect({
      checks: updaterCheck.mock.calls.length,
      downloads: updaterDownload.mock.calls.length,
      installs: updaterInstall.mock.calls.length
    }).toEqual({ checks: 1, downloads: 1, installs: 1 });
  });

  it('allows the explicitly confirmed download only after an identical refresh', async () => {
    vi.mocked(app.getVersion).mockReturnValue('2.0.2');
    registerIpc(() => currentWindow as any);
    const clock = vi.spyOn(Date, 'now').mockReturnValue(10_000);
    try {
      updaterCheck.mockResolvedValueOnce(fixture).mockResolvedValueOnce(structuredClone(fixture));
      updaterDownload.mockResolvedValue({ status: 'downloaded', version: '2.1.0', installerPath: 'fixture', sha256: 'a'.repeat(64) });
      updaterInstall.mockResolvedValue(undefined);
      await check();
      clock.mockReturnValue(70_000);
      expect((await install()).data.status).toBe('launched');
      expect(updaterCheck).toHaveBeenCalledTimes(2);
      expect(updaterDownload).toHaveBeenCalledOnce();
      expect(updaterInstall).toHaveBeenCalledOnce();
    } finally {
      clock.mockRestore();
    }
  });

  it('releases the busy state on unexpected staging or launch errors without disclosing private paths', async () => {
    vi.mocked(app.getVersion).mockReturnValue('2.0.2');
    registerIpc(() => currentWindow as any);
    updaterCheck.mockResolvedValue(fixture);
    updaterDownload.mockRejectedValueOnce(new Error('synthetic-private-detail'))
      .mockResolvedValueOnce({ status: 'downloaded', version: '2.1.0', installerPath: 'fixture', sha256: 'a'.repeat(64) });
    updaterInstall.mockImplementationOnce(async ({ launch }) => launch('fixture'));
    vi.mocked(shell.openPath).mockResolvedValueOnce('synthetic-private-detail');
    for (const stage of [/stage/i, /open the verified installer/i]) {
      expect((await check()).data.status).toBe('available');
      const reply = await install();
      expect(reply).toMatchObject({ ok: true, data: { status: 'error', message: expect.stringMatching(stage) } });
      expect(JSON.stringify(reply)).not.toContain('synthetic-private-detail');
    }
    expect((await check()).data.status).toBe('available');
  });

  it('keeps update network failures as normal updater state instead of throwing IPC errors', async () => {
    vi.mocked(app.getVersion).mockReturnValue('2.0.2');
    registerIpc(() => currentWindow as any);
    updaterCheck.mockResolvedValueOnce({ status: 'error', currentVersion: '2.0.2', message: 'Update check failed.' });
    const reply = await handlers.get('update:check')!(null, undefined) as any;
    expect(reply).toEqual({ ok: true, data: { status: 'error', currentVersion: '2.0.2', message: 'Update check failed.' } });
  });
});

describe('startup state without secure storage', () => {
  it('still returns a usable app state instead of crashing state discovery', async () => {
    resetSecretsCacheForTests();
    vi.mocked(safeStorage.isAsyncEncryptionAvailable).mockResolvedValue(false);

    const reply = (await handlers.get('state:get')!(null, undefined)) as any;
    expect(reply.ok).toBe(true);
    expect(reply.data.secureStorage.available).toBe(false);
    expect(reply.data.hasApiKey).toBe(false);
    expect(reply.data).not.toHaveProperty('hasGoalKey');
    expect(reply.data).not.toHaveProperty('bridge');
    expect(reply.data.systemHealth.map((component: { id: string }) => component.id)).toEqual([
      'desktop',
      'mcp-core',
      'tunnel',
    ]);
  });
});

describe('extension-free IPC and rollback', () => {
  it('does not register any history/worker/bridge endpoints or grant legacy chat scopes', () => {
    expect([...handlers.keys()].filter((name) => /^(sessions?|swarm|handoff|bridge|goal|browser|chatWorkspace):/.test(name))).toEqual([]);
    expect(handlers.has('commandSandbox:prepare')).toBe(true);
  });

  it('saves unrelated settings without starting browser workers or overwriting retained history', async () => {
    const oldState = { version: 1, marker: 'keep-for-rollback' };
    await writeDurableNow('swarm', oldState);
    await setSecret('approvedExtensionOrigin', 'chrome-extension://abcdefghijklmnopabcdefghijklmnop');
    const old = getConfig();
    expect(old.sessions.record && old.multiAgent.enabled).toBe(true);
    const saved = await save({ ...old, ui: { ...old.ui, autoConnect: !old.ui.autoConnect } });
    expect(saved.ok, saved.error).toBe(true);
    expect(saved.data).not.toHaveProperty('bridge');
    expect(JSON.stringify(saved.data)).not.toContain('chrome-extension://');
    expect(getConfig().sessions).toEqual(old.sessions);
    expect(getConfig().multiAgent).toEqual(old.multiAgent);
    expect(saved.data.status.surfaces.flatMap((s: { tools: string[] }) => s.tools)).not.toContain('agents');
    expect(saved.data.status.surfaces.flatMap((s: { tools: string[] }) => s.tools)).not.toContain('session');
    await flushDurable();
    expect(await readDurable('swarm')).toEqual(oldState);
    expect(await getSecret('approvedExtensionOrigin')).toBe('chrome-extension://abcdefghijklmnopabcdefghijklmnop');
  });

  it('does not allow a stale renderer to overwrite stored secrets for removed features', async () => {
    await setSecret('openRouterApiKey', 'retained-legacy-key');
    const response = await handlers.get('secret:set')!(null, { key: 'openRouterApiKey', value: '' });
    expect(response).toMatchObject({ ok: false });
    expect(await getSecret('openRouterApiKey')).toBe('retained-legacy-key');
  });
});

describe('bounded IPC identities and OS launch results', () => {
  it('keeps an ambiguous credential decrypt failure retryable instead of exposing recovery as confirmed', async () => {
    await deleteAllSecrets();
    await setSecret('openaiApiKey', 'sk-before-app-identity-change');
    resetSecretsCacheForTests();
    // An old application identity cannot decrypt any slot in the shared blob, so reproduce a
    // persistent identity mismatch rather than a one-shot transient provider error.
    vi.mocked(safeStorage.decryptStringAsync).mockRejectedValue(new Error('previous application identity'));

    const before = await handlers.get('state:get')!(null, undefined) as any;
    expect(before.ok, before.error).toBe(true);
    expect(before.data.storedCredentialsUnreadable).toBe(false);
    expect(before.data.storedCredentialsAccessFailed).toBe(true);

    const recover = handlers.get('secret:resetUnreadable');
    expect(recover, 'recovery channel was not registered').toBeTypeOf('function');
    const recovered = await recover!(null, undefined) as any;
    expect(recovered.ok).toBe(false);
  });

});

describe('settings writes from more than one UI', () => {
  it('saves locale through the normal three-way settings merge', async () => {
    const base = defaultConfig();
    await saveConfig(base);
    const wanted = { ...base, ui: { ...base.ui, locale: 'th' as const } };

    const reply = await save(wanted, base);

    expect(reply.ok, reply.error).toBe(true);
    expect(getConfig().ui.locale).toBe('th');
  });

  it('does not overwrite a newer locale when an unrelated stale settings snapshot is saved', async () => {
    const stale = defaultConfig();
    await saveConfig({ ...stale, ui: { ...stale.ui, locale: 'th' } });
    const unrelated = { ...stale, ui: { ...stale.ui, theme: 'light' as const } };

    const reply = await save(unrelated, stale);

    expect(reply.ok, reply.error).toBe(true);
    expect(getConfig().ui.locale).toBe('th');
    expect(getConfig().ui.theme).toBe('light');
  });

  it('does not let a stale renderer snapshot undo a newer extension setting', async () => {
    currentWindow = {
      setBackgroundColor: vi.fn(),
      isDestroyed: () => false,
      webContents: { send: vi.fn() }
    };
    const original = defaultConfig();
    const base = {
      ...original,
      ui: { ...original.ui, theme: 'light' as const },
      goal: { ...original.goal, enabled: true }
    };
    await saveConfig(base);

    // The extension writes after the renderer has already captured `base` for an unrelated
    // form edit. This is exactly the race a serialized config queue cannot solve by itself.
    await saveConfig({ ...base, goal: { ...base.goal, enabled: false } });
    const wanted = { ...base, ui: { ...base.ui, theme: 'dark' as const } };
    const reply = await save(wanted, base);

    expect(reply.ok, reply.error).toBe(true);
    expect(getConfig().ui.theme).toBe('dark');
    expect(nativeTheme.themeSource).toBe('dark');
    expect(currentWindow.setBackgroundColor).toHaveBeenCalledWith('#0e0e11');
    expect(getConfig().goal.enabled).toBe(false);
  });
});

describe('root namespace invariants', () => {
  it('migrates only an enabled legacy route when the user unchecks GPT, never other old or disabled rows', async () => {
    const mainFrame = {};
    const webContents = { send: vi.fn(), mainFrame };
    currentWindow = { isDestroyed: () => false, webContents, setBackgroundColor: vi.fn() };
    const event = { sender: webContents, senderFrame: mainFrame };
    await saveConfig({ ...defaultConfig(), roots: [
      { name: 'project', path: 'C:/project' },
      { name: 'other', path: 'C:/other' },
      { name: 'paused', path: 'C:/paused', enabled: false }
    ] });
    const invoke = handlers.get('roots:setProviders')!;
    const status = vi.fn(async () => ({ state: 'ready' as const, root: 'project', configPath: 'fixture' }));
    setGeminiCandidateSetup({ status, begin: vi.fn() });
    try {
      for (const [i, enabled] of [false, false, true].entries()) {
        await expect(invoke(event, { root: getConfig().roots[i], patch: { enabled } })).resolves.toMatchObject({ ok: true });
      }
      expect(getConfig().roots.map(root => [root.enabled, root.gemini])).toEqual([
        [false, 'edit'], [false, 'off'], [true, 'off']
      ]);
      // One unified Gemini tier: any folder can now be toggled on directly.
      const root = getConfig().roots[2]!;
      await expect(invoke(event, { root, patch: { gemini: 'edit' } })).resolves.toMatchObject({ ok: true });
    } finally { setGeminiCandidateSetup(null); }
  });

  it('creates a Gemini-only root, rejects stale provider rows and keeps GPT independent', async () => {
    const mainFrame = {};
    const webContents = { send: vi.fn(), mainFrame };
    currentWindow = { isDestroyed: () => false, webContents, setBackgroundColor: vi.fn() };
    const event = { sender: webContents, senderFrame: mainFrame };
    const add = handlers.get('roots:addGemini')!;
    const set = handlers.get('roots:setProviders')!;
    const temp = await makeTempDir('gemini-only-');
    const { dialog } = await import('electron');
    const picker = vi.spyOn(dialog, 'showOpenDialog').mockResolvedValue({ canceled: false, filePaths: [temp] });
    const status = vi.fn(async () => ({ state: 'missing' as const, configPath: 'fixture' }));
    setGeminiCandidateSetup({ status, begin: vi.fn() });
    try {
      await expect(add({ ...event, senderFrame: {} }, undefined)).resolves.toMatchObject({ ok: false });
      expect(picker).not.toHaveBeenCalled();
      await expect(add(event, undefined)).resolves.toMatchObject({ ok: true });
      const requested = getConfig().roots[1]!;
      expect(requested).toMatchObject({ enabled: false, gemini: 'edit', geminiGrantId: expect.any(String) });
      const change = (patch: object, root = requested) => set(event, { root, patch });
      await expect(change({ enabled: true, path: dir })).resolves.toMatchObject({ ok: false });
      await expect(change({ enabled: true })).resolves.toMatchObject({ ok: true });
      expect(getConfig().roots[1]).toEqual({ ...requested, enabled: true });
      await expect(change({ gemini: 'off' }, getConfig().roots[1])).resolves.toMatchObject({ ok: true });
      await expect(change({ gemini: 'edit' }, getConfig().roots[1])).resolves.toMatchObject({ ok: true });
      await expect(change({ gemini: 'edit' }, { ...requested, enabled: true })).resolves.toMatchObject({ ok: false });
      expect(getConfig().roots[1]).toMatchObject({ enabled: true, gemini: 'edit' });
    } finally {
      picker.mockRestore();
      setGeminiCandidateSetup(null);
      await removeTempDir(temp);
    }
  });

  it('persists root authority toggles and preserves them across rename', async () => {
    const base = defaultConfig();
    await saveConfig({
      ...base,
      roots: [{ name: 'project', path: 'C:\\Users\\example\\project', enabled: true }]
    });

    const disabled = await setRootEnabled({ name: 'project', enabled: false });
    expect(disabled.ok, disabled.error).toBe(true);
    expect(getConfig().roots).toEqual([
      { name: 'project', path: 'C:\\Users\\example\\project', enabled: false }
    ]);

    const renamed = await renameRoot({ name: 'project', newName: 'repo' });
    expect(renamed.ok, renamed.error).toBe(true);
    expect(getConfig().roots).toEqual([
      { name: 'repo', path: 'C:\\Users\\example\\project', enabled: false }
    ]);

    const stale = await setRootEnabled({ name: 'project', enabled: true });
    expect(stale.ok).toBe(false);
    expect(stale.error).toMatch(/not an approved folder/i);
  });

  it('refuses a live rename into the reserved /skills namespace', async () => {
    const base = defaultConfig();
    await saveConfig({
      ...base,
      roots: [
        { name: 'project', path: 'C:\\Users\\example\\project' },
        { name: 'skills-folder', path: 'C:\\Users\\example\\skills-folder' }
      ]
    });

    const reply = await renameRoot({ name: 'project', newName: 'skills' });
    expect(reply.ok).toBe(false);
    expect(reply.error).toMatch(/reserved/i);
    expect(getConfig().roots.map((root) => root.name)).toEqual(['project', 'skills-folder']);
  });

  it('moves live workspace bindings with a root rename and drops them with root removal', async () => {
    const base = defaultConfig();
    const projectPath = 'C:\\Users\\example\\project';
    await saveConfig({
      ...base,
      roots: [{ name: 'project', path: projectPath }]
    });
    setWorkspaceFor('chat:conv-root-change', {
      virtual: '/project/src',
      real: `${projectPath}\\src`
    });

    const renamed = await renameRoot({ name: 'project', newName: 'repo' });
    expect(renamed.ok, renamed.error).toBe(true);
    expect(workspaceEntries()).toEqual([{ key: 'chat:conv-root-change', virtual: '/repo/src' }]);

    const removed = await removeRoot({ name: 'repo' });
    expect(removed.ok, removed.error).toBe(true);
    expect(workspaceEntries()).toEqual([]);
  });

  it('refuses stale root rename/remove requests instead of reporting a no-op as success', async () => {
    await saveConfig({ ...defaultConfig(), roots: [] });
    const renamed = await renameRoot({ name: 'gone', newName: 'other' });
    expect(renamed.ok).toBe(false);
    expect(renamed.error).toMatch(/not an approved folder/i);
    const removed = await removeRoot({ name: 'gone' });
    expect(removed.ok).toBe(false);
    expect(removed.error).toMatch(/not an approved folder/i);
  });
});

describe('bounded recovery IPC', () => {
  it('makes only the tunnel recovery operation reachable from the production renderer boundary', async () => {
    recoveryRun.mockReset().mockResolvedValue({
      operation: 'restart-tunnel',
      outcome: 'recovered',
      attempts: 1,
      reason: null
    });
    const recover = handlers.get('recovery:run');
    expect(recover).toBeTypeOf('function');

    const ok = await recover!(null, 'restart-tunnel') as any;
    expect(ok).toMatchObject({ ok: true, data: { operation: 'restart-tunnel', outcome: 'recovered' } });
    expect(recoveryRun).toHaveBeenCalledWith('restart-tunnel');

    for (const name of ['run-arbitrary-command', 'reconnect-bridge', 'reopen-browser', 'wake-prime']) {
      expect(await recover!(null, name)).toMatchObject({ ok: false });
    }
    expect(recoveryRun).toHaveBeenCalledTimes(1);
  });
});

/**
 * `link:open` is an allowlist, which means a button whose URL was never added to it does
 * not open a slightly wrong page — it throws, in a handler nobody is watching, and the
 * button does nothing at all. That is how "Open OpenRouter keys" shipped dead beside the
 * key field it exists to go and fetch.
 *
 * So the test is not "is this one URL present". It is: every link the window can offer is
 * a link the main process will open. The markup is the source of truth for the first half
 * and `ALLOWED_LINKS` for the second, and they have to agree.
 */
describe('every link the window offers', () => {
  it('is one link:open will actually open', async () => {
    const { promises: fs } = await import('node:fs');
    const path = await import('node:path');
    const [html, ipcSource] = await Promise.all([
      fs.readFile(path.join(process.cwd(), 'src', 'renderer', 'index.html'), 'utf8'),
      fs.readFile(path.join(process.cwd(), 'src', 'main', 'ipc.ts'), 'utf8')
    ]);

    const offered = [...html.matchAll(/data-link="([^"]+)"/g)].map((match) => match[1]!);
    expect(offered.length, 'the markup offers no links at all — has data-link been renamed?').toBeGreaterThan(0);

    const block = /const ALLOWED_LINKS = new Set\(\[([\s\S]*?)\]\);/.exec(ipcSource);
    expect(block, 'ALLOWED_LINKS is gone or renamed').not.toBeNull();
    // Comment lines go first: prose above an entry is free to contain an apostrophe, and
    // one stray apostrophe would otherwise re-pair every quote below it. Anchored to the
    // start of a line, because every URL in the list contains a `//` of its own.
    const entries = block![1]!.replace(/^[ \t]*\/\/[^\n]*$/gm, '');
    const allowed = new Set([...entries.matchAll(/'([^']+)'/g)].map((match) => match[1]!));

    expect(offered.filter((url) => !allowed.has(url))).toEqual([]);
  });

  it('opens the approved API key page', async () => {
    const open = handlers.get('link:open')!;
    expect(await open(null, { url: 'https://platform.openai.com/settings/organization/api-keys' })).toEqual({ ok: true, data: true });
    const refused = (await open(null, { url: 'https://example.com/' })) as { ok: boolean; error: string };
    expect(refused.ok).toBe(false);
    expect(refused.error).toMatch(/not allowed/i);
  });

  it('serializes non-Error throws into a real IPC error string', async () => {
    vi.mocked(shell.openExternal).mockRejectedValueOnce('Windows shell refused the request');
    const reply = (await handlers.get('link:open')!(null, {
      url: 'https://platform.openai.com/settings/organization/api-keys'
    })) as { ok: boolean; error?: string };
    expect(reply).toEqual({ ok: false, error: 'Windows shell refused the request' });
  });
});

it('ignores stale browser, compaction and Goal writes without returning retired profile fields', async () => {
  const old = getConfig();
  const result = await save({
    ...old,
    browser: { preference: 'chrome' },
    sessions: { ...old.sessions, record: !old.sessions.record },
    multiAgent: { ...old.multiAgent, enabled: !old.multiAgent.enabled },
    compaction: { ...old.compaction, auto: !old.compaction.auto },
    goal: { ...old.goal, enabled: true, model: 'fake/model', prompt: 'stale edit' }
  });
  expect(result.ok, result.error).toBe(true);
  for (const key of ['browser', 'sessions', 'multiAgent', 'compaction', 'goal'] as const) {
    expect(result.data.config).not.toHaveProperty(key);
    expect(getConfig()[key]).toEqual(old[key]);
  }
});

describe('renderer pushes after the window is gone', () => {
  it('does not touch a destroyed BrowserWindow, whose members all throw', async () => {
    // Electron keeps the object after the window is destroyed, so the existing `?.` on
    // `getWindow()` never fires: the reference is truthy and reading `.webContents` throws.
    // The log push is the one that matters, because `onLog` listeners run synchronously on
    // the writer's stack — during a quit that turned every teardown log line into a throw
    // inside the teardown step that wrote it.
    const { logInfo } = await import('../src/main/logger.js');
    let touchedWebContents = false;
    const destroyed = {
      isDestroyed: () => true,
      get webContents() {
        touchedWebContents = true;
        throw new Error('Object has been destroyed');
      }
    } as unknown as import('electron').BrowserWindow;

    registerIpc(() => destroyed);
    expect(() => logInfo('teardown progress written after the window went away')).not.toThrow();
    expect(touchedWebContents).toBe(false);
  });
});

it('requires the trusted main frame and only route fields for a shared-root draft', async () => {
  const mainFrame = {};
  const webContents = { send: vi.fn(), mainFrame };
  currentWindow = { isDestroyed: () => false, webContents, setBackgroundColor: vi.fn() };
  const event = { sender: webContents, senderFrame: mainFrame };
  registerIpc(() => currentWindow as any);
  const request = handlers.get('gemini-candidate:connect-draft')!;
  const route = { selectedRoot: 'repo', issuer: 'https://pc.tailnet.ts.net/comgu', port: 43828 };
  const result = { mcpUrl: route.issuer + '/mcp', workspaceLabel: 'repo',
    setup: { state: 'ready' as const, configPath: 'fixture/gemini-route.json', root: route.selectedRoot,
      issuer: route.issuer, port: route.port, listening: true } };
  const connectDraft = vi.fn().mockResolvedValue(result);
  const begin = vi.fn();
  setGeminiCandidateSetup({ status: vi.fn(), begin, connectDraft });
  try {
    for (const bad of [{ ...event, senderFrame: {} }, { ...event, sender: {} }])
      await expect(request(bad, route)).resolves.toMatchObject({ ok: false });
    for (const bad of [undefined, null, { ...route, trusted: true }, { ...route, reservationRequired: true },
      { ...route, issuer: 'https://pc.tailnet.ts.net:8443' }, { ...route, port: 443 }, { ...route, selectedRoot: '../repo' }])
      await expect(request(event, bad)).resolves.toEqual({ ok: false, error: 'GEMINI_ROUTE_INVALID' });
    expect(connectDraft).not.toHaveBeenCalled();
    await expect(request(event, route)).resolves.toEqual({ ok: true, data: result });
    expect(connectDraft).toHaveBeenCalledExactlyOnceWith(route);
    expect(begin).not.toHaveBeenCalled();
    connectDraft.mockRejectedValueOnce(new Error('Gemini connection was not approved'));
    await expect(request(event, route)).resolves.toEqual({ ok: false, error: 'GEMINI_CANCELLED' });
    connectDraft.mockRejectedValueOnce(new Error('synthetic private data'));
    await expect(request(event, route)).resolves.toEqual({ ok: false, error: 'GEMINI_PAIR_FAILED' });
  } finally { setGeminiCandidateSetup(null); }
});

it('keeps the zrok verification action and its results inside the trusted main-frame allowlist', async () => {
  const mainFrame = {};
  const webContents = { send: vi.fn(), mainFrame };
  currentWindow = { isDestroyed: () => false, webContents, setBackgroundColor: vi.fn() };
  const event = { sender: webContents, senderFrame: mainFrame };
  registerIpc(() => currentWindow as any);
  const connect = handlers.get('gemini-zrok:connect');
  const renew = handlers.get('gemini-zrok:renew');
  const read = handlers.get('gemini-zrok:status');
  const stop = handlers.get('gemini-zrok:stop');
  expect(connect, 'zrok requires a dedicated trusted window action').toBeTypeOf('function');
  expect(renew).toBeTypeOf('function');
  expect(read).toBeTypeOf('function');
  expect(stop).toBeTypeOf('function');
  const route = { selectedRoot: 'repo', issuer: 'https://comgu-ipc-fixture.shares.zrok.io' };
  const setup = { saved: route, listening: false };
  const connectZrok = vi.fn().mockRejectedValueOnce(new Error('GEMINI_ZROK_INTERSTITIAL'))
    .mockRejectedValueOnce(new Error('private-probe-response-marker'));
  const zrokStatus = vi.fn().mockResolvedValue(setup);
  const stopZrok = vi.fn().mockResolvedValue(undefined);
  setGeminiCandidateSetup({ status: vi.fn(), begin: vi.fn(), connectZrok, zrokStatus, stopZrok });
  try {
    for (const bad of [{ ...event, senderFrame: {} }, { ...event, sender: {} }]) {
      await expect(connect!(bad, route)).resolves.toMatchObject({ ok: false });
      await expect(renew!(bad, undefined)).resolves.toMatchObject({ ok: false });
      await expect(read!(bad, undefined)).resolves.toMatchObject({ ok: false });
      await expect(stop!(bad, undefined)).resolves.toMatchObject({ ok: false });
    }
    for (const bad of [undefined, { ...route, approved: true }, { ...route, port: 443 },
      { ...route, issuer: 'https://comgu-ipc-fixture.share.zrok.io' },
      { ...route, issuer: route.issuer + '/mcp' }, { ...route, selectedRoot: '../repo' }])
      await expect(connect!(event, bad)).resolves.toEqual({ ok: false, error: 'GEMINI_ROUTE_INVALID' });
    expect(connectZrok).not.toHaveBeenCalled();
    await expect(read!(event, undefined)).resolves.toEqual({ ok: true, data: setup });
    expect(connectZrok).not.toHaveBeenCalled();
    await expect(connect!(event, route)).resolves.toEqual({ ok: false, error: 'GEMINI_ZROK_INTERSTITIAL' });
    await expect(connect!(event, route)).resolves.toEqual({ ok: false, error: 'GEMINI_PAIR_FAILED' });
    expect(connectZrok).toHaveBeenNthCalledWith(1, route);
    await expect(renew!(event, {})).resolves.toMatchObject({ ok: false });
    await expect(renew!(event, undefined)).resolves.toMatchObject({ ok: false, error: 'GEMINI_PAIR_FAILED' });
    await expect(stop!(event, undefined)).resolves.toMatchObject({ ok: true });
    expect(stopZrok).toHaveBeenCalledOnce();
  } finally {
    setGeminiCandidateSetup(null);
  }
});

it('adds another Gemini account only through the trusted main frame and reports the pairing limit', async () => {
  const mainFrame = {};
  const webContents = { send: vi.fn(), mainFrame };
  currentWindow = { isDestroyed: () => false, webContents, setBackgroundColor: vi.fn() };
  const event = { sender: webContents, senderFrame: mainFrame };
  registerIpc(() => currentWindow as any);
  const addZrok = handlers.get('gemini-zrok:add-account');
  const begin = handlers.get('gemini-candidate:begin');
  expect(addZrok).toBeTypeOf('function');
  const route = { selectedRoot: 'repo', issuer: 'https://comgu-ipc-fixture.shares.zrok.io' };
  const result = { mcpUrl: route.issuer + '/mcp', workspaceLabel: 'repo', clientId: 'second-id',
    clientSecret: 'second-secret', pin: 'SECOND-PIN', reused: false,
    setup: { saved: route, listening: true, paired: true, accounts: { paired: 1, pending: 1, limit: 8 } } };
  const addZrokAccount = vi.fn().mockResolvedValueOnce(result)
    .mockRejectedValueOnce(new Error('GEMINI_PAIRING_LIMIT'))
    .mockRejectedValueOnce(new Error('private details'));
  const beginSetup = vi.fn().mockResolvedValueOnce({ mcpUrl: route.issuer + '/mcp', workspaceLabel: 'repo',
    clientId: 'second-id', clientSecret: 'second-secret', pin: 'SECOND-PIN' })
    .mockRejectedValueOnce(new Error('GEMINI_PAIRING_LIMIT'));
  setGeminiCandidateSetup({ status: vi.fn(), begin: beginSetup, addZrokAccount });
  try {
    for (const bad of [{ ...event, senderFrame: {} }, { ...event, sender: {} }]) {
      await expect(addZrok!(bad, undefined)).resolves.toMatchObject({ ok: false });
      await expect(begin!(bad, { add: true })).resolves.toMatchObject({ ok: false });
    }
    await expect(addZrok!(event, { add: true })).resolves.toEqual({ ok: false, error: 'GEMINI_PAIR_FAILED' });
    await expect(addZrok!(event, undefined)).resolves.toEqual({ ok: true, data: result });
    await expect(addZrok!(event, undefined)).resolves.toEqual({ ok: false, error: 'GEMINI_PAIRING_LIMIT' });
    await expect(addZrok!(event, undefined)).resolves.toEqual({ ok: false, error: 'GEMINI_PAIR_FAILED' });
    expect(addZrokAccount).toHaveBeenCalledTimes(3);
    await expect(begin!(event, { add: true })).resolves.toMatchObject({ ok: true });
    expect(beginSetup).toHaveBeenCalledExactlyOnceWith({ add: true });
    await expect(begin!(event, { add: true })).resolves.toEqual({ ok: false, error: 'GEMINI_PAIRING_LIMIT' });
    await expect(begin!(event, { add: false })).resolves.toEqual({ ok: false, error: 'GEMINI_PAIR_FAILED' });
  } finally { setGeminiCandidateSetup(null); }
});
