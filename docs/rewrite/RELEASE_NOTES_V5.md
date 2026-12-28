# ComGu 5.0.7 — Windows x64 MSI, Ubuntu 24.04 amd64 .deb

ComGu 5.0.7 is the native rewrite of ComGu: a Rust/Tokio Core, a native
ComGu-CLI and a thin Tauri 2 desktop app using the system WebView. Neither
Electron nor a bundled Node.js runtime is part of the production Core. This
release ships the Windows x64 per-user MSI and the Ubuntu 24.04 amd64 `.deb`;
macOS is Core-only in V1 and has no installer in this release. The native CLI
is built from the native workspace and is not included in these installers.

## What's new in 5.0.7

- **Windows computer use walks UI Automation first.** The bundled `comgu-cua-driver` reads the window's UI Automation tree (roles, names, automation ids, values, and the supported patterns `invoke`, `set_value`, `toggle`, `select`, `expand`) and falls back to MSAA and then child-window enumeration when UIA is unavailable or empty; the result reports `degraded_reason` `uia_unavailable` / `uia_empty` / `msaa_unavailable` / `msaa_empty`. This exposes controls in WPF, WinUI 3/UWP, Electron/Chromium and WebView2 apps that MSAA missed.
- **Background clicks that do not steal focus.** A single left background click on Windows first checks that the target point is not covered by another top-level window (`BACKGROUND_OCCLUDED` / `BACKGROUND_UNAVAILABLE` refusals instead of clicking the wrong window), then uses UI Automation `Invoke` at the point when the control exposes an Invoke pattern (route `uia_invoke`) and otherwise posts `WM_*` messages (route `post_message`). Background scroll and drag check occlusion too.
- **`set_value` works on Windows.** `computer` `set_value` writes through the UI Automation `Value` pattern (route `uia_value`; `VALUE_PATTERN_UNAVAILABLE`, `VALUE_READONLY`, `VALUE_FAILED` on refusal) instead of returning `UNSUPPORTED`. Linux and macOS report `UNSUPPORTED_PLATFORM`.
- **`click_ref` is background-first.** Core sends `click_ref` with `delivery_mode:"background"` and retries in the foreground automatically only when the driver refuses with `BACKGROUND_UNAVAILABLE` or `BACKGROUND_OCCLUDED`; element-token clicks now use the element's desktop coordinates on Windows, X11 and macOS instead of adding the window origin twice.

## Upgrade notes from 5.0.6

- No action required. The computer-use changes ship inside the bundled `comgu-cua-driver` sidecar and the Core bridge; existing `observe`/`computer` calls keep their schema. `click_ref` may now complete without changing the foreground window, and `set_value` is available on Windows controls that expose a UIA Value pattern.

## Retained from 5.0.6

- **Fast Windows `exec_command` on large approved folders.** Windows `exec_command` confinement now uses one stable per-profile capability SID with a grant ledger. Each approved write root is granted once and reused across sessions instead of propagating and revoking inheritable ACLs on every session, and core shutdown no longer waits on ACL revocation. This fixes the 40–65s `exec_command` latency and the ~58s core shutdown observed with large approved roots (for example a 110k-file OneDrive folder). The first command after upgrading, or after approving a new root, still pays one recursive ACL propagation; later commands and core restarts reuse the grant.
- **zrok startup-verification consent survives Stop and re-verify.** The owner's "Automatically verify this connection when ComGu restarts" choice (`verifyOnStartup`) is preserved when a hosted zrok route is stopped and verified again for the same saved route, scope and capabilities, so a re-paired Gemini route no longer falls back to `consent_off` after the next core restart. Stop still suppresses automatic startup; a changed route, scope or capabilities invalidates the retained consent, and one-shot routes never gain consent.

## Upgrade notes from 5.0.5

- **Gemini connector verification.** After upgrading, the Gemini connector may need one Verify with "Automatically verify this connection when ComGu restarts" checked so the saved zrok route keeps starting automatically after each ComGu start. A route re-paired on 5.0.5 without that consent starts as `consent_off`; verifying it once with the option checked restores the consent for the same route, scope and capabilities.
- **Windows moved-in files.** Files or folders moved into an approved root from outside (including a same-volume move) keep their old DACL with inheritance disabled, so they do not receive the profile capability ACE and confined writes to them fail with access denied; reads still follow the caller token. Re-enable inheritance on the moved path with `icacls <moved-path> /inheritance:e` (add `/T` for a directory) or grant the profile capability SID directly with `icacls <moved-path> /grant *<SID>:(OI)(CI)M` (`(M)` for a file, `/T` for a directory). The SID is in `<profile>/confinement-capability-v1` on the `sid` line as three hex sub-authorities; the SID string is `S-1-0-<magic>-<hi>-<lo>` in decimal (`magic` = `0x43475535` = `1128748341`). Re-approving the root does not repair a moved-in file.
- **First command after upgrade.** The first confined `exec_command` after upgrading, or after approving a new root, performs one recursive ACL propagation over that root; later commands and core restarts reuse the stable grant. Old per-session SID ACEs left by 5.0.5 are inert and are not cleaned up.

## Retained from 5.0.5

- **Pair up to eight Gemini accounts.** The Gemini gateway pairs up to 8 accounts at once. State schema v2 stores per-client registrations, codes and token digests, migrates existing v1 pairings in place, and enforces the account cap at arming, registration and exchange. The Gemini panel lists paired accounts with paired/last-used times, revokes one account without disconnecting the others, and adds another account through a fresh five-minute pairing window.
- **Gemini connector parity.** ComGu Gemini exposes the same Core and Desktop tools and grants as ChatGPT: `read`, `view_image`, `find`, `apply_patch`, `exec_command`, `write_stdin`, `observe` and `computer` share one folder and permission scope, with no Gemini-only approvals. Legacy Gemini-only fields parse but are inert and are stripped on edit. After authorization loss the gateway withholds results with data-free receipts for every tool.
- **Clearer connection status and grant-change resilience.** Connection status reports what is actually broken for every channel, including saved-route invalidation and revoked Gemini pairing on the gateway, zrok2 and Tailscale channels. A grant change no longer forces a daily reconnect: zrok2 auto-rebinds the saved resume when only the grant digest changed, the gateway reports pairing revocation, and Tailscale regrants are handled. The legacy dotmai row is removed from emitted channel state, CLI and desktop UI while older seven-channel payloads still decode.
- **Leaner idle runtime.** Idle CPU is about 4x lower: the UI polls every 5s while idle (2s while a job or update is active), the tunnel watcher runs at 1s, the jobs runtime polls at 250ms and skips the idle maintenance write transaction (still sweeping stranded durable running rows), the MCP server accepts at 250ms, and `folder_list` performs one private-storage setup check per cycle instead of five.
- **Fresh-setup focus fix.** Windows Home stays visible so WebView2 first-navigation focus cannot race the native Setup window; the hosted proof records pre-reassert foreground facts and the Windows desktop source checks run in CI.
- **Tunnel `/metrics` cap fix.** The real tunnel-client `/metrics` body, dominated by per-route HTTP histograms and larger than 64 KiB, is read with a 1 MiB cap so a live tunnel is no longer left unconfirmed.
- **ComGu connector names.** MCP `serverInfo.name` reports ComGu Core, ComGu Desktop and ComGu Gemini instead of the old v4 brand, matching the resource names shown by ChatGPT and Gemini.

## Retained from 5.0.4
- **Use the classic Home, Setup and Activity.** The header Connect belongs to ChatGPT / Dotmai. Gemini has its own card; both providers can be enabled. Version opens a metadata check. Stop Core stays under Setup → Advanced.
- **Pair without retyping a sheet of credentials.** Current fields are copyable only inside a native dialog at the original expiry. A resumable route does not silently issue new credentials. A local listener is not a successful provider login.
- **See the actual job.** Expand a row to read its original bounded command and available screened output. [Page and behavior evidence](UI_PARITY_5_0_4.md).


- The installed Home uses the original ComGu mascot and the familiar work-area-sized frame. A second ordinary launch presents the same owner window where desktop activation is supported.
- The installed user can retain English/Thai and light/dark appearance. Tray status distinguishes observed provider requests from merely configured local routes; opening Setup from the tray does not create a connection.
- A startup release-metadata check is optional and off by default. No background download or install is performed.

## Retained from 5.0.3

- Expand a real job in Activity to see the command and bounded available output. Live PTY output is combined; older jobs may contain only a retained summary or no output. The owner can copy the actual command or settled output without replaying it. See [Activity evidence and limits](ACTIVITY_503.md).
- Provider credentials are protected with Windows current-user DPAPI or Linux desktop Secret Service. The program refuses a plaintext fallback when the store is unavailable.
- Native packages include pinned, platform-matched OpenAI tunnel-client distribution files. Actual account connectivity and desktop usability are not asserted by an installer checksum.

- Select an already-approved primary Gemini folder for the existing hosted zrok reserved name; the native dialog lists the complete authorized folder set. An unchanged previously proved route can be reproved on restart without creating a new PIN just because the access token expired. See [hosted zrok](ZROK_HOSTED_OWNER.md).
- The owner can confirm a managed Tailscale Funnel or cancel without overwriting an existing shared port configuration. Changing rights on the same approved route requires a second explicit confirmation, fresh proof and fresh pairing. See [Tailscale limitations](TAILSCALE_OWNER_RECOVERY.md).

## Existing behavior since 5.0.2

- **Refined desktop UI**: Home holds canonical tool permissions and compact
  workspace selection; Connections, Activity and Status retain their distinct
  jobs. The four-tab shell is responsive, defaults to dark, supports English
  and Thai, and opens to Connections for setup. The version opens Updates in
  Status. A fresh install has no opt-in for startup release checks.
- **Native copy and connection clarity**: contextual typed copy actions use
  the current local owner and route, and separate Core and Desktop tunnel
  labels. Occupied Windows local-control connections retry only before send.
- **Equivalent Gemini workspace grant**: the owner can explicitly approve the
  same scoped Core tools as GPT (read, view_image, find, apply_patch,
  exec_command, write_stdin), subject to actual host capabilities and current
  authorization. Foreground observe/computer need a separate Desktop opt-in.
  Narrower older grants remain unchanged; no implicit expansion of authority.
- **Login and tray preferences**: owner-controlled registration and close-to-tray
  default off. Hiding requires an available native tray host and the same
  running Core; Open reuses the window and Quit drains the owned Core.
  OS login policy and tray support vary.
- **Installer polish**: branded app icons, Windows Start Menu shortcut and
  standard interactive MSI dialogs; no custom actions or automatic launch.

## Retained native architecture

- **Core and Desktop merged into one app**: `ComGu5Desktop.exe` on Windows
  and `comgu5-desktop` on Linux host Core in-process on the installed or
  admitted profile, so a separate Core start is no longer required. The
  Windows MSI installs `ComGu5Desktop.exe` and the `comgu-cua-driver.exe`
  sidecar; the Linux `.deb` installs `/usr/bin/comgu5-desktop` and
  `/usr/bin/comgu-cua-driver`. Closing the app normally shuts down the hosted Core; the explicit close-to-tray preference is the supported exception.
  Launching with an explicit `--profile` still attaches to an external Core.
  On Windows the hosted Core runs headless so only the Tauri window is shown;
  the native Core window appears only for first-run Setup consent.
- **OS confinement on by default**: `exec_command` sessions use
  `ConfinementMode::Default`. Unsupported mechanisms and all policy
  preparation/apply failures refuse execution; there is no unconfined retry.
  The `confinement_unavailable` log records refusal. `with_confinement` selects
  an explicit policy. The library's separate `without_confinement()` opt-out
  is not the shipped default or a retry path.
  Linux uses Landlock + seccomp + rlimits with read roots narrowed to system
  directories/files and the approved roots (`/dev/null` writable, child-only
  `/proc/self`); Windows uses a restricted token,
  Job Object and write-root ACLs with one stable per-profile capability SID
  and a grant ledger (each approved root is granted once and reused across
  sessions; write roots, process/memory limits, privilege stripping and UI
  restrictions; reads follow the caller token and network denial is not
  enforced; moved-in files need `icacls <path> /inheritance:e`); macOS reports
  `UnsupportedPlatform`.
- **CUA desktop tools wired**: the shipped Core wires the CUA desktop backend.
  `observe` and `computer` are live when the sibling `comgu-cua-driver[.exe]`
  sidecar is present and return `TOOL_UNAVAILABLE` when it is absent
  (fail-closed). Read-only mode keeps screen observation and `clipboard_read`.
- **Channel configuration**: owner-only settings hold the channel choices and protected credentials. Enter provider credentials in Connections; a locked or unavailable secure store is not permission to write a plaintext replacement. Gemini OAuth stores verifiers and expiry separately from provider configuration. See [credential storage](PROVIDER_CREDENTIAL_STORAGE.md).
- **v5→v5 auto-update**: the app checks GitHub Releases for `comgu5-x.y.z`
  tags only, downloads the platform installer over HTTPS, verifies its SHA-256
  against `SHA256SUMS.txt`, and installs only when the user chooses Install
  (`msiexec /i ... /qn /norestart` on Windows, `pkexec dpkg -i` on Linux).
  v4 releases are never detected or removed.
- **Linux first setup**: when `COMGU_V5_DATA_HOME` is unset, the app uses the
  documented default `$XDG_DATA_HOME/comgu5` (or `$HOME/.local/share/comgu5`)
  and creates it privately (0700); a fresh profile bootstraps `native-state-v5`
  and a default `settings.json` (0600).

## Release assets

| Asset | Platform | What it is |
| --- | --- | --- |
| `ComGu5.msi` | Windows x64 | Per-user MSI (`InstallScope="perUser"`, `InstallPrivileges="limited"`, `Platform="x64"`) that installs `ComGu5Desktop.exe` (the single app, which hosts Core in-process) and `comgu-cua-driver.exe` (the CUA desktop driver sidecar) into `%LOCALAPPDATA%\ComGu5NativeProgram`, alongside the four pinned provider files in its `provider/` subdirectory. `<MajorUpgrade>` replaces older ComGu 5 MSIs that share the fixed UpgradeCode and refuses downgrades. Includes a Start Menu shortcut and branded ARP icon; no custom actions, services, elevation or automatic launch. Unsigned. |
| `comgu5_5.0.7_amd64.deb` | Ubuntu 24.04 amd64 | Provisional package with `/usr/bin/comgu5-desktop` (the single app, which hosts Core in-process), `/usr/bin/comgu-cua-driver` (the CUA driver sidecar), four provider files under `/usr/lib/comgu5/provider/`, `/usr/share/applications/com.comgu.v5.desktop` and `/usr/share/doc/comgu5/copyright`. Runtime `Depends` include the verified dynamic application dependencies and `libsecret-tools`. Unsigned. |
| `SHA256SUMS.txt` | all | SHA-256 checksums for every attached asset. Verify before running anything. |
| `comgu5-windows-x64.cdx.json` | Windows x64 | CycloneDX-style SBOM (deterministic, no timestamp) with the MSI identity (`comgu:windows:msi:sha256` / `:bytes`) and MSI authoring source hashes. |
| `comgu5-linux-x64.cdx.json` | Ubuntu 24.04 amd64 | CycloneDX-style SBOM with the `.deb` identity (`comgu:linux:deb:sha256` / `:bytes`) and packaging metadata. |
| `comgu5_5.0.7_amd64.receipt.json` | Ubuntu 24.04 amd64 | `.deb` build/readback receipt (control fields, derived `Depends`, role ELF hashes, archive members, `.deb` hash). |
| `ComGu-CLI-windows-x64.zip` | Windows x64 | Separate native CLI archive. |
| `ComGu-CLI-linux-x64.tar.gz` | Ubuntu 24.04 amd64 | Separate native CLI archive. |

## What the release pipeline verifies for each build

- **Windows x64** (`windows-2025`, MSVC, Rust 1.100.1): the reviewed same-job
  product MSI prototype builds `comgu-v5-desktop.exe` (`apps/desktop-windows-v5`,
  Tauri 2, release) and `comgu-cua-driver.exe` (`comgu-cua-driver`, release),
  stages these two payloads and the four pinned OpenAI provider distribution files, compiles `native/packaging/windows-v5/ComGu5.wxs`
  with WiX 3.14.1 `candle.exe`, binds with `light.exe -sval`, reads the MSI
  tables and all six embedded cabinets back through `msi.dll`, and prints
  `PRODUCT_MSI_STATIC_PASS msi_bytes=<n> msi_sha256=<hex> role_count=6 ICE=NOT_RUN install=NOT_RUN app_pair=NOT_RUN`.
  The workflow re-hashes the MSI on disk against that readback, writes
  `ComGu5.msi.sha256`, and generates and re-checks the SBOM with
  `--msi-sha256`/`--msi-bytes`.
- **Linux x64** (`ubuntu-24.04`): the reviewed private Noble closure freezes
  signed Ubuntu 24.04 base `main`+`universe` metadata, acquires and verifies
  the signed base payloads, materializes the private sysroot and dpkg admindir,
  builds `comgu5-desktop` (`apps/desktop-linux-v5`) and `comgu-cua-driver`
  (`comgu-cua-driver`) with Rust 1.100.1, qualifies both ELFs, then runs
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
  owner step. The tag `comgu5-5.0.7` does not start with `v`, so it does not
  trigger the v4 `publish.yml` `v*` tag workflow.

The exact run id, source commit, run URL and per-asset hashes for the build are
recorded in the generated build record section of the release body.

## Known limits

- [Managed Tailscale](TAILSCALE_OWNER_RECOVERY.md) requires explicit owner confirmation; ComGu refuses conflicting shared HTTPS listeners rather than changing other mappings. The legacy observer may need to be disabled first. Reopen the owner flow after restarting Core. The prior zrok owner flow remains distinct.
- [Packaged helper footprint](OPENAI_BUNDLED_PROVIDER.md): pinned distribution files add 60,362,548 bytes on Windows x64, 59,716,500 bytes on Ubuntu amd64 before compression. These are **not** total installed or installer sizes. Real-account interoperability is NOT_RUN.


- **Unsigned artifacts**: there is no code signing, notarization or publisher
  identity. Windows SmartScreen and Linux package tools may warn. Verify
  `SHA256SUMS.txt` before running anything.
- **Windows MSI is per-user**: `InstallScope="perUser"`,
  `InstallPrivileges="limited"`, `Platform="x64"`. It installs
  `ComGu5Desktop.exe` and `comgu-cua-driver.exe` into
  `%LOCALAPPDATA%\ComGu5NativeProgram`, with a Start Menu shortcut but no services, elevation
  or automatic launch. `<MajorUpgrade>` replaces older ComGu 5 MSIs that share the fixed
  UpgradeCode; downgrades and same-version reinstalls are refused; v4 is never
  detected or removed.
- **No v4→v5 install-over and no v4→v5 migration**: v5 is a separate clean
  install with fresh setup. v4.1.7 remains untouched and v5 uses separate
  package, executable and data names. v5→v5 updates are supported through the
  in-app updater.
- **Auto-update is v5→v5 only**: the in-app updater checks GitHub Releases for
  `comgu5-x.y.z` tags only, verifies the installer SHA-256 against
  `SHA256SUMS.txt`, and installs only on an explicit Install action. It never
  detects or removes v4; artifacts remain unsigned.
- **Confinement limits**: on Windows, reads follow the caller token and
  network denial is not enforced, and files or folders moved into an approved
  root from outside keep their old DACL with inheritance disabled, so they do
  not receive the capability ACE until repaired (`icacls <moved-path>
  /inheritance:e`, add `/T` for a directory); on Linux, device `ioctl` is not
  restricted; on platforms without a supported mechanism, the default mode
  refuses execution rather than falling back to an unconfined child.
- **Settings secrets**: the owner-scoped secure store is required for reusable provider credentials. A pre-existing unsealed credential cannot be sent by its affected provider if migration fails. Unlock the same account's store and restart; ComGu does not remove backups made elsewhere.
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
  signing/servicing, Windows ARM64, live providers and real accounts. Exact
  ordinary-user fresh/upgrade and interactive installation evidence is
  recorded separately by the hosted package workflow; do not infer it from
  static readback or from the development candidate.
- **Linux**: live providers and real accounts, Linux ARM64. Exact installed
  Ubuntu fresh/upgrade and Core ownership evidence is recorded by the hosted
  package workflow, not inferred from development tests.
- **Desktop automation (CUA)**: the backend is wired and the driver sidecar
  is packaged; live external-provider Desktop operation and real user sessions remain NOT_RUN.
  Positive installed tray/login behavior is only claimed if a supported hosted
  environment actually verifies it.
- **Scope cut**: v4→v5 install-over and v4→v5 migration are cut; v5 is a clean
  separate install with fresh setup. v5→v5 updates are supported through the
  in-app updater.
- **Publishing**: manual owner step; the workflow never publishes.

## Install and verify

1. Download the assets for your platform from the release page (tag
   `comgu5-5.0.7`): `ComGu5.msi` for Windows x64,
   `comgu5_5.0.7_amd64.deb` for Ubuntu 24.04 amd64, and `SHA256SUMS.txt`. The
   SBOMs (`comgu5-windows-x64.cdx.json`, `comgu5-linux-x64.cdx.json`), the
   `.deb` receipt (`comgu5_5.0.7_amd64.receipt.json`) and separate Windows/Linux CLI archives are attached to the same release.
   macOS packaging is NOT_RUN.
2. Verify the checksums first: download the assets you need plus
   `SHA256SUMS.txt` into one directory and run
   `sha256sum -c SHA256SUMS.txt` on Linux, or compare
   `Get-FileHash -Algorithm SHA256` on Windows.
3. **Windows x64**: run `ComGu5.msi` as the ordinary user (per-user, no
   elevation). It installs `ComGu5Desktop.exe` and `comgu-cua-driver.exe` to
   `%LOCALAPPDATA%\ComGu5NativeProgram` with a Start Menu shortcut and no automatic launch.
   Start `ComGu5Desktop.exe` (do not use **Run as administrator**); it hosts
   Core in-process on the installed profile, shows only the Tauri window (the
   native Core window appears only for first-run Setup consent) and opens on
   Connections. The artifacts are unsigned.
4. **Ubuntu 24.04 amd64**: `sudo apt install ./comgu5_5.0.7_amd64.deb` (or
   `sudo dpkg -i` followed by `sudo apt-get -f install`). When
   `COMGU_V5_DATA_HOME` is set it must be an explicit absolute, owned,
   non-symlink, mode-0700 directory with a literal `comgu5` component; when it
   is unset the app uses `$XDG_DATA_HOME/comgu5` (or
   `$HOME/.local/share/comgu5`) and creates it privately (0700). Launch
   `comgu5-desktop`; it hosts Core in-process on the admitted profile and
   bootstraps `native-state-v5` and a default `settings.json` (0600) on a
   fresh profile. To attach to a separate Core that is already running
   instead, run `comgu5-desktop --profile <path>`. The package is unsigned.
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
| `ComGu5.msi` | Windows x64 | Per-user MSI (`InstallScope="perUser"`, `InstallPrivileges="limited"`, `Platform="x64"`) that installs exactly `ComGu5Desktop.exe` (the single app, which hosts the Core runtime in-process) into `%LOCALAPPDATA%\ComGu5NativeProgram`. No custom actions, services, shortcuts, elevation, launch or automatic upgrade. Unsigned. |
| `comgu5_5.0.0_amd64.deb` | Ubuntu 24.04 amd64 | Provisional package with `/usr/bin/comgu5-desktop` (the single app, which hosts the Core runtime in-process), `/usr/share/applications/com.comgu.v5.desktop` and `/usr/share/doc/comgu5/copyright`. Runtime `Depends` are derived from the qualified desktop ELF against the verified Noble sysroot. Unsigned. |
| `SHA256SUMS.txt` | all | SHA-256 checksums for every attached asset. Verify before running anything. |
| `comgu5-windows-x64.cdx.json` | Windows x64 | CycloneDX-style SBOM (deterministic, no timestamp) with the MSI identity (`comgu:windows:msi:sha256` / `:bytes`) and MSI authoring source hashes. |
| `comgu5-linux-x64.cdx.json` | Ubuntu 24.04 amd64 | CycloneDX-style SBOM with the `.deb` identity (`comgu:linux:deb:sha256` / `:bytes`) and packaging metadata. |
| `comgu5_5.0.0_amd64.receipt.json` | Ubuntu 24.04 amd64 | `.deb` build/readback receipt (control fields, derived `Depends`, role ELF hashes, archive members, `.deb` hash). |
| `ComGu-CLI-windows-x64.zip` | Windows x64 | Separate native CLI archive. |
| `ComGu-CLI-linux-x64.tar.gz` | Ubuntu 24.04 amd64 | Separate native CLI archive. |

## What the release pipeline verifies for each build

- **Windows x64** (`windows-2025`, MSVC, Rust 1.100.1): the reviewed same-job
  product MSI prototype builds `comgu-v5-desktop.exe`
  (`apps/desktop-windows-v5`, Tauri 2, release; the desktop app hosts the Core
  runtime in-process), stages the single payload, compiles
  `native/packaging/windows-v5/ComGu5.wxs` with WiX 3.14.1 `candle.exe`,
  binds with `light.exe -sval`, reads the MSI tables and the embedded cabinet
  back through `msi.dll`, and prints
  `PRODUCT_MSI_STATIC_PASS msi_bytes=<n> msi_sha256=<hex> role_count=1 ICE=NOT_RUN install=NOT_RUN app_pair=NOT_RUN`.
  The workflow re-hashes the MSI on disk against that readback, writes
  `ComGu5.msi.sha256`, and generates and re-checks the SBOM with
  `--msi-sha256`/`--msi-bytes`.
- **Linux x64** (`ubuntu-24.04`): the reviewed private Noble closure freezes
  signed Ubuntu 24.04 base `main`+`universe` metadata, acquires and verifies
  the signed base payloads, materializes the private sysroot and dpkg admindir,
  builds `comgu5-desktop` (`apps/desktop-linux-v5`, which hosts the Core
  runtime in-process) with Rust 1.100.1, qualifies the ELF, then runs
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
  in-process Core runtime startup/Home pairing, signing/servicing, Windows
  ARM64, live providers and real accounts.
- **Linux**: installation on Ubuntu 24.04, Desktop launch/WebKit context,
  in-process Core runtime start/IPC, live providers and real accounts, Linux
  ARM64.
- **Desktop automation (CUA)**: the Core wires the CUA desktop backend when
  the sibling `comgu-cua-driver.exe` (Windows) / `comgu-cua-driver` (Linux)
  sidecar is present beside the app; the MSI and .deb ship that sidecar.
  Live GUI sessions remain NOT_RUN; without the sidecar, Desktop tool calls
  fail closed with `TOOL_UNAVAILABLE`.
- **Scope cut**: install-over and v4→v5 migration are cut; v5 is a clean
  separate install with fresh setup.
- **Publishing**: manual owner step; the workflow never publishes.

## Install and verify

1. Download the assets for your platform from the release page (tag
   `comgu5-5.0.0`): `ComGu5.msi` for Windows x64,
   `comgu5_5.0.0_amd64.deb` for Ubuntu 24.04 amd64, and `SHA256SUMS.txt`. The
   SBOMs (`comgu5-windows-x64.cdx.json`, `comgu5-linux-x64.cdx.json`), the
   `.deb` receipt (`comgu5_5.0.0_amd64.receipt.json`) and separate Windows/Linux CLI archives are attached to the same release.
   macOS packaging is NOT_RUN.
2. Verify the checksums first: download the assets you need plus
   `SHA256SUMS.txt` into one directory and run
   `sha256sum -c SHA256SUMS.txt` on Linux, or compare
   `Get-FileHash -Algorithm SHA256` on Windows.
3. **Windows x64**: run `ComGu5.msi` as the ordinary user (per-user, no
   elevation). It installs to `%LOCALAPPDATA%\ComGu5NativeProgram` and creates
   no shortcut and no launch. Start `ComGu5Desktop.exe` (do not use **Run as
   administrator**); it hosts the Core runtime in-process. The artifacts are
   unsigned.
4. **Ubuntu 24.04 amd64**: `sudo apt install ./comgu5_5.0.0_amd64.deb` (or
   `sudo dpkg -i` followed by `sudo apt-get -f install`). Before launching
   `comgu5-desktop`, pre-admit an explicit absolute, owned, non-symlink,
   mode-0700 directory with a literal `comgu5` component as
   `COMGU_V5_DATA_HOME`; there is no default, XDG or v4 fallback. Launching
   `comgu5-desktop` starts the Core runtime in-process for that profile. The
   package is unsigned.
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
