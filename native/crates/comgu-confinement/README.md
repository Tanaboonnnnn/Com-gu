# comgu-confinement — OS-enforced confinement policy and apply step

`comgu-confinement` is the first slice of the phase 4 confinement layer. It
defines a validated `ConfinementPolicy` (filesystem read/write roots, network
denial, process and memory limits) and a `PreparedConfinement` apply step for a
child process. Every backend fails closed when it cannot enforce the policy.

## Policy

- `ConfinementPolicy::new()` starts with no roots and default limits
  (`max_processes = 64`, `max_memory_bytes = 2 GiB`).
- `read_root(path)` / `write_root(path)` validate absolute paths (no `.`/`..`,
  no NUL, bounded length/count) and deduplicate. A write root implies read
  access on that root.
- `with_limits(ResourceLimits { max_processes, max_memory_bytes })` bounds the
  limits (`1..=1024` processes, `16 MiB..=64 GiB` memory).
- `validate()` requires at least one root and re-checks every field.
- `network()` is always `NetworkPolicy::Deny`.
- `for_exec_session(write_roots, program)` builds the default exec-session
  policy: the approved write roots are writable, the Linux system read roots
  are readable, network is denied and limits are the defaults. On Linux the
  read roots are narrowed to the system directories (`/usr`, `/lib`, `/lib64`,
  `/bin`, `/sbin` that exist and are not symlinks already covered by `/usr`),
  specific `/etc` files (`ld.so.cache`, `ld.so.conf`, `nsswitch.conf`,
  `passwd`, `group`, `hosts`, `resolv.conf`, `ssl/certs`, `ca-certificates`),
  `/dev/urandom` and `/dev/zero`; `/dev/null` is added as a writable device
  root. The program's directory is readable only when the canonical program
  path is inside an approved root or one of those system read roots; a program
  outside them fails closed under Landlock. On Windows and macOS read roots are
  not added (Windows reads follow the caller token; macOS fails closed).

## Platform backends

| Platform | Mechanism | Enforced | Best-effort / not enforced |
| --- | --- | --- | --- |
| Windows | `CreateRestrictedToken` (`DISABLE_MAX_PRIVILEGE \| WRITE_RESTRICTED`, per-instance capability SID + Everyone + logon SID in the restricting list; capability + logon SID in the token default DACL) + Job Object + inheritable write-root ACEs | write roots, process count, job/process memory, privilege stripping, UI restrictions, kill-on-close | read roots (reads follow the caller token), network denial; objects outside approved roots whose DACL grants Everyone write (for example legacy `Everyone: Full Control` directories) remain writable because Everyone is in the restricting list |
| Linux | Landlock filesystem rules + seccomp-BPF + `RLIMIT_AS` / `RLIMIT_NPROC` + `PR_SET_NO_NEW_PRIVS` | read roots, write roots, network socket families and dangerous syscalls, memory, process count (per-UID, not root), no-new-privs | device `ioctl` (`IOCTL_DEV` not handled) |
| macOS | fail closed (`UnsupportedPlatform`); Seatbelt is the available mechanism but not implemented in this slice | — | all |
| Other | fail closed (`UnsupportedPlatform`) | — | all |

### Windows apply step

1. `PreparedConfinement::prepare(&policy)` creates the capability SID, the
   restricted token (restricting list: capability SID, Everyone and the logon
   SID; the token default DACL grants the capability and logon SIDs), the Job
   Object and the write-root ACL grants.
2. The caller creates the child suspended with
   `CreateProcessAsUserW(prepared.token_handle(), ...)`.
3. `prepared.assign_process(process)` assigns it to the confinement Job Object.
4. Resume the child and keep `prepared` alive for the session; dropping it
   terminates the job and revokes the ACL grants.

### Linux apply step

1. `PreparedConfinement::prepare(&policy)` checks the Landlock ABI and seccomp
   actions, builds the Landlock ruleset and the seccomp filter in the parent.
2. In the forked child before `exec` (for example from
   `std::os::unix::process::CommandExt::pre_exec`), call
   `prepared.apply_in_child()`. It adds a read rule for the child's own
   `/proc/self` directory (resolved in the child, so it covers the child's PID
   and not the parent's), then enforces Landlock, rlimits and seccomp. It
   performs only raw syscalls and does not allocate.

## Verification

- `cargo test -p comgu-confinement` (Windows local): policy unit tests and
  Windows restricted-token/ACL/Job Object integration tests (write root
  enforcement, process and memory limits, fail-closed missing root, ACL grant
  revocation).
- Linux Landlock/seccomp integration tests run on the hosted probe; macOS
  fail-closed test runs on hosted macOS CI.
- `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  cross-target `cargo check` for `x86_64-unknown-linux-gnu` and
  `aarch64-apple-darwin`.

## NOT_RUN

- Linux/macOS runtime tests on the local Windows device.
- Windows read-root and network confinement (not implemented in this slice).
- Live Core/profile startup under a real `ProfileLease`.
- Real installed-app checks, v4 data, credentials or providers.
