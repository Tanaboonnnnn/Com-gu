# Tailscale: owner-approved foreground Funnel (5.0.3 recovery)

The stock read-only observer and the new local-owner writer are separate.
No generic LocalAPI writer, shell, process-name kill, reset/off, arbitrary
proxy target, or automatic daemon-policy enablement is exposed to MCP.

| Path | Scope / evidence |
|---|---|
| Stock observer | GET only; production Unix service socket / protected Windows pipe. Status excludes peers. Existing loopback fixture is not a real-account integration. |
| Read-only 443 preview | `tailscale_owner.rs` can stage the three mounted paths against a strong raw revision. It does not write this persistent plan. |
| Local owner control | `tailscale_managed.rs`: bind an ephemeral IPv4 loopback listener, bind owner/root/grant/issuer to typed private records, refuse mismatch, obtain foreground lease, install only the approved port, and prove the route before OAuth or MCP become available. The caller must provide its native owner confirmation, exact profile lease and provider-isolated record backend. |
| Foreground lease | `tailscale_daemon.rs` uses stock `watch-ipn-bus?mask=18`, a bounded initial SessionID, a single revision-checked POST with the *entire* untouched remaining config, then reads back the exact generation. Stale/ambiguous results are never retried unconditionally. A definite write acknowledgement or exact observed generation is required before its absence can count as cleanup. If acknowledgement/removal is unknown, one process-wide quarantine retains the loopback socket, blocks further publication, and rechecks on the next explicit owner attempt. Stop never deletes a different mapping. Daemon versions that do not implement this contract are refused. |
| Supported mappings | Empty 443 (only `/comgu` and both canonical discovery mounts), free dedicated 8443/10000. No adoption of existing sites, generic roots, private mappings, unknown config or a different node, issuer or grant. Other ports remain unchanged. |
| Already-shared 443 | **Not managed**. A persistent shared-443 handler has no per-owner foreground lifetime; a process crash would leave forwarding to a potentially reused port. The planner is not authority to write that handler. Upstream `ipn/serve.go::FindWeb` selects the first foreground host:port over the whole background site, rather than merging handlers. Stop does not touch other owners' configuration. |
| Route proof | Anonymous, single-use TLS challenge to the approved node issuer, pinned to self Tailscale addresses from the stock service. Verifies this held local listener and exact mapping. It does **not** prove ingress from outside the tailnet. No ordinary DNS substitution, environment proxy, redirect, supplied network address or disabled TLS validation. |
| Owner changes Gemini folders/rights | Normal open never expands a saved grant. A second, explicit native confirmation for the **same issuer and primary root** binds the exact old receipt, pairing and newly proposed rights; proof-only staging cannot read or rewrite the prior OAuth state. After new proof, conditional private records invalidate the old pairing before a new PIN. Changing provider/issuer/primary root is not an implicit regrant. |
| Restart and expiry | Orderly stop closes the foreground watch and verifies removal. If ComGu dies during an in-flight ambiguous POST, the process-local quarantine cannot survive: a delayed POST and daemon cleanup can race on v1.82.0. Inspect the actual Funnel config after such a failure; no unconditional crash-cleanup guarantee. Reopen requires native owner approval and a new route proof. Same issuer/root/grant may reuse an unexpired refresh grant; do not persist plaintext tokens or start a new PIN just because access expired. No unattended route creation. |
| Tests and limits | Synthetic component tests cover watch framing, conditional daemon updates, exclusive port handling, one-shot proof and OAuth + access expiry/reopen. Report exact CI result separately. Live Tailscale, Gemini and the user's PC: **NOT_RUN**. |

Reference: ComGu 4.1.7 `src/main/gemini-funnel.ts`, `src/main/gemini-path.ts`
and `packages/tailscale-localapi/protocol.go` at `11bcbf23`; ComGu 5.0.2 at
`4613d6cd`. Tailscale stock v1.82.0 implements the foreground contract in
[`serve_v2.go`](https://github.com/tailscale/tailscale/blob/v1.82.0/cmd/tailscale/cli/serve_v2.go),
[`ipnlocal/local.go`](https://github.com/tailscale/tailscale/blob/v1.82.0/ipn/ipnlocal/local.go)
and [mounted forwarding](https://github.com/tailscale/tailscale/blob/v1.82.0/ipn/ipnlocal/serve.go).
