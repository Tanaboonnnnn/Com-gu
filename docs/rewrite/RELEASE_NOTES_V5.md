# ComGu 5.0.1 — Windows x64 MSI, Ubuntu 24.04 amd64 .deb

ComGu 5.0.1 is the native rewrite of ComGu: a Rust/Tokio Core, a native
ComGu-CLI and a thin Tauri 2 desktop app using the system WebView. Neither
Electron nor a bundled Node.js runtime is part of the production Core. This
release ships the Windows x64 per-user MSI and the Ubuntu 24.04 amd64 `.deb`;
macOS is Core-only in V1 and has no installer in this release. The native CLI
is built from the native workspace and is not included in these installers.

## What's new in 5.0.1

- **v4-style desktop UI**: the desktop app uses the v4-style shell with five
  tabs — Home, Connections, Activity, Tools, Status — and a bottom navigation
  bar. The app opens on Connections, which leads through setup (pick a folder
  to share, start Core, add the connector in ChatGPT, connect Gemini, optional
  tunnel routing). The header shows the version, language selector
  (English/ไทย), theme toggle (dark by default, light optional), live status
  and power control. The layout is responsive and stacks below 900 px. The
  same UI ships on Windows and Linux. The Profile tab is removed; the settings
  summary and profile path are shown in Status.
- **Core and Desktop merged into one app**: `ComGu5Desktop.exe` on Windows
  and `comgu5-desktop` on Linux host Core in-process on the installed or
  admitted profile, so a separate Core start is no longer required. The
  Windows MSI installs only `ComGu5Desktop.exe` and the Linux `.deb` installs
  only `/usr/bin/comgu5-desktop`. Closing the app shuts down the hosted Core.
  Launching with an explicit `--profile` still attaches to an external Core.

## Release assets

| Asset | Platform | What it is |
| --- | --- | --- |
| `ComGu5.msi` | Windows x64 | Per-user MSI (`InstallScope="perUser"`, `InstallPrivileges="limited"`, `Platform="x64"`) that installs exactly `ComGu5Desktop.exe` into `%LOCALAPPDATA%\ComGu5NativeProgram`. No custom actions, services, shortcuts, elevation, launch or automatic upgrade. Unsigned. |
| `comgu5_5.0.1_amd64.deb` | Ubuntu 24.04 amd64 | Provisional package with `/usr/bin/comgu5-desktop`, `/usr/share/applications/com.comgu.v5.desktop` and `/usr/share/doc/comgu5/copyright`. Runtime `Depends` are derived from the qualified desktop role ELF against the verified Noble sysroot. Unsigned. |
| `SHA256SUMS.txt` | all | SHA-256 checksums for every attached asset. Verify before running anything. |
| `comgu5-windows-x64.cdx.json` | Windows x64 | CycloneDX-style SBOM (deterministic, no timestamp) with the MSI identity (`comgu:windows:msi:sha256` / `:bytes`) and MSI authoring source hashes. |
| `comgu5-linux-x64.cdx.json` | Ubuntu 24.04 amd64 | CycloneDX-style SBOM with the `.deb` identity (`comgu:linux:deb:sha256` / `:bytes`) and packaging metadata. |
| `comgu5_5.0.1_amd64.receipt.json` | Ubuntu 24.04 amd64 | `.deb` build/readback receipt (control fields, derived `Depends`, role ELF hashes, archive members, `.deb` hash). |
| `NOT_RUN-macos-arm64.txt` | macOS arm64 | Explicit NOT_RUN record. macOS is Core-only V1 in the v5 native rewrite and no macOS packaging exists; no macOS artifact is attached. |

## What the release pipeline verifies for each build

- **Windows x64** (`windows-2025`, MSVC, Rust 1.100.1): the reviewed same-job
  product MSI prototype builds `comgu-v5-desktop.exe` (`apps/desktop-windows-v5`,
  Tauri 2, release), stages the single payload, compiles
  `native/packaging/windows-v5/ComGu5.wxs` with WiX 3.14.1 `candle.exe`, binds
  with `light.exe -sval`, reads the MSI tables and the embedded cabinet back
  through `msi.dll`, and prints
  `PRODUCT_MSI_STATIC_PASS msi_bytes=<n> msi_sha256=<hex> role_count=1 ICE=NOT_RUN install=NOT_RUN app_pair=NOT_RUN`.
  The workflow re-hashes the MSI on disk against that readback, writes
  `ComGu5.msi.sha256`, and generates and re-checks the SBOM with
  `--msi-sha256`/`--msi-bytes`.
- **Linux x64** (`ubuntu-24.04`): the reviewed private Noble closure freezes
  signed Ubuntu 24.04 base `main`+`universe` metadata, acquires and verifies
  the signed base payloads, materializes the private sysroot and dpkg admindir,
  builds `comgu5-desktop` (`apps/desktop-linux-v5`) with Rust 1.100.1,
  qualifies the desktop ELF, then runs
  `native/packaging/linux-v5/ubuntu24-amd64/build-deb.sh` with stock
  `dpkg-deb`/`dpkg-shlibdeps`/`readelf`. The script re-derives `Depends`,
  refuses drift against `control.in`, builds the `.deb`, reads back control
  fields and archive members, emits the receipt and the SBOM, and the workflow
  re-checks the receipt hash against the `.deb` on disk.
- **Checksums**: `SHA256SUMS.txt` is verified with
  `sha256sum --check --strict` before the release is created.
- **Source pins and history**: `node scripts/rewrite/refresh-source-pins.mjs --check`
  and `node scripts/verify-public-history.mjs` are part of the local
  verification bar for the workflow change.
- **Release creation**: the workflow creates or updates an unpublished GitHub
  release and re-checks that it is still unpublished; it has no publish step,
  no tag push and no `--latest`. Publishing the release and tag is a manual
  owner step. The tag `comgu5-5.0.1` does not start with `v`, so it does not
  trigger the v4 `publish.yml` `v*` tag workflow.

The exact run id, source commit, run URL and per-asset hashes for the build are
recorded in the generated build record section of the release body.

## Known limits

- **Unsigned artifacts**: there is no code signing, notarization or publisher
  identity. Windows SmartScreen and Linux package tools may warn. Verify
  `SHA256SUMS.txt` before running anything.
- **Windows MSI is per-user**: `InstallScope="perUser"`,
  `InstallPrivileges="limited"`, `Platform="x64"`. It installs only
  `ComGu5Desktop.exe` into `%LOCALAPPDATA%\ComGu5NativeProgram`, with no
  shortcuts, services, elevation, launch or automatic upgrade.
- **No install-over and no v4→v5 migration**: v5 is a separate clean install
  with fresh setup. v4.1.7 remains untouched and v5 uses separate package,
  executable and data names.
- **No auto-update**: v5 has no updater or servicing; updates are manual.
- **macOS is Core-only in V1**: no macOS packaging exists and no macOS
  installer or artifact is attached; macOS runtime is NOT_RUN.
- **Linux**: the Ubuntu 24.04 amd64 `.deb` is the only Linux package; Linux
  ARM64 and Windows ARM64 are NOT_RUN.
- **Live providers and real accounts**: NOT_RUN. Static MSI and dormant
  connector state never establish live MCP or provider readiness.

## NOT_RUN (not claimed by this release)

- **macOS arm64 packaging**: Core-only V1; no packaging exists; no macOS
  artifact is attached. macOS runtime remains NOT_RUN.
- **Windows**: default ICE validation (the prototype uses `light -sval`),
  ordinary-user install/uninstall, UAC outcome, first Setup, restart, actual
  Core/Home pairing, signing/servicing, Windows ARM64, live providers and real
  accounts.
- **Linux**: installation on Ubuntu 24.04, Desktop launch/WebKit context, Core
  start/IPC, live providers and real accounts, Linux ARM64.
- **Desktop automation (CUA)**: the driver/adapter source exists in the native
  workspace, but the shipped Core keeps the default `UnavailableDesktopBackend`;
  Desktop tool calls return `TOOL_UNAVAILABLE` until a driver is wired, and
  live GUI sessions are NOT_RUN.
- **Scope cut**: install-over and v4→v5 migration are cut; v5 is a clean
  separate install with fresh setup.
- **Publishing**: manual owner step; the workflow never publishes.

## Install and verify

1. Download the assets for your platform from the release page (tag
   `comgu5-5.0.1`): `ComGu5.msi` for Windows x64,
   `comgu5_5.0.1_amd64.deb` for Ubuntu 24.04 amd64, and `SHA256SUMS.txt`. The
   SBOMs (`comgu5-windows-x64.cdx.json`, `comgu5-linux-x64.cdx.json`), the
   `.deb` receipt (`comgu5_5.0.1_amd64.receipt.json`) and the macOS
   `NOT_RUN-macos-arm64.txt` record are attached to the same release.
2. Verify the checksums first: download the assets you need plus
   `SHA256SUMS.txt` into one directory and run
   `sha256sum -c SHA256SUMS.txt` on Linux, or compare
   `Get-FileHash -Algorithm SHA256` on Windows.
3. **Windows x64**: run `ComGu5.msi` as the ordinary user (per-user, no
   elevation). It installs `ComGu5Desktop.exe` to
   `%LOCALAPPDATA%\ComGu5NativeProgram` and creates no shortcut and no launch.
   Start `ComGu5Desktop.exe` (do not use **Run as administrator**); it hosts
   Core in-process on the installed profile and opens on Connections. The
   artifacts are unsigned.
4. **Ubuntu 24.04 amd64**: `sudo apt install ./comgu5_5.0.1_amd64.deb` (or
   `sudo dpkg -i` followed by `sudo apt-get -f install`). Before launching
   `comgu5-desktop`, pre-admit an explicit absolute, owned, non-symlink,
   mode-0700 directory with a literal `comgu5` component as
   `COMGU_V5_DATA_HOME`; there is no default, XDG or v4 fallback. Launch
   `comgu5-desktop`; it hosts Core in-process on the admitted profile. To
   attach to a separate Core that is already running instead, run
   `comgu5-desktop --profile <path>`. The package is unsigned.
5. Keep v4 installed and untouched if you still need it; v5 uses separate
   package, executable and data names.

## Provenance

- Workflow: `.github/workflows/v5-release.yml` on `main`.
- Packaging sources: `native/packaging/windows-v5/` (MSI) and
  `native/packaging/linux-v5/ubuntu24-amd64/` (`.deb`); SBOM generator
  `scripts/rewrite/generate-sbom.mjs`; bundle assembler
  `scripts/rewrite/v5-release-bundle.mjs`.
- The release is built from the exact dispatched commit; the generated build
  record in the release body names that commit and the workflow run.

---

The ComGu 5.0.0 release notes are kept below for history.

# ComGu 5.0.0 — Windows x64 MSI, Ubuntu 24.04 amd64 .deb

ComGu 5.0.0 is the native rewrite of ComGu: a Rust/Tokio Core, a native
ComGu-CLI and a thin Tauri 2 desktop shell using the system WebView. Neither
Electron nor a bundled Node.js runtime is part of the production Core. This
release ships the Windows x64 per-user MSI and the Ubuntu 24.04 amd64 `.deb`;
macOS is Core-only in V1 and has no installer in this release. The native CLI
is built from the native workspace and is not included in these installers.

## Release assets

| Asset | Platform | What it is |
| --- | --- | --- |
| `ComGu5.msi` | Windows x64 | Per-user MSI (`InstallScope="perUser"`, `InstallPrivileges="limited"`, `Platform="x64"`) that installs exactly `ComGu5Core.exe` and `ComGu5Desktop.exe` into `%LOCALAPPDATA%\ComGu5NativeProgram`. No custom actions, services, shortcuts, elevation, launch or automatic upgrade. Unsigned. |
| `comgu5_5.0.0_amd64.deb` | Ubuntu 24.04 amd64 | Provisional package with `/usr/bin/comgu5-desktop`, `/usr/lib/comgu5/comgu5-core`, `/usr/share/applications/com.comgu.v5.desktop` and `/usr/share/doc/comgu5/copyright`. Runtime `Depends` are derived from the qualified role ELFs against the verified Noble sysroot. Unsigned. |
| `SHA256SUMS.txt` | all | SHA-256 checksums for every attached asset. Verify before running anything. |
| `comgu5-windows-x64.cdx.json` | Windows x64 | CycloneDX-style SBOM (deterministic, no timestamp) with the MSI identity (`comgu:windows:msi:sha256` / `:bytes`) and MSI authoring source hashes. |
| `comgu5-linux-x64.cdx.json` | Ubuntu 24.04 amd64 | CycloneDX-style SBOM with the `.deb` identity (`comgu:linux:deb:sha256` / `:bytes`) and packaging metadata. |
| `comgu5_5.0.0_amd64.receipt.json` | Ubuntu 24.04 amd64 | `.deb` build/readback receipt (control fields, derived `Depends`, role ELF hashes, archive members, `.deb` hash). |
| `NOT_RUN-macos-arm64.txt` | macOS arm64 | Explicit NOT_RUN record. macOS is Core-only V1 in the v5 native rewrite and no macOS packaging exists; no macOS artifact is attached. |

## What the release pipeline verifies for each build

- **Windows x64** (`windows-2025`, MSVC, Rust 1.100.1): the reviewed same-job
  product MSI prototype builds `comgu-v5-core.exe` (`comgu-windows-core-entry`,
  feature `internal-core-entry`, release) and `comgu-v5-desktop.exe`
  (`apps/desktop-windows-v5`, Tauri 2, release), stages the two payloads,
  compiles `native/packaging/windows-v5/ComGu5.wxs` with WiX 3.14.1
  `candle.exe`, binds with `light.exe -sval`, reads the MSI tables and both
  embedded cabinets back through `msi.dll`, and prints
  `PRODUCT_MSI_STATIC_PASS msi_bytes=<n> msi_sha256=<hex> role_count=2 ICE=NOT_RUN install=NOT_RUN app_pair=NOT_RUN`.
  The workflow re-hashes the MSI on disk against that readback, writes
  `ComGu5.msi.sha256`, and generates and re-checks the SBOM with
  `--msi-sha256`/`--msi-bytes`.
- **Linux x64** (`ubuntu-24.04`): the reviewed private Noble closure freezes
  signed Ubuntu 24.04 base `main`+`universe` metadata, acquires and verifies
  the signed base payloads, materializes the private sysroot and dpkg admindir,
  builds `comgu5-core` (`comgu-linux-core-entry`) and `comgu5-desktop`
  (`apps/desktop-linux-v5`) with Rust 1.100.1, qualifies both ELFs, then runs
  `native/packaging/linux-v5/ubuntu24-amd64/build-deb.sh` with stock
  `dpkg-deb`/`dpkg-shlibdeps`/`readelf`. The script re-derives `Depends`,
  refuses drift against `control.in`, builds the `.deb`, reads back control
  fields and archive members, emits the receipt and the SBOM, and the workflow
  re-checks the receipt hash against the `.deb` on disk.
- **Checksums**: `SHA256SUMS.txt` is verified with
  `sha256sum --check --strict` before the release is created.
- **Source pins and history**: `node scripts/rewrite/refresh-source-pins.mjs --check`
  and `node scripts/verify-public-history.mjs` are part of the local
  verification bar for the workflow change.
- **Release creation**: the workflow creates or updates an unpublished GitHub
  release and re-checks that it is still unpublished; it has no publish step,
  no tag push and no `--latest`. Publishing the release and tag is a manual
  owner step. The tag `comgu5-5.0.0` does not start with `v`, so it does not
  trigger the v4 `publish.yml` `v*` tag workflow.

The exact run id, source commit, run URL and per-asset hashes for the build are
recorded in the generated build record section of the release body.

## Known limits

- **Unsigned artifacts**: there is no code signing, notarization or publisher
  identity. Windows SmartScreen and Linux package tools may warn. Verify
  `SHA256SUMS.txt` before running anything.
- **Windows MSI is per-user**: `InstallScope="perUser"`,
  `InstallPrivileges="limited"`, `Platform="x64"`. It installs only
  `ComGu5Core.exe` and `ComGu5Desktop.exe` into
  `%LOCALAPPDATA%\ComGu5NativeProgram`, with no shortcuts, services, elevation,
  launch or automatic upgrade.
- **No install-over and no v4→v5 migration**: v5 is a separate clean install
  with fresh setup. v4.1.7 remains untouched and v5 uses separate package,
  executable and data names.
- **No auto-update**: v5 has no updater or servicing; updates are manual.
- **macOS is Core-only in V1**: no macOS packaging exists and no macOS
  installer or artifact is attached; macOS runtime is NOT_RUN.
- **Linux**: the Ubuntu 24.04 amd64 `.deb` is the only Linux package; Linux
  ARM64 and Windows ARM64 are NOT_RUN.
- **Live providers and real accounts**: NOT_RUN. Static MSI and dormant
  connector state never establish live MCP or provider readiness.

## NOT_RUN (not claimed by this release)

- **macOS arm64 packaging**: Core-only V1; no packaging exists; no macOS
  artifact is attached. macOS runtime remains NOT_RUN.
- **Windows**: default ICE validation (the prototype uses `light -sval`),
  ordinary-user install/uninstall, UAC outcome, first Setup, restart, actual
  Core/Home pairing, signing/servicing, Windows ARM64, live providers and real
  accounts.
- **Linux**: installation on Ubuntu 24.04, Desktop launch/WebKit context, Core
  start/IPC, live providers and real accounts, Linux ARM64.
- **Desktop automation (CUA)**: the driver/adapter source exists in the native
  workspace, but the shipped Core keeps the default `UnavailableDesktopBackend`;
  Desktop tool calls return `TOOL_UNAVAILABLE` until a driver is wired, and
  live GUI sessions are NOT_RUN.
- **Scope cut**: install-over and v4→v5 migration are cut; v5 is a clean
  separate install with fresh setup.
- **Publishing**: manual owner step; the workflow never publishes.

## Install and verify

1. Download the assets for your platform from the release page (tag
   `comgu5-5.0.0`): `ComGu5.msi` for Windows x64,
   `comgu5_5.0.0_amd64.deb` for Ubuntu 24.04 amd64, and `SHA256SUMS.txt`. The
   SBOMs (`comgu5-windows-x64.cdx.json`, `comgu5-linux-x64.cdx.json`), the
   `.deb` receipt (`comgu5_5.0.0_amd64.receipt.json`) and the macOS
   `NOT_RUN-macos-arm64.txt` record are attached to the same release.
2. Verify the checksums first: download the assets you need plus
   `SHA256SUMS.txt` into one directory and run
   `sha256sum -c SHA256SUMS.txt` on Linux, or compare
   `Get-FileHash -Algorithm SHA256` on Windows.
3. **Windows x64**: run `ComGu5.msi` as the ordinary user (per-user, no
   elevation). It installs to `%LOCALAPPDATA%\ComGu5NativeProgram` and creates
   no shortcut and no launch. Start `ComGu5Core.exe` first (do not use **Run as
   administrator**), then `ComGu5Desktop.exe`. The artifacts are unsigned.
4. **Ubuntu 24.04 amd64**: `sudo apt install ./comgu5_5.0.0_amd64.deb` (or
   `sudo dpkg -i` followed by `sudo apt-get -f install`). Before launching
   `comgu5-desktop`, pre-admit an explicit absolute, owned, non-symlink,
   mode-0700 directory with a literal `comgu5` component as
   `COMGU_V5_DATA_HOME`; there is no default, XDG or v4 fallback. Start
   `comgu5-core --profile <path>` separately; installing or launching Desktop
   does not start Core. The package is unsigned.
5. Keep v4 installed and untouched if you still need it; v5 uses separate
   package, executable and data names.

## Provenance

- Workflow: `.github/workflows/v5-release.yml` on `rewrite/v5-native`.
- Packaging sources: `native/packaging/windows-v5/` (MSI) and
  `native/packaging/linux-v5/ubuntu24-amd64/` (`.deb`); SBOM generator
  `scripts/rewrite/generate-sbom.mjs`; bundle assembler
  `scripts/rewrite/v5-release-bundle.mjs`.
- The release is built from the exact dispatched commit; the generated build
  record in the release body names that commit and the workflow run.
