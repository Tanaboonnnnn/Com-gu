// Disposable QA profiles only. Freeze the 4.1.0/4.1.1 scope/filename convention
// independently of the candidate's resolver. No Tailscale or browser access.
import { createHash, randomBytes, randomUUID } from 'node:crypto';
import { mkdir, readFile, readdir, realpath, stat, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { createPairing } from '../extras/gemini-preview/pairing.mjs';
import { coreSmokeConfig } from './smoke-packaged-core.mjs';

export const from410 = Object.freeze({
  stable: '4.1.0',
  pin: '855c499efe894fee65d4534ab28f704daede83b3',
  stableDigest: Object.freeze({
    x64: '5e16cfc5670b536dd8f2340037c240aa57f6613546ec3ebdd229284c9f8fb6b9',
    arm64: '062983e514f46f606c10135b68db2521e1d16c1f31df5356d441e2eaf3fac86c'
  }),
  sourceDigest: '76fca17dcfbfd9adc10317533e8dd3f18c9d1025cfdbdbd97d5116530544f56f'
});

export const from411 = Object.freeze({
  stable: '4.1.1',
  pin: '5b79b5d4c063827a766b1979bb67a79f786d021f',
  stableDigest: Object.freeze({
    x64: 'd37879b9f8455fd6426b597bf314c3b14490d4c08663bc075e6cc8fdda7def96',
    arm64: '32a4a0e8ba78073b8cfa580cd3c159f6687c43a8cf2713fd30de3d641a1afba6'
  }),
  sourceDigest: '76fca17dcfbfd9adc10317533e8dd3f18c9d1025cfdbdbd97d5116530544f56f'
});

const hash = data => createHash('sha256').update(data).digest('hex');
const key = values => hash(JSON.stringify(values));
const opaque = () => randomBytes(32).toString('base64url');

async function scopePart(root) {
  const canonical = await realpath(root.path);
  const { dev, ino, birthtimeNs } = await stat(canonical, { bigint: true });
  const folder = key([root.name, canonical, String(dev), String(ino), String(birthtimeNs)]);
  return [folder, root.gemini, root.geminiGrantId, root.geminiEditId];
}

// Construct a real, resumable client with a local synthetic PKCE exchange.
// No production account, URL fetch, credentials from disk or consent UI.
async function seedPairing(db, issuer, pairingFactory) {
  const redirect = 'https://oauth-redirect.googleusercontent.com/r/comgu-upgrade-fixture';
  const pairing = await pairingFactory({ db, issuer, acceptRedirect: value => value === redirect, pinStyle: 'grouped' });
  const { client, secret, pin } = await pairing.arm({ manual: true });
  const verifier = opaque();
  const resource = issuer + '/mcp';
  const code = await pairing.authorize({
    client, redirect, resource, state: opaque(), method: 'S256',
    challenge: createHash('sha256').update(verifier).digest('base64url')
  }, pin);
  const tokens = await pairing.exchange({ client, secret, code, verifier, resource, redirect });
  const saved = JSON.parse(await readFile(db, 'utf8'));
  if (saved.version !== 1 || saved.redirect !== null || saved.issuer !== issuer ||
      !await pairing.canResume() || !await pairing.verify(tokens.access_token)) {
    throw new Error('Expected a resumable dedicated-port profile');
  }
  return tokens.access_token;
}

// Fail on both a lost pair and an unexpected additional pair. Equality only:
// never print a file, token, identity or fingerprint to the Actions log.
async function fingerprint(dir, pairingName) {
  const files = ['config.json', 'machine.json', 'mcp-credentials.json',
    ...(await readdir(dir)).filter(name => name.startsWith('gemini-') && name !== pairingName).sort()];
  return key(await Promise.all(files.map(async name => [name, hash(await readFile(path.join(dir, name)))])));
}

// Shallow source tests use the unchanged pairing module. The installed QA
// job supplies its pinned release copy, independent of the candidate's writer.
export async function seedUpgradeProfile(profile, workspace, port, httpsPort = 8443, pairingFactory = createPairing) {
  if (![8443, 10000].includes(httpsPort)) throw new Error('Expected a dedicated fixture route');
  const route = { issuer: 'https://fixture.tailnet.ts.net:' + httpsPort, port, selectedRoot: 'fixture' };
  const config = coreSmokeConfig(workspace, false);
  const shared = { ...config.roots[0], enabled: true, gemini: 'read', geminiGrantId: randomUUID() };
  const extra = { name: 'extra', path: path.join(path.dirname(workspace), 'extra'), enabled: false,
    gemini: 'edit', geminiGrantId: randomUUID(), geminiEditId: randomUUID() };
  const gpt = { name: 'other', path: path.join(path.dirname(workspace), 'other'), enabled: true, gemini: 'off' };
  for (const root of [extra, gpt]) {
    await mkdir(root.path);
    root.path = await realpath(root.path);
    await writeFile(path.join(root.path, 'kept.txt'), root.name + '-workspace-ok', { flag: 'wx' });
  }
  // Scope order must be primary-first regardless of settings order. The
  // global read-only ceiling still applies to the per-folder edit grant.
  config.roots = [extra, gpt, shared];
  config.tokenDefaultsVersion = 1;
  config.tunnel.tunnelId = 'fixture-core';
  config.tunnel.desktopTunnelId = 'fixture-desktop';
  const write = (file, data) => writeFile(path.join(profile, file), JSON.stringify(data), { flag: 'wx', mode: 0o600 });
  await write('config.json', config);
  await write('machine.json', { id: randomUUID(), name: 'upgrade-test', confirmed: true, createdAt: new Date().toISOString() });
  await write('mcp-credentials.json', { core: opaque(), desktop: opaque() });
  await write('gemini-route.json', route);
  const scope = key(await Promise.all([shared, extra].map(scopePart)));
  const db = path.join(profile, 'gemini-' + key([route.issuer, scope]) + '.json');
  // The candidate binds the pairing to the primary folder. Accept the one-time
  // rename only when the pair content is byte-identical and nothing else changed.
  const primaryDb = path.join(profile, 'gemini-' + key([route.issuer, (await scopePart(shared))[0]]) + '.json');
  const token = await seedPairing(db, route.issuer, pairingFactory);
  const pairingHash = hash(await readFile(db));
  const expected = await fingerprint(profile, path.basename(db));
  const expectedFiles = (await readdir(profile)).filter(name => name.startsWith('gemini-')).length;
  return {
    token, route,
    async verify(dir) {
      const names = (await readdir(dir)).filter(name => name.startsWith('gemini-'));
      const legacyName = path.basename(db), primaryName = path.basename(primaryDb);
      const pairingName = names.includes(legacyName) ? legacyName : names.includes(primaryName) ? primaryName : undefined;
      if (!pairingName || names.length !== expectedFiles ||
          await fingerprint(dir, pairingName) !== expected ||
          hash(await readFile(path.join(dir, pairingName))) !== pairingHash)
        throw new Error('Existing dedicated-port settings, identity, route or pairing changed');
      for (const root of [extra, gpt]) {
        if (await readFile(path.join(root.path, 'kept.txt'), 'utf8') !== root.name + '-workspace-ok') {
          throw new Error('Existing provider-specific workspace changed');
        }
      }
    }
  };
}
