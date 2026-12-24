# ComGu native MCP route admission: isolated Rust candidate

Uses the established `subtle::ConstantTimeEq` on equal-length credentials to select the exact Core, Desktop or Gemini combined route (and whether it is the protected-resource metadata route). No socket, HTTP parser, profile reader, credential generator, renderer, commands, provider, telemetry, or v4 process. This **only** decides whether the path matches the configured lane.

`RouteCredentials::new(core, desktop, gemini)` accepts three independent 43-byte base64url tokens and admits `/mcp/core/<core>`, `/mcp/desktop/<desktop>` and `/mcp/gemini/<gemini>` (plus each surface's `/.well-known/oauth-protected-resource` metadata path). `RouteCredentials::from_pair(core, desktop)` builds the two-surface matcher for a recovered v4.1.7 record, which predates the Gemini combined route: it admits Core and Desktop only and never admits `/mcp/gemini/...`.

## Observed reference and scope

Pinned [ComGu v4.1.7 commit 11bcbf23d30b2332483e78bbcd29b3be6cebdbb6](https://github.com/Tanaboonnnnn/Com-gu/tree/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6):
- [Separate persisted credentials](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/credential.ts) are distinct strings of 43 base64url-alphabet bytes. The candidate consumes configured independent values, preserving this format without changing, rotating, logging, printing, or encoding them. The Gemini combined route is a third independent token on the same listener; it is not part of the recovered v4.1.7 pair.
- [The server routes exact MCP and protected-resource path spellings before serving](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/server.ts#L336-L410). The transport separates the first literal query delimiter and compares the raw path. Here the API deliberately accepts **only the path component**; the eventual HTTP entry must validate request-target form and split the raw target before this call, with no URL-decoding, rewriting, or path canonicalization. A full URL or path passed here with an unseparated query is outside the API contract. Bare, missing-secret, wrong-surface, extra-segment, malformed, encoded-alternate or otherwise unmatched paths get the same `Err(NotFound)`; map it to baseline HTTP 404 / `{"error":"not_found"}`, without echoing user input. Property/memory timing is not inferred for the full path, shape filter, network, or process.
- The existing [authority fixture](../authority-fixtures/reference-authority.json) contains 26 v4 loopback synthetic observations, SHA-256 `16e86e065e521bca7a2c2dbf253fadc82054756dc1ee0f3d024fa2cf78de868d`. This candidate implements **only** the credential-shape/independence and route selection obligations derived from its credential, correctly scoped MCP/metadata, and normal missing/cross-surface denial cases. Its separate synthetic tests are safe pure decisions, not another execution of the 26 v4 observations and not 26 v5 tests.

## Required integration behavior

The server still owns Host/Origin and trust boundaries, exact HTTP response body/headers/status, path-derived metadata construction *after* admission, correct per-surface tool routing, MCP bodies, permission/grant refresh, and security policy. A matched metadata path must only reach that metadata handler, never issue general MCP authority. An admitted Core path must not establish Desktop or Gemini authority, or vice versa. Only separately configured and authorized policy may support explicit Linux Desktop-on-Core sharing. The resulting proof is per-request, not a generationally valid session grant: do not cache or replay it across requests or trust it after a profile/permission change. If new state requires reauthorization, perform that at the point of execution.

Repeat the accepted/read, wrong/missing-scope, cached-discovery-after-revocation and restart cases against an actual v5 listener before any parity claim. Persistence/reuse of profile credentials after restart, metadata response content, tool scopes and separate authorization decisions, live permission checks, same-tunnel behavior, browser/OAuth/privacy controls, external providers and any v5 network/desktop case remain **NOT_RUN** here. No R/W policy, tokens at rest, memory-zeroization guarantees, old-profile migration, threat assessment or OS claims are added by this candidate. Never log raw path bytes or format the inbound URL anywhere in the caller.

## Package and reproducibility

One Rust dependency, [subtle 2.6.1](https://crates.io/crates/subtle/2.6.1), no default features or transitive runtime dependencies. Loaded offline from the existing Cargo cache; the archive digest equals the registry/Cargo.lock checksum `13c2bddecc57b384dee18652358fb23172facb8a2c51ccc10d74c157bdea3292`. BSD-3-Clause, packaged license copied **verbatim** under THIRD_PARTY_NOTICES.txt. Include the full notice with future redistributed binaries and retain the version pin. No new dependency fetch, timing benchmark, or custom crypto. The integration team must fold this exact pin into the workspace lock file if adopted.

~~~sh
cargo fmt --all --check
cargo test --offline --locked --all-targets
cargo clippy --offline --locked --all-targets -- -D warnings
cargo tree --offline --locked
~~~

5/5 pure tests on local Linux x64 using Rust 1.100.1, pinned package format verified. No minimum-version or platform matrix tests. Keep the publishable allowlist from SHA256SUMS, plus the manifest itself; exclude build and package caches.
