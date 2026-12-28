# ComGu 5 (native) changelog

## [5.0.7]
- Windows CUA driver walks UI Automation first (roles, names, automation ids, values and `invoke`/`set_value`/`toggle`/`select`/`expand` actions) with MSAA and child-window fallbacks and `uia_unavailable`/`uia_empty` degraded reasons.
- Background clicks on Windows check occlusion (`BACKGROUND_OCCLUDED`/`BACKGROUND_UNAVAILABLE`), use UIA `Invoke` at the point when available (`uia_invoke`) and otherwise post `WM_*` messages; background scroll and drag check occlusion too.
- Add `set_value` (UIA `Value` pattern, route `uia_value`) to the driver and wire Core `set_value` to it; Core `click_ref` is background-first with a foreground fallback on `BACKGROUND_UNAVAILABLE`/`BACKGROUND_OCCLUDED`.
- Fix element-token click coordinates on Windows, X11 and macOS to use the element's desktop coordinates instead of adding the window origin twice.

## [5.0.6]
- Windows `exec_command` reuses one stable per-profile capability SID and grants each approved root once instead of propagating and revoking ACLs per session; core shutdown no longer waits on ACL revocation. Files moved into an approved folder from outside keep their old DACL with inheritance disabled, so they do not receive the capability ACE; re-enable inheritance on the moved path (`icacls <path> /inheritance:e`, add `/T` for a folder) or grant the profile capability SID directly to repair confined writes.
- Preserve the owner's zrok startup-verification consent (`verifyOnStartup`) across Stop and re-verify for the same saved route, scope and capabilities, so a re-paired Gemini route no longer falls back to `consent_off` after the next core restart; Stop still suppresses automatic startup, and a changed route, scope or capabilities invalidates the retained consent.

## Unreleased — 5.0.5
- Pair the Gemini gateway with up to 8 accounts at once. State schema v2 stores per-client registrations, codes and token digests, migrates existing v1 pairings in place, and enforces the account cap at arming, registration and exchange. The Gemini panel lists paired accounts with paired/last-used times, revokes one account without disconnecting the others, and adds another account through a fresh five-minute pairing window.
- Give the Gemini connector the same Core and Desktop tools and grants as ChatGPT: one shared folder and permission scope, no Gemini-only approvals, legacy Gemini-only fields inert and stripped on edit, and data-free withheld receipts after authorization loss.
- Clarify connection status and recover from grant changes: report saved-route invalidation and revoked Gemini pairing on the gateway, zrok2 and Tailscale channels; auto-rebind the saved zrok2 resume when only the grant digest changed; log zrok/Tailscale startup skips and pairing revocations; remove the legacy dotmai row from emitted channel state, CLI and desktop UI while older seven-channel payloads still decode.
- Cut idle runtime cost: adaptive UI polling (5s idle, 2s while a job or update is active), 1s tunnel watch, 250ms jobs poll with an idle write-transaction skip that still sweeps stranded durable running rows, 250ms MCP accept poll, and one private-storage setup check per `folder_list` cycle.
- Keep Windows Home visible during fresh setup so WebView2 first-navigation focus cannot race the native Setup window; record pre-reassert foreground facts in the hosted proof and run the Windows desktop source checks in CI.
- Read the real tunnel-client `/metrics` body past the 64 KiB health cap with a 1 MiB cap so a live tunnel's per-route histograms no longer leave the connection unconfirmed.
- Report the MCP connector server names as ComGu Core, ComGu Desktop and ComGu Gemini instead of the old v4 brand.

## Unreleased — 5.0.4
- Restore the v4.1.7 three-tab UI and original CSS, artwork, icons, wizard order, permission disclosures and Activity layout without bringing back Electron or Node in Core. OpenAI and Gemini are visible together. The header controls the OpenAI tunnel, not Core.
- Distinguish configuration, route proof, usable OAuth and a real tool call. OpenAI credentials use the authorized native protected store. Gemini pairing can copy individual current fields and reopen a usable route without issuing a new PIN. No pairing secret enters the renderer or Activity.
- Expand a durable Activity job for its bounded command and screened output. Session observations are metadata only; Health reports observed timestamps. [Control-by-control checklist](UI_PARITY_5_0_4.md).
- Restore the owner's CRT mascot, native Home frame title and work-area-aware sizing. Installed Home presents the existing owner window on supported desktop sessions; close-to-tray and explicit Quit retain their separate meanings.
- Remember English/Thai and light/dark appearance for the installed user. A localized tray distinguishes a verified request, a locally ready route and an unavailable status. Its setup action opens the existing owner view; it cannot silently start a provider.
- Optionally check GitHub release metadata once per startup. Off by default; it never downloads or installs the next release. Check and Install remain separate explicit actions.
- Candidate only. Refer to exact hosted CI and installed probes instead of carrying acceptance from 5.0.3 forward.

## [5.0.3]
- Restore the familiar desktop layout, per-workspace controls and expandable Activity details with bounded, redacted native execution receipts and non-draining live terminal output where available. No raw replay or fabricated output for old history.
- Protect saved OpenAI and zrok provider credentials with current-user DPAPI on Windows or the Linux desktop credential store. Refuse insecure fallback; preserve scope and explicit owner grants.
- Restore owner-verified route convenience and package pinned platform-specific OpenAI tunnel helper files, manifest and upstream notices. A fixture or successful build is not evidence of live account interoperability.

## [5.0.2]

- Consolidate Home tool permissions and compact workspace selection; keep Connections, Activity and Status, with explicit Updates checking on Status.
- Restore typed native copy actions and clarify Core and Desktop tunnel labels. Retry Windows occupied local-control pipe connections only before a request is sent.
- Offer an explicit Gemini equivalent-workspace grant for the same scoped Core tools as GPT, with a separate foreground Desktop opt-in. Preserve narrower legacy grants and refuse implicit widening.
- Add branded Windows and Linux icons, a Start Menu shortcut, standard interactive MSI dialogs, and explicit owner-controlled login registration and close-to-tray. Default to normal close and graceful Core shutdown; tray behavior requires a supported native host.

## [5.0.1]

- Add the v4-style desktop UI with five tabs (Home, Connections, Activity, Tools, Status). The app opens on Connections, which leads through setup; the theme defaults to dark with a light toggle, the interface switches between English and Thai, and the layout is responsive. The same UI ships on Windows and Linux. The Status page includes an Updates card.
- Merge Core and Desktop into one app: `ComGu5Desktop.exe` on Windows and `comgu5-desktop` on Linux host Core in-process on the installed or admitted profile, so a separate Core start is no longer required. The Windows MSI installs `ComGu5Desktop.exe` and the `comgu-cua-driver.exe` sidecar; the Linux `.deb` installs `/usr/bin/comgu5-desktop` and `/usr/bin/comgu-cua-driver`; launching with `--profile` still attaches to an external Core. On Windows the hosted Core runs headless so only the Tauri window is shown; the native Core window appears only for first-run Setup consent.
- Remove the Profile tab; the settings summary and profile path are shown in Status.
- Refuse command execution when OS confinement cannot be established. The default policy never retries a denied launch without confinement.
- Wire the CUA desktop backend into the shipped Core: `observe` and `computer` are live when the sibling `comgu-cua-driver[.exe]` sidecar is present and return `TOOL_UNAVAILABLE` when it is absent. Read-only mode keeps screen observation and `clipboard_read`.
- Allow channel configuration in `settings.json` (OpenAI tunnel, Tailscale, zrok2) with stored secrets redacted from Debug output and never written to `core.log` or `settings.summary`; on Unix a settings file with channel configuration must be owner-only.
- Add v5→v5 auto-update from GitHub Releases (`comgu5-x.y.z` only): SHA-256 verification against `SHA256SUMS.txt`, silent `msiexec /qn` on Windows and `pkexec dpkg -i` on Linux, and an Updates card in Status. v4 is never detected or removed.
- Linux first setup: use `$XDG_DATA_HOME/comgu5` (or `$HOME/.local/share/comgu5`) when `COMGU_V5_DATA_HOME` is unset, create the default directory privately, and bootstrap `native-state-v5` and a default `settings.json` on a fresh profile.
