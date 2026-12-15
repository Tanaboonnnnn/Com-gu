/**
 * Non-elevated and official stock Windows Tailscale service; fake, loopback
 * control plane. Tests production route code over the real protected pipe.
 * No Gemini request, consent bypass, TLS proof, stock ComGu UI launch or release.
 */
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { appendFileSync } from 'node:fs';
import { join } from 'node:path';
import { request } from 'node:http';
import { fileURLToPath } from 'node:url';
import { test } from 'vitest';
import { inspectGeminiRoute } from '../src/main/gemini-route.js';
import { authorizeGeminiPathReservation, openGeminiPath } from '../src/main/gemini-path.js';
import { serveConfig } from '../src/main/gemini-serve-client.js';

const gates = ['standard-sid', 'empty-get', 'seed-post', 'decline-unchanged',
  'private-unchanged', 'invalidated-proof', 'exact-three-mounts', 'stale-412', 'sibling-cleanup'] as const;
const phase = (description: typeof gates[number]) => {
  const file = join(process.env.TEMP ?? '', 'native-phases.txt');
  assert.equal(process.env.COMGU_QA_PHASE_FILE, file);
  appendFileSync(file, description + '\n', { encoding: 'ascii' });
};
const deny = () => new Error('Requires the one approved ephemeral Windows test job');
const source = process.env.COMGU_STAGE_413_SOURCE_SHA ?? '';
const branch = 'refs/heads/candidate/gemini-activity-v4.1.3-qa';
const controlled = process.env.COMGU_QA_NATIVE === '1';
if (controlled && (process.env.GITHUB_ACTIONS !== 'true' ||
    process.env.RUNNER_ENVIRONMENT !== 'github-hosted' ||
    process.env.GITHUB_REPOSITORY !== 'Tanaboonnnnn/Com-gu' ||
    process.env.GITHUB_REF !== branch || process.env.GITHUB_EVENT_NAME !== 'push' ||
    process.env.GITHUB_RUN_ATTEMPT !== '1' ||
    process.platform !== 'win32' || !['x64', 'arm64'].includes(process.arch) ||
    process.arch.toUpperCase() !== process.env.RUNNER_ARCH || !/^[a-f0-9]{40}$/.test(source))) throw deny();

const host = 'comgu-native-fixture.comgu-fixture-invalid.ts.net';
const issuer = 'https://' + host + '/comgu';
const hostPort = `${host}:443` as const;
const localPort = 43828;
const route = { issuer, port: localPort, selectedRoot: 'fixture' };
const fakeForward = (port: number, suffix = '') => ({ Proxy: 'http://127.0.0.1:' + port + suffix });
const methods = {
  '/comgu': fakeForward(localPort),
  '/.well-known/oauth-protected-resource/comgu/mcp': fakeForward(localPort, '/.well-known/oauth-protected-resource/mcp'),
  '/.well-known/oauth-authorization-server/comgu': fakeForward(localPort, '/.well-known/oauth-authorization-server'),
};
const baseline = (root: string, allowFunnel = true) => ({
  TCP: { '443': { HTTPS: true } },
  Web: {
    [hostPort]: {
      Handlers: {
        '/': fakeForward(44201, root),
        '/creative-mcp': fakeForward(44202),
        '/tesseract-gemini': fakeForward(44203),
        '/.well-known/oauth-protected-resource/tesseract-gemini/mcp': fakeForward(44203, '/.well-known/oauth-protected-resource/mcp'),
        '/.well-known/oauth-authorization-server/tesseract-gemini': fakeForward(44203, '/.well-known/oauth-authorization-server'),
      },
    },
  },
  ...(allowFunnel ? { AllowFunnel: { [hostPort]: true } } : {}),
});

// Tries only the reviewed fixed protected pipe, only with the exact supplied
// prior ETag and inert fixture config. Never falls back to an absolute write.
async function daemonRejectsStale(conf: unknown, etag: string) {
  const body = JSON.stringify(conf);
  return new Promise<number>((resolve, reject) => {
    const req = request({
      socketPath: String.raw`\\.\pipe\ProtectedPrefix\Administrators\Tailscale\tailscaled`,
      agent: false, path: '/localapi/v0/serve-config', method: 'POST',
      headers: {
        Host: 'local-tailscaled.sock', 'If-Match': etag, 'Content-Type': 'application/json',
        'Content-Length': Buffer.byteLength(body),
      },
    }, res => {
      res.resume();
      res.once('error', reject);
      res.once('end', () => res.complete ? resolve(res.statusCode ?? 0) : reject(deny()));
    });
    const timer = setTimeout(() => req.destroy(deny()), 3000);
    req.once('close', () => clearTimeout(timer));
    req.once('error', reject);
    req.end(body);
  });
}
const current = async () => (await serveConfig.read()).config;
const verifyHost = () => {
  const powershell = process.env.SystemRoot + '\\System32\\WindowsPowerShell\\v1.0\\powershell.exe';
  const authority = execFileSync(powershell, ['-NoLogo', '-NoProfile', '-NonInteractive', '-Command',
    '$u=[Security.Principal.WindowsIdentity]::GetCurrent();' +
    '$p=[Security.Principal.WindowsPrincipal]::new($u);' +
    'if($u.User.Value -ne $env:COMGU_QA_SID -or $u.IsSystem -or $p.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)){exit 1};Write-Output "standard-user"'],
    { encoding: 'utf8', timeout: 5000, windowsHide: true, maxBuffer: 4096 }).trim();
  assert.equal(authority, 'standard-user');
  const repo = fileURLToPath(new URL('..', import.meta.url));
  const head = execFileSync('git', ['-c', 'safe.directory=' + repo.replaceAll('\\', '/'), 'rev-parse', 'HEAD'], {
    cwd: repo, encoding: 'utf8', timeout: 5000,
    windowsHide: true, maxBuffer: 4096,
  });
  assert.equal(head.trim(), source);
  const tailscale = (process.env.ProgramW6432 || process.env.ProgramFiles) + '\\Tailscale\\tailscale.exe';
  const self = JSON.parse(execFileSync(tailscale, ['status', '--json', '--peers=false'],
    { encoding: 'utf8', timeout: 5000, windowsHide: true, maxBuffer: 1024 * 1024 }));
  assert.equal(self.BackendState, 'Running');
  assert.equal(self.Self.DNSName, host + '.');
  assert.notEqual(self.Self.Online, false);
};
test.skipIf(!controlled)('signed Windows LocalAPI works as the active ordinary Windows user; root and sibling leases are never overwritten', async () => {
  verifyHost();
  phase('standard-sid');
  const initial = await serveConfig.read();
  assert.equal(initial.config, null); // no existing routes touched
  phase('empty-get');
  let lease: Awaited<ReturnType<typeof openGeminiPath>> | undefined;
  // The test explicitly authorizes only an isolated loopback fixture and an
  // inert config on this daemon. This does NOT exercise native app consent.
  const approvedFixture = () => controlled && process.env.COMGU_QA_SYNTHETIC_ONLY === '1';
  assert.ok(approvedFixture());
  const installFixture = async (mapping: ReturnType<typeof baseline>) => {
    await serveConfig.write(mapping, (await serveConfig.read()).etag);
    assert.deepEqual(await current(), mapping);
  };
  try {
    const old = baseline('');
    await installFixture(old);
    phase('seed-post');
    const before = await serveConfig.read();
    const blank = await inspectGeminiRoute({ ...route, issuer: '' });
    assert.deepEqual(blank, { state: 'available', issuer, reservationRequired: true });
    assert.deepEqual(await serveConfig.read(), before);
    await assert.rejects(openGeminiPath(route, approvedFixture, serveConfig), { message: 'GEMINI_ROUTE_NOT_READY' });
    const currentScope = async () => approvedFixture();
    const declined = await authorizeGeminiPathReservation(route, currentScope, async () => false, serveConfig);
    assert.equal(declined, undefined);
    assert.deepEqual(await serveConfig.read(), before);
    phase('decline-unchanged');

    const privateSite = baseline('', false);
    await installFixture(privateSite);
    assert.deepEqual(await inspectGeminiRoute(route), { state: 'conflict', issuer, reason: 'private-443' });
    await assert.rejects(openGeminiPath(route, approvedFixture, serveConfig), { message: 'GEMINI_ROUTE_NOT_READY' });
    assert.deepEqual(await current(), privateSite);
    phase('private-unchanged');

    await installFixture(old);
    const staleProof = await authorizeGeminiPathReservation(route, currentScope, async () => true, serveConfig);
    assert.ok(staleProof);
    const movedRoot = baseline('');
    movedRoot.Web[hostPort].Handlers['/'] = fakeForward(44205);
    await installFixture(movedRoot);
    await assert.rejects(openGeminiPath(route, approvedFixture, serveConfig, staleProof), { message: 'GEMINI_ROUTE_NOT_READY' });
    assert.deepEqual(await current(), movedRoot);
    await installFixture(old);
    await assert.rejects(openGeminiPath(route, approvedFixture, serveConfig, staleProof), { message: 'GEMINI_ROUTE_NOT_READY' });
    assert.deepEqual(await current(), old);
    phase('invalidated-proof');

    const ready = baseline('');
    const oldRead = await serveConfig.read();
    const approved = await authorizeGeminiPathReservation(route, currentScope, async () => true, serveConfig);
    assert.ok(approved);
    lease = await openGeminiPath(route, approvedFixture, serveConfig, approved);
    const result = structuredClone(ready);
    Object.assign(result.Web[hostPort].Handlers, methods);
    assert.deepEqual(await current(), result);
    assert.deepEqual(await inspectGeminiRoute(route, true), { state: 'mapped', issuer, reservationRequired: true });
    assert.equal((await inspectGeminiRoute(route, false)).reason, 'namespace-conflict'); // no adoption
    phase('exact-three-mounts');
    assert.equal(await daemonRejectsStale(old, oldRead.etag), 412);
    assert.deepEqual(await current(), result);
    phase('stale-412');

    const sibling = '/qa-late-fixture';
    const withNewSibling = structuredClone(result);
    Object.assign(withNewSibling.Web[hostPort].Handlers, { [sibling]: fakeForward(44204) });
    await serveConfig.write(withNewSibling, (await serveConfig.read()).etag);
    await lease.close();
    lease = undefined;
    Object.assign(ready.Web[hostPort].Handlers, { [sibling]: fakeForward(44204) });
    assert.deepEqual(await current(), ready);
    assert.deepEqual(await inspectGeminiRoute(route), { state: 'available', issuer, reservationRequired: true });
    phase('sibling-cleanup');
  } finally {
    if (lease) await lease.close(); // whole synthetic profile is disposed by parent, no user config
  }
}, 90_000);
