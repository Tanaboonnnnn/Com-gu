import { createHash } from 'node:crypto';
import type { FunnelLease } from './gemini-funnel.js';
import type { Route } from './gemini-route.js';
import type { ServeConfigClient } from './gemini-serve-client.js';
import type { GeminiRouteReason } from '../shared/types.js';

type Dict = Record<string, unknown>;
type Serve = { TCP?: Dict; Web?: Dict; AllowFunnel?: Dict; Foreground?: Dict; Services?: Dict };
type State = 'available' | 'mapped' | 'conflict' | 'unavailable';
type Mapping = { state: State; reason?: GeminiRouteReason; genericRoot?: string };
const conflict = (reason: GeminiRouteReason): Mapping => ({ state: 'conflict', reason });
const unsupported = (): Mapping => ({ state: 'unavailable', reason: 'unsupported-config' });
const object = (value: unknown): value is Dict => !!value && typeof value === 'object' && !Array.isArray(value);
const exact = (rule: unknown, field: string, value: unknown) =>
  object(rule) && Object.keys(rule).length === 1 && rule[field] === value;
const unavailable = () => new Error('GEMINI_ROUTE_NOT_READY');
const uncertain = () => new Error('GEMINI_PATH_UNCERTAIN');

// Tailscale trims each matching mount before forwarding. OAuth discovery
// must work at the *origin* as well as inside the path-scoped MCP issuer.
export const GEMINI_SHARED_MOUNTS = Object.freeze([
  '/comgu',
  '/.well-known/oauth-protected-resource/comgu/mcp',
  '/.well-known/oauth-authorization-server/comgu'
] as const);

function mounts(local: number): Record<string, { Proxy: string }> {
  const base = 'http://127.0.0.1:' + local;
  const [app, resource, authorization] = GEMINI_SHARED_MOUNTS;
  return {
    [app]: { Proxy: base },
    [resource]: { Proxy: base + '/.well-known/oauth-protected-resource/mcp' },
    [authorization]: { Proxy: base + '/.well-known/oauth-authorization-server' }
  };
}

function shape(entry: unknown, background: boolean): entry is Serve {
  if (!object(entry)) return false;
  const fields = background ? ['TCP', 'Web', 'AllowFunnel', 'Foreground', 'Services'] : ['TCP', 'Web', 'AllowFunnel'];
  return Object.entries(entry).every(([key, value]) => fields.includes(key) && object(value)) &&
    (!object(entry.Services) || !Object.keys(entry.Services).length);
}

function cleanMount(key: string): string | undefined {
  // Reject ambiguous mount spellings rather than normalizing, guessing or
  // silently bypassing a sibling. The known loopback hub is handled below.
  if (!/^\/[a-zA-Z0-9._~-]+(?:\/[a-zA-Z0-9._~-]+)*\/?$/.test(key) ||
      key.split('/').some(part => part === '.' || part === '..')) return;
  return key.replace(/\/$/, '');
}

// Never enable Funnel on a private HTTPS port: visibility is per host/port,
// not per path. Foreground config can also shadow the entire background Web
// map. Permit a free 443 or the same node's already-public background map.
export function inspectPathMapping(raw: unknown, hostname: string, local: number): State {
  return classifyPathMapping(raw, hostname, local).state;
}

// Check and publish use one classification. A reason explains the first refusal;
// it is not a second admission rule and never carries hostnames or proxy targets.
export function classifyPathMapping(raw: unknown, hostname: string, local: number, inspectGenericRoot = false): Mapping {
  if (raw === null) return { state: 'available' };
  if (!shape(raw, true)) return unsupported();
  const host = hostname + ':443';
  const owned = mounts(local);
  const paths = Object.keys(owned);
  let matched = 0;
  let genericRoot: string | undefined;
  for (const entry of [raw, ...Object.values(raw.Foreground ?? {})]) {
    if (!shape(entry, entry === raw)) return unsupported();
    const { TCP = {}, Web = {}, AllowFunnel = {} } = entry;
    for (const [port, item] of Object.entries(TCP)) {
      if (!/^[1-9]\d{0,4}$/.test(port) || !object(item)) return unsupported();
      if (typeof item.TCPForward === 'string' && Number(item.TCPForward.split(':').pop()) === local)
        return conflict('local-port-reserved');
    }
    const addresses = [...Object.keys(Web), ...Object.keys(AllowFunnel)];
    if (addresses.some(key => !/^[^:]+:[1-9]\d{0,4}$/.test(key))) return unsupported();
    const https = addresses.filter(key => key.endsWith(':443'));
    if (Object.hasOwn(TCP, '443') || https.length) {
      if (entry !== raw) return conflict('foreground-443');
      if (https.some(key => key !== host)) return conflict('other-host-443');
      if (!exact(TCP['443'], 'HTTPS', true)) return conflict('incompatible-443');
      if (AllowFunnel[host] !== true) return conflict('private-443');
      if (!Object.hasOwn(Web, host)) return conflict('incompatible-443');
    }
    for (const [address, item] of Object.entries(Web)) {
      if (!object(item) || Object.keys(item).length !== 1 || !object(item.Handlers) ||
          !Object.keys(item.Handlers).length) return unsupported();
      for (const [key, handler] of Object.entries(item.Handlers)) {
        if (!object(handler)) return unsupported();
        if (address === host && Object.hasOwn(owned, key)) {
          if (!exact(handler, 'Proxy', owned[key]!.Proxy)) return conflict('namespace-conflict');
          matched++;
          continue;
        }
        const proxy = handler.Proxy;
        // Restrict cohosting to explicit loopback HTTP proxies. In particular
        // do not shadow a generic root app or share a reserved loopback port.
        if (typeof proxy !== 'string' || !exact(handler, 'Proxy', proxy) ||
            !/^http:\/\/(?:127\.0\.0\.1|localhost|\[::1\]):[1-9]\d{0,4}(?:\/[^?#\\]*)?$/.test(proxy))
          return unsupported();
        const port = Number(proxy.split('/')[2]?.split(':').pop());
        if (!port || port > 65535) return unsupported();
        if (port === local) return conflict('local-port-reserved');
        if (address !== host) continue;
        if (key === '/') {
          if (!/^_hub\/?$/.test(proxy.split('/').slice(3).join('/'))) {
            // An exact literal loopback / proxy is a candidate for explicit
            // same-origin trust, not permission to take over a catch-all.
            if (!inspectGenericRoot || !/^http:\/\/127\.0\.0\.1:[1-9]\d{0,4}\/?$/.test(proxy))
              return conflict('root-fallback');
            genericRoot = proxy;
          }
        } else {
          const clean = cleanMount(key);
          if (clean === undefined) return conflict('ambiguous-mount');
          if (paths.some(path => clean === path || clean.startsWith(path + '/') || path.startsWith(clean + '/')))
            return conflict('namespace-conflict');
        }
      }
    }
  }
  if (matched && matched !== paths.length) return conflict('partial-namespace');
  return { state: matched ? 'mapped' : 'available', ...(genericRoot ? { genericRoot } : {}) };
}

const proofBrand: unique symbol = Symbol('Gemini same-origin reservation');
export type GeminiReservationApproval = { readonly [proofBrand]: true };
type Proof = {
  route: string; root: string; state: string; etag: string; client: ServeConfigClient;
  current: () => Promise<boolean>;
};
const proofs = new WeakMap<GeminiReservationApproval, Proof>();
const routeIdentity = (route: Route) => JSON.stringify([route.issuer, route.port, route.selectedRoot]);

function digest(config: unknown): string {
  // LocalAPI may serialize the same map in a different order after a write.
  return createHash('sha256').update(JSON.stringify(config, (_key, value) => object(value)
    ? Object.fromEntries(Object.keys(value).sort().map(k => [k, value[k]]))
    : value)).digest('hex');
}

// The proof is local, single-use and issued only after the native owner
// explicitly attests public same-origin trust and the three unused subtrees.
export async function authorizeGeminiPathReservation(
  route: Route, current: () => Promise<boolean>, consent: () => Promise<boolean>, client: ServeConfigClient
): Promise<GeminiReservationApproval | undefined> {
  const url = new URL(route.issuer);
  if (url.protocol !== 'https:' || url.port || route.issuer !== url.origin + GEMINI_SHARED_MOUNTS[0] ||
      !await current()) throw unavailable();
  const snapshot = await client.read();
  const mapping = classifyPathMapping(snapshot.config, url.hostname, route.port, true);
  if (!snapshot.etag || mapping.state !== 'available' || !mapping.genericRoot || !await current()) throw unavailable();
  const proof: Proof = {
    client, route: routeIdentity(route), root: mapping.genericRoot,
    state: digest(snapshot.config), etag: snapshot.etag, current
  };
  if (!await consent()) return;
  if (!await current()) throw unavailable();
  const approval: GeminiReservationApproval = Object.freeze({ [proofBrand]: true as const });
  proofs.set(approval, proof);
  return approval;
}

// All three routes are one If-Match edit. A foreground CLI on a shared
// port would hide other apps; independent --bg calls can overwrite a change
// between our probe and the CLI's own read. Never fall back to either.
export async function openGeminiPath(
  route: Route, valid: () => boolean, client: ServeConfigClient, approval?: GeminiReservationApproval
): Promise<FunnelLease> {
  const url = new URL(route.issuer);
  if (url.protocol !== 'https:' || url.port || route.issuer !== url.origin + '/comgu' || !valid()) throw unavailable();
  const host = url.hostname + ':443';
  const proof = approval && proofs.get(approval);
  if (approval) {
    proofs.delete(approval);
    if (!proof || proof.client !== client || proof.route !== routeIdentity(route)) throw unavailable();
  }
  const before = await client.read();
  const mapping = classifyPathMapping(before.config, url.hostname, route.port, !!proof);
  if (!before.etag || mapping.state !== 'available') throw unavailable();
  if (proof && (mapping.genericRoot !== proof.root || before.etag !== proof.etag ||
      digest(before.config) !== proof.state)) throw unavailable();
  const next = structuredClone(before.config ?? {}) as Serve;
  const createdPort = !next.Web?.[host];
  if (createdPort) {
    (next.TCP ??= {})['443'] = { HTTPS: true };
    (next.Web ??= {})[host] = { Handlers: {} };
    (next.AllowFunnel ??= {})[host] = true;
  }
  const own = mounts(route.port);
  Object.assign((next.Web![host] as { Handlers: Dict }).Handlers, own);
  const published = proof && digest(next);
  if ((proof && !await proof.current()) || !valid()) throw unavailable();
  try {
    await client.write(next, before.etag);
  } catch {
    // Never claim another actor's successful compare-and-swap after a 412
    // or ambiguous timeout. If uncertain, surface it, do not retry or delete.
    const snapshot = await client.read().catch(() => undefined);
    if (!snapshot || classifyPathMapping(snapshot.config, url.hostname, route.port, !!proof).state !== 'available')
      throw uncertain();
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
  return {
    alive: () => !stopped, exited, close: () => closing ??= close(),
    ...(proof && { async verifyReservation() {
      if (stopped || !valid() || !await proof.current()) return false;
      const latest = await client.read().catch(() => undefined);
      return !!latest?.etag && digest(latest.config) === published &&
        !stopped && valid() && await proof.current();
    } })
  };
}
