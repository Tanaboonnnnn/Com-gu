# Benchmark protocol

No runtime numbers yet. Compare exact v4.1.7 and same-machine v5 builds with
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
