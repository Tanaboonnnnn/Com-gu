# Release readiness

There are no v5 Release Candidate artifacts or Stable release. Stable v4.1.7
is unaffected.

The opt-in [native diagnostics](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50754250665)
passed on Ubuntu x64, Windows x64 and macOS arm64 at
`143f51411e586c7f90d7d81446a07fd00f6ac43e`. On hosted Ubuntu this includes two
real local sockets using a disposable same-owner status fixture (right and
wrong key cases). It does not prove IPC in an installed app, Windows/macOS
IPC, a native CLI release, Tauri UI, a real GUI driver, or remote providers.

Mandatory end-to-end core, security invariants, MCP parity, installer integrity
and installation, jobs, migration and regression evidence remains outstanding.
Offline and synthetic checks are reported as such. Until live connector or
provider tests actually run, their status is NOT_RUN, not PASS. Do not create
a new mandatory gate based on a development-only diagnostic.

Prepare an independently reviewed Release Candidate or draft with verified
downloadable artifacts, checksums, install/upgrade/rollback evidence and real
limitations. Send that evidence to the owner before asking for approval to
publish Stable. Do not modify the stable branch or existing releases as part
of development.

Later [opt-in CI](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50757878069)
passed three native diagnostic lanes at
`37d89628c3c2bbc1697dfe1b2c0c3a77857a3ddc`. The Linux-only composed status
fixture passed the named right/wrong credential checks without requiring a
post-bind chmod, and cleanup/owner shutdown passed in that disposable scope.
This does not add an end-to-end pass to an installer or production IPC row.

[Windows Native Home compile and WebView cache qualification](WINDOWS_WEBVIEW_CACHE.md)
records the Windows x64 link-only milestone separately from runtime, package,
upgrade, and release evidence. It does not change release policy.
