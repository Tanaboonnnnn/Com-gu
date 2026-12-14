import { open, stat } from 'node:fs/promises';
import path from 'node:path';
import { z } from 'zod';
import type { GeminiSetupStatus, Root } from '../shared/types.js';
import { startGeminiConnection } from './gemini-connection.js';

const routeSchema = z.object({
  selectedRoot: z.string().max(32).regex(/^[a-z0-9][a-z0-9._-]*$/),
  issuer: z.string().max(200).regex(/^https:\/\/[a-z0-9-]+\.[a-z0-9-]+\.ts\.net(?::(?:8443|10000))?$/),
  port: z.number().int().min(1024).max(65535)
}).strict();
type Route = z.infer<typeof routeSchema>;
type Active = Awaited<ReturnType<typeof startGeminiConnection>>;
type Pairing = Awaited<ReturnType<Active['begin']>>;

type Settings = { roots: Root[]; capabilities: { read: boolean; search: boolean } };
type Confirm = (route: Route) => Promise<boolean>;

async function readRoute(file: string): Promise<Route | 'invalid' | 'missing' | 'unreadable'> {
  try {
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

function enabledPath(settings: Settings, name: string): string | undefined {
  const matches = settings.roots.filter(root => root.name === name);
  const root = matches[0];
  if (matches.length === 1 && root && root.enabled !== false && path.isAbsolute(root.path)) return root.path;
}

// A status check may read only the current profile and the approved directory metadata.
// It never binds a listener, changes permissions, requests consent or creates a public route.
export function createGeminiSetup(
  profileDirectory: string, confirm: Confirm, settings: () => Settings, start = startGeminiConnection
) {
  const configPath = path.join(profileDirectory, 'gemini-route.json');
  let current: Awaited<ReturnType<typeof loadGeminiSetup>> = null;
  let closed = false;
  let busy = false;

  async function status(): Promise<GeminiSetupStatus> {
    const route = await readRoute(configPath);
    if (typeof route === 'string') return { state: route, configPath };
    if (current && !current.matches(route)) return { state: 'restart', configPath };
    const root = route.selectedRoot;
    const folder = enabledPath(settings(), root);
    // Match workspace-grant.mjs directoryIdentity: the gateway cannot pin a zero inode.
    // This is only a preflight; the grant performs its own canonical identity check.
    const valid = folder && await stat(folder, { bigint: true })
      .then(info => info.isDirectory() && info.ino !== 0n, () => false);
    const live = settings();
    if (!valid || enabledPath(live, root) !== folder) return { state: 'workspace', configPath, root };
    const { read, search } = live.capabilities;
    return { state: read || search ? 'ready' : 'permissions', configPath, root };
  }

  async function approve(route: Route) {
    const folder = enabledPath(settings(), route.selectedRoot);
    if (!folder || !await confirm(route)) return false;
    // The route, root or permission may have changed while the native prompt was open.
    return !closed && (await status()).state === 'ready' && enabledPath(settings(), route.selectedRoot) === folder;
  }

  return {
    status,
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
