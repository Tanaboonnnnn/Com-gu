# ComGu v5: bounded Tailscale Serve observation adapter

Standalone **Phase 10 passive compatibility candidate**, not a runtime integration or provider tool. Input is provided JSON bytes and one exact guided Tailscale issuer plus the selected local port. The output remains bound to that exact route/port and supplies typed evidence to the sibling [provider classifier](../provider-classification/README.md). It never reads Tailscale status, launches a program, opens a URL, binds a port, edits LocalAPI/Serve/Funnel, moves an old profile, verifies a public route, creates a cookie/token, requests user approval or grants access to any MCP method. The sibling dependency is read-only; this candidate does not modify it.

## Pinned source and intentional safe subset

Reference: [ComGu v4.1.7 commit 11bcbf23d30b2332483e78bbcd29b3be6cebdbb6](https://github.com/Tanaboonnnnn/Com-gu/tree/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6).
- [Dedicated inspection](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/gemini-route.ts#L70-L113) and [shared mapping](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/gemini-path.ts#L20-L127) separately examine TCP, Web, AllowFunnel and foreground entries. This adapter preserves those distinctions, including incomplete TCP/Web/Allow-only occupancy, private mappings, exact shared mounts, duplicate-frame conflicts and unrelated local-port references in a loopback TCP/Web target. An unknown readback is **not** an empty map. The only explicit blank-map synthetic cases are trusted `null` and the supported all-empty configuration.
- The owner supplies a previously selected guided issuer. The classifier verifies exact canonical `https://node.tailnet.ts.net/comgu`, dedicated port 8443 or 10000 before parsing. The adapter retains that issuer and port; projected evidence cannot be separately reused for another route. Legacy bare HTTPS remains classified by the sibling but is outside this converter. Even exact matching maps only produce *NeedsVerification*, never owner/proof status or reachability.
- This implementation intentionally accepts a conservative subset rather than guessing unknown Tailscale extensions. Rejects unsupported properties, nonempty Services, unexpected nesting, duplicate decoded JSON keys (including alternate escape spellings), array-to-struct shorthand and nested nulls, ambiguous mount aliases, unsupported address/forward forms, malformed proxies/hosts/ports, and unsupported/empty handler records. Ordinary validated trailing slashes remain literal, not silently rewritten; single exact shared-mount names are passed to the classifier. A valid map at an unrelated port may still be blocked if it references the selected local port. When a raw v4 input would allow a non-loopback unrelated target or unknown TCP property, this converter deliberately returns unavailable rather than losing ambiguity. Multiple simultaneous conflicts may get a different diagnostic reason than v4 evaluation order; this conveys no access.
- Limits: 1 MiB before parsing, from [the old Serve diagnostic collection maxBuffer](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/gemini-route.ts#L51-L60), plus a conservative candidate limit of 256 entries per dynamic map with fixed structured depth. JSON errors are reduced to a static variant and expose no raw config/address/proxy text. An over-limit or rejected document must be displayed as unavailable; do not substitute an empty snapshot, including before retries.

## Runtime integration still required

Only a trusted local host adapter may supply observed bytes, current matching node/Funnel permissions, local port/owner state and scope authorization. The observer has no freshness, sequence, host identity or provider lease powers of its own. Copied/serialized map bytes, same route shape, and a fresh parse are not proof or permission. Explicit Stop still belongs to the live provider owner and must inhibit reopening; this code neither reads nor changes it. Real proof/consent, zrok2, third-party API/tunnel use, publication, process ownership, native paths, rollback, connect/disconnect effects, release and platform validation were **NOT_RUN**.

## Verification and pin

RED before implementation: 7 positive/bounds tests failed against the stub. The additional strict-object regression also failed with normal derived serde defaults before the explicit JSON object guards. GREEN after fixes: **10/10 synthetic Rust tests**, Linux x64 Rust 1.100.1, offline fmt and clippy clean. No network was used in this adapter task. Minimum declared 1.85 and other platforms were not run.

`serde=1.0.228`, `serde_json=1.0.157`, patched URL parser `2.5.9` inherited from the reviewed sibling; no unpinned runtime sources. Offline RustSec scan against database `6fe4086e32f60eab01f048dee05c271c9b681994` (2026-12-20, 1,667 loaded advisories; `--no-fetch --no-yanked`) reported no advisories for this lock. The 41 verified registry archive/license rows audit local inputs, not distribution clearance. Future release packaging needs the complete corresponding notices and actual installed footprint measurements.

~~~sh
cargo fmt --all --check
cargo test --offline --locked --all-targets
cargo clippy --offline --locked --all-targets -- -D warnings
cargo audit --no-fetch --no-yanked --db /path/to/trusted-local-advisory-db
~~~

Copy only SHA256SUMS allowlist plus manifest. Do not copy target or copied Cargo caches. The sibling provider classifier at the patched pin is required for these source/build tests.
