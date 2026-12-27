import assert from 'node:assert/strict';
import { access } from 'node:fs/promises';
import test from 'node:test';

test('only a ready, separately scoped Gemini candidate can arm a desktop pairing', async () => {
  const surface = new URL('./desktop-pairing.mjs', import.meta.url);
  assert.equal(await access(surface).then(() => true, () => false), true, 'desktop pairing entry is not implemented');
  const { prepareDesktopPairing } = await import(surface);
  let calls = 0;
  const pairing = { arm: async () => { calls++; return { pin: 'local-pin', client: 'candidate-id', secret: 'candidate-secret' }; } };
  const gate = { issuer: 'https://candidate.example.test', loopbackReady: async () => true, workspaceLabel: 'Synthetic Workspace', pairing };
  await assert.rejects(prepareDesktopPairing(null), { message: 'GEMINI_CANDIDATE_NOT_READY' });
  await assert.rejects(prepareDesktopPairing({ ...gate, loopbackReady: async () => false }), { message: 'GEMINI_CANDIDATE_NOT_READY' });
  await assert.rejects(prepareDesktopPairing({ ...gate, issuer: 'https://candidate.example.test/not-an-origin' }), { message: 'GEMINI_CANDIDATE_NOT_READY' });
  assert.equal(calls, 0);
  assert.deepEqual(await prepareDesktopPairing(gate), {
    mcpUrl: 'https://candidate.example.test/mcp', workspaceLabel: 'Synthetic Workspace', pin: 'local-pin',
    clientId: 'candidate-id', clientSecret: 'candidate-secret'
  });
  assert.equal(calls, 1);
});

test('adding an account arms a fresh client even while another account is paired, and reports the limit', async () => {
  const { prepareDesktopPairing } = await import('./desktop-pairing.mjs');
  const { PairingDenied } = await import('./pairing.mjs');
  const calls = [];
  const pairing = {
    canResume: async () => true,
    arm: async options => {
      calls.push(options);
      if (options.add && calls.filter(call => call.add).length > 1) throw new PairingDenied('pairingLimit');
      return { pin: 'add-pin', client: 'add-client', secret: 'add-secret' };
    }
  };
  const gate = { issuer: 'https://candidate.example.test', loopbackReady: async () => true, workspaceLabel: 'Synthetic Workspace', pairing };
  assert.deepEqual(await prepareDesktopPairing(gate), {
    mcpUrl: 'https://candidate.example.test/mcp', workspaceLabel: 'Synthetic Workspace', reused: true
  });
  assert.deepEqual(await prepareDesktopPairing(gate, { add: true }), {
    mcpUrl: 'https://candidate.example.test/mcp', workspaceLabel: 'Synthetic Workspace', pin: 'add-pin',
    clientId: 'add-client', clientSecret: 'add-secret'
  });
  assert.deepEqual(calls, [{ manual: true, add: true }]);
  await assert.rejects(prepareDesktopPairing(gate, { add: true }), { message: 'GEMINI_PAIRING_LIMIT' });
});
