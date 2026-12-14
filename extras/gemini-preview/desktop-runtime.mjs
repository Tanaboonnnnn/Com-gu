import { once } from 'node:events';
import { createGateway } from './gateway.mjs';
import { prepareDesktopPairing } from './desktop-pairing.mjs';

// Invoked only by a trusted local desktop lifecycle. No renderer-provided routes,
// paths or capabilities are accepted. A public ingress is a separate operation.
export async function startDesktopCandidate({ issuer, db, workspaceLabel, readFixture, workspaceCore, workspaceGrant, onWorkspaceActivity, listenPort = 0 }) {
  if (!Number.isInteger(listenPort) || listenPort < 0 || listenPort > 65535) throw new Error('Invalid Gemini loopback port');
  const { app, pairing } = await createGateway({ issuer, db, readFixture, workspaceCore, workspaceGrant, onWorkspaceActivity, pinStyle:'grouped' });
  const listening = once(app, 'listening');
  app.listen(listenPort, '127.0.0.1');
  await listening;
  const port = app.address().port;
  let active = true;
  const descriptor = {
    issuer, workspaceLabel, pairing,
    async loopbackReady() {
      if (!active) return false;
      if (workspaceGrant && !(await workspaceGrant.allowedTools()).length) return false;
      const metadata = await fetch('http://127.0.0.1:' + port + '/.well-known/oauth-protected-resource/mcp', {
        redirect: 'error', signal: AbortSignal.timeout(2000)
      });
      return active && metadata.ok && (await metadata.json()).resource === issuer + '/mcp';
    }
  };
  return {
    port,
    begin: () => prepareDesktopPairing(descriptor),
    async revoke() {
      if (!active) throw new Error('GEMINI_CANDIDATE_NOT_READY');
      await pairing.revoke();
    },
    async close() {
      if (!active) return;
      active = false;
      await new Promise((resolve, reject) => app.close(error => error ? reject(error) : resolve()));
    }
  };
}
