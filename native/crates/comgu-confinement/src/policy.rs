//! Confinement policy: filesystem roots, network denial and resource limits.
//!
//! A policy is a pure value: construction validates every root and limit so a
//! backend never receives a malformed policy. The policy itself enforces
//! nothing; [`crate::PreparedConfinement`] applies it at spawn time.

use std::path::{Component, Path, PathBuf};

pub const MAX_ROOTS: usize = 32;
pub const MAX_ROOT_BYTES: usize = 1024;
pub const MIN_PROCESSES: u32 = 1;
pub const MAX_PROCESSES: u32 = 1024;
pub const DEFAULT_MAX_PROCESSES: u32 = 64;
pub const MIN_MEMORY_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_MEMORY_BYTES: u64 = 64 * 1024 * 1024 * 1024;
pub const DEFAULT_MAX_MEMORY_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PolicyError {
    EmptyRoots,
    TooManyRoots,
    RootNotAbsolute,
    RootTooLong,
    RootHasNul,
    RootHasDotComponent,
    InvalidProcessLimit,
    InvalidMemoryLimit,
}

/// Network policy. Denial is the only supported mode: there is no
/// unrestricted fallback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NetworkPolicy {
    Deny,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResourceLimits {
    pub max_processes: u32,
    pub max_memory_bytes: u64,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            max_processes: DEFAULT_MAX_PROCESSES,
            max_memory_bytes: DEFAULT_MAX_MEMORY_BYTES,
        }
    }
}

/// Filesystem roots, network denial and resource limits for one confined child.
///
/// Read roots are readable (and executable) but not writable. Write roots are
/// readable and writable; a write root implies read access on that root.
/// Duplicate roots are ignored. At least one root is required.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfinementPolicy {
    read_roots: Vec<PathBuf>,
    write_roots: Vec<PathBuf>,
    network: NetworkPolicy,
    limits: ResourceLimits,
}

impl Default for ConfinementPolicy {
    fn default() -> Self {
        Self::new()
    }
}

impl ConfinementPolicy {
    pub fn new() -> Self {
        Self {
            read_roots: Vec::new(),
            write_roots: Vec::new(),
            network: NetworkPolicy::Deny,
            limits: ResourceLimits::default(),
        }
    }

    pub fn read_root(mut self, path: impl Into<PathBuf>) -> Result<Self, PolicyError> {
        let path = path.into();
        validate_root(&path)?;
        if self.read_roots.iter().any(|root| root_eq(root, &path)) {
            return Ok(self);
        }
        if self.read_roots.len() >= MAX_ROOTS {
            return Err(PolicyError::TooManyRoots);
        }
        self.read_roots.push(path);
        Ok(self)
    }

    pub fn write_root(mut self, path: impl Into<PathBuf>) -> Result<Self, PolicyError> {
        let path = path.into();
        validate_root(&path)?;
        if self.write_roots.iter().any(|root| root_eq(root, &path)) {
            return Ok(self);
        }
        if self.write_roots.len() >= MAX_ROOTS {
            return Err(PolicyError::TooManyRoots);
        }
        self.write_roots.push(path);
        Ok(self)
    }

    pub fn with_limits(mut self, limits: ResourceLimits) -> Result<Self, PolicyError> {
        validate_limits(&limits)?;
        self.limits = limits;
        Ok(self)
    }

    pub fn validate(&self) -> Result<(), PolicyError> {
        if self.read_roots.is_empty() && self.write_roots.is_empty() {
            return Err(PolicyError::EmptyRoots);
        }
        if self.read_roots.len() > MAX_ROOTS || self.write_roots.len() > MAX_ROOTS {
            return Err(PolicyError::TooManyRoots);
        }
        for root in self.read_roots.iter().chain(self.write_roots.iter()) {
            validate_root(root)?;
        }
        validate_limits(&self.limits)
    }

    pub fn read_roots(&self) -> &[PathBuf] {
        &self.read_roots
    }

    pub fn write_roots(&self) -> &[PathBuf] {
        &self.write_roots
    }

    pub fn network(&self) -> NetworkPolicy {
        self.network
    }

    pub fn limits(&self) -> ResourceLimits {
        self.limits
    }

    /// Default policy for an exec session: `write_roots` are writable, the
    /// platform's system read roots are readable, network is denied and limits
    /// are the defaults. On Linux the program's directory is readable only
    /// when the canonical program path is inside an approved root or a system
    /// read root; a program outside them fails closed under Landlock.
    pub fn for_exec_session(write_roots: &[PathBuf], program: &Path) -> Result<Self, PolicyError> {
        let mut policy = Self::new();
        for root in write_roots {
            policy = policy.write_root(root)?;
        }
        for root in exec_device_write_roots() {
            if policy.write_roots().len() < MAX_ROOTS {
                policy = policy.write_root(root)?;
            }
        }
        for root in exec_read_roots(write_roots, program) {
            if policy.read_roots().len() < MAX_ROOTS {
                policy = policy.read_root(root)?;
            }
        }
        policy.validate()?;
        Ok(policy)
    }
}

#[cfg(target_os = "linux")]
fn exec_device_write_roots() -> Vec<PathBuf> {
    let path = PathBuf::from("/dev/null");
    if path.exists() {
        vec![path]
    } else {
        Vec::new()
    }
}

#[cfg(not(target_os = "linux"))]
fn exec_device_write_roots() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(target_os = "linux")]
const EXEC_READ_ROOT_CANDIDATES: &[&str] = &[
    "/usr",
    "/lib",
    "/lib64",
    "/bin",
    "/sbin",
    "/etc/ld.so.cache",
    "/etc/ld.so.conf",
    "/etc/nsswitch.conf",
    "/etc/passwd",
    "/etc/group",
    "/etc/hosts",
    "/etc/resolv.conf",
    "/etc/ssl/certs",
    "/etc/ca-certificates",
    "/dev/urandom",
    "/dev/zero",
];

#[cfg(target_os = "linux")]
fn exec_read_roots(write_roots: &[PathBuf], program: &Path) -> Vec<PathBuf> {
    exec_read_roots_from(EXEC_READ_ROOT_CANDIDATES, write_roots, program)
}

#[cfg(target_os = "linux")]
fn exec_read_roots_from(
    candidates: &[&str],
    write_roots: &[PathBuf],
    program: &Path,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for candidate in candidates {
        push_read_root(&mut roots, candidate);
    }
    if let Ok(canonical) = std::fs::canonicalize(program) {
        let inside = write_roots
            .iter()
            .chain(roots.iter())
            .any(|root| canonical.starts_with(root));
        if inside && let Some(parent) = canonical.parent() {
            roots.push(parent.to_path_buf());
        }
    }
    roots
}

#[cfg(target_os = "linux")]
fn push_read_root(roots: &mut Vec<PathBuf>, candidate: &str) {
    let path = PathBuf::from(candidate);
    if !path.exists() {
        return;
    }
    if let Ok(canonical) = std::fs::canonicalize(&path)
        && roots.iter().any(|root| canonical.starts_with(root))
    {
        return;
    }
    roots.push(path);
}

#[cfg(not(target_os = "linux"))]
fn exec_read_roots(_write_roots: &[PathBuf], _program: &Path) -> Vec<PathBuf> {
    Vec::new()
}

fn validate_limits(limits: &ResourceLimits) -> Result<(), PolicyError> {
    if !(MIN_PROCESSES..=MAX_PROCESSES).contains(&limits.max_processes) {
        return Err(PolicyError::InvalidProcessLimit);
    }
    if !(MIN_MEMORY_BYTES..=MAX_MEMORY_BYTES).contains(&limits.max_memory_bytes) {
        return Err(PolicyError::InvalidMemoryLimit);
    }
    Ok(())
}

fn validate_root(path: &Path) -> Result<(), PolicyError> {
    if !path.is_absolute() {
        return Err(PolicyError::RootNotAbsolute);
    }
    if os_len(path) > MAX_ROOT_BYTES {
        return Err(PolicyError::RootTooLong);
    }
    if has_nul(path) {
        return Err(PolicyError::RootHasNul);
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
    {
        return Err(PolicyError::RootHasDotComponent);
    }
    if has_dot_component(path) {
        return Err(PolicyError::RootHasDotComponent);
    }
    Ok(())
}

#[cfg(windows)]
fn has_dot_component(path: &Path) -> bool {
    path.to_string_lossy()
        .split(['\\', '/'])
        .any(|part| part == "." || part == "..")
}

#[cfg(not(windows))]
fn has_dot_component(path: &Path) -> bool {
    path.to_string_lossy()
        .split('/')
        .any(|part| part == "." || part == "..")
}

#[cfg(windows)]
fn os_len(path: &Path) -> usize {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().count() * 2
}

#[cfg(unix)]
fn os_len(path: &Path) -> usize {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().len()
}

#[cfg(not(any(windows, unix)))]
fn os_len(path: &Path) -> usize {
    path.to_string_lossy().len()
}

#[cfg(windows)]
fn has_nul(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().any(|unit| unit == 0)
}

#[cfg(unix)]
fn has_nul(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().contains(&0)
}

#[cfg(not(any(windows, unix)))]
fn has_nul(path: &Path) -> bool {
    path.to_string_lossy().contains('\0')
}

#[cfg(windows)]
fn root_eq(left: &Path, right: &Path) -> bool {
    let left = left.to_string_lossy().replace('/', "\\");
    let right = right.to_string_lossy().replace('/', "\\");
    let left = left.trim_end_matches('\\');
    let right = right.trim_end_matches('\\');
    left.eq_ignore_ascii_case(right)
}

#[cfg(unix)]
fn root_eq(left: &Path, right: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let trim = |path: &Path| {
        let mut bytes = path.as_os_str().as_bytes().to_vec();
        while bytes.len() > 1 && bytes.ends_with(b"/") {
            bytes.pop();
        }
        bytes
    };
    trim(left) == trim(right)
}

#[cfg(not(any(windows, unix)))]
fn root_eq(left: &Path, right: &Path) -> bool {
    let mut left = left.to_string_lossy().into_owned();
    let mut right = right.to_string_lossy().into_owned();
    while left.len() > 1 && left.ends_with('/') {
        left.pop();
    }
    while right.len() > 1 && right.ends_with('/') {
        right.pop();
    }
    left == right
}

#[cfg(test)]
mod tests {
    use super::*;

    fn absolute(parts: &[&str]) -> PathBuf {
        let mut path = if cfg!(windows) {
            PathBuf::from(r"C:\")
        } else {
            PathBuf::from("/")
        };
        for part in parts {
            path.push(part);
        }
        path
    }

    #[test]
    fn valid_policy_exposes_roots_network_and_limits() {
        let read = absolute(&["read"]);
        let write = absolute(&["write"]);
        let limits = ResourceLimits {
            max_processes: 8,
            max_memory_bytes: 256 * 1024 * 1024,
        };
        let policy = ConfinementPolicy::new()
            .read_root(&read)
            .unwrap()
            .write_root(&write)
            .unwrap()
            .with_limits(limits)
            .unwrap();
        policy.validate().unwrap();
        assert_eq!(policy.read_roots(), &[read]);
        assert_eq!(policy.write_roots(), &[write]);
        assert_eq!(policy.network(), NetworkPolicy::Deny);
        assert_eq!(policy.limits(), limits);
    }

    #[test]
    fn defaults_are_valid_limits_and_deny_network() {
        let policy = ConfinementPolicy::new()
            .write_root(absolute(&["work"]))
            .unwrap();
        policy.validate().unwrap();
        assert_eq!(policy.limits(), ResourceLimits::default());
        assert_eq!(policy.network(), NetworkPolicy::Deny);
    }

    #[test]
    fn exec_session_policy_confines_writes_and_denies_network() {
        let root = absolute(&["work"]);
        let program = if cfg!(windows) {
            PathBuf::from(r"C:\tools\bin\prog.exe")
        } else if cfg!(target_os = "linux") {
            PathBuf::from("/bin/sh")
        } else {
            PathBuf::from("/usr/bin/prog")
        };
        let policy =
            ConfinementPolicy::for_exec_session(std::slice::from_ref(&root), &program).unwrap();
        policy.validate().unwrap();
        assert!(policy.write_roots().contains(&root));
        assert_eq!(policy.network(), NetworkPolicy::Deny);
        assert_eq!(policy.limits(), ResourceLimits::default());
        #[cfg(target_os = "linux")]
        {
            assert!(
                policy
                    .write_roots()
                    .iter()
                    .any(|path| path == Path::new("/dev/null"))
            );
            assert!(
                policy
                    .read_roots()
                    .iter()
                    .any(|path| path == Path::new("/usr"))
            );
            assert!(
                policy
                    .read_roots()
                    .iter()
                    .any(|path| path == Path::new("/etc/passwd"))
            );
            assert!(
                !policy
                    .read_roots()
                    .iter()
                    .any(|path| path == Path::new("/etc"))
            );
            let canonical = std::fs::canonicalize(&program).unwrap();
            assert!(
                policy
                    .read_roots()
                    .iter()
                    .any(|path| path == canonical.parent().unwrap())
            );
        }
        #[cfg(not(target_os = "linux"))]
        {
            assert!(policy.read_roots().is_empty());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn exec_session_policy_grants_program_directory_only_inside_approved_roots() {
        let root = absolute(&["work"]);
        let outside = PathBuf::from("/tmp/comgu-confinement-outside-prog");
        let policy =
            ConfinementPolicy::for_exec_session(std::slice::from_ref(&root), &outside).unwrap();
        assert!(
            !policy
                .read_roots()
                .iter()
                .any(|path| path == Path::new("/tmp"))
        );

        let dir =
            std::env::temp_dir().join(format!("comgu-confinement-program-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("prog");
        std::fs::write(&program, b"#!/bin/sh\n").unwrap();
        let policy =
            ConfinementPolicy::for_exec_session(std::slice::from_ref(&dir), &program).unwrap();
        let canonical = std::fs::canonicalize(&program).unwrap();
        assert!(
            policy
                .read_roots()
                .iter()
                .any(|path| path == canonical.parent().unwrap())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn exec_session_policy_requires_a_write_root() {
        let program = if cfg!(windows) {
            PathBuf::from(r"C:\tools\prog.exe")
        } else {
            PathBuf::from("/usr/bin/prog")
        };
        assert_eq!(
            ConfinementPolicy::for_exec_session(&[], &program).unwrap_err(),
            PolicyError::EmptyRoots
        );
    }

    #[test]
    fn empty_policy_is_rejected() {
        assert_eq!(
            ConfinementPolicy::new().validate(),
            Err(PolicyError::EmptyRoots)
        );
    }

    #[test]
    fn relative_and_dot_roots_are_rejected() {
        assert_eq!(
            ConfinementPolicy::new().read_root("relative/path"),
            Err(PolicyError::RootNotAbsolute)
        );
        let parent = if cfg!(windows) {
            PathBuf::from(r"C:\work\..\escape")
        } else {
            PathBuf::from("/work/../escape")
        };
        assert_eq!(
            ConfinementPolicy::new().write_root(parent),
            Err(PolicyError::RootHasDotComponent)
        );
        let dot = if cfg!(windows) {
            PathBuf::from(r"C:\work\.\inside")
        } else {
            PathBuf::from("/work/./inside")
        };
        assert_eq!(
            ConfinementPolicy::new().read_root(dot),
            Err(PolicyError::RootHasDotComponent)
        );
    }

    #[test]
    fn nul_and_oversized_roots_are_rejected() {
        let nul = if cfg!(windows) {
            PathBuf::from("C:\\work\0bad")
        } else {
            PathBuf::from("/work\0bad")
        };
        assert_eq!(
            ConfinementPolicy::new().read_root(nul),
            Err(PolicyError::RootHasNul)
        );
        let long = absolute(&["a".repeat(MAX_ROOT_BYTES).as_str()]);
        assert_eq!(
            ConfinementPolicy::new().read_root(long),
            Err(PolicyError::RootTooLong)
        );
    }

    #[test]
    fn duplicate_roots_are_deduplicated_and_bounded() {
        let root = absolute(&["work"]);
        let policy = ConfinementPolicy::new()
            .read_root(&root)
            .unwrap()
            .read_root(&root)
            .unwrap();
        assert_eq!(policy.read_roots().len(), 1);
        let mut policy = ConfinementPolicy::new();
        for index in 0..MAX_ROOTS {
            policy = policy
                .read_root(absolute(&[format!("r{index}").as_str()]))
                .unwrap();
        }
        assert_eq!(policy.read_roots().len(), MAX_ROOTS);
        let first = policy.read_roots()[0].clone();
        assert_eq!(
            policy.clone().read_root(absolute(&["overflow"])),
            Err(PolicyError::TooManyRoots)
        );
        assert_eq!(
            policy.read_root(first).unwrap().read_roots().len(),
            MAX_ROOTS
        );
    }

    #[test]
    fn exec_session_policy_accepts_sixteen_approved_roots_and_device_roots() {
        let base = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("comgu-confinement-roots-{}", std::process::id()));
        let mut roots = Vec::new();
        for index in 0..16 {
            let root = base.join(format!("r{index}"));
            std::fs::create_dir_all(&root).unwrap();
            roots.push(root);
        }
        let program = roots[0].join("prog");
        std::fs::write(&program, b"#!/bin/sh\n").unwrap();
        let policy = ConfinementPolicy::for_exec_session(&roots, &program).unwrap();
        assert!(policy.write_roots().len() <= MAX_ROOTS);
        assert!(policy.read_roots().len() <= MAX_ROOTS);
        #[cfg(target_os = "linux")]
        {
            assert_eq!(policy.write_roots().len(), 17);
            assert!(
                policy
                    .write_roots()
                    .iter()
                    .any(|path| path == Path::new("/dev/null"))
            );
            assert!(policy.read_roots().iter().any(|path| path == &roots[0]));
        }
        #[cfg(not(target_os = "linux"))]
        assert_eq!(policy.write_roots().len(), 16);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn exec_read_roots_fit_sixteen_system_roots_and_program_parent() {
        let base = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "comgu-confinement-nonmerged-{}",
                std::process::id()
            ));
        let mut candidates = Vec::new();
        let mut paths = Vec::new();
        for index in 0..16 {
            let path = base.join(format!("sys{index}"));
            std::fs::create_dir_all(&path).unwrap();
            candidates.push(path.to_str().unwrap().to_owned());
            paths.push(path);
        }
        let approved = base.join("approved");
        std::fs::create_dir_all(&approved).unwrap();
        let program = approved.join("prog");
        std::fs::write(&program, b"#!/bin/sh\n").unwrap();
        let candidate_refs: Vec<&str> = candidates.iter().map(String::as_str).collect();
        let roots =
            exec_read_roots_from(&candidate_refs, std::slice::from_ref(&approved), &program);
        assert_eq!(roots.len(), 17);
        assert!(roots.contains(&approved));
        let mut policy = ConfinementPolicy::new();
        for root in &roots {
            policy = policy.read_root(root).unwrap();
        }
        assert_eq!(policy.read_roots().len(), 17);
        assert!(policy.read_roots().len() <= MAX_ROOTS);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn limits_are_bounded() {
        let root = absolute(&["work"]);
        let base = ConfinementPolicy::new().write_root(root).unwrap();
        assert_eq!(
            base.clone()
                .with_limits(ResourceLimits {
                    max_processes: 0,
                    max_memory_bytes: DEFAULT_MAX_MEMORY_BYTES,
                })
                .unwrap_err(),
            PolicyError::InvalidProcessLimit
        );
        assert_eq!(
            base.clone()
                .with_limits(ResourceLimits {
                    max_processes: MAX_PROCESSES + 1,
                    max_memory_bytes: DEFAULT_MAX_MEMORY_BYTES,
                })
                .unwrap_err(),
            PolicyError::InvalidProcessLimit
        );
        assert_eq!(
            base.clone()
                .with_limits(ResourceLimits {
                    max_processes: 1,
                    max_memory_bytes: MIN_MEMORY_BYTES - 1,
                })
                .unwrap_err(),
            PolicyError::InvalidMemoryLimit
        );
        assert_eq!(
            base.with_limits(ResourceLimits {
                max_processes: 1,
                max_memory_bytes: MAX_MEMORY_BYTES + 1,
            })
            .unwrap_err(),
            PolicyError::InvalidMemoryLimit
        );
    }
}
