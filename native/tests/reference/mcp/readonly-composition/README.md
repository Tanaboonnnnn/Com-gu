# ComGu Phase 5: read-only MCP wire composition fixture

**Test-only**, framework-independent HTTP/1.1 composition of the reviewed Rust [route admission](../../../../crates/comgu-mcp-admission/README.md), [protocol envelope](../../../../crates/comgu-mcp-envelope/README.md), and [discovery cache](../../../../crates/comgu-mcp-discovery/README.md) siblings. No production listener, real credentials, accounts, tools/call, subprocess, file tool calls, live GUI, provider I/O, or external connections. The package has an integration-test target only. The real sockets below are one bounded client/server pair at a time on ephemeral IPv4 loopback with per-operation read/write timeouts; they do not implement a listener-wide deadline.

## Pinned transport and comparison

Reference: [ComGu v4.1.7 commit 11bcbf23d30b2332483e78bbcd29b3be6cebdbb6](https://github.com/Tanaboonnnnn/Com-gu/tree/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6). The v4 [routed default stateless MCP factory](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/server.ts#L336-L351) and [loopback wire tests](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/test/mcp.test.ts#L62-L143) anchor the request shapes. The reference probe archived selected pinned files, checked the exact v4 package lock and installed versions, and ran the original v4 loopback listener under an isolated synthetic HOME/XDG/TMP with the pinned loopback-only fetch guard (loading verified with a non-network data URL). The exact reference capture reproduced byte-for-byte, SHA-256 `c7b69efc1ad742cb490ebc6945fe4646fa10104ff9163bf12d5209ee6d60acdf`.

| Selected v4 cases | Observed response with standard test Accept |
| --- | --- |
| Legacy Core/Desktop initialize and tools/list | HTTP 200, `text/event-stream`, exactly one `event: message` and one JSON-RPC result frame |
| Modern 2026-07-28 Core/Desktop tools/list | HTTP 200, `application/json`, exact known metadata key for server identity, `resultType=complete`, `ttlMs=0`, `cacheScope=private` |

All six echoed the selected IDs and omitted MCP session id and SSE event id. The read-only Core fixture advertised `read`, `view_image`, and `find` in registration order. Desktop deliberately had no driver in this case and listed no tools. A receiver should not generalize these media decisions to arbitrary Accept headers or unsupported transport flows.

The Rust fixture gets route/surface/purpose from the reviewed admission candidate, version/id/reply class from the reviewed envelope and names/order from the reviewed cache. It does not use the v4 executable to reply. **Full tool descriptor values for those names are fixture data captured once from v4**, not generated Rust definitions; if the cache ever returns a name with no pinned fixture, the harness refuses. The composed encoder independently sets framing and tested metadata. Initialize instruction **presence** is compared only; the fixture emits an obvious synthetic instruction, not v4's real generated text. The verified descriptors were obtained from the pinned default read-only configuration and contain no data returned by any tool invocation.

## Bounded and deliberately not production

- Reads one bounded (8 KiB headers / 64 KiB body) Content-Length request stream; admits exact synthetic Core/Desktop path credential first before building/discovering. Only POST initialize and tools/list, fixture Host, no Origin and no transfer encoding. Wrong lane or an out-of-scope metadata request cannot alter the cache. Public OAuth metadata remains out of scope here; the real v4 server **can** serve that route. Parsing and test error bodies are not additional public wire contracts.
- Responses intentionally use Content-Length and one-shot TCP close, so production transfer encoding/chunked fragmentation, long-lived SSE, content negotiation for other header combinations, HTTP GET/DELETE, sessions, metadata endpoints, auth/permissions, rate limiting, in-flight cancellation, authentic clients, v5-generated schemas, full config scope and system integration remain **NOT_RUN**. Exercise of TCP loopback in a test process is not a delivered v5 MCP listener, live parity, or assurance of network-security behavior. No release gate added.
- Synthetic tokens are compile-time fixture patterns in test code; neither the reference report nor test results record a URL carrying a user token, private folder or live account.

## Reproducible checks

~~~sh
python3 capture-transport.py /path/to/pinned-v4-git /path/to/matching-v4-node-dependencies > observed.json
cmp pinned-wire.json observed.json
cargo fmt --all --check
cargo test --offline --locked --all-targets
cargo clippy --offline --locked --all-targets -- -D warnings
cargo audit --no-fetch --no-yanked --db /path/to/pinned-local-RustSec-db
~~~

RED: initial four I/O/integration tests failed against the framing stub. GREEN on Linux x64 (Node 24.24.0, Rust 1.100.1): **5/5** Rust integration tests, six selected v4 projections matched in each of fragmented partial-read/partial-write and **real IPv4 loopback** paths. Additional controls enforce ordinary cross-lane/unsupported method not entering discovery, one raw query split, mismatch and body/framing bounds. RustSec no advisories on this lock with local advisory DB commit `6fe4086e32f60eab01f048dee05c271c9b681994` dated 2026-12-20 (1,667 advisories; no yanked check); current lockfile test only, not distribution/license clearance. All registry archive hashes and declared license metadata inventoried. Keep only SHA256SUMS allowlist + manifest, not local caches or build outputs.
