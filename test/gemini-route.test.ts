import { expect, it, vi } from 'vitest';
import { inspectGeminiRoute } from '../src/main/gemini-route.js';

const name = 'machine.tailnet.ts.net';
const address = name + ':8443';
const issuer = 'https://' + address;
const route = { selectedRoot: 'work', issuer, port: 43827 };
const self = { BackendState: 'Running', Self: { DNSName: name + '.', CapMap: {
      https: null, funnel: null, 'https://tailscale.com/cap/funnel-ports?ports=443,8443,10000': null } } };
const proxy = { Proxy: 'http://127.0.0.1:43827' };
const mapped = {
  TCP: { '8443': { HTTPS: true } },
  Web: { [address]: { Handlers: { '/': proxy } } },
  AllowFunnel: { [address]: true }
};
const listing = 'TCP    127.0.0.1:3334    127.0.0.1:43827    ESTABLISHED\r\n';
function cli(serve: unknown, identity: unknown = self, ports = listing) {
  return vi.fn(async (key: string) => {
    if (key === 'self') return JSON.stringify(identity);
    if (key === 'serve') return JSON.stringify(serve);
    if (key === 'ports') return ports;
    throw new Error('Unexpected action');
  });
}

it('derives the standard path issuer from the local node, without returning peer details or altering Serve', async () => {
  const read = cli(null, { ...self, Peer: { demo: 'private test data' } });
  expect(await inspectGeminiRoute({ ...route, selectedRoot: '', issuer: '' }, false, read))
    .toEqual({ state: 'available', issuer: 'https://' + name + '/comgu' });
  expect(read.mock.calls).toEqual([['self'], ['serve'], ['ports']]);
  expect(await inspectGeminiRoute({ ...route, issuer: 'https://' + name + ':10000' }, false,
    cli({ TCP: { '443': { HTTPS: true } } }))).toMatchObject({ state: 'available' });
});

it('recognizes an exact dedicated public configuration, not proof of external reachability', async () => {
  for (const config of [mapped, { Foreground: { fixture: mapped } }]) {
    const read = cli(config);
    expect(await inspectGeminiRoute(route, true, read)).toEqual({
      state: 'mapped', issuer, ...('Foreground' in config ? { foreground: true } : {})
    });
    expect(read.mock.calls).toEqual([['self'], ['serve']]);
  }
});

it('keeps private, ambiguous, different, unsupported and occupied mappings out of the reuse path', async () => {
  for (const config of [
    { ...mapped, AllowFunnel: {} },
    { TCP: { '443': { TCPForward: '127.0.0.1:43827' } } },
    { Web: { [name + ':443']: { Handlers: { '/other': proxy } } } },
    { Services: { 'svc:other': { TCP: {} } } },
    { ...mapped, TCP: { '8443': { TCPForward: '127.0.0.1:43827' } } },
    { ...mapped, Web: { [address]: { Handlers: { '/': proxy, '/extra': proxy } } } },
    { ...mapped, Web: { [address]: { Handlers: { '/': { Proxy: 'http://127.0.0.1:9999' } } } } },
    { ...mapped, Foreground: { conflict: mapped } },
    { ...mapped, Foreground: { conflict: { TCP: { '8443': {} } } } },
    { Web: { [address]: {} } }, { AllowFunnel: { [address]: true } }, { TCP: [] },
    { unexpected: {} }, { Foreground: null }, { Foreground: { foreign: { Foreground: { a: mapped } } } }
  ]) expect(['conflict', 'unavailable']).toContain((await inspectGeminiRoute(route, false, cli(config))).state);
  expect(await inspectGeminiRoute({ ...route, issuer: 'https://' + name }, false, cli({}))).toEqual({ state: 'conflict' });
  expect(await inspectGeminiRoute(route, false, cli(mapped, self, '  TCP  [::]:43827    [::]:0   LISTENING')))
    .toEqual({ state: 'port-busy', issuer });
});

it('fails closed for invalid inputs, wrong machine, missing CLI, unready node or untrusted diagnostics', async () => {
  expect(await inspectGeminiRoute(route, false, cli({}, self, 'bad port output'))).toEqual({ state: 'unavailable' });
  const read = cli({});
  for (const input of [null, { ...route, port: 0 }, { ...route, selectedRoot: '../other' },
    { ...route, issuer: issuer + '/auth' }, { ...route, endpoint: 'unused' },
    { ...route, issuer: 'https://-invalid.tailnet.ts.net:8443' }]) {
    expect(await inspectGeminiRoute(input, false, read)).toEqual({ state: 'invalid' });
  }
  expect(read).not.toHaveBeenCalled();
  expect(await inspectGeminiRoute(route, false, cli({}, { BackendState: 'Stopped' }))).toEqual({ state: 'not-running' });
  expect(await inspectGeminiRoute(route, false, cli({}, { ...self, Self: { DNSName: 'other.tailnet.ts.net' } })))
    .toEqual({ state: 'wrong-host' });
  expect(await inspectGeminiRoute(route, false, async () => { throw Object.assign(new Error('opaque'), { code: 'ENOENT' }); }))
    .toEqual({ state: 'not-installed' });
  expect(await inspectGeminiRoute(route, false, async () => 'private malformed output')).toEqual({ state: 'unavailable' });
  expect(await inspectGeminiRoute(route, false, async key => {
    if (key === 'self') return JSON.stringify(self);
    throw new Error('private CLI error');
  })).toEqual({ state: 'unavailable' });
});

it('allows immediate reuse after a connection closes, but never a listening socket in any locale', async () => {
  const stale = [
    'TCP    127.0.0.1:43827     127.0.0.1:45678    TIME_WAIT',
    'TCP    [::1]:43827         [::1]:45678        TIME_WAIT',
    'TCP    127.0.0.1:45555     127.0.0.1:43827    ESTABLISHED'
  ].join('\r\n');
  expect(await inspectGeminiRoute(route, false, cli(mapped, self, stale))).toEqual({ state: 'mapped', issuer });
  for (const endpoints of ['127.0.0.1:43827    0.0.0.0:0', '0.0.0.0:43827    0.0.0.0:0',
    '[::]:43827    [::]:0', '[::1]:43827    [::]:0']) {
    const rows = stale + '\r\n  TCP  ' + endpoints + '    รอการเชื่อมต่อ';
    expect(await inspectGeminiRoute(route, false, cli(mapped, self, rows))).toEqual({ state: 'port-busy', issuer });
  }
  expect(await inspectGeminiRoute(route, false, cli(mapped, self, 'TCP  127.0.0.1:43827')))
    .toEqual({ state: 'unavailable' });
});
