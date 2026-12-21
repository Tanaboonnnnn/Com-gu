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
