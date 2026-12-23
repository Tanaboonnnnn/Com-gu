# ComGu 5 Windows x64 MSI — final contents, checksums and SBOM wiring

Status: private source review and record only. No MSI is built, retained,
published or distributed by this change. Windows artifact retention,
distribution and publication are **on hold pending owner approval**. The
published stable release remains v4.1.7; there is no v5 download.

This record reviews `native/packaging/windows-v5/` and
`scripts/rewrite/windows-product-msi-prototype.ps1` at the current
`rewrite/v5-native` head. No pinned MSI source was modified.

## Final MSI contents

`native/packaging/windows-v5/ComGu5.wxs` authors exactly two x64 payloads in
one per-user feature. `verify_static_evidence.mjs` enforces the same fixed
shape from a separately qualified static reader.

| Item | Final value |
| --- | --- |
| Product | `Name="ComGu 5"`, `Manufacturer="ComGu"`, `Language="1033"`, `Version="$(var.ProductVersion)"` = `5.0.0` |
| ProductCode | Fresh canonical uppercase GUID per build (`$(var.ProductCode)`); never a reserved v4/Home identity |
| UpgradeCode | `{710B4979-2448-49B2-80FB-CC89287DA7C6}` (fixed v5-only) |
| Package | `InstallerVersion="500"`, `Compressed="yes"`, `InstallScope="perUser"`, `InstallPrivileges="limited"`, `Platform="x64"`; summary `x64;1033`, WordCount 10 |
| Install directory | `TARGETDIR` → `LocalAppDataFolder` → `V5InstallDir` (`Name="ComGu5NativeProgram"`, `ShortName="C5NATIVE"`), i.e. `%LOCALAPPDATA%\ComGu5NativeProgram` |
| Feature | `V5Product` (`Title="ComGu 5"`, `Level=1`, `AllowAdvertise="no"`), referencing both components |
| Desktop component | `V5DesktopComponent`, GUID `{D1A6E376-2498-4977-99B0-D052B137ED9F}`, `Win64="yes"`; file `V5DesktopExe` = `ComGu5Desktop.exe` (`ShortName="C5HOME.EXE"`), DiskId 1, `Compressed="yes"`, `Vital="yes"` |
| Core component | `V5CoreComponent`, GUID `{0AA74958-F548-4683-A7AA-F70ECA6A6F9A}`, `Win64="yes"`; file `V5CoreExe` = `ComGu5Core.exe` (`ShortName="C5CORE.EXE"`), DiskId 2, `Compressed="yes"`, `Vital="yes"` |
| Registry key paths | HKCU `Software\ComGu5Native\Installer`: `DesktopBinary` = integer 1 (Desktop component key path), `CoreBinary` = integer 1 (Core component key path); installation metadata only, not app state or authorization |
| Media/cabinets | DiskId 1 `ComGu5Desktop.cab` (single member `V5DesktopExe`), DiskId 2 `ComGu5Core.cab` (single member `V5CoreExe`); both `EmbedCab="yes"` |
| Uninstall cleanup | One `RemoveFolder` row: `V5EmptyBinaryDirectory`, component `V5DesktopComponent`, SQL NULL `FileName`, `DirProperty=V5InstallDir`, `InstallMode=2` (uninstall only); never a shared parent, file, wildcard or registry tree |
| Product properties | `ProductCode`, `ProductVersion`, `ProductName`, `ProductLanguage`, `Manufacturer`, `UpgradeCode`; optional empty `ALLUSERS` only; unknown properties refused |
| Tables | Required: `Component`, `Directory`, `Feature`, `FeatureComponents`, `File`, `Media`, `Property`, `Registry`, `RemoveFile`. Optional: `ActionText`, `AdminExecuteSequence`, `AdminUISequence`, `AdvtExecuteSequence`, `Error`, `InstallExecuteSequence`, `InstallUISequence`, `MsiFileHash`, `UIText`, `_Validation` |

Not authored: custom actions, services, tasks, shortcuts, protocols, elevation
requests, launch, listeners, secrets, scheduled behavior, mutable settings,
legacy discovery/import, old uninstall/cleanup, app-state creation/deletion,
automatic upgrade/downgrade, license redistribution, signing or servicing.
`ComGu5Core.exe.manifest` and `apps/desktop-windows-v5/ComGu5Desktop.exe.manifest`
request only `asInvoker`/`uiAccess=false`; the Desktop manifest keeps the
upstream common-controls dependency. The shell uses System WebView2, not a
bundled runtime.

### Payload staging and build boundary

- `stage_product_payloads.psm1` accepts only the exact seven-key same-job role
  observations (`role`, `commit`, `run`, `attempt`, `job`, `bytes`, `sha256`),
  rechecks the fixed role output paths
  (`targets/desktop/x86_64-pc-windows-msvc/release/comgu-v5-desktop.exe` and
  `targets/core/x86_64-pc-windows-msvc/release/comgu-v5-core.exe`) under
  `RUNNER_TEMP/comgu-v5-product-<run>-a1-<32 lowercase hex>`, validates the
  AMD64 GUI PE32+ header, exact bytes and SHA-256, and creates only
  `ComGu5Desktop.exe` and `ComGu5Core.exe` in a new `msi-input` child. Each
  leaf is reopened, rechecked and retained read-only; `Holds` stay open through
  the build/readback and are disposed in `finally`.
- `ProductMsiPrototypeTools.Compile` runs stock WiX 3.14.1
  `candle.exe -nologo -wx -arch x64 -dProductCode=<GUID> -dProductVersion=5.0.0 -out ComGu5.wixobj ComGu5.wxs`.
- `ProductMsiPrototypeTools.BindStatic` runs
  `light.exe -nologo -wx -sval -b <payload stage> -out ComGu5.msi ComGu5.wixobj`.
  `-sval` suppresses default ICE validation; default ICE remains **NOT_RUN**.
- `ReadProductMsiEvidence.cs` opens the held MSI read-only through `msi.dll`,
  reads the scoped tables, authentic SQL NULL `RemoveFile.FileName`, summary
  metadata, sequence actions and both embedded cabinets; `ProductCabinetMember.cs`
  verifies each single-member cabinet with bounded native hash-only
  decompression. `verify_product_msi_readback.mjs` emits
  `PRODUCT_MSI_STATIC_PASS msi_bytes=<n> msi_sha256=<hex> role_count=2 ICE=NOT_RUN install=NOT_RUN app_pair=NOT_RUN`.
- The prototype runs only in the stock hosted `v5-windows-core-link-only` job
  with selector `product-msi:<exact sha>` on `ImageVersion 20261213.340.1`,
  fixed NTFS `RUNNER_TEMP=D:\a\_temp`, PowerShell 7.6.11, Node 22.24.0 and
  stock Git; it refuses ambient overrides. It retains and pushes no artifact.

## Checksums

### Source pins (current working tree)

All nine `$pin` entries in `scripts/rewrite/windows-product-msi-prototype.ps1`
match the current files, and `node scripts/rewrite/refresh-source-pins.mjs --check`
passes (156 pins across 22 sites). SHA-256:

| Source | SHA-256 |
| --- | --- |
| `native/packaging/windows-v5/ComGu5.wxs` | `ffd63fd23bb2f74ac1809d4987c737f74f4b96c8e39eb56625fa14aa59f9fac2` |
| `native/packaging/windows-v5/ComGu5Core.exe.manifest` | `3b7ff420cfb1585aebb2a8064c79ac61c0f03103a0a0e0e8247f3494f6d6b74c` |
| `native/packaging/windows-v5/ProductCabinetMember.cs` | `66a316dbdfb7e4f192a3d02514c76c8d4727c643da4121f0c2e5d71e6b07bcbd` |
| `native/packaging/windows-v5/ProductMsiPrototypeTools.cs` | `45bff679b52ff4fe4d9ee23ba503367ec0e4daf74d62080a694d0f702f35a08f` |
| `native/packaging/windows-v5/ReadProductMsiEvidence.cs` | `06260479bf1aa2e2c866a3fa4e741545475eb8560a2eb99c6d32da6079cc7379` |
| `native/packaging/windows-v5/stage_product_payloads.psm1` | `8524c05960b1829fe2c90413f0e8155cea9fcd4fea72481b3d3fc60a18f07a7b` |
| `native/packaging/windows-v5/verify_product_msi_readback.mjs` | `02a09345ea1edd0d9f681099c6633a1623b062c463fd2b1e7ec13d0c15c7a815` |
| `native/packaging/windows-v5/verify_static_evidence.mjs` | `dd6712465785c4236eae5652f3dec0064bb3f32465fca33af68bc89cb436b414` |
| `native/packaging/windows-v5/test_static_evidence.mjs` | `7fba12fce9d9e781176103409f76866023a8d0597055b99f1c95f60cb6483a8b` |
| `scripts/rewrite/windows-product-msi-prototype.ps1` | `325089093d8c930e245cba9dc14bfc5d91657b516b9cf3e781336da05b207971` |
| `scripts/rewrite/windows-core-link-only.ps1` | `c1398982c90ecebecb5fd4031a294d4f05f1e7ac35b50e3787c942952489327f` |
| `scripts/rewrite/windows-product-desktop-link-only.ps1` | `4f47b70f6cbff5b3257ffbf29cbe16f83aaaac71437976572dd31ecb93fcdd7f` |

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
  (`PRODUCT_CORE_ROLE|<bytes>|<sha256>` and
  `PRODUCT_DESKTOP_ROLE|<bytes>|<sha256>`), rechecked by the staging helper and
  by the cabinet member reader; they are not static constants in this record.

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
- `comgu:windows:msi:payloads=ComGu5Core.exe,ComGu5Desktop.exe`
- `comgu:windows:msi:sha256` and `comgu:windows:msi:bytes` from the readback
- `comgu:windows:msi:source:<path>` SHA-256 for every MSI authoring source
- `comgu:linux:*` metadata and `comgu:linux:deb:*` when `--deb-receipt` is
  supplied by `native/packaging/linux-v5/ubuntu24-amd64/build-deb.sh --sbom`

## Verification and NOT_RUN

- `node scripts/rewrite/refresh-source-pins.mjs --check` — **PASS** (156 pins /
  22 sites), covering the nine `$pin` entries and the CI helper pins.
- `node -e "import('./native/packaging/windows-v5/test_static_evidence.mjs').then(m => m.runCases())"`
  — **PASS**, 30 pure cases.
- `node scripts/rewrite/test_generate_sbom.mjs` — **PASS**, 10 cases including
  the MSI metadata properties and `--msi-sha256`/`--msi-bytes` wiring.
- **NOT_RUN:** current-head MSI build and static readback, default ICE
  validation, ordinary-user install/uninstall, UAC outcome, first Setup,
  restart, actual Core/Home pairing, signing/servicing, Windows ARM64, and any
  artifact retention, distribution or publication (on hold pending owner
  approval). Static MSI and dormant connector state never establish live MCP or
  provider readiness.
