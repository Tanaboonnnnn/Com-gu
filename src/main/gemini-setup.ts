import { randomUUID } from 'node:crypto';
import { link, lstat, open, realpath, rename, stat, unlink } from 'node:fs/promises';
import path from 'node:path';
import { setTimeout as wait } from 'node:timers/promises';
import { openGeminiFunnel, type FunnelLease } from './gemini-funnel.js';
import { isContained } from './sandbox.js';
import { geminiRoots } from '../shared/gemini-roots.js';
import type { GeminiRouteCheck, GeminiSetupStatus, Root } from '../shared/types.js';
import { revokeStoredGeminiPairing, startGeminiConnection } from './gemini-connection.js';
import { guidedIssuer, isPathIssuer, inspectGeminiRoute, routeSchema, type Route } from './gemini-route.js';

type Active = Awaited<ReturnType<typeof startGeminiConnection>>;
type Ingress = {
  lease?: FunnelLease;
  verify(initial: boolean): Promise<void>;
  matches(check: GeminiRouteCheck): boolean;
};
type Pairing = Awaited<ReturnType<Active['begin']>>;
type Settings = {
  roots: Root[]; capabilities: { read: boolean; search: boolean; edit?: boolean }; readOnly?: boolean;
};
type Confirm = (route: Route, purpose?: 'disconnect' | 'repair') => Promise<boolean>;
type Probe = (input: unknown, listening: boolean) => Promise<GeminiRouteCheck>;
const unavailable = () => new Error('GEMINI_ROUTE_NOT_READY');

async function readRoute(file: string): Promise<Route | 'invalid' | 'missing' | 'unreadable'> {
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
        return routeSchema.parse(JSON.parse(text));
      } catch { return 'invalid'; }
    } finally { await handle.close(); }
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === 'ENOENT' ? 'missing' : 'unreadable';
  }
}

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

async function persist(file: string, route: Route, before: string, repair: boolean, stillValid: () => boolean) {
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
  probe: Probe = inspectGeminiRoute, openFunnel = openGeminiFunnel
) {
  const configPath = path.join(profileDirectory, 'gemini-route.json');
  let current: Awaited<ReturnType<typeof loadGeminiSetup>> = null;
  let approvedScope: string | undefined;
  let approvedIds: string | undefined;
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

  async function approve(route: Route) {
    const { roots, key } = scope(settings(), route.selectedRoot);
    const ids = await identities(roots);
    if (!ids || key !== scope(settings(), route.selectedRoot).key || closed || !await confirm(route) || closed) return false;
    // Legacy profiles can still be used for local pairing without a Tailscale
    // install. Guided routes must pass a fresh, read-only check after approval.
    if (roots[0]?.gemini && guidedIssuer(route.issuer)) {
      const check = await probe(route, false);
      if (!ready(check, route)) throw unavailable();
      // Never take ownership of another process (including the old manual command).
      if (check.foreground) throw new Error('GEMINI_EXTERNAL_FUNNEL');
    }
    if (closed || (await status()).state !== 'ready' || ids !== await identities(roots) ||
        closed || key !== scope(settings(), route.selectedRoot).key) return false;
    approvedScope = key;
    approvedIds = ids;
    return true;
  }

  // Only invoked after explicit local approval AND a successful bind by this
  // profile's scoped Gemini gateway. Neither Status, Check nor Save can get here.
  async function publish(route: Route): Promise<Ingress | undefined> {
    const { roots, key } = scope(settings(), route.selectedRoot);
    const ids = approvedIds;
    const valid = () => !closed && key === approvedScope && key === scope(settings(), route.selectedRoot).key;
    async function unchanged() {
      const saved = await readRoute(configPath);
      return typeof saved !== 'string' && current?.matches(saved) && ids && ids === await identities(roots) && valid();
    }
    if (!await unchanged()) throw unavailable();
    // Inherited local-only permissions and legacy port 443 are not consent
    // to change the device's public routing.
    if (!roots[0]?.gemini && isPathIssuer(route.issuer)) throw unavailable();
    if (!roots[0]?.gemini || !guidedIssuer(route.issuer)) return;
    const before = await probe(route, true);
    if (!ready(before, route) || !await unchanged()) throw unavailable();
    if (before.foreground) throw new Error('GEMINI_EXTERNAL_FUNNEL');
    const lease = before.state === 'available' ? await openFunnel(route, valid).catch(error => {
      if (error instanceof Error && error.message === 'GEMINI_PATH_UNCERTAIN') throw error;
      throw unavailable();
    }) : undefined;
    const alive = () => valid() && (!lease || lease.alive());
    const matches = (check: GeminiRouteCheck) =>
      check.state === 'mapped' && check.issuer === route.issuer && !!check.foreground === (!!lease && !isPathIssuer(route.issuer));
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
        if (!matches(check) || !await unchanged() || !alive()) throw unavailable();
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
      if (listening && check.state === 'mapped' && !owner?.matchesMapping(check))
        return { state: 'conflict', issuer: check.issuer };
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
      if (!valid() || !ready(await probe(route, false), route) || ids !== await identities(roots)) throw unavailable();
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
          approvedScope = approvedIds = undefined;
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

  return {
    status, checkRoute, saveRoute, disconnect,
    async begin() {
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
      await current?.close();
    }
  };
}

export async function loadGeminiSetup(
  profileDirectory: string, confirm: Confirm, start = startGeminiConnection,
  publish?: (route: Route) => Promise<Ingress | undefined>
) {
  const loaded = await readRoute(path.join(profileDirectory, 'gemini-route.json'));
  if (typeof loaded === 'string') return null;
  const route = loaded;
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
    matchesMapping: (check: GeminiRouteCheck) => active?.ingress?.matches(check) ?? true,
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
