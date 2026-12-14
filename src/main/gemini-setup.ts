import { randomUUID } from 'node:crypto';
import { link, lstat, open, realpath, rename, stat, unlink } from 'node:fs/promises';
import path from 'node:path';
import { isContained } from './sandbox.js';
import { geminiRoots } from '../shared/gemini-roots.js';
import type { GeminiRouteCheck, GeminiSetupStatus, Root } from '../shared/types.js';
import { revokeStoredGeminiPairing, startGeminiConnection } from './gemini-connection.js';
import { inspectGeminiRoute, routeSchema, type Route } from './gemini-route.js';

type Active = Awaited<ReturnType<typeof startGeminiConnection>>;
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
  probe: Probe = inspectGeminiRoute
) {
  const configPath = path.join(profileDirectory, 'gemini-route.json');
  let current: Awaited<ReturnType<typeof loadGeminiSetup>> = null;
  let approvedScope: string | undefined;
  let closed = false;
  let busy = false;

  async function status(): Promise<GeminiSetupStatus> {
    const route = await readRoute(configPath);
    const listener = current?.hasListener() ? { listening: true } : {};
    if (typeof route === 'string') return { state: route, configPath, ...listener };
    if (current && !current.matches(route)) return { state: 'restart', configPath, ...listener };
    const { selectedRoot: root, issuer, port } = route;
    const info = { root, configPath, issuer, port, ...listener };
    const { key, roots } = scope(settings(), root);
    const valid = await identities(roots);
    const live = settings();
    if (!valid || key !== scope(live, root).key) return { ...info, state: 'workspace' };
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
    if (roots[0]?.gemini && new URL(route.issuer).port && !ready(await probe(route, false), route)) throw unavailable();
    if (closed || (await status()).state !== 'ready' || ids !== await identities(roots) ||
        closed || key !== scope(settings(), route.selectedRoot).key) return false;
    approvedScope = key;
    return true;
  }

  async function checkRoute(input: unknown): Promise<GeminiRouteCheck> {
    if (closed || busy) return { state: 'unavailable' };
    busy = true;
    try {
      const listening = !!current?.hasListener();
      if (listening) {
        const parsed = routeSchema.safeParse(input);
        if (!parsed.success || !current?.matches(parsed.data)) return { state: 'conflict' };
      }
      const check = await probe(input, listening);
      return closed ? { state: 'unavailable' } : check;
    } finally { busy = false; }
  }

  async function saveRoute(input: unknown) {
    const parsed = routeSchema.safeParse(input);
    if (!parsed.success || !new URL(parsed.data.issuer).port) throw new Error('GEMINI_ROUTE_INVALID');
    if (closed || busy || current) throw unavailable();
    busy = true;
    try {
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
          current = null;
          approvedScope = undefined;
          await running.close();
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
        current ??= await loadGeminiSetup(profileDirectory, approve, start);
        if (!current || (await status()).state !== 'ready' || closed) throw new Error('GEMINI_CANDIDATE_NOT_READY');
        return await current.begin();
      } finally {
        // A cancelled attempt must not pin an obsolete route. A running listener must never
        // silently move to a different issuer, port or workspace on a file edit.
        if (!current?.hasListener()) current = null;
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
  profileDirectory: string, confirm: Confirm, start = startGeminiConnection
) {
  const loaded = await readRoute(path.join(profileDirectory, 'gemini-route.json'));
  if (typeof loaded === 'string') return null;
  const route = loaded;
  let closed = false;
  let active: Active | undefined;
  let inFlight: Promise<Pairing> | undefined;
  let closing: Promise<void> | undefined;
  async function connect() {
    if (!await confirm(route) || closed) throw new Error('Gemini connection was not approved');
    const run = await start({ ...route, profileDirectory });
    if (closed) {
      await run.close();
      throw new Error('Gemini connection is closing');
    }
    active = run;
    return run;
  }
  async function prepare(allowReapproval: boolean): Promise<Pairing> {
    const run = active ?? await connect();
    try {
      const result = await run.begin();
      if (closed) throw new Error('Gemini connection is closing');
      return result;
    } catch (error) {
      if (!(error instanceof Error) || error.message !== 'GEMINI_CANDIDATE_NOT_READY') throw error;
      // An invalidated grant cannot become usable again. Retire this listener, preserving
      // persisted pairings. Only a new local confirmation may select a workspace again.
      active = undefined;
      await run.close();
      if (!allowReapproval || closed) throw error;
      return prepare(false);
    }
  }
  return {
    route,
    diagnostics: async () => active?.status?.(),
    async revoke() {
      if (closed || !active || inFlight) throw unavailable();
      await active.revoke();
    },
    matches: (next: Route) => route.selectedRoot === next.selectedRoot && route.issuer === next.issuer && route.port === next.port,
    hasListener: () => active !== undefined,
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
        await active?.close();
      })();
    }
  };
}
