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
  let inFlight: Promise<Active> | undefined;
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
  return {
    async begin() {
      if (closed) throw new Error('Gemini connection is closing');
      if (active) return active.begin();
      if (inFlight) throw new Error('Gemini connection approval is already in progress');
      inFlight = connect();
      try { return await (await inFlight).begin(); }
      finally { inFlight = undefined; }
    },
    async close() {
      closed = true;
      await inFlight?.catch(() => undefined);
      await active?.close();
    }
  };
}
