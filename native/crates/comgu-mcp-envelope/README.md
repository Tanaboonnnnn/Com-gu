# ComGu native Core MCP discovery envelope: isolated candidate

This no-dependency Rust library makes the negotiation decision for **selected, already admitted and shape-validated, individual HTTP POSTs**. It is not a listener, JSON parser, authorization layer, response encoder, provider adapter, or drop-in replacement for the MCP SDK. It cannot open files, call tools, choose a user, publish a tunnel, or transfer data. The Rust module has no reference to the Node implementation or its capture at runtime.

## Evidence

- Reference: [ComGu v4.1.7 Git commit 11bcbf23](https://github.com/Tanaboonnnnn/Com-gu/tree/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6). Its [server](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/server.ts#L336-L350) constructs a default stateless @modelcontextprotocol/server handler over two separately routed surfaces. Its [MCP tests](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/test/mcp.test.ts#L1240-L1385) establish the 2025 initialize and 2026 per-request forms. This slice retested the **Core** form only, against the pinned implementation.
- Reference dependencies: exact package-lock SHA-256 `f382a45bf4b549547ccf61d9766954b49854b00b9db848b77bb41f0cd9378bb6`; test harness compares the entire lockfile and actual installed Vitest (4.1.10), @modelcontextprotocol/server (2.4.0), @modelcontextprotocol/core (2.4.0), and @modelcontextprotocol/node (2.1.2) versions. Inspect the locked server's served legacy/stateless and modern handlers; no assumption that Gemini uses these handlers.
- `reference-envelope.json`: scrubbed observations from **38 synthetic wire requests to the unmodified pinned Core listener over loopback**, read-only default capability profile, no Desktop driver or actual clients. Recorded independent of Rust. The test uses an ephemeral temp HOME/profile and the pinned loopback-only fetch guard; a local data URL verifies the guard loaded without making an external request.
- `fixtures/observations.inc`: generated exclusively for tests from those observations. Differential integration compares HTTP status, JSON-RPC error code and echoable ID, success class, selected legacy protocol and modern supported-version list. The reference capture records broader response-key evidence, not all of which is implemented here. Report as 38/38 **selected projections**, not 38 integrated v5 wire tests. The actual v5 candidate exercises computed Rust decisions from typed inputs (no v5 listener).

Witness examples:
- Unknown initialize claim in body negotiates 2025-11-25; a supported legacy date is echoed. An unsupported pre-modern version **header** alone does not reject initialize; the same unsupported header on tools/list rejects with HTTP 400 / -32000 / null ID. An initialize sent with the modern header but no valid modern envelope rejects with HTTP 400 / -32020.
- A modern tools/list requires the body envelope and both version/method mirrors. Malformed/missing required envelope keys return 400 / -32602. Present disagreeing mirrors return 400 / -32020 before revision support. Unsupported modern claim returns 400 / -32022 before checking missing mirrors. Unknown modern method returns 404 / -32601, versus HTTP 200 / -32601 for a legacy unknown method. Classic pre-initialize tools/list remains supported.
- Only the canonical legacy initialized notification is handled, with 202 and no body. A correctly enveloped modern initialize is already modern and thus yields the method-not-found case for this SDK.

## Candidate boundary and deliberate gaps

- The eventual listener owns exact Core/Desktop route, content type/accept, body bounds, JSON/schema validation and disambiguated HTTP headers, including rejecting ambiguous duplicates rather than selecting arbitrary values. It supplies the method and reserved version claim, not client trust. For example, `Claim::Version` means the body envelope has actually been validated (requires client-capabilities object and other standard shape rules); it is not enough that the claimed raw string parses. `Method::Unsupported` is selected by a registry, never from a user assertion. Raw transport, JSON duplicate/shape handling, batching, non-integer numeric JSON-RPC IDs, modern notifications and method families outside discovery remain pending. No auth/permission meaning can be inferred from `Reply` or `OutsideSlice`.
- Core/Desktop also require exact identities, instructions, capabilities, cache-control/modern `_meta` fields, schema descriptions/annotations/order and tool results, exact error data and message strings (including supported/requested data), protected-resource OAuth metadata, scoped authorizations, real route tokens/permission boundaries and live state changes. This slice does not supply them. Existing v4 tool descriptor fixtures remain separate; per-tool Mcp-Name and Mcp-Param handling and all tools/call operations are **not** implemented here. No tunnel types, connection migration, real credentials, or release/benchmark claim.
- The independent v4 Gemini handler uses legacy-family 2025-03-26/06-18/11-25 with fallback 11-25, not the v4 Core SDK negotiation rules. Gemini `/mcp` and its auth/issuer, same-MCP allowed discovery/tools, 202 notifications, scope enforcement, OAuth errors, and exact Tailscale/zrok provider-specific admission/route status remain pending in v5. Keep the previously recorded Tailscale/zrok synthetic results separate; no actual Gemini, Dotmai, ChatGPT or tunnel integration was tested in this slice.

## Rerun

From the directory with these files, with Python 3.11 (a version with tarfile data-filter backport) or newer, Node 24.x, Git, Rust, and an already-installed dependency tree matching the exact v4 lockfile:

~~~sh
python3 capture-protocol.py /path/to/reference-git /path/to/dependency-checkout > observed.json
cmp reference-envelope.json observed.json
python3 generate-vectors.py --check
cargo fmt --all --check
cargo test --offline --locked --all-targets
cargo clippy --offline --locked --all-targets -- -D warnings
~~~

Verified on local Linux x64, Node 24.24.0 and Rust 1.100.1. Manifest declares minimum Rust 1.85 for consistency with the native workspace; actual 1.85 test **NOT_RUN**. Integration proposal: transplant only `src/lib.rs` as a named module (e.g. `mcp_envelope.rs`), keep the corresponding fixtures/tests in a contract location, and make the future admission/serialization adapters prove their behavior independently.
