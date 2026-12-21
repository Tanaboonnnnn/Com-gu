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
