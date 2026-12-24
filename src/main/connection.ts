/**
 * Owns the lifecycle: local MCP server up, then tunnel(s) up, then connected.
 * Everything the UI shows about connection state comes from here.
 *
 * There is one local server and one or two published connectors. The Core connector is
 * what the app is for and is always published; Desktop is optional, is published only
 * when the user has both granted desktop permissions and configured a way to reach it,
 * and its absence is never allowed to fail the connection — a user who never wants
 * desktop control should not see a broken app because of a connector they did not create.
 */

import type { ConnectionStatus, SurfaceStatus, TunnelSettings } from '../shared/types.js';
import { requiresApprovedFilesystemRoot } from '../shared/capabilities.js';
import { effectiveCapabilities, getConfig } from './config.js';
import { logError, logInfo, logWarn } from './logger.js';
import { writePerfMcpEndpointMarker } from './perf-marker.js';
import { lastRequestAt, startMcpServer, tunnelProbeHeaders, type McpEndpoint } from './mcp/server.js';
import { lastToolCallAt } from './mcp/tools.js';
import { surfaceList, surfaceIsUseful, type SurfaceId } from './mcp/surfaces.js';
import { startTunnel, TunnelError, type TunnelHandle } from './tunnel/index.js';
import { desktopAutomationSupported } from './platform.js';
import { currentMachineProfile } from './machine/profile.js';
import type { RuntimeProfileName } from './runtime/profile.js';
import type { DesktopCapabilities, DesktopDriver } from './desktop/driver.js';

export interface ConnectionRuntimeDependencies {
  profile: RuntimeProfileName;
  getApiKey(): Promise<string | null>;
  prewarmDesktop(): void | Promise<void>;
  desktopSupported(): boolean;
  desktopDriver(): Promise<DesktopDriver | null>;
}

const defaultConnectionRuntime = (): ConnectionRuntimeDependencies => ({
  profile: 'desktop-app',
  getApiKey: async () => (await import('./secrets.js')).getSecret('openaiApiKey'),
  prewarmDesktop: async () => {
    if (process.platform !== 'win32') return;
    const { prewarmComputerHelper } = await import('./computer/index.js');
    await prewarmComputerHelper();
  },
  desktopSupported: () => desktopAutomationSupported(),
  desktopDriver: async () => {
    if (process.platform === 'win32') {
      const { createWindowsDesktopDriver } = await import('./desktop/windows.js');
      return createWindowsDesktopDriver();
    }
    if (process.platform === 'linux') {
      const { probeLinuxDesktop } = await import('./desktop/linux/index.js');
      return (await probeLinuxDesktop()).driver;
    }
    return null;
  }
});

let runtimeDependencies = defaultConnectionRuntime();
let activeDesktopCapabilities: DesktopCapabilities | undefined;
let activeDesktopDriver: DesktopDriver | null = null;
let activeDesktopRequested = false;
let activeDesktopOnCore = false;
let pendingSharedDesktopReconnect = false;

function desktopUsesCore(settings: TunnelSettings): boolean {
  return process.platform === 'linux' && settings.kind === 'openai' && settings.linuxDesktopOnCore === true;
}
let stopDesktopCapabilityListener: (() => void) | null = null;

function runtimeCapabilities(config: Parameters<typeof effectiveCapabilities>[0]) {
  const base = effectiveCapabilities(config);
  const desktop = activeDesktopCapabilities;
  if (!desktop || activeDesktopOnCore !== desktopUsesCore(config.tunnel)) {
    return { ...base, screen: false, control: false, clipboardRead: false, clipboardWrite: false };
  }
  const next = { ...base };
  next.screen = base.screen && desktop.available && desktop.capture;
  // Keep keyboard-only Wayland control usable even when frame-authorized pointer control is
  // intentionally withheld. The driver still gates each concrete action by its own authority.
  next.control = base.control && desktop.available && (desktop.pointer || desktop.keyboard);
  next.clipboardRead = base.clipboardRead && desktop.available && desktop.clipboardRead;
  next.clipboardWrite = base.clipboardWrite && desktop.available && desktop.clipboardWrite;
  return next;
}

function unavailableDesktopCapabilities(reason: string): DesktopCapabilities {
  return {
    available: false, capture: false, pointer: false, keyboard: false,
    clipboardRead: false, clipboardWrite: false, windows: false, uiElements: false, focus: false, reason
  };
}

/**
 * Selects the frontend-specific adapters used by the shared connection state machine.
 * CLI installs non-Electron credential/Desktop hooks before connect; Electron keeps the
 * lazy defaults. The connection module itself therefore stays importable in headless Node.
 */
export function configureConnectionRuntime(overrides: Partial<ConnectionRuntimeDependencies>): void {
  runtimeDependencies = { ...runtimeDependencies, ...overrides };
}

let endpoint: McpEndpoint | null = null;
/** The Core tunnel. Also the only tunnel on the cloudflared and manual paths. */
let tunnel: TunnelHandle | null = null;
/** The Desktop tunnel, on the OpenAI path only, and only when one is configured. */
let desktopTunnel: TunnelHandle | null = null;
/** The tunnel id `desktopTunnel` was started for, so a changed id is detectable. */
let desktopTunnelId: string | null = null;
/** Core-affecting transport settings the current run actually started with. */
let activeCoreTransport: Pick<TunnelSettings, 'kind' | 'tunnelId' | 'binaryPath'> | null = null;
let status: ConnectionStatus = {
  state: 'disconnected',
  detail: '',
  publicUrl: null,
  localUrl: null,
  handshakeAt: null,
  lastRequestAt: null,
  lastToolCallAt: null,
  health: null,
  surfaces: []
};

const listeners = new Set<(status: ConnectionStatus) => void>();
// Connect/disconnect can be triggered by the renderer, tray, auto-connect and app
// shutdown. Serialize those lifecycle transitions so a fast double click or a
// connect racing shutdown cannot stop resources another connect just created.
let lifecycleQueue: Promise<void> = Promise.resolve();
/** Invalidates late async reports from a tunnel that has already been replaced/stopped. */
let connectionGeneration = 0;
/**
 * Final app shutdown is a terminal lifecycle boundary, unlike an ordinary Disconnect.
 *
 * Merely enqueueing shutdown behind an in-flight connect let that connect finish publishing an
 * MCP endpoint/tunnel first. Cmd+Q can arrive while startMcpServer/startTunnel/Keychain awaits;
 * mark shutdown synchronously so each resumed await tears down what it just created instead of
 * briefly bringing a connector online while the app is already leaving.
 */
let shutdownRequested = false;

function enqueueLifecycle(operation: () => Promise<void>): Promise<void> {
  const run = lifecycleQueue.then(operation, operation);
  lifecycleQueue = run.catch(() => {});
  return run;
}

export function getStatus(): ConnectionStatus {
  // Read live rather than trusting the last stored copy: both clocks are set by
  // incoming requests, which do not go past setStatus, so a stored value would lag
  // behind reality by up to one tunnel report. The surface cards are rebuilt for the
  // same reason — what each connector would advertise follows the permission
  // checkboxes, which change without any connection event to recompute them.
  return {
    ...status,
    lastRequestAt: lastRequestAt(),
    lastToolCallAt: lastToolCallAt(),
    surfaces: describeSurfaces()
  };
}

export function onStatusChange(listener: (status: ConnectionStatus) => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function setStatus(next: Partial<ConnectionStatus>): void {
  status = { ...status, ...next };
  for (const listener of listeners) listener(status);
}

/**
 * The setup-facing description of every connector, whether or not it is running.
 *
 * Built even while disconnected, because this is what the setup screen reads: the user
 * needs the exact name and description to paste into ChatGPT *before* anything is live,
 * and asking them to invent either is how a connector ends up named "my pc" — a name the
 * model cannot address and a description it cannot route on.
 */
function describeSurfaces(): SurfaceStatus[] {
  const config = getConfig();
  const caps = runtimeCapabilities(config);
  // A remembered surface report belongs to the currently running local endpoint. Once that
  // endpoint is gone, carrying its state/public URL forward makes a completed disconnect
  // internally contradictory: the headline says disconnected while a connector card can
  // still say live and expose the dead tunnel URL. Preserve reports only while there is an
  // endpoint for them to describe; a fresh connect will populate its own generation again.
  const running = endpoint !== null;
  const shared = desktopUsesCore(config.tunnel);
  return surfaceList(currentMachineProfile()).filter((surface) => !shared || surface.id === 'core').map((surface) => {
    const available = surfaceIsUseful(surface.id, caps);
    const previous = status.surfaces.find((entry) => entry.id === surface.id);
    return {
      id: surface.id,
      connectorName: surface.connectorName,
      description: shared ? surface.description + ' Includes the enabled Linux Desktop tools.' : surface.description,
      cardSummary: shared ? 'Core and permitted Linux Desktop tools through one tunnel.' : surface.cardSummary,
      optional: !surface.required,
      available,
      localUrl: endpoint?.urls[surface.id] ?? null,
      publicUrl: running ? (previous?.publicUrl ?? null) : null,
      tools: toolsFor(surface.id),
      state: available && running ? (previous?.state ?? 'off') : 'off',
      detail: available ? (running ? (previous?.detail ?? '') : '') : desktopUnavailableDetail(surface.id),
      // Per connector, because a Core call proves nothing about whether the user ever
      // created the Desktop connector in ChatGPT. Publication is our side of the wire;
      // these two are the only evidence of the other side.
      lastRequestAt: lastRequestAt(surface.id),
      lastToolCallAt: lastToolCallAt(surface.id)
    };
  });
}

function desktopUnavailableDetail(id: SurfaceId): string {
  if (id === 'desktop' && !runtimeDependencies.desktopSupported()) {
    return 'Desktop automation is unavailable on this platform or graphical session. Core files and terminal remain available.';
  }
  return id === 'desktop'
    ? 'Turn on "See the screen", "Control mouse and keyboard" or a clipboard permission to use this connector.'
    : '';
}

/** The tools this surface would advertise right now, for the "what you get" list. */
function toolsFor(id: SurfaceId): string[] {
  const config = getConfig();
  const caps = runtimeCapabilities(config);
  if (id === 'desktop') {
    const computer = caps.control || caps.clipboardRead || caps.clipboardWrite;
    return [...(caps.screen ? ['observe'] : []), ...(computer ? ['computer'] : [])];
  }
  const tools: string[] = [];
  if (caps.read || caps.browse || caps.metadata) tools.push('read');
  if (caps.read) tools.push('view_image');
  if (!caps.command && caps.search) tools.push('find');
  if (caps.create || caps.edit || caps.move || caps.deleteFile) tools.push('apply_patch');
  if (caps.command) tools.push('exec_command', 'write_stdin');
  if (desktopUsesCore(config.tunnel)) tools.push(...toolsFor('desktop'));
  return tools;
}

function updateSurface(id: SurfaceId, next: Partial<SurfaceStatus>): void {
  setStatus({
    surfaces: status.surfaces.map((entry) => (entry.id === id ? { ...entry, ...next } : entry))
  });
}

/** Projects a whole-connection tunnel report onto one connector card. */
function surfaceStateForConnection(state: ConnectionStatus['state']): SurfaceStatus['state'] {
  if (state === 'connected') return 'live';
  if (state === 'starting-server' || state === 'connecting-tunnel') return 'starting';
  return 'error';
}

/**
 * Settings whose change means the existing Core tunnel can no longer represent the config.
 *
 * `desktopTunnelId` is intentionally absent: that second OpenAI tunnel is hot-swappable.
 * Irrelevant fields are normalised out too, so editing a hidden OpenAI id while Cloudflare is
 * active does not bounce a perfectly good connection.
 */
function coreTransport(settings: TunnelSettings): Pick<TunnelSettings, 'kind' | 'tunnelId' | 'binaryPath'> {
  return {
    kind: settings.kind,
    tunnelId: settings.kind === 'openai' ? settings.tunnelId : '',
    binaryPath: settings.kind === 'manual' ? '' : settings.binaryPath
  };
}

function sameCoreTransport(
  left: Pick<TunnelSettings, 'kind' | 'tunnelId' | 'binaryPath'>,
  right: Pick<TunnelSettings, 'kind' | 'tunnelId' | 'binaryPath'>
): boolean {
  return left.kind === right.kind && left.tunnelId === right.tunnelId && left.binaryPath === right.binaryPath;
}

/**
 * Derives a second surface's public URL from the first one's.
 *
 * Only correct for a transport that publishes a whole origin — cloudflared and a manual
 * reverse proxy — where both surfaces are already reachable at their own paths on the URL
 * the user was given. It is deliberately not used for the OpenAI tunnel, where a tunnel id
 * maps to one local URL and the second surface genuinely needs its own tunnel.
 */
function siblingPublicUrl(publicUrl: string | null, localUrl: string | null): string | null {
  if (!publicUrl || !localUrl) return null;
  try {
    const target = new URL(publicUrl);
    target.pathname = new URL(localUrl).pathname;
    return target.toString();
  } catch {
    return null;
  }
}

async function connectImpl(): Promise<void> {
  if (shutdownRequested) return;
  // Offline counts as running: the tunnel is alive and retrying on its own.
  if (
    status.state === 'connected' ||
    status.state === 'offline' ||
    status.state === 'starting-server' ||
    status.state === 'connecting-tunnel'
  ) {
    return;
  }
  await disconnectImpl();
  // disconnectImpl can itself await a live endpoint/tunnel. Final shutdown may be requested
  // while that stop is in progress; never mint a fresh generation afterwards and thereby undo
  // the synchronous invalidation performed by shutdownConnection().
  if (shutdownRequested) return;
  const generation = ++connectionGeneration;

  const config = getConfig();
  const requestedCaps = effectiveCapabilities(config);
  activeDesktopOnCore = desktopUsesCore(config.tunnel);
  const wantsDesktop = requestedCaps.screen || requestedCaps.control || requestedCaps.clipboardRead || requestedCaps.clipboardWrite;
  let candidateDesktopDriver = wantsDesktop && runtimeDependencies.desktopSupported()
    ? await runtimeDependencies.desktopDriver().catch((error) => {
        logWarn(`desktop driver unavailable: ${error instanceof Error ? error.message : String(error)}`);
        return null;
      })
    : null;
  activeDesktopCapabilities = wantsDesktop
    ? candidateDesktopDriver
      ? await candidateDesktopDriver.capabilities().catch((error) => unavailableDesktopCapabilities(error instanceof Error ? error.message : String(error)))
      : unavailableDesktopCapabilities('Desktop driver is unavailable in this graphical session.')
    : unavailableDesktopCapabilities('Desktop permissions are disabled for this connection generation.');
  const caps = runtimeCapabilities(config);
  // A root is required by the capabilities that actually cross the filesystem boundary,
  // not by the mere presence or absence of Desktop. Otherwise enabling screen/clipboard
  // could accidentally waive the root needed by Core's file or command semantics.
  if (!config.roots.some(root => root.enabled !== false) && requiresApprovedFilesystemRoot(config)) {
    await candidateDesktopDriver?.dispose().catch(() => undefined);
    candidateDesktopDriver = null;
    activeDesktopCapabilities = undefined;
    setStatus({ state: 'disconnected', detail: 'Add a folder before connecting.' });
    return;
  }

  try {
    setStatus({ state: 'starting-server', detail: 'Starting the local server…', publicUrl: null });
    const startedEndpoint = await startMcpServer(() => {
      const live = getConfig();
      return {
        roots: live.roots,
        caps: runtimeCapabilities(live),
        readOnly: live.readOnly,
        // The UI projection above and the endpoint must agree even after an upgrade
        // with legacy recording/worker settings still present in config.json.
        sessionTools: false,
        agentTools: false,
        privacyScreenshots: live.ui.privacyScreenshots
      };
    }, currentMachineProfile(), runtimeDependencies.profile, candidateDesktopDriver, activeDesktopOnCore);
    if (shutdownRequested || generation !== connectionGeneration) {
      await startedEndpoint.stop({ forceAfterMs: 30_000 }).catch(() => {});
      await candidateDesktopDriver?.dispose().catch(() => undefined);
      candidateDesktopDriver = null;
      activeDesktopCapabilities = undefined;
      return;
    }
    endpoint = startedEndpoint;
    activeDesktopRequested = wantsDesktop;
    activeDesktopDriver = candidateDesktopDriver;
    stopDesktopCapabilityListener?.();
    stopDesktopCapabilityListener = activeDesktopDriver?.onCapabilitiesChanged?.((capabilities) => {
      if (generation !== connectionGeneration || activeDesktopDriver === null) return;
      activeDesktopCapabilities = capabilities;
      setStatus({ surfaces: describeSurfaces() });
    }) ?? null;
    candidateDesktopDriver = null;
    setStatus({ localUrl: endpoint.url, surfaces: describeSurfaces() });
    void writePerfMcpEndpointMarker(process.env, endpoint.url).catch((error) =>
      logError(`performance MCP endpoint marker failed: ${error instanceof Error ? error.message : String(error)}`)
    );
    if (runtimeDependencies.desktopSupported() && (caps.screen || caps.control)) void runtimeDependencies.prewarmDesktop();
    updateSurface('core', { state: 'starting', detail: 'Connecting…' });

    const apiKey = await runtimeDependencies.getApiKey();
    if (shutdownRequested || generation !== connectionGeneration) {
      await disconnectImpl(30_000);
      return;
    }
    activeCoreTransport = coreTransport(config.tunnel);
    const startedTunnel = await startTunnel({
      localUrl: endpoint.url,
      settings: config.tunnel,
      apiKey,
      discoveryHeaders: tunnelProbeHeaders(),
      label: 'core',
      report: (report) => {
        if (generation !== connectionGeneration) return;
        setStatus({
          state: report.state,
          detail: report.detail,
          lastRequestAt: lastRequestAt(),
          ...(report.publicUrl === undefined ? {} : { publicUrl: report.publicUrl }),
          ...(report.handshakeAt === undefined ? {} : { handshakeAt: report.handshakeAt }),
          ...(report.health === undefined ? {} : { health: report.health })
        });
        updateSurface('core', {
          state: surfaceStateForConnection(report.state),
          detail: report.detail,
          ...(report.publicUrl === undefined ? {} : { publicUrl: report.publicUrl })
        });
        // On a whole-origin transport the Desktop surface is already published by this
        // same tunnel; it just needs its own path on the URL the user was handed.
        if (config.tunnel.kind !== 'openai' && report.publicUrl !== undefined) {
          const desktop = status.surfaces.find((entry) => entry.id === 'desktop');
          if (desktop?.available) {
            updateSurface('desktop', {
              publicUrl: siblingPublicUrl(report.publicUrl, desktop.localUrl),
              state: surfaceStateForConnection(report.state),
              detail: report.detail
            });
          }
        }
      }
    });
    if (shutdownRequested || generation !== connectionGeneration) {
      await startedTunnel.stop().catch(() => {});
      await disconnectImpl(30_000);
      return;
    }
    tunnel = startedTunnel;

    await startDesktopTunnel(generation, config.tunnel, apiKey);
  } catch (err) {
    await candidateDesktopDriver?.dispose().catch(() => undefined);
    candidateDesktopDriver = null;
    if (shutdownRequested || generation !== connectionGeneration) {
      await disconnectImpl(30_000);
      return;
    }
    const message = err instanceof TunnelError ? err.message : (err as Error).message;
    logError(`connect failed: ${message}`);
    await disconnectImpl();
    setStatus({
      state: err instanceof TunnelError ? 'tunnel-unavailable' : 'disconnected',
      detail: message
    });
  }
}

/**
 * Publishes the Desktop connector on the OpenAI path, when there is one to publish.
 *
 * Every failure here is contained. Desktop is optional, the user may not have created its
 * connector yet, and the coding connector must not go down because a second tunnel id was
 * mistyped — so this reports the problem on the Desktop card and leaves the connection up.
 */
async function startDesktopTunnel(
  generation: number,
  settings: TunnelSettings,
  apiKey: string | null
): Promise<void> {
  if (settings.kind !== 'openai') return;
  const desktop = status.surfaces.find((entry) => entry.id === 'desktop');
  if (!desktop?.available || !endpoint) return;
  if (!settings.desktopTunnelId) {
    updateSurface('desktop', {
      state: 'off',
      detail: 'Not published yet. Create a second Secure Tunnel for it and paste its tunnel id in Settings.'
    });
    return;
  }

  updateSurface('desktop', { state: 'starting', detail: 'Connecting…' });
  try {
    desktopTunnelId = settings.desktopTunnelId;
    const startedDesktopTunnel = await startTunnel({
      localUrl: endpoint.urls.desktop,
      settings: { ...settings, tunnelId: settings.desktopTunnelId },
      apiKey,
      discoveryHeaders: tunnelProbeHeaders(),
      label: 'desktop',
      report: (report) => {
        if (generation !== connectionGeneration) return;
        updateSurface('desktop', {
          state: surfaceStateForConnection(report.state),
          detail: report.detail,
          ...(report.publicUrl === undefined ? {} : { publicUrl: report.publicUrl })
        });
      }
    });
    if (shutdownRequested || generation !== connectionGeneration) {
      await startedDesktopTunnel.stop().catch(() => {});
      desktopTunnelId = null;
      return;
    }
    desktopTunnel = startedDesktopTunnel;
  } catch (err) {
    if (shutdownRequested || generation !== connectionGeneration) {
      desktopTunnelId = null;
      return;
    }
    const message = err instanceof TunnelError ? err.message : (err as Error).message;
    logWarn(`desktop connector not published: ${message}`);
    desktopTunnelId = null;
    updateSurface('desktop', { state: 'error', detail: message });
  }
}

/** Stops the Desktop tunnel, if one is running, and says so on its card. */
async function stopDesktopTunnel(detail: string): Promise<void> {
  if (!desktopTunnel) return;
  await desktopTunnel.stop().catch(() => {});
  desktopTunnel = null;
  desktopTunnelId = null;
  logInfo('desktop connector unpublished');
  updateSurface('desktop', { state: 'off', detail, publicUrl: null });
}

/**
 * Re-applies connector settings to a connection that is already up.
 *
 * Desktop-only settings are applied without disturbing Core. A setting that actually changes
 * Core's transport is different: leaving the old tunnel running made saved config, setup cards
 * and the transport doing the work disagree, and could even start a new-method Desktop tunnel
 * beside an old-method Core tunnel. Those deliberate connection-setting changes reconnect the
 * serialized lifecycle here; unrelated settings saves do not.
 */
async function applySettingsImpl(): Promise<void> {
  if (shutdownRequested) return;
  const config = getConfig();
  if (!endpoint) {
    if (pendingSharedDesktopReconnect && config.tunnel.kind === 'openai') {
      await connectImpl();
      if (endpoint !== null) pendingSharedDesktopReconnect = false;
    } else pendingSharedDesktopReconnect = false;
    return;
  }
  const requested = effectiveCapabilities(config);
  const wantsDesktop = requested.screen || requested.control || requested.clipboardRead || requested.clipboardWrite;
  if (wantsDesktop !== activeDesktopRequested || desktopUsesCore(config.tunnel) !== activeDesktopOnCore) {
    logInfo('desktop permission boundary changed; reconnecting to rebuild Desktop capability generation');
    // Preserve retry intent if a Linux shared-mode settings reconnect loses the endpoint.
    pendingSharedDesktopReconnect = activeDesktopOnCore || desktopUsesCore(config.tunnel);
    await disconnectImpl();
    await connectImpl();
    if (endpoint !== null) pendingSharedDesktopReconnect = false;
    return;
  }
  const desiredCoreTransport = coreTransport(config.tunnel);
  if (activeCoreTransport && !sameCoreTransport(activeCoreTransport, desiredCoreTransport)) {
    logInfo('core connection settings changed; reconnecting');
    await disconnectImpl();
    await connectImpl();
    return;
  }
  const caps = runtimeCapabilities(config);
  const available = surfaceIsUseful('desktop', caps);
  if (runtimeDependencies.desktopSupported() && (caps.screen || caps.control)) void runtimeDependencies.prewarmDesktop();
  // Rebuild the cards first: permissions may have changed which tools each surface would
  // advertise, and on a whole-origin transport that is all there is to do.
  setStatus({ surfaces: describeSurfaces() });

  if (config.tunnel.kind !== 'openai') {
    if (available) {
      const desktop = status.surfaces.find((entry) => entry.id === 'desktop');
      updateSurface('desktop', {
        publicUrl: siblingPublicUrl(status.publicUrl, desktop?.localUrl ?? null),
        state: surfaceStateForConnection(status.state),
        detail: status.detail
      });
    }
    return;
  }

  if (activeDesktopOnCore) return;
  if (!available) {
    await stopDesktopTunnel('Turn a desktop permission back on to publish this connector.');
    return;
  }
  if (desktopTunnel && desktopTunnelId === config.tunnel.desktopTunnelId) return;
  await stopDesktopTunnel('Reconnecting with the new tunnel…');
  await startDesktopTunnel(connectionGeneration, config.tunnel, await runtimeDependencies.getApiKey());
}

/** Applies a settings change to a live connection. Safe to call while disconnected. */
export function applySettings(): Promise<void> {
  return enqueueLifecycle(applySettingsImpl);
}

async function disconnectImpl(endpointForceAfterMs?: number): Promise<void> {
  // Invalidate callbacks first; stopping a child can itself cause exit/health events.
  connectionGeneration += 1;
  const stoppingDriver = activeDesktopDriver;
  activeDesktopDriver = null;
  activeDesktopRequested = false;
  stopDesktopCapabilityListener?.();
  stopDesktopCapabilityListener = null;
  // Stop local admission first and let accepted MCP calls finish recording before any
  // command process or durable writer is retired by the app-wide shutdown sequence.
  // The public tunnel may briefly see the now-closed loopback endpoint, which is preferable
  // to accepting a mutation after shutdown has already begun.
  if (endpoint) {
    const stopping = endpoint;
    endpoint = null;
    if (endpointForceAfterMs === undefined) await stopping.stop().catch(() => {});
    else await stopping.stop({ forceAfterMs: endpointForceAfterMs }).catch(() => {});
  }
  // MCP admission is stopped/drained before revoking the platform driver. Accepted requests keep
  // a direct reference to this generation's driver while the endpoint drains, so disposing it
  // any earlier can tear down a portal/helper in the middle of an already accepted action.
  await stoppingDriver?.dispose().catch(() => {});
  activeDesktopCapabilities = unavailableDesktopCapabilities('Desktop connection generation is not active.');
  if (desktopTunnel) {
    await desktopTunnel.stop().catch(() => {});
    desktopTunnel = null;
  }
  desktopTunnelId = null;
  if (tunnel) {
    await tunnel.stop().catch(() => {});
    tunnel = null;
  }
  activeCoreTransport = null;
  if (status.state !== 'disconnected') logInfo('disconnected');
  setStatus({
    state: 'disconnected',
    detail: '',
    publicUrl: null,
    localUrl: null,
    handshakeAt: null,
    health: null,
    surfaces: describeSurfaces()
  });
}

export function connect(): Promise<void> {
  if (shutdownRequested) return Promise.resolve();
  return enqueueLifecycle(connectImpl);
}

export function disconnect(): Promise<void> {
  return enqueueLifecycle(async () => {
    pendingSharedDesktopReconnect = false;
    await disconnectImpl();
  });
}

/**
 * Final app shutdown may bound the HTTP drain because the process itself is about to exit.
 * User disconnects and settings reconnects deliberately do not use this path: they keep
 * running afterward, so dropping a committed response there could make ChatGPT retry it.
 */
export function shutdownConnection(): Promise<void> {
  // Invalidate reports/publication immediately rather than after the lifecycle queue catches up.
  // Ordinary disconnect does not set this flag, so Settings can still disconnect/reconnect.
  shutdownRequested = true;
  connectionGeneration += 1;
  return enqueueLifecycle(() => disconnectImpl(30_000));
}

/** The running tunnel's own local health address, for the self-test. Null if none. */
export function tunnelHealthBase(): string | null {
  return tunnel?.healthBase?.() ?? null;
}

/** True while the local server is listening, regardless of tunnel state. */
export function isServerRunning(): boolean {
  return endpoint !== null;
}
