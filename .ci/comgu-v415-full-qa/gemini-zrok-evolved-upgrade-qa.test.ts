// QA-only same-profile activation. Never include this in a release checkout.
import { lstat, readFile, realpath } from 'node:fs/promises';
import path from 'node:path';
import { expect, it, vi } from 'vitest';
import { createPairing } from '../extras/gemini-preview/pairing.mjs';
import { createGeminiSetup } from '../src/main/gemini-setup.js';

vi.mock('../src/main/gemini-connection.js', () => ({
  startGeminiConnection: async () => { throw Error('Unexpected public connection'); },
  revokeStoredGeminiPairing: async () => { throw Error('Unexpected revocation'); }
}));

it('evolves the exact native upgrade profile using synthetic coordinator proof', async () => {
  const e = process.env, same = (a, b) => a.toLowerCase() === b.toLowerCase();
  if (process.platform !== 'win32' || process.arch !== 'x64' || e.GITHUB_ACTIONS !== 'true' ||
      e.RUNNER_ENVIRONMENT !== 'github-hosted' || e.GITHUB_REPOSITORY !== 'Tanaboonnnnn/Com-gu' ||
      e.GITHUB_REPOSITORY_ID !== '1350683466' || e.GITHUB_ACTOR_ID !== '160036858' ||
      e.GITHUB_JOB !== 'package' || e.GITHUB_EVENT_NAME !== 'push' || e.GITHUB_RUN_ATTEMPT !== '1' ||
      e.GITHUB_REF !== 'refs/heads/candidate/zrok-v413-windows-x64-qa' ||
      !path.isAbsolute(e.RUNNER_TEMP ?? '') || !path.isAbsolute(e.COMGU_QA_ZROK_EVOLVED_PROFILE ?? '') ||
      !/^gemini-[a-f0-9]{64}\.json$/.test(e.COMGU_QA_ZROK_EVOLVED_PAIR ?? ''))
    throw Error('Invalid isolated coordinator fixture context');
  const temp = await realpath(e.RUNNER_TEMP), profile = await realpath(e.COMGU_QA_ZROK_EVOLVED_PROFILE);
  const rel = path.relative(temp, profile).split(path.sep);
  if (!same(profile, e.COMGU_QA_ZROK_EVOLVED_PROFILE) || rel.length !== 2 ||
      !/^comgu-upgrade-[a-z0-9]+$/i.test(rel[0]) || rel[1] !== 'profile')
    throw Error('Refusing non-disposable coordinator profile');
  const ownFile = async name => {
    const f = path.join(profile, name), s = await lstat(f);
    if (!same(await realpath(f), f) || !s.isFile() || s.nlink !== 1 || s.size < 1 || s.size > 2097152)
      throw Error('Invalid isolated fixture file');
    return f;
  };
  const db = await ownFile(e.COMGU_QA_ZROK_EVOLVED_PAIR), routeFile = await ownFile('gemini-zrok-route.json');
  const config = JSON.parse(await readFile(await ownFile('config.json'), 'utf8'));
  const routeBytes = await readFile(routeFile), route = JSON.parse(routeBytes.toString('utf8')), pairBytes = await readFile(db);
  const resume = path.join(profile, 'gemini-zrok-resume.json');
  await expect(lstat(resume)).rejects.toMatchObject({ code: 'ENOENT' });
  expect(route).toEqual({ issuer: 'https://upgrade-fixture.shares.zrok.io', selectedRoot: 'fixture' });
  const pair = await createPairing({ db, issuer: route.issuer, acceptRedirect: () => false, pinStyle: 'grouped' });
  expect(await pair.canResume()).toBe(true);
  const deny = async () => { throw Error('Unexpected Tailscale operation'); };
  const begin = vi.fn(async () => {
    if (!await pair.canResume()) throw Error('Expected retained logical pairing');
    return { mcpUrl: route.issuer + '/mcp', workspaceLabel: route.selectedRoot, reused: true };
  });
  const prove = vi.fn(async stillCurrent => {
    if (!await stillCurrent()) throw Error('Fixture lost coordinator approval');
  });
  const confirm = vi.fn(async () => true);
  const setup = () => createGeminiSetup(profile, confirm, () => config, async opts => {
    expect(opts).toMatchObject({ ...route, provider: 'zrok', port: 43829, profileDirectory: profile });
    return { close: async () => {}, proveZrok: prove, begin, canResume: () => pair.canResume(),
      status: async () => ({ paired: true, readSucceeded: false }) };
  }, deny, deny);
  const candidate = setup();
  try { expect(await candidate.connectZrok(route)).toMatchObject({ reused: true, setup: { saved: route, listening: true } }); }
  finally { await candidate.close(); }
  const active = await readFile(await ownFile('gemini-zrok-resume.json'));
  expect(JSON.parse(active.toString('utf8'))).toMatchObject({ schema: 1, active: true, ...route });
  const reopened = setup();
  try {
    await reopened.restoreZrok();
    expect(await reopened.zrokStatus()).toMatchObject({ saved: route, listening: true, autoResume: true });
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(begin).toHaveBeenCalledTimes(1);
    expect(prove).toHaveBeenCalledTimes(2);
  } finally { await reopened.close(); }
  expect(await readFile(routeFile)).toEqual(routeBytes);
  expect(await readFile(db)).toEqual(pairBytes);
  expect(await readFile(resume)).toEqual(active);
});
