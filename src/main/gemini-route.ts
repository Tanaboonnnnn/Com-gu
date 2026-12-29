import { execFile } from 'node:child_process';
import { accessSync, constants, existsSync, statSync } from 'node:fs';
import path from 'node:path';
import { promisify } from 'node:util';
import { z } from 'zod';
import type { GeminiRouteCheck } from '../shared/types.js';
import { inheritedChildEnvironment } from './child-env-policy.js';
import { envValue, normalizeEnvironment, pathEntries } from './env.js';
import { classifyPathMapping } from './gemini-path.js';

// Bare :443 remains a legacy local-only profile. A path is not an arbitrary
// origin extension: only the canonical, issuer-scoped /comgu route is valid.
export function isPathIssuer(value: string) {
  const url = new URL(value);
  return url.protocol === 'https:' && !url.port && dns.test(url.hostname) && value === url.origin + '/comgu';
}
export const guidedIssuer = (value: string) => !!new URL(value).port || isPathIssuer(value);

const dns = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.ts\.net$/;
const issuer = z.string().max(200).refine(value => {
  try {
    const url = new URL(value);
    return isPathIssuer(value) || (url.protocol === 'https:' && url.origin === value && dns.test(url.hostname) &&
      ['', '8443', '10000'].includes(url.port));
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

// The two call sites use fixed argument lists. No shell, and don't pass
// provider credentials, Tailscale overrides or inspect output on.
function executableFile(candidate: string): boolean {
  try {
    if (!existsSync(candidate) || !statSync(candidate).isFile()) return false;
    accessSync(candidate, constants.X_OK);
    return true;
  } catch { return false; }
}

// Linux has no fixed Program Files equivalent. Prefer distribution paths and
// fall back to PATH, always requiring an executable regular file.
function locateTailscale(): string {
  for (const candidate of ['/usr/bin/tailscale', '/usr/sbin/tailscale', '/usr/local/bin/tailscale', '/snap/bin/tailscale', '/opt/tailscale/tailscale']) {
    if (executableFile(candidate)) return candidate;
  }
  for (const dir of pathEntries()) {
    if (!dir) continue;
    const candidate = path.join(dir.replace(/^"|"$/g, ''), 'tailscale');
    if (executableFile(candidate)) return candidate;
  }
  throw Object.assign(new Error('Unavailable'), { code: 'ENOENT' });
}

export function localExecutable(program: 'netstat' | 'tailscale') {
  const env = normalizeEnvironment(inheritedChildEnvironment());
  if (process.platform === 'linux') {
    if (program !== 'tailscale') throw new Error('Unsupported');
    const exe = locateTailscale();
    return { exe, options: { env, cwd: path.dirname(exe), windowsHide: true, shell: false as const } };
  }
  if (process.platform !== 'win32') throw new Error('Unsupported');
  const base = program === 'netstat' ? envValue(env, 'SystemRoot') :
    envValue(env, 'ProgramW6432') ?? envValue(env, 'ProgramFiles');
  if (!base || !/^[A-Za-z]:\\/.test(base)) throw new Error('Unavailable');
  const exe = program === 'netstat' ? path.join(base, 'System32', 'netstat.exe') :
    path.join(base, 'Tailscale', 'tailscale.exe');
  return { exe, options: { env, cwd: path.dirname(exe), windowsHide: true, shell: false as const } };
}

// Linux exposes listening sockets in /proc; emit the same fixed row shape the
// Windows netstat parser expects, with a zero peer only for LISTEN sockets.
async function linuxPorts(): Promise<string> {
  const { readFile } = await import('node:fs/promises');
  const rows: string[] = [];
  for (const file of ['/proc/net/tcp', '/proc/net/tcp6']) {
    let text: string;
    try { text = await readFile(file, 'utf8'); } catch { continue; }
    for (const line of text.split('\n').slice(1)) {
      const cols = line.trim().split(/\s+/);
      if (cols.length < 4) continue;
      const local = cols[1]?.split(':');
      const remote = cols[2]?.split(':');
      if (local?.length !== 2 || remote?.length !== 2) continue;
      const port = parseInt(local[1]!, 16);
      const peerPort = parseInt(remote[1]!, 16);
      if (!Number.isInteger(port) || !Number.isInteger(peerPort)) continue;
      const listening = cols[3] === '0A';
      const host = local[0]!.length === 8 ? '127.0.0.1' : '[::]';
      const peerHost = listening ? '0.0.0.0' : remote[0]!.length === 8 ? '127.0.0.1' : '[::]';
      rows.push('TCP ' + host + ':' + port + ' ' + peerHost + ':' + (listening ? 0 : peerPort) + (listening ? ' LISTEN' : ' ESTABLISHED'));
    }
  }
  return rows.join('\n');
}

// Fixed, read-only local commands. No external probes or route mutation.
const inspect: Inspect = async which => {
  if (process.platform === 'linux' && which === 'ports') return linuxPorts();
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

// The LocalAPI path edit has no interactive CLI eligibility flow. Require
// the node's own HTTPS + Funnel capabilities and the advertised allowlist.
function permits443(self: Dict): boolean {
  const caps = object(self.CapMap) ? Object.keys(self.CapMap)
    : Array.isArray(self.Capabilities) ? self.Capabilities.filter(c => typeof c === 'string') : [];
  return caps.includes('https') && caps.includes('funnel') && caps.some(key => {
    // This is a namespaced policy key in the local status document,
    // never a network destination. Parse the encoded port list exactly once.
    if (typeof key !== 'string' || !URL.canParse(key)) return false;
    const cap = new URL(key);
    if (cap.protocol !== 'https:' || cap.host !== 'tailscale.com' || cap.pathname !== '/cap/funnel-ports' ||
        key !== cap.origin + cap.pathname + cap.search || !cap.search.startsWith('?ports=') ||
        cap.searchParams.size !== 1) return false;
    const ports = cap.searchParams.get('ports');
    return !!ports && ports.split(',').some(part => {
      if (!/^[1-9]\d{0,4}(?:-[1-9]\d{0,4})?$/.test(part)) return false;
      const [first, last = first] = part.split('-').map(Number);
      return first! <= 443 && last! >= 443 && last! <= 65535;
    });
  });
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
  const address = route.issuer || 'https://' + name + '/comgu';
  const url = new URL(address);
  if (url.hostname !== name) return { state: 'wrong-host' };
  if (!guidedIssuer(address)) return { state: 'conflict' };
  try {
    const data: unknown = JSON.parse(await read('serve'));
    const pathCheck = isPathIssuer(address) ? classifyPathMapping(data, name, route.port, true) : undefined;
    // Do not let a stopped profile adopt a matching but unowned public map.
    if (pathCheck?.state === 'mapped' && pathCheck.genericRoot && !listening)
      return { state: 'conflict', issuer: address, reason: 'namespace-conflict' };
    const result = pathCheck?.state ?? mapping(data, url, route.port);
    const state = result === 'foreground' ? 'mapped' : result;
    if (pathCheck && (state === 'available' || state === 'mapped') && !permits443(self.Self))
      return { state: 'unavailable', reason: 'funnel-policy', issuer: address };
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
        return { state: 'port-busy', issuer: address };
    }
    return { state, issuer: address, ...(pathCheck?.reason ? { reason: pathCheck.reason } : {}),
      ...(pathCheck?.genericRoot ? { reservationRequired: true as const } : {}),
      ...(result === 'foreground' ? { foreground: true as const } : {}) };
  } catch { return { state: 'unavailable' }; }
}
