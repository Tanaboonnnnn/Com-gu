# Isolated shell dependency attempt: BLOCKED / NOT_RUN downstream

This is not an audit pass or a product build. On the Dot Cloud execution environment, an initial bounded HTTPS probe to the official crates.io sparse index timed out (curl exit 28). The isolated, escalated official `cargo generate-lockfile` attempt with rustc/Cargo 1.100.1, one configured retry, sparse crates.io only, TLS verification enabled and an empty cargo/home profile stopped before fetching index config:

```text
Updating crates.io index
download of config.json failed
[6] Could not resolve hostname (Could not resolve host: index.crates.io)
```

Cargo exit **101**. No TLS connection was established, no index or source response was trusted/downloaded, no mirror or substitute source used, and no crate build script, compiler build, system installer, GUI or CI ran. The previous official local cache lacks both exact Tauri direct crate archives/index entries; the fresh cache did not acquire them. `Cargo.lock` and native ELF are both absent. Log SHA-256 before redaction: `7bec344f963267cc6bc74428ad31da28a5dba5fbf2be2d363745246701b140c4`; raw command evidence is in ignored local proof output. No further retries to the same DNS blocker.

| Check | Result |
|---|---|
| Top-level crate identity pinned in source | PASS (source only): `tauri =2.13.1`, `tauri-build =2.8.1`, verified against [Tauri release](https://github.com/tauri-apps/tauri/releases/tag/tauri-v2.13.1) and [tauri-build release](https://github.com/tauri-apps/tauri/releases/tag/tauri-build-v2.8.1) |
| Direct license / toolchain constraints | PASS (metadata only): both inherit Apache-2.0 OR MIT and MSRV 1.92 from the [exact tag workspace manifest](https://github.com/tauri-apps/tauri/blob/tauri-v2.13.1/Cargo.toml); this is not distribution compliance |
| Resolved lock and crate source/checksum integrity | BLOCKED: no official registry index snapshot or closure available |
| Resolved feature graph, transitive license inventory, RustSec against exact lock | NOT_RUN: exact lock required; neither direct-tag reading nor upstream workspace audit substitutes for an audit of this shell |
| Native binary / WebView smoke | NOT_RUN: additionally blocked by missing Cloud system libraries, as in README |

The Tauri 2.13.1 release's upstream Cargo audit transcript contains yanked/unmaintained dependency warnings for its own workspace lock. Do not inherit pass/fail conclusions from that different workspace feature/dependency graph.

## Required handoff, no build scripts in this stage

On a separately approved disposable *preparation* executor where TLS crates.io access works, use the existing trusted Rust toolchain, a fresh isolated Cargo home, no Cargo mirror replacement or real user credentials, fixed manifest and existing project review rules. Resolve once with `cargo generate-lockfile`; freeze its SHA-256 and the resolver/toolchain/host details. Check that every registry entry names the official crates.io registry and has the expected checksum, dependencies contain no unapproved source or path, and the direct versions stayed fixed. Preserve the exact lock, avoiding re-resolution between audit and build. On that same authorized preparation executor fetch **only** the locked sources needed for the target graph where possible; Cargo fetch, metadata and tree do not run build scripts. Audit using the actual lock and an independently acquired authenticated [RustSec advisory database](https://github.com/RustSec/advisory-db) at a reviewed, recorded commit. Use a trusted existing `cargo-audit` and `--no-fetch` at audit time so that database snapshot cannot drift. Capture version and results, including any RustSec warnings, without claiming a failure to run is a clean audit. Record license expressions and license/notice files for the target and build-only dependencies, and distinguish selected target graph from any extra lockfile entries.

Illustrative commands for later approved preparation and offline review (not run here):

```sh
# Stage with TLS verification on, no mirror/replacement, clean trusted configuration.
cargo generate-lockfile
sha256sum Cargo.lock
cargo fetch --locked --target x86_64-unknown-linux-gnu
# Exact RustSec checkout already staged and pinned; auditor already provisioned.
git -C "$APPROVED_RUSTSEC_DB" rev-parse HEAD
cargo audit --no-fetch --db "$APPROVED_RUSTSEC_DB" --file Cargo.lock
cargo metadata --locked --offline --filter-platform x86_64-unknown-linux-gnu --format-version 1 > locked-metadata.json
cargo tree --locked --offline --target x86_64-unknown-linux-gnu -e features
```

Review lock, graph, package checksums, selected-license obligations, feature drift, warnings and IPC/security configuration independently **before** any build/CI launch. This is a shell proof prerequisite, not a new project release gate.

## Verified hosted metadata checkpoint, 2026-12-21

The independently reviewed, branch-only
[Ubuntu metadata run](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50755944350)
at `0c2437bc22c02e9b8b5127c9a0ccfd78248ce8b4` succeeded after the original
local DNS failure. The downloaded two-file artifact matched GitHub's ZIP
SHA-256 `7c71af898ff6d1c1bd5391afb3a747ed77c2739cff75548a5763c594478f0259`.
The exact committed lock SHA-256 is recorded in `Cargo.lock.sha256`.

The 93,171-byte lock contains 368 rows: one local fixture and 367 official
registry metadata rows, including dependencies for other targets. Exact
Tauri 2.13.1 and tauri-build 2.8.1 pins and registry-only checksums were
checked. Two independent offline scans using cargo-audit 0.23.0 and RustSec
`6fe4086e32f60eab01f048dee05c271c9b681994` (1,667 advisories, no yanked
check) found no advisory matches. This is a snapshot of the lock, not
proof that the 367 packages all ship, that target archives have been
verified/fetched, or that license requirements are satisfied.

Next: fetch the exact approved Linux x64 closure from the official registry
without building, record resolved features and corresponding license files,
then consider an isolated native shell build. Native dependencies,
WebView runtime, actual app/IPC/install and runtime resource measurements
remain NOT_RUN.
