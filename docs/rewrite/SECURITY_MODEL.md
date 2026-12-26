# Security invariants

- Keep ComGu's auth and constrained IPC authoritative; no raw CUA or per-provider
  control API is forwarded. Discovery is not authorization.
- Canonical workspace roots, operation-time authorization and revocation must
  apply to every file and system-call path. A PTY, cwd, or Job Object alone is
  not workspace confinement. Never fall back to an unrestricted shell.
- An exact-window GUI grant is checked again before actions; no action is
  automatically replayed if its result is unknown. CUA is not a reason to relax
  target, identity, consent or platform checks.
- Credentials belong to the approved profile and OS account. No credentials,
  internal addresses, screenshots or real profiles in tests, logs or public history.
- Pin binaries and verify their provenance and notices before use. No automatic
  provider, telemetry or browser egress from the GUI adapter; update egress is
  limited to GitHub Releases on an explicit check or install action. The
  installed owner may explicitly enable one release-metadata check per startup;
  the default is off. This permission never downloads or installs an update.
  Client-only windows, inactive owners and revoked opt-ins never schedule it.

## v5 profile settings source

`<profile>/settings.json` is the only v5 settings source for approved roots,
connection enablement, channel configuration and read-only mode; it never
imports v4 settings. `settings.json` may store channel configuration and
credentials for `openai_tunnel`, `tailscale` and `zrok2`; stored secrets (API
key, tunnel ID, zrok account token, proof path/response, issuer host, binary
path) are redacted from `Settings` Debug output and never appear in `core.log`
or `settings.summary`.

- **Bounded and strict:** at most 256 KiB; parsed as strict JSON (duplicate
  keys and trailing bytes refused); unknown, missing or mistyped fields
  refuse startup (`RuntimeError::Settings`). A missing file is an
  unconfigured profile; a present file must be a regular non-symlink file
  owned by the effective user (Unix) or a non-reparse regular file (Windows).
  On Unix the profile directory is owner-only (`0700`), and a settings file
  that stores any channel configuration must be owner-only
  (`mode & 0o077 == 0`, e.g. `0600`/`0400`); a group- or world-accessible file
  is refused at startup with the fixed reason `the settings file stores
  channel configuration and is accessible to other users`
  (`SettingsError::InsecurePermissions`). Boolean-only files keep the existing
  rules. Any Core writer must create `settings.json` `0600` (the Linux
  fresh-profile bootstrap writes a default `0600` file).
- **Approved roots:** at most 32 entries with validated lowercase aliases and
  absolute existing directory paths (at most 4096 bytes, no control
  characters). Relative, UNC/`//`, filesystem-root, missing, non-directory,
  duplicate-alias, duplicate-path and overlapping (parent/child) roots are
  refused. Paths are canonicalized before use; the File engine still applies
  operation-time authorization and rechecks.
- **Connection enablement and channel configuration:** each connection
  entry is either a bare enablement boolean or an object with an explicit
  `enabled` flag plus channel fields: `openai_tunnel` (`tunnel_id`,
  `api_key`, `binary_path`, optional `surface` `core`|`gemini`), `tailscale`
  (`issuer`, `selected_root`, `local_port`, optional `endpoint`) and `zrok2`
  (`api_base_url`, `account_token`, `reserved_name`, optional `surface`,
  `proof_base_url`, `proof_path`, `proof_response`). `binary_path` must be an
  absolute path to a regular file (on Unix owned by the effective user;
  `\\`/`//` UNC paths and control characters are refused). A Tailscale
  `endpoint` is trusted user configuration: any absolute Unix socket path, or
  numeric loopback `http://127.0.0.1:<port>` / `http://[::1]:<port>`.
  Disabled components stay `NotConfigured`. `gemini_gateway` restores saved
  profile pairing state without re-pairing. Enabled `tailscale`, `zrok2` and
  `openai_tunnel` start from stored channel config; an enabled channel with
  missing or invalid config stays fail-closed and reports `Refused` with a
  fixed, secret-free reason (e.g. `openai tunnel id invalid`, `openai api key
  invalid`, `openai tunnel client binary invalid`, `openai tunnel client
  binary unavailable`, `openai tunnel client binary is not a regular file`,
  `openai tunnel client binary owner refused`, `tailscale route issuer is not
  configured`, `tailscale localapi endpoint refused`, `zrok account token is
  not configured`, `zrok api endpoint refused`, `zrok proof invalid`) and
  nothing starts.
- **Read-only:** `read_only: true` clears mutating effective capabilities
  (`create`, `edit`, `move_file`, `delete_file`, `command`, `control`,
  `clipboard_write`) while keeping read, browse, search, metadata, screen
  observation and `clipboard_read`; mutating tools are reported disabled and
  refused.
- **Summary:** `settings.summary` reports the loaded profile, lease, approved
  roots (alias and canonical path), limits, `read_only` and the four
  connection flags within the 16 KiB bounded reply; no secrets.

## OS-enforced confinement (default-on)

`comgu-confinement` defines a validated `ConfinementPolicy` (filesystem read
roots, write roots, network denial, process and memory limits) and a
`PreparedConfinement` apply step. `ExecConfig::default()` uses
`ConfinementMode::Default`: the OS policy must be enforceable. Unsupported
kernels/platforms and other preparation or apply failures refuse execution;
there is no unconfined retry. An unavailable confinement event records
`action=refused`. `with_confinement` selects an explicit policy;
`without_confinement()` is a separate explicit library opt-out, not a fallback
or the shipped default.

### Fail-closed rules

- A policy is validated at construction (absolute roots, no `.`/`..`/NUL,
  bounded count/length, bounded process and memory limits, at least one root).
  An invalid policy is refused before any process work.
- In explicit `Policy` mode, preparation must succeed before the child is
  spawned. Any preparation or child-apply failure refuses the spawn
  (`TerminalError::ConfinementUnavailable` or `SpawnFailed`); there is no
  fallback to an unconfined child.
- `Default` mode also fails closed on unsupported kernels/platforms, policy,
  root, token, Job Object, ACL or apply failures. It never retries the command
  under a weaker policy, including later commands in a batch.
- Linux refuses with `UnsupportedKernel` when the kernel lacks Landlock or
  seccomp (including the required seccomp actions), or on unsupported
  architectures.
- macOS and other platforms refuse with `UnsupportedPlatform`. Seatbelt
  (`sandbox_init` / `sandbox-exec`) is the available macOS mechanism, but no
  profile is implemented in this slice.
- Windows preparation fails closed when the restricted token, Job Object or
  write-root ACL grant cannot be created; a failed grant rolls back earlier
  grants and no child is spawned.

### Linux (Landlock + seccomp + rlimits)

Enforced by the kernel:

- Landlock read roots (read + execute) and write roots (all handled filesystem
  rights, including truncate and cross-directory refer where the ABI supports
  them). Write roots imply read access on that root. The default exec policy
  uses the approved roots as write roots plus `/dev/null` as a writable device
  root; read roots are the system directories (`/usr`, `/lib`, `/lib64`,
  `/bin`, `/sbin` that exist), specific system files/directories
  (`/etc/ld.so.cache`, `/etc/ld.so.conf`, `/etc/nsswitch.conf`,
  `/etc/passwd`, `/etc/group`, `/etc/hosts`, `/etc/resolv.conf`,
  `/etc/ssl/certs`, `/etc/ca-certificates`), `/dev/urandom`, `/dev/zero`, and
  the program's directory only when the canonical program path is inside an
  approved root or one of those system read roots. The confined process also
  gets read access to its own `/proc/self` directory, added in the child
  before enforcement so it resolves to the child's PID. Device `ioctl` is not
  restricted (`LANDLOCK_ACCESS_FS_IOCTL_DEV` is not handled).
- seccomp-BPF denies network socket families (`AF_INET`, `AF_INET6`,
  `AF_PACKET`, `AF_NETLINK`, `AF_VSOCK`, `AF_BLUETOOTH`, `AF_XDP`, `AF_RDS`,
  `AF_TIPC`, `AF_LLC`, `AF_CAN`, `AF_IEEE802154`, `AF_CAIF`, `AF_NFC`,
  `AF_QIPCRTR`, `AF_KCM`) and dangerous syscalls (`io_uring_setup`, `ptrace`,
  `process_vm_readv/writev`, `bpf`, `perf_event_open`, `userfaultfd`, keyring,
  mount, namespace, module, reboot, clock/hostname, `pidfd_getfd`, ...).
- `RLIMIT_AS` enforces the memory limit. `RLIMIT_NPROC` enforces the process
  limit per real user ID; it is not enforced for root or `CAP_SYS_RESOURCE`
  (the enforcement report reflects that).
- `PR_SET_NO_NEW_PRIVS` prevents privilege gain through setuid/setgid.

### Windows (write-restricted token + Job Object)

Enforced by the OS:

- `CreateRestrictedToken` with `DISABLE_MAX_PRIVILEGE | WRITE_RESTRICTED` and a
  per-instance capability SID, Everyone and the logon SID in the restricting
  list. The capability and logon SIDs are added to the token default DACL so
  child-created kernel objects remain writable.
- Each write root receives an inheritable ACE for the capability SID while the
  confinement is alive; `SetNamedSecurityInfoW` propagates it to existing
  children and the ACE is revoked when the confinement is dropped. The child is
  created with `CreateProcessAsUserW` using the restricted token.
- The Job Object enforces `ActiveProcessLimit`, `JobMemoryLimit`,
  `ProcessMemoryLimit`, UI restrictions (handles, clipboard, system
  parameters, display settings, global atoms, desktop, exit windows) and
  kill-on-close. Breakaway is not enabled.
- **Token tradeoff:** `Everyone` (`S-1-1-0`) and the logon SID are in the
  restricting list so child-created kernel objects and per-session objects
  remain accessible (for example CLR shared objects and PowerShell/.NET
  startup); the user SID is not added, which would defeat write-root
  confinement. As a consequence, any object whose DACL grants `Everyone`
  write (for example a legacy application directory with
  `Everyone: Full Control`) is writable by the confined child even outside
  the approved write roots, and the logon SID in the restricting list and
  token default DACL lets same-logon-session processes share access to
  child-created objects. This is accepted because Windows read-root and
  network confinement are not enforced in this slice; the approved write
  roots are the enforced boundary, and removing `Everyone` from the
  restricting list breaks PowerShell/.NET startup (`0xC0000142` /
  `0x80070005`).

Best-effort / not enforced on Windows in this slice (documented, not silently
assumed):

- Read roots: reads follow the caller's own token, so a child can read any file
  the caller can read.
- Network denial: neither a restricted token nor a Job Object blocks network
  access. A caller that requires network denial must not rely on the Windows
  backend.

### Desktop tools (CUA)

The shipped Core wires the CUA desktop backend. `observe` and `computer` are
live only when the sibling `comgu-cua-driver[.exe]` sidecar is present next to
the app as a regular non-symlink file (executable on Unix); when it is absent
the default `UnavailableDesktopBackend` stays in place and calls return
`TOOL_UNAVAILABLE` (fail-closed). Per-action capability checks apply and
desktop calls are serialized; read-only mode keeps screen observation and
`clipboard_read`.

### Auto-update

The in-app updater checks GitHub Releases for `comgu5-x.y.z` tags only,
downloads the platform installer over HTTPS, verifies its SHA-256 against
`SHA256SUMS.txt`, and installs only on an explicit Install action
(`msiexec /i ... /qn /norestart` on Windows, `pkexec dpkg -i` on Linux). It
never detects or removes v4; artifacts remain unsigned.

### NOT_RUN

- Linux Landlock/seccomp runtime enforcement and unsupported-platform
  refusal require the same-revision hosted-platform probe; Cloud hosts that
  cannot enforce the mechanism are not proof of installed-app enforcement.
- Windows 10/ARM64, live Core/profile startup under a real `ProfileLease`,
  MCP tool exposure of confinement, and real installed-app checks are NOT_RUN.
- Windows read-root and network confinement are not implemented; they are not
  claimed as enforced.

## Resource bounds

Storage and memory ceilings (job store capacity, activity page, lifecycle log
rotation, exec/terminal output rings, MCP request bodies, image decode limits,
SQLite projections, gateway token state, route token file and CUA driver
stores) are listed with their enforcement points and tests in
[RESOURCE_BOUNDS.md](RESOURCE_BOUNDS.md). Over-limit input is refused or
truncated with an explicit marker; no bound silently drops data.
