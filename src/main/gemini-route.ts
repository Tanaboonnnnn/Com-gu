import { execFile } from 'node:child_process';
import path from 'node:path';
import { promisify } from 'node:util';
import { z } from 'zod';
import type { GeminiRouteCheck } from '../shared/types.js';
import { inheritedChildEnvironment } from './child-env-policy.js';
import { envValue, normalizeEnvironment } from './env.js';

// Keep reading the old port-443 form. Guided setup only proposes a *dedicated*
// origin: another application's 443 handler must not be claimed or modified.
const dns = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.ts\.net$/;
const issuer = z.string().max(200).refine(value => {
  try {
    const url = new URL(value);
    return url.protocol === 'https:' && url.origin === value && dns.test(url.hostname) &&
      ['', '8443', '10000'].includes(url.port);
  } catch { return false; }
});
export const routeSchema = z.object({
  selectedRoot: z.string().max(32).regex(/^[a-z0-9][a-z0-9._-]*$/),
  issuer,
  port: z.number().int().min(1024).max(65535)
}).strict();
export type Route = z.infer<typeof routeSchema>;
const checkSchema = routeSchema.extend({
  selectedRoot: routeSchema.shape.selectedRoot.or(z.literal('')),
  issuer: issuer.or(z.literal(''))
});

const run = promisify(execFile);
type Inspect = (which: 'self' | 'serve' | 'ports') => Promise<string>;

// The two call sites use fixed argument lists. No PATH search or shell, and
// don't pass provider credentials, Tailscale overrides or inspect output on.
export function localExecutable(program: 'netstat' | 'tailscale') {
  if (process.platform !== 'win32') throw new Error('Unsupported');
  const env = normalizeEnvironment(inheritedChildEnvironment());
  const base = program === 'netstat' ? envValue(env, 'SystemRoot') :
    envValue(env, 'ProgramW6432') ?? envValue(env, 'ProgramFiles');
  if (!base || !/^[A-Za-z]:\\/.test(base)) throw new Error('Unavailable');
  const exe = program === 'netstat' ? path.join(base, 'System32', 'netstat.exe') :
    path.join(base, 'Tailscale', 'tailscale.exe');
  return { exe, options: { env, cwd: path.dirname(exe), windowsHide: true, shell: false as const } };
}

// Fixed, read-only local commands. No external probes or route mutation.
const inspect: Inspect = async which => {
  const { exe, options } = localExecutable(which === 'ports' ? 'netstat' : 'tailscale');
  const args = which === 'ports' ? ['-an'] :
    which === 'self' ? ['status', '--json', '--peers=false'] : ['serve', 'status', '--json'];
  const { stdout } = await run(exe, args, {
    ...options, encoding: 'utf8', timeout: 4000, maxBuffer: 1024 * 1024
  });
  return stdout;
};

type Dict = Record<string, unknown>;
function object(value: unknown): value is Dict {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}
function only(item: unknown, field: string): unknown {
  return object(item) && Object.keys(item).length === 1 ? item[field] : undefined;
}

// ServeConfig has separate background and foreground maps. Neither a private
// Serve handler nor an additional handler under the same origin is a match.
function mapping(raw: unknown, url: URL, local: number): GeminiRouteCheck['state'] | 'foreground' {
  if (raw === null) return 'available'; // No ServeConfig yet.
  if (!object(raw) || Object.keys(raw).some(k => !['TCP', 'Web', 'AllowFunnel', 'Foreground', 'Services'].includes(k)))
    return 'unavailable';
  if (raw.Foreground !== undefined && !object(raw.Foreground)) return 'unavailable';
  // Do not try to infer the target of a service or a second proxy. Reusing a
  // loopback port there could also expose this listener on a different origin.
  if (raw.Services !== undefined && (!object(raw.Services) || Object.keys(raw.Services).length))
    return 'unavailable';
  const httpPort = url.port || '443';
  const target = url.hostname + ':' + httpPort;
  let found: 'mapped' | 'foreground' | undefined;
  for (const entry of [raw, ...Object.values(raw.Foreground ?? {})]) {
    if (!object(entry) || (entry !== raw && Object.keys(entry).some(k =>
      !['TCP', 'Web', 'AllowFunnel'].includes(k)))) return 'unavailable';
    const { TCP = {}, Web = {}, AllowFunnel = {} } = entry;
    if (![TCP, Web, AllowFunnel].every(object)) return 'unavailable';
    const tcp = TCP as Dict, web = Web as Dict, allow = AllowFunnel as Dict;
    for (const [key, rule] of Object.entries(tcp)) {
      if (!object(rule) || !/^\d+$/.test(key)) return 'unavailable';
      if (typeof rule.TCPForward === 'string' && rule.TCPForward.endsWith(':' + local)) return 'conflict';
    }
    for (const [host, value] of Object.entries(web)) {
      if (!object(value) || !object(value.Handlers)) return 'unavailable';
      if (host === target) continue; // exact shape checked below
      for (const handler of Object.values(value.Handlers)) {
        if (!object(handler)) return 'unavailable';
        if (typeof handler.Proxy === 'string' &&
            new RegExp('(?:^|:)' + local + '(?:[/?#]|$)').test(handler.Proxy)) return 'conflict';
      }
    }
    const origins = [...Object.keys(web), ...Object.keys(allow)].filter(h => h.endsWith(':' + httpPort));
    if (!Object.hasOwn(tcp, httpPort) && !origins.length) continue;
    const proxy = only(only(only(web[target], 'Handlers'), '/'), 'Proxy');
    const expected = 'http://127.0.0.1:' + local;
    if (found || origins.some(h => h !== target) || only(tcp[httpPort], 'HTTPS') !== true ||
        allow[target] !== true || (proxy !== expected && proxy !== expected + '/')) return 'conflict';
    found = entry === raw ? 'mapped' : 'foreground';
  }
  return found ?? 'available';
}

export async function inspectGeminiRoute(
  input: unknown, listening = false, read: Inspect = inspect
): Promise<GeminiRouteCheck> {
  const parsed = checkSchema.safeParse(input);
  if (!parsed.success) return { state: 'invalid' };
  const route = parsed.data;
  let self: unknown;
  try { self = JSON.parse(await read('self')); }
  catch (error) {
    return { state: (error as NodeJS.ErrnoException)?.code === 'ENOENT' ? 'not-installed' : 'unavailable' };
  }
  if (!object(self) || self.BackendState !== 'Running' || !object(self.Self) ||
      typeof self.Self.DNSName !== 'string' || self.Self.Online === false) return { state: 'not-running' };
  const name = self.Self.DNSName.toLowerCase().replace(/\.$/, '');
  if (!dns.test(name)) return { state: 'unavailable' };
  const url = new URL(route.issuer || 'https://' + name + ':8443');
  if (url.hostname !== name) return { state: 'wrong-host' };
  if (!url.port) return { state: 'conflict' };
  try {
    const result = mapping(JSON.parse(await read('serve')), url, route.port);
    const state = result === 'foreground' ? 'mapped' : result;
    if (!listening && (state === 'available' || state === 'mapped')) {
      // On Windows a listening TCP row has a wildcard peer with port zero.
      // Connections (including TIME_WAIT after a restart) have a real peer;
      // they do not prove a listener. No locale-dependent state strings.
      // This is advisory: the final loopback bind still owns exclusivity.
      const rows = (await read('ports')).split(/\r?\n/).map(row => row.trim().split(/\s+/))
        .filter(([proto]) => proto === 'TCP');
      if (!rows.length || rows.some(([, local, peer]) => !local || !peer || !/:\d+$/.test(local) || !/:\d+$/.test(peer)))
        return { state: 'unavailable' };
      if (rows.some(([, local, peer]) => local?.endsWith(':' + route.port) && peer?.endsWith(':0')))
        return { state: 'port-busy', issuer: url.origin };
    }
    return { state, issuer: url.origin, ...(result === 'foreground' ? { foreground: true as const } : {}) };
  } catch { return { state: 'unavailable' }; }
}
