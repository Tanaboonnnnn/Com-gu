import { spawn } from 'node:child_process';
import { openGeminiPath, type GeminiReservationApproval } from './gemini-path.js';
import { serveConfig } from './gemini-serve-client.js';
import { isPathIssuer, localExecutable, routeSchema, type Route } from './gemini-route.js';

export interface FunnelLease {
  alive(): boolean;
  exited: Promise<void>;
  close(): Promise<void>;
  verifyReservation?(): Promise<boolean>;
}

// Dedicated ports: no persistent --bg rule to undo, no global off/reset. A foreground Funnel
// exists for the CLI's IPN session. ComGu owns only the direct child handle.
// A successful spawn is NOT route evidence; Setup checks Serve again.
export async function openGeminiFunnel(route: Route, valid: () => boolean, approval?: GeminiReservationApproval): Promise<FunnelLease> {
  const parsed = routeSchema.parse(route);
  if (isPathIssuer(parsed.issuer)) return openGeminiPath(parsed, valid, serveConfig, approval);
  if (approval) throw new Error('GEMINI_ROUTE_NOT_READY');
  const port = new URL(parsed.issuer).port;
  if (port !== '8443' && port !== '10000') throw new Error('GEMINI_ROUTE_INVALID');
  const { exe, options } = localExecutable('tailscale');
  if (!valid()) throw new Error('GEMINI_ROUTE_NOT_READY');
  const child = spawn(exe, ['funnel', '--https=' + port, 'http://127.0.0.1:' + parsed.port], {
    ...options, stdio: 'ignore', detached: false
  });
  let ended = false;
  const terminate = () => { if (!ended && child.pid && !child.killed) child.kill(); };
  process.once('exit', terminate);
  const exited = new Promise<void>(resolve => {
    child.once('close', () => {
      ended = true;
      process.off('exit', terminate);
      resolve();
    });
    // Spawn failures also produce close. Do not log or return raw CLI data.
    child.on('error', () => {});
  });
  let closing: Promise<void> | undefined;
  return {
    alive: () => !!child.pid && !ended && child.exitCode === null && child.signalCode === null && !child.killed,
    exited,
    close() {
      return closing ??= new Promise<void>((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error('GEMINI_ROUTE_NOT_READY')), 2500);
        void exited.then(() => { clearTimeout(timer); resolve(); });
        terminate();
      });
    }
  };
}
