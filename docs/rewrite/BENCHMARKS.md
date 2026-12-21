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
