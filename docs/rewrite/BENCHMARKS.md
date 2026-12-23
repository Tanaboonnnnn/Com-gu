# Benchmark protocol

No full-product or comparable v4/v5 runtime numbers yet. Compare exact v4.1.7 and same-machine v5 builds with
fresh process-cold and reused process-warm runs. Use controlled synthetic files
and an inert GUI fixture. Measure user-visible ready/first frame separately,
process-tree CPU and RSS/PSS/working set, peaks, queue pressure, active/idle
driver, true on-disk footprint and installer download. Report hardware, OS,
display server, build mode, sample counts, median, p95, timeouts and failures.

Engineering targets (not results): full installed <100 MB, Core idle RAM <30 MB,
Core cold start <500 ms, idle CPU near zero, no idle CUA process and no orphan or
duplicate jobs. Report achieved components separately and do not trim security
or state compatibility to hit a number.


For a later Windows Tauri desktop benchmark, use a dedicated disposable
WebView2 user data directory and account for its browser, renderer, GPU and
other helper group together with the application. Confirm the group has exited
before each cold sample. This follows the
[WebView2 process model](https://learn.microsoft.com/microsoft-edge/webview2/concepts/process-model).
Report Core-only separately. Keep the Windows prerequisite, any separate
download or optional bundled WebView2 installer, and application-installed
bytes distinct; [Tauri's modes](https://v2.tauri.app/distribute/windows-installer/)
are alternatives, not chosen packaging policy.

The preliminary [Linux CLI harness](../../scripts/rewrite/cli-readiness/README.md)
requires an isolated declared runner and checksum-admitted, read-only build
files. It passed synthetic subprocess tests. Actual product timings, PSS and
CPU remain NOT_RUN locally; the host denies the Unix socket preflight.

## Developer owner measurement, 2026-12-21

**Fixture only, not a product benchmark.** The exact independently reviewed
[Linux developer-owner source](https://github.com/Tanaboonnnnn/Com-gu/commit/4ed684f20005d03d2e7deeb7881c4de109dcd7e6)
was built with official Rust/Cargo 1.100.1 using its pinned lock and default
`--release` profile offline. The dynamically linked, unstripped ELF was
1,162,312 bytes, SHA-256
`b1130f7263f43772e5b9923353ab3f99e17f3ea290526f786ef03c79ecdf08c1`.
It contains neither Desktop/WebView nor filesystem/Terminal/Computer Use or
provider integrations. This is not a downloadable product binary.

Hardware/environment as reported by the development runner: Linux x64,
Debian 13, kernel 6.18.64, AMD EPYC 9V74 host model, nine exposed logical
CPUs, and 10,206,448 kB via host procfs MemTotal (not an effective memory
limit). Twenty separate synthetic configure/start/pair-status/stop lifecycles
succeeded. Each `configure` ran before measurement; the program was repeated
without flushing filesystem caches. No cold-install or cold-cache claim.

| Developer fixture metric | Median | p95 (nearest rank) |
| --- | ---: | ---: |
| New owner spawn through ready | 2.547 ms | 5.111 ms |
| Probe through verified status and owned helper completion | 15.981 ms | 21.826 ms |
| Stop request through confirmed owner reap | 1.653 ms | 3.093 ms |
| Owner idle PSS immediately before work | 924 KiB | 944 KiB |
| Owner idle RSS immediately before work | 1,620 KiB | 1,640 KiB |

The owner showed two threads and no CPU tick increase across twenty separate
pre-probe windows (approximately 250 ms each; kernel accounting granularity
10 ms). This is not sustained 0% idle CPU evidence or peak RAM; memory
observations are owner-only, excluding the helper, launcher, OS cache and any
Desktop runtime. Samples, sizes and SHA are kept in the
[raw fixture result](benchmarks/developer-owner-linux-x64.json).
No v4 comparison, native GUI/migration/installer result or product target
attainment is inferred.

## Native v5 loopback latency bench, 2026-12-23

**Fixture only, not a product or v4 comparison.** `native/crates/comgu-bench`
(see its README for the harness contract) drives the release-built native Core
MCP listener over real loopback sockets against a disposable 204-file approved
root (1 KiB and 64 KiB text files, a small PNG, a patch target and ten
directories of twenty files), the wired `NativeCoreBackend` + `JobRuntime`, the
direct File engine and `JobStore`, and the CLI process start against an
in-process authenticated control endpoint.

Environment: Windows x64 device, rustc 1.97.1 (`x86_64-pc-windows-gnu`), default
workspace `--release` profile with no profile or linker changes, HDD-backed D:
workspace. Sampling: `comgu-bench --runs 50 --warmup 3`, timer from request
write to complete response read (plus first-body-byte TTFB), fixture setup
excluded. The machine is shared with other lanes' cargo builds and disk
activity, so tail latencies are noisy; medians and observed minima are more
representative than p95. Baseline is the tree at `44e41f9` before the
optimization commits; **After** is head `c8e49a0` (rebased on `0a51ce4`). The
baseline Core surface still listed the v4.1.7 `session` and `agents` feature
tools (8 tools); upstream later removed them, so the v5 Core surface now lists
six (read, view_image, find, apply_patch, exec_command, write_stdin). The
`engine_*` scenarios were added to the harness after the baseline capture and
have no baseline column.

The harness client sends `Connection: keep-alive`; the baseline server always
closed after one response, while the optimized server reuses the connection.
"After (reused)" is the default `connection=auto` run; "After (fresh)" is
`--fresh`, which forces one connection per request and so compares the
server-side hot paths alone.

| Scenario | Baseline median ms | Baseline p95 ms | After (reused) median ms | After (reused) p95 ms | After (reused) min ms | After (fresh) median ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| initialize | 1.348 | 1.803 | 0.122 | 0.179 | 0.087 | 1.426 |
| tools/list | 2.012 | 2.497 | 0.167 | 0.339 | 0.090 | 1.560 |
| tools/list (modern) | 2.048 | 2.696 | 0.160 | 0.281 | 0.102 | 1.395 |
| read 1 KiB | 3.726 | 4.492 | 1.763 | 2.577 | 1.170 | 3.051 |
| read 64 KiB | 5.939 | 7.237 | 2.992 | 13.330 | 1.982 | 4.457 |
| find (name) | 5.203 | 7.219 | 3.273 | 4.372 | 2.313 | 4.934 |
| find (content) | 79.628 | 109.650 | 20.142 | 24.051 | 17.974 | 29.275 |
| exec_command | not_wired | — | not_wired | — | — | not_wired |
| view_image | not_wired | — | not_wired | — | — | not_wired |
| apply_patch | not_wired | — | not_wired | — | — | not_wired |
| engine metadata 1 KiB | — | — | 1.224 | 2.667 | 0.777 | 1.699 |
| engine read 1 KiB | — | — | 1.066 | 1.601 | 0.711 | 2.002 |
| engine read 64 KiB | — | — | 1.616 | 2.434 | 0.948 | 2.618 |
| engine find (name) | — | — | 3.505 | 4.808 | 2.176 | 5.223 |
| engine find (content) | — | — | 22.056 | 26.402 | 18.547 | 27.885 |
| job_submit | 235.201 | 343.983 | 204.282 | 616.971 | 96.858 | 86.408 |
| job_status | 0.084 | 0.150 | 0.079 | 0.108 | 0.075 | 0.105 |
| job_list | 0.422 | 0.524 | 0.629 | 0.862 | 0.324 | 0.716 |
| cli_version | 36.059 | 92.834 | 31.711 | 40.754 | 27.668 | 30.267 |
| cli_status | 36.629 | 60.517 | 30.127 | 38.940 | 27.056 | 31.708 |

`exec_command`, `view_image` and `apply_patch` remain honestly `not_wired`:
`NativeCoreBackend` answers `TOOL_UNAVAILABLE` because no process, image or
patch engine is wired on this head (`write_stdin` is likewise not wired and has
no bench scenario). So `exec start < 50 ms` and `view_image < 5 ms` are NOT_RUN,
not met or missed.

Against the budgets: `tools/list < 1 ms` and `find < 25 ms` (name and content)
are met on a reused MCP connection; `read < 2 ms` is met for the 1 KiB read
(1.76 ms median, 1.17 ms min) but not for the 64 KiB read (2.99 ms) or any
fresh-connection sample. Repeated runs on the same machine varied by roughly
2–6x on contended runs (for example `read_1k` medians 1.76–5.67 ms and
`find_content` medians 20–44 ms), consistent with HDD and cargo-build
interference rather than a code change. `job_submit` is fsync-dominated on HDD:
a probe measured `DELETE`+`EXTRA` ≈360 ms, `DELETE`+`FULL` ≈274 ms,
`DELETE`+`NORMAL` ≈193 ms, `WAL`+`FULL` ≈69 ms and `WAL`+`NORMAL` ≈0.03 ms, but
the jobs store deliberately keeps its documented `journal_mode=DELETE`,
`synchronous=EXTRA` rollback-journal durability contract (and `-wal`/`-shm`
sidecar rejection plus the reader-lock poison test that depends on it). No WAL
switch was made; remaining `job_submit` cost is the durable fsync.

CLI `version`/`status` did not reach the `< 20 ms` target on this machine:
medians were 28–52 ms and the best observed minimum was 22.3 ms across runs
while cargo builds were active. A paired process-spawn floor check on the same
machine measured a minimal Rust no-op binary at 44.68 ms median (35 ms min), a
14 KB gcc hello binary at 50.63 ms (27.5 ms min), `cmd /c exit` at 71 ms and
`comgu-v5-cli-foundation version` at 43.26 ms (33.9 ms min): process creation
alone exceeds 20 ms here, so the CLI is already near the OS floor and a quiet
reference runner is required to judge the target. No CLI code path was
responsibly removable to close the gap.

### What changed

- **MCP listener (`comgu-mcp-server`)**: opt-in HTTP/1.1 keep-alive (only when
  the request carries a single `Connection: keep-alive`; otherwise the previous
  one-request-per-connection `Connection: close` behavior is unchanged),
  single-write responses for bodies up to 16 KiB, preallocated direct JSON
  serialization for JSON-RPC results and tool outcomes, cached `initialize` and
  `tools/list` responses keyed by surface, exposure snapshot and modern flag
  (all three surfaces, including the Gemini combined surface), precomputed
  per-surface `serverInfo`, `OnceLock`-cached Core descriptors, and a
  single-`x-request-id` header fast path.
- **Files engine and read backend**: `read` opens the file and validates the
  handle instead of a separate metadata call (falling back only for
  non-regular entries), the read result is rendered once with preallocated
  numbering, path containment checks use component iterators, content search
  precomputes lowercase excludes/query with ASCII fast paths and scans
  candidate files with up to four scoped workers (bounded by the existing file
  and time limits, deterministic ordered merge).
- **Jobs store**: removed the O(n) `SELECT COUNT(*)` from `submit`, using the
  monotonic sequence for the capacity check.

### Binary size and dependency weight

- `comgu-v5-cli-foundation.exe` release binary: **2,070,814 bytes**, unchanged
  from baseline to head. A stripped trial reached ~1.35 MB but was not adopted,
  because the workspace `[profile.release]` stays unchanged so the Linux Core
  link-only job's `readelf -sW` check for `configure_run`/`configure_home`
  symbols still passes.
- Workspace has 28 members (`comgu-bench` added); `native/Cargo.lock` gains only
  the `comgu-bench` package entry — no new third-party crates. The bench crate
  is `publish = false` and depends only on existing workspace crates and
  `serde_json`. The rusqlite `cache` feature was deliberately not enabled (it
  would add `hashlink`/`hashbrown`).
- `cargo tree -p comgu-cli --locked --edges normal` resolves 7 workspace crates
  (comgu-cli, comgu-local-control, comgu-profile, comgu-windows-owner-fs,
  comgu-runtime-owner, comgu-core-mcp-envelope, comgu-mcp-discovery-cache) and
  20 third-party crate names (21 resolved versions, two `windows-link`
  versions); the heavyweights are `tokio`, `serde`/`serde_json`, `windows-sys`,
  `zeroize` and `subtle`.
- Release `.rlib` sizes after the change (`release/deps`, where two hashes are
  the bench/CLI feature variants): `comgu-mcp-server` 1.57–1.67 MB,
  `comgu-files` 0.95 MB, `comgu-runtime-owner` 0.85 MB, `comgu-jobs` 0.69 MB,
  `comgu-core-backend` 0.41 MB, `comgu-local-control` 0.40 MB,
  `comgu-windows-owner-fs` 1.99 MB, `comgu-core-mcp-envelope` 0.11 MB,
  `comgu-mcp-discovery-cache` 0.07 MB, `comgu-profile` 0.04 MB,
  `comgu-core-mcp-admission` 0.03 MB.

### Remaining gaps

- `exec_command`, `write_stdin`, `view_image` and `apply_patch` have no engine
  wired on this head (`TOOL_UNAVAILABLE`); Desktop tools `observe`/`computer`
  still use the `UnavailableDesktopBackend` seam in the MCP server even though
  the `comgu-cua-driver` crate has landed. No latency claim can be made for
  them until those lanes wire their engines.
- A clean, quiet reference machine is still needed to confirm the `< 2 ms` read
  and `< 20 ms` CLI targets outside build contention; on this machine both are
  bounded by HDD and OS process creation respectively.
