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

## Packaging readiness (2026-12-24)

No v5 package is built, retained, published or distributed. Stable v4.1.7 is
unaffected.

| Area | Ready (source/static) | NOT_RUN |
| --- | --- | --- |
| Ubuntu 24.04 amd64 `.deb` recipe | `native/packaging/linux-v5/ubuntu24-amd64/{control.in,copyright,role_contract.json,build_deb.py,build-deb.sh,test_build_deb.py}`; fixed four-file layout; Depends derived from the statically qualified Desktop/Core roles (CI run [51289359112](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51289359112), head `c0f7bc5b`); v5-only `COMGU_V5_DATA_HOME` admission before Tauri WebKit context; no v4 paths or ownership. 16 source-level tests PASS on Windows; `bash -n` PASS; non-Linux invocation refuses with exit 77. | Actual `.deb` build and `dpkg-deb` readback on Linux, install on Ubuntu 24.04, Desktop launch/WebKit context, Core start/IPC, live providers, hosted CI run. |
| SBOM generator | `scripts/rewrite/generate-sbom.mjs` emits deterministic CycloneDX-style JSON from `native/Cargo.lock`, the two v5 desktop lockfiles and packaging metadata, with no network; `--check` self-checks or compares with `--out`; `--deb-receipt` and `--msi-sha256`/`--msi-bytes` wiring. 10 test cases PASS (`scripts/rewrite/test_generate_sbom.mjs`). | Generated SBOM retention/publication; license audit of third-party crates. |
| Windows x64 MSI | Final contents, source/tool checksums and SBOM wiring recorded in [WINDOWS_MSI_FINAL.md](WINDOWS_MSI_FINAL.md); nine prototype source pins and CI helper pins match (`refresh-source-pins.mjs --check`, 156 pins / 22 sites); 30 pure static-evidence cases PASS. | Current-head MSI build/readback, default ICE validation, ordinary-user install/uninstall, UAC outcome, first Setup, restart, Core/Home pairing, signing/servicing, Windows ARM64. Windows artifact retention, distribution and publication are on hold pending owner approval. |

Static MSI and dormant connector state never establish live MCP or provider
readiness. No release gate or publication policy is changed by these source
records.

The qualified role Depends recorded in
`native/packaging/linux-v5/ubuntu24-amd64/control.in` are:
`libc6 (>= 2.34), libcairo2 (>= 1.10.0), libgcc-s1 (>= 4.2), libgdk-pixbuf-2.0-0 (>= 2.36.9), libglib2.0-0t64 (>= 2.66.0), libgtk-3-0t64 (>= 3.21.5), libjavascriptcoregtk-4.1-0, libsoup-3.0-0 (>= 3.0.3), libwebkit2gtk-4.1-0 (>= 2.39.91)`.
`build_deb.py` re-derives them with stock `dpkg-shlibdeps` against the verified
Noble sysroot/admindir and refuses drift.
