#![allow(unsafe_code)]

//! Linux backend: Landlock filesystem rules + seccomp-BPF + rlimits.
//!
//! Enforced by the kernel:
//!
//! - Landlock read roots (read + execute) and write roots (all handled
//!   filesystem rights, including truncate and cross-directory refer where the
//!   kernel ABI supports them). The confined process also gets read access to
//!   its own `/proc/self` directory, added in the child before enforcement so
//!   it resolves to the child's PID rather than the parent's.
//! - seccomp-BPF denies network socket families (`AF_INET`, `AF_INET6`,
//!   `AF_PACKET`, `AF_NETLINK`, `AF_VSOCK`, `AF_BLUETOOTH`, `AF_XDP`, ...) and
//!   dangerous syscalls (ptrace, process_vm_*, bpf, perf_event_open,
//!   userfaultfd, keyring, mount, namespace, module, reboot, io_uring_setup,
//!   ...).
//! - `RLIMIT_AS` enforces the memory limit and `RLIMIT_NPROC` the process
//!   limit (per real user ID; not enforced for root/CAP_SYS_RESOURCE).
//! - `PR_SET_NO_NEW_PRIVS` prevents privilege gain through setuid/setgid.
//!
//! Preparation refuses (`UnsupportedKernel`) when the kernel lacks Landlock or
//! seccomp, so a policy never runs unconfined.

use crate::platform::{ConfinementError, Enforcement, Platform};
use crate::policy::{ConfinementPolicy, ResourceLimits};
use std::ffi::CString;
use std::mem::{size_of, zeroed};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

const LANDLOCK_CREATE_RULESET_VERSION: libc::c_long = 1;
const LANDLOCK_RULE_PATH_BENEATH: libc::c_long = 1;

const LANDLOCK_ACCESS_FS_EXECUTE: u64 = 1 << 0;
const LANDLOCK_ACCESS_FS_WRITE_FILE: u64 = 1 << 1;
const LANDLOCK_ACCESS_FS_READ_FILE: u64 = 1 << 2;
const LANDLOCK_ACCESS_FS_READ_DIR: u64 = 1 << 3;
const LANDLOCK_ACCESS_FS_REMOVE_DIR: u64 = 1 << 4;
const LANDLOCK_ACCESS_FS_REMOVE_FILE: u64 = 1 << 5;
const LANDLOCK_ACCESS_FS_MAKE_CHAR: u64 = 1 << 6;
const LANDLOCK_ACCESS_FS_MAKE_DIR: u64 = 1 << 7;
const LANDLOCK_ACCESS_FS_MAKE_REG: u64 = 1 << 8;
const LANDLOCK_ACCESS_FS_MAKE_SOCK: u64 = 1 << 9;
const LANDLOCK_ACCESS_FS_MAKE_FIFO: u64 = 1 << 10;
const LANDLOCK_ACCESS_FS_MAKE_BLOCK: u64 = 1 << 11;
const LANDLOCK_ACCESS_FS_MAKE_SYM: u64 = 1 << 12;
const LANDLOCK_ACCESS_FS_REFER: u64 = 1 << 13;
const LANDLOCK_ACCESS_FS_TRUNCATE: u64 = 1 << 14;

const LANDLOCK_ACCESS_FS_BASE: u64 = LANDLOCK_ACCESS_FS_EXECUTE
    | LANDLOCK_ACCESS_FS_WRITE_FILE
    | LANDLOCK_ACCESS_FS_READ_FILE
    | LANDLOCK_ACCESS_FS_READ_DIR
    | LANDLOCK_ACCESS_FS_REMOVE_DIR
    | LANDLOCK_ACCESS_FS_REMOVE_FILE
    | LANDLOCK_ACCESS_FS_MAKE_CHAR
    | LANDLOCK_ACCESS_FS_MAKE_DIR
    | LANDLOCK_ACCESS_FS_MAKE_REG
    | LANDLOCK_ACCESS_FS_MAKE_SOCK
    | LANDLOCK_ACCESS_FS_MAKE_FIFO
    | LANDLOCK_ACCESS_FS_MAKE_BLOCK
    | LANDLOCK_ACCESS_FS_MAKE_SYM;

const LANDLOCK_READ_DIR_ACCESS: u64 =
    LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_READ_DIR | LANDLOCK_ACCESS_FS_EXECUTE;
const LANDLOCK_READ_FILE_ACCESS: u64 = LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_EXECUTE;
const LANDLOCK_WRITE_FILE_ACCESS: u64 = LANDLOCK_ACCESS_FS_READ_FILE
    | LANDLOCK_ACCESS_FS_WRITE_FILE
    | LANDLOCK_ACCESS_FS_EXECUTE
    | LANDLOCK_ACCESS_FS_TRUNCATE;

#[repr(C)]
struct LandlockRulesetAttr {
    handled_access_fs: u64,
}

#[repr(C, packed)]
struct LandlockPathBeneathAttr {
    allowed_access: u64,
    parent_fd: i32,
}

const SECCOMP_SET_MODE_FILTER: libc::c_long = 1;
const SECCOMP_GET_ACTION_AVAIL: libc::c_long = 2;
const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
const SECCOMP_RET_DATA: u32 = 0x0000_ffff;

const BPF_LD_W_ABS: u16 = 0x20;
const BPF_JMP_JEQ_K: u16 = 0x15;
const BPF_RET_K: u16 = 0x06;

const SECCOMP_DATA_NR_OFFSET: u32 = 0;
const SECCOMP_DATA_ARCH_OFFSET: u32 = 4;
const SECCOMP_DATA_ARG0_OFFSET: u32 = 16;

const DENIED_SOCKET_DOMAINS: [u32; 16] = [
    2,  // AF_INET
    10, // AF_INET6
    16, // AF_NETLINK
    17, // AF_PACKET
    21, // AF_RDS
    26, // AF_LLC
    29, // AF_CAN
    30, // AF_TIPC
    31, // AF_BLUETOOTH
    36, // AF_IEEE802154
    37, // AF_CAIF
    39, // AF_NFC
    40, // AF_VSOCK
    41, // AF_KCM
    42, // AF_QIPCRTR
    44, // AF_XDP
];

#[cfg(target_arch = "x86_64")]
const AUDIT_ARCH: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const AUDIT_ARCH: u32 = 0xc000_00b7;

pub struct PreparedConfinement {
    ruleset: OwnedFd,
    handled: u64,
    filter: Vec<libc::sock_filter>,
    limits: ResourceLimits,
    nproc_limit: u64,
    enforcement: Enforcement,
}

impl PreparedConfinement {
    /// Linux confinement is per-process Landlock/seccomp state and does not use
    /// a Windows capability SID; the scope is ignored.
    pub fn prepare_scoped(
        policy: &ConfinementPolicy,
        _scope: &Path,
    ) -> Result<Self, ConfinementError> {
        Self::prepare(policy)
    }

    pub fn prepare(policy: &ConfinementPolicy) -> Result<Self, ConfinementError> {
        policy
            .validate()
            .map_err(|_| ConfinementError::InvalidPolicy)?;
        let abi = landlock_abi_version().ok_or(ConfinementError::UnsupportedKernel)?;
        if !seccomp_available() {
            return Err(ConfinementError::UnsupportedKernel);
        }
        let handled = handled_access(abi);
        let attr = LandlockRulesetAttr {
            handled_access_fs: handled,
        };
        let fd = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                &attr as *const LandlockRulesetAttr as usize as libc::c_long,
                size_of::<LandlockRulesetAttr>() as libc::c_long,
                0 as libc::c_long,
            )
        };
        if fd < 0 {
            let errno = last_errno();
            return Err(
                if matches!(errno, libc::ENOSYS | libc::EOPNOTSUPP | libc::EINVAL) {
                    ConfinementError::UnsupportedKernel
                } else {
                    ConfinementError::ApplyFailed(errno)
                },
            );
        }
        let ruleset = unsafe { OwnedFd::from_raw_fd(fd as i32) };
        for root in policy.read_roots() {
            add_rule(&ruleset, root, false, handled)?;
        }
        for root in policy.write_roots() {
            add_rule(&ruleset, root, true, handled)?;
        }
        let filter = build_filter();
        let process_limit = unsafe { libc::geteuid() } != 0;
        // RLIMIT_NPROC counts every task of the real UID, including the
        // confined child forked after prepare, so reserve one slot for it and
        // keep `max_processes` as the number of new tasks the session may make.
        let nproc_limit = current_uid_process_count()
            .saturating_add(u64::from(policy.limits().max_processes))
            .saturating_add(1);
        Ok(Self {
            ruleset,
            handled,
            filter,
            limits: policy.limits(),
            nproc_limit,
            enforcement: Enforcement {
                platform: Platform::Linux,
                filesystem_read: true,
                filesystem_write: true,
                network_denied: true,
                process_limit,
                memory_limit: true,
                privileges_stripped: true,
                ui_restricted: false,
            },
        })
    }

    pub fn enforcement(&self) -> Enforcement {
        self.enforcement
    }

    /// Applies Landlock, rlimits and the seccomp filter to the calling thread.
    ///
    /// Must be called in the forked child before `exec`, for example from
    /// `std::os::unix::process::CommandExt::pre_exec`. It performs only raw
    /// syscalls and does not allocate.
    pub fn apply_in_child(&self) -> Result<(), ConfinementError> {
        let rc = unsafe {
            libc::prctl(
                libc::PR_SET_NO_NEW_PRIVS,
                1 as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
            )
        };
        if rc != 0 {
            return Err(ConfinementError::ApplyFailed(last_errno()));
        }
        add_self_proc_rule(&self.ruleset, self.handled)?;
        let rc = unsafe {
            libc::syscall(
                libc::SYS_landlock_restrict_self,
                self.ruleset.as_raw_fd() as libc::c_long,
                0 as libc::c_long,
            )
        };
        if rc != 0 {
            return Err(ConfinementError::ApplyFailed(last_errno()));
        }
        set_limit(libc::RLIMIT_AS, self.limits.max_memory_bytes)?;
        set_limit(libc::RLIMIT_NPROC, self.nproc_limit)?;
        let program = libc::sock_fprog {
            len: self.filter.len() as libc::c_ushort,
            filter: self.filter.as_ptr() as *mut libc::sock_filter,
        };
        let rc = unsafe {
            libc::syscall(
                libc::SYS_seccomp,
                SECCOMP_SET_MODE_FILTER,
                0 as libc::c_long,
                &program as *const libc::sock_fprog as usize as libc::c_long,
            )
        };
        if rc != 0 {
            return Err(ConfinementError::ApplyFailed(last_errno()));
        }
        Ok(())
    }
}

fn add_self_proc_rule(ruleset: &OwnedFd, handled: u64) -> Result<(), ConfinementError> {
    let path = b"/proc/self\0";
    // SAFETY: `path` is a static NUL-terminated byte string, so
    // `path.as_ptr()` is a valid C string pointer for the duration of the call;
    // `O_PATH | O_CLOEXEC` are valid flags for `open`. On success the returned
    // file descriptor is owned by this function and closed exactly once below;
    // on failure (`fd < 0`) no descriptor is owned and the rule is skipped.
    let fd = unsafe {
        libc::open(
            path.as_ptr() as *const libc::c_char,
            libc::O_PATH | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Ok(());
    }
    let attr = LandlockPathBeneathAttr {
        allowed_access: LANDLOCK_READ_DIR_ACCESS & handled,
        parent_fd: fd,
    };
    // SAFETY: `ruleset` is a live Landlock ruleset file descriptor owned by
    // `PreparedConfinement`; `LANDLOCK_RULE_PATH_BENEATH` is the rule type
    // expected by `landlock_add_rule`; `attr` is a `#[repr(C, packed)]`
    // `LandlockPathBeneathAttr` matching the kernel ABI, with `parent_fd` set
    // to the open `/proc/self` directory descriptor and `allowed_access` a
    // subset of the handled access mask (`LANDLOCK_READ_DIR_ACCESS & handled`).
    // The pointer arguments are valid for the duration of the syscall; the
    // syscall does not retain them. The return value is checked and the
    // descriptor is closed below.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_landlock_add_rule,
            ruleset.as_raw_fd() as libc::c_long,
            LANDLOCK_RULE_PATH_BENEATH,
            &attr as *const LandlockPathBeneathAttr as usize as libc::c_long,
            0 as libc::c_long,
        )
    };
    // SAFETY: `fd` is the non-negative descriptor returned by `libc::open`
    // above and has not been closed yet; closing it exactly once here is
    // required to avoid a descriptor leak and no further use occurs.
    unsafe {
        libc::close(fd);
    }
    if rc != 0 {
        return Err(ConfinementError::ApplyFailed(last_errno()));
    }
    Ok(())
}

fn last_errno() -> i32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EPERM)
}

fn landlock_abi_version() -> Option<u32> {
    let rc = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<libc::c_void>() as usize as libc::c_long,
            0 as libc::c_long,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    if rc < 1 { None } else { Some(rc as u32) }
}

fn seccomp_available() -> bool {
    action_available(SECCOMP_RET_ERRNO) && action_available(SECCOMP_RET_KILL_PROCESS)
}

fn action_available(action: u32) -> bool {
    let mut value = action;
    let rc = unsafe {
        libc::syscall(
            libc::SYS_seccomp,
            SECCOMP_GET_ACTION_AVAIL,
            0 as libc::c_long,
            &mut value as *mut u32 as usize as libc::c_long,
        )
    };
    rc == 0
}

fn handled_access(abi: u32) -> u64 {
    let mut handled = LANDLOCK_ACCESS_FS_BASE;
    if abi >= 2 {
        handled |= LANDLOCK_ACCESS_FS_REFER;
    }
    if abi >= 3 {
        handled |= LANDLOCK_ACCESS_FS_TRUNCATE;
    }
    handled
}

fn add_rule(
    ruleset: &OwnedFd,
    root: &Path,
    write: bool,
    handled: u64,
) -> Result<(), ConfinementError> {
    let path =
        CString::new(root.as_os_str().as_bytes()).map_err(|_| ConfinementError::InvalidPolicy)?;
    let fd = unsafe { libc::open(path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(ConfinementError::RootUnavailable);
    }
    let mut stat: libc::stat = unsafe { zeroed() };
    let stat_ok = unsafe { libc::fstat(fd, &mut stat) } == 0;
    if !stat_ok {
        unsafe {
            libc::close(fd);
        }
        return Err(ConfinementError::RootUnavailable);
    }
    let is_dir = (stat.st_mode & libc::S_IFMT) == libc::S_IFDIR;
    let allowed = if is_dir {
        if write {
            handled
        } else {
            LANDLOCK_READ_DIR_ACCESS & handled
        }
    } else if write {
        LANDLOCK_WRITE_FILE_ACCESS & handled
    } else {
        LANDLOCK_READ_FILE_ACCESS & handled
    };
    if allowed == 0 {
        unsafe {
            libc::close(fd);
        }
        return Err(ConfinementError::InvalidPolicy);
    }
    let attr = LandlockPathBeneathAttr {
        allowed_access: allowed,
        parent_fd: fd,
    };
    let rc = unsafe {
        libc::syscall(
            libc::SYS_landlock_add_rule,
            ruleset.as_raw_fd() as libc::c_long,
            LANDLOCK_RULE_PATH_BENEATH,
            &attr as *const LandlockPathBeneathAttr as usize as libc::c_long,
            0 as libc::c_long,
        )
    };
    unsafe {
        libc::close(fd);
    }
    if rc != 0 {
        let errno = last_errno();
        return Err(if matches!(errno, libc::ENOSYS | libc::EOPNOTSUPP) {
            ConfinementError::UnsupportedKernel
        } else {
            ConfinementError::ApplyFailed(errno)
        });
    }
    Ok(())
}

fn parse_status_uid_threads(status: &str) -> Option<(u32, u64)> {
    let mut real_uid = None;
    let mut threads = None;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            real_uid = rest
                .split_whitespace()
                .next()
                .and_then(|value| value.parse::<u32>().ok());
        } else if let Some(rest) = line.strip_prefix("Threads:") {
            threads = rest.trim().parse::<u64>().ok();
        }
    }
    Some((real_uid?, threads?))
}

fn uid_process_count(uid: u32) -> u64 {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let Ok(status) = std::fs::read_to_string(entry.path().join("status")) else {
            continue;
        };
        if let Some((real_uid, threads)) = parse_status_uid_threads(&status) {
            if real_uid == uid {
                total = total.saturating_add(threads);
            }
        }
    }
    total
}

fn current_uid_process_count() -> u64 {
    uid_process_count(unsafe { libc::geteuid() })
}

fn set_limit(resource: libc::__rlimit_resource_t, requested: u64) -> Result<(), ConfinementError> {
    let mut current: libc::rlimit = unsafe { zeroed() };
    if unsafe { libc::getrlimit(resource, &mut current) } != 0 {
        return Err(ConfinementError::ApplyFailed(last_errno()));
    }
    let value = if current.rlim_max == libc::RLIM_INFINITY {
        requested
    } else {
        requested.min(current.rlim_max)
    };
    let limit = libc::rlimit {
        rlim_cur: value,
        rlim_max: value,
    };
    if unsafe { libc::setrlimit(resource, &limit) } != 0 {
        return Err(ConfinementError::ApplyFailed(last_errno()));
    }
    Ok(())
}

fn stmt(code: u16, k: u32) -> libc::sock_filter {
    libc::sock_filter {
        code,
        jt: 0,
        jf: 0,
        k,
    }
}

fn jump(code: u16, k: u32, jt: u8, jf: u8) -> libc::sock_filter {
    libc::sock_filter { code, jt, jf, k }
}

fn denied_syscalls() -> Vec<u32> {
    let syscalls = vec![
        libc::SYS_io_uring_setup as u32,
        libc::SYS_ptrace as u32,
        libc::SYS_process_vm_readv as u32,
        libc::SYS_process_vm_writev as u32,
        libc::SYS_bpf as u32,
        libc::SYS_perf_event_open as u32,
        libc::SYS_userfaultfd as u32,
        libc::SYS_keyctl as u32,
        libc::SYS_add_key as u32,
        libc::SYS_request_key as u32,
        libc::SYS_mount as u32,
        libc::SYS_umount2 as u32,
        libc::SYS_pivot_root as u32,
        libc::SYS_chroot as u32,
        libc::SYS_unshare as u32,
        libc::SYS_setns as u32,
        libc::SYS_kexec_load as u32,
        libc::SYS_kexec_file_load as u32,
        libc::SYS_init_module as u32,
        libc::SYS_finit_module as u32,
        libc::SYS_delete_module as u32,
        libc::SYS_reboot as u32,
        libc::SYS_swapon as u32,
        libc::SYS_swapoff as u32,
        libc::SYS_acct as u32,
        libc::SYS_settimeofday as u32,
        libc::SYS_clock_settime as u32,
        libc::SYS_adjtimex as u32,
        libc::SYS_clock_adjtime as u32,
        libc::SYS_sethostname as u32,
        libc::SYS_setdomainname as u32,
        libc::SYS_syslog as u32,
        libc::SYS_open_by_handle_at as u32,
        libc::SYS_name_to_handle_at as u32,
        libc::SYS_quotactl as u32,
        libc::SYS_pidfd_getfd as u32,
        libc::SYS_open_tree as u32,
        libc::SYS_move_mount as u32,
        libc::SYS_fsopen as u32,
        libc::SYS_fsconfig as u32,
        libc::SYS_fsmount as u32,
        libc::SYS_fspick as u32,
        libc::SYS_mount_setattr as u32,
    ];
    #[cfg(target_arch = "x86_64")]
    {
        let mut syscalls = syscalls;
        syscalls.push(libc::SYS_iopl as u32);
        syscalls.push(libc::SYS_ioperm as u32);
        syscalls
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        syscalls
    }
}

fn build_filter() -> Vec<libc::sock_filter> {
    let deny = SECCOMP_RET_ERRNO | (libc::EPERM as u32 & SECCOMP_RET_DATA);
    let mut filter = vec![
        stmt(BPF_LD_W_ABS, SECCOMP_DATA_ARCH_OFFSET),
        jump(BPF_JMP_JEQ_K, AUDIT_ARCH, 1, 0),
        stmt(BPF_RET_K, SECCOMP_RET_KILL_PROCESS),
        stmt(BPF_LD_W_ABS, SECCOMP_DATA_NR_OFFSET),
    ];
    for syscall in denied_syscalls() {
        filter.push(jump(BPF_JMP_JEQ_K, syscall, 0, 1));
        filter.push(stmt(BPF_RET_K, deny));
    }
    let block_len = (1 + DENIED_SOCKET_DOMAINS.len() * 2 + 1) as u8;
    filter.push(jump(BPF_JMP_JEQ_K, libc::SYS_socket as u32, 0, block_len));
    filter.push(stmt(BPF_LD_W_ABS, SECCOMP_DATA_ARG0_OFFSET));
    for domain in DENIED_SOCKET_DOMAINS {
        filter.push(jump(BPF_JMP_JEQ_K, domain, 0, 1));
        filter.push(stmt(BPF_RET_K, deny));
    }
    filter.push(stmt(BPF_RET_K, SECCOMP_RET_ALLOW));
    filter.push(stmt(BPF_RET_K, SECCOMP_RET_ALLOW));
    filter
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_parser_reads_real_uid_and_threads() {
        let status =
            "Name:\tprobe\nState:\tR (running)\nUid:\t1000\t1000\t1000\t1000\nThreads:\t3\n";
        assert_eq!(parse_status_uid_threads(status), Some((1000, 3)));
        assert_eq!(
            parse_status_uid_threads("Name:\tprobe\nThreads:\t1\n"),
            None
        );
        assert_eq!(
            parse_status_uid_threads("Uid:\t1000\t1000\t1000\t1000\n"),
            None
        );
    }

    #[test]
    fn current_uid_process_count_includes_this_process() {
        if Path::new("/proc/self/status").is_file() {
            assert!(current_uid_process_count() >= 1);
        }
    }
}
