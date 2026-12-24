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
  provider, telemetry, browser, or update egress from the GUI adapter.

## OS-enforced confinement (phase 4, first slice)

`comgu-confinement` defines a validated `ConfinementPolicy` (filesystem read
roots, write roots, network denial, process and memory limits) and a
`PreparedConfinement` apply step. `comgu-terminal` and `comgu-exec` expose it
only as an opt-in seam: without a policy, existing PTY + Job Object/process
group lifecycle behavior is unchanged and is still **not** confinement.

### Fail-closed rules

- A policy is validated at construction (absolute roots, no `.`/`..`/NUL,
  bounded count/length, bounded process and memory limits, at least one root).
  An invalid policy is refused before any process work.
- When a policy is set, preparation must succeed before the child is spawned.
  Any preparation or child-apply failure refuses the spawn
  (`TerminalError::ConfinementUnavailable` or `SpawnFailed`); there is no
  fallback to an unconfined child.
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
  them). Write roots imply read access on that root. Device `ioctl` is not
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
  per-instance capability SID in the restricting list. The capability SID is
  added to the token default DACL so child-created kernel objects remain
  writable.
- Each write root receives an inheritable ACE for the capability SID while the
  confinement is alive; `SetNamedSecurityInfoW` propagates it to existing
  children and the ACE is revoked when the confinement is dropped. The child is
  created with `CreateProcessAsUserW` using the restricted token.
- The Job Object enforces `ActiveProcessLimit`, `JobMemoryLimit`,
  `ProcessMemoryLimit`, UI restrictions (handles, clipboard, system
  parameters, display settings, global atoms, desktop, exit windows) and
  kill-on-close. Breakaway is not enabled.

Best-effort / not enforced on Windows in this slice (documented, not silently
assumed):

- Read roots: reads follow the caller's own token, so a child can read any file
  the caller can read.
- Network denial: neither a restricted token nor a Job Object blocks network
  access. A caller that requires network denial must not rely on the Windows
  backend.

### NOT_RUN

- Linux Landlock/seccomp runtime enforcement and macOS fail-closed behavior are
  verified by the hosted probe/CI, not on the local Windows device.
- Windows 10/ARM64, live Core/profile startup under a real `ProfileLease`,
  MCP tool exposure of confinement, and real installed-app checks are NOT_RUN.
- Windows read-root and network confinement are not implemented; they are not
  claimed as enforced.
