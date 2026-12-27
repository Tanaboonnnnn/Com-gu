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
| Windows | `CreateRestrictedToken` (`DISABLE_MAX_PRIVILEGE \| WRITE_RESTRICTED`, capability SID + Everyone + logon SID in the restricting list; capability + logon SID in the token default DACL) + Job Object + inheritable write-root ACEs. `prepare_scoped` uses one stable random capability SID per profile stored in the private profile directory, grants each write root once and reuses the grant across sessions; `reconcile_write_roots` revokes grants for roots no longer approved. Unscoped `prepare` keeps a per-session capability SID and revokes on drop. | write roots, process count, job/process memory, privilege stripping, UI restrictions, kill-on-close | read roots (reads follow the caller token), network denial; objects outside approved roots whose DACL grants Everyone write (for example legacy `Everyone: Full Control` directories) remain writable because Everyone is in the restricting list |
| Linux | Landlock filesystem rules + seccomp-BPF + `RLIMIT_AS` / `RLIMIT_NPROC` + `PR_SET_NO_NEW_PRIVS` | read roots, write roots, network socket families and dangerous syscalls, memory, process count (per-UID, not root), no-new-privs | device `ioctl` (`IOCTL_DEV` not handled) |
| macOS | fail closed (`UnsupportedPlatform`); Seatbelt is the available mechanism but not implemented in this slice | — | all |
| Other | fail closed (`UnsupportedPlatform`) | — | all |

### Windows apply step

1. `PreparedConfinement::prepare_scoped(&policy, &scope)` (production exec
   sessions) loads or creates the profile's stable capability SID and grant
   ledger in the private profile directory (`scope`), creates the restricted
   token (restricting list: capability SID, Everyone and the logon SID; the
   token default DACL grants the capability and logon SIDs), the Job Object and
   any missing write-root ACL grants. Each write root is granted once; later
   sessions reuse the ACE without recursive ACL propagation.
   `PreparedConfinement::prepare(&policy)` keeps the per-session capability SID
   and revokes on drop for callers without a profile scope. The exec manager
   uses the scoped path for its default policy derived from the approved roots;
   an explicit `ConfinementMode::Policy` keeps the per-session SID so a narrower
   policy is not widened by grants shared across sessions.
2. `reconcile_write_roots(&scope, &approved_roots, &write_roots)` revokes the
   stable capability ACE from any previously granted root that is no longer
   approved and ensures the ACE on the session's write roots. The exec manager
   calls it before spawning a confined session; a pending grant left by an
   interrupted process is retried and re-propagated on the next prepare.
3. The caller creates the child suspended with
   `CreateProcessAsUserW(prepared.token_handle(), ...)`.
4. `prepared.assign_process(process)` assigns it to the confinement Job Object.
5. Resume the child and keep `prepared` alive for the session; dropping a
   scoped `prepared` terminates the job and closes handles without ACL work.

### Windows moved-in files

The stable capability ACE is granted once per approved root and propagated to
the children that exist at grant time. A file or directory moved into an
approved root from outside the root (including a same-volume move) keeps its
old DACL and does not receive the capability ACE. Windows also disables
inheritance on the moved object, so later changes to the root's DACL (including
revoking and re-granting the root) do not reach it. A confined command can
still read it through the caller token, but writing it fails with access
denied. This is the tradeoff for not re-propagating the whole root on every
session.

Repair path: re-enable inheritance on the moved object with
`icacls <moved-path> /inheritance:e` (add `/T` when the moved object is a
directory and its children should be repaired too). The object then inherits
the approved root's capability ACE and confined writes succeed. Alternatively,
grant the profile capability SID directly on the moved path, for example
`icacls <moved-path> /grant *<SID>:(OI)(CI)M` (use `(M)` for a file and add `/T`
for a directory). The SID is stored in `<profile>/confinement-capability-v1` on
the `sid` line as three hexadecimal sub-authorities; the SID string is
`S-1-0-<magic>-<hi>-<lo>` with the values converted to decimal (`magic` is
`0x43475535`, decimal `1128748341`).

Re-approving the root (remove and re-add) revokes and re-grants the root ACE
through `reconcile_write_roots`, but it does not repair a moved-in object whose
inheritance is disabled. The repair has to touch the moved object itself.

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
  revocation, stable profile capability SID reuse, reconcile revocation,
  pending-grant recovery, corrupt-state fail-closed, concurrent prepares and
  private state-file DACL).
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
