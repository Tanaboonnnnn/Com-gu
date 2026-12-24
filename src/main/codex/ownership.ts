/**
 * Which ChatGPT conversation owns a live `exec_command` session.
 *
 * Codex never needs this. It hangs `UnifiedExecProcessManager` off `session.services`, so a
 * conversation cannot even name another conversation's process: the manager it reaches is a
 * different object. This connector is one long-lived main process serving every chat through
 * one manager, so the same session ids are in scope everywhere, and `write_stdin(session_id)`
 * on a numeric id from another chat would otherwise reach that chat's shell.
 *
 * This is an authorization boundary. A proven owner can only be continued by that same proven
 * conversation. A connection without a proven chat must use a stable transport principal or
 * a private, per-generation Desktop continuation scoped to its grant and workspace. Neither
 * a numeric session id nor an HTTP correlation key confers authority.
 */

import { createHash } from 'node:crypto';
import { liveProofConversation } from './live-proof.js';

/** Owners, keyed by the process id `exec_command` handed back as `session_id`. */
const owners = new Map<number, string | null>();
const TRANSPORT_OWNER_PREFIX = '\u0000transport:';

/**
 * Returns the local principal allowed to continue a managed command session. Proven ChatGPT
 * conversation identity wins. A transport session is only a local fallback for CLI/headless
 * connectors with no browser recorder; it is namespaced so it can never masquerade as a
 * conversation id or be moved by Compact & Resume.
 */
export function execCallerPrincipal(conversationId: string | null, transportKey: string | null): string | null {
  if (conversationId) return conversationId;
  return transportKey ? `${TRANSPORT_OWNER_PREFIX}${transportKey}` : null;
}

/**
 * The conversation behind an in-flight MCP request, when it is already proven.
 *
 * Never waits. The correlation registry resolves a request id the moment the page reports the
 * matching connector request, and everything here degrades to "unknown" rather than blocking a
 * command on browser evidence.
 */
export function provenConversation(requestId: string | null, conversationId: string | null): string | null {
  if (conversationId) return conversationId;
  // A caller can already have an exact proof even without a live recorder adapter.
  return liveProofConversation(requestId);
}

/**
 * A stateless Desktop connection can have no conversation or stable transport owner.
 * Only the holder of this generation's opaque handle on the same authenticated route
 * and enabled workspace set may continue. The registry stores a digest, not the handle.
 */
export function statelessExecPrincipal(grant: string, roots: string, handle: string): string {
  return '\u0000terminal:' + createHash('sha256').update(JSON.stringify([grant, roots, handle])).digest('hex');
}

/** Records the conversation that opened a still-running exec session. */
export function noteExecOwner(processId: number | null, conversationId: string | null): void {
  if (processId === null) return;
  owners.set(processId, conversationId);
}

/** Drops a session's owner once it can no longer be written to. */
export function forgetExecOwner(processId: number | null): void {
  if (processId === null) return;
  owners.delete(processId);
}

/** The conversation that opened this session, or null when it was never proven. */
export function execOwner(processId: number): string | null {
  return owners.get(processId) ?? null;
}

/**
 * Whether `conversationId` may write to `processId`.
 *
 * Proven sessions require the same proven caller. Anonymous sessions can only be continued by
 * anonymous callers; they are never adoptable by a later identified conversation. A process
 * with no registry entry at all is refused.
 */
export function execOwnershipDenied(processId: number, conversationId: string | null): boolean {
  if (!owners.has(processId)) return true;
  const owner = owners.get(processId);
  if (owner === null) return conversationId !== null;
  if (!conversationId) return true;
  return owner !== conversationId;
}

/**
 * Moves live process authority with a proven Compact & Resume chat A→B transition.
 *
 * Conversation ownership is the current representation used by the shared process manager.
 * Until it can be keyed directly by durable session principal, continuation publication must
 * move the processes opened by the old chat along with the session. This hook changes exactly
 * owners equal to `fromConversationId`: anonymous legacy sessions and processes belonging to
 * every other chat are untouched. It is app-internal and carries no discovery/wire surface.
 */
export function moveExecConversationOwners(fromConversationId: string, toConversationId: string): number {
  if (!fromConversationId || !toConversationId || fromConversationId === toConversationId) return 0;
  let moved = 0;
  for (const [processId, owner] of owners) {
    if (owner !== fromConversationId) continue;
    owners.set(processId, toConversationId);
    moved += 1;
  }
  return moved;
}

/** Test seam: the registry is process-global state with no natural lifetime boundary. */
export function resetExecOwnershipForTests(): void {
  owners.clear();
}
