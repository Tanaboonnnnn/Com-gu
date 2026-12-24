# ComGu v5 Phase 6: approved-descriptor line ranges

Read-only Linux candidate, not an installed service or MCP API. This fixture exercises
the full/range formatter from the [native approved-read crate](../../../crates/comgu-approved-read/src/text.rs)
through a thin re-export; there is no second formatter implementation. Alias resolution, supported encodings, path and file type validation, and the descriptor primitive are unchanged. No caller-supplied host root, native path reopening, follow-symlink fallback, byte seek, file write, process or network operation.

## Exact observed subset

- v4.1.7 pin: [11bcbf23d30b2332483e78bbcd29b3be6cebdbb6](https://github.com/Tanaboonnnnn/Com-gu/tree/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6). The public [read args](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/tools-core.ts#L304-L329) use [1 through 100,000,000 integer bounds](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/kernel.ts#L824-L825). These are **1-based line offsets**, inclusive, not file-byte offsets. Omitted start is 1 and omitted end is EOF. Inversion, zero and above-schema values return a redacted range error; no I/O occurs for those invalid ranges.
- The authorized file is bounded before any range projection with the same approved descriptor's `read_bounded(relative, max)`. Decoding still validates the entire bounded UTF-8 snapshot before selecting rows. Line counting remains within the original cap. Source proof: [tagged backend](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/codex/read-backend.ts#L243-L371) and [pinned range tests](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/test/read-backend.test.ts#L64-L106).
- Eleven exact results cover inclusive 5–7, omitted endpoints, exact EOF, past EOF and empty files, real blank logical rows, UTF-8 Thai/CJK/emoji with BOM and CRLF, final CR without LF, and a selected row starting with an embedded BOM. The v4 byte charge is decoded row length in UTF-8 + 1, before stripping any selection-leading BOM. The numbered representation keeps original line numbers. Empty selection has `last_line = first_line - 1`; it is not an empty logical row. `has_more` only means rows exist beyond the requested range. Returned metadata are bounded-file observations, not a continuation credential.
- `v4-range.json` is a direct execution of tagged v4 `resolvePath` + `readTextFile` over synthetic disposable files (no MCP listener, no production profile/config). Lockfile match and installed packages checked; outbound fetch guard enabled and asserted exercised. `project-range.py` projects the numbered rows from captured data by the [tagged formatter rule](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/tools-core.ts#L2242-L2266); the v4 formatter/whole wire was **not** executed. `fixtures/v4-read.tsv` is the prior audited full-read golden, unchanged, included to catch regressions.
- The existing [approved-read primitive](https://github.com/Tanaboonnnnn/Com-gu/tree/dd8ffee5d259ea6dd14c8bbce40a9ebfae1554b5/native/crates/comgu-approved-read) and Cargo lock are byte-identical to the previously reviewed test snapshot. In any integration use the existing workspace crate; do not vendor an additional production copy. No new dependencies or license claims; dependency inventory inherited and Linux cached archives pinned.

## Where v4 and this slice deliberately differ

The **same** 256 KiB default / 512 KiB maximum caps apply to raw input, charged decoded selection and rendered selection. v4 normally streams requested lines even when the file exceeds the caller's output budget; its raw backend and final formatter use separate limits. It can return a partial page or one rendered first row larger than `max_bytes`. This candidate instead returns only redacted `TooLarge`, with no partial page, next offset or fallback. Three explicit differences in the frozen evidence:

| Case | Tagged v4 backend / formatter projection | Native |
|---|---|---|
| 16 raw bytes, range 1–1 and max 4 | Returns `a` (2 charged bytes), more follows | TooLarge: original descriptor input cap |
| 2 raw bytes, range 1–1 and max 2 | Returns `x` (2 charged), formats a 3-byte first row | TooLarge: numbered cap |
| 12 blank rows and max 12 | Backend returns all 12. Formatter projection fits through line 4, then truncates | TooLarge: numbered cap |

No beyond-cap streaming, raw byte offsets, actual MCP dispatch, live authorization/caller principal, multiroot/glob resolution, large-log unknown-total path, UTF-16/media/directory handling, aggregate serialized response budget, or cross-platform parity. Scope owner still revalidates current authorization before read and at delivery; possession of a contained descriptor is not a live grant or immutable snapshot. A production integration must apply any narrower workspace-grant budget and refuse unsupported shape rather than silently broaden or ignore a range. No new release gate.

## Verification and reproduction

Local Linux x86-64, Rust 1.100.1: **PASS** 9/9 adapter tests (prior full reads plus ranges), fmt and Clippy with warnings fatal. RED four new tests failed with intentional stub while all five existing tests passed. Actual comparisons include eleven tagged cases, three deliberate policy refusals, and inverted/out-of-domain offsets and root/redaction checks. `NOT_RUN` production/live MCP, other hosts, older kernels, 1.85 compilation and general beyond-cap streaming.

~~~sh
python3 capture-range.py /path/to/pinned-legacy-repo /path/to/matching-v4-node-deps > v4-recapture.json
cmp v4-range.json v4-recapture.json
python3 project-range.py --check
mkdir -p .owned-tmp
TMPDIR="$PWD/.owned-tmp" cargo test --offline --locked --all-targets
cargo fmt --package comgu-approved-read-text --check
cargo clippy --offline --locked --all-targets -- -D warnings
~~~

Export only the manifest allowlist plus the manifest, not local Cargo/test caches.
