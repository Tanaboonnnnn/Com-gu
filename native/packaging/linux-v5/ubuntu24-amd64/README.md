# Ubuntu 24.04 amd64 native .deb recipe and scripts

Status: private, provisional source recipe. The recipe, build script and
source-level tests are ready. The actual `.deb` build, `dpkg-deb` readback,
install, launch and hosted CI run are **NOT_RUN** on this Windows device. No
package is published, installed or retained. This adds no validator, workflow,
automatic startup or required release gate.

## What exists today

- The real Linux product role is `apps/desktop-linux-v5` (`comgu5-desktop`),
  the single ComGu 5 app that hosts the Core runtime in-process, plus the CUA
  driver sidecar `comgu-cua-driver` (built from the native workspace) that the
  Core starts lazily for Desktop tools. The historical
  two-role build was statically qualified in hosted run
  [51577551317](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51577551317)
  (job `159411234261`) at head `0dcb3124defc07abbf0618076a5244b75dc2ae9f`:
  Desktop 4,771,960 bytes / SHA-256
  `46c833e2e318f20e701a2639ccaeb8f98d14ede43810c2fef60fb5e5774752ee`;
  Core 7,487,480 bytes / SHA-256
  `39c88b3a83d07f9cb9aaf1a3f6a2c813d6bbebe6c9845e6bb6a015697a23354e`.
  Those ELF hashes are historical evidence for that build; the build script
  re-qualifies the actual ELF it packages.
- `scripts/rewrite/linux-roles/qualify.py` performs the static qualification:
  ELF64 little-endian x86-64, PIE/EXEC, Desktop `DT_NEEDED` includes
  `libgtk-3.so.0` and `libwebkit2gtk-4.1.so.0`, then stock
  `dpkg-shlibdeps` against the verified private Noble sysroot/admindir for both
  the desktop ELF and the CUA driver sidecar ELF.
- v5-only data/cache admission exists before Tauri builds the base WebKit
  context: `native/crates/comgu-linux-location` admits `COMGU_V5_DATA_HOME`
  when it is set (strict, must already exist), otherwise the documented v5
  default location `$XDG_DATA_HOME/comgu5` (when `XDG_DATA_HOME` is set and
  non-empty) or `$HOME/.local/share/comgu5`, creating that default directory
  privately (0700) when absent; `apps/desktop-linux-v5/src/main.rs` calls
  `admit_data_home()` before `tauri::Builder::default()` and passes the
  admitted directory via `.data_directory(...)`. Malformed values, legacy
  `comgu` components, symlinks, wrong owner or wrong mode exit 78 with no v4
  fallback.
- Recipe files in this directory:
  - `control.in` — control template with the exact Depends derived from the
    merged qualified desktop and cua-driver roles.
  - `comgu5.desktop.in` — exact plain desktop entry for Desktop only.
  - `copyright` — provisional legal data derived from the repository MIT
    `LICENSE`; third-party notices and legal review remain open.
  - `role_contract.json` — fixed layout contract plus the qualified role
    evidence and derived Depends.
  - `build_deb.py` — static re-qualification, Depends derivation, control
    rendering, staging, `dpkg-deb` build and readback.
  - `build-deb.sh` — Linux host/CI wrapper (stock tools, no privilege
    escalation, no network).
  - `test_build_deb.py` — pure and source-level tests (run on Windows too).

## Fixed install layout

The amd64 package layout is a small fixed allowlist: 0755 root:root
directories, 0755 executable payloads, 0644 ordinary launcher/legal data.
`root:root` describes archive metadata, not elevated application execution.
The build stages in privately owned scratch and uses stock Noble
`dpkg-deb --root-owner-group`, without sudo or fakeroot.

| Role | Installed path | Mode | Notes |
| --- | --- | --- | --- |
| Desktop | `/usr/bin/comgu5-desktop` | 0755 | Real Linux/Tauri GUI target; the single app, which hosts the Core runtime in-process when launched without `--profile`. |
| CUA driver | `/usr/bin/comgu-cua-driver` | 0755 | Console sidecar built from `native/crates/comgu-cua-driver`; the Core starts it lazily from the sibling path for Desktop tools (fail-closed `TOOL_UNAVAILABLE` when absent). |
| Desktop entry | `/usr/share/applications/com.comgu.v5.desktop` | 0644 | Rendered from `comgu5.desktop.in`; `Exec`/`TryExec` are identical absolute paths with no arguments, field codes, shell, handler or D-Bus activation. |
| Launcher icon | `/usr/share/icons/hicolor/256x256/apps/com.comgu.v5.desktop.png` | 0644 | Exact checked-in 256×256 RGBA ComGu artwork; matched by the launcher Icon name. |
| Legal data | `/usr/share/doc/comgu5/copyright` | 0644 | Provisional MIT notice from the repository `LICENSE`. |

No maintainer scripts, package-authored triggers, conffiles, host lifecycle
files, links, setuid/setgid, file capabilities, device nodes, ambient path
overrides or `Provides`/`Conflicts`/`Replaces` takeover of v4 are authored.
The package creates no data/cache/config directories and sets no environment
variables.

## Control file and Depends

`control.in` records the exact runtime `Depends` derived from the qualified
desktop role (the historical two-role merge) at `f3055b85`:

```
libc6 (>= 2.39), libcairo2 (>= 1.10.0), libgcc-s1 (>= 4.2), libgdk-pixbuf-2.0-0 (>= 2.36.9), libglib2.0-0t64 (>= 2.66.0), libgtk-3-0t64 (>= 3.21.5), libjavascriptcoregtk-4.1-0, libsoup-3.0-0 (>= 3.0.3), libwebkit2gtk-4.1-0 (>= 2.39.91)
```

- `build_deb.py` re-runs `qualify.inspect_elf` and `qualify.derive` on both
  actual ELFs against the verified Noble sysroot/admindir, merges their
  `shlibs:Depends` values and refuses `DEPENDS_DRIFT` if the freshly derived
  value differs from `control.in`.
- The version is derived from `apps/desktop-linux-v5/Cargo.toml` and
  `tauri.conf.json` and must match the Windows desktop manifests (`5.0.4`).
- The public maintainer is a required build input:
  `--maintainer "Name <email>"`; it is not guessed or defaulted.
- `Installed-Size` is the sum of per-file sizes rounded up to KiB, not disk
  allocation.
- No guessed GTK package name, no old Electron dependency array, no
  `Provides`/`Conflicts`/`Replaces`/`Breaks`/`Pre-Depends`.

## Build on an Ubuntu 24.04 host or CI

Prerequisites: non-root user on Linux x86_64; stock `/usr/bin/dpkg-deb`,
`/usr/bin/dpkg-shlibdeps`, `/usr/bin/dpkg-query`, `/usr/bin/readelf`,
`/usr/bin/timeout` and `/usr/bin/python3.12`; a verified private Noble sysroot
and dpkg admindir from `apps/desktop-linux-home/sysroot_materialize.py`
(owned, mode 0700, status with at least 425 packages); and the release
ELF built from the same immutable revision (as in the CI role step).

```sh
bash native/packaging/linux-v5/ubuntu24-amd64/build-deb.sh \
  --desktop "$scratch/target/release/comgu5-desktop" \
  --cua-driver "$scratch/target/release/comgu-cua-driver" \
  --sysroot "$RUNNER_TEMP/comgu-noble-sysroot" \
  --admindir "$RUNNER_TEMP/comgu-noble-dpkg" \
  --out "$RUNNER_TEMP/comgu5_5.0.4_amd64.deb" \
  --maintainer "ComGu 5 Maintainers <noreply@example.invalid>" \
  --sbom "$RUNNER_TEMP/comgu5_5.0.4_amd64.cdx.json"
```

The script validates the host and stock tools, validates the role contract and
templates, re-qualifies both ELFs, derives and merges `Depends`, renders
`DEBIAN/control`, stages the fixed layout with fixed mtimes
(`SOURCE_DATE_EPOCH=1704067200`), runs
`dpkg-deb --root-owner-group --build`, then reads the package back with
`dpkg-deb --field`, `--ctrl-tarfile` and `--fsys-tarfile` (exact control
fields, control archive contains only `control`, data members/modes/owners/
sizes/SHA-256 match). It prints a JSON receipt. With `--sbom`, it runs
`scripts/rewrite/generate-sbom.mjs --deb-receipt <receipt>` to emit the
CycloneDX-style SBOM. It never installs, launches, uploads or uses the
network. Refusals exit 77 with `COMGU5_DEB_REFUSED::<CODE>`; usage errors exit
2.

## v5-only data/cache admission before Tauri WebKit context

The package itself creates no data/cache/config directories and sets no
environment variables. At launch, Desktop resolves its data/cache location
before Tauri builds the base WebKit context:

- When `COMGU_V5_DATA_HOME` is set, it must name an existing absolute,
  canonical, owned, non-symlink, mode-0700 directory with a literal `comgu5`
  component and no v4 `comgu` component. A missing or malformed value exits 78
  and never falls back to the default location.
- When `COMGU_V5_DATA_HOME` is unset, the documented v5 default location is
  used: `$XDG_DATA_HOME/comgu5` when `XDG_DATA_HOME` is set and non-empty,
  otherwise `$HOME/.local/share/comgu5`. A missing default directory is
  created privately (mode 0700) on first launch and then admitted with the
  same strict rules (absolute, canonical, owned, non-symlink, mode 0700,
  literal `comgu5`, no legacy `comgu`). A malformed `XDG_DATA_HOME` or `HOME`
  value exits 78; there is no v4 or legacy fallback.

If admission fails, Desktop exits 78 before Tauri builds the base WebKit
context. Launching `comgu5-desktop` without `--profile` admits the same
v5-only profile directory, acquires the per-profile lease, validates existing
`settings.json`, and bootstraps fresh state for a new user: it creates the
`native-state-v5` directory (0700) and, when absent, the default
`settings.json` (0600: version 1, no approved roots, all connections disabled,
read-write). Existing `native-state-v5` state is admitted as before;
malformed, unsafe or legacy state still exits 78 without creating or replacing
anything. It then runs the in-process Core runtime (loopback MCP listener with
`mcp-routes.json` route tokens, durable `v5-jobs.sqlite3` job store, bounded
`core.log`, and the authenticated local socket with bounded reverse-order
shutdown). An explicit `--profile <path>` launch keeps the client-only shell
and does not start Core. Merely installing the package does not start or stop
anything.

## No v4 paths or ownership

The package name is `comgu5` and the desktop ID is `com.comgu.v5.desktop`,
distinct from the pinned v4 `comgu` package/executable and `com.comgu.app` app
ID. The recipe refuses `/opt/ComGu`, a `comgu` path component, `comgu.exe`,
`com.comgu.app`/`com.comgu.app.desktop`, `comgu` in `Depends`, and any
`Provides`/`Conflicts`/`Replaces`. It is a fresh separate install; install-over
and v4→v5 migration are cut, and the package never reads, writes or deletes
v4 data.

## Tests and verification

- `python -B -m unittest -v native/packaging/linux-v5/ubuntu24-amd64/test_build_deb.py`
  — 25 tests **PASS** on Windows (pure/source-level: control rendering,
  Depends merge/conflict/drift, desktop entry, v4 path refusal, role contract
  (including the cua-driver sidecar role), Desktop default-location
  admission-before-Tauri source check, Core entry fresh-state bootstrap source
  check, package docs/no-maintainer-script check, build script stock-tool
  checks, non-Linux host refusal exit 77, LF-only templates, `bash -n`).
- `bash -n native/packaging/linux-v5/ubuntu24-amd64/build-deb.sh` — **PASS**.
- `build-deb.sh --help` — **PASS**; non-Linux invocation exits 77 with
  `COMGU5_DEB_REFUSED::HOST_NOT_LINUX`.
- **NOT_RUN:** actual `.deb` build and `dpkg-deb` readback on Linux, install on
  Ubuntu 24.04, Desktop launch/WebKit context, in-process Core start/IPC, live
  providers, and a hosted CI run (the Captain dispatches hosted probes).

## Fixture matrix (documentation only; every row NOT_RUN)

| Synthetic evidence | Expected interpretation if a later metadata checker is approved |
| --- | --- |
| Same immutable revision and same job, genuine reviewed desktop and cua-driver roles, valid runtime dependency receipt, fixed files and modes | Eligible for metadata projection only, not install, launch, or release proof. |
| Link diagnostic or version-only CLI supplied under a plausible product filename | Refuse role admission. |
| Role/placement exchanged, duplicate payload, other job/revision, wrong ELF architecture, extent, or hash | Refuse role/byte-equivalence evidence. |
| Build input closure only, unknown runtime ABI, or copied old Electron dependencies | Runtime `Depends` remains unresolved; no completed package projection. |
| Launcher has a shell, argument, placeholder/handler, non-absolute target, D-Bus activation, or extra entry | Refuse launcher metadata. |
| Unexpected member/control entry, link, extra write permission, setuid/capability, script/unit/conffile, or legacy path | Refuse package projection; never open, install or repair it as part of static validation. |
| Stock source or fixture accepted, yet a real product or external runtime has not been inspected | Keep that lane NOT_RUN; never propagate a fixture status into product readiness. |

## References and evidence limits

- Role qualification: hosted run
  [51577551317](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51577551317),
  job `159411234261`, head `0dcb3124defc07abbf0618076a5244b75dc2ae9f`; the
  earlier hosted run
  [51574602940](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51574602940),
  job `159401392082`, head `f3055b859dbf4b6cc242ea80cf6d6a461e564fc6`; the
  earlier CI run
  [51289359112](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51289359112),
  job `158436349880`, head `c0f7bc5b312b745b358ea2027c85dc98d7143ccb`; the
  earlier signed Noble input run
  [51074785643](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51074785643)
  verified 425 package payloads and refused the bounded supplemental download.
- [Ubuntu Noble dpkg-deb documentation](https://manpages.ubuntu.com/manpages/noble/man1/dpkg-deb.1.html)
  documents `--root-owner-group`. [Debian Policy v4.7.4.1, shared libraries](https://www.debian.org/doc/debian-policy/ch-sharedlibs.html)
  describes dependency derivation from symbols/shlibs. [Desktop Entry recognized keys](https://specifications.freedesktop.org/desktop-entry/latest/recognized-keys.html)
  documents `Exec`, `TryExec` and D-Bus activation.
- Reference identity is the immutable [v4 `package.json`](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/package.json)
  and [v4 `electron-builder.yml`](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/electron-builder.yml),
  not its packaging workflow or runtime dependency list.
- Ubuntu packaging, install, AppImage, product run/IPC, real account/provider,
  and artifact availability remain **NOT_RUN**. No release policy or consent is
  changed.

The runtime also calls the Ubuntu-owned `/usr/bin/secret-tool` for provider credentials. The package explicitly adds `libsecret-tools` to the ELF-derived dependencies. Normal Ubuntu Desktop supplies a user-session Secret Service; minimal/no-keyring sessions refuse credential operations without a plaintext fallback. The package does not start or configure a keyring or alter desktop sign-in.
