# ComGu 5 (native) changelog

## Unreleased — 5.0.3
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
