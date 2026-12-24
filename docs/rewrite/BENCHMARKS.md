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
root (1 KiB and 64 KiB text files, a 1x1 PNG, a patch target and ten
directories of twenty files), the wired `NativeCoreBackend` + `JobRuntime`, the
direct File engine and `JobStore`, and the CLI process start against an
in-process authenticated control endpoint.

Environment: Windows x64 device, rustc 1.97.1 (`x86_64-pc-windows-gnu`), default
workspace `--release` profile with no profile or linker changes, HDD-backed D:
workspace. Sampling: `comgu-bench --runs 50 --warmup 3`, timer from request
write to complete response read (plus first-body-byte TTFB), fixture setup
excluded. The machine is shared with other lanes' cargo builds and disk
activity, so tail latencies are noisy; medians and observed minima are more
representative than p95. Baseline is the tree at `44e41f9` before this lane's
optimization commits; **After** is head `448604c` rebased on `7c629a6`. Between
those two trees other lanes also landed work: provider mocks and the tunnel
seam, the CUA driver crate, dropping the v4.1.7 `session` and `agents` feature
tools from the v5 Core surface (8 tools down to 6), the Gemini combined surface
and OAuth gateway, the one-table surface policy refactor, the read-only
Activity feed, the CLI TTY presentation, and the `view_image` and `apply_patch`
engines. `exec_command` and `write_stdin` had no process engine wired in the
bench fixture at the recorded head (`TOOL_UNAVAILABLE`); COMG-24 later wired
`ExecManager` into `comgu-core-runtime` and `NativeCoreBackend::with_exec`,
but the bench fixture still builds the backend with jobs only, so the
`exec_command_echo` scenario still reports `not_wired`. The `engine_*`
scenarios were added to the harness after the baseline capture and have no
baseline column.

The harness client sends `Connection: keep-alive`; the baseline server always
closed after one response, while the optimized server reuses the connection.
"After (reused)" is the default `connection=auto` run; "After (fresh)" is
`--fresh`, which forces one connection per request and so compares the
server-side hot paths alone.

| Scenario | Baseline median ms | Baseline p95 ms | After (reused) median ms | After (reused) p95 ms | After (reused) min ms | After (fresh) median ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| initialize | 1.348 | 1.803 | 0.099 | 0.156 | 0.068 | 0.800 |
| tools/list | 2.012 | 2.497 | 0.173 | 0.297 | 0.086 | 0.996 |
| tools/list (modern) | 2.048 | 2.696 | 0.148 | 0.225 | 0.105 | 1.137 |
| read 1 KiB | 3.726 | 4.492 | 1.899 | 2.770 | 1.278 | 2.270 |
| read 64 KiB | 5.939 | 7.237 | 3.081 | 9.137 | 2.093 | 3.769 |
| find (name) | 5.203 | 7.219 | 3.462 | 4.927 | 2.782 | 3.976 |
| find (content) | 79.628 | 109.650 | 29.205 | 61.363 | 18.543 | 20.188 |
| exec_command | not_wired | — | not_wired | — | — | not_wired |
| view_image | not_wired | — | 2.401 | 2.969 | 1.492 | 3.602 |
| apply_patch | not_wired | — | 772.260 | 1410.350 | 271.182 | 612.323 |
| engine metadata 1 KiB | — | — | 0.641 | 0.829 | 0.537 | 0.864 |
| engine read 1 KiB | — | — | 1.029 | 1.719 | 0.591 | 1.012 |
| engine read 64 KiB | — | — | 1.210 | 1.716 | 0.934 | 1.692 |
| engine find (name) | — | — | 2.140 | 2.952 | 1.672 | 2.762 |
| engine find (content) | — | — | 20.178 | 23.958 | 17.876 | 20.152 |
| job_submit | 235.201 | 343.983 | 1450.022 | 2928.131 | 351.296 | 1005.965 |
| job_status | 0.084 | 0.150 | 0.067 | 0.087 | 0.056 | 0.124 |
| job_list | 0.422 | 0.524 | 0.248 | 0.587 | 0.202 | 0.699 |
| cli_version | 36.059 | 92.834 | 25.166 | 30.812 | 20.510 | 47.452 |
| cli_status | 36.629 | 60.517 | 28.983 | 33.482 | 24.814 | 41.100 |

`exec_command` remains honestly `not_wired` in this harness: the bench fixture
builds `NativeCoreBackend` with `.with_jobs(...)` only and does not wire
`ExecManager`, so the backend answers `TOOL_UNAVAILABLE` (`write_stdin` has no
bench scenario). The product Core runtime now wires `ExecManager` through
`NativeCoreBackend::with_exec` (COMG-24), so the bench fixture needs the same
wiring before exec numbers can be recorded. `exec start < 50 ms` is NOT_RUN,
not met or missed. `view_image` (1x1 PNG) and `apply_patch` now
complete and are measured; larger images and multi-file patches are not covered
by this fixture. Both `apply_patch` and `job_submit` are HDD-fsync dominated and
swing with other lanes' disk activity: across runs on the same code
`apply_patch` medians ranged 129-772 ms (reused) and 251-612 ms (fresh), and
`job_submit` ranged 141-1450 ms (reused) and 86-1006 ms (fresh). The table shows
the final run, taken while other lanes were building; the quietest observed
`apply_patch` median was 128.9 ms and the quietest `job_submit` median was
86.4 ms.

Against the budgets: `tools/list < 1 ms`, `read < 2 ms` (1 KiB), `find < 25 ms`
(name) and `view_image < 5 ms` are met on a reused MCP connection (`read` 64 KiB
is 3.08 ms; fresh-connection `tools/list` is 1.00 ms because each sample pays
TCP connect and accept). `find` content is borderline under contention: 20.1 ms
on the fresh run and 29.2 ms on the contended reused run, versus 79.6 ms
baseline. Repeated runs on the same machine varied by roughly 2-6x on contended
runs (for example `read_1k` medians 1.64-5.67 ms and `find_content` medians
20-47 ms), consistent with HDD and cargo-build interference rather than a code
change. `job_submit` is fsync-dominated on HDD: a probe measured `DELETE`+`EXTRA`
~360 ms, `DELETE`+`FULL` ~274 ms, `DELETE`+`NORMAL` ~193 ms, `WAL`+`FULL` ~69 ms
and `WAL`+`NORMAL` ~0.03 ms, but the jobs store deliberately keeps its
documented `journal_mode=DELETE`, `synchronous=EXTRA` rollback-journal
durability contract (and `-wal`/`-shm` sidecar rejection plus the reader-lock
poison test that depends on it). No WAL switch was made; remaining `job_submit`
cost is the durable fsync.

CLI `version`/`status` did not reach the `< 20 ms` target on this machine: the
best reused medians were 25.2 ms and 29.0 ms with best observed minima of
20.5 ms and 24.8 ms across runs while cargo builds were active. A paired
process-spawn floor check on the same machine measured a minimal Rust no-op
binary at 44.68 ms median (35 ms min), a 14 KB gcc hello binary at 50.63 ms
(27.5 ms min), `cmd /c exit` at 71 ms and `comgu-v5-cli-foundation version` at
43.26 ms (33.9 ms min): process creation alone exceeds 20 ms here, so the CLI is
already near the OS floor and a quiet reference runner is required to judge the
target. No CLI code path was responsibly removable to close the gap.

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

- `comgu-v5-cli-foundation.exe` release binary: 2,070,814 bytes at baseline;
  2,473,246 bytes on this head. The 402,432-byte (+19.4%) growth comes from
  other lanes' landed CLI work (Activity feed, TTY presentation, runtime owner
  and local-control changes), not from this lane: the bench crate is a separate
  `publish = false` binary that adds no third-party crates, and the workspace
  `[profile.release]` stays unchanged so the Linux Core link-only job's
  `readelf -sW` check for `configure_run`/`configure_home` symbols still passes.
  A stripped trial at the earlier head reached ~1.35 MB but was not adopted.
- Workspace has 32 members (this lane adds `comgu-bench`); `native/Cargo.lock`
  gains only the `comgu-bench` package entry - no new third-party crates. The
  rusqlite `cache` feature was deliberately not enabled (it would add
  `hashlink`/`hashbrown`).
- `cargo tree -p comgu-cli --locked --edges normal` resolves 10 workspace crates
  (`comgu-cli`, `comgu-activity`, `comgu-jobs`, `comgu-local-control`,
  `comgu-profile`, `comgu-windows-owner-fs`, `comgu-runtime-owner`,
  `comgu-core-mcp-envelope`, `comgu-mcp-discovery-cache`,
  `comgu-core-mcp-admission`) and 26 third-party crate names (27 resolved
  versions, two `windows-link` versions): `rusqlite` and `libsqlite3-sys` (via
  `comgu-activity` -> `comgu-jobs`), `tokio`, `serde`/`serde_json`,
  `windows-sys`, `zeroize`, `subtle` and their small support crates. The bench
  crate adds only a `serde_json` edge.
- Release `.rlib` sizes on this head (`release/deps`, where several hashes are
  feature variants): `comgu-windows-owner-fs` 1.99 MB, `comgu-mcp-server`
  1.57-1.71 MB, `comgu-local-control` 0.40-1.17 MB, `comgu-files` 0.99 MB,
  `comgu-image` 0.87 MB, `comgu-runtime-owner` 0.85 MB, `comgu-jobs` 0.81 MB,
  `comgu-core-backend` 0.41-0.70 MB, `comgu-patch` 0.53 MB,
  `comgu-core-mcp-envelope` 0.11 MB, `comgu-mcp-discovery-cache` 0.07 MB,
  `comgu-profile` 0.04 MB, `comgu-core-mcp-admission` 0.04 MB,
  `comgu-activity` 0.02 MB.

### Remaining gaps

- `exec_command` and `write_stdin` are wired in the Core runtime
  (`comgu-core-runtime` builds `NativeCoreBackend::with_exec` with
  `ExecManager`; `comgu-core-backend` routes both tools), but the bench fixture
  does not wire `ExecManager` yet, so the harness still reports `not_wired`
  and no exec-start latency claim is possible.
- Desktop tools `observe`/`computer` still use the `UnavailableDesktopBackend`
  seam in the MCP server even though the `comgu-cua-driver` crate has landed.
- A clean, quiet reference machine is still needed to confirm the `< 2 ms` read
  (64 KiB), `< 25 ms` find-content and `< 20 ms` CLI targets outside build
  contention; on this machine they are bounded by HDD and OS process creation
  respectively.
