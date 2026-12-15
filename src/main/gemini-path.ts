import type { FunnelLease } from './gemini-funnel.js';
import type { Route } from './gemini-route.js';
import type { ServeConfigClient } from './gemini-serve-client.js';

type Dict = Record<string, unknown>;
type Serve = { TCP?: Dict; Web?: Dict; AllowFunnel?: Dict; Foreground?: Dict; Services?: Dict };
type State = 'available' | 'mapped' | 'conflict' | 'unavailable';
const object = (value: unknown): value is Dict => !!value && typeof value === 'object' && !Array.isArray(value);
const exact = (rule: unknown, field: string, value: unknown) =>
  object(rule) && Object.keys(rule).length === 1 && rule[field] === value;
const unavailable = () => new Error('GEMINI_ROUTE_NOT_READY');
const uncertain = () => new Error('GEMINI_PATH_UNCERTAIN');

// Tailscale trims each matching mount before forwarding. OAuth discovery
// must work at the *origin* as well as inside the path-scoped MCP issuer.
function mounts(local: number): Record<string, { Proxy: string }> {
  const base = 'http://127.0.0.1:' + local;
  return {
    '/comgu': { Proxy: base },
    '/.well-known/oauth-protected-resource/comgu/mcp': { Proxy: base + '/.well-known/oauth-protected-resource/mcp' },
    '/.well-known/oauth-authorization-server/comgu': { Proxy: base + '/.well-known/oauth-authorization-server' }
  };
}

function shape(entry: unknown, background: boolean): entry is Serve {
  if (!object(entry)) return false;
  const fields = background ? ['TCP', 'Web', 'AllowFunnel', 'Foreground', 'Services'] : ['TCP', 'Web', 'AllowFunnel'];
  return Object.entries(entry).every(([key, value]) => fields.includes(key) && object(value)) &&
    (!object(entry.Services) || !Object.keys(entry.Services).length);
}

function overlaps(key: string, paths: string[]): boolean {
  // Reject ambiguous mount spellings rather than normalizing, guessing or
  // silently bypassing a sibling. The known loopback hub is handled below.
  if (!/^\/[a-zA-Z0-9._~-]+(?:\/[a-zA-Z0-9._~-]+)*\/?$/.test(key) ||
      key.split('/').some(part => part === '.' || part === '..')) return true;
  const clean = key.replace(/\/$/, '');
  return paths.some(path => clean === path || clean.startsWith(path + '/') || path.startsWith(clean + '/'));
}

// Never enable Funnel on a private HTTPS port: visibility is per host/port,
// not per path. Foreground config can also shadow the entire background Web
// map. Permit a free 443 or the same node's already-public background map.
export function inspectPathMapping(raw: unknown, hostname: string, local: number): State {
  if (raw === null) return 'available';
  if (!shape(raw, true)) return 'unavailable';
  const host = hostname + ':443';
  const owned = mounts(local);
  const paths = Object.keys(owned);
  let matched = 0;
  for (const entry of [raw, ...Object.values(raw.Foreground ?? {})]) {
    if (!shape(entry, entry === raw)) return 'unavailable';
    const { TCP = {}, Web = {}, AllowFunnel = {} } = entry;
    for (const [port, item] of Object.entries(TCP)) {
      if (!/^[1-9]\d{0,4}$/.test(port) || !object(item)) return 'unavailable';
      if (typeof item.TCPForward === 'string' && Number(item.TCPForward.split(':').pop()) === local)
        return 'conflict';
    }
    const addresses = [...Object.keys(Web), ...Object.keys(AllowFunnel)];
    if (addresses.some(key => !/^[^:]+:[1-9]\d{0,4}$/.test(key))) return 'unavailable';
    const https = addresses.filter(key => key.endsWith(':443'));
    if (Object.hasOwn(TCP, '443') || https.length) {
      if (entry !== raw || https.some(key => key !== host) || !exact(TCP['443'], 'HTTPS', true) ||
          AllowFunnel[host] !== true || !Object.hasOwn(Web, host)) return 'conflict';
    }
    for (const [address, item] of Object.entries(Web)) {
      if (!object(item) || Object.keys(item).length !== 1 || !object(item.Handlers) ||
          !Object.keys(item.Handlers).length) return 'unavailable';
      for (const [key, handler] of Object.entries(item.Handlers)) {
        if (!object(handler)) return 'unavailable';
        if (address === host && Object.hasOwn(owned, key)) {
          if (!exact(handler, 'Proxy', owned[key]!.Proxy)) return 'conflict';
          matched++;
          continue;
        }
        const proxy = handler.Proxy;
        // Restrict cohosting to explicit loopback HTTP proxies. In particular
        // do not shadow a generic root app or share a reserved loopback port.
        if (typeof proxy !== 'string' || !exact(handler, 'Proxy', proxy) ||
            !/^http:\/\/(?:127\.0\.0\.1|localhost|\[::1\]):[1-9]\d{0,4}(?:\/[^?#\\]*)?$/.test(proxy))
          return 'unavailable';
        const port = Number(proxy.split('/')[2]?.split(':').pop());
        if (!port || port > 65535) return 'unavailable';
        if (port === local) return 'conflict';
        if (address === host && (key === '/' ? !/^_hub\/?$/.test(proxy.split('/').slice(3).join('/')) : overlaps(key, paths)))
          return 'conflict';
      }
    }
  }
  return matched === paths.length ? 'mapped' : matched ? 'conflict' : 'available';
}

// All three routes are one If-Match edit. A foreground CLI on a shared
// port would hide other apps; independent --bg calls can overwrite a change
// between our probe and the CLI's own read. Never fall back to either.
export async function openGeminiPath(
  route: Route, valid: () => boolean, client: ServeConfigClient
): Promise<FunnelLease> {
  const url = new URL(route.issuer);
  if (url.protocol !== 'https:' || url.port || route.issuer !== url.origin + '/comgu' || !valid()) throw unavailable();
  const host = url.hostname + ':443';
  const before = await client.read();
  if (!before.etag || inspectPathMapping(before.config, url.hostname, route.port) !== 'available') throw unavailable();
  const next = structuredClone(before.config ?? {}) as Serve;
  const createdPort = !next.Web?.[host];
  if (createdPort) {
    (next.TCP ??= {})['443'] = { HTTPS: true };
    (next.Web ??= {})[host] = { Handlers: {} };
    (next.AllowFunnel ??= {})[host] = true;
  }
  const own = mounts(route.port);
  Object.assign((next.Web![host] as { Handlers: Dict }).Handlers, own);
  if (!valid()) throw unavailable();
  try {
    await client.write(next, before.etag);
  } catch {
    // Never claim another actor's successful compare-and-swap after a 412
    // or ambiguous timeout. If uncertain, surface it, do not retry or delete.
    const snapshot = await client.read().catch(() => undefined);
    if (!snapshot || inspectPathMapping(snapshot.config, url.hostname, route.port) !== 'available') throw uncertain();
    throw unavailable();
  }
  let stopped = false;
  let signal!: () => void;
  const exited = new Promise<void>(resolve => { signal = resolve; });
  let closing: Promise<void> | undefined;
  async function close() {
    stopped = true;
    try {
      // Read again to retain any siblings added while this session was live.
      // Never clean up by port, reset, or undo a changed/reassigned mapping.
      const latest = await client.read();
      if (latest.config === null) return;
      if (!latest.etag || !object(latest.config)) throw uncertain();
      const rest = structuredClone(latest.config) as Serve;
      if (!rest.Web || !Object.hasOwn(rest.Web, host)) return;
      const site = rest.Web[host];
      if (!object(site) || !object(site.Handlers)) throw uncertain();
      const handlers = site.Handlers;
      // Removal has a narrower test than admission: the user may have added
      // unrelated handlers, disabled public access, or replaced one of ours.
      let removed = 0;
      for (const [key, target] of Object.entries(own)) {
        if (!exact(handlers[key], 'Proxy', target.Proxy)) continue;
        delete handlers[key];
        removed++;
      }
      if (!removed) return;
      if (!Object.keys(handlers).length && createdPort && Object.keys(site).length === 1 &&
          exact(rest.TCP?.['443'], 'HTTPS', true) && rest.AllowFunnel?.[host] === true &&
          ![...Object.keys(rest.Web), ...Object.keys(rest.AllowFunnel)].some(k => k !== host && k.endsWith(':443'))) {
        delete rest.Web[host];
        delete rest.TCP!['443'];
        delete rest.AllowFunnel[host];
        for (const key of ['Web', 'TCP', 'AllowFunnel'] as const)
          if (!Object.keys(rest[key]!).length) delete rest[key];
      }
      await client.write(rest, latest.etag);
    } catch { throw uncertain(); }
    finally { signal(); }
  }
  return { alive: () => !stopped, exited, close: () => closing ??= close() };
}
