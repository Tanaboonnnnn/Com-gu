//! Explicit v5-only profile admission for the CLI.
//!
//! The CLI never discovers, creates or falls back to a default or legacy v4
//! location. A refused admission is final for that invocation.

use std::path::{Path, PathBuf};

#[cfg(unix)]
pub fn admit(path: &Path) -> Result<PathBuf, ()> {
    comgu_linux_location::admit_profile(path)
        .map(|admitted| admitted.path().to_path_buf())
        .map_err(|_| ())
}

/// Owner-start admission: admits an existing v5 profile or creates a missing
/// profile directory privately (0700) for a valid v5-only path.
#[cfg(unix)]
pub fn admit_or_create(path: &Path) -> Result<PathBuf, ()> {
    comgu_linux_location::admit_profile_or_create(path)
        .map(|admitted| admitted.path().to_path_buf())
        .map_err(|_| ())
}

#[cfg(windows)]
pub fn admit(path: &Path) -> Result<PathBuf, ()> {
    comgu_local_control::windows_client::admit_profile(path).map_err(|_| ())
}

#[cfg(not(any(unix, windows)))]
pub fn admit(_path: &Path) -> Result<PathBuf, ()> {
    Err(())
}
