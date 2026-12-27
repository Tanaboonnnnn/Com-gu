#![deny(unsafe_code)]

//! OS-enforced confinement policy and per-platform apply step.
//!
//! [`ConfinementPolicy`] is a validated value describing filesystem read and
//! write roots, network denial and process/memory limits.
//! [`ConfinementPolicy::for_exec_session`] builds the default exec-session
//! policy: the approved write roots, the platform's system read roots, the
//! program's directory when it is inside an approved or system root, network
//! denial and the default limits. On Linux the system read roots are narrowed
//! to the system directories, specific `/etc` files, `/dev/urandom` and
//! `/dev/zero`, with `/dev/null` writable.
//! [`PreparedConfinement`] prepares the platform mechanism in the parent and
//! applies it to a child at spawn time. Every backend fails closed: when the
//! platform cannot enforce the policy, preparation returns an error and the
//! caller must not spawn an unconfined child.
//!
//! Platform backends:
//!
//! - **Windows**: a write-restricted token created with `CreateRestrictedToken`
//!   (privileges stripped; a capability SID, Everyone and the logon SID in the
//!   restricting list; the capability and logon SIDs in the token default
//!   DACL) plus a Job Object carrying process and memory limits, UI
//!   restrictions and kill-on-close. Write roots receive an inheritable ACE
//!   for the capability SID. `PreparedConfinement::prepare_scoped` uses a
//!   stable per-profile capability SID stored in the private profile
//!   directory, grants each write root once and reuses the grant across
//!   sessions; `reconcile_write_roots` revokes grants for roots that are no
//!   longer approved. `PreparedConfinement::prepare` keeps the per-session
//!   capability SID and revokes on drop. Enforced: write-root filesystem
//!   confinement, process count, memory, privilege stripping, UI restrictions.
//!   Not enforced: read-root confinement (reads follow the caller's token) and
//!   network denial.
//! - **Linux**: Landlock filesystem rules (read and write roots, plus the
//!   confined process's own `/proc/self` directory added in the child before
//!   enforcement) plus a seccomp-BPF filter (network socket families and
//!   dangerous syscalls denied) and `RLIMIT_AS` / `RLIMIT_NPROC`. Preparation
//!   refuses when the kernel does not support Landlock or seccomp.
//! - **macOS**: fail closed. Seatbelt (`sandbox_init` / `sandbox-exec`) is the
//!   available mechanism, but no profile is implemented in this slice, so
//!   preparation returns [`ConfinementError::UnsupportedPlatform`].
//! - **Other platforms**: fail closed.

mod platform;
mod policy;

pub use platform::{
    ConfinementError, Enforcement, Platform, PreparedConfinement, reconcile_write_roots,
};
pub use policy::{
    ConfinementPolicy, DEFAULT_MAX_MEMORY_BYTES, DEFAULT_MAX_PROCESSES, MAX_MEMORY_BYTES,
    MAX_PROCESSES, MAX_ROOT_BYTES, MAX_ROOTS, MIN_MEMORY_BYTES, MIN_PROCESSES, NetworkPolicy,
    PolicyError, ResourceLimits,
};
