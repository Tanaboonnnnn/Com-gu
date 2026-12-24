# ComGu v5 Phase 6: approved UTF-8 full-read adapter

This independent fixture now exercises the single Linux implementation in
[`comgu-approved-read::text`](../../../crates/comgu-approved-read/src/text.rs);
the fixture library only re-exports it. The native module is not wired to a
runtime or public tool. It takes a **trusted, already approved** `comgu_approved_read::ApprovedRoot` and a configured lowercase virtual root alias. It has no constructor that opens a caller-supplied filesystem root, no directory traversal/list API, no file writes, commands, provider, tool registry/MCP dispatch or network. All filesystem access for read requests is delegated to the existing descriptor-relative primitive. Fixtures write only their own disposable test inputs.

## Exact source and measured subset

- Reference [v4.1.7, commit 11bcbf23d30b2332483e78bbcd29b3be6cebdbb6](https://github.com/Tanaboonnnnn/Com-gu/tree/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6), [root aliases/virtual paths](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/sandbox.ts#L325-L386), [UTF-8/line backend](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/codex/read-backend.ts#L234-L370), [numbered formatting](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/tools-core.ts#L2200-L2263). Actual v4 defaults are 256 KiB per file and 512 KiB limit; old range streaming and aggregate response handling are separate.
- The read-only adapter uses a literal `/<the-one-alias>/relative/file`, preserving v4's ASCII case-insensitive alias lookup and configured spelling in the output. It never tries a native path, another alias, implicit base, decoded path, glob, normalized empty/dot/parent segments, backslash, or control characters. Reserved `skills` is not an approved file root alias in this slice. Linux FD lookup remains beneath the opened root, with no symbolic link, cross-mount, raw OS pathname reopening fallback, or multiply linked/special-file content allowed by the primitive. A virtual path is only returned on successful read; diagnostic class/Display/Debug and structural response Debug redact all actual paths/payloads.
- Seven small full-text v4 projections were captured by executing pinned `resolvePath` and its regular-file `readTextFile` Node filesystem backend directly against owned temporary files (no MCP listener, shell backend, model/API or network). Real source bytes were literal fixture strings, not private files; installed lock/guard used. `v4-read.json` SHA-256 `a83d8e397852e9a131d979bbe3c12d15f44729c61d474b147e6767d95c603585`. It records exact byte counts, first/last/total lines and normalized decoded text for ASCII, CRLF and trailing CR, blank lines, Thai/Unicode with UTF-8 BOM, no final newline, empty bytes and BOM-only. Test projection generates numbered rows from the pinned formatter rule for small, full results; the v4 MCP formatter itself was not executed. All seven are compared to actual Linux FD reads.
- Uses the already reviewed [approved-read FD primitive](../../../crates/comgu-approved-read/README.md). Its exact source and manifest match the accepted dd8ffee revision and the copy reviewed for this fixture. No primitive code is duplicated or widened.

## Limits and deliberately incompatible outside the subset

The request chooses a whole-file raw input cap of 1..=512 KiB (256 KiB default). The full file must fit the descriptor read limit **and** all decoded and numbered text budgets including newline/line-number overhead. No partial data or guessed offset is returned on any overflow. Unlike v4, this slice does not allow an over-budget first numbered line, streaming a slice from a larger file, or partial/truncated response. It is deliberately UTF-8 only; rejects UTF-16, invalid UTF-8, unsupported control bytes/repeated BOM, known v4 image extensions and files the primitive cannot safely open. Does not offer v4 directory/image/binary metadata, batches, line range parameters, error strings, file times, hashes, rich headers, aggregate serialized RPC budget or exact full wire shape. Later adapters must clearly refuse unsupported arguments; never drop the requested range and read the full file silently. Do not quote these boundaries as complete parity.

The real host must provide and recheck authorization, role and root identity/revocation epoch at admission and before delivery; enqueue on bounded workers off the UI thread and enforce aggregate memory/output and cancellation independently. A descriptor can outlive rename/revocation; it alone is not a current grant. No immutable content snapshot, operation cancellation, ownership lifecycle, Windows/macOS or cross-platform behavior is asserted. Current 1 MiB lower-layer cap does not replace higher-level request/response bounds. No release gate added.

## Verification

- RED: all 5 adapter tests failed against the stub. GREEN: all 5 real Linux x64 descriptor I/O tests passed, including 7 reference projections, path/alias and regular-file checks, redaction, binary/encoding refusal, and unnumbered/numbered byte accounting. Rust 1.100.1; fmt/clippy clean. Other architectures, older kernels and actual Rust 1.85 compile **NOT_RUN**.
- Re-captured v4 artifacts reproduce byte-for-byte. Cargo lock pinned to the reviewed primitive's Rustix line. Dependency inventory verifies cached archives, including all libraries used by the local Linux x64 build. Non-Linux conditional archives absent from the cache are explicitly NOT_RUN. This is not distribution/license clearance. Offline cargo-audit against local RustSec commit `6fe4086e32f60eab01f048dee05c271c9b681994` (1,667 advisories; without fetching or registry yanked checks) reported no advisories; this is not a guarantee of absence of vulnerabilities. The tracked checksum manifest covers the reference source only; no build/test cache is included. Run the owned-fixture tests and any v4 recapture with a private disposable TMPDIR only.

~~~sh
python3 capture-file.py /path/to/pinned-repo /path/to/matching-v4-node-deps > v4-recapture.json
cmp v4-read.json v4-recapture.json
python3 project-fixtures.py --check
mkdir -p .owned-tmp
TMPDIR="$PWD/.owned-tmp" cargo test --offline --locked --all-targets
cargo fmt --package comgu-approved-read-text --check
cargo clippy --offline --locked --all-targets -- -D warnings
~~~

The separately checked [inclusive line range extension](RANGE.md) uses the
same descriptor, virtual alias, raw/rendered byte budgets and existing scope.
It compares 11 selected pinned v4 backend cases and refuses three known
legacy partial/oversize cases. It is not production MCP range or streaming
parity. The full-read fixtures are retained.
