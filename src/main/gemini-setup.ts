import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { z } from 'zod';
import { startGeminiConnection } from './gemini-connection.js';

const routeSchema = z.object({
  selectedRoot: z.string().max(32).regex(/^[a-z0-9][a-z0-9._-]*$/),
  issuer: z.string().max(200).regex(/^https:\/\/[a-z0-9-]+\.[a-z0-9-]+\.ts\.net(?::(?:8443|10000))?$/),
  port: z.number().int().min(1024).max(65535)
}).strict();
type Route = z.infer<typeof routeSchema>;
type Active = Awaited<ReturnType<typeof startGeminiConnection>>;
type Pairing = Awaited<ReturnType<Active['begin']>>;

// Only reads local provisioning. Does not create or modify a public route.
export async function loadGeminiSetup(
  profileDirectory: string,
  confirm: (route: Route) => Promise<boolean>,
  start = startGeminiConnection
) {
  let route: Route;
  try {
    const data = await readFile(path.join(profileDirectory, 'gemini-route.json'), 'utf8');
    if (data.length > 4096) return null;
    route = routeSchema.parse(JSON.parse(data));
  } catch {
    return null;
  }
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
