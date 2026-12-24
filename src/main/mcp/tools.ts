/**
 * Builds the MCP server for one surface.
 *
 * There is no "the" tool list any more. Each connector is its own server with its own
 * `tools/list`, because that list is the unit ChatGPT discovers: a no-query discovery pull
 * returns everything one server advertises, so the only real way to bound what a
 * conversation can be handed is to publish less per server (`docs/tool-surface.md` §6.4).
 *
 * The invariant this file enforces is that the boundary is *real*. A server registers the
 * tools its surface advertises. Only an explicitly opted-in private Linux connector
 * can include Desktop on Core; the default Core has no Desktop handlers.
 */

import { McpServer } from '@modelcontextprotocol/server';
import { createRegistrar, GEMINI_CORE_TOOLS, type ToolContext } from './kernel.js';
import { registerCoreTools } from './tools-core.js';
import { surfaceDefinition, type SurfaceId } from './surfaces.js';
import { serverInstructions } from './instructions.js';
import { APP_VERSION } from './../version.js';
import { toVirtualPath } from '../sandbox.js';
import { logWarn } from '../logger.js';
import type { MachineIdentity } from '../machine/profile.js';

export function buildServer(
  ctx: ToolContext,
  surface: SurfaceId,
  machine?: MachineIdentity | null,
  registerDesktop?: (registrar: ReturnType<typeof createRegistrar>) => void,
  desktopOnCore = false
): McpServer {
  const definition = surfaceDefinition(surface, machine);
  const server = new McpServer(
    { name: definition.serverName, version: APP_VERSION },
    { capabilities: { tools: {} }, instructions: ctx.workspaceGrant ?
      'Use only the listed tools in this approved workspace. Read before an edit. Re-read on conflict.' :
      serverInstructions(ctx, surface, process.platform, machine) + (desktopOnCore
        ? '\nFor this private Linux connector, observe and computer are available only when advertised and granted. Use a fresh screenshot frame for coordinates. Windows-specific UI controls may be unavailable.'
        : '') }
  );

  const registrar = createRegistrar(server, ctx, surface);
  if (surface === 'core') registerCoreTools(registrar);
  if (surface === 'desktop' || desktopOnCore) registerDesktop?.(registrar);

  // Cheap self-check on a property the tests assert and the design depends on: a surface
  // may register fewer tools than it declares — permissions decide that — but it may never
  // register one it does not declare. Logged rather than thrown, because refusing to serve
  // would turn a naming slip into a dead connector for the user.
  const declared = new Set([...(ctx.workspaceGrant ? GEMINI_CORE_TOOLS : definition.tools), ...(desktopOnCore ? surfaceDefinition('desktop').tools : [])]);
  for (const name of registrar.registered()) {
    if (!declared.has(name)) {
      logWarn(`MCP surface ${surface} registered "${name}", which it does not declare — check surfaces.ts`);
    }
  }

  return server;
}

export { toVirtualPath };
export type { ToolContext };
export { chunkText, lastToolCallAt, resetToolClock, transportIdentityStatus } from './kernel.js';
