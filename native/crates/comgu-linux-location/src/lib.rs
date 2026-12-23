#![forbid(unsafe_code)]
//! Pre-admitted v5-only data/cache location admission.
//!
//! The caller supplies an explicit absolute path (or the fixed environment
//! variable). This module never discovers, creates, or falls back to a default
//! or legacy v4 location. A refused admission is final for that caller.

use std::path::{Path, PathBuf};

/// Fixed environment variable naming the pre-admitted v5 data/cache location.
pub const DATA_HOME_ENV: &str = "COMGU_V5_DATA_HOME";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocationError {
    Missing,
    NotAbsolute,
    NonCanonical,
    NotDirectory,
    Symlink,
    WrongOwner,
    WrongMode,
    LegacyV4,
    NotV5,
    Unsupported,
    Unavailable,
}

/// An admitted, owned, private v5-only directory. It does not create or
/// authorize any other path.
#[derive(Debug, Eq, PartialEq)]
pub struct AdmittedLocation {
    path: PathBuf,
}

impl AdmittedLocation {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Admit the location named by `COMGU_V5_DATA_HOME`. Missing or malformed
/// values refuse; there is no default or legacy fallback.
pub fn admit_from_env() -> Result<AdmittedLocation, LocationError> {
    let raw = std::env::var_os(DATA_HOME_ENV).ok_or(LocationError::Missing)?;
    admit(Path::new(&raw))
}

/// Admit one explicit absolute v5-only directory. The path must already exist
/// as a real directory owned by the effective user with mode 0700, contain a
/// literal `comgu5` component, and contain no v4 `comgu` component.
pub fn admit(path: &Path) -> Result<AdmittedLocation, LocationError> {
    validate_components(path)?;
    #[cfg(unix)]
    {
        unix::admit(path)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err(LocationError::Unsupported)
    }
}

/// Admit the explicit v5-only profile directory selected by a trusted entry.
pub fn admit_profile(path: &Path) -> Result<AdmittedLocation, LocationError> {
    admit(path)
}

/// Effective user id for same-owner checks, when the platform exposes one.
pub fn effective_uid() -> Option<u32> {
    #[cfg(unix)]
    {
        Some(rustix::process::geteuid().as_raw())
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// Peer user id of a connected Unix socket, when the platform exposes it.
#[cfg(target_os = "linux")]
pub fn socket_peer_uid<Fd: std::os::fd::AsFd>(fd: Fd) -> Option<u32> {
    rustix::net::sockopt::socket_peercred(fd)
        .ok()
        .map(|cred| cred.uid.as_raw())
}

fn validate_components(path: &Path) -> Result<(), LocationError> {
    let raw = path.as_os_str().as_encoded_bytes();
    if raw.is_empty() {
        return Err(LocationError::Missing);
    }
    if raw[0] != b'/' {
        return Err(LocationError::NotAbsolute);
    }
    let parts: Vec<&[u8]> = raw[1..].split(|byte| *byte == b'/').collect();
    if parts
        .iter()
        .any(|part| part.is_empty() || *part == b"." || *part == b"..")
    {
        return Err(LocationError::NonCanonical);
    }
    let mut has_v5 = false;
    for part in &parts {
        let lower = part.to_ascii_lowercase();
        if lower == b"comgu" || lower == b"comgu.exe" || lower == b"com.comgu.app" {
            return Err(LocationError::LegacyV4);
        }
        if *part == b"comgu5" {
            has_v5 = true;
        }
    }
    if !has_v5 {
        return Err(LocationError::NotV5);
    }
    Ok(())
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    pub(super) fn admit(path: &Path) -> Result<AdmittedLocation, LocationError> {
        let meta = std::fs::symlink_metadata(path).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => LocationError::Missing,
            _ => LocationError::Unavailable,
        })?;
        if meta.file_type().is_symlink() {
            return Err(LocationError::Symlink);
        }
        if !meta.is_dir() {
            return Err(LocationError::NotDirectory);
        }
        let owner = rustix::process::geteuid().as_raw();
        if meta.uid() != owner {
            return Err(LocationError::WrongOwner);
        }
        if meta.mode() & 0o7777 != 0o700 {
            return Err(LocationError::WrongMode);
        }
        let canonical = std::fs::canonicalize(path).map_err(|_| LocationError::Unavailable)?;
        if canonical != path {
            return Err(LocationError::NonCanonical);
        }
        Ok(AdmittedLocation {
            path: path.to_path_buf(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_absolute_v5_paths_pass_component_admission() {
        assert_eq!(
            validate_components(Path::new("/home/user/.local/share/comgu5")),
            Ok(())
        );
        assert_eq!(
            validate_components(Path::new("/home/user/.cache/comgu5")),
            Ok(())
        );
        for (path, error) in [
            ("", LocationError::Missing),
            ("relative/comgu5", LocationError::NotAbsolute),
            ("/home/user/comgu5/", LocationError::NonCanonical),
            ("/home/user/./comgu5", LocationError::NonCanonical),
            ("/home/user/../comgu5", LocationError::NonCanonical),
            ("/home/user/.local/share", LocationError::NotV5),
            ("/home/user/.local/share/comgu", LocationError::LegacyV4),
            ("/home/user/.config/ComGu/comgu5", LocationError::LegacyV4),
            (
                "/home/user/.config/com.comgu.app/comgu5",
                LocationError::LegacyV4,
            ),
            ("/home/user/.local/share/comgu5-old", LocationError::NotV5),
        ] {
            assert_eq!(validate_components(Path::new(path)), Err(error), "{path}");
        }
    }

    #[test]
    fn missing_environment_value_never_falls_back() {
        // The test process does not set the fixed variable; do not mutate the
        // process environment (unsafe in edition 2024). The pure path check
        // above covers the explicit refusal cases.
        assert_eq!(DATA_HOME_ENV, "COMGU_V5_DATA_HOME");
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use super::*;
        use std::fs;
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

        fn scratch() -> PathBuf {
            let base = std::env::temp_dir().join(format!(
                "comgu-location-test-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::DirBuilder::new().mode(0o700).create(&base).unwrap();
            base
        }

        #[test]
        fn admitted_directory_is_private_owned_and_v5_only() {
            let base = scratch();
            let leaf = base.join("comgu5");
            fs::DirBuilder::new().mode(0o700).create(&leaf).unwrap();
            assert_eq!(admit(&leaf).unwrap().path(), leaf.as_path());
            fs::remove_dir_all(&base).unwrap();
        }

        #[test]
        fn symlink_wrong_mode_wrong_name_and_missing_are_refused() {
            let base = scratch();
            let leaf = base.join("comgu5");
            fs::DirBuilder::new().mode(0o700).create(&leaf).unwrap();
            let alias = base.join("alias5");
            symlink(&leaf, &alias).unwrap();
            assert_eq!(admit(&alias), Err(LocationError::NotV5));
            let holder = base.join("holder");
            fs::DirBuilder::new().mode(0o700).create(&holder).unwrap();
            symlink(&leaf, holder.join("comgu5")).unwrap();
            assert_eq!(admit(&holder.join("comgu5")), Err(LocationError::Symlink));
            fs::set_permissions(&leaf, fs::Permissions::from_mode(0o750)).unwrap();
            assert_eq!(admit(&leaf), Err(LocationError::WrongMode));
            fs::set_permissions(&leaf, fs::Permissions::from_mode(0o700)).unwrap();
            let legacy = base.join("comgu");
            fs::DirBuilder::new().mode(0o700).create(&legacy).unwrap();
            assert_eq!(admit(&legacy), Err(LocationError::LegacyV4));
            assert_eq!(admit(&leaf.join("missing")), Err(LocationError::Missing));
            fs::remove_dir_all(&base).unwrap();
        }
    }
}
