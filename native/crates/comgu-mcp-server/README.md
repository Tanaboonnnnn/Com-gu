# ComGu v5 MCP server over loopback

Native Rust/Tokio listener for the Core, Desktop and Gemini combined MCP
surfaces (master plan Phase 5). One listener binds `127.0.0.1:0` (ephemeral
port, never `0.0.0.0`) and serves three tokenized paths with the v4.1.7
admission order. It composes the reviewed pure crates instead of duplicating
them:

- `comgu-core-mcp-admission` — exact raw path credential per surface
  (`/mcp/core/<token>`, `/mcp/desktop/<token>`, `/mcp/gemini/<token>`) and the
  protected-resource metadata path (`RouteCredentials::admit_path`).
- `comgu-core-mcp-envelope` — legacy/modern JSON-RPC negotiation decisions
  (`negotiate`), including header mirrors, envelope claims and rejections.
- `comgu-mcp-discovery-cache` — per-listener monotonic exposure cache,
  including the frozen `find`/exec choice and the Desktop placement rules.

## Surfaces

One `SurfaceProfile` table (`src/surface.rs`) owns each surface's
`serverInfo.name`, metadata `resource_name`, instructions, route prefix,
exposure-cache placement and tool set; the listener looks rows up by the shared
`Surface` enum instead of matching per call site.

- **Core** (`/mcp/core/<token>`, `serverInfo.name` `chat-on-steroids-core`,
  metadata `resource_name` `ComGu Core`): exactly six capability tools —
  `read`, `view_image`, `find`, `apply_patch`, `exec_command`, `write_stdin`.
  The v4.1.7 `session` and `agents` feature tools are not registered on the v5
  Core surface: `tools/list` never lists them and `tools/call` answers
  `-32602 Tool <name> not found`. The discovery cache keeps its feature model
  for its own contract, but the server never passes feature switches and never
  exposes feature tools.
- **Desktop** (`/mcp/desktop/<token>`, `serverInfo.name`
  `chat-on-steroids-desktop`, metadata `resource_name` `ComGu Desktop`):
  unchanged. The listener's ChatGPT cache keeps `DesktopPlacement::Disabled`,
  so the Desktop path is admitted and lists no tools until a Desktop driver is
  wired.
- **Gemini combined** (`/mcp/gemini/<token>`, `serverInfo.name`
  `chat-on-steroids-gemini`, metadata `resource_name` `ComGu Gemini`): one
  server that lists the Core capability tools plus the Desktop tools
  (`observe`, `computer`) in v4.1.7 registration order (Core first, then
  Desktop). It has its own monotonic cache constructed with
  `DesktopPlacement::SeparateSurface`, so Desktop tools follow the Desktop
  placement (`screen` for `observe`; `control` or a clipboard permission for
  `computer`) while Core tools follow the Core placement. ChatGPT keeps the
  separate Core and Desktop paths; the combined surface never widens or
  freezes them.

## Surface projection for local control

`RunningServer::surface_projections(capabilities)` and the cloneable
`SurfaceProjectionHandle` (`RunningServer::projection_handle()`) read the
listener's real per-surface exposure caches without widening exposure
(`ExposureCache::snapshot`). Each `SurfaceStateProjection` carries the surface
key (`core`, `desktop`, `gemini`), `serverInfo.name` from the `SurfaceProfile`
row, and the exposed tools with their live guard state (`live: true` only when
the snapshot registered the tool and the current capabilities satisfy its
coarse prerequisite). The Core runtime maps this projection onto the bounded
`tools.state` local-control reply; counts are never hardcoded.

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
   surface calls `ExposureCache::build_for_request` once on that surface's
   cache. The exposed set only widens for the lifetime of the listener; a tool
   whose live permission was switched off stays listed and returns
   `TOOL_DISABLED` with `isError: true`. Rejected and unadmitted requests never
   seed the cache. A fresh listener with every capability on exposes five Core
   tools (`read`, `view_image`, `apply_patch`, `exec_command`, `write_stdin`);
   `find` is the search fallback when command execution is unavailable at
   first discovery and is frozen there. A listener that first discovers with
   search and no command, then enables command execution, widens to all six
   Core tools. The Gemini combined surface exposes those Core tools plus
   `observe` and `computer` when the corresponding Desktop capabilities are on.

`x-request-id` is extracted per request with the v4.1.7 join rule: duplicate
headers fail closed, only the part before the first `/` is kept, trimmed to
1..=100 ASCII alphanumeric/`_`/`-` characters.

## Tool execution boundary

The server owns transport, registration, live guards and JSON-RPC framing.
Core tool execution stays behind `CoreBackend::call(ToolCall)`, which is
invoked only after the tool is registered for this listener and the live guard
passes. `ToolCall` carries the tool, the parsed arguments, the normalized
request id and the live context. The backend still owns operation-time
authorization, root/path checks and execution.

Desktop tool execution stays behind `DesktopBackend::call(DesktopToolCall)`.
The default `UnavailableDesktopBackend` answers every authorized Desktop call
with `TOOL_UNAVAILABLE: <tool> is not available in this native build: no
desktop driver is wired.` (`isError: true`) until the CUA adapter
(`comgu-cua-adapter`) is wired through `McpServer::with_desktop_backend`. The
server does not wire the CUA adapter here.

## Descriptors

`read`, `view_image` and `find` are the exact v4.1.7 descriptors pinned in
`fixtures/pinned-core-descriptors.json`. `apply_patch`, `exec_command` and
`write_stdin` are ported from the v4.1.7 source definitions. `observe` and
`computer` are ported from the v4.1.7 `src/main/mcp/tools-desktop.ts`
definitions (shared argument helpers from `src/main/mcp/kernel.ts`, screenshot
bounds from `src/main/desktop/driver.ts`) and cached once per process. The
Desktop descriptors stay within the v4.1.7 size budgets (`observe` < 3,000
bytes, `computer` < 6,000 bytes, Desktop `tools/list` < 8,500 bytes).

## Deliberately not in this slice

- No real file/terminal implementations beyond the Core backend seam: the
  Core supplies a `CoreBackend`. No Desktop driver or CUA adapter wiring: the
  Desktop seam returns `TOOL_UNAVAILABLE`. No tunnels, providers, OAuth,
  profile/credential loading, TLS, keep-alive or HTTP/2.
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

`tests/loopback.rs` (18 tests) drives the real loopback socket for
initialize/list/call in both protocol eras, tokenized-path rejection,
Host/Origin rejection, Content-Length and chunked body bounds, exposure-cache
monotonicity, the removed `session`/`agents` tools, the Gemini combined
surface, Desktop live guards, live-guard refusal after permission revoke and
re-grant, request-id normalization, `Expect: 100-continue` and shutdown.

`tests/contract.rs` (9 tests) checks the six read-only wire projections against
`native/tests/reference/mcp/readonly-composition/pinned-wire.json`, the
selected Core rows of
`native/tests/reference/mcp/authority/reference-authority.json`, the pinned
`read`/`view_image`/`find` descriptors in
`fixtures/pinned-core-descriptors.json`, the six-tool Core inventory, the
Desktop descriptor projection and size budgets, and the `tools/list` size and
latency report. The pinned capture was recorded from v4.1.7, so the
wire-projection test configures the server version as `4.1.7`; the product
default is `5.0.1-dev.0` and a separate test asserts it never reports the v4
release version.

Measured on local Windows x64 (gnu toolchain, debug build, loopback): Core
six-tool `tools/list` body 9,901 bytes (descriptors 9,818); Desktop
two-descriptor payload 7,554 bytes (Desktop path body 78 bytes because it
lists no tools); Gemini combined eight-tool `tools/list` body 17,457 bytes
(descriptors 17,372); Gemini `tools/list` average 8.61 ms over 50 requests
including TCP connect and SSE framing. The Desktop descriptors are built once
per process (`OnceLock`); no new dependencies were added.
