# Changelog

## [4.5.0]

- Gemini now runs on Linux (Ubuntu and other distributions) with the same connector as Windows: Setup → Connect Gemini, per-folder Gemini toggles, **+ Gemini** folder approval, pairing, **Add Gemini account**, **Disconnect Gemini**, **Create new OAuth pairing** and **Stop this zrok connection**.
- Linux route checks use the installed `tailscale` CLI (`status --json`, `serve status --json`) from fixed paths or `PATH`, and the local port check reads `/proc/net/tcp` and `/proc/net/tcp6`. The `/comgu` path reservation and dedicated `:8443` / `:10000` Funnel routes use the same If-Match ServeConfig transaction through the daemon Unix socket LocalAPI (`/run/tailscale/tailscaled.sock`, `/var/run/tailscale/tailscaled.sock`, `$XDG_RUNTIME_DIR/tailscale/tailscaled.sock`, or `COMGU_TAILSCALE_SOCKET`). No Windows helper is shipped on Linux.
- zrok v2 hosted routes work on Linux the same way as Windows: Reserved Name, public-link proof, auto-resume and up to 8 paired accounts.
- Gemini unified tools are available on Linux: `read`, `view_image`, `find`, `apply_patch`, `files_patch_v1`, `exec_command`, `write_stdin`, `run_project_task`, `job_status`, `job_logs`, `cancel_job`, `observe` and `computer`. Desktop tools follow the existing Linux Desktop permissions (X11/Wayland driver). Project tasks run the existing `test`, `build` or `typecheck` script with system-installed Node/npm and a minimal environment, with the same local approval, grant revalidation and withheld output; Linux has no MXC AppContainer, so the task runs as the current user in the approved folder.
- Linux AppImage and .deb packages now include the Gemini gateway runtime files (`extras/gemini-preview`), which were previously bundled only in the Windows installer.
- Gemini setup wording is platform-neutral, and the confirmation prompt names the platform sandbox or project folder.

## [4.4.0]

- Background typing: `type` and `keypress` accept `window` and `delivery` (`auto` by default). With a target window they post `WM_CHAR` / `WM_KEYDOWN` to the window's focused control without stealing focus, and fall back to foreground `SendInput` when no focused control accepts posted input; `delivery: 'background'` refuses with `BACKGROUND_UNAVAILABLE` and a hint instead. Background keypress covers a single non-modifier key; chords use foreground delivery.
- New `computer` actions: `launch_app` starts an executable with `SW_SHOWNOACTIVATE` (no focus steal), `set_window_frame` moves or resizes a window without activating it, and `invoke_menu` invokes a menu item by its path through UI Automation. Results report the `process`, `window` and `uia` routes.
- UIA deltas: `observe` accepts `since` (a previous `snapshot` id) and returns only controls added or changed since that snapshot, plus a `ui delta` summary of added, changed, removed and unchanged counts.
- Structured refusals now carry hints for stale frames, stale UI snapshots, missing or disabled controls, read-only values and unavailable background input.
- Window capture retries `PrintWindow` with the plain flag when `PW_RENDERFULLCONTENT` returns an all-black image before falling back to `screen_fallback`.

## [4.3.2]

- Computer use is now background-first for pointer input. A coordinate `click`, `double_click`, `scroll` or `drag` on a window frame first tries a UI Automation hit-test and `InvokePattern` at the point, then posts the mouse messages directly to the window when the point is not covered by another window, and only falls back to foreground `SendInput` when neither works. Background delivery leaves the foreground window alone, so an agent can work with a window that is partly covered without stealing focus.
- `computer` actions accept `delivery: 'auto' | 'background' | 'foreground'` on `click`, `double_click`, `scroll` and `drag` (default `auto`). `background` refuses with `BACKGROUND_OCCLUDED` or `BACKGROUND_UNAVAILABLE` and a hint instead of activating the window; `foreground` always activates the window and uses physical input. Results report the route actually used (`uia`, `post_message`, `sendinput`).
- `type` and `keypress` focus the frame's window first when the caller passes a window-bound `frameId`, so a background click followed by typing still lands in the intended window.
- Window capture treats an all-black `PrintWindow` result as a failed window capture and falls back to screen pixels marked `screen_fallback`; a failed screen capture now returns `CAPTURE_UNAVAILABLE` instead of a generic helper error.

## [4.3.1]

- Gemini `exec_command` now prints the private `Terminal handle` in the text result beside the session ID, so Gemini Chat mode (which does not read `structuredContent`) can continue a running command with `write_stdin`. The handle is redacted from recorded history and logs.
- Gemini's stateless `exec_command` caps its initial yield at 5 seconds, so the call returns a session handle well before Gemini's 20-second client timeout; poll with `write_stdin` for longer commands. ChatGPT and Task mode keep their existing yield and text format.

## [4.3.0]

- One Gemini route (Tailscale or zrok) now serves up to **8 Gemini accounts** at the same time. Each account is its own confidential OAuth client with its own Client ID, Client Secret, one-time pairing code, access token and refresh token; the first account stays in the original pairing fields so existing profiles keep their pairing after upgrade.
- Setup gains **Add Gemini account** for both Tailscale and zrok: it arms another account without revoking the ones already paired, shows how many accounts are connected (N of 8), and refuses a ninth account with `GEMINI_PAIRING_LIMIT`. **Disconnect Gemini** and **Stop this zrok connection** still revoke every account on that route.
- `observe`, `computer` and the project job tools work for several paired Gemini accounts side by side; each account's jobs stay scoped to that account.
- Ticking or unticking Gemini on another folder now takes effect on an active Tailscale or zrok connection immediately: the folder joins or leaves Gemini's workspace list without re-verifying, re-pairing or restarting the route. The connection belongs to its primary folder (the one selected when the route was created); only disabling that primary folder still requires a new Verify. Existing pairings are migrated to the primary-folder key, so upgrading keeps the same OAuth client and tokens.
- Lower idle memory and CPU: the renderer skips re-applying translations and repainting folder and permission lists when the pushed state has not changed.

## [4.2.0]

- Tool parity: ChatGPT and Gemini now expose the same tools. Gemini gains `view_image`, `apply_patch`, `exec_command` and `write_stdin`, bounded by the same host permissions as ChatGPT Core. ChatGPT Core gains `files_patch_v1` and the project job tools `run_project_task`, `job_status`, `job_logs` and `cancel_job`.
- Gemini `observe` and `computer` are now the same tools ChatGPT Desktop registers — full action set (keys, typing, drag, clipboard, focus), all observe modes and the same schemas — gated only by the host screen/control/clipboard permissions. The separate Gemini consent dialog and five-minute window-scoped grant are removed.
- `find` follows one rule on both sides: it is exposed only while command execution is off.

## [4.1.9]

- Add an explicit **Create new OAuth pairing** button to the zrok v2 Setup panel. It rotates only the active pairing and reveals fresh Client ID, Client Secret and approval PIN without repeating the route proof, closing the listener or changing the saved zrok route and resume intent.
- The existing pairing is still reused automatically while its tokens remain valid; choose Create new OAuth pairing when a new Gemini Custom App needs its own credentials.

## [4.1.8]

- Gemini OAuth tokens now survive access-token expiry without re-pairing: one-hour access tokens rotate, the refresh token stays valid for one year, and every refresh is fsynced to the existing pairing file. `handshake-status.ndjson` records credential-free rejection reasons such as `refreshInvalid`, `refreshExpired`, `clientMismatch` and `missingClientSecret`.
- Gemini uses one unified tool tier: remove the Gemini read-only/edit split so every enabled Gemini folder gets the full Gemini tool set (read, find, files_patch_v1, project tasks, window-scoped observe/computer), still bounded by host capabilities and native consent. Existing paired profiles keep their pairing across upgrade. ChatGPT Core/Desktop tools and permissions are unchanged.

## [4.1.7]

- On Windows, one Gemini MCP adds separately approved window-scoped Computer Use and confined project tasks, while preserving the existing pairing and scoped file tools.
- Project jobs return durable IDs, status and exit codes. Repeating the same request ID cannot cause another launch.
- Read-only Gemini profiles retain their file-only discovery and deny stale Computer Use or job calls.

## [4.1.6]

- Run each local control request once and report incomplete replies instead of leaving the client waiting.
- Drain accepted Desktop and CLI control work before releasing profile ownership during shutdown, and keep ownership while timed-out cleanup is still running.

## [4.1.5]

- Restore a previously verified and paired Gemini zrok v2 connection across ComGu restarts. A previously stopped or unverified route does not reopen.
- Keep the verified route available when global tool capabilities are narrowed without changing the workspace grant. A changed grant, unapproved capability increase or failed proof remains blocked.

## [4.1.4]

- Verify the zrok v2 route to this ComGu listener independently from browser access and Gemini authorization.
- When the independent check receives a zrok warning, offer to open the original share for manual review. No pairing values are shown until a new verification passes.

## [4.1.3]

- Explain why a Windows Gemini HTTPS route was blocked and show the next step only after each setup milestone is reached.
- Let an eligible already-public HTTPS root coexist with the three scoped ComGu routes only after explicit Windows approval. Keep unrelated mappings, earlier pairings, and previous settings on cancellation.
- Allow an optional existing zrok v2 Reserved Name on Windows after explicit approval and a public HTTPS check. Keep Tailscale settings and pairings separate.
- Show supported local connector actions and live command status in Activity. Device receipts and their copy formats do not include command arguments, output, or credentials.

## [4.1.2] - Unreleased

- Offer a standard HTTPS Gemini MCP URL on Windows at `/comgu/mcp`. Detect it for new setups and offer existing dedicated-port profiles an explicit switch without revoking old credentials.
- Publish scoped MCP and OAuth routes together after consent. Keep named Tesseract and Creative routes, private ports, and GPT access unchanged. Do not silently replace conflicting mounts.

## [4.1.1]

- Connect a dedicated Windows Gemini route from Setup without a terminal. Require native approval, bind the authenticated gateway first and verify Funnel before offering credentials.
- Keep existing folder grants, profile, credentials, addresses and valid pairings. Never take over another process's Funnel. Leave legacy and shared port 443 routes unchanged.

## [4.1.0]

- Add guided Gemini setup on Windows with explicit folder selection and reusable pairing.
- Let GPT and Gemini use the same folder by choice while keeping each connector's permissions separate.
- Preserve GPT Shell and existing permissions, and improve route restart and legacy re-grant handling.

## [4.0.0] - 2026-12-14

- **Breaking:** replace Gemini `apply_patch` with `files_patch_v1`; refresh cached MCP tool definitions. ChatGPT keeps `apply_patch` and its shell.
- **Breaking:** remove the Chrome extension and chat recording, resumption, agent and OpenRouter-based Goal/Compact controls. Leave existing local records in place. Use an explicit workspace for multi-folder changes.
- Keep ChatGPT shell commands and scoped interactive continuations. Stop waiting for browser evidence, retain undelivered replies on interrupted writes and drain pending shell launches on shutdown.
- Keep the Windows Gemini connector separate and opt-in. Limit edits to hash-checked single-file text patches; revalidate the approved workspace and current permissions before writing.
- Restore native ESM CLI lookup of ripgrep and tunnel tools.
- Reuse fresh update offers, revalidate stale ones, prevent duplicate installer launches and show more specific update errors.

## [3.3.12] - Unreleased

- Restore the Linux Core connection on the next settings save after a failed Desktop reconnect. An explicit Disconnect stays disconnected.
- Report when an X11 background window cannot be captured without capturing the whole display or returning a coordinate frame.

## [3.3.11] - Unreleased

- On Linux only, opt in to using the existing OpenAI Core connector for permitted desktop observation and control. No second OpenAI tunnel is required. Existing configurations keep Desktop separate by default; Windows still uses the existing split.
- Check Desktop permissions when a tool is called, including after a caller has cached the tool list. Fix X11 helper discovery and whole-screen capture when no window is active.

## [3.3.10] - Unreleased

- Add an opt-in Windows Gemini workspace connector in Setup. It offers text reading, file search, and patches only within one approved folder. Image viewing, terminal, and computer control stay out of the Gemini connector. The existing ChatGPT Core connection and browser protocol are unchanged.
- Reuse an existing Gemini pairing for the same HTTPS origin and workspace when its authorization is still valid.

## [3.3.9] - Unreleased

- Add an opt-in Windows Gemini connectivity preview packaged independently of the existing OpenAI Tunnel. The preview exposes one synthetic, read-only fixture and never creates a public service automatically.

## [3.3.8] - Unreleased

- Do not wait for browser chat attribution before standalone Core reads with absolute paths and non-interactive commands with an explicit absolute working directory. Approved roots, protected worker runs, and terminal session ownership are unchanged.

## [3.3.7] - Unreleased

- Ship read-only command status for verified same-chat terminal owners. Status does not send input or consume output. Unattributed chats remain unsupported.
- Correct the Windows ARM64 release test harness to use absolute marker paths and report shell diagnostics if the fixture fails. Command-status runtime behavior is unchanged from the unpublished candidate.

## [3.3.6] - Not published

- Add a read-only `write_stdin` status mode for live terminal sessions issued an authenticated same-chat status handle. It reports command state without consuming output or sending input.
- Unattributed chats cannot use status mode. Unknown status does not prove that a command exited, and ordinary output polling is unchanged.

## [3.3.5] - Unreleased

- Stop the Windows non-PTY process tree when a terminal session is interrupted, not only the direct child.
- Keep the v3.3.4 candidate's workspace, recording, installer, and Desktop reliability fixes.

## [3.3.4] - Unreleased

- Preserve the current chat workspace and the latest persisted Run state.
- Improve Desktop session switching, history loading, and browser journal delivery.
- Fix text encoding in interface copy, tool descriptions, and regression tests.
- Make CLI installs and updates more reliable, and bound memory during Desktop updater downloads.
- Retain bundled ripgrep discovery after a POSIX login shell initializes.

## [3.3.3] - 2026-11-09

### Security and reliability
- Persist independent, high-entropy Core and Desktop MCP URL bearer secrets across app restarts.
- Keep existing MCP paths private; corrupted credential files fail closed instead of silently rotating connector URLs.
- Local server remains loopback-only; this release does not publish a public HTTPS hostname or create a Cloudflare named tunnel.

## [3.3.2] - 2026-09-19

3.3.2 fixes project/GPT chat URL recognition and completes tokenless npm Trusted Publishing for `comgu-cli`.

### Fixed
- ChatGPT project/GPT routes such as `/g/<project-or-gpt>/c/<conversation-id>` now resolve the final conversation id correctly.
- Existing project chat tabs can be reused instead of being missed by the extension and duplicated by revival fallback behavior.
- Ordinary `/c/<id>` and legacy `chat.openai.com/c/<id>` routes remain supported.

### Release infrastructure
- npm publishing now uses GitHub Actions OIDC Trusted Publishing with direct publish permission and provenance, without a long-lived npm token.
- CLI npm installs continue to bootstrap the same checksummed GitHub Release payload as the shell and PowerShell installers.
## [3.3.1] - 2026-09-16

3.3.1 makes headless Linux CLI setup self-contained and aligns folder authority switches with the rest of the ComGu UI.

### Fixed
- `comgu setup` on headless Linux now creates a persistent user-private fallback wrapping key automatically when systemd credentials, an explicit environment key, and Secret Service are all unavailable.
- The fallback key is validated as a regular file owned by the current user, mode `0600`, and exactly 32 canonical Base64 bytes; malformed or unsafe existing files fail closed and are never overwritten.
- Existing vault state is never silently rebound to a new fallback key when its prior secure source is unavailable.
- Clone preparation removes the Linux fallback key together with other credential state.
- Folder ON/OFF controls now reuse the same switch component as Permissions and Sub-agent controls, making state visually consistent in dark and light themes.

### Compatibility and security
- systemd credential, explicit environment, and Secret Service providers retain priority over the profile fallback.
- No credential material is written into the systemd user unit, command line, logs, connector metadata, or CLI output.
- Workspace/enabled-root authority, caller identity, pairing, terminal ownership, command confinement, and Wayland frame authority are unchanged.
- Release targets remain Windows x64/ARM64, macOS arm64, and Linux x64/ARM64. macOS artifacts remain unsigned and unnotarized.

## [3.3.0] - 2026-09-15

3.3.0 replaces chat-bound workspace selection with a persistent enabled-folder allowlist managed directly from Home. Folder authorization is now simpler for users while Run/worker narrowing and command confinement remain fail closed.

### Changed
- Approved folders now expose a persistent ON/OFF authority toggle in Home; ordinary file and command access no longer depends on selecting a Primary/Shared workspace for each chat.
- Chat identity is retained for recording, attribution and orchestration but no longer grants filesystem roots.
- Active Runs automatically snapshot the enabled roots as their authority ceiling; workers may narrow the set but cannot widen into a disabled root.
- The retired Primary/Shared and pending-chat workspace picker UI has been removed.

### Security and compatibility
- Disabled roots are rejected through both virtual and native path forms.
- Windows command sandboxing, caller identity, pairing, terminal ownership and Wayland raw-coordinate frame authority remain enforced.
- Existing roots migrate compatibly: an absent legacy `enabled` field means ON.
- Release targets remain Windows x64/ARM64, macOS arm64 and Linux x64/ARM64. macOS artifacts remain unsigned and unnotarized.
## [3.2.0] — 2026-09-13

3.2.0 is the durable multi-machine runtime release. It adds the standalone Windows/Linux CLI, shared profile ownership across Desktop and CLI, stable per-machine identity, recoverable Durable Runs, lifecycle-owned Desktop drivers, and capability-gated Linux desktop automation while keeping ambiguous mutations fail closed.

### Added
- Standalone ComGu CLI packages for Windows x64/ARM64 and Linux x64/ARM64, with setup/status/admin flows and a shared local runtime control channel.
- Durable Run checkpoints and recovery for long-running goals across turn cutoffs, browser reconnects and app restarts; uncertain mutations enter `needs-reconciliation` instead of replaying automatically.
- Linux Desktop adapters for X11 and portal-gated Wayland with explicit capability projection.
- Stable machine metadata for multi-machine routing and command-result attribution.

### Changed
- Desktop and CLI now share one frontend-independent profile ownership authority. The losing frontend stays out of mutable profile initialization.
- Machine/config/credential bootstrap occurs only after profile ownership is proven.
- Default CLI profile resolution follows the same legacy-userData compatibility rules as Desktop upgrades.
- DesktopDriver lifetime is owned by the connection generation and disposed deterministically on disconnect, reconnect, startup failure and shutdown.
- Pixel-coordinate desktop actions require frame identity; semantic ref navigation remains frame-free so app/sidebar navigation does not require a screenshot coordinate contract.

### Security and correctness
- Unix ownership recovery uses generation-aware exclusive records and process-start identity so stale recovery cannot replace a live creator or trust a recycled PID.
- Wayland keyboard-only authority remains usable when granted, while pointer coordinates fail closed without an authoritative selected-stream frame.
- DurableRun state persists before publication and recovery loading remains single-flight.
- Runtime feature startup/shutdown races, lazy Agents installation and Windows descendant cleanup have deterministic regression coverage.
## [3.1.5] ? 2026-09-09

3.1.5 supersedes the unreleased 3.1.4 candidate and carries its Linux secure-storage and extension-reachability fixes, plus bounded process-group cleanup for Linux GUI release smoke jobs.

### Fixed
- GNOME/Ubuntu secure-storage startup explicitly selects gnome-libsecret before OSCrypt initialization while preserving fail-closed rejection of insecure Linux v10 fallback.
- Browser companion status distinguishes an absent Desktop app from secure-storage, approval, disconnect, protocol-mismatch and retryable pairing states without dropping held observations.
- Linux DEB/AppImage GUI release smoke terminates the full Xvfb/Electron process group and waits for closed stdio, preventing orphan descendants from hanging release jobs after startup proof.
- Production dependency patches include sharp 0.35.4 and Hono 4.13.7; the production dependency audit is clean.

### Compatibility and security
- Windows x64/ARM64, macOS ARM64, Linux x64/ARM64 remain supported release targets.
- macOS artifacts remain unsigned and unnotarized.
- CALLER_IDENTITY_REQUIRED, WorkspaceScope, MXC confinement, exact search, permission gates and plaintext-secret prohibitions are unchanged.


All notable changes to this project are documented here.

This project is in **beta** despite its version number. Behavior may still change between
releases.

The app and the `extension/` companion are versioned together. **Reload the
extension after updating the app**. If their bridge protocols are incompatible,
the app refuses the extension and asks you to reload the matching copy.

## [3.1.4] ? 2026-09-09

3.1.4 is a cross-platform reliability hotfix for Linux secure credential storage, extension-to-Desktop reachability diagnostics, and Linux GUI release validation.

### Fixed
- GNOME/Ubuntu sessions now request Electron's `gnome-libsecret` password store before safeStorage initializes, while preserving an explicit user `--password-store` choice and leaving KDE backend selection to Electron.
- Linux credential-provider diagnostics distinguish provider unavailable, rejected insecure `v10` fallback, retryable credential access failures, and positively unreadable stores without logging secret or ciphertext data.
- The browser companion reports when Desktop is reachable but pairing is blocked by secure credential storage or approval instead of collapsing every non-ready state into "app not reachable". Held observations remain queued until Desktop accepts them.
- Linux release GUI smoke is readiness-driven instead of relying on a fixed 12-second intentional timeout, reducing false failures on slower hosted x64 runners.

### Security and compatibility
- Linux `v10` hard-coded-key ciphertext remains rejected. ComGu does not add a plaintext/basic-text fallback.
- Ambiguous decrypt failures preserve the encrypted credential blob and remain fail-closed for writes.
- Explicit browser Disconnect, exact extension-origin approval, `CALLER_IDENTITY_REQUIRED`, WorkspaceScope, MXC confinement, permission gates, and exact-search behavior are unchanged.
- Release targets remain Windows x64/ARM64, macOS ARM64, Linux x64/ARM64. macOS artifacts remain unsigned and unnotarized.

## [3.1.3] — 2026-09-07

3.1.3 hardens child-process credential isolation, browser-extension pairing, outbound-destination review and release security gates without changing ComGu's workspace or exact-search model.

### Security
- Model-launched child processes now inherit only a narrow OS/runtime environment allowlist; unrelated host provider, cloud, CI and package-manager credentials no longer flow into child environments by default.
- First-time browser companion pairing requires explicit Desktop approval, authenticated requests remain bound to the approved extension origin, and revocation clears both origin approval and bearer token.
- Security CI now scans tracked source for high-confidence committed secrets, unexpected runtime destinations, upstream-owner runtime residue and floating GitHub Action refs, and audits production dependencies.

### Privacy
- Expected app-managed egress is documented and backed by a Windows x64 runtime observation. ComGu has no product analytics/telemetry, advertising, crash-reporting, webhook or maintainer-owned telemetry endpoint.
- Goal Mode remains OFF by default and continues to send its documented authored-user/final-assistant conversation subset to OpenRouter only when Goal is used.
- Previous upstream maintainer identity was removed from current Linux package metadata.

### Changed
- Existing approved extension refresh/reload remains automatic after the one-time trust decision.
- OpenAI and Cloudflare tunnel adapters retain their existing behavior while receiving only explicitly required subprocess environment values.
- WorkspaceScope, Windows MXC confinement, permission gates and exact-search behavior are unchanged; there is no zvec/search behavior change in this release.
- macOS artifacts remain unsigned and unnotarized.
## [3.1.2] — 2026-09-06

3.1.2 focuses on ChatGPT companion reliability, Overwrite interoperability and a smaller cross-platform package while keeping the original exact-search stack and existing security boundaries.

### Changed
- The companion extension can refresh the materialized extension copy with the desktop app and exposes an explicit Reload action, reducing manual disable/enable cycles after app updates.
- Native packaging now stages only the target CPU runtime for MXC and trims unused node-pty/tree-sitter build payloads. Startup-sensitive native package families remain broadly unpacked because measured narrow-ASAR packing regressed startup latency.
- Windows x64 package footprint drops from about 157.56 MiB to 148.40 MiB for the installer and from 543.50 MiB to 493.08 MiB unpacked in the recorded optimization benchmark.
- ComGu keeps the original exact-search behavior. The experimental zvec Smart Search work is not part of this release.

### Fixed
- ChatGPT workspace selection now gives a recoverable stale-extension/worker mismatch path instead of surfacing a raw `unknown_message` failure.
- Overwrite mode preserves ChatGPT-native copy controls and generated-file/download links instead of hiding them behind the replacement stream.
- Windows UI Automation scans get a bounded 15-second helper watchdog so slow hosted Windows providers are not retired just beyond the old 8-second limit; fast window-metadata operations keep their existing shorter deadlines.
- Packaged Core smoke/benchmark tooling no longer depends on an undeclared MCP client package.

### Security and compatibility
- MXC command confinement, WorkspaceScope authority, path virtualization, permission gates and fail-closed behavior are unchanged.
- Release packaging continues to cover Windows x64/ARM64, macOS ARM64 and Linux x64/ARM64. macOS/Linux Run command confinement remains fail closed where no proven backend exists.
- macOS artifacts remain publisher-unsigned and unnotarized.

## [3.1.1] ? 2026-09-03

3.1.1 moves workspace authority from a global next-Run choice to an explicit per-ChatGPT-conversation selection and makes the existing Sub-agent setting visible in the header.

### Added
- Per-chat workspace selection with one Primary approved root plus optional Shared roots, persisted by exact ChatGPT conversation id.
- Companion-extension workspace pill beside the ChatGPT composer with approved-root names only and multi-select scope editing.
- Explicit Desktop fallback selection for unidentified/no-extension file and terminal calls; this fallback is non-durable and cannot authorize Prime or workers.
- Header Sub-agent on/off switch backed by the existing multi-agent authority setting.

### Changed
- Fresh Prime Runs inherit the exact chat workspace as their immutable Run ceiling; Workers may inherit or narrow that scope only.
- Compact & Resume transfers exact per-chat workspace authority to the new conversation.
- Renaming an approved root updates friendly display names while preserving path identity; removing a root retires old chat/manual authority so remove/re-add cannot resurrect it.

### Fixed
- Connection status and Connect/Disconnect copy now re-render from the latest live state after locale/state updates instead of being overwritten by static i18n repaint.
- Thai connection/workspace fallback labels remain readable and update with the current locale.
- Extension workspace state reuses the existing activity refresh path at startup, avoiding an extra request that disturbed navigation/reload lifecycle timing.

### Security
- No selected chat scope means no ordinary file/terminal authority. Exact chat identity always overrides the unidentified Desktop fallback.
- The extension and renderer receive friendly approved-root names/ids only; native paths remain in the main process and arbitrary native path input is not accepted.
- Model arguments cannot widen chat, Prime, or Worker authority. Existing v3.1.0 Windows MXC confinement and fail-closed behavior remain unchanged.

### Known release caveat
- macOS and Linux still do not have a proven Run command-confinement backend, so Run-scoped commands fail closed there. File workspace enforcement remains available.
- macOS DMG/ZIP artifacts are publisher-unsigned and unnotarized. Gatekeeper may warn on first open.

## [3.1.0] — 2026-09-02

3.1.0 makes an active multi-agent Run a real workspace authority boundary instead of only a
coordination concept. File tools and Run-scoped commands now consume the same immutable
Primary/Shared scope, Windows command descendants are OS-confined with MXC ProcessContainer, and
unproven confinement fails closed rather than falling back to an unrestricted shell.

### Added
- Explicit Run `WorkspaceScope`: one Primary approved root plus optional Shared roots. Prime gets
  the Run scope; Workers inherit it or narrow to a subset and can never widen it.
- Run scope UI showing the active short RunId, Prime/Worker effective roots, next-Run approved-root
  selection, and command-sandbox readiness.
- Explicit Windows host-preparation action for MXC AppContainer fallback hosts. Build, test, startup
  and ordinary command spawning never elevate or perform that preparation implicitly.
- Canonical System Health v1 for Desktop, MCP Core, Tunnel, Browser bridge, Extension, Prime and
  Workers using `healthy | starting | degraded | disconnected | recovering | failed`.
- Bounded Recovery Manager v1 for reversible bridge/tunnel/browser/Prime recovery, fenced by the
  active RunId and effective-scope fingerprint before and after every action.
- Windows adversarial and packaged-runtime release gates that prove an outside-scope canary cannot
  be read or written by a Run command or its descendants.

### Security
- All active-Run file operations use the caller's effective WorkspaceScope as their only root
  authority; learned cwd is convenience state and cannot widen access.
- Active-Run Windows terminal sessions and descendants are created through MXC ProcessContainer.
  If the backend or required host preparation cannot be proven, `exec_command`/`write_stdin` fail
  closed with no unrestricted fallback.
- Long-running terminal sessions are bound to conversation, RunId and scope fingerprint. A stale
  session is terminated when the Run disappears or its authority changes, including a terminal
  opened before the Run existed.
- The Node/npm compatibility mirror is read-only inside the command sandbox and is integrity-checked
  before reuse rather than trusting a predictable marker alone.

### Known release caveat
- macOS and Linux do not currently have a proven Run command-confinement backend, so Run-scoped
  commands fail closed there. File WorkspaceScope enforcement remains available.
- macOS DMG/ZIP artifacts are publisher-unsigned and unnotarized. Gatekeeper may warn on first open.

## [3.0.1] — 2026-09-02

3.0.1 repairs Windows upgrade continuity and credential migration after the 3.0.0 identity rename.

### Fixed
- Windows NSIS keeps the long-lived v2.x upgrade GUID, so installing 3.0.1 upgrades the existing ComGu entry instead of registering a second application.
- The installer removes only the known-bad side-by-side 3.0.0 installation identity before continuing, without deleting app data.
- Existing users keep the legacy Electron userData directory before safeStorage initializes, preserving the original Local State/DPAPI key pairing with secrets.bin. Clean installs continue to use the ComGu userData directory.
- Secret-storage failures now distinguish unavailable OS storage from unreadable existing ciphertext, while preserving the encrypted file and keeping raw diagnostic logs unchanged.
- Known credential-storage errors shown as app UI are localized; diagnostic activity entries remain raw technical text.
## [3.0.0] — 2026-09-02

3.0 is the major ComGu integration release: complete ComGu identity/migration, full live Thai UI, verified cross-platform updates, Windows launch-at-login, browser-family affinity, durable prime auto-wake, and hardening around ChatGPT approval/Fiber orchestration.

### Added
- Verified updater targets for Windows EXE, macOS DMG, Linux DEB and AppImage with exact asset matching and SHA-256 verification.
- Windows launch-at-login control backed by the actual Electron login-item state.
- Setup browser-family selection for Brave, Chrome, Edge and Chromium, including `same as prime` affinity.
- Durable one-shot prime wake when worker reports arrive while the exact prime conversation is idle.

### Changed
- Completed ComGu application/package/installer identity and copy-first migration of legacy config and encrypted secrets.
- Expanded natural Thai localization across desktop, diagnostics, updater and companion-extension UI with live switching.
- Worker spawn, revival, Compact & Resume and prime wake now preserve proven browser family and fail closed when an explicit target is unavailable.
- Updater IPC is platform-neutral and never auto-downloads or auto-installs an available release.
- Release support is Apple-silicon-only on macOS; Linux continues to ship x64/ARM64 DEB and AppImage packages.

### Fixed
- Preserved native ChatGPT approval controls when ComGu renders replacement activity.
- Refreshed hidden-tab terminal Fiber scans so Goal/continuation state can settle correctly.
- Reduced load sensitivity in PowerShell pipeline integration probes without weakening their shell-behavior assertions.

### Known release caveat
- macOS DMG/ZIP artifacts are publisher-unsigned and unnotarized. Gatekeeper may warn on first open.
## [2.0.2] — 2026-08-26

2.0.2 is the first **ComGu** friend build: a rebrand and continuation of the original project with
Thai/English UI support, cross-platform packaging work, and safer automatic compaction. The
already-published upstream 2.0.1 history remains intact.

### Added
- **ComGu branding and mascot** across the current desktop UI, MCP connector display names,
  companion extension and release packaging while compatibility identifiers remain stable.
- **English/Thai localization** across the deterministic desktop and companion-extension UI, with
  live locale switching and one persisted locale authority.
- **Native release jobs now cover six host/CPU combinations:** Windows x64 + ARM64, macOS Intel +
  Apple silicon, and Linux x64 + ARM64. Every package job verifies it is running on the requested
  native host before packaging and smoke-tests the packaged native runtime before upload.
- **macOS ships DMG and ZIP artifacts for both architectures.** CI verifies each ZIP, verifies and
  mounts each DMG, and checks the resulting `.app` bundle, executable and `Info.plist` before the
  release candidate is assembled.
- **Linux ships AppImage and DEB artifacts for both architectures.** The DEB is installed on the
  exact Ubuntu 24.04 runner that built it. The AppImage is launched normally under Xvfb with an
  isolated first-run profile, then launched again with the static launcher's user-namespace probe
  forced to fail so the documented `--no-sandbox` fallback is covered independently. Both launches
  must reach app, window and renderer-state readiness; native dependencies are executed separately
  from the unpacked package before either artifact smoke.
- **Target-native runtime payload staging now spans all release platforms.** Sharp/libvips,
  node-pty, tree-sitter, tunnel-client and ripgrep are selected and validated for the target OS/CPU
  instead of inheriting whatever native payload happened to be installed on the packaging host.

### Changed
- **Automatic compaction now waits for a safe turn boundary.** Crossing the configured context
  threshold while ChatGPT is answering arms compaction without pressing Stop; the live answer and
  local tool work settle naturally before Compact & Resume starts once.
- **Linux packaging is Noble-compatible and keeps stable public filenames.** DEB dependencies allow
  Ubuntu 24.04's time64 GTK/AT-SPI package names, AppImage uses electron-builder's static 1.0.3
  runtime rather than depending on legacy FUSE2, and public artifacts remain `x64`/`arm64` even
  though individual Linux packaging formats use different native architecture aliases internally.
- **Linux desktop identity is explicit.** `desktopName` and `StartupWMClass` now share the
  `com.chatonsteroids.app` identity so installed launchers can associate the running Electron window
  with the generated desktop entry.
- **The app packaging icon is generated at 1024ร—1024** for Retina-quality macOS ICNS conversion;
  the Chrome extension keeps its existing 16/32/48/128 icon set.
- **Release publication fails cheap.** Tag/version mismatch, missing reviewed notes, public-history
  privacy failure and an already-existing GitHub release are rejected before the six native package
  runners are allocated. Candidate artifact names are run-id based so branch names containing `/`
  cannot invalidate the final upload.

### Known release caveat
- **The macOS DMG/ZIP artifacts are currently publisher-unsigned (no Apple Developer ID) and
  unnotarized.** Apple-silicon Mach-O executables can still carry ad-hoc platform signatures; those
  do not identify a publisher or establish Gatekeeper trust. The native builds and archive/runtime
  checks are covered by CI, but Apple Developer ID signing/notarization is not configured in the
  release workflow yet, so Gatekeeper may warn when those artifacts are opened.

## [2.0.1] — 2026-08-25

This is the post-2.0 hardening pass. It is unusually broad because it combines the reusable-worker
rewrite, a live transcript/Goal investigation, session-store recovery work, the first Computer Use
overhaul tranche, and an adversarial restart/race audit. The detailed engineering log is in
`docs/bughunt-2026-08-25.md`.

### Added
- **Workers are reusable ChatGPT conversations.** A worker that finishes normally now sleeps,
  preserves its full conversation/history and frees its worker slot. `agents action=message` wakes
  a sleeping worker in that same chat. If the tab is still open the extension reuses/focuses it;
  if it was closed the app reopens the exact stored `/c/<conversation>` and types the prime's new
  instruction as a real user message. Waking requires a free worker slot and fails before queueing
  or typing when no slot is available. A worker becomes permanently non-revivable only after its
  recorded context reaches the 400k worker ceiling and it next stops.
- **Worker revival is crash-safe and durable.** Revival has its own browser command, exact
  conversation fence, durable lease, receipt replay, app-restart restoration and browser ACK
  recovery. Browser redemption is now the arbitration cut: once a page owns the durable wake,
  concurrent MCP liveness cannot steal or duplicate it.
- **Worker ownership now survives the active run itself.** When the final slot-holding worker
  sleeps, the global run is parked immediately so another prime chat can start workers, while the
  original prime retains its complete worker history, exact conversation bindings and revival
  authority. `agents status` is caller-scoped, fresh workers can be spawned without consuming old
  sleepers, same-named workers from different primes stay isolated, and Compact & Resume transfers
  the complete dormant/active history to the resumed child chat. Turning Multi-agent off now parks
  live execution and withdraws worker browser commands without deleting those histories; disabled
  restarts preserve them, and only explicit Clear swarm discards the retained ownership.
- **Specific Goals are durable per-chat state.** Reopening a finished chat restores its goal text
  without auto-firing stale work; Compact & Resume transfers the same objective to its child,
  including crash-recovery repair, so an unattended chain of resumptions keeps pursuing one goal.
  A Goal completion decision stops the current loop without silently deleting the user's saved
  objective; it remains until explicitly cleared or replaced.
- **`exec_command` accepts `cmds`** for up to 20 related commands in one shell session, preserving
  variables/cwd between items and returning labeled per-command exit codes. `max_output_tokens`
  controls the model-facing output budget, and `write_stdin` keeps the same bounded semantics.
- **Desktop observations keep immutable recent screenshot frames and UIA snapshots.** Semantic
  refs point at cached AutomationElement handles scoped to helper generation/snapshot identity,
  coordinate actions require retained frame identity, and batches expose exact partial-completion
  and route evidence. Same-call verification can wait for foreground/window/UI conditions and
  optionally capture the resulting state.
- **Retained session history is paged in the Chat UI.** The session list now reports the real
  retained total, loads older pages on scroll and uses cursor deltas for live detail refresh
  instead of repeatedly resending the same large tail.
- **Approved roots can be renamed from the Home UI.** The editor survives unrelated renderer
  pushes, keeps failed drafts for retry and cancels if authoritative state removes or renames the
  target.

### Changed
- **Desktop automation's hot path was overhauled without expanding the public two-tool surface.**
  The helper is prewarmed only when native Desktop capabilities are published, fixed sleeps were
  removed from common focus/action paths, window/UI/pixel acquisition can use one internal
  snapshot request, UIA traversal is bounded with TreeWalker + CacheRequest, and read-only window
  capture tries a background path before any visible-screen fallback.
- **The tested bundled `tunnel-client` now wins by default.** An explicit configured binary still
  wins; PATH/common-install copies are fallback only. Tunnel discovery/version checks are cached,
  and the development bundled path now resolves the repository resource correctly.
- **Windows command startup is cheaper and more deterministic.** Explicit short yields are honored
  instead of being clamped to ten seconds, default PowerShell starts without the user profile,
  shell discovery is memoized, and Java/Go PATH reachability checks are cached against the exact
  environment while explicit `JAVA_HOME` / `GOROOT` keep priority.
- **Browser setup now follows actual feature dependency.** The extension is required only when
  recording or multi-agent is enabled. Durable pairing and live browser presence are separate
  states, so a stored token alone no longer makes Setup claim the extension is currently connected.
- **Filesystem-root setup uses the capability set that really needs a root.** Mixed Core/Desktop
  configurations cannot skip folder approval merely because Desktop is enabled, while genuine
  screen/control/clipboard-only setups remain allowed without a filesystem root.
- **The main window adapts to the current Windows work area** instead of forcing a fixed 1080x700
  non-resizable surface that can exceed small or DPI-scaled displays.
- **Session retention is continuous rather than startup-only.** It runs immediately, then on a
  coarse six-hour singleflight interval, honors the current retain-days setting and scans the
  uncapped attachment catalog instead of an arbitrary first 5,000 directories.
- **Goal configuration is internally consistent.** Recording-off forces Goal off instead of
  persisting a combination that cannot ever supply a transcript. A specific goal can still open a
  New Chat and become its first user message, but an unsent opening goal is never attached to an
  unrelated existing chat navigated to while the provider request is in flight.
- **The stock Goal continuation prompt is slightly more persistent.** It now continues while a
  concrete requested task or question remains unreported/unanswered and stops only when ChatGPT
  clearly presents the whole requested job as complete. It still treats an explicit all-done claim
  as authoritative and does not invent extra testing, polish or follow-up. Existing installs whose
  saved prompt is byte-for-byte the old stock default migrate automatically; edited prompts do not.

### Fixed
- **Quitting always quits.** Quit could hang forever: the app kept running with its window and
  tray already gone, still holding the single-instance lock, so every later attempt to start Chat
  On Steroids silently did nothing and the only way out was Task Manager. Two independent faults
  produced it. The first was logging: Electron keeps a `BrowserWindow` object after destroying the
  window, so the renderer push read `webContents` off a corpse and threw — and because log
  listeners run synchronously on the writer's stack, every teardown log line threw into the
  teardown step that wrote it. The MCP drain's force-close timer died on its own warning before it
  could force anything, leaving the app draining a half-closed tunnel socket with no deadline left
  to save it. The second was the quit itself. Teardown ended by calling `app.quit()` from the
  promise continuation that finished it, and Electron drops a quit raised from there: measured on
  Windows, that call returns without even emitting `before-quit`, while the identical call one
  macrotask later quits normally — so a clean, fully drained teardown still ended in a process that
  would not leave. Renderer pushes now check for a destroyed window, a failing log listener can no
  longer break the code that logged, the two force-close paths act before they report, and teardown
  is both bounded and terminal: each phase has its own budget, and the sequence always ends in
  `app.exit(0)`, which has no such veto.
- **Quit no longer pauses for fifteen seconds on the extension's own connection.** The bridge
  swept for idle connections once when it stopped, which cannot see the request that is in flight
  at that instant — and the extension polls constantly, so on a real quit there almost always was
  one. That socket returned to keep-alive idle when its response finished and nothing looked
  again, so every quit waited out the full 15s force timeout. The drain now keeps sweeping, and
  retires the socket the moment its request is done.
- **Terminal sessions no longer outlive the app on Windows.** node-pty's ConPTY backend reports a
  pid of `0` until its console pipe connects, well after the spawn path recorded it, so every tty
  session carried pid `0` for life: `list_processes` advertised a pid nobody could act on, and
  termination skipped `terminateProcessTree` under its own `pid > 0` guard — leaving the shell and
  its console host alive whenever node-pty had deferred its internal `kill()`. The pid is now read
  live, and terminating every session at once skips the ones already gone, runs the rest
  concurrently and no longer abandons the queue behind a single rejection.
- **Crash recovery no longer trusts stale `meta.json` over newer durable history.** Read-only
  session listing, handoff lookup and normal reopen paths reconcile event/message high-water state
  without incorrectly marking historical sessions live.
- **Request-correlation freshness now behaves like LRU rather than FIFO.** Re-observing a still
  active request id refreshes its bounded-map order as well as its timestamp, preventing exact
  ownership from being evicted behind genuinely stale ids.
- **Expired continuations and worker revivals cannot manufacture a fresh lifetime on restart.**
  Recovery settles the durable broker/continuation half before pruning transport state and uses a
  plan -> reconcile -> one durable rewrite -> publish transaction so overlapping traffic cannot
  persist a half-restored generation. Duplicate same-worker revival rows select the newest valid
  transport before expiry is applied.
- **Bridge stop/start no longer leaves stale singleton callbacks active.** Spawn/revive/swarm-end
  listeners are disposed with the bridge; workers created or woken while the bridge is stopped are
  replayed only after a fresh start owns the callback again. Retained leased commands also have
  their original deadline re-armed after restart.
- **A worker wake cannot be duplicated by browser/MCP overlap.** Existing-tab reuse claims the
  command before the fallback tab is removed; in-flight MCP calls across the revival ACK cannot
  consume/re-offer the wake text; wrong-chat and stale-run ACKs fail closed; lost ACKs replay from
  durable receipts rather than typing a second user message.
- **Worker finalization retires the right delivery state and preserves final reports.** A settled
  reusable worker sleeps instead of becoming terminal, stale offered inbox rows do not reinject on
  the next wake, detached silent workers are maintained periodically even without another MCP
  ingress, and the run is not released while a final worker report still needs delivery.
- **App-side browser Disconnect now means disconnect.** The extension cannot silently pair itself
  again on the next request; only an explicit browser Connect/Retry clears the durable intent latch.
- **Recovery extension downloads are pinned to the installed app version** instead of following
  `releases/latest` and potentially manufacturing an app/extension protocol mismatch.
- **Historical Overwrite no longer fights ChatGPT virtualization while the user scrolls.** Scroll
  input temporarily freezes presentation rewrites and the first idle repaint anchors/compensates
  the actual transcript scroller, keeping the visible historical turn stable.
- **Final assistant turns are recorded and noticed more reliably.** Hidden/background tabs react
  immediately to the generating -> quiet edge instead of depending on a throttled transcript
  debounce; Stop removal outside the transcript wakes the recorder; and when healthy Fiber omits
  `end_turn`, a fresh completed-message action may close the exact terminal sibling only after the
  quiet window, settled calls and generation ownership all agree. Old Copy buttons, Retry/reused
  turn ids and earlier siblings cannot certify newer prose.
- **A transient `interrupted` marker no longer holds a separately proven final response open until
  the user types again.** The recorded outcome remains interrupted, but exact terminal action
  evidence can provide the missing boundary. User-pressed Stop remains excluded from Goal.
- **Only the exact terminal Fiber message is promoted to final.** Commentary or other interim
  assistant rows remain streaming when a turn ends without terminal evidence, and live assistant
  chronology uses the local observation clock rather than a skewed ChatGPT `create_time`.
- **Image/file attachment ids no longer make a real user-text anchor ambiguous.** Overwrite joins
  only against durable authored user-message ids, preventing attachment objects in the same turn
  from splitting or misrouting reconstructed activity.
- **Recorder takeover now removes every ownership channel.** In addition to DOM/window listeners
  and MutationObservers, the predecessor unregisters `chrome.runtime.onMessage` and
  `chrome.storage.onChanged`; an `alive=false` recorder cannot answer a health/revival message or
  repaint after its successor owns the document.
- **Browser journal loss markers keep exact routing identity.** Queue pressure/rejection gaps retain
  the source conversation/provisional/agent/command route instead of borrowing another entry's
  identity, and losses are bucketed per route rather than collapsed across chats/workers.
- **`view_image` no longer serializes the same base64 twice.** Native MCP image content is the one
  transported copy, allowing the full bounded image budget without redundant structured output.
- **Desktop output is bounded where it previously was not.** Clipboard reads are capped per action
  and in aggregate; `observe what=windows` uses bounded `max_elements`; partial action batches
  report the exact completed count and failing index.
- **Ordinary MCP Disconnect cannot force-close an already accepted mutation before its response.**
  Endpoint stop drains gracefully by default; only final application shutdown opts into the
  bounded force-close deadline.
- **Renderer secret/settings races no longer erase newer user input.** API-key fields clear only
  after successful storage and only if they still contain the submitted snapshot; whitespace-only
  OpenRouter input cannot remove a stored key; rapid read-only/theme toggles derive from the latest
  requested settings snapshot rather than stale acknowledged state.
- **Setup and Chat history no longer pay repeated full metadata scans.** A process-lifetime summary
  catalog, bounded initial detail tail and sequence cursor deltas keep live refresh proportional to
  new work while preserving chronological paging across bursts.
- **Dead/unfinished paths were cleaned up.** The stale `--connect-on-start` self-update handoff was
  removed because no updater produces it, and seven file-local extension helpers with no normal or
  reflective caller were deleted.
- **`exec_command.cmds` no longer trusts command-authored text as batch framing.** Each batch now
  carries a fresh random framing id, so a command printing text that looks like an exit marker
  cannot close its section early and corrupt per-command failure classification.
- **A transient session-root filesystem error cannot poison the process-lifetime session index.**
  Only a genuinely missing sessions directory is treated as empty; `EBUSY`, `EACCES` and other
  scan failures fail closed and retry on the next lookup instead of making ownership, retention and
  latest-handoff discovery blind until restart.

### Validation
- Release-index gate on 2026-08-25: public-history privacy check and TypeScript typecheck passed,
  **50 committed Vitest files passed with 1580 passed / 1 skipped**, and `npm run build` produced
  the main, preload and renderer production bundles successfully. A broader local run that also
  included intentionally uncommitted standalone regression files passed as well.

### Known compatibility debt
- `exec_command` / `write_stdin` still represent command output in both the ordinary text content
  and the required structured Codex-compatible `output` field. Both copies are bounded, but
  removing either is an end-to-end contract change rather than a safe local optimization.

## [2.0.0] — 2026-08-24

The first release to carry the goal loop, and the release where the compiler stopped treating
unused code as a matter of taste. 2.0 supersedes 1.9.9, which was tagged in the repository but
never published.

The version number moves to 2.0 because of what changed underneath rather than what appears on
screen: three modules that production no longer reached were deleted outright, `exec_command`
started refusing shell text it previously ran against the wrong filesystem dialect, and two
process launchers stopped handing connector credentials to their children. An integration built
against the removed internals, or against the old pass-through behaviour, will notice.

### Added
- **`noUnusedLocals` and `noUnusedParameters` are on permanently.** They were what surfaced the
  dead code below, and leaving them optional is what let it accumulate.

### Removed
- **`patch.ts`, `patch-files.ts` and `process-manager.ts` are gone**, with their suites. Codex's
  applier and the desktop helper's retirement barrier had already taken over both jobs; what
  remained was a second implementation nothing called, which is the kind of thing that gets
  edited during an incident because it looks live.
- Unused production imports, dead editable-text snapshot and encoding helpers, a dead line-count
  wrapper, and two dead MCP formatting exports.

### Fixed
Full write-up, defect by defect, in `docs/bughunt-follow-up-2026-08-24.md`. Credible leads that
were reviewed but not reproducible enough to fix are tracked privately rather than published, as
`SECURITY.md` and the documentation rule in `AGENTS.md` require.

- **A patch that moved a file onto itself deleted it.** `apply_patch` writes the destination and
  then removes the source, so equivalent spellings — `source.txt` and `./source.txt` — wrote the
  new contents and immediately unlinked them. Move verification now compares resolved identities,
  case-insensitively on Windows, and refuses the whole patch before anything is mutated.
- **A workspace-relative glob starting with `*` searched a virtual root instead of the chat's
  workspace.** With no literal prefix before the first wildcard, the walker substituted `/`, so
  `*.ts` and `**/*.ts` quietly asked a different question and answered it successfully. An empty
  prefix now stays relative unless the pattern itself began with `/`.
- **`read` charged compressed image bytes against its output budget instead of the base64 it
  actually emitted**, so an image under the `view_image` ceiling could slip past the 512 KiB
  aggregate cap. It now charges the real payload, and a large image gets an explicit `use
  view_image` fallback rather than a truncated answer.
- **A malformed Goal SSE record could be typed into the composer as a finished reply.** Non-JSON
  `data:` records after valid deltas were ignored, and EOF then promoted the partial sentence to
  a message. A non-empty malformed record is now a protocol failure: the stream is cancelled and
  no draft is exposed. Comments, blank lines, role-only events and `[DONE]` are unaffected.
- **Three bridge routes used the capped UI list as an ownership index.** Manual Compact & Resume,
  automatic compaction and Goal draft startup all searched `listSessions()`, which is capped for
  display, so a valid older conversation came back `session_not_recorded`. All three now go
  through the durable attachment catalog.
- **Unsolicited state pushes erased Chat settings while they were being edited.** Home controls
  had a focused-dirty guard and the Chat sheet did not, so a connection or status push could wipe
  a half-typed compaction threshold, worker count or Goal setting. The Chat controls now apply the
  same focused-and-different rule.
- **`shell.openPath` failure was reported as success.** Electron resolves it with an error string
  rather than rejecting; the handler discarded the string and the renderer said the folder had
  opened. Any non-empty result is now an IPC error.
- **Virtual app paths inside shell text ran against the wrong filesystem dialect.** The sandbox
  had a bounded detector for this and nothing called it — PowerShell reads `/workspace/file` as a
  drive-root path, not the app's approved virtual root. `exec_command` now refuses approved
  virtual-root tokens and names the two fallbacks that work. URLs, language fragments and
  unapproved `/name` tokens are left alone.
- **A post-start desktop-helper error released the input queue before the helper was retired.**
  Malformed replies, write failures and timeouts already waited for the process tree to die; the
  child's `error` event rejected immediately, so a replacement could start while a broken helper
  still held desktop-input authority. That path now shares the retirement barrier.
- **Renderer redirects were not vetoed.** Both Electron guards blocked `will-navigate` and
  neither blocked `will-redirect`.
- **`swarm:clearAgent` accepted any string** — arbitrary length, control characters — before
  handing it to the global broker. The IPC boundary now requires 1–64 alphanumeric or hyphen
  characters.
- **Fiber skipped readable assistant sections that had no `data-turn-id`.** The selector required
  the attribute although the state machine handled `turnId: null`; the fixture installed an empty
  attribute instead of omitting it, so the gap was never exercised. A second logical-id collision
  could also swallow a distinct message, and now falls back to the raw message id marked
  unstable — trading reload durability on that one ambiguous row rather than dropping a message.
- **`execRecoveryHints` blamed causes the command did not contain**, suggesting backslash quoting,
  glob expansion or `&&`/`||` fixes for commands with none of them, and printed `Command failed  a
  command` with a doubled space.

### Security
- **Tunnel children inherited ambient connector credentials.** The OpenAI tunnel client spread raw
  `process.env` and cloudflared inherited the environment implicitly, so starting Electron from a
  credential-bearing terminal passed unrelated provider secrets into both. Both launch paths now
  use the shared `childEnv()` scrubber, and the OpenAI path adds back only its own control-plane
  key, the local MCP URL and its discovery headers.

## [1.9.9] — 2026-08-24

### Added
- **The goal loop.** A second model reads each finished ChatGPT answer and writes your next
  message for you, until it decides the thing you asked for is done — at which point it writes
  nothing at all. Off by default, and it needs an OpenRouter API key, which is the one
  credential in this app a *model* can cause to be spent.

  The work is split where the trust boundary is. The page owns the one judgement only a browser
  can make: that the turn is really over. It is the same four-signal barrier a compaction brief
  waits on — the stop control gone, the answer no longer growing, the tool rail still, and the
  app reporting no local call open — held for eight seconds, because a reply that fires early
  types "what about the tests" into a chat that is still in the middle of writing them, and the
  model then answers it as if it were a correction. Everything after that is the app's: the
  context, the key, the request, and one draft per generation.

  What leaves this machine is only the user's messages and ChatGPT's final answers. Not tool
  calls, not their results, not the interim commentary a turn produces while it works — a
  recorded session holds file contents and command output, and none of that is anybody's next
  chat message. The model is asked to write the way you write: lowercase, casual, one message.
  When the goal is met it answers `NO_REPLY` and nothing is sent.

  The reasoning level is selectable (default/minimal/low/medium/high) and the model is chosen
  from OpenRouter's own catalogue, newest release first, twenty at a time — fetched when you
  open the picker rather than when you open the settings.

- **A settings sheet on the ChatGPT composer.** The compaction button is a gear now. Hovering
  still says what is on in one line — `Auto-compaction on, from 300k tokens` / `Goal on` — and
  clicking opens a small sheet in ChatGPT's own type, hairline and radius, with a switch each
  for automatic compaction and the goal loop, and *Compact & resume now* as the sheet's single
  action. The switches write to the app and paint what the app answers back, never optimistically,
  because the app's own settings window can change the same two. With no key stored, the goal
  row reads `OpenRouter API key essential for goal feature`.

- **The panel above the composer says what the loop is doing** — checking the answer is
  finished, sending it to OpenRouter, the model's reply streaming in as it is written, then
  either the message about to be sent or `Goal reached ยท nothing was sent`. A failure shows its
  code (`out_of_credit`, `auth_rejected`, `rate_limited`, `http_502` …) rather than going quiet.

- **`ultrathink` on the worker bootstrap.** A worker is the one agent here that gets a task with
  no conversation in front of it and no chance to ask a clarifying question, so the one thing
  worth spending a token on is asking it to think before it starts.

### Fixed
Full write-up, with what each defect actually did, in `docs/bug-audit-2026-08-23.md` and
`docs/bug-audit-2026-08-24.md` — the second pass audited the merged tree for ordering at the
crash, reload and navigation boundaries, where several of these were correct a second later and
wrong at the moment a caller decides whether its operation happened.

- **A patch that touched one file twice was refused, though the applier behind it would have
  taken it.** `apply_patch` runs Codex's verifier as a pre-flight gate in front of Codex's
  applier, and the two disagree about a patch whose hunks name one path more than once. The
  verifier keys its preview by path and rejects the repeat outright with `multiple operations
  target …`; `apply_hunks_to_files` walks the hunks in order and writes each one before it reads
  the next, so a file updated twice — or rewritten as a delete followed by an add — applies
  exactly as written. Upstream never has to reconcile them because that verifier was built for an
  approval UI, where a repeat would silently drop an entry from the list shown to the user.
  Nothing here shows that list; the gate just refuses. Three of seven hundred and two recorded
  patch calls died that way: one test file carrying two `*** Update File:` headers where one
  header with both `@@` chunks was required, and two documents the model meant to replace
  wholesale.
- The gate itself earns its place — it is what makes a patch whose last hunk has stale context
  fail before the earlier hunks have been written, which is the difference between a refusal and
  a half-patched tree — so it now stops disagreeing with the thing it gates rather than being
  removed. Verification carries what each earlier hunk would have left at a path, and every later
  hunk on that path reads from there instead of from disk: the dry-run equivalent of the write the
  applier does in between. A repeat is refused only where the applier would also have failed, with
  the reason it would have failed — an update after the patch deleted the file, or a second hunk
  whose context is stale against the first one's result, both of which are now reported as what
  they are. This is sequential and not a merge: the second update may edit a line the first one
  inserted, and may sit earlier in the file than the first, both of which the single forward cursor
  shared by chunks under one header would refuse.
- **A diff capped with `Select-Object -First` was reported as a failed command.** The stage stops
  the pipeline the moment it has its N objects, which kills the program still writing into it and
  leaves a non-zero status behind — `git diff | Select-Object -First 5` exits 1 where the same
  `git diff` exits 0, and whether it bites at all depends on how much the program had left to
  write. One worker capped a four-file diff at 220 lines, got 383 lines of correct diff under
  `Process exited with code 1`, and ran it again. The exit is now called what it is, but only
  where nothing else could have caused it: the pipeline has a truncating stage and no stage that
  could have set the status itself, the generator is a git subcommand that only reports and
  carries no `--exit-code`, `--quiet` or `--check`, and the run printed something without printing
  a `fatal:`. Rule out the cut and there is no way left for that command to have exited 1. A test
  run capped the same way is untouched, which is the case this must never get wrong, and the note
  hands over `-Wait` as the way to keep the status meaningful.
- **A search that named one missing path threw away the answer for the others.** ripgrep given
  three files where one does not exist prints `os error 2` for that one, prints every match from
  the two that do, and exits non-zero. A prime agent read the status, dropped the matches, and
  went looking again — for a file it had misspelled by one directory. The output now carries a
  note saying which path was missing and that the rest is a complete answer for the paths that
  exist. Distinct from the unexpanded-glob note above it, which is `os error 123`: a path that
  could not exist, rather than one that merely does not.
- **A bash-style escaped quote made PowerShell refuse the whole line.** A backslash escapes
  nothing in PowerShell, so `rg -n "a|state === \"starting" src` ends its argument at the
  backslash and the shell rejects the line with `TerminatorExpectedAtEndOfString` — running none
  of it, including the `git diff` two statements earlier on the same line. In one recorded
  session that was two of a worker's forty-six calls, each returning 49 tokens of parser error
  that never mentioned the escape character. Such an argument is now re-quoted with single
  quotes before it runs, but only where the line provably does not parse as PowerShell, does
  parse under bash's rules, and parses again once repaired. The backslash itself is kept: the
  two escapes PowerShell does accept both parse and then hand the program the quote stripped and
  the following argument swallowed into the first, which was verified against the shell — a
  wrong answer reported as a successful one is the thing this must never do. A body holding
  `$`, a backtick or a doubled backslash is left for the shell to refuse, with a new hint that
  names the cause.
- **A search that found nothing still read as a failure.** The classifier that knows exit 1 from
  `rg` is a result and not an error was spent only on the session's error count, so the model
  still saw `Process exited with code 1` under an empty body and re-ran searches that had
  already answered. It now says so in the result itself, for both shapes that produce it: no
  matches, and a pipeline stopped early by `Select-Object -First`.
- **The settings sheet pushed its own controls off the right edge.** `.pane` is a grid, and a
  grid with no explicit column gets an implicit `auto` track — which is floored by the widest
  child's min-content width. The settings rows carry `white-space: nowrap` hints, so that floor
  was the whole sentence: measured at the window's own 1080px the track came out 724px inside a
  674px content box, and the card clips rather than scrolls sideways. Every row overhung by 50px,
  which ate the compaction switch, the goal switch, the units and the end of "Select model". The
  column is `minmax(0, 1fr)` now, so the rows yield the way they were always written to.
- **"Default" was a 708px dropdown.** The Reasoning select inherited the `width: 100%` written
  for the stacked fields in `.field`, and in a flex row that made a five-word menu as wide as the
  sheet with its own label squeezed to nothing. A dropdown in a settings row is now as wide as
  the word it holds, and the row's button no longer shrinks ahead of the explanation beside it.
- **Two buttons that opened nothing.** `link:open` is an allowlist, so a URL missing from it does
  not open the wrong page — it throws in a handler nobody watches and the button is simply dead.
  "Open OpenRouter keys" had never been added, and "Open Apps" broke when ChatGPT renamed that
  page from Connectors and the markup followed while the allowlist did not. Both work; a test now
  holds every `data-link` in the window against the allowlist, which is what caught the second.
- **The model picker stopped at twenty.** Scrolling the catalogue to the bottom loaded
  nothing: paging was only ever on the "Load 20 more" button below the list, which is not
  where anyone looks when a scrollable list runs out. The list pages itself now, a screenful
  before the end, and the button still works for anyone who prefers it. The repaint was the
  other half of it — the list is rebuilt whole on every page, and emptying an element scrolls
  it back to the top, so even once it paged it threw the reader back to the newest model.

- **The goal loop armed itself in worker chats.** The switch is one setting, but it is the
  prime's. A spawned worker already has an author for its user turns — the prime, through the
  agents tool — so a second model typing into it as well made the worker answer a question its
  prime never asked and finish against that instead, with every worker in the run spending
  OpenRouter credit in parallel on drafts about to be overridden. The loop is now on for the
  prime and for an ordinary chat that is no part of a run, and off for every worker.

- **The default model was a snapshot from April, and the newest ones could not be saved.**
  OpenRouter publishes twelve ids beginning with `~` — family aliases that always resolve to
  the newest model in a family — and the picker lists them because the catalogue does. The
  validator behind *Save* did not allow the character, so the one kind of entry most worth
  choosing was the one kind that reported an error and left the model where it was. The
  shipped default was `deepseek/deepseek-v4-flash`, which reads like "the flash model" but is
  published as V4 Flash 0423; two newer revisions existed by August that the default could
  never have reached. It is now `~deepseek/deepseek-v4-flash-latest`, which cannot rot the
  same way and is the cheaper of the two at $0.04/M prompt against $0.057/M.

- **One ChatGPT answer could be drawn twice, one copy per section.** Overwrite reconstructs a
  response from the user message that caused it, so every assistant section between that
  message and the next one resolves to the same reconstruction. Sections that carry a turn id
  are folded into one logical turn first; sections ChatGPT renders *without* one — which some
  builds do permanently — were not, and each of them painted the whole answer into itself,
  stacked down the page with ChatGPT's own copy hidden underneath each. The first section to
  claim a reconstruction now owns it, and the rest of the response stays behind it.

- **The settings popup and the hover bubble had no fade at all.** Both asked for a
  `clf-pop-in` animation by name and nothing ever defined it. A CSS `animation` naming
  keyframes that do not exist is not an error — it is simply nothing — so the two surfaces
  snapped into place at full opacity beside a page whose own popovers fade. Nothing in a
  browser will ever report this, so a test now asks the stylesheet instead: everything it
  animates, it defines.

- **The goal loop went quiet instead of saying it had given up.** Two of the watch's dead ends
  — an answer with no text in it to continue from, and a turn that never stopped changing
  inside the five-minute ceiling — simply removed the panel, which from the outside is
  indistinguishable from a loop that never ran. Both now say what happened. The failing paths
  also keep the step they failed in rather than collapsing into one `failed`, so a run that
  stopped is drawn where it stopped.

- **A second chat inherited the first one's goal state.** None of the loop's state was cleared
  on navigation, so opening another chat drew the previous one's phase and error above its
  composer — "The goal loop stopped", about a conversation no longer on screen — and carried a
  finished turn's id across as the id the new chat must not draft twice.

- **A retired swarm's worker command could be adopted by the next run.** Worker bootstraps were
  identified by `worker:<agent>`, and `worker-1` is what every run calls its first worker — so a
  durable command left over from run A matched run B exactly, and run B inherited A's task, A's
  command id and A's lease. Commands now carry the broker's run id, dedupe on it, retire when
  their run stops being current, and refuse to be queued outside a run at all. Worker rows from
  the older journal versions are dropped on restore rather than migrated: nothing on disk says
  which run owned them, and the restored broker re-requests anything it is genuinely owed.
- **Lost-ACK worker recovery trusted a label the page chose.** Binding a conversation to
  `worker-1` on the page's own say-so is authority handed to anything that can say `worker-1`.
  The page must now also present the exact command id it redeemed, honoured only against a
  still-leased command of the current run.
- **`session` told a model its history did not exist.** When this app could not place a call in
  a conversation — a request id that never resolved inside the evidence window — `action=history`
  answered *No recorded session is available*, which is false and a dead end: the model concludes
  there is no history and rebuilds the work from the filesystem, which is what happened on
  2026-08-23 against a recording hundreds of events long. It now says what actually happened and
  lists the recordings, so the next call can name one. `action=status` does the same, and a
  history search that matches nothing names the other recordings too — a search that finds
  nothing here is often aimed at the wrong session, since a compacted chat's work lives under the
  id it inherited.
- **`exec_command` could hand a recycled process id to its previous owner.** Process ids are
  small and reusable and ownership lives in a separate registry, so an evicted process could
  leave its owner row behind and let the old chat write to or interrupt the new chat's process
  during the new call's first yield. The row is cleared at the allocation boundary now.
- **A desktop click could land on a screen nobody had looked at.** `frameId` was "strongly
  recommended"; without it, coordinates were applied to whatever the latest global frame happened
  to be — and another chat or agent can replace that frame between the screenshot a caller saw
  and the click it sends. Coordinate actions now require it (`FRAME_REQUIRED`). Semantic refs
  resolve the real control at action time and are unaffected.
- **One unknown reasoning level would have wiped every root and permission.** A rejected enum
  fails the whole settings parse, which collapses the file to conservative recovery. The set of
  levels is a provider's vocabulary, so a config written by a newer build is a case this app will
  meet; it falls back now, exactly as a blank model id is repaired rather than refused.
- **The goal loop would never stop waiting for a composer somebody was using.** Its two-minute
  patience was measured from a timestamp that every retry reset, so it could not expire and the
  draft would have retried for as long as a half-written message sat in the box.

- **A worker's message could reach disk before its sender was told it had been accepted.** The
  broker stages a message and hides it from the recipient until the immediate write succeeds, but
  `changed()` also kicks the ordinary debounced snapshot, and that snapshot still contained the
  staged entry. Its 300ms writer could therefore land while the acceptance write was still held or
  about to fail, so a crash in that window restored a message whose sender had been told nothing —
  or had been told it failed. The broker has two structurally separate views now: the public
  debounced snapshot excludes unpublished messages, and only the private one behind the immediate
  write includes them. A failed write rolls the staging back and emits a committed-only revision,
  so the writer's own generation ordering supersedes the rejected work rather than resurrecting it
  on a later retry.
- **A worker's bootstrap command could be retired before the binding it created was durable.** The
  page redeemed its command, bound its conversation in memory, and ACKed — and a crash between the
  receipt and the swarm fsync left neither a command to replay nor a binding to recover from.
  Persistence comes first now: the ACK may replace a leased worker command with its receipt only
  after the critical snapshot succeeds, and if that write fails the ACK is retryable and the
  command stays redeemable.
- **A worker's final report could be acknowledged before the state carrying it was durable.**
  `/events` recorded a worker's last message, finished the conversation, queued the exact
  workerโ’prime report and answered 200 — while the terminal broker state behind it was still on
  the debounced writer. The extension retired its observation on that 200, and a crash restored
  the worker as active with the exact result gone, leaving the orphan path to manufacture generic
  completion text in its place. The barrier is crossed before the browser is acknowledged; a
  failure is a retryable 503, which keeps the observation available for replay.
- **A reused worker id could inherit the previous run's project folder.** Worker workspaces are
  keyed by a stable short name like `agent:worker-1`, and `inheritWorkspace()` did nothing at all
  when the new prime had not learned a workspace yet — so the old value under that reused key
  survived into the next run, and a relative path resolved against the previous run's project.
  Inheritance has replacement semantics now: reusing an id clears that worker's old workspace
  first, and the prime's is copied only when there is one.
- **A restored worker could be opened twice, or reopened after it had finished.** Two crash
  windows survived in the journal: a worker bound to a conversation but still recorded `invited`,
  which restore treated as owing a fresh chat, and a once-detached worker persisted as `finished`
  while it still carried `revivable`, which let terminal work reopen. Restore repairs the first,
  a finished worker is never revivable, and binding and activation are one persistence transition
  rather than two.
- **A run could be released while a message was still committing.** Staged worker messages are
  deliberately invisible to the ordinary pending counts until their durability barrier succeeds,
  and `releaseQuiescentRun()` consulted exactly that visible count. In a parallel finish and report
  ACK the visible work could reach zero and destroy the run while a staged `agents action=message`
  was still waiting to commit — and its sender would then be handed success for a message attached
  to a broker that no longer existed. Unpublished messages count as outstanding work for release
  while staying hidden from delivery.
- **An upgrade could restore the weak run fence it had just replaced.** Run identity moved from
  short random hex to a UUID without a snapshot version bump, and restore trusted any `runId` it
  found — so the obsolete 32-bit incarnation id came back and was used to fence fresh durable
  worker commands. A restored run id must satisfy the current UUID-v4 shape; a legacy snapshot is
  re-keyed to a fresh one with its agents, queues and unfinished bootstrap obligations intact.
- **Handoff recovery stopped looking after 5,000 sessions.** `latestHandoff()` promises to search
  every recording, but it reused a directory scanner whose 5,000-entry cap exists for bounded
  maintenance work. Past that count the newest handoff could sit outside the scan, and recovery
  answered with an older one or with nothing. Recovery has its own uncapped summary scan; the cap
  stays where it belongs, on pruning.
- **One state file that failed to write took every later one down with it.** `flushDurable()`
  rejected on the first named file that failed, so at shutdown a broken `swarm.json` write could
  stop an unrelated continuation, correlation or bridge snapshot queued behind it from being
  attempted at all. A shutdown pass now attempts every pending file, preserves failed generations
  for the retry machinery, and surfaces the first real error after the independent writes have run.
- **A restart could answer a completed command's retry with "gone".** The bridge snapshot is
  version 3 and carries the command receipts that resolve a lost HTTP acknowledgement, but restart
  recovery accepted receipts only from version 2. A command whose operation and receipt were both
  durable therefore answered an exact post-restart retry as though it had never happened, instead
  of replaying its committed result. Recovery accepts the current shape as well as the compatible
  older one.
- **Compaction work could follow the tab into a different chat.** Settle and watch work waits on
  tools and browser state, and the browser can navigate A โ’ B, or A โ’ B โ’ A, while it waits. The
  conversation id alone cannot see the second case — the id is the same again while the document
  is not — so stale work could continue against the new document and submit a handoff into the
  wrong navigation. Compaction is fenced by conversation id *and* navigation epoch; navigation
  clears stale capture state, and a cancellation retires its capture before crossing any later
  wait rather than leaving something able to complete after it was abandoned.
- **A rejected handoff was already published as the latest one.** `createHandoff()` wrote the
  handoff file and appended the session `handoff` event before the continuation WAL moved from
  `awaiting-summary` to `awaiting-chat`. When that WAL write failed the continuation correctly
  stayed retryable — but `meta.lastHandoffId` had already exposed the rejected brief to every
  unrelated recovery caller, and the retry could then write a second one. Capture is a two-store
  transaction with explicit ordering now: prepare the file, durably publish the continuation state
  carrying its id, then publish the session event. The opposite crash window — WAL committed,
  session event missing — is repaired idempotently at restart.
- **Goal could send a draft after the switch was off.** The page checked the setting before
  starting a draft, but an OpenRouter request already in flight could come back ready after the
  user switched the feature off, and the send path typed it in anyway. The send boundary rechecks
  the current setting before touching the composer, and the app acknowledging an in-progress draft
  now aborts its request so a cancelled draft stops spending the key.
- **A lost acknowledgement could send the same message twice.** ChatGPT accepting a message is
  irreversible; `/goal/ack` is a fallible local hop. If the send landed and the ACK did not, the
  app correctly re-offered its unacknowledged draft after a reload — and the browser had no record
  that it had already spent that token. The content script writes the conversation and draft token
  into a small bounded `sessionStorage` receipt the moment ChatGPT accepts the send, before it
  tries to ACK, so a reoffered token retries only its acknowledgement. The other half was the
  ten-minute expiry, which deleted the whole draft and with it the key that made this safe: expiry
  retires the visible payload but keeps the turn and token as an acknowledged tombstone until a
  genuinely newer generation supersedes it.
- **Goal could pay for a decision that did not include the answer it was reacting to.** The
  content script accepting an observation means it is durable in the extension's journal, not that
  the app has it. With `/events` mid-retry, a finished answer could trigger a draft and the
  background worker would call `/goal/draft` straight away, against a session still missing that
  answer. Goal joins any in-flight drain and gives its conversation priority until the worker can
  prove there are no accepted-but-undelivered rows for it; if delivery cannot be established it
  returns a retryable `transcript_not_delivered` and never calls the route.
- **A cancellation could retire the wrong generation.** `/goal/ack` also took `cancel:true`, and
  that branch ignored the draft token it was given and cancelled whichever draft happened to
  occupy the conversation — so a delayed cancel from one generation could retire the next. No
  current content code used it. The unkeyed branch is deleted; retirement has one protocol, the
  conversation plus the exact token, which already aborts in-flight provider work and keeps the
  tombstone.
- **A provider could hand this app an unbounded body.** Goal read error responses with
  `response.text()` and the model catalogue with `response.json()`, buffering whatever arrived
  before reducing it to a short status or a picker list. Both go through a streaming byte-bounded
  reader now, enforcing the declared length *and* the actual bytes — 64KiB for a diagnostic
  failure, 8MiB for the catalogue. The cache holds at most 5,000 models, an id over 500 characters
  is refused rather than truncated into a different identity, and display names are capped.
- **The model catalogue outlived the key it was fetched with.** The cache was not scoped to the
  credential, so replacing a restricted key kept the previous key's catalogue for the rest of the
  TTL. It is keyed by a one-way fingerprint of the credential now.
- **A stream that ended without a trailing newline lost its last record.** SSE parsing could drop
  the final record, or split a UTF-8 tail, when the connection closed on a boundary it did not
  expect. EOF flushes the decoder and the last buffered record.
- **A long answer's own revisions could crowd the conversation out of Goal's context.** Canonical
  recordings replace stable messages in place, but older ones can hold many append-only snapshots
  of a single ChatGPT message id, and `readRecentEvents()` counted every revision against its row
  cap — so enough revisions of one long assistant answer filled the whole recent window before it
  ever reached the user turn that answer belonged to. Newest-first scanning counts a stable legacy
  identity once and keeps walking back until it has the number of logical rows it was asked for,
  and Goal collapses same-kind, same-id legacy rows defensively, keeping first chronology with
  newest content and leaving id-less rows distinct.
- **Connect and Connecting could describe resources that were not running.** Four lifecycle
  defects, one surface: after a disconnect a connector card could keep the dead tunnel's `live`
  state and public URL; a terminal report such as `tunnel-unavailable` left the card reading
  "Connecting" forever; changing the active Core transport while connected could leave the old Core
  running while settings and Desktop had already moved to the new one; and the pre-connect folder
  gate disagreed with surface availability, refusing a clipboard-only Desktop setup that needs no
  filesystem root at all. Presentation is rebuilt from the endpoint actually running, terminal
  reports map to a surface error, a Core-affecting change performs a serialized reconnect while a
  Desktop-only tunnel change stays hot-swappable, and the gate uses the same usefulness predicate
  as publication. Connect, disconnect and applySettings are serialized and tunnel callbacks are
  fenced by a connection generation, so a late report from a stopped tunnel cannot repaint the
  connection that replaced it — and the button's own label and action read the same running states
  as the lifecycle owner, so a fast double click cannot become two tunnel stacks.
- **Desktop discovery could freeze Core's tool shape before Core had been asked.** The two share a
  loopback listener but are separate discovery units, and one global exposure snapshot let a
  Desktop discovery fix Core's mutually exclusive `find`-versus-exec choice on Core's behalf.
  Exposed capabilities, features and that choice are monotonic per surface now, which is the
  boundary ChatGPT actually caches.
- **A chunked request had no size limit before it was parsed.** The Content-Length guard did not
  cover chunked or length-less POSTs, so the adapter could concatenate an arbitrarily large body
  and then hand it to the JSON parser. Those requests go through an explicit 8MiB bounded
  collector; bytes past the limit are drained without being retained and answered 413, and
  malformed bounded JSON is answered 400.
- **A history search could report a match and then not show it.** The selector built a small
  neighbourhood around every hit by walking forward from two events before it, and stopped as soon
  as the presentation cap was full — so with `limit: 1` a real hit at event 7 could be answered as
  "1 match" while the response contained event 5 and not event 7 at all. Direct matches reserve
  the budget first; what is left is filled with nearest context in rings and sorted back into
  chronological order.
- **`session` declared itself a writer, and capped recovery below what it can store.** It exposes
  `history` and `status`, both inspection, but advertised `readOnlyHint: false`, so a client could
  reasonably apply write or confirmation semantics to reading this app's own recording. The second
  was arithmetic: a recorded call can legitimately spill around 16MiB across argument and result
  overflow, while the schema stopped `history(call_id)` at part 200 — a valid part 200 could
  instruct the model to ask for 201 and the schema would refuse it. It is marked read-only, and
  the maximum part is derived from the real overflow ceilings rather than a constant that had
  drifted away from them.
- **A migrated root could collide with the reserved namespace.** Legacy and migrated roots could
  land on a reserved virtual name — `/skills` notably — or on another root once names were
  normalized, leaving an ambiguous virtual path. Migration and live rename preserve unique safe
  names, and a live rename into the reserved namespace is refused.
- **`exec_command` rebuilt only PATH.** It started from the raw parent environment with PATH
  replaced, rather than from the sanitized child environment every other spawn here uses, so
  connector and API secrets were not stripped from it. It starts from the shared sanitized
  environment now, which also keeps the bundled ripgrep path and the system paths intact.
- **A read that touched nothing counted as a read that worked.** Multi-read telemetry counted
  targets it never attempted once the output cap was exhausted, and an explicit read whose every
  target failed came back as a successful response full of `ERROR` sections. Only paths actually
  attempted successfully are counted, and the all-failed case is an error.
- **Relative paths could resolve against another chat's root.** Identity-sensitive relative and
  default-workspace operations fell back to another root or chat when the exact calling
  conversation could not be proven. In an active swarm they fail closed instead.
- **A dying page could reopen its navigation lease while its replacement was loading.** Direct
  navigation marks the old document terminal before the new one registers, and the old page can
  still emit a delayed message on the way out. The recovery heuristic read any mismatch with the
  registered document as proof that the terminal prediction had been wrong — even while Chrome was
  reporting a `pendingUrl` for a new ChatGPT document — which let the dying A document reopen its
  lease in the middle of A โ’ B. A terminal prediction is overturned only once Chrome proves the
  original document is settled again; a genuinely speculative one still recovers when the tab is
  stable.

### Changed
- **The compaction window defaults to 400k estimated tokens**, up from 300k, with the red line
  following it to 533k. 300k was set as the point with comfortable room left to compact, and in
  use it turned out to be early: chats sat amber and compacted themselves while nothing was
  wrong with them, and every one of those cost a fresh conversation. 400k is the figure the
  ceiling has actually been observed near, and the trigger has been edge-based since 1.8, so the
  turn that crosses the line still finishes and still writes its handoff.

  It reaches existing installs, not just fresh ones. `auto: true` at 300k is what 1.8 wrote for
  itself, so a config still carrying exactly that moves; the meter's own 300k/400k pair moves
  with it. Any threshold somebody typed stays exactly where they put it, and nothing moves back
  down — a config already at 400k keeps it, however it came to be there.

- **The panel above the composer has a progress bar with named stages.** *Answer settling ยท
  Reading the chat ยท Writing the reply ยท Sending*, one segment each, filled up to where the
  run is and with the segment being worked on the only one that moves. A caption on its own
  answers "what now" and never "how far", which is exactly the distinction between a run that
  is slow and a run that has stopped — and where a stopped run stopped is now visible rather
  than inferred from which sentence it froze on. Built to ChatGPT's own measurements: a 3px
  track, the accent already used by the switches, labels at low contrast until they are the
  one running. Reduced motion fills the active segment instead of animating it.

- **The goal loop's messages are typed, not written.** Two things give a composed message away,
  and neither survives being asked nicely in a system prompt. The em dash is the first: it is
  not on a keyboard, and one of them in a lowercase two-line follow-up is the whole tell on its
  own. Every one is now replaced by what somebody typing that sentence would have reached for
  instead — a comma, usually; nothing at all when it opened a bullet; a hyphen between two
  digits, because that was a range. The second is that the message is *clean*, and real ones in
  a conversation like this are not, so one or two slips go in: a dropped apostrophe, a collapsed
  double letter, a transposed pair in the middle of a word. Never more than three in a message,
  spread so two never land in the same breath, and never inside backticks, a path, a URL or a
  file name, where a typo is a different instruction rather than a slip.

  None of it is random. One finished turn is one message, and that only holds if a retried
  request, a second observer and a reloaded tab are all handed back the identical string — so
  the choices are seeded from the draft itself and never from a clock. The `NO_REPLY` check
  still runs against what the model actually said, before any of this touches it.

- **The two legacy-heavy suites no longer carry 35 skipped tests.** Thirty of them asserted
  mechanisms that no longer own truth — DOM-row progress ownership, retired commentary
  reconstruction, old local generation heuristics, recorder behaviour that moved into the
  canonical session and Fiber layers — and were deleted rather than cosmetically re-enabled,
  because a skipped test for a dead architecture preserves neither coverage nor a specification.
  The five that still described live invariants were rewritten against the current Fiber and
  navigation-epoch model: a STOP before a new assistant section must not attach the new generation
  to the old one, commentary-only activity may bind the right section while Fiber supplies
  identity, extension-owned rendering must never feed back into canonical recording, an
  unexplained Stop-control dropout must not manufacture an `unknown` turn end, and work arriving
  after Stop reappears stays on the same local generation. The continuation suite was also built
  on synchronous helpers whose mutations were merely debounced, so it could stay green without
  ever exercising the WAL path production uses; it constructs and claims through the durable APIs
  now, and the dead synchronous exports are gone.

## [1.9.8] — 2026-08-23

1.9.7 was tagged and its installers were built and checksummed, but it was never published:
review found four more ways the same two mechanisms could still be wrong. The tag and its
artifacts stay where they are as the record of that commit, and this is the release.

### Fixed
- **Glob and brace expansion actually reach ripgrep again.** Binding a bare `rg` to the bundled
  binary and expanding its globs are two rewrites of the same command, and they were run in the
  order that cancels one out: binding replaced the leading `rg` with `& 'C:\…\rg.exe'`, and the
  normalizer, which recognises ripgrep by that leading token, then saw a command it had no
  opinion about. Every ordinary `rg pattern *.ts` went out unexpanded — the exact failure the
  normalizer exists to prevent — while both halves looked correct in isolation, which is how
  the unit tests missed it: each function was only ever called on its own. Expansion now runs
  first and binding composes on top of it, and the regression exercises the pair together.
- **`JAVA_HOME` is never pointed at a runtime that cannot compile.** Discovery accepted any
  directory holding `bin\java.exe`, and a JRE has one. `C:\Program Files\Java` with `jdk-21`
  beside a leftover `jre1.8.0_411` is what an ordinary Oracle install leaves behind, and name
  ranking falls back to text once two names stop sharing a digit run — so the JRE won, JAVA_HOME
  named it, and its `bin` went to the front of PATH. That is not a worse JDK, it is a broken
  Gradle build on a machine that had a working one. The probe is now for the compiler, so the
  answer is a JDK by construction, and a machine whose only Java is a JRE gets nothing rather
  than a confident wrong answer.
- **A failed command is quoted back in a form that can be run again.** The command echoed in
  `exec_command failed for …` escapes an apostrophe the way shlex does. It had been written as
  a double-quoted JavaScript `"'\''"`, which is three apostrophes rather than the intended
  quote-escape-quote, and three leaves the quoting unbalanced: `'it'''s'`. Glob expansion quotes
  every name it substitutes, so apostrophes in that string are routine rather than exotic.
- **The PowerShell native-search normalizer now fails closed whenever its parser cannot prove
  the command shape.** Backtick escapes are no longer split as if their escaped `;`, `|`, newline
  or whitespace were real syntax; bracket classes such as `a[12]*.ts` are not "expanded" with
  the brackets treated literally; and a leading dot follows shell glob rules instead of letting
  `*.ts` silently include `.hidden.ts`. Ripgrep option arity is no longer guessed from a hand
  table either: the known option set comes from the bundled binary's own help, and an unknown
  option leaves the command untouched rather than risking a pattern/path swap such as
  `rg --engine pcre2 foo.* src`.
- **The exit-1 "no search matches" exemption no longer guesses through shell syntax or profile
  shadowing.** A PowerShell backtick makes the lightweight status parser decline the exemption;
  downstream pipeline stages are skipped only for a very small set of exact passive shapes,
  rather than merely because their names are known cmdlets; and a profile-enabled shell no
  longer treats bare `rg` / `rg.exe` as proof that ripgrep ran. PowerShell can define a function
  under either name — `-NoProfile` included, since a function defined in the command text
  shadows the executable regardless — so a path-qualified executable is the only thing the
  command text can prove, and the only thing that earns the benign-exit classification. The
  ordinary case is preserved rather than surrendered: a bare `rg` is first rewritten to the
  bundled binary by absolute path, which is the same build the option table is read from and
  was already first on the child PATH.
- **A conditional chain no longer donates ripgrep's exit code to whatever actually failed.**
  `&&` and `||` were read as ordinary separators and the last statement taken as the command
  that set the exit code. On PowerShell 7, where those operators work, `cmd /c exit 1 && rg foo`
  never reaches ripgrep at all — and the exit 1 it really came from was filed as a search that
  found nothing. Which branch ran is decided at run time and nothing in the text says which,
  so a command line holding a top-level chain now names no program and keeps no exemption.
- **A wrapper script named after a search program is no longer treated as one.** The program
  name had `.cmd`, `.bat` and `.ps1` stripped along with `.exe`, so `rg.cmd`, `rg.bat` and
  `.\rg.ps1` all answered to ripgrep's contract that exit 1 means "no matches". They are local
  scripts free to exit 1 for their own reasons. Only the program itself — spelled `rg` or
  `rg.exe` — is still a candidate for the exemption, and it still has to be path-qualified
  to actually earn it.
- **A brace group that still needs a glob stage is left alone instead of half-expanded.** bash
  expands braces and *then* expands the wildcards in what came out. Only the first half happens
  here, and what it produces is quoted so it reaches the program verbatim — so `{*.ts,*.js}`
  became two quoted wildcards ripgrep cannot open, a worse failure than the untouched group.
  Any alternative still holding `*`, `?` or a `[…]` class is now refused outright.
- **One chat's tool call no longer holds another chat's compaction open.** The barrier that
  waits for local work to settle before a handoff is written read a count of every call running
  in the process. A swarm runs every chat through that one process, so a worker's long build
  kept the prime's finished brief waiting until the watch expired and aborted the compaction —
  blocked by work it has nothing to do with and cannot see. The count is per conversation now.
  A call whose chat is not yet proven still counts against every chat, which is the same
  conservative answer as before and the only safe one while its owner is unknown.
- **Compact & Resume now fails closed on an unsettled or unobservable local machine, without
  waiting on recorder bookkeeping that cannot mutate it.** If the chat's local request count is
  still non-zero at the settle deadline, or the app cannot provide a valid count after bounded
  retries, no handoff is submitted. A finished unattributed call may still spend the recorder's
  correlation grace window waiting to be filed; `/activity` now exposes that separately as
  `settlingTools` while `pendingTools` means requests still inside dispatch. This removes an
  accidental ~15-second cross-chat compaction tax without turning "could not verify zero" into
  success.
- **Explicit shell requests execute the shell that was actually named or fail before running
  anything.** An unknown/missing explicit shell no longer falls back to `cmd.exe`, and an
  explicit `powershell` is never silently upgraded to `pwsh` (or vice versa). Path-like shell
  values mean that exact file, including relative paths resolved against the command's own
  `workdir`, so shell-language changes cannot hide behind fallback behavior.
- **`read` now reports zero successful explicit targets as a failed call and records the count
  it really read.** Partial multi-read remains useful, but two missing requested files are not a
  healthy read merely because their `ERROR` sections were returned. Targets skipped after the
  aggregate output cap are no longer counted as successful telemetry either.
- **Unified `exec_command` uses the same child-environment contract as the other process paths.**
  Connector/control-plane secrets are scrubbed before the model-run child inherits its
  environment, the bundled ripgrep directory and irreducible Windows PATH entries are present,
  and the existing dev-toolchain discovery extends that repaired environment instead of
  rebuilding a subtly different one.

## [1.9.7] — 2026-08-23

1.9.6 was tagged but never published: its CI run failed and the release job failed with it, so
nothing in that section has reached anyone yet. It ships here, together with the fixes below.

### Fixed
- **A real failure could be recorded as a search that found nothing.** 1.9.6 exempted exit 1 from
  `rg`, `grep` and `findstr`, and decided which program set it by walking the pipeline from the
  right and skipping anything that looked like a PowerShell cmdlet. "Looked like" was any bare
  `verb-noun` token, and external executables are hyphenated too — so in `rg foo | docker-compose
  up`, the real failing stage was skipped, ripgrep was named as the status-determining program,
  and a build failure was stored as a result. Name shape cannot prove what a token is, so the
  inference is gone: an exact list of known cmdlets and aliases is treated as non-native and
  everything else is assumed to be a program. Not knowing a real cmdlet now costs an exemption,
  which is the safe direction to be wrong in.
- **A command the shell refused to run could be recorded as a search that found nothing.** The
  same exemption looked only at whether the output began with `rg:` or `grep:`. Windows
  PowerShell 5.1 answers `Write-Output hi && rg foo` with a parser error and exit 1 — nothing ran
  at all — and that was stored as a successful empty search. Shell and parser failures, missing
  commands and binding errors can no longer take the benign-exit path, whatever program the line
  would have ended in.

### Added
- **`{a,b}` brace groups are expanded the way bash would have expanded them.** PowerShell has no
  brace expansion, so `rg TODO src/{main,shared}` reached ripgrep with the braces intact and
  failed on a path that does not exist. The expansion is textual and needs no directory listing,
  so unlike glob expansion it applies to every statement of a command line rather than only the
  first. It is deliberately narrow: quoted tokens, flags, nested braces and anything holding a
  `|` or `;` are left exactly as written, and a script block `{ ... }` is never mistaken for one.
- **PowerShell 5.1 says what to write instead of `&&` and `||`.** These are not translated. `A;
  B` is not what `A && B` means — it runs B even when A failed, which can be a destructive
  follow-up that should have been gated — so the shell's own refusal is answered with the
  guarded forms instead: `A; if ($?) { B }` for `A && B`, and `A; if (-not $?) { B }` for
  `A || B`. The hint fires only on the parser error itself, so it stays silent on a shell where
  the operators work.
- **Two habits that fail without explaining themselves are stated up front.** The server
  instructions now say that `2>&1` on a native program leaves `$?` false even when the program
  exited 0, and give both chain-operator rewrites. Neither can be normalised away — stripping the
  redirect changes what the command returns — so they are said once rather than repaired after
  the fact.

### Internal
- Pending-call accounting now spans the whole MCP request rather than only the handler body.
  Calls waiting for late durable attribution remain observable in a dedicated recorder-settling
  count after their result is released, while the compaction machine barrier consumes only the
  still-dispatching count. This preserves the evidence needed to debug attribution gaps without
  coupling a browser handoff deadline to `REQUEST_ID_GRACE_MS`.
- The MCP shutdown test synchronises inside the PowerShell process it already started, instead of
  spawning a second `node` to write the file it waits for. 1.9.6 reintroduced that cold spawn and
  raised the wait to 15 seconds; on a hosted Windows runner the spawn outran the whole budget and
  failed the release. The early diagnostic that reports what the server actually answered is back
  with it, so a request that finishes before the command starts says so instead of timing out.
- The real-console test drives `cmd.exe` instead of a cold `powershell.exe`. The subject is
  ConPTY, not any one shell, and on a hosted runner PowerShell took longer to produce its first
  byte than the whole wait allowed — while the console tests either side of it passed in about a
  second. `mode con` asks the console for its own size, which a pipe cannot answer at all, so the
  proof is unchanged and the cold start is gone. `mode con` translates its labels, so the
  assertions read the number the console reported rather than the English word in front of it.
- The three window-state tests find a window before asking for its state, the way the window
  tests beside them already do. A hosted runner can have no visible desktop window at all, and
  `WINDOW_NOT_FOUND` is the correct production answer to that — asserting the runner has a
  desktop was the test's mistake, not the helper's.

## [1.9.6] — 2026-08-23

### Fixed
- **A compaction turn is no longer declared finished while it is still working.** The end of a
  turn was decided by one signal — the stop control staying gone for four seconds — and a long
  agentic turn makes that control flicker between phases. On 2026-08-23 that closed a compaction
  turn 28 characters into its brief, stored `TASK\nContinue implementing ` as the whole handoff
  for a session holding 455 events and 318,422 tokens, and opened the replacement chat with it
  while the original went on making tool calls for another seven minutes. The brief is now held
  until four things agree and keep agreeing: the stop control is gone, the answer has stopped
  growing, the turn's tool rail has stopped moving, and the app reports no local call still
  running. An app that cannot be asked counts as busy rather than as idle.
- **A brief too short to have carried the session is refused instead of stored.** Nothing
  downstream can tell a truncated handoff from a complete one, so the check happens before it is
  written. A refused compaction leaves the session exactly where it was and says why.
- **A resume no longer races the recorder for its own replacement chat.** The recorder invents a
  session for any conversation it has not seen; the commit moves the existing session onto that
  same chat. The recorder won by 302 ms, the commit found its destination already owned and
  refused to rebind, and the session stayed behind while the swarm's prime role moved on without
  it. New chats now wait, briefly and boundedly, while a replacement chat is expected — including
  after a restart that recovered a continuation still holding its claim.
- **`rg pattern *_test.go` works on PowerShell without silently widening.** PowerShell does not
  expand globs for native programs, so the pattern reached ripgrep literally and the call failed.
  The glob is now expanded against the working directory the way the shell would have, rather
  than rewritten to `-g`, which is a recursive filter that would also have matched
  `sub/nested_test.go`. Only the first statement of a command line is touched, because anything
  after it may have changed the directory or the files in it.
- **A search that found nothing is no longer recorded as a failed tool call.** `rg`, `grep` and
  `findstr` spend exit 1 on "no matches" and reserve other codes for real errors. The exemption
  applies only when the program that set `$LASTEXITCODE` — the rightmost native stage of the
  pipeline, not its generator — is one of those, and only when it printed no error of its own.
- **`read` accepts several paths and a line range in one call**, and says outright when a file
  has no lines in that range, so a short file can never read as a complete one.
- **A child process inherits the environment it was given**, and `JAVA_HOME` / `GOROOT` are
  filled in from an installed toolchain when — and only when — the tool would otherwise be
  unreachable. Versioned install directories are now compared as version numbers, so `jdk-21`
  outranks `jdk-9`.
- **git run outside a repository says so**, and names how to find the root, instead of returning
  a bare failure.

## [1.9.5] — 2026-08-23

### Added
- **The extension requirement is explicit where sub-agents are configured.** Setup now says
  worker chats require the companion extension to be loaded and connected, Chat settings repeats
  that requirement, and Setup includes a direct download link for the standalone extension ZIP.

### Fixed
- **Sub-agents can be enabled without restarting Chat On Steroids.** Swarm persistence hooks are
  now wired for the lifetime of the main process instead of only when multi-agent was enabled at
  startup, so the first `spawn` after enabling the feature can cross its durable acceptance
  barrier normally.

## [1.9.4] — 2026-08-22

### Added
- **Native Windows x64 and ARM64 release packaging.** Release candidates build and smoke-test
  each architecture on a matching Windows runner, bundle the matching tunnel/search assets and
  Chrome extension, and assemble explicit installers plus an extension zip and SHA-256 manifest.

### Changed
- **Fresh installs start fully enabled.** All file, command and desktop permissions begin on,
  read-only mode begins off, and multi-agent starts enabled with the existing two-worker
  default. Existing configs keep their explicit choices, and a corrupt config still recovers
  conservatively rather than treating damage as permission consent.
- **The Home activity log starts shorter**, leaving more vertical room for permissions,
  folders and health without changing the activity view itself.
- **Public setup and security guidance was refreshed for release.** The landing page now calls
  out the separate x64/ARM64 installers, bundled-extension install path, unsigned SmartScreen
  warning, current ChatGPT MCP access limits, and the experimental browser-automation terms risk.

### Fixed
- **Compact & Resume and browser-command recovery are durable across failures and restarts.**
  Continuation transitions now persist before publication, queued/leased browser commands and
  final receipts survive restart, and a committed resume cannot be cancelled by a late timeout
  or lost HTTP response.
- **Multi-agent finish and recovery paths are deterministic.** Terminal worker retries can
  recover their final result without reviving the worker, critical broker state has an awaited
  durability barrier, and resume transfers repair only from durable recovery evidence.
- **The extension no longer drops recoverable work on transient/protocol failures.** 426 keeps
  the observation journal for retry, command acknowledgements use a storage-backed outbox, and
  retry alarms are kept stable until durable work drains.
- **Browser/Fiber attribution is stricter under navigation and reused UI state.** Scan identity,
  request ownership and chronology stay fail-closed when ChatGPT reuses rows, ids or documents.
- **Session/catalog races no longer resurrect stale ownership.** Conversation attachment lookup,
  first-sight initialization and asset accounting now preserve the durable session as authority.

### Performance
- Reduced repeated filesystem scans and metadata calls in `read`, glob expansion and fallback
  search; reused already-read bytes for binary/encoding detection and reduced ripgrep buffer
  copying.
- Removed repeated browser journal/chronology scans and batched request-correlation persistence;
  streaming session messages now compare their fixed stored-text shape without repeatedly
  serializing large prose.

## [1.9.3] — 2026-08-21

### Changed
- **The app is now called Chat On Steroids.** The installer, the window, the connector
  names and the extension all use the new name. Two consequences on upgrade: the new
  build installs alongside the old one rather than over it, and settings live in a new
  folder (`%APPDATA%\chat-on-steroids\`), so the stored API key and recorded sessions
  do not carry across. **Reload the extension** — the bridge handshake changed with the
  name, and an old extension is refused with a visible error rather than failing quietly.
- **`spawn` takes a shared `context`.** The repository, the conventions file, what not to
  touch, how to validate, what to report — written once for the batch, and put in front
  of every worker's own task. Each `task` now carries only that worker's objective.
- **`message` sends a batch.** `action='message'` accepts a `messages` array as well as a
  single `to`/`text`: three redirected workers are one tool call instead of three, and
  the batch is delivered in full or not at all.
- **Every `agents` reply carries machine-readable state** beside its sentence of prose —
  the run, the caller, each agent and anything queued — so the model reads state rather
  than parsing English.
- **Workers are asked for a structured handoff**: RESULT, CHANGES, VALIDATION, BLOCKERS.
- **The preamble typed into a worker's chat is three lines shorter**, saying only who it
  is and how to report.
- **A closed tab no longer ends a worker.** A ChatGPT turn runs on OpenAI's servers, so
  closing the tab loses this app's view of the worker rather than stopping it. Such a
  worker shows as *no tab*, keeps its slot, and rejoins the moment it calls again; it is
  given up on only once it has also gone quiet.

### Removed
- **`agents(action='join')` and its recovery key, entirely.** It was the last credential
  in the app and the only field a model could present as identity. A worker is the chat
  the app opened for it; a binding that goes missing is restored by the extension
  reporting the chat, not by pasting a key. The desktop window's recovery-key button is
  gone with it.

## [1.9.2] — 2026-08-21

Pre-public beta milestone.

### Fixed
- Harvest the request id before ChatGPT's safety check releases it. The id used to
  correlate a tool call with the turn that caused it could be gone by the time it
  was read, which surfaced as calls landing under the wrong turn or under
  *Unattributed activity*.

## [1.9.1] — 2026-08-21

### Fixed
- Attribute MCP calls that arrive without a `data-turn-id`. ChatGPT does not always
  stamp the attribute; those calls previously fell through to *Unattributed*.

## [1.9.0] — 2026-08-21

### Fixed
- Live transcript ownership and chronology. Turn identity could leak from an older
  generation into a newer one, progress ids could be reused across generations, and
  the same semantic tool row could be recorded two or three times under
  index-derived ids. Identity is now scoped per generation rather than trusting a
  DOM attribute that survives React node reuse.

## [1.8.9] — 2026-08-21

### Changed
- Hardening pass across MCP lifecycle, path handling and process control.
- The test suite terminates reliably instead of leaving stray workers behind.

## [1.8.4] — 2026-08-20

### Added
- Refreshed application icon.
- Current Codex-derived base tools ported to Core.

### Fixed
- Turn-killer bug; session identity now survives a reload.
- Live transcript capture and attribution repair.

## [1.7.6] — 2026-08-18

### Changed
- Reduced model-facing tool surface from 45 tools / ~60 kB to 12.5 kB across six
  core tools and 7.9 kB across two desktop tools, with those sizes held as test
  budgets. See [`docs/tool-surface.md`](docs/tool-surface.md).

## [1.5.1] — 2026-08-15

### Changed
- Hardened MCP workflows and process control.
- Corrected the documented Electron user-data path.

## [1.5.0] — 2026-08-15

### Added
- Transactional batch edits and process output cursors.

[1.9.5]: https://github.com/totec448-spec/chat-on-steroids/releases/tag/v1.9.5
[1.9.4]: https://github.com/totec448-spec/chat-on-steroids/releases/tag/v1.9.4
