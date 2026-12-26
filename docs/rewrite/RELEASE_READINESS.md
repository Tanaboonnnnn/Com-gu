# Release readiness

## ComGu 5.0.4 (development candidate; NOT release evidence)

Installer identity remains ComGu 5; the desktop frame title is ComGu. Fresh install
and upgrade checks use the byte- and SHA-256-pinned published 5.0.3 MSI and DEB
as predecessors. Existing 5.0.3 proof does not verify a 5.0.4 build. Candidate
builds, installed probes and visible tray behavior remain NOT_RUN until evidence
from this exact integration commit is recorded. No live-account result or
permission to publish follows from this file.

[Released 5.0.3 and its installer checksums](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/comgu5-5.0.3), source `4e761d7c0603f982e0e09cdae8ddf90974b45a56`.

The optional Ubuntu installed tray check uses the real Xfce status panel on the disposable
X11 session, never a production dependency. It requires an otherwise empty tray, the installed
app's D-Bus PID and exact packaged CRT pixels, an actual visible panel change and its removal
when the app exits. Only a successful bounded panel crop is retained as the separate one-day
`comgu5-qa-installed-tray` artifact. A missing host or unobservable pixels is NOT_RUN, not
PASS; a different observed icon is FAIL. Neither result establishes Windows Explorer visibility.

## ComGu 5.0.3 (historical pre-publication record)

Based on the immutable released 5.0.2 commit `4613d6cd0d416c8e005baef2646ceef3b89897eb`.
The 5.0.3 candidate requires CI against **its own final tree**, the existing Windows and Ubuntu installed-owner probes, and fresh/5.0.2-upgrade package proofs. These checks have **NOT_RUN** against this integration checkpoint. Live third-party accounts are **NOT_RUN**; neither this record nor the following historical evidence approves a release.

## ComGu 5.0.2 (historical pre-publication record)

The user-approved UX and native fixes were verified at `fba9031` in the
previous PR: [CI](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51820357538)
and [Security](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51820357553)
passed all five required checks. Actual native Linux fresh/Stop/Start/clean
close and six-root screenshots passed. An optional Activity screenshot was
NOT_VERIFIED; the Windows development window was captured without ordinary
installed-owner admission. These results apply to the previous 5.0.1-versioned
source only, not the new 5.0.2 package.

The new candidate bumps actual native Core/CLI/Desktop and packaging versions
to 5.0.2. A new exact CI run, existing native probe and release package
verification are required before claiming 5.0.2 ready. The previous checksum-
pinned 5.0.1 MSI/DEB is the installed-upgrade baseline, and real account/provider
checks remain NOT_RUN. No publication is authorized by this record.
The approved stable [5.0.1 release](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/comgu5-5.0.1)
was built in [run 51811364218](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51811364218)
and is unchanged.

## ComGu 5.0.1 (historical pre-publication record)

The current development review state, exact hosted CI evidence and known
limitations are recorded in [TASK_STATE.md](TASK_STATE.md). On `e235bf2`,
Ubuntu native tests including real first-run, Stop/Start and clean close passed;
Windows GUI launch/capture passed but the native job failed two fixtures. The
follow-up fixes require new hosted results. Neither the elevated Windows window
nor mock provider tests qualify ordinary-user installation or live connectivity.
Production Gemini remains restricted to approved workspace text read/find;
dormant Windows-only editor tests are not a supported tool.

ComGu 5.0.1 is the next v5 release with tag `comgu5-5.0.1` (Windows x64
per-user MSI and Ubuntu 24.04 amd64 `.deb`). It adds the v4-style desktop UI
(five tabs: Home, Connections, Activity, Tools, Status; the app opens on
Connections, which leads through setup; dark theme by default with a light
toggle; English/Thai; responsive; Updates card in Status), merges Core and
Desktop into one app (`ComGu5Desktop.exe` / `comgu5-desktop` host Core
in-process; the Windows hosted Core runs headless so only the Tauri window is
shown), ships the CUA driver sidecar (`comgu-cua-driver.exe` /
`/usr/bin/comgu-cua-driver`) beside the app, enables OS confinement by default
for `exec_command` (unsupported or failed enforcement refuses execution; no
unconfined retry),
wires the CUA desktop backend (`observe`/`computer` live when the sidecar is
present, `TOOL_UNAVAILABLE` when absent), allows channel configuration and
secrets in `settings.json` (owner-only on Unix when channel configuration is
stored; redacted from Debug and never in `core.log`/`settings.summary`), adds
v5→v5 auto-update from GitHub Releases (`comgu5-x.y.z` only, SHA-256 verified,
`msiexec /qn` / `pkexec dpkg -i`, never v4), and adds Linux first setup
(default `$XDG_DATA_HOME/comgu5` or `$HOME/.local/share/comgu5` when
`COMGU_V5_DATA_HOME` is unset, fresh `native-state-v5` + `settings.json`
bootstrap). The Windows MSI installs `ComGu5Desktop.exe` and
`comgu-cua-driver.exe` (two payloads, `role_count=2`, `<MajorUpgrade>`); the
Linux `.deb` installs `/usr/bin/comgu5-desktop` and `/usr/bin/comgu-cua-driver`.
The release notes are [RELEASE_NOTES_V5.md](RELEASE_NOTES_V5.md).

Status: the 5.0.1 source changes are in review; the hosted v5 native probe,
the `.github/workflows/v5-release.yml` build at tag `comgu5-5.0.1`, the
install/launch checks and publishing are **NOT_RUN** at the time of this
record. Publishing the release and tag `comgu5-5.0.1` is a manual owner step;
the workflow never publishes. macOS is Core-only V1 (no macOS artifact;
`NOT_RUN-macos-arm64.txt`). The artifacts are unsigned; v5→v5 auto-update is
in-app only. Stable v4.1.7 is unaffected.

## ComGu 5.0.0 (published 2026-12-24)

ComGu 5.0.0 was published as a separate release with tag `comgu5-5.0.0`
(Windows x64 per-user MSI and Ubuntu 24.04 amd64 `.deb`). The artifacts were
built and verified by `.github/workflows/v5-release.yml` run
[51600369939](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51600369939)
at `e8fd9b15` and published manually with the owner's approval:
`ComGu5.msi` (4,845,568 B), `comgu5_5.0.0_amd64.deb` (3,833,438 B),
`SHA256SUMS.txt`, `comgu5_5.0.0_amd64.receipt.json`,
`comgu5-windows-x64.cdx.json`, `comgu5-linux-x64.cdx.json` and
`NOT_RUN-macos-arm64.txt`. The hosted v5 native probe
[51599286443](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51599286443)
at `e8fd9b15` was green on Windows x64, Linux x64 and macOS arm64. macOS is
Core-only V1 (no macOS artifact; `NOT_RUN-macos-arm64.txt`). The artifacts are
unsigned and there is no auto-update. Stable v4.1.7 is unaffected.

The sections below record the 5.0.0 release-candidate review, packaging
readiness, release pipeline and cross-platform checks.

## Independent release-candidate review, 2026-12-24

Reviewed `rewrite/v5-native` at
`017d51e6cd76397ab52334451a839bc78f63a706` (parent `8a20a862`, the head named
in the lane brief; `017d51e` only tolerates a closed socket in two oversized
control-frame tests), then rebased onto `e0e37adf59778429cabf7b3f599db6fe1e537d71`
("Make CI workflow and probe names readable": workflow/probe display names
only, no command, native, packaging or pin change). This review changed
documentation only; no code, workflow, packaging or stable-branch change. The
Windows x64 first-release scope (clean separate install; Ubuntu 24.04 amd64
tracked independently) and the owner's scope cut (no install-over, no
automatic v4→v5 migration) are unchanged.

### Verified locally (Windows x64 gnu host, Rust 1.97.1)

- `cargo fmt --manifest-path native/Cargo.toml --all -- --check` — **PASS**.
- `cargo clippy --manifest-path native/Cargo.toml --locked --workspace
  --all-targets -- -D warnings` — **PASS**.
- `cargo test --manifest-path native/Cargo.toml --locked --workspace` — **not
  green in three attempts on the shared host** because of pre-existing
  load-sensitive tests; every other test binary passed in each attempt and
  each failing test passed in isolation:
  - at `8a20a862`: `comgu-terminal::tests::resize_input_limits_and_wait_timeouts`
    (`native/crates/comgu-terminal/src/tests.rs:818`, `assert!(empty.data.is_empty())`);
    passes in isolation (0.51 s).
  - at `017d51e`: `comgu-jobs::runtime::tests::runtime_timeout_marks_timed_out_and_signals_handler`
    (`native/crates/comgu-jobs/src/runtime/tests.rs:327`, 5 s cancel wait);
    passes in isolation (0.81 s).
  - at `017d51e` (twice): `comgu-cua-driver` integration
    `windows_observe_control_clipboard_and_sessions`
    (`native/crates/comgu-cua-driver/tests/integration.rs:54`, `FOCUS_FAILED`);
    passes in isolation (2.14 s).
  - The attempt at `8a20a862` reached 88 test binaries (all passed except the
    terminal test); the first `017d51e` attempt reached 65 test binaries
    (failed at `comgu-jobs`); the next two `017d51e` attempts reached 36 test
    binaries (failed at the `comgu-cua-driver` integration binary).
- Cross-target checks at `017d51e` (native tree unchanged at `e0e37ad`; whole workspace `--all-targets`):
  - Linux x64 `check` — **PASS**; Linux x64 `clippy -D warnings` — **PASS**.
  - macOS arm64 `check` — **PASS**; macOS arm64 `clippy -D warnings` —
    **FAIL** (exit 101): `clippy::needless_return` at
    `native/crates/comgu-exec/tests/confinement.rs:103` (the `return;` in the
    `#[cfg(target_os = "macos")]` fail-closed branch is the last statement on
    macOS; introduced by `51fc678`). All other crates checked cleanly. The
    hosted `Lint` step runs this command on macOS, so the next hosted probe at
    `017d51e` will fail macOS lint unless this one line is fixed (removing
    `return;` is sufficient: the following block is
    `#[cfg(not(target_os = "macos"))]`). Reported in COMG-48; not changed in
    this doc-only lane.
- `node scripts/rewrite/refresh-source-pins.mjs --check` — **PASS** (195 pins
  across 23 sites, including the `v5-release.yml` helper and heredoc pins).
- `node scripts/verify-public-history.mjs` — **PASS** (791 commits, 32 tags).
- `python -I -B apps/desktop-windows-v5/tests/test_source.py` — 7 tests OK;
  `apps/desktop-linux-v5/tests/test_source.py` — 8 tests OK; `node --check` on
  both `assets/activity.js` — OK.
- `native/packaging/windows-v5/test_static_evidence.mjs` — 30 pure cases PASS.
- `python -I -B native/packaging/linux-v5/ubuntu24-amd64/test_build_deb.py` —
  21 tests OK; `bash -n native/packaging/linux-v5/ubuntu24-amd64/build-deb.sh`
  — OK.
- `node scripts/rewrite/test_generate_sbom.mjs` — 10 cases PASS;
  `node scripts/rewrite/generate-sbom.mjs --check` — PASS (475 components,
  476 dependencies).
- Native desktop builds are NOT_RUN (no MSVC `link.exe` locally; Linux needs
  GTK/WebKit); the desktop source tests above are source-level only.

### Verified by hosted probe (run ids and head shas)

| Run | Head | Result | Scope |
| --- | --- | --- | --- |
| [51523873169](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51523873169) | `8cb2a9b9e5410db5700b768ed5891755042489b9` | Linux x64 **PASS**, Windows x64 **PASS**, macOS arm64 **FAIL** | Last fully green native probe. Linux passed the full native tests including `comgu-core-runtime` loopback/shutdown, `comgu-cli` Unix owner loopback, `comgu-confinement` Landlock/seccomp (4/4), `comgu-exec` confinement, `comgu-cua-driver` X11/Xvfb, and the Linux status/owner fixtures. macOS failed only at `comgu-core-runtime` `tests/loopback.rs:66` (`bind_private` sun_path > 104 bytes; fixed in `c75e728`). Predates COMG-42/43/44/46/47/36/38 and the `017d51e`/`8a20a862` fixes. |
| [51531539693](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51531539693) | `6df0e310614a809da6ccaaa896600e2cfa817ffe` | Linux x64 **FAIL**, Windows x64 **FAIL**, macOS arm64 **FAIL** | Linux and Windows: `comgu-core-runtime` `tests/connections.rs:84` `mock-tunnel-client` missing in the Rust 1.100.1 cargo artifact layout (3 OpenAI tests failed, 6 passed); fixed by `8a20a862`. macOS: `comgu-cli` `tests/control_cli.rs:686` `write_all` BrokenPipe on the oversized control frame (11 passed, 1 failed); fixed by `017d51e`. |
| [51515728140](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51515728140) | `38aafdde2328f3a2913e8b55c81a1b291d5eebf6` | Windows x64 **PASS**, Linux x64 **FAIL**, macOS arm64 **FAIL** | Linux: test step passed, then the status-composition fixture lockfile was stale (fixed in `cf13529c`). macOS: `loopback.rs:66` sun_path (fixed in `c75e728`). |
| [51330948491](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51330948491) | `42be32e5d5094f015aba079aafa2b8962793bd02` | Windows x64 **PASS** | Windows fresh Setup proof (historical; predates the current Core runtime and desktop shell wiring). |
| [51235317045](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51235317045) | `b75a45d25da2886d6738a6595a43b5a646783332` | Linux x64 **PASS**, Windows x64 **PASS**, macOS arm64 **PASS** | Hosted native checks (format, locked workspace tests, Clippy) at an earlier head. |
| [51231061616](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51231061616) | `b4ddad7df62ec9b77940f004ca6391b2c89f634d` | Linux x64 **PASS**, Windows x64 **PASS**, macOS arm64 **PASS** | Windows Workspace Preview fixtures 2/2 (not a native UI or live file test). |
| [51240325051](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51240325051) | `5794b5f9b7fae92880267f0c05f484effaceb916` | Windows x64 **PASS** | Same-job static MSI readback (2,121,728 bytes, SHA-256 `440f322a…`; zero retained artifacts; ICE/install/pairing NOT_RUN). |
| [51289359112](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51289359112) | `c0f7bc5b312b745b358ea2027c85dc98d7143ccb` | Linux x64 **PASS** | Private Noble Desktop/Core role qualification (metadata only; no `.deb` build or install). |
| [51074785643](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51074785643) | `a96066c266534e93336d07679ca6b0ec7c735ffa` | Ubuntu **FAIL** | Signed Noble input run verified 425 payloads, then refused the bounded supplemental download (`SIGXFSZ`). Ubuntu desktop remains blocked; do not rerun the held APT path. |
| [50757878069](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50757878069) | `37d89628c3c2bbc1697dfe1b2c0c3a77857a3ddc` | Linux x64 **PASS**, Windows x64 **PASS**, macOS arm64 **PASS** | Earlier opt-in native diagnostics. |
| [50754250665](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50754250665) | `143f51411e586c7f90d7d81446a07fd00f6ac43e` | Linux x64 **PASS**, Windows x64 **PASS**, macOS arm64 **PASS** | Earlier native diagnostics. |

**No hosted probe has run at `017d51e`, `8a20a862` or `e0e37ad`.** The two fixes for
probe `51531539693` are verified locally (host tests, Linux/macOS cross-target
`check`, Linux cross-target `clippy`) and by the simulated Rust 1.100 artifact
layout in the COMG-44 report, but the next hosted `v5_native_probe` at
`017d51e` is **NOT_RUN** (Captain dispatches probes; lanes do not). The macOS
`clippy` failure above is expected to fail the hosted `Lint` step on macOS at
`017d51e`; until that is fixed and a probe is green, the current head has no
hosted-probe PASS.

### NOT_RUN

- Owner machine, installed ComGu v4 app/data/secrets, and any real user
  profile; no v4→v5 migration or install-over (deferred by owner scope cut).
- External accounts and live providers: real ChatGPT/OpenAI tunnel, Dotmai,
  Gemini/Google OAuth, Tailscale node/Serve/Funnel, zrok2 account/reservation/
  public route. All provider tests use loopback mocks with dummy credentials.
- Installed v5 app: Windows MSI build/readback at current head, default ICE
  validation, ordinary-user install/uninstall, UAC outcome, first Setup,
  restart, Core/Home pairing; Ubuntu `.deb` build/`dpkg-deb` readback, install,
  Desktop launch/WebKit context, Core start/IPC.
- Native desktop builds and live Core/desktop run for
  `apps/desktop-windows-v5` (MSVC `link.exe` unavailable locally) and
  `apps/desktop-linux-v5` (GTK/WebKit unavailable locally); live TTY session.
- Windows Core entry wiring: `comgu-windows-core-entry` (`comgu-v5-core.exe`)
  now starts `CoreRuntime::start_shared` inside the installed own-local
  activation flow for `%LOCALAPPDATA%\ComGu5NativeState` and serves the
  `comgu-local-control` named pipe with `RuntimeDispatch` (`status`,
  `shutdown`, `activity.*`, `tools.state`, `connections.state`,
  `settings.summary`) on a background thread, with bounded reverse-order
  shutdown and the existing `0`/`1` exit codes. The Windows token and route
  token creation and the fixed profile path are covered by host tests, and
  the MSVC entry is type-checked (`cargo check --target
  x86_64-pc-windows-msvc`). A real MSVC link/build/run of `comgu-v5-core.exe`
  and the live Windows Core/desktop pairing remain **NOT_RUN** (no MSVC
  `link.exe` locally).
- Signing/servicing, Windows ARM64, Linux ARM64, macOS runtime, and any
  artifact retention, distribution or publication (on hold pending owner
  approval).
- Live connector auth, real client sessions, v4 redaction/retention parity,
  installed CLI and v4 admin/owner parity.

## Packaging readiness (2026-12-24)

The v5 release build (run 51581521023 at `98a7b9a4`) produced and verified the
Windows x64 MSI and Ubuntu 24.04 amd64 `.deb`; the artifacts are attached to
the draft release `comgu5-5.0.0-draft` and are publish-ready under tag
`comgu5-5.0.0`. Stable v4.1.7 is unaffected.

| Area | Ready (source/static) | NOT_RUN |
| --- | --- | --- |
| Ubuntu 24.04 amd64 `.deb` recipe | `native/packaging/linux-v5/ubuntu24-amd64/{control.in,copyright,role_contract.json,build_deb.py,build-deb.sh,test_build_deb.py}`; fixed four-file layout; Depends derived from the statically qualified Desktop/Core roles (hosted run [51577551317](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51577551317), head `0dcb312`); v5-only `COMGU_V5_DATA_HOME` admission before Tauri WebKit context; no v4 paths or ownership. 21 source-level tests PASS on Windows; `bash -n` PASS; non-Linux invocation refuses with exit 77. Built and read back by run 51581521023 (`comgu5_5.0.0_amd64.deb`, 3,833,234 B) with its receipt and SBOM. | Install on Ubuntu 24.04, Desktop launch/WebKit context, Core start/IPC, live providers, Linux ARM64. |
| SBOM generator | `scripts/rewrite/generate-sbom.mjs` emits deterministic CycloneDX-style JSON from `native/Cargo.lock`, the two v5 desktop lockfiles and packaging metadata, with no network; `--check` self-checks or compares with `--out`; `--deb-receipt` and `--msi-sha256`/`--msi-bytes` wiring. 10 test cases PASS (`scripts/rewrite/test_generate_sbom.mjs`); `--check` PASS (475 components / 476 dependencies). Generated `comgu5-windows-x64.cdx.json` and `comgu5-linux-x64.cdx.json` in run 51581521023. | License audit of third-party crates. |
| Windows x64 MSI | Final contents, source/tool checksums and SBOM wiring recorded in [WINDOWS_MSI_FINAL.md](WINDOWS_MSI_FINAL.md); nine prototype source pins and CI helper pins match (`refresh-source-pins.mjs --check`, 195 pins / 23 sites); 30 pure static-evidence cases PASS. Built and statically read back by run 51581521023 (`ComGu5.msi`, 4,845,568 B) with its SBOM. | Default ICE validation, ordinary-user install/uninstall, UAC outcome, first Setup, restart, Core/Home pairing, signing/servicing, Windows ARM64. |

## v5 release pipeline (publish-ready, 2026-12-24)

`.github/workflows/v5-release.yml` is the manual (`workflow_dispatch` on
`rewrite/v5-native`) release pipeline. It builds on hosted runners and
attaches artifacts to a GitHub release; it never publishes, never pushes a
tag and never touches the stable branch. Publishing the release and tag
`comgu5-5.0.0` stays a manual owner step. The release notes are
[RELEASE_NOTES_V5.md](RELEASE_NOTES_V5.md).

| Job | Runner | Output |
| --- | --- | --- |
| `v5-windows-core-link-only` | `windows-2025` | Reuses the reviewed same-job product MSI prototype (`product-msi:<sha>`) to build `comgu-v5-core.exe` + `comgu-v5-desktop.exe`, author `ComGu5.msi` with WiX 3.14.1 and statically read it back; the workflow re-hashes the MSI, writes `ComGu5.msi.sha256`, generates the SBOM with `--msi-sha256`/`--msi-bytes` and uploads `comgu5-windows-x64-msi`. |
| `linux-x64` | `ubuntu-24.04` | Reuses the reviewed private Noble closure and role steps from `ci.yml` to build `comgu5-core` + `comgu5-desktop`, then runs `native/packaging/linux-v5/ubuntu24-amd64/build-deb.sh` with `--sbom` and uploads `comgu5_5.0.0_amd64.deb`, its receipt, SBOM and checksums (`comgu5-linux-x64-deb`). |
| `macos-arm64-not-run` | `macos-15` | Records NOT_RUN only (macOS is Core-only V1; no packaging exists; no macOS artifact). |
| `draft-release` | `ubuntu-24.04` | `scripts/rewrite/v5-release-bundle.mjs` verifies the downloaded artifacts, writes `SHA256SUMS.txt` and the release body, uploads `comgu5-release-bundle`, then creates or updates the unpublished release with `gh release create --draft` (re-checked with `isDraft`). The default tag `comgu5-5.0.0` does not start with `v` so publishing it cannot trigger the v4 `publish.yml` `v*` tag workflow; the release title is `ComGu 5.0.0 — Windows x64 MSI, Ubuntu 24.04 amd64 .deb`. |

The workflow file is not on the default branch, so a `push` filtered to
`.github/workflows/v5-release.yml` registers it for `workflow_dispatch` with a
no-op job; the build jobs run only on `workflow_dispatch`. Hosted run
[51581521023](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51581521023)
at `98a7b9a4` completed and attached the seven assets to the draft release
`comgu5-5.0.0-draft` (`isDraft=true`). **NOT_RUN:** publishing the release and
tag `comgu5-5.0.0` (manual owner step), and every install/launch/pairing check
listed in the release notes. Local verification: `python
scripts/rewrite/test_v5_release_workflow.py` (16 cases: YAML parse, step parity
with `ci.yml`, pins, `bash -n`, generated-path worktree filter, stock-tool
diagnostics, no-publish boundary) and `node
scripts/rewrite/test_v5_release_bundle.mjs` (18 cases).

Static MSI and dormant connector state never establish live MCP or provider
readiness.

The qualified role Depends recorded in
`native/packaging/linux-v5/ubuntu24-amd64/control.in` are:
`libc6 (>= 2.39), libcairo2 (>= 1.10.0), libgcc-s1 (>= 4.2), libgdk-pixbuf-2.0-0 (>= 2.36.9), libglib2.0-0t64 (>= 2.66.0), libgtk-3-0t64 (>= 3.21.5), libjavascriptcoregtk-4.1-0, libsoup-3.0-0 (>= 3.0.3), libwebkit2gtk-4.1-0 (>= 2.39.91)`.
`build_deb.py` re-derives them with stock `dpkg-shlibdeps` against the verified
Noble sysroot/admindir, merges the two roles' constraints to the strongest
minimum version, and refuses drift.

## ARM64 cross-compile checks (2026-12-24)

Source-level cross-compilation of the native workspace for
`aarch64-unknown-linux-gnu` and `aarch64-pc-windows-msvc` is recorded in
[CROSS_PLATFORM.md](CROSS_PLATFORM.md): `cargo check` and `cargo clippy
--workspace --all-targets -- -D warnings` pass for both targets on the local
Windows x86_64 host (the MSVC target uses host gcc/ar shims for the bundled
SQLite build script; no link). No source changes were needed. ARM64 runtime,
real ARM64 linking, MSVC `cl.exe`/`link.exe` builds and ARM64 desktop shells
remain **NOT_RUN**; hosted CI covers Linux x64, Windows x64 and macOS arm64
only. No release gate or publication policy is changed by this record.
