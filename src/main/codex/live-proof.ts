/**
 * A read-only seam for an already loaded exact request registry. Neither a
 * terminal lookup nor application startup may load or restore old transcripts.
 * The registry owns the only map, including conflict, reset and eviction rules.
 */
type Lookup = (requestId: string) => { conversationId: string } | null;
let lookup: Lookup | undefined;

export function bindLiveProofLookup(reader: Lookup): void {
  if (lookup && lookup !== reader) throw new Error('A different proof registry is already bound');
  lookup = reader;
}

export function liveProofConversation(requestId: string | null): string | null {
  return requestId ? lookup?.(requestId)?.conversationId ?? null : null;
}
