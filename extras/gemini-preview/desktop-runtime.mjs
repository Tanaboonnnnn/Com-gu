import { once } from 'node:events';
import { get } from 'node:http';
import { createGateway } from './gateway.mjs';
import { prepareDesktopPairing } from './desktop-pairing.mjs';
import { createZrokAdmission } from './zrok-ingress.mjs';

// Invoked only by a trusted local desktop lifecycle. No renderer-provided routes,
// paths or capabilities are accepted. A public ingress is a separate operation.
export async function startDesktopCandidate({ issuer, db, workspaceLabel, readFixture, workspaceCore, workspaceGrant, onWorkspaceActivity, listenPort = 0, provider, verifyZrok, stillAllowed, extendedTools }) {
  if (!Number.isInteger(listenPort) || listenPort < 0 || listenPort > 65535) throw new Error('Invalid Gemini loopback port');
  const ingress = provider === 'zrok' ? createZrokAdmission(issuer, verifyZrok, stillAllowed) : undefined;
  // Keep only a success bit for this listener. Never put filenames, tokens,
  // client request IDs, or arguments into the renderer's status response.
  let readSucceeded = false;
  let epoch = 0;
  const tracked = workspaceCore && typeof workspaceCore.listTools === 'function' &&
    typeof workspaceCore.callTool === 'function' ? {
    listTools: () => workspaceCore.listTools(),
    async callTool(name, args) {
      const started = epoch;
      const value = await workspaceCore.callTool(name, args);
      // A no-match glob is a valid *response*, not evidence of reading a file.
      if (started === epoch && name === 'read' && !value?.isError && Array.isArray(args?.paths) &&
          args.paths.length > 0 && args.paths.every(p => typeof p === 'string' && !/[?*]/.test(p)) &&
          Array.isArray(value?.content) && value.content.length &&
          value.content.every(part => part?.type === 'text' && typeof part.text === 'string')) readSucceeded = true;
      return value;
    }
  } : workspaceCore;
  const { app, pairing } = await createGateway({
    issuer, db, readFixture, workspaceCore: tracked, workspaceGrant, onWorkspaceActivity, pinStyle:'grouped',
    provider, extendedTools, zrokAdmission: ingress?.serve
  });
  const listening = once(app, 'listening');
  app.listen(listenPort, '127.0.0.1');
  await listening;
  const port = app.address().port;
  let active = true;
  const descriptor = {
    issuer,
    get workspaceLabel() { return typeof workspaceLabel === 'function' ? workspaceLabel() : workspaceLabel; },
    pairing,
    async loopbackReady() {
      if (!active || (ingress && !ingress.ready())) return false;
      if (workspaceGrant && !(await workspaceGrant.allowedTools()).length) return false;
      // A quick restart on the same port can leave a closed connection in
      // fetch's global pool. Check this listener on a fresh loopback socket,
      // never via a proxy, redirect, or an earlier session's connection.
      return new Promise(resolve => {
        const request = get({
          hostname: '127.0.0.1', port, path: '/.well-known/oauth-protected-resource/mcp',
          agent: false, signal: AbortSignal.timeout(2000),
          ...(ingress && { headers: { Host: new URL(issuer).hostname } })
        }, response => {
          let body = '';
          response.setEncoding('utf8');
          response.on('data', text => {
            body += text;
            if (body.length > 8192) request.destroy(new Error('Invalid metadata'));
          });
          response.on('error', () => resolve(false));
          response.on('end', () => {
            try { resolve(active && response.statusCode === 200 && JSON.parse(body).resource === issuer + '/mcp'); }
            catch { resolve(false); }
          });
        });
        request.on('error', () => resolve(false));
      });
    }
  };
  return {
    port,
    isCurrentPrincipal: pairing.isCurrentPrincipal,
    ...(ingress && { proveZrok: ingress.prove }),
    async begin(options) {
      const result = await prepareDesktopPairing(descriptor, options);
      if (!result.reused) {
        ++epoch;
        readSucceeded = false;
      }
      return result;
    },
    async canResume() {
      return active && await pairing.canResume();
    },
    async status() {
      const paired = active && (!ingress || ingress.ready()) && await pairing.canResume();
      const accounts = await pairing.accounts?.().catch(() => undefined);
      return { paired, readSucceeded: paired && readSucceeded, ...(accounts ? { accounts } : {}) };
    },
    async revoke() {
      if (!active) throw new Error('GEMINI_CANDIDATE_NOT_READY');
      ++epoch;
      readSucceeded = false;
      await pairing.revoke();
      await extendedTools?.revoke?.();
    },
    async close() {
      if (!active) return;
      active = false;
      ingress?.close();
      await new Promise((resolve, reject) => app.close(error => error ? reject(error) : resolve()));
    }
  };
}
