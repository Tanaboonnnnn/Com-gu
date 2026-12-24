# ComGu 5.0.0 — draft release notes (Windows x64 MSI, Ubuntu 24.04 amd64 .deb)

Status: **DRAFT**. Nothing in this document is published. The published stable
release remains v4.1.7; there is no v5 download until the owner explicitly
approves publishing the draft release. The draft is produced by
`.github/workflows/v5-release.yml` (manual `workflow_dispatch` on
`rewrite/v5-native`), which builds the artifacts on hosted runners, verifies
them, attaches them to a **draft** GitHub release and never publishes.

## Draft assets

| Asset | Platform | What it is |
| --- | --- | --- |
| `ComGu5.msi` | Windows x64 | Per-user MSI (`InstallScope="perUser"`, `InstallPrivileges="limited"`, `Platform="x64"`) that installs exactly `ComGu5Core.exe` and `ComGu5Desktop.exe` into `%LOCALAPPDATA%\ComGu5NativeProgram`. No custom actions, services, shortcuts, elevation, launch or automatic upgrade. Unsigned. |
| `comgu5_5.0.0_amd64.deb` | Ubuntu 24.04 amd64 | Provisional package with `/usr/bin/comgu5-desktop`, `/usr/lib/comgu5/comgu5-core`, `/usr/share/applications/com.comgu.v5.desktop` and `/usr/share/doc/comgu5/copyright`. Runtime `Depends` are derived from the qualified role ELFs against the verified Noble sysroot. Unsigned. |
| `SHA256SUMS.txt` | all | SHA-256 checksums for every attached asset. Verify before running anything. |
| `comgu5-windows-x64.cdx.json` | Windows x64 | CycloneDX-style SBOM (deterministic, no timestamp) with the MSI identity (`comgu:windows:msi:sha256` / `:bytes`) and MSI authoring source hashes. |
| `comgu5-linux-x64.cdx.json` | Ubuntu 24.04 amd64 | CycloneDX-style SBOM with the `.deb` identity (`comgu:linux:deb:sha256` / `:bytes`) and packaging metadata. |
| `comgu5_5.0.0_amd64.receipt.json` | Ubuntu 24.04 amd64 | `.deb` build/readback receipt (control fields, derived `Depends`, role ELF hashes, archive members, `.deb` hash). |
| `NOT_RUN-macos-arm64.txt` | macOS arm64 | Explicit NOT_RUN record. macOS is Core-only V1 in the v5 native rewrite and no macOS packaging exists; no macOS artifact is attached. |

## What the pipeline verifies for each draft build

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
  `sha256sum --check --strict` before the draft release is created.
- **Source pins and history**: `node scripts/rewrite/refresh-source-pins.mjs --check`
  and `node scripts/verify-public-history.mjs` are part of the local
  verification bar for the workflow change.
- **Draft only**: the release is created with `gh release create --draft` and
  re-checked with `gh release view --json isDraft`; the workflow has no publish
  step, no tag push and no `--latest`. The draft tag must not start with `v`
  (the default is `comgu5-5.0.0-draft`) so that publishing it later cannot
  trigger the v4 `publish.yml` `v*` tag workflow.

The exact run id, source commit, run URL and per-asset hashes for a given draft
build are appended to this file as a generated "Draft build record" section in
the draft release body.

## NOT_RUN (not claimed by this draft)

- **macOS arm64 packaging**: Core-only V1; no packaging exists; no macOS
  artifact is attached. macOS runtime remains NOT_RUN.
- **Windows**: default ICE validation (the prototype uses `light -sval`),
  ordinary-user install/uninstall, UAC outcome, first Setup, restart, actual
  Core/Home pairing, signing/servicing, Windows ARM64, live providers and real
  accounts.
- **Linux**: installation on Ubuntu 24.04, Desktop launch/WebKit context, Core
  start/IPC, live providers and real accounts, Linux ARM64.
- **Scope cut**: install-over and v4→v5 migration are cut; v5 is a clean
  separate install with fresh setup.
- **Publishing**: manual owner-approved step; this workflow never publishes.

Static MSI and dormant connector state never establish live MCP or provider
readiness.

## Verify and try the draft (after the owner downloads it)

1. Verify the checksums first: `sha256sum -c SHA256SUMS.txt` on Linux, or
   compare `Get-FileHash -Algorithm SHA256` on Windows.
2. **Windows x64**: run `ComGu5.msi` as the ordinary user (per-user, no
   elevation). It installs to `%LOCALAPPDATA%\ComGu5NativeProgram` and creates
   no shortcut and no launch. Start `ComGu5Core.exe` first (do not use **Run as
   administrator**), then `ComGu5Desktop.exe`. The artifacts are unsigned.
3. **Ubuntu 24.04 amd64**: `sudo apt install ./comgu5_5.0.0_amd64.deb` (or
   `sudo dpkg -i` followed by `sudo apt-get -f install`). Before launching
   `comgu5-desktop`, pre-admit an explicit absolute, owned, non-symlink,
   mode-0700 directory with a literal `comgu5` component as
   `COMGU_V5_DATA_HOME`; there is no default, XDG or v4 fallback. Start
   `comgu5-core --profile <path>` separately; installing or launching Desktop
   does not start Core. The package is unsigned.
4. Keep v4 installed and untouched if you still need it; v5 uses separate
   package, executable and data names.

## Provenance

- Workflow: `.github/workflows/v5-release.yml` on `rewrite/v5-native`.
- Packaging sources: `native/packaging/windows-v5/` (MSI) and
  `native/packaging/linux-v5/ubuntu24-amd64/` (`.deb`); SBOM generator
  `scripts/rewrite/generate-sbom.mjs`; bundle assembler
  `scripts/rewrite/v5-release-bundle.mjs`.
- The draft release is created from the exact dispatched commit; the generated
  build record in the draft body names that commit and the workflow run.
