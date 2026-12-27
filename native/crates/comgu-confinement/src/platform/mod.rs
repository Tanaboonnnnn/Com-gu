use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Platform {
    Windows,
    Linux,
    MacOs,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfinementError {
    InvalidPolicy,
    UnsupportedPlatform,
    UnsupportedKernel,
    RootUnavailable,
    TokenUnavailable,
    JobUnavailable,
    AclUnavailable,
    ApplyFailed(i32),
}

/// What the active backend actually enforces for a prepared confinement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Enforcement {
    pub platform: Platform,
    pub filesystem_read: bool,
    pub filesystem_write: bool,
    pub network_denied: bool,
    pub process_limit: bool,
    pub memory_limit: bool,
    pub privileges_stripped: bool,
    pub ui_restricted: bool,
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::PreparedConfinement;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod linux;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub use linux::PreparedConfinement;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::PreparedConfinement;

#[cfg(not(any(
    windows,
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
    target_os = "macos"
)))]
mod unsupported;
#[cfg(not(any(
    windows,
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
    target_os = "macos"
)))]
pub use unsupported::PreparedConfinement;

/// Reconciles the profile's Windows capability grants with the approved roots.
///
/// On Windows, revokes the stable capability ACE from any previously granted
/// root that is not in `approved_roots` and ensures the ACE is present on each
/// `write_roots` entry. On other platforms this is a no-op so the Linux and
/// macOS confinement paths are unchanged.
pub fn reconcile_write_roots(
    scope: &Path,
    approved_roots: &[PathBuf],
    write_roots: &[PathBuf],
) -> Result<(), ConfinementError> {
    #[cfg(windows)]
    {
        windows::reconcile_write_roots(scope, approved_roots, write_roots)
    }
    #[cfg(not(windows))]
    {
        let _ = (scope, approved_roots, write_roots);
        Ok(())
    }
}
