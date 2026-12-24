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
