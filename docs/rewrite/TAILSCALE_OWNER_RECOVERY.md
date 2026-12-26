# Gemini Tailscale owner recovery: evidence and boundary

This is a **read-only preflight checkpoint**, not managed Funnel parity.
Do not advertise fresh Tailscale pairing, a public URL, or real-account
verification on the basis of this checkpoint.

| Capability | Evidence |
|---|---|
| Observer | Existing stock Unix socket and protected Windows service pipe are GET-only. Peer inventory is excluded on both. The existing loopback fixture stays a separate read-only seam. |
| Existing pairing | In 5.0.2 `comgu-core-runtime/src/gateway.rs::retained_route` is Linux-only. It uses an already-held profile directory, a resumable pairing, the exact root, grant and pre-existing background mapping. It cannot provision a fresh route. |
| Shared 443 preflight | `comgu-gemini-gateway/src/tailscale_owner.rs` accepts a **held IPv4 loopback listener**, canonical node issuer ending in `/comgu`, and an explicit root. The native call reads the fixed service only, checks node identity and 443 policy, requires a single lowercase revision matching the exact raw GET body (including whitespace), and stages all three mounts together. Other handlers remain unchanged. A matching map, private mapping, partially occupied namespace or generic root is **not** adopted. No daemon write occurs. |
| Fresh Windows/Ubuntu setup, dedicated port child, external proof, stop | **Not implemented by this checkpoint.** GET success is not an authenticated gateway, owner approval or proof of reachability. |
| Real account and external publication | **NOT_RUN**, no public routes opened. |

## What the next owner must wire

1. Native, scope-specific approval (host, public access, selected root and
   visibility); never let the renderer choose backend ports, paths, process
   arguments or a raw LocalAPI endpoint. Keep the stock observer independent.
2. Bind a real proof-only Gemini listener and hold it throughout verification,
   publication, OAuth and stopping: no free-port check followed by rebind.
   Store Tailscale pairing, route, receipt and expiry in its own lease-bound
   owner-private namespace on each OS; the zrok record selector is **not**
   this namespace. A revoked/changed grant must close request and job
   authority. Do not feed a publication callback through the generic
   gateway constructor: in 5.0.2 its callback is consumed only if
   `info.is_zrok()`.
3. Shared 443: commit the three paths **once**, to the protected service with
   `If-Match` over the current exact revision. No unconditional fallback,
   generic-root trust, reset or automatic retry. Confirm the empty success
   response and exact readback. After a timeout/412 do not claim or delete
   mappings. Stop must use a fresh revision and remove only exact owned
   handlers, keeping siblings added later. Keep a recoverable owner receipt;
   on a process crash the daemon's background rule may persist, so do not
   assume dropping a socket has unpublished a mapping.
4. Dedicated 8443/10000 is a different lifecycle: trusted installed client,
   explicitly approved public mapping, an owned foreground child and bounded
   cancellation/reaping. Never issue a global stop or kill by process name.
5. Prove the exact approved origin reaches this still-held listener before
   forwarding OAuth or MCP. Keep auth, issuer, root/scope, revocation and
   current generation checks through every privileged operation. Synthetic
   CI must cover denied/occupied, stale/ambiguous writes, confirmation
   cancellation, stop, sibling changes, expiry and restart. Live accounts
   remain separately NOT_RUN unless explicitly authorized.

Reference: v4.1.7 `src/main/gemini-funnel.ts`, `src/main/gemini-path.ts` and
`packages/tailscale-localapi/protocol.go` at `11bcbf23`; v5.0.2 at `4613d6cd`.
