# Linux developer-only authenticated read seam

**Internal callable fallback**, not a product MCP or config authority implementation. Native development head `586c035` offered reviewed route credential admission and discovery on trusted input, but no live current-connection/approved-root policy service to wire. In this test target the **only** read authority is the owning synthetic active-config snapshot with an explicit descriptor grant: no loading v5 profiles or a parallel production access-policy implementation. No binary, library or runnable command transport is exposed.

## Boundaries

- The fixed descriptor seam accepts a trusted synthetic connection identity, Core lane, generation, original credential route and result era. It checks one fixed `/fixture/owned.txt`, inclusive lines 2–3, 1,024-byte read cap; no generalized path/range selection, raw filesystem pathname, byte seek, batch, binary/GUI/CLI/shell/write action, native root opening from requests, provider, network listener, or generalized tools/call. Only the local fixture owner constructs an approved disposable descriptor; the actual Linux range read uses the previously reviewed adapter/primitive.
- The synthetic owner checks its current running flag, exact connection/lane/generation, the existing `RouteCredentials::admit_path` / MCP purpose once per authorization, and a present explicit grant **before I/O and again for publication**. It checks the same descriptor-capability instance. Neither remembered exposure, knowing a different route nor supplying a matching alias is a grant. An owner-config grant is synthetic, not a production OAuth/auth service or a forged real profile.
- A prepared result borrows the exact owner and original route. It cannot return bytes directly; optional publication claims a one-shot in-memory slot for the same connection/lane/generation under the active-config mutex. Admission releases the lock before actual bounded descriptor I/O; the final lock linearizes authorization with that memory handoff. Stop, revoke/re-grant, credential replacement and descriptor swap before handoff withhold bytes. The seam does **not** cancel kernel reads mid-flight, zeroize dropped buffers, recall already published bytes, or prove cross-thread/network flush behavior. Refusal is a redacted internal enumeration, not a proposed public error wire string.
- The original canonical discovery fixture still accepts only initialize/list and rejects tools/call, even on a valid route. The separate legacy read test uses the same bounded POST admission and typed JSON framing but has no listener. One connection and its binding come from the disposable local owner, never from request fields. It prechecks the live Core MCP grant before decoding the body, calls the existing detached read-argument normalizer, and accepts only the fixed path, lines 2–3, 1,024-byte limit and a bounded simple text request ID. Nothing chooses or opens the approved root from request input. This fixture takes one in-memory request, including exact consumption of its declared body, with no modern headers/claim; the test returns only the bounded result frame after the existing same-owner grant handoff.
- There are no native HTTP status/headers or denial bodies in that new fixture. It checks the pinned legacy SSE/JSON projection (with the actual parsed ID), including line data, continuation and media, **not** byte-identical v4 results. No claim is made about general request IDs, wire errors, duplicates, defaulting or modern call negotiation. The older direct fixture also checks modern projection and a response-only private, bounded Unix socketpair with no address, bind/listen, process handoff or remote caller. The pair carries already authorized bytes, not requests or authority.

## Pinned v4 evidence

Tagged [v4.1.7 commit](https://github.com/Tanaboonnnnn/Com-gu/tree/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6), [server construction](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/tools.ts#L24-L43), [read schema](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/tools-core.ts#L287-L331), [result shape](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/tools-core.ts#L432-L445) and [line formatting](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/tools-core.ts#L2202-L2232). The exact tagged MCP handler was called on Web Request objects; no network fetch or listener. It read the same single synthetic file using a temporary v4 config with explicit `fixture` directory, `read:true` then `read:false` and the original exposure. The loopback-only test fetch guard was activated and independently checked via a rejected data URL (no traffic).

| Pinned v4 case | Captured result |
| --- | --- |
| Legacy admitted configured read | HTTP result 200, one SSE event and fixed JSON-RPC ID, one text item; numbered Thai row and blank row; selection 2–3 of 4 with continuation |
| Modern admitted configured read | 200 with application/json, equivalent selected content, `resultType: complete`, serverInfo meta key (modern mirrors include `Mcp-Name: read`) |
| Legacy live read disabled, cached descriptor still exposed | One tool-error text, `isError: true`; file contents absent |

Native matches the two **selected success projections**: JSON-RPC/result/content key shape, ID, framed body/media, configured virtual path, line numbers/count, continuation and normalized rows. Native deliberately does not imitate legacy timestamps/size-labels or production serverInfo values; neither a wire-level HTTP status nor the v4 error text is generated by the Rust pending-publication seam. Under native stop/revoke/fresh-owner mismatch there is **no response body released** by this seam. Neither byte-for-byte tool reply/HTTP header, real network transport, final auth policy nor all file-scope compatibility is claimed.

## Verification and handoff

- RED: 3 expected assertions failed against the non-reading stub; GREEN: final **4/4** actual Linux x86-64 Rust 1.100.1 integration tests and fmt/Clippy (`-D warnings`). Includes in-memory and Unix socketpair projections, same-slot replay refusal, stale route replacement, revoked/regranted or stopped owner, swapped descriptor, wrong lane/connection/generation and unchanged discovery-only transport.
- Pinned v4 reference capture replays byte-for-byte. Package lock is the union of reviewed reference trees, with no new external library versions. Reuse the canonical dependencies when integrating; no product code has been modified.
- The legacy ingress cases exercise the actual bounded descriptor read for two request IDs, pre-read refusals (no descriptor entry or frame), and a deterministic revoke after the read returns but before memory publication. The read-entry counter is test instrumentation, not an OS I/O meter; a reached prepared callback means the real read and response preparation completed.
- **NOT_RUN:** v5 product active permissions/auth flows, actual remote/loopback v5 listener, real profile settings or workspace grants, network/tool routing, asynchronous socket delivery/revocation, non-Linux hosts, users' accounts or files, and any deployment/release. This independently reviewed specimen is kept outside the product workspace.

~~~sh
python3 capture-fixed-read.py /path/to/pinned-v4-repo /path/to/matching-v4-deps > observed.json
cmp observed.json pinned-fixed-read.json
mkdir -p .owned-tmp
TMPDIR="$PWD/.owned-tmp" cargo test --locked --offline --all-targets
cargo fmt --package comgu-authorized-read-fixture --check
cargo clippy --locked --offline --all-targets -- -D warnings
~~~

The manifest covers this isolated candidate only; canonical discovery and the current reviewed crates are referenced rather than duplicated. Do not export local caches or build outputs.
