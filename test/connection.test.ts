import { beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => {
  const caps = {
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
  const config = {
    roots: [{ name: 'workspace', path: 'C:\\workspace' }],
    readOnly: true,
    capabilities: caps,
    tunnel: { kind: 'cloudflared', tunnelId: '', desktopTunnelId: '', binaryPath: '', linuxDesktopOnCore: false },
    ui: { privacyScreenshots: false },
    sessions: { record: false },
    multiAgent: { enabled: false }
  };
  return {
    caps,
    config,
    report: null as null | ((report: Record<string, unknown>) => void),
    starts: 0,
    prewarm: vi.fn(async () => undefined),
    endpointStop: vi.fn(async (_options?: { forceAfterMs?: number }) => undefined),
    endpointStartGate: null as Promise<void> | null,
    endpointStartReached: vi.fn(),
    endpointStartError: null as Error | null,
    tunnelStartGate: null as Promise<void> | null,
    tunnelStartReached: vi.fn(),
    tunnelStartError: null as Error | null,
    tunnelStop: vi.fn(async () => undefined),
    secretGate: null as Promise<void> | null,
    secretReached: vi.fn(),
    desktopDriverSeen: null as unknown,
    contextCapsSeen: null as unknown,
    contextGetter: null as null | (() => { caps: Record<string, boolean> })
  };
});

vi.mock('../src/main/computer/index.js', () => ({ prewarmComputerHelper: mocks.prewarm }));

vi.mock('../src/main/config.js', () => ({
  getConfig: () => mocks.config,
  effectiveCapabilities: () => mocks.caps
}));

vi.mock('../src/main/logger.js', () => ({ logError: vi.fn(), logInfo: vi.fn(), logWarn: vi.fn() }));

vi.mock('../src/main/mcp/server.js', () => ({
  lastRequestAt: () => null,
  tunnelProbeHeaders: () => ({}),
  startMcpServer: vi.fn(async (getContext: () => { caps: unknown }, _machine: unknown, _profile: unknown, desktopDriver: unknown) => {
    mocks.desktopDriverSeen = desktopDriver;
    mocks.contextGetter = getContext as never;
    mocks.contextCapsSeen = getContext().caps;
    mocks.endpointStartReached();
    if (mocks.endpointStartGate) await mocks.endpointStartGate;
    if (mocks.endpointStartError) throw mocks.endpointStartError;
    return {
      port: 45678,
      url: 'http://127.0.0.1:45678/mcp/core/core-token',
      urls: {
        core: 'http://127.0.0.1:45678/mcp/core/core-token',
        desktop: 'http://127.0.0.1:45678/mcp/desktop/desktop-token'
      },
      stop: mocks.endpointStop
    };
  })
}));

vi.mock('../src/main/mcp/tools.js', () => ({ lastToolCallAt: () => null }));
vi.mock('../src/main/secrets.js', () => ({
  getSecret: vi.fn(async () => {
    mocks.secretReached();
    if (mocks.secretGate) await mocks.secretGate;
    return null;
  })
}));
vi.mock('../src/main/tunnel/index.js', () => ({
  TunnelError: class TunnelError extends Error {},
  startTunnel: vi.fn(async (options: { report: (report: Record<string, unknown>) => void }) => {
    mocks.starts += 1;
    mocks.report = options.report;
    mocks.tunnelStartReached();
    if (mocks.tunnelStartGate) await mocks.tunnelStartGate;
    if (mocks.tunnelStartError) throw mocks.tunnelStartError;
    options.report({
      state: 'connected',
      detail: 'Connected.',
      publicUrl: 'https://example.trycloudflare.com/mcp/core/core-token'
    });
    return { stop: mocks.tunnelStop };
  })
}));

describe('connection surface state', () => {
  beforeEach(() => {
    mocks.report = null;
    mocks.starts = 0;
    mocks.prewarm.mockClear();
    mocks.endpointStop.mockClear();
    mocks.endpointStartReached.mockClear();
    mocks.endpointStartGate = null;
    mocks.endpointStartError = null;
    mocks.tunnelStartReached.mockClear();
    mocks.tunnelStartGate = null;
    mocks.tunnelStartError = null;
    mocks.tunnelStop.mockClear();
    mocks.secretReached.mockClear();
    mocks.secretGate = null;
    mocks.desktopDriverSeen = null;
    mocks.contextCapsSeen = null;
    mocks.contextGetter = null;
    Object.assign(mocks.caps, {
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
    });
    mocks.config.roots = [{ name: 'workspace', path: 'C:\\workspace' }];
    mocks.config.readOnly = true;
    mocks.config.tunnel.kind = 'cloudflared';
    mocks.config.tunnel.tunnelId = '';
    mocks.config.tunnel.desktopTunnelId = '';
    mocks.config.tunnel.linuxDesktopOnCore = false;
    mocks.config.tunnel.binaryPath = '';
    vi.resetModules();
  });

  it.runIf(process.platform === 'linux')('publishes Desktop on the Core connector without starting a second OpenAI tunnel', async () => {
    const connection = await import('../src/main/connection.js');
    Object.assign(mocks.config.tunnel, {
      kind: 'openai',
      tunnelId: 'tunnel_11111111111111111111111111111111',
      desktopTunnelId: 'tunnel_22222222222222222222222222222222',
      linuxDesktopOnCore: true
    });
    Object.assign(mocks.caps, { screen: true, control: true });
    const driver = {
      capabilities: async () => ({ available: true, capture: true, pointer: true, keyboard: true }),
      dispose: async () => undefined
    };
    connection.configureConnectionRuntime({ desktopDriver: async () => driver as never, desktopSupported: () => true });
    await connection.connect();
    try {
      expect(mocks.starts).toBe(1);
      expect(connection.getStatus().surfaces.map(({ id }) => id)).toEqual(['core']);
      expect(connection.getStatus().surfaces[0]?.tools).toEqual(expect.arrayContaining(['read', 'observe', 'computer']));

      mocks.config.tunnel.linuxDesktopOnCore = false;
      // Reject cached Desktop calls before the asynchronous transport transition begins.
      expect(mocks.contextGetter?.().caps).toMatchObject({ read: true, screen: false, control: false });
      await connection.applySettings();
      expect(connection.getStatus().surfaces.map(({ id }) => id)).toEqual(['core', 'desktop']);
      expect(connection.getStatus().surfaces[0]?.tools).not.toContain('computer');
    } finally {
      await connection.disconnect();
    }
  });

  it.runIf(process.platform === 'linux')('retries a failed shared Desktop settings reconnect, but never a manual disconnect', async () => {
    const connection = await import('../src/main/connection.js');
    mocks.config.tunnel.kind = 'openai';
    mocks.config.tunnel.linuxDesktopOnCore = true;
    await connection.connect();
    try {
      expect(mocks.starts).toBe(1);
      mocks.config.tunnel.linuxDesktopOnCore = false;
      mocks.tunnelStartError = new Error('transient connection failure');
      await connection.applySettings();
      expect(connection.isServerRunning()).toBe(false);
      mocks.config.tunnel.linuxDesktopOnCore = true;
      mocks.tunnelStartError = null;
      await connection.applySettings();
      expect(connection.getStatus().state).toBe('connected');
      expect(connection.getStatus().surfaces.map((s) => s.id)).toEqual(['core']);
      await connection.disconnect();
      mocks.config.tunnel.linuxDesktopOnCore = false;
      await connection.applySettings();
      expect(connection.isServerRunning()).toBe(false);
      expect(mocks.starts).toBe(3);
    } finally {
      await connection.disconnect();
    }
  });

  it('drops the previous tunnel state and URL from connector cards after disconnect', async () => {
    const connection = await import('../src/main/connection.js');

    await connection.connect();
    expect(connection.getStatus().surfaces.find((surface) => surface.id === 'core')).toMatchObject({
      state: 'live',
      publicUrl: 'https://example.trycloudflare.com/mcp/core/core-token'
    });

    await connection.disconnect();
    const disconnected = connection.getStatus();
    expect(disconnected.state).toBe('disconnected');
    expect(disconnected.surfaces.find((surface) => surface.id === 'core')).toMatchObject({
      state: 'off',
      localUrl: null,
      publicUrl: null,
      detail: ''
    });
  });

  it('keeps ordinary disconnect graceful and reserves forced MCP drain for final shutdown', async () => {
    const connection = await import('../src/main/connection.js');

    await connection.connect();
    await connection.disconnect();
    expect(mocks.endpointStop).toHaveBeenLastCalledWith();

    await connection.connect();
    await connection.shutdownConnection();
    expect(mocks.endpointStop).toHaveBeenLastCalledWith({ forceAfterMs: 30_000 });
  });

  it('cancels an MCP endpoint that finishes starting after final shutdown was requested', async () => {
    let releaseEndpoint!: () => void;
    mocks.endpointStartGate = new Promise<void>((resolve) => {
      releaseEndpoint = resolve;
    });
    const connection = await import('../src/main/connection.js');

    const connecting = connection.connect();
    await vi.waitFor(() => expect(mocks.endpointStartReached).toHaveBeenCalledTimes(1));
    const shuttingDown = connection.shutdownConnection();
    releaseEndpoint();
    await Promise.all([connecting, shuttingDown]);

    expect(mocks.starts).toBe(0);
    expect(mocks.prewarm).not.toHaveBeenCalled();
    expect(mocks.endpointStop).toHaveBeenCalledWith({ forceAfterMs: 30_000 });
    expect(connection.getStatus().state).toBe('disconnected');
  });

  it('does not publish a tunnel that finishes starting after final shutdown was requested', async () => {
    let releaseTunnel!: () => void;
    mocks.tunnelStartGate = new Promise<void>((resolve) => {
      releaseTunnel = resolve;
    });
    const connection = await import('../src/main/connection.js');

    const connecting = connection.connect();
    await vi.waitFor(() => expect(mocks.tunnelStartReached).toHaveBeenCalledTimes(1));
    const shuttingDown = connection.shutdownConnection();
    releaseTunnel();
    await Promise.all([connecting, shuttingDown]);

    expect(mocks.tunnelStop).toHaveBeenCalledTimes(1);
    expect(mocks.endpointStop).toHaveBeenCalledWith({ forceAfterMs: 30_000 });
    expect(connection.getStatus()).toMatchObject({ state: 'disconnected', publicUrl: null, localUrl: null });
  });

  it('tears down the local endpoint when Keychain lookup resumes after final shutdown', async () => {
    let releaseSecret!: () => void;
    mocks.secretGate = new Promise<void>((resolve) => {
      releaseSecret = resolve;
    });
    const connection = await import('../src/main/connection.js');

    const connecting = connection.connect();
    await vi.waitFor(() => expect(mocks.secretReached).toHaveBeenCalledTimes(1));
    const shuttingDown = connection.shutdownConnection();
    releaseSecret();
    await Promise.all([connecting, shuttingDown]);

    expect(mocks.starts).toBe(0);
    expect(mocks.endpointStop).toHaveBeenCalledWith({ forceAfterMs: 30_000 });
    expect(connection.getStatus().state).toBe('disconnected');
  });

  it('keeps ordinary disconnect reconnectable while final shutdown remains terminal', async () => {
    const connection = await import('../src/main/connection.js');
    await connection.connect();
    await connection.disconnect();
    await connection.connect();
    expect(mocks.starts).toBe(2);
    expect(connection.getStatus().state).toBe('connected');

    await connection.shutdownConnection();
    await connection.connect();
    expect(mocks.starts).toBe(2);
    expect(connection.getStatus().state).toBe('disconnected');
  });

  it('shows terminal tunnel reports as connector errors instead of an endless starting state', async () => {
    const connection = await import('../src/main/connection.js');
    await connection.connect();

    mocks.report?.({ state: 'tunnel-unavailable', detail: 'cloudflared stopped unexpectedly' });

    const failed = connection.getStatus();
    expect(failed.state).toBe('tunnel-unavailable');
    expect(failed.surfaces.find((surface) => surface.id === 'core')).toMatchObject({
      state: 'error',
      detail: 'cloudflared stopped unexpectedly'
    });
  });

  it('reconnects Core when its transport method changes instead of mixing old and new methods', async () => {
    const connection = await import('../src/main/connection.js');
    await connection.connect();
    expect(mocks.starts).toBe(1);

    mocks.config.tunnel.kind = 'manual';
    await connection.applySettings();

    expect(mocks.starts).toBe(2);
    expect(connection.getStatus().state).toBe('connected');
  });

  it('prewarms the helper only when a native Desktop capability is published', async () => {
    mocks.caps.screen = true;
    const connection = await import('../src/main/connection.js');
    connection.configureConnectionRuntime({
      desktopSupported: () => process.platform === 'win32',
      desktopDriver: async () => process.platform === 'win32'
        ? ({
            capabilities: async () => ({
              available: true, capture: true, pointer: true, keyboard: true,
              clipboardRead: true, clipboardWrite: true, windows: true, uiElements: true, focus: true
            }),
            dispose: async () => undefined
          }) as never
        : null
    });
    await connection.connect();
    // The helper is a Windows-only native executable. On macOS/Linux the same stored Desktop
    // preference is masked from the live surface, so a native cross-platform CI run must not
    // expect a prewarm that production intentionally refuses there.
    expect(mocks.prewarm).toHaveBeenCalledTimes(process.platform === 'win32' ? 1 : 0);
  });

  it('does not let a Desktop permission hide a missing root required by Core capabilities', async () => {
    mocks.config.roots = [];
    mocks.caps.screen = true;
    const connection = await import('../src/main/connection.js');

    await connection.connect();

    expect(mocks.starts).toBe(0);
    expect(connection.getStatus()).toMatchObject({
      state: 'disconnected',
      detail: 'Add a folder before connecting.'
    });
  });

  it('does not count a Gemini-only folder towards GPT file or command setup', async () => {
    const geminiFolder = { name: 'docs', path: 'C:/docs', enabled: false, gemini: 'read' };
    mocks.config.roots = [geminiFolder];
    const connection = await import('../src/main/connection.js');
    await connection.connect();
    expect(mocks.starts).toBe(0);
    expect(connection.getStatus().detail).toBe('Add a folder before connecting.');
  });

  it('still requires a root for command even though command execution itself is not root-confined', async () => {
    mocks.config.roots = [];
    mocks.config.readOnly = false;
    Object.assign(mocks.caps, {
      browse: false,
      search: false,
      read: false,
      metadata: false,
      command: true,
      screen: true
    });
    const connection = await import('../src/main/connection.js');

    await connection.connect();

    expect(mocks.starts).toBe(0);
    expect(connection.getStatus().detail).toBe('Add a folder before connecting.');
  });

  it('passes a profile-selected DesktopDriver into the MCP server without importing a platform default there', async () => {
    mocks.caps.screen = true;
    const fakeDriver = { capabilities: async () => ({ available: true }) };
    const connection = await import('../src/main/connection.js');
    connection.configureConnectionRuntime({ desktopDriver: async () => fakeDriver as never, desktopSupported: () => true });
    await connection.connect();
    expect(mocks.desktopDriverSeen).toBe(fakeDriver);
  });

  it('reconnects when Desktop permissions cross from off to on so a real driver generation is published', async () => {
    const fakeDriver = {
      capabilities: async () => ({
        available: true, capture: true, pointer: true, keyboard: true,
        clipboardRead: false, clipboardWrite: false, windows: true, uiElements: true, focus: true
      }),
      dispose: vi.fn(async () => undefined)
    };
    const createDriver = vi.fn(async () => fakeDriver as never);
    const connection = await import('../src/main/connection.js');
    connection.configureConnectionRuntime({ desktopDriver: createDriver, desktopSupported: () => true });

    await connection.connect();
    expect(createDriver).not.toHaveBeenCalled();

    mocks.caps.screen = true;
    await connection.applySettings();

    expect(mocks.endpointStop).toHaveBeenCalledTimes(1);
    expect(createDriver).toHaveBeenCalledTimes(1);
    expect(mocks.desktopDriverSeen).toBe(fakeDriver);
    expect(connection.getStatus().state).toBe('connected');
  });

  it('does not reconnect repeatedly when Desktop remains requested but the adapter is unavailable', async () => {
    mocks.caps.screen = true;
    const createDriver = vi.fn(async () => null);
    const connection = await import('../src/main/connection.js');
    connection.configureConnectionRuntime({ desktopDriver: createDriver, desktopSupported: () => true });

    await connection.connect();
    expect(createDriver).toHaveBeenCalledTimes(1);

    await connection.applySettings();

    expect(mocks.endpointStop).not.toHaveBeenCalled();
    expect(createDriver).toHaveBeenCalledTimes(1);
    expect(connection.getStatus().state).toBe('connected');
  });

  it('never advertises configured Desktop permission without a proven active driver', async () => {
    mocks.caps.screen = true;
    const connection = await import('../src/main/connection.js');
    connection.configureConnectionRuntime({ desktopDriver: async () => null, desktopSupported: () => true });

    await connection.connect();

    expect(mocks.contextGetter?.().caps).toMatchObject({ screen: false, control: false, clipboardRead: false, clipboardWrite: false });
  });

  it('invalidates model-facing Desktop capability when the active driver generation is revoked', async () => {
    mocks.caps.screen = true;
    const capabilityHook: { listener?: (caps: Record<string, boolean>) => void } = {};
    const fakeDriver = {
      capabilities: async () => ({
        available: true, capture: true, pointer: true, keyboard: true,
        clipboardRead: false, clipboardWrite: false, windows: false, uiElements: false, focus: false
      }),
      onCapabilitiesChanged(listener: (caps: Record<string, boolean>) => void) {
        capabilityHook.listener = listener;
        return () => { delete capabilityHook.listener; };
      },
      dispose: vi.fn(async () => undefined)
    };
    const connection = await import('../src/main/connection.js');
    connection.configureConnectionRuntime({ desktopDriver: async () => fakeDriver as never, desktopSupported: () => true });
    await connection.connect();
    expect(mocks.contextGetter?.().caps.screen).toBe(true);

    capabilityHook.listener?.({
      available: false, capture: false, pointer: false, keyboard: false,
      clipboardRead: false, clipboardWrite: false, windows: false, uiElements: false, focus: false
    });

    expect(mocks.contextGetter?.().caps.screen).toBe(false);
    expect(connection.getStatus().surfaces.find((surface) => surface.id === 'desktop')?.available).toBe(false);
  });

  it('disposes the active DesktopDriver exactly once after MCP admission has drained on disconnect', async () => {
    mocks.caps.screen = true;
    const order: string[] = [];
    mocks.endpointStop.mockImplementationOnce(async () => { order.push('endpoint-stop'); });
    const dispose = vi.fn(async () => { order.push('driver-dispose'); });
    const fakeDriver = {
      capabilities: async () => ({
        available: true, capture: true, pointer: true, keyboard: true,
        clipboardRead: false, clipboardWrite: false, windows: true, uiElements: true, focus: true
      }),
      dispose
    };
    const connection = await import('../src/main/connection.js');
    connection.configureConnectionRuntime({ desktopDriver: async () => fakeDriver as never, desktopSupported: () => true });
    await connection.connect();
    await connection.disconnect();
    await connection.disconnect();
    expect(dispose).toHaveBeenCalledTimes(1);
    expect(order).toEqual(['endpoint-stop', 'driver-dispose']);
  });

  it('disposes an unpublished DesktopDriver candidate when MCP startup fails', async () => {
    mocks.caps.screen = true;
    mocks.endpointStartError = new Error('mcp startup failed');
    const dispose = vi.fn(async () => undefined);
    const fakeDriver = {
      capabilities: async () => ({
        available: true, capture: true, pointer: true, keyboard: true,
        clipboardRead: false, clipboardWrite: false, windows: true, uiElements: true, focus: true
      }),
      dispose
    };
    const connection = await import('../src/main/connection.js');
    connection.configureConnectionRuntime({ desktopDriver: async () => fakeDriver as never, desktopSupported: () => true });
    await connection.connect();
    expect(dispose).toHaveBeenCalledTimes(1);
    expect(connection.getStatus().state).toBe('disconnected');
  });

  it('disposes the promoted DesktopDriver when tunnel startup fails', async () => {
    mocks.caps.screen = true;
    mocks.tunnelStartError = new Error('tunnel startup failed');
    const dispose = vi.fn(async () => undefined);
    const fakeDriver = {
      capabilities: async () => ({
        available: true, capture: true, pointer: true, keyboard: true,
        clipboardRead: false, clipboardWrite: false, windows: true, uiElements: true, focus: true
      }),
      dispose
    };
    const connection = await import('../src/main/connection.js');
    connection.configureConnectionRuntime({ desktopDriver: async () => fakeDriver as never, desktopSupported: () => true });
    await connection.connect();
    expect(dispose).toHaveBeenCalledTimes(1);
    expect(mocks.endpointStop).toHaveBeenCalledTimes(1);
    expect(connection.getStatus().state).toBe('disconnected');
  });

  it('disposes the DesktopDriver candidate when final shutdown invalidates an in-flight endpoint startup', async () => {
    mocks.caps.screen = true;
    let releaseEndpoint!: () => void;
    mocks.endpointStartGate = new Promise<void>((resolve) => { releaseEndpoint = resolve; });
    const dispose = vi.fn(async () => undefined);
    const fakeDriver = {
      capabilities: async () => ({
        available: true, capture: true, pointer: true, keyboard: true,
        clipboardRead: false, clipboardWrite: false, windows: true, uiElements: true, focus: true
      }),
      dispose
    };
    const connection = await import('../src/main/connection.js');
    connection.configureConnectionRuntime({ desktopDriver: async () => fakeDriver as never, desktopSupported: () => true });
    const connecting = connection.connect();
    await vi.waitFor(() => expect(mocks.endpointStartReached).toHaveBeenCalledTimes(1));
    const shutdown = connection.shutdownConnection();
    releaseEndpoint();
    await Promise.all([connecting, shutdown]);
    expect(dispose).toHaveBeenCalledTimes(1);
  });

  it('disposes generation N before generation N+1 DesktopDriver becomes active', async () => {
    mocks.caps.screen = true;
    const events: string[] = [];
    let generation = 0;
    const connection = await import('../src/main/connection.js');
    connection.configureConnectionRuntime({
      desktopSupported: () => true,
      desktopDriver: async () => {
        generation += 1;
        const id = generation;
        events.push(`create-${id}`);
        return {
          capabilities: async () => ({
            available: true, capture: true, pointer: true, keyboard: true,
            clipboardRead: false, clipboardWrite: false, windows: true, uiElements: true, focus: true
          }),
          dispose: async () => { events.push(`dispose-${id}`); }
        } as never;
      }
    });
    await connection.connect();
    await connection.disconnect();
    await connection.connect();
    expect(events).toEqual(['create-1', 'dispose-1', 'create-2']);
    await connection.disconnect();
  });

  it('disposes the old DesktopDriver before settings-triggered reconnect publishes the next generation', async () => {
    mocks.caps.screen = true;
    const events: string[] = [];
    let generation = 0;
    const connection = await import('../src/main/connection.js');
    connection.configureConnectionRuntime({
      desktopSupported: () => true,
      desktopDriver: async () => {
        generation += 1;
        const id = generation;
        events.push(`create-${id}`);
        return {
          capabilities: async () => ({
            available: true, capture: true, pointer: true, keyboard: true,
            clipboardRead: false, clipboardWrite: false, windows: true, uiElements: true, focus: true
          }),
          dispose: async () => { events.push(`dispose-${id}`); }
        } as never;
      }
    });
    await connection.connect();
    mocks.config.tunnel.kind = 'manual';
    await connection.applySettings();
    expect(events).toEqual(['create-1', 'dispose-1', 'create-2']);
    await connection.disconnect();
  });

  it('disposes the active DesktopDriver during final shutdown', async () => {
    mocks.caps.screen = true;
    const dispose = vi.fn(async () => undefined);
    const connection = await import('../src/main/connection.js');
    connection.configureConnectionRuntime({
      desktopSupported: () => true,
      desktopDriver: async () => ({
        capabilities: async () => ({
          available: true, capture: true, pointer: true, keyboard: true,
          clipboardRead: false, clipboardWrite: false, windows: true, uiElements: true, focus: true
        }),
        dispose
      }) as never
    });
    await connection.connect();
    await connection.shutdownConnection();
    expect(dispose).toHaveBeenCalledTimes(1);
  });
  it('masks configured Desktop permissions to what the selected driver can actually satisfy', async () => {
    Object.assign(mocks.caps, { screen: true, control: true, clipboardRead: true, clipboardWrite: true });
    const fakeDriver = {
      capabilities: async () => ({
        available: true, capture: true, pointer: false, keyboard: false,
        clipboardRead: false, clipboardWrite: false, windows: true, uiElements: false, focus: false
      })
    };
    const connection = await import('../src/main/connection.js');
    connection.configureConnectionRuntime({ desktopDriver: async () => fakeDriver as never, desktopSupported: () => true });
    await connection.connect();
    expect(mocks.contextCapsSeen).toMatchObject({ screen: true, control: false, clipboardRead: false, clipboardWrite: false });
  });
  it('keeps genuinely rootless Desktop and clipboard setups connectable', async () => {
    mocks.config.roots = [];
    Object.assign(mocks.caps, {
      browse: false,
      search: false,
      read: false,
      metadata: false,
      screen: true
    });
    const desktop = await import('../src/main/connection.js');
    await desktop.connect();
    expect(desktop.getStatus().state).toBe('connected');
    expect(mocks.starts).toBe(1);

    await desktop.disconnect();
    mocks.caps.screen = false;
    mocks.caps.clipboardRead = true;
    await desktop.connect();
    expect(desktop.getStatus().state).toBe('connected');
    expect(mocks.starts).toBe(2);
  });

  it('lets a CLI owner inject credential and Desktop hooks without loading the Electron defaults', async () => {
    const connection = await import('../src/main/connection.js');
    const getApiKey = vi.fn(async () => 'cli-key');
    const prewarmDesktop = vi.fn(async () => undefined);
    connection.configureConnectionRuntime({
      profile: 'cli',
      getApiKey,
      prewarmDesktop,
      desktopSupported: () => false
    });

    await connection.connect();

    expect(getApiKey).toHaveBeenCalledTimes(1);
    expect(prewarmDesktop).not.toHaveBeenCalled();
    expect(mocks.secretReached).not.toHaveBeenCalled();
    expect(mocks.prewarm).not.toHaveBeenCalled();
  });
});
