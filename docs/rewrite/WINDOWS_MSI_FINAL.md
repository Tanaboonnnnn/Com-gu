# ComGu 5 Windows x64 MSI — final contents, checksums and SBOM wiring

Status: 5.0.1 record. The Windows x64 per-user MSI for the 5.0.1 release (tag
`comgu5-5.0.1`) is built and verified by `.github/workflows/v5-release.yml`;
ComGu 5.0.0 was published at tag `comgu5-5.0.0` with the earlier Core +
Desktop payload. The 5.0.1 MSI installs `ComGu5Desktop.exe` (the single app,
which hosts Core in-process) and `comgu-cua-driver.exe` (the CUA desktop
driver sidecar). Publishing the release and tag is a manual owner step.

This record reviews `native/packaging/windows-v5/` and
`scripts/rewrite/windows-product-msi-prototype.ps1` at the 5.0.1 source. No
pinned MSI source was modified by this documentation change.

## Final MSI contents

`native/packaging/windows-v5/ComGu5.wxs` authors exactly two x64 payloads in
one per-user feature. `verify_static_evidence.mjs` enforces the same fixed
shape from a separately qualified static reader.

| Item | Final value |
| --- | --- |
| Product | `Name="ComGu 5"`, `Manufacturer="ComGu"`, `Language="1033"`, `Version="$(var.ProductVersion)"` = `5.0.1` |
| ProductCode | Fresh canonical uppercase GUID per build (`$(var.ProductCode)`); never a reserved v4/Home identity |
| UpgradeCode | `{710B4979-2448-49B2-80FB-CC89287DA7C6}` (fixed v5-only) |
| Package | `InstallerVersion="500"`, `Compressed="yes"`, `InstallScope="perUser"`, `InstallPrivileges="limited"`, `Platform="x64"`; summary `x64;1033`, WordCount 10 |
| Install directory | `TARGETDIR` → `LocalAppDataFolder` → `V5InstallDir` (`Name="ComGu5NativeProgram"`, `ShortName="C5NATIVE"`), i.e. `%LOCALAPPDATA%\ComGu5NativeProgram` |
| Feature | `V5Product` (`Title="ComGu 5"`, `Level=1`, `AllowAdvertise="no"`), referencing both components |
| Desktop component | `V5DesktopComponent`, GUID `{D1A6E376-2498-4977-99B0-D052B137ED9F}`, `Win64="yes"`; file `V5DesktopExe` = `ComGu5Desktop.exe` (`ShortName="C5HOME.EXE"`), DiskId 1, `Compressed="yes"`, `Vital="yes"` |
| CUA driver component | `V5CuaDriverComponent`, GUID `{E20518CA-2C00-4378-83D0-1F8FD4ABC27C}`, `Win64="yes"`; file `V5CuaDriverExe` = `comgu-cua-driver.exe` (`ShortName="C5CUA.EXE"`), DiskId 2, `Compressed="yes"`, `Vital="yes"` |
| Core component | Removed in 5.0.1; the retired `ComGu5Core.exe` component GUID `{0AA74958-F548-4683-A7AA-F70ECA6A6F9A}` is reserved and refused |
| Registry key paths | HKCU `Software\ComGu5Native\Installer`: `DesktopBinary` = integer 1 (Desktop component key path), `CuaDriverBinary` = integer 1 (CUA driver component key path); installation metadata only, not app state or authorization |
| Media/cabinets | DiskId 1 `ComGu5Desktop.cab` (single member `V5DesktopExe`), DiskId 2 `ComGu5CuaDriver.cab` (single member `V5CuaDriverExe`); both `EmbedCab="yes"` |
| Major upgrade | `<MajorUpgrade DowngradeErrorMessage="A newer version of [ProductName] is already installed." />`; `Upgrade` rows `[UpgradeCode, null, <version>, null, 1, null, WIX_UPGRADE_DETECTED]` (older ComGu 5 replaced) and `[UpgradeCode, <version>, null, null, 2, null, WIX_DOWNGRADE_DETECTED]` (same/newer only detected); `LaunchCondition` `NOT WIX_DOWNGRADE_DETECTED`; `SecureCustomProperties` = `WIX_DOWNGRADE_DETECTED;WIX_UPGRADE_DETECTED`; sequence actions FindRelatedProducts 25, LaunchConditions 100, MigrateFeatureStates 1200, RemoveExistingProducts 1401 (InstallExecuteSequence) and 25, 100, 1200 (InstallUISequence); v4 has a different UpgradeCode and is never detected or removed |
| Uninstall cleanup | One `RemoveFolder` row: `V5EmptyBinaryDirectory`, component `V5DesktopComponent`, SQL NULL `FileName`, `DirProperty=V5InstallDir`, `InstallMode=2` (uninstall only); never a shared parent, file, wildcard or registry tree |
| Product properties | `ProductCode`, `ProductVersion`, `ProductName`, `ProductLanguage`, `Manufacturer`, `UpgradeCode`, `SecureCustomProperties`; optional empty `ALLUSERS` only; unknown properties refused |
| Tables | Required: `Component`, `Directory`, `Feature`, `FeatureComponents`, `File`, `LaunchCondition`, `Media`, `Property`, `Registry`, `RemoveFile`, `Upgrade`. Optional: `ActionText`, `AdminExecuteSequence`, `AdminUISequence`, `AdvtExecuteSequence`, `Error`, `InstallExecuteSequence`, `InstallUISequence`, `MsiFileHash`, `UIText`, `_Validation` |

Not authored: custom actions, services, tasks, shortcuts, protocols, elevation
requests, launch, listeners, secrets, scheduled behavior, mutable settings,
legacy discovery/import, old uninstall/cleanup, app-state creation/deletion,
license redistribution, signing or servicing. `ComGu5Core.exe.manifest` and
`apps/desktop-windows-v5/ComGu5Desktop.exe.manifest` request only
`asInvoker`/`uiAccess=false`; the Desktop manifest keeps the upstream
common-controls dependency. The shell uses System WebView2, not a bundled
runtime.

### Payload staging and build boundary

- `stage_product_payloads.psm1` accepts only the exact seven-key same-job role
  observations (`role`, `commit`, `run`, `attempt`, `job`, `bytes`, `sha256`)
  for the desktop and cua-driver roles, rechecks the fixed role output paths
  (`targets/desktop/x86_64-pc-windows-msvc/release/comgu-v5-desktop.exe` and
  `comgu-cua-driver.exe`) under
  `RUNNER_TEMP/comgu-v5-product-<run>-a1-<32 lowercase hex>`, validates the
  AMD64 GUI PE32+ header, exact bytes and SHA-256, and creates only
  `ComGu5Desktop.exe` and `comgu-cua-driver.exe` in a new `msi-input` child.
  Each leaf is reopened, rechecked and retained read-only; `Holds` stay open
  through the build/readback and are disposed in `finally`.
- `ProductMsiPrototypeTools.Compile` runs stock WiX 3.14.1
  `candle.exe -nologo -wx -arch x64 -dProductCode=<GUID> -dProductVersion=5.0.1 -out ComGu5.wixobj ComGu5.wxs`.
- `ProductMsiPrototypeTools.BindStatic` runs
  `light.exe -nologo -wx -sval -b <payload stage> -out ComGu5.msi ComGu5.wixobj`.
  `-sval` suppresses default ICE validation; default ICE remains **NOT_RUN**.
- `ReadProductMsiEvidence.cs` opens the held MSI read-only through `msi.dll`,
  reads the scoped tables, authentic SQL NULL `RemoveFile.FileName`, summary
  metadata, sequence actions, the `Upgrade` and `LaunchCondition` rows and
  both embedded cabinets; `ProductCabinetMember.cs` verifies each
  single-member cabinet with bounded native hash-only decompression.
  `verify_product_msi_readback.mjs` emits
  `PRODUCT_MSI_STATIC_PASS msi_bytes=<n> msi_sha256=<hex> role_count=2 ICE=NOT_RUN install=NOT_RUN app_pair=NOT_RUN`.
- The prototype runs only in the stock hosted `v5-windows-core-link-only` job
  with selector `product-msi:<exact sha>` on `ImageVersion 20261213.340.1`,
  fixed NTFS `RUNNER_TEMP=D:\a\_temp`, PowerShell 7.6.11, Node 22.24.0 and
  stock Git; it refuses ambient overrides. It retains and pushes no artifact.

## Checksums

### Source pins (current working tree)

All eight `$pin` entries in `scripts/rewrite/windows-product-msi-prototype.ps1`
match the current files, and `node scripts/rewrite/refresh-source-pins.mjs --check`
passes (384 pins across 23 sites). SHA-256:

| Source | SHA-256 |
| --- | --- |
| `native/packaging/windows-v5/ComGu5.wxs` | `54e022ab9f154d1ae9bb0624a412465e5901641b1fb283c49f5206a5dab4cbd9` |
| `native/packaging/windows-v5/ComGu5Core.exe.manifest` | `3b7ff420cfb1585aebb2a8064c79ac61c0f03103a0a0e0e8247f3494f6d6b74c` |
| `native/packaging/windows-v5/ProductCabinetMember.cs` | `cec494045e781e8a492222b45384d3d0ad1ac437a7ef5cef1bcb622611c1502a` |
| `native/packaging/windows-v5/ProductMsiPrototypeTools.cs` | `e05f84d56717f048471ba8806d58e394dd7a3a37757ae18136161b0aacf4a682` |
| `native/packaging/windows-v5/ReadProductMsiEvidence.cs` | `0cb28e17945f3c709b4bd8eb117a2da9005144476358e1854dfcf17a846137c9` |
| `native/packaging/windows-v5/stage_product_payloads.psm1` | `5b318c943ac53061e93fb93e9c318022b652c5ccf553839706dce121f2436991` |
| `native/packaging/windows-v5/verify_product_msi_readback.mjs` | `02a09345ea1edd0d9f681099c6633a1623b062c463fd2b1e7ec13d0c15c7a815` |
| `native/packaging/windows-v5/verify_static_evidence.mjs` | `1690b16f5e5853ef4fbaf6a4e9d8ab7bf36060539087bc1738b547d124a0979b` |
| `native/packaging/windows-v5/test_static_evidence.mjs` | `76fb0af61bfe67b23b7edf82c2c22914baec36acfdd430de0e52275343f577c9` |
| `scripts/rewrite/windows-product-msi-prototype.ps1` | `7ee6ea8663d62de10084c7467928ee8d9b6c216a7ac6b23c38574c9417690187` |
| `scripts/rewrite/windows-core-link-only.ps1` | `65826e99b72cbf3a3dbfa1942e70531d1dcad6b7781307e3d4210ec9392b44e4` |
| `scripts/rewrite/windows-product-desktop-link-only.ps1` | `e1048d802d53b97624f197a93bd7bc94f928a8dfc51cc3e0d6ed3b4d8cb6bb45` |

### Tool pins

| Tool | Version | SHA-256 |
| --- | --- | --- |
| `candle.exe` | 3.14.1.8722 | `a464676e2a2191d58e6ca643e89505bfb9628d3e721873a14994d3f4667987e5` |
| `light.exe` | 3.14.1.8722 | `8ee3d7fa5592511152a4d1fc605780eae1b27ac7b41d75d518c958515de39529` |

### Built MSI and payload hashes

- The MSI hash is produced per build and is not fixed: `ProductCode` is a fresh
  GUID per build, and the two cabinet members are the exact same-job linked
  PEs. The prototype prints `msi_bytes=<n> msi_sha256=<hex>` in
  `PRODUCT_MSI_STATIC_PASS` and retains nothing.
- Historical static readback (not a current artifact): run
  [51240325051](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51240325051)
  at `5794b5f9b7fae92880267f0c05f484effaceb916` recorded MSI **2,121,728
  bytes**, SHA-256
  `440f322aa6b37911672243186bede45fb4b2840945b0d0964b51d16476dfcd19`,
  zero retained artifacts. That hash must not be reused as a current build
  identity.
- Payload hashes are the exact same-job role observations
  (`PRODUCT_DESKTOP_ROLE|<bytes>|<sha256>` and
  `PRODUCT_CUA_DRIVER_ROLE|<bytes>|<sha256>`), rechecked by the staging helper
  and by the cabinet member reader; they are not static constants in this
  record.

## SBOM wiring

`scripts/rewrite/generate-sbom.mjs` is the deterministic, no-network
CycloneDX-style generator. It reads `native/Cargo.lock`,
`apps/desktop-linux-v5/Cargo.lock`, `apps/desktop-windows-v5/Cargo.lock` and
the packaging metadata, including the MSI authoring sources listed above. It
supports `--check` (self-check determinism/invariants, or compare with `--out`)
and `--msi-sha256 <hex> --msi-bytes <n>`.

The MSI prototype script is pinned in `.github/workflows/ci.yml`; wiring the
generator call into it requires a reviewed change and a separate pin refresh.
The recorded wiring for the build owner is, in the same job scratch after
`PRODUCT_MSI_STATIC_PASS`:

```sh
node scripts/rewrite/generate-sbom.mjs \
  --out "$RUNNER_TEMP/comgu-v5-product-<run>-a1-<nonce>/comgu5.cdx.json" \
  --msi-sha256 "<msi_sha256 from PRODUCT_MSI_STATIC_PASS>" \
  --msi-bytes "<msi_bytes from PRODUCT_MSI_STATIC_PASS>"
node scripts/rewrite/generate-sbom.mjs \
  --out "$RUNNER_TEMP/comgu-v5-product-<run>-a1-<nonce>/comgu5.cdx.json" --check
sha256sum "$RUNNER_TEMP/comgu-v5-product-<run>-a1-<nonce>/comgu5.cdx.json"
```

Record the SBOM SHA-256 in the job output; do not upload or retain the SBOM or
MSI. The generated SBOM records:

- `comgu:windows:msi:product=ComGu 5`
- `comgu:windows:msi:upgrade-code={710B4979-2448-49B2-80FB-CC89287DA7C6}`
- `comgu:windows:msi:payloads=ComGu5Desktop.exe,comgu-cua-driver.exe`
- `comgu:windows:msi:sha256` and `comgu:windows:msi:bytes` from the readback
- `comgu:windows:msi:source:<path>` SHA-256 for every MSI authoring source
- `comgu:linux:*` metadata and `comgu:linux:deb:*` when `--deb-receipt` is
  supplied by `native/packaging/linux-v5/ubuntu24-amd64/build-deb.sh --sbom`

## Verification and NOT_RUN

- `node scripts/rewrite/refresh-source-pins.mjs --check` — **PASS**, covering
  the `$pin` entries and the CI helper pins.
- `node -e "import('./native/packaging/windows-v5/test_static_evidence.mjs').then(m => m.runCases())"`
  — **PASS**, pure static-evidence cases.
- `node scripts/rewrite/test_generate_sbom.mjs` — **PASS**, 10 cases including
  the MSI metadata properties and `--msi-sha256`/`--msi-bytes` wiring.
- **NOT_RUN:** current-head MSI build and static readback, default ICE
  validation, ordinary-user install/uninstall, UAC outcome, first Setup,
  restart, actual Core/Home pairing, signing/servicing, Windows ARM64, and any
  artifact retention, distribution or publication (manual owner step). Static
  MSI and dormant connector state never establish live MCP or provider
  readiness.
