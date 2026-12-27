import { createHash, randomUUID } from 'node:crypto';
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
import { ZROK_COMGU_PORT, zrokResumeSchema, zrokRouteSchema, type ZrokResume } from './gemini-zrok-route.js';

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
const readZrokResume = (file: string) => readLocalRoute(file, input => zrokResumeSchema.parse(input));
const sameZrok = (a: GeminiZrokInput, b: GeminiZrokInput) => a.issuer === b.issuer && a.selectedRoot === b.selectedRoot;

function scope(settings: Settings, name: string) {
  const roots = geminiRoots(settings.roots, name);
  const { read, search, edit } = settings.capabilities;
  // Compare immutable snapshots, not references to mutable settings. A user may
  // toggle another folder or adjust capabilities while the prompt is open.
  const workspace = roots.map(r => [r.name, r.path, r.gemini, r.geminiGrantId, r.geminiEditId]);
  // The route belongs to its primary folder. Adding or removing other Gemini
  // folders refreshes the served set without invalidating the connection.
  const primary = JSON.stringify(workspace[0] ?? null);
  const key = JSON.stringify([primary, read, search, edit, settings.readOnly]);
  const capabilities = (read ? 1 : 0) | (search ? 2 : 0) |
    (read && edit && !settings.readOnly && roots.some(r => r.gemini === 'edit') ? 4 : 0);
  const valid = roots.length > 0 && roots.every(r => path.isAbsolute(r.path)) &&
    !roots.some((a, i) => roots.some((b, j) => i !== j && (isContained(a.path, b.path) || isContained(b.path, a.path))));
  return { roots, key, workspace: JSON.stringify(workspace), primary, capabilities, valid };
}

// Bind startup to the primary folder's grant generation and physical root, without duplicating paths or IDs.
const zrokScopeDigest = (workspace: string, ids: string) =>
  createHash('sha256').update(JSON.stringify([workspace, ids])).digest('hex');
const zrokRouteIdentity = ({ issuer, selectedRoot }: GeminiZrokInput, fileVersion: string) =>
  createHash('sha256').update(JSON.stringify([issuer, selectedRoot, fileVersion])).digest('hex');

function permitsZrok(approved: ReturnType<typeof scope>, current: ReturnType<typeof scope>) {
  return current.valid && approved.primary === current.primary && (current.capabilities & 3) !== 0 &&
    (current.capabilities & ~approved.capabilities) === 0;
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

async function persist(file: string, route: Route | GeminiZrokInput | ZrokResume, before: string, repair: boolean, stillValid: () => boolean) {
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
  const zrokResumePath = path.join(profileDirectory, 'gemini-zrok-resume.json');
  type ZrokSession = { route: GeminiZrokInput; allowed: () => boolean; stop: AbortController; run: Active; ready: boolean };
  let zrok: ZrokSession | undefined;
  let restoringZrok: Promise<void> | undefined;
  let stoppingZrok: Promise<void> | undefined;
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
    const ids = await identities(roots.slice(0, 1));
    const setupStillCurrent = async () => !!ids && !closed && key === scope(settings(), route.selectedRoot).key &&
      ids === await identities(roots.slice(0, 1)) && await selectedRouteUnchanged(route) &&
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
      return await selectedRouteUnchanged(route) && ids && ids === await identities(roots.slice(0, 1)) && valid();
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
      const ids = await identities(roots.slice(0, 1));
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
        if (!valid() || !await candidate.matchesMapping(checked) || ids !== await identities(roots.slice(0, 1))) throw unavailable();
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

  async function matchingResume(route: GeminiZrokInput, routeVersion: string) {
    const resumeVersion = await version(zrokResumePath);
    const intent = await readZrokResume(zrokResumePath);
    if (typeof intent === 'string' || !intent.active || !sameZrok(intent, route) ||
        routeVersion === 'missing' || intent.routeIdentity !== zrokRouteIdentity(route, routeVersion) ||
        routeVersion !== await version(zrokPath) || resumeVersion !== await version(zrokResumePath)) return;
    return { intent, resumeVersion };
  }

  async function zrokStatus(): Promise<GeminiZrokStatus> {
    const route = await readZrokRoute(zrokPath);
    const saved = typeof route === 'string' ? undefined : route;
    const resume = saved ? await version(zrokPath).then(stamp => matchingResume(saved, stamp)).catch(() => undefined) : undefined;
    const owner = zrok;
    const matches = () => !!saved && zrok === owner && !!owner?.ready &&
      sameZrok(owner.route, saved) && owner.allowed();
    const stages = matches() ? await owner?.run.status?.().catch(() => undefined) : undefined;
    const listening = zrok?.ready === true;
    const currentScope = matches();
    return { saved, listening, tailscaleActive: current?.hasListener() === true,
      ...(resume ? { autoResume: true } : {}),
      ...(restoringZrok ? { resumePending: true } : {}),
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
      const resumeBefore = await version(zrokResumePath);
      const approved = scope(settings(), route.selectedRoot);
      const { roots, key } = approved;
      const ids = await identities(roots.slice(0, 1));
      const stop = new AbortController();
      let established = false;
      const active = () => !closed && !stop.signal.aborted;
      const unchangedScope = () => !closed && key === scope(settings(), route.selectedRoot).key;
      const allowed = () => active() && permitsZrok(approved, scope(settings(), route.selectedRoot));
      const unchanged = async () => !!ids && unchangedScope() && ids === await identities(roots.slice(0, 1)) &&
        before === await version(zrokPath) && resumeBefore === await version(zrokResumePath) && unchangedScope();

      if (!roots[0]?.gemini || !(approved.capabilities & 3) || !ids || !await unchanged()) throw unavailable();
      // This distinct action explicitly approves the one anonymous outbound HTTPS
      // check, not use of a provider account, any route change, or OAuth itself.
      if (!await confirm({ ...route, port: ZROK_COMGU_PORT }, undefined, 'zrok')) throw new Error('GEMINI_CANCELLED');
      if (!await unchanged()) throw unavailable();

      const candidate = { route, allowed, stop, ready: false, run: await start({
        ...route, port: ZROK_COMGU_PORT, profileDirectory, provider: 'zrok', stillAllowed: () => established ? allowed() : active() && unchangedScope()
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
        // An older app must still read and verify this same route. Commit the
        // original two-field schema first; a torn two-file update cannot activate
        // a new address because startup binds to the exact committed route file.
        if (typeof previous === 'string' || !sameZrok(previous, route))
          await persist(zrokPath, route, before, false, unchangedScope);
        const routeVersion = await version(zrokPath);
        const committed = await readZrokRoute(zrokPath);
        const committedCurrent = async () => unchangedScope() && ids === await identities(roots.slice(0, 1)) &&
          routeVersion === await version(zrokPath) && unchangedScope();
        if (typeof committed === 'string' || !sameZrok(committed, route) || !await committedCurrent())
          throw unavailable();
        const intent: ZrokResume = { ...route, schema: 1, active: true,
          routeIdentity: zrokRouteIdentity(route, routeVersion), scope: zrokScopeDigest(approved.primary, ids),
          capabilities: approved.capabilities };
        await persist(zrokResumePath, intent, resumeBefore, false, unchangedScope);
        const savedIntent = await matchingResume(route, routeVersion);
        if (!savedIntent || savedIntent.intent.scope !== intent.scope ||
            savedIntent.intent.capabilities !== intent.capabilities || !await committedCurrent()) throw unavailable();
        established = candidate.ready = true;
        return { ...pairing, setup: { saved: route, listening: true, autoResume: true, ...stages } };
      } catch (error) {
        stop.abort();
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

  // Historical files did not remember Stop; one explicit verification upgrades
  // an existing route without replacing a still-valid pairing.
  function restoreZrok(): Promise<void> {
    if (restoringZrok) return restoringZrok;
    if (closed || busy || zrok || current?.hasListener()) return Promise.resolve();
    busy = true;
    restoringZrok = (async () => {
      let candidate: ZrokSession | undefined;
      try {
        const before = await version(zrokPath);
        const route = await readZrokRoute(zrokPath);
        if (typeof route === 'string' || closed) return;
        const resume = await matchingResume(route, before);
        if (!resume || closed) return;
        const { intent, resumeVersion } = resume;
        const live = scope(settings(), route.selectedRoot);
        const approved = { ...live, capabilities: intent.capabilities };
        const ids = await identities(live.roots.slice(0, 1));
        const legacyIds = await identities(live.roots);
        const legacyDigest = legacyIds ? zrokScopeDigest(live.workspace, legacyIds) : undefined;
        const stop = new AbortController();
        const allowed = () => !closed && !stop.signal.aborted && permitsZrok(approved, scope(settings(), route.selectedRoot));
        const unchanged = async () => allowed() && ids === await identities(live.roots.slice(0, 1)) &&
          before === await version(zrokPath) && resumeVersion === await version(zrokResumePath) && allowed();
        // New intents bind the primary folder; accept an older exact-set digest once.
        if (!live.roots[0]?.gemini || !ids || (intent.scope !== zrokScopeDigest(live.primary, ids) &&
            intent.scope !== legacyDigest) || !await unchanged()) return;
        const run = await start({ ...route, port: ZROK_COMGU_PORT, profileDirectory, provider: 'zrok', stillAllowed: allowed });
        candidate = { route, allowed, stop, ready: false, run };
        zrok = candidate;
        // No begin/arm or secret disclosure at startup. Keep the same one-time
        // proof, authorized only while the existing exact pair is resumable.
        const pairedAndCurrent = async () => await unchanged() && await run.canResume?.() === true && await unchanged();
        if (!run.proveZrok || !await pairedAndCurrent()) return;
        await run.proveZrok(pairedAndCurrent);
        if (!await pairedAndCurrent()) return;
        candidate.ready = true;
      } catch {
        // No automatic retry or browser handoff. Settings still exposes Stop
        // and manual Verify for a saved route that did not resume.
      } finally {
        if (candidate && !candidate.ready) {
          candidate.stop.abort();
          await candidate.run.close().catch(() => undefined);
          if (zrok === candidate) zrok = undefined;
        }
        busy = false;
        restoringZrok = undefined;
      }
    })();
    return restoringZrok;
  }

  // Explicit credential rotation on an already-verified route. Revoke only this
  // exact pair and arm a fresh confidential client + PIN without closing the
  // proven listener or changing the saved zrok route and resume intent.
  async function renewZrokPairing(): Promise<Pairing & { setup: GeminiZrokStatus }> {
    if (closed || busy) throw unavailable();
    const owner = zrok;
    const saved = await readZrokRoute(zrokPath);
    if (!owner?.ready || typeof saved === 'string' || !sameZrok(owner.route, saved) || !owner.allowed()) throw unavailable();
    busy = true;
    try {
      const route = owner.route;
      const routeVersion = await version(zrokPath);
      const resumeVersion = await version(zrokResumePath);
      const resume = await matchingResume(saved, routeVersion);
      const ids = await identities(scope(settings(), route.selectedRoot).roots.slice(0, 1));
      const unchanged = async () => !closed && zrok === owner && owner.ready && owner.allowed() &&
        sameZrok(owner.route, saved) && ids === await identities(scope(settings(), route.selectedRoot).roots.slice(0, 1)) &&
        routeVersion === await version(zrokPath) && resumeVersion === await version(zrokResumePath);
      if (!resume || !ids || !await unchanged()) throw unavailable();
      await owner.run.revoke();
      if (!await unchanged()) throw unavailable();
      const pairing = await owner.run.begin();
      const stages = await owner.run.status?.().catch(() => undefined);
      if (pairing.reused || pairing.mcpUrl !== route.issuer + '/mcp' || !await unchanged()) throw unavailable();
      return { ...pairing, setup: { saved: route, listening: true, autoResume: true, ...stages } };
    } finally { busy = false; }
  }

  // Add another Gemini account to the already-verified route without revoking
  // the accounts that are already paired. The pairing state enforces the limit.
  async function addZrokAccount(): Promise<Pairing & { setup: GeminiZrokStatus }> {
    if (closed || busy) throw unavailable();
    const owner = zrok;
    const saved = await readZrokRoute(zrokPath);
    if (!owner?.ready || typeof saved === 'string' || !sameZrok(owner.route, saved) || !owner.allowed()) throw unavailable();
    busy = true;
    try {
      const route = owner.route;
      const routeVersion = await version(zrokPath);
      const resumeVersion = await version(zrokResumePath);
      const resume = await matchingResume(saved, routeVersion);
      const ids = await identities(scope(settings(), route.selectedRoot).roots.slice(0, 1));
      const unchanged = async () => !closed && zrok === owner && owner.ready && owner.allowed() &&
        sameZrok(owner.route, saved) && ids === await identities(scope(settings(), route.selectedRoot).roots.slice(0, 1)) &&
        routeVersion === await version(zrokPath) && resumeVersion === await version(zrokResumePath);
      if (!resume || !ids || !await unchanged()) throw unavailable();
      const pairing = await owner.run.begin({ add: true });
      const stages = await owner.run.status?.().catch(() => undefined);
      if (pairing.reused || pairing.mcpUrl !== route.issuer + '/mcp' || !await unchanged()) throw unavailable();
      return { ...pairing, setup: { saved: route, listening: true, autoResume: true, ...stages } };
    } finally { busy = false; }
  }

  function stopZrok(): Promise<void> {
    if (stoppingZrok) return stoppingZrok;
    if (closed || busy) return Promise.reject(new Error('GEMINI_ZROK_BUSY'));
    const owner = zrok;
    owner?.stop.abort();
    busy = true;
    stoppingZrok = (async () => {
      try {
        const before = await version(zrokResumePath);
        // A Stop already initiated while the app was open still persists if
        // Quit arrives in flight. The legacy route and OAuth files stay intact.
        if (before !== 'missing')
          await persist(zrokResumePath, { schema: 1, active: false }, before, false, () => true);
      } finally {
        try {
          if (owner) {
            owner.ready = false;
            await owner.run.close();
            if (zrok === owner) zrok = undefined;
          }
        } finally {
          busy = false;
          stoppingZrok = undefined;
        }
      }
    })();
    return stoppingZrok;
  }

  return {
    status, checkRoute, saveRoute, disconnect, connectDraft, zrokStatus, connectZrok, restoreZrok, renewZrokPairing, addZrokAccount, stopZrok,
    async begin(options?: { add?: boolean }) {
      if (zrok) throw new Error('GEMINI_ZROK_BUSY');
      if (closed || busy) throw new Error('GEMINI_CANDIDATE_NOT_READY');
      busy = true;
      try {
        await drainInactive();
        if (closed) throw unavailable();
        current ??= await loadGeminiSetup(profileDirectory, approve, start, publish);
        if (!current || (await status()).state !== 'ready' || closed) throw new Error('GEMINI_CANDIDATE_NOT_READY');
        return await current.begin(options);
      } finally {
        // Keep an inactive handle until it drains. The next operation reloads
        // the saved route, rather than pinning a cancelled/stale selection.
        busy = false;
      }
    },
    async close() {
      closed = true;
      await Promise.all([current?.close(), zrok?.run.close(), restoringZrok, stoppingZrok]);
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
  async function prepare(allowReapproval: boolean, options?: { add?: boolean }): Promise<Pairing> {
    const session = active ?? await connect();
    const { run, ingress } = session;
    try {
      if (ingress) await ingress.verify(!allowReapproval);
      if (closed || active !== session) throw unavailable();
      const result = await run.begin(options);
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
      return prepare(false, options);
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
    async begin(options?: { add?: boolean }) {
      if (closed) throw new Error('Gemini connection is closing');
      if (inFlight) throw new Error('Gemini connection approval is already in progress');
      inFlight = prepare(active !== undefined, options);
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
