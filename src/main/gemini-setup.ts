import { randomUUID } from 'node:crypto';
import { link, lstat, open, realpath, rename, stat, unlink } from 'node:fs/promises';
import path from 'node:path';
import { setTimeout as wait } from 'node:timers/promises';
import { openGeminiFunnel, type FunnelLease } from './gemini-funnel.js';
import { authorizeGeminiPathReservation, type GeminiReservationApproval } from './gemini-path.js';
import { serveConfig } from './gemini-serve-client.js';
import { isContained } from './sandbox.js';
import { geminiRoots } from '../shared/gemini-roots.js';
import type { GeminiRouteCheck, GeminiSetupStatus, GeminiZrokInput, GeminiZrokStatus, Root } from '../shared/types.js';
import { revokeStoredGeminiPairing, startGeminiConnection } from './gemini-connection.js';
import { guidedIssuer, isPathIssuer, inspectGeminiRoute, routeSchema, type Route } from './gemini-route.js';
import { ZROK_COMGU_PORT, zrokRouteSchema } from './gemini-zrok-route.js';

type Active = Awaited<ReturnType<typeof startGeminiConnection>>;
type Ingress = {
  lease?: FunnelLease;
  verify(initial: boolean): Promise<void>;
  matches(check: GeminiRouteCheck): Promise<boolean>;
};
type Pairing = Awaited<ReturnType<Active['begin']>>;
type Settings = {
  roots: Root[]; capabilities: { read: boolean; search: boolean; edit?: boolean }; readOnly?: boolean;
};
type Confirm = (route: Route, purpose?: 'disconnect' | 'repair', reservation?: 'shared-root' | 'zrok') => Promise<boolean>;
type AuthorizeReservation = (route: Route, current: () => Promise<boolean>, consent: () => Promise<boolean>) =>
  Promise<GeminiReservationApproval | undefined>;
type Probe = (input: unknown, listening: boolean) => Promise<GeminiRouteCheck>;
const unavailable = () => new Error('GEMINI_ROUTE_NOT_READY');

async function readLocalRoute<T>(
  file: string, parse: (input: unknown) => T
): Promise<T | 'invalid' | 'missing' | 'unreadable'> {
  try {
    if (!(await lstat(file)).isFile()) return 'unreadable';
    const handle = await open(file, 'r');
    try {
      if (!(await handle.stat()).isFile()) return 'unreadable';
      // Bound the read itself, even if a different program is writing at the same time.
      const data = Buffer.alloc(4097);
      let length = 0;
      while (length < data.length) {
        const { bytesRead } = await handle.read(data, length, data.length - length);
        if (!bytesRead) break;
        length += bytesRead;
      }
      if (length > 4096) return 'invalid';
      try {
        // Windows PowerShell 5.1 can prefix its UTF-8 files with a BOM.
        const text = new TextDecoder('utf-8', { fatal: true }).decode(data.subarray(0, length));
        return parse(JSON.parse(text));
      } catch { return 'invalid'; }
    } finally { await handle.close(); }
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === 'ENOENT' ? 'missing' : 'unreadable';
  }
}

const readRoute = (file: string) => readLocalRoute(file, input => routeSchema.parse(input));
const readZrokRoute = (file: string) => readLocalRoute(file, input => zrokRouteSchema.parse(input));
const sameZrok = (a: GeminiZrokInput, b: GeminiZrokInput) => a.issuer === b.issuer && a.selectedRoot === b.selectedRoot;

function scope(settings: Settings, name: string) {
  const roots = geminiRoots(settings.roots, name);
  const { read, search, edit } = settings.capabilities;
  // Compare immutable snapshots, not references to mutable settings. A user may
  // toggle another folder or adjust edit scope while the prompt is open.
  const key = JSON.stringify([roots.map(r => [r.name, r.path, r.gemini, r.geminiGrantId, r.geminiEditId]),
    read, search, edit, settings.readOnly]);
  return { roots, key };
}

async function identities(roots: Root[]) {
  if (!roots.length || roots.some(root => !path.isAbsolute(root.path))) return;
  try {
    const ids = [];
    const locations: string[] = [];
    for (const root of roots) {
      const canonical = await realpath(root.path);
      if (locations.some(prior => isContained(prior, canonical) || isContained(canonical, prior))) return;
      const info = await stat(canonical, { bigint: true });
      if (!info.isDirectory() || info.ino === 0n || await realpath(root.path) !== canonical) return;
      ids.push([canonical, String(info.dev), String(info.ino), String(info.birthtimeNs)]);
      locations.push(canonical);
    }
    return JSON.stringify(ids);
  } catch { return; }
}

async function version(file: string): Promise<string> {
  try {
    const meta = await lstat(file, { bigint: true });
    if (!meta.isFile() || meta.nlink !== 1n || meta.size > 4096n) throw unavailable();
    return [meta.dev, meta.ino, meta.mtimeNs, meta.ctimeNs, meta.size].join(':');
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ENOENT') return 'missing';
    throw unavailable();
  }
}

async function persist(file: string, route: Route | GeminiZrokInput, before: string, repair: boolean, stillValid: () => boolean) {
  const temp = file + '.' + randomUUID() + '.tmp';
  const handle = await open(temp, 'wx', 0o600);
  try {
    try {
      await handle.writeFile(JSON.stringify(route) + '\n', 'utf8');
      await handle.sync();
    } finally { await handle.close(); }
    // Never replace a new file that appeared while the checks were running.
    if (before !== await version(file) || !stillValid()) throw unavailable();
    if (before === 'missing') await link(temp, file);
    else {
      // Back up a malformed local file only after a native repair confirmation.
      if (repair) await link(file, file + '.' + randomUUID() + '.bak');
      await rename(temp, file);
    }
  } finally { await unlink(temp).catch(() => undefined); }
}

function ready(check: GeminiRouteCheck, route: Route): boolean {
  return (check.state === 'available' || check.state === 'mapped') && check.issuer === route.issuer;
}

// Status is local-only: no CLI, bind, changes to permissions or exposure.
// A route check is an explicit action, and never creates/modifies any mapping.
export function createGeminiSetup(
  profileDirectory: string, confirm: Confirm, settings: () => Settings, start = startGeminiConnection,
  probe: Probe = inspectGeminiRoute, openFunnel = openGeminiFunnel,
  reserve: AuthorizeReservation = (route, valid, consent) => authorizeGeminiPathReservation(route, valid, consent, serveConfig),
  onZrokInterstitial?: (issuer: string, stillCurrent: () => Promise<boolean>) => Promise<void>
) {
  const configPath = path.join(profileDirectory, 'gemini-route.json');
  const zrokPath = path.join(profileDirectory, 'gemini-zrok-route.json');
  let zrok: { route: GeminiZrokInput; key: string; run: Active; ready: boolean } | undefined;
  let current: Awaited<ReturnType<typeof loadGeminiSetup>> = null;
  let approvedScope: string | undefined;
  let approvedIds: string | undefined;
  let approvedReservation: GeminiReservationApproval | undefined;
  let draftVersion: string | undefined;
  let closed = false;
  let busy = false;

  async function status(): Promise<GeminiSetupStatus> {
    const route = await readRoute(configPath);
    const listener = current?.hasListener() ? { listening: true } : {};
    if (typeof route === 'string') return { state: route, configPath, ...listener };
    if ((listener.listening || busy) && current && !current.matches(route)) return { state: 'restart', configPath, ...listener };
    const { selectedRoot: root, issuer, port } = route;
    const info = { root, configPath, issuer, port, ...listener };
    const { key, roots } = scope(settings(), root);
    const valid = await identities(roots);
    const live = settings();
    if (!valid || (isPathIssuer(issuer) && !roots[0]?.gemini) || key !== scope(live, root).key) return { ...info, state: 'workspace' };
    const { read, search } = live.capabilities;
    if (!read && !search) return { ...info, state: 'permissions' };
    if (listener.listening && approvedScope !== key) return { ...info, state: 'restart' };
    const stages = await current?.diagnostics().catch(() => undefined);
    return { ...info, ...stages, state: 'ready' };
  }

  async function selectedRouteUnchanged(route: Route): Promise<boolean> {
    const owner = current;
    if (closed || !owner?.matches(route)) return false;
    const pending = draftVersion;
    if (pending !== undefined) {
      return pending === await version(configPath) && draftVersion === pending && owner === current && !closed;
    }
    const saved = await readRoute(configPath);
    return typeof saved !== 'string' && owner.matches(saved) && owner === current && !closed;
  }

  async function approve(route: Route) {
    approvedReservation = undefined;
    const { roots, key } = scope(settings(), route.selectedRoot);
    const ids = await identities(roots);
    const setupStillCurrent = async () => !!ids && !closed && key === scope(settings(), route.selectedRoot).key &&
      ids === await identities(roots) && await selectedRouteUnchanged(route) &&
      !closed && key === scope(settings(), route.selectedRoot).key;
    if (!ids || key !== scope(settings(), route.selectedRoot).key || closed) return false;
    let approval: GeminiReservationApproval | undefined;
    if (isPathIssuer(route.issuer)) {
      if (!roots[0]?.gemini || !await setupStillCurrent()) throw unavailable();
      const before = await probe(route, false);
      if (!ready(before, route) || before.foreground) throw unavailable();
      // An unsaved draft can only use the dedicated, consent-bound migration.
      if (draftVersion !== undefined && !before.reservationRequired) throw unavailable();
      if (before.reservationRequired) {
        if (before.state !== 'available') throw unavailable();
        approval = await reserve(route, setupStillCurrent, () => confirm(route, undefined, 'shared-root'));
        if (!approval) return false;
      } else if (!await confirm(route)) return false;
    } else if (!await confirm(route)) return false;
    if (closed) return false;
    // Legacy profiles can still be used for local pairing without a Tailscale
    // install. Guided routes must pass a fresh, read-only check after approval.
    if (roots[0]?.gemini && guidedIssuer(route.issuer)) {
      const check = await probe(route, false);
      if (!ready(check, route) || !!check.reservationRequired !== !!approval || (approval && check.state !== 'available'))
        throw unavailable();
      if (check.foreground) throw new Error('GEMINI_EXTERNAL_FUNNEL');
    }
    if (draftVersion === undefined && (await status()).state !== 'ready') return false;
    if (!await setupStillCurrent()) return false;
    approvedScope = key;
    approvedIds = ids;
    approvedReservation = approval;
    return true;
  }

  // Only invoked after explicit local approval AND a successful bind by this
  // profile's scoped Gemini gateway. Neither Status, Check nor Save can get here.
  async function publish(route: Route): Promise<Ingress | undefined> {
    const { roots, key } = scope(settings(), route.selectedRoot);
    const ids = approvedIds;
    const valid = () => !closed && key === approvedScope && key === scope(settings(), route.selectedRoot).key;
    async function unchanged() {
      return await selectedRouteUnchanged(route) && ids && ids === await identities(roots) && valid();
    }
    if (!await unchanged()) throw unavailable();
    // Inherited local-only permissions and legacy port 443 are not consent
    // to change the device's public routing.
    if (!roots[0]?.gemini && isPathIssuer(route.issuer)) throw unavailable();
    if (!roots[0]?.gemini || !guidedIssuer(route.issuer)) return;
    const before = await probe(route, true);
    const reservation = approvedReservation;
    if (!ready(before, route) || !await unchanged() || !!before.reservationRequired !== !!reservation ||
        (reservation && before.state !== 'available')) throw unavailable();
    if (before.foreground) throw new Error('GEMINI_EXTERNAL_FUNNEL');
    const lease = before.state === 'available' ? await (reservation
      ? openFunnel(route, valid, reservation) : openFunnel(route, valid)).catch(error => {
      if (error instanceof Error && error.message === 'GEMINI_PATH_UNCERTAIN') throw error;
      throw unavailable();
    }) : undefined;
    const alive = () => valid() && (!lease || lease.alive());
    const matches = async (check: GeminiRouteCheck) =>
      check.state === 'mapped' && check.issuer === route.issuer && !!check.foreground === (!!lease && !isPathIssuer(route.issuer)) &&
      !!check.reservationRequired === !!reservation && (!reservation || await lease?.verifyReservation?.() === true);
    return {
      lease, matches,
      async verify(initial) {
        // Revalidate the approved route and folder identities on both sides
        // of the awaited Serve probe, including when disclosing a pairing.
        if (!alive() || !await unchanged() || !alive()) throw unavailable();
        // A CLI process alone proves nothing. Only wait for propagation of
        // our freshly started session, never for an occupied or changed route.
        const deadline = Date.now() + 7000;
        let check = before;
        if (lease || !initial) {
          for (;;) {
            if (!alive()) throw unavailable();
            check = await probe(route, true);
            if (!initial || !lease || check.state !== 'available' || check.issuer !== route.issuer ||
                !alive() || Date.now() >= deadline) break;
            await wait(180);
          }
        }
        if (!await matches(check) || !await unchanged() || !alive()) throw unavailable();
      }
    };
  }

  async function checkRoute(input: unknown): Promise<GeminiRouteCheck> {
    if (closed || busy) return { state: 'unavailable' };
    busy = true;
    try {
      const owner = current;
      const listening = !!owner?.hasListener();
      if (listening) {
        const parsed = routeSchema.safeParse(input);
        if (!parsed.success || !owner?.matches(parsed.data)) return { state: 'conflict' };
      }
      const check = await probe(input, listening);
      if (closed || (listening && (owner !== current || !owner?.hasListener()))) return { state: 'unavailable' };
      // Check is diagnostic only. An externally changed route is not verified
      // just because its target is unchanged, but do not stop or claim it here.
      if (listening && check.state === 'mapped' && !await owner?.matchesMapping(check))
        return { state: 'conflict', issuer: check.issuer };
      if (closed || (listening && (owner !== current || !owner?.hasListener()))) return { state: 'unavailable' };
      return check;
    } finally { busy = false; }
  }

  async function drainInactive() {
    // An app-owned child can exit independently. Its gateway may still be
    // draining even after it stopped being admissible as an active listener.
    if (current && !current.hasListener()) {
      await current.close();
      current = null;
    }
  }

  async function saveRoute(input: unknown) {
    const parsed = routeSchema.safeParse(input);
    if (!parsed.success || !guidedIssuer(parsed.data.issuer)) throw new Error('GEMINI_ROUTE_INVALID');
    if (closed || busy || current?.hasListener()) throw unavailable();
    busy = true;
    try {
      await drainInactive();
      if (closed) throw unavailable();
      const route = parsed.data;
      const { roots, key } = scope(settings(), route.selectedRoot);
      const valid = () => !closed && scope(settings(), route.selectedRoot).key === key;
      const ids = await identities(roots);
      if (!roots[0]?.gemini || !ids) throw unavailable();
      const before = await version(configPath);
      const previous = await readRoute(configPath);
      if (previous === 'unreadable' || !valid()) throw unavailable();
      if (previous === 'invalid' && !await confirm(route, 'repair')) throw new Error('GEMINI_CANCELLED');
      if (!valid()) throw unavailable();
      const check = await probe(route, false);
      if (!ready(check, route) || check.reservationRequired || ids !== await identities(roots)) throw unavailable();
      await persist(configPath, route, before, previous === 'invalid', valid);
      return await status();
    } finally { busy = false; }
  }

  async function disconnect() {
    if (closed || busy) throw unavailable();
    busy = true;
    try {
      // An edited or missing config must not prevent stopping the original
      // listener, or cause revocation of a different issuer's credentials.
      await drainInactive();
      const route = current?.route ?? await readRoute(configPath);
      if (typeof route === 'string' || closed) throw unavailable();
      const { key, roots } = scope(settings(), route.selectedRoot);
      const ids = current ? undefined : await identities(roots);
      if (!current && (!ids || key !== scope(settings(), route.selectedRoot).key || closed)) throw unavailable();
      if (!await confirm(route, 'disconnect')) throw new Error('GEMINI_CANCELLED');
      if (closed) throw unavailable();
      if (current) {
        const running = current;
        try { await running.revoke(); }
        finally {
          approvedScope = approvedIds = approvedReservation = undefined;
          // Keep the cleanup handle until close succeeds. On a cleanup error
          // do not silently start a new listener or report a successful quit.
          await running.close();
          current = null;
        }
      } else {
        const after = await readRoute(configPath);
        if (typeof after === 'string' || JSON.stringify(route) !== JSON.stringify(after) ||
            ids !== await identities(roots) || key !== scope(settings(), route.selectedRoot).key || closed) throw unavailable();
        await revokeStoredGeminiPairing({ profileDirectory, selectedRoot: route.selectedRoot, issuer: route.issuer });
      }
    } finally { busy = false; }
  }

  // An eligible public catch-all is the only unsaved route that can start.
  // Until native consent, exact daemon publication and local pairing
  // preparation succeed, the previous profile file and its pairing stay put.
  async function connectDraft(input: unknown) {
    const parsed = routeSchema.safeParse(input);
    if (!parsed.success || !isPathIssuer(parsed.data.issuer)) throw new Error('GEMINI_ROUTE_INVALID');
    if (zrok) throw new Error('GEMINI_ZROK_BUSY');
    if (closed || busy || current?.hasListener()) throw unavailable();
    busy = true;
    try {
      await drainInactive();
      const before = await version(configPath);
      const previous = await readRoute(configPath);
      if (closed || previous === 'invalid' || previous === 'unreadable' || before !== await version(configPath))
        throw unavailable();
      const route = parsed.data;
      const { roots, key } = scope(settings(), route.selectedRoot);
      const { read, search } = settings().capabilities;
      const ids = await identities(roots);
      if (!roots[0]?.gemini || !ids || (!read && !search) || closed || key !== scope(settings(), route.selectedRoot).key)
        throw unavailable();

      const candidate = setupGeminiSession(profileDirectory, route, approve, start, publish);
      current = candidate;
      draftVersion = before;
      const valid = () => !closed && candidate === current && candidate.hasListener() &&
        key === approvedScope && ids === approvedIds && key === scope(settings(), route.selectedRoot).key;
      try {
        const pairing = await candidate.begin();
        const stages = await candidate.diagnostics().catch(() => undefined);
        const checked = await probe(route, true);
        if (!valid() || !await candidate.matchesMapping(checked) || ids !== await identities(roots)) throw unavailable();
        // Native approval is not a Google OAuth exchange. Report the actual
        // pairing status, and only disclose prepared details after commit.
        await persist(configPath, route, before, false, valid);
        const setup: GeminiSetupStatus = { ...stages, configPath, root: route.selectedRoot, issuer: route.issuer,
          port: route.port, listening: true, state: 'ready' };
        return { ...pairing, setup };
      } catch (error) {
        await candidate.close();
        if (current === candidate) current = null;
        approvedScope = approvedIds = approvedReservation = undefined;
        throw error;
      } finally { draftVersion = undefined; }
    } finally { busy = false; }
  }

  async function zrokStatus(): Promise<GeminiZrokStatus> {
    const route = await readZrokRoute(zrokPath);
    const saved = typeof route === 'string' ? undefined : route;
    const owner = zrok;
    const matches = () => !!saved && zrok === owner && !!owner?.ready &&
      sameZrok(owner.route, saved) && owner.key === scope(settings(), saved.selectedRoot).key;
    const stages = matches() ? await owner?.run.status?.().catch(() => undefined) : undefined;
    const listening = zrok?.ready === true;
    const currentScope = matches();
    return { saved, listening, tailscaleActive: current?.hasListener() === true,
      ...(currentScope ? stages : listening ? { scopeChanged: true } : {}),
      ...(route === 'invalid' || route === 'unreadable' ? { unavailable: true } : {}) };
  }

  async function connectZrok(input: unknown): Promise<Pairing & { setup: GeminiZrokStatus }> {
    const parsed = zrokRouteSchema.safeParse(input);
    if (!parsed.success) throw new Error('GEMINI_ROUTE_INVALID');
    // Stop is deliberate, even before OAuth completes: a late token exchange
    // must not race a new proof and lose the listener it was connecting to.
    if (closed || busy || zrok || current?.hasListener()) throw new Error('GEMINI_ZROK_BUSY');
    busy = true;
    try {
      const route = parsed.data;
      const before = await version(zrokPath);
      const previous = await readZrokRoute(zrokPath);
      if (previous === 'invalid' || previous === 'unreadable' || before !== await version(zrokPath))
        throw new Error('GEMINI_ZROK_SETTINGS');
      const { roots, key } = scope(settings(), route.selectedRoot);
      const { read, search } = settings().capabilities;
      const ids = await identities(roots);
      const allowed = () => !closed && key === scope(settings(), route.selectedRoot).key;
      const unchanged = async () => !!ids && allowed() && ids === await identities(roots) &&
        before === await version(zrokPath) && allowed();

      if (!roots[0]?.gemini || (!read && !search) || !await unchanged()) throw unavailable();
      // This distinct action explicitly approves the one anonymous outbound HTTPS
      // check, not use of a provider account, any route change, or OAuth itself.
      if (!await confirm({ ...route, port: ZROK_COMGU_PORT }, undefined, 'zrok')) throw new Error('GEMINI_CANCELLED');
      if (!await unchanged()) throw unavailable();

      const candidate = { route, key, ready: false, run: await start({
        ...route, port: ZROK_COMGU_PORT, profileDirectory, provider: 'zrok', stillAllowed: allowed
      }).catch(error => {
        if ((error as NodeJS.ErrnoException)?.code === 'EADDRINUSE') throw new Error('GEMINI_ZROK_PORT_BUSY');
        throw error;
      }) };
      zrok = candidate;
      let interstitial = false;
      try {
        if (!await unchanged() || !candidate.run.proveZrok) throw unavailable();
        try { await candidate.run.proveZrok(unchanged); }
        catch (error) {
          interstitial = error instanceof Error && error.message === 'GEMINI_ZROK_INTERSTITIAL';
          throw error;
        }
        if (!await unchanged()) throw unavailable();
        const pairing = await candidate.run.begin();
        const stages = await candidate.run.status?.().catch(() => undefined);
        if (pairing.mcpUrl !== route.issuer + '/mcp' || !await unchanged()) throw unavailable();
        // Keep the old Tailscale file and all previous issuer credentials. Do
        // not rewrite even the zrok profile when an unchanged verified name is reused.
        if (typeof previous === 'string' || !sameZrok(previous, route))
          await persist(zrokPath, route, before, false, allowed);
        candidate.ready = true;
        return { ...pairing, setup: { saved: route, listening: true, ...stages } };
      } catch (error) {
        candidate.ready = false;
        await candidate.run.close();
        if (zrok === candidate) zrok = undefined;
        if (interstitial && onZrokInterstitial) {
          // Manual browser review never replaces proof. The candidate is closed
          // before offering it, and a delayed click must still match this scope.
          let pending = true;
          const stillCurrent = async () => {
            try { return pending && !zrok && await unchanged() && pending && !zrok; }
            catch { return false; }
          };
          try {
            if (await stillCurrent()) await onZrokInterstitial(route.issuer, stillCurrent);
          } catch { /* Presentation failure must not replace the blocked proof result. */ }
          finally { pending = false; }
        }
        throw error;
      }
    } finally { busy = false; }
  }

  async function stopZrok(): Promise<void> {
    if (closed || busy) throw new Error('GEMINI_ZROK_BUSY');
    const owner = zrok;
    if (!owner) return;
    busy = true;
    try {
      owner.ready = false;
      await owner.run.close();
      if (zrok === owner) zrok = undefined;
    } finally { busy = false; }
  }

  return {
    status, checkRoute, saveRoute, disconnect, connectDraft, zrokStatus, connectZrok, stopZrok,
    async begin() {
      if (zrok) throw new Error('GEMINI_ZROK_BUSY');
      if (closed || busy) throw new Error('GEMINI_CANDIDATE_NOT_READY');
      busy = true;
      try {
        await drainInactive();
        if (closed) throw unavailable();
        current ??= await loadGeminiSetup(profileDirectory, approve, start, publish);
        if (!current || (await status()).state !== 'ready' || closed) throw new Error('GEMINI_CANDIDATE_NOT_READY');
        return await current.begin();
      } finally {
        // Keep an inactive handle until it drains. The next operation reloads
        // the saved route, rather than pinning a cancelled/stale selection.
        busy = false;
      }
    },
    async close() {
      closed = true;
      await Promise.all([current?.close(), zrok?.run.close()]);
    }
  };
}

export async function loadGeminiSetup(
  profileDirectory: string, confirm: Confirm, start = startGeminiConnection,
  publish?: (route: Route) => Promise<Ingress | undefined>
) {
  const loaded = await readRoute(path.join(profileDirectory, 'gemini-route.json'));
  if (typeof loaded === 'string') return null;
  return setupGeminiSession(profileDirectory, loaded, confirm, start, publish);
}

function setupGeminiSession(
  profileDirectory: string, route: Route, confirm: Confirm, start: typeof startGeminiConnection,
  publish?: (route: Route) => Promise<Ingress | undefined>
) {
  let closed = false;
  type Session = { run: Active; ingress?: Ingress; stopping?: Promise<void> };
  let active: Session | undefined;
  let retirement: Promise<void> | undefined;
  let inFlight: Promise<Pairing> | undefined;
  let closing: Promise<void> | undefined;
  function retire(session: Session) {
    if (active === session) active = undefined;
    if (!session.stopping) {
      retirement = session.stopping = Promise.resolve().then(async () => {
        // Stop the owned proxy first. Never reset other mappings. Even a failed
        // stop must not leave a file-serving listener alive.
        try { await session.ingress?.lease?.close(); }
        finally { await session.run.close(); }
      });
    }
    return session.stopping;
  }
  async function drainRetirement() {
    const pending = retirement;
    if (pending) {
      await pending;
      if (retirement === pending) retirement = undefined;
    }
  }
  async function connect() {
    await drainRetirement();
    if (closed || !await confirm(route) || closed) throw new Error('Gemini connection was not approved');
    const session: Session = { run: await start({ ...route, profileDirectory }) };
    try {
      if (closed) throw new Error('Gemini connection is closing');
      if (publish) session.ingress = await publish(route);
      if (closed) throw new Error('Gemini connection is closing');
      active = session;
      // Loss of our child pauses the local endpoint. Never revoke a valid
      // stored pair or reopen public access in the background.
      void session.ingress?.lease?.exited.then(() => {
        if (active === session) return retire(session);
      }).catch(() => undefined);
      return session;
    } catch (error) {
      await retire(session);
      throw error;
    }
  }
  async function prepare(allowReapproval: boolean): Promise<Pairing> {
    const session = active ?? await connect();
    const { run, ingress } = session;
    try {
      if (ingress) await ingress.verify(!allowReapproval);
      if (closed || active !== session) throw unavailable();
      const result = await run.begin();
      if (closed) throw new Error('Gemini connection is closing');
      // The CLI or another local actor may have changed the mapping while
      // arming or resuming. Never disclose a URL, credential or reuse result
      // on earlier evidence. This final read does not wait or reopen a route.
      if (ingress) await ingress.verify(false);
      if (closed || active !== session) throw unavailable();
      return result;
    } catch (error) {
      const invalidated = error instanceof Error && error.message === 'GEMINI_CANDIDATE_NOT_READY';
      if (invalidated || ingress) await retire(session);
      // A changed workspace requires new native approval. Route errors never
      // automatically recreate a Funnel or prompt twice.
      if (!invalidated || !allowReapproval || closed) throw error;
      return prepare(false);
    }
  }
  return {
    route,
    diagnostics: async () => active?.run.status?.(),
    async revoke() {
      if (closed || !active || inFlight) throw unavailable();
      await active.run.revoke();
    },
    matches: (next: Route) => route.selectedRoot === next.selectedRoot && route.issuer === next.issuer && route.port === next.port,
    hasListener: () => active !== undefined,
    matchesMapping: async (check: GeminiRouteCheck) => await active?.ingress?.matches(check) ?? true,
    async begin() {
      if (closed) throw new Error('Gemini connection is closing');
      if (inFlight) throw new Error('Gemini connection approval is already in progress');
      inFlight = prepare(active !== undefined);
      try { return await inFlight; }
      finally { inFlight = undefined; }
    },
    close() {
      closed = true;
      return closing ??= (async () => {
        await inFlight?.catch(() => undefined);
        if (active) await retire(active);
        await drainRetirement();
      })();
    }
  };
}
