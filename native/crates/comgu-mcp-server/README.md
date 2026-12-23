# ComGu v5 Core MCP server over loopback

Native Rust/Tokio listener for the Core MCP surface (master plan Phase 5). One
listener binds `127.0.0.1:0` (ephemeral port, never `0.0.0.0`) and serves the
Core and Desktop tokenized paths with the v4.1.7 admission order. It composes
the reviewed pure crates instead of duplicating them:

- `comgu-core-mcp-admission` — exact raw path credential per surface and the
  protected-resource metadata path (`RouteCredentials::admit_path`).
- `comgu-core-mcp-envelope` — legacy/modern JSON-RPC negotiation decisions
  (`negotiate`), including header mirrors, envelope claims and rejections.
- `comgu-mcp-discovery-cache` — per-listener monotonic exposure cache,
  including the frozen `find`/exec choice and the Core feature switches.

## Request pipeline

1. **Path admission** — the raw request target is split at the first `?` and
   passed to `RouteCredentials::admit_path` with no decoding or normalization.
   Unmatched paths get `404 {"error":"not_found"}` without echoing input.
2. **Loopback Host/Origin** — `Host` must be `127.0.0.1`, `localhost` or
   `[::1]` (with the listener port when a port is present). A present `Origin`
   must be an `http`/`https` loopback origin. Duplicate framing/identity
   headers are refused (`400`).
3. **Bounded body** — `Content-Length` is validated and refused on the headers
   alone when over the 8 MiB default bound; `Transfer-Encoding: chunked`
   (no `Content-Length`) is decoded with the same bound and stops retaining
   bytes as soon as it is crossed. Ambiguous framing (both headers, duplicate
   length, non-chunked encoding) is refused. `Expect: 100-continue` is answered
   before the body is read.
4. **Media checks** — `Content-Type: application/json` and an `Accept` that
   includes both `application/json` and `text/event-stream`.
5. **JSON-RPC** — strict JSON (duplicate object keys rejected), then
   `initialize`, `tools/list`, `server/discover`, `ping`,
   `notifications/initialized` and `tools/call`. Legacy requests answer as
   one-shot SSE (`event: message`); modern `2026-07-28` requests answer as
   `application/json` with `resultType: complete`, `ttlMs: 0`,
   `cacheScope: private` and the `io.modelcontextprotocol/serverInfo` meta key.
6. **Exposure and live guards** — every admitted request that constructs a
   surface calls `ExposureCache::build_for_request_with_features` once. The
   exposed set only widens for the lifetime of the listener; a tool whose live
   permission or feature was switched off stays listed and returns
   `TOOL_DISABLED` / `FEATURE_DISABLED` with `isError: true`. Rejected and
   unadmitted requests never seed the cache. A fresh listener with every
   capability and feature on exposes exactly seven Core tools
   (`read`, `view_image`, `apply_patch`, `exec_command`, `write_stdin`,
   `session`, `agents`); `find` is the search fallback when command execution
   is unavailable at first discovery and is frozen there.

`x-request-id` is extracted per request with the v4.1.7 join rule: duplicate
headers fail closed, only the part before the first `/` is kept, trimmed to
1..=100 ASCII alphanumeric/`_`/`-` characters.

## Tool execution boundary

The server owns transport, registration, live guards and JSON-RPC framing.
Tool execution stays behind `CoreBackend::call(ToolCall)`, which is invoked
only after the tool is registered for this listener and the live guard passes.
`ToolCall` carries the tool, the parsed arguments, the normalized request id
and the live context. The backend still owns operation-time authorization,
root/path checks and execution.

## Deliberately not in this slice

- No real file/terminal/session/agents implementations: the Core supplies a
  `CoreBackend`. No Desktop driver (the Desktop path is admitted and lists no
  tools). No tunnels, providers, OAuth, profile/credential loading, TLS,
  keep-alive or HTTP/2.
- No live ChatGPT/Dotmai/Gemini connector, no real credentials or user files,
  and no release/packaging claim.
- Hosted cross-platform verification is a separate probe run; local evidence
  is Windows x64 (gnu toolchain).

## Verification

~~~sh
cargo fmt --manifest-path native/Cargo.toml --all -- --check
cargo clippy --manifest-path native/Cargo.toml --locked --workspace --all-targets -- -D warnings
cargo test --manifest-path native/Cargo.toml --locked --workspace
~~~

`tests/loopback.rs` (15 tests) drives the real loopback socket for
initialize/list/call in both protocol eras, tokenized-path rejection,
Host/Origin rejection, Content-Length and chunked body bounds, exposure-cache
monotonicity, feature-tool guards, live-guard refusal after permission revoke
and re-grant, request-id normalization, `Expect: 100-continue` and shutdown.

`tests/contract.rs` (6 tests) checks the six read-only wire projections
against `native/tests/reference/mcp/readonly-composition/pinned-wire.json`,
the selected Core rows of `native/tests/reference/mcp/authority/reference-authority.json`,
and the pinned `read`/`view_image`/`find` descriptors in
`fixtures/pinned-core-descriptors.json`. The pinned capture was recorded from
v4.1.7, so the wire-projection test configures the server version as `4.1.7`;
the product default is `5.0.0-dev.0` and a separate test asserts it never
reports the v4 release version. The `apply_patch`, `exec_command`,
`write_stdin`, `session` and `agents` descriptors are ported from the v4.1.7
source definitions and are not covered by a pinned capture.
