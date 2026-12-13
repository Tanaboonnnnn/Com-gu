# Security policy

## Reporting a vulnerability

**Please do not open a public issue or pull request for a security problem.** Use GitHub's private vulnerability reporting for this repository: **Security → Report a vulnerability**.

Include the smallest useful reproduction, the app version, operating-system version/architecture, and, for older versions, whether a companion extension was connected. Redact personal file contents, usernames/paths, conversation text and account/workspace identifiers. Never post live API keys, connector URLs, tunnel tokens or other credentials. Rotate anything accidentally exposed.

This is a solo-maintained beta. There is no bug bounty or guaranteed response window.

Security fixes target the **latest published release**. If you can reproduce an issue safely on
the latest version, include that result in the private report.

## Security model

ComGu is a permission boundary between ChatGPT and the logged-in OS user running the app:

- Filesystem tools validate paths against folders you explicitly approve.
- Read-only mode disables effective file writes, commands, desktop control and clipboard writes.
- File tools use approved roots enabled on Home and canonical path checks. A Run snapshots the enabled roots as its authority ceiling; a worker can inherit that ceiling or a narrower scope. Learned cwd is convenience, never authority.
- During an active Run on supported Windows hosts, `exec_command` and `write_stdin` are OS-confined with MXC ProcessContainer for the full descendant process tree. If confinement or required host preparation cannot be proven, Run-scoped commands fail closed with no unrestricted fallback.
- Commands outside an active Run use the permissions of the logged-in OS user. Their starting directory does not confine the command to an approved root.
- Screen, mouse/keyboard and clipboard permissions are desktop/session-wide capabilities, not folder permissions. They are exposed only when the active Windows/Linux desktop adapter proves the corresponding capability; Wayland coordinate input requires authoritative frame evidence.
- MCP servers bind to loopback and use secret tokenized paths. Public reachability comes only from the tunnel you configure.
- The extension-free build does not open a browser-pairing listener or contact OpenRouter. It does not uninstall an old unpacked extension; disable or remove that extension in the browser.
- Stored credentials use Electron `safeStorage` (DPAPI on Windows, Keychain on macOS, a secure desktop secret store on Linux). Linux `basic_text` is refused; normal Activity logs are redacted, capped and memory-only.
- New desktop sessions are not recorded. Upgrading retains existing local history and encrypted credentials; neither old settings nor a stored key re-enable these features.
- Durable Runs persist only bounded control/checkpoint metadata. They do not copy transcripts, tool outputs, screenshots or file contents into a second history store.
- A transport timeout or process restart never authorizes replay of an arbitrary mutation. Read-only work can be retried; receipt-backed work follows its receipt contract; an uncertain mutation remains `needs-reconciliation` until its outcome is proven.
- Durable Run recovery preserves the existing caller identity and `WorkspaceScope` checks. Recovery is continuation authority, not additional filesystem, terminal or Desktop authority.

## Expected limitations

These are properties of the current design, not vulnerability reports by themselves:

- **Release binaries are not publisher-signed; macOS builds are also unnotarized.** Apple-silicon Mach-O files may still carry ad-hoc signatures, which do not identify a publisher or establish Gatekeeper trust. Windows SmartScreen, macOS Gatekeeper or browsers can warn. Verify release SHA-256 checksums before running them.
- **The Linux AppImage has a sandbox-availability fallback.** Its electron-builder static launcher can add `--no-sandbox` when the host disables unprivileged user namespaces. On Debian/Ubuntu, prefer the DEB on such restrictive systems if you do not want the portable AppImage to take that fallback.
- **Fresh installs start Core permissions enabled and read-only mode off.** Desktop capabilities are exposed only when the host adapter proves them available and the corresponding permission is enabled. Review permissions before connecting ChatGPT. Existing installs keep their explicit stored choices.
- **Application path checks are not a kernel/VM sandbox.** They substantially constrain the app's filesystem tools, but same-user filesystem races can still exist. Do not treat approved roots as isolation from a hostile local process.
- **Command and Desktop capabilities remain powerful.** Run-scoped commands use only confinement proven for that host; ordinary non-Run commands and Desktop control still act with the logged-in user's normal OS authority.
- **Run command confinement is currently proven only for supported Windows hosts.** macOS/Linux Run-scoped commands fail closed until a trustworthy process-filesystem confinement backend is implemented and tested.
- **Windows host preparation is explicit.** On AppContainer+DACL fallback hosts, ComGu may require the user to approve the bundled MXC host-preparation helper through UAC. Build, test, startup and normal command spawning do not elevate or perform this preparation implicitly.
- **Legacy history is not encrypted by safeStorage.** On upgraded profiles anyone with access to your OS account may be able to read earlier conversation and tool activity files. Protect them as sensitive data.

## Scope

In scope: this repository’s desktop app, CLI and MCP surfaces. For a report on a published version that shipped the old browser bridge and companion extension, include those components and their versions.

Out of scope: ChatGPT/OpenAI infrastructure, Electron/Chromium upstream, `tunnel-client`, `cloudflared`, and other third-party dependencies. Report upstream vulnerabilities to the relevant project as well.
