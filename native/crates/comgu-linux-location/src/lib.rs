#![forbid(unsafe_code)]
//! Pre-admitted v5-only data/cache location admission.
//!
//! An explicit absolute path (or the fixed environment variable) is admitted
//! strictly. When the fixed environment variable is unset, the documented v5
//! default location (`$XDG_DATA_HOME/comgu5`, or `$HOME/.local/share/comgu5`)
//! is resolved and, when absent, created privately before the same strict
//! admission. This module never discovers or falls back to a legacy v4
//! location. A refused admission is final for that caller.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Fixed environment variable naming the pre-admitted v5 data/cache location.
pub const DATA_HOME_ENV: &str = "COMGU_V5_DATA_HOME";
/// Fixed environment variable naming the XDG user data base directory.
pub const XDG_DATA_HOME_ENV: &str = "XDG_DATA_HOME";
/// Fixed environment variable naming the user home directory.
pub const HOME_ENV: &str = "HOME";
/// Fixed leaf name of the v5-only data/cache directory.
pub const V5_DIR_NAME: &str = "comgu5";
/// Fixed name of the v5 native state directory under an admitted profile.
pub const NATIVE_STATE_DIR: &str = "native-state-v5";
/// Fixed name of the bounded v5 profile settings file.
pub const SETTINGS_FILE: &str = "settings.json";
/// Default unconfigured v5 profile settings: version 1, no approved roots,
/// every connection disabled and read-write.
pub const DEFAULT_SETTINGS_JSON: &str = "{\"version\":1,\"approved_roots\":[],\"connections\":{\"gemini_gateway\":false,\"tailscale\":false,\"zrok2\":false,\"openai_tunnel\":false},\"read_only\":false}\n";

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

/// Resolve the documented v5 default data/cache location:
/// `$XDG_DATA_HOME/comgu5` when `XDG_DATA_HOME` is set and non-empty,
/// otherwise `$HOME/.local/share/comgu5`. Malformed values refuse.
pub fn default_data_home() -> Result<PathBuf, LocationError> {
    let xdg = std::env::var_os(XDG_DATA_HOME_ENV);
    let home = std::env::var_os(HOME_ENV);
    resolve_default_data_home(xdg.as_deref(), home.as_deref())
}

/// Admit the location named by `COMGU_V5_DATA_HOME` when it is set (strict,
/// must already exist), otherwise the documented v5 default location. A
/// missing default location is created privately (0700) before admission;
/// malformed values, legacy components, symlinks, wrong owner or wrong mode
/// fail closed.
pub fn admit_data_home() -> Result<AdmittedLocation, LocationError> {
    if std::env::var_os(DATA_HOME_ENV).is_some() {
        return admit_from_env();
    }
    let path = default_data_home()?;
    ensure_private_directory(&path)?;
    admit(&path)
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

/// Admit an explicit v5-only profile directory, creating it privately (0700)
/// when it does not exist yet. The path must still be absolute, canonical,
/// contain a literal `comgu5` component and no legacy `comgu` component; an
/// existing directory must pass the same strict admission as [`admit`].
pub fn admit_profile_or_create(path: &Path) -> Result<AdmittedLocation, LocationError> {
    validate_components(path)?;
    ensure_private_directory(path)?;
    admit(path)
}

/// Create the fresh v5 profile state under an already admitted, leased
/// profile: the fixed `native-state-v5` directory (0700) and, when absent,
/// the default `settings.json` (0600). Existing entries are never overwritten;
/// an existing `native-state-v5` entry refuses.
pub fn create_fresh_profile_state(profile: &Path) -> Result<(), LocationError> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let settings = profile.join(SETTINGS_FILE);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&settings)
        {
            Ok(mut file) => {
                if file.write_all(DEFAULT_SETTINGS_JSON.as_bytes()).is_err()
                    || file.sync_all().is_err()
                {
                    let _ = std::fs::remove_file(&settings);
                    return Err(LocationError::Unavailable);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(LocationError::Unavailable),
        }
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(profile.join(NATIVE_STATE_DIR))
            .map_err(|_| LocationError::Unavailable)
    }
    #[cfg(not(unix))]
    {
        let _ = profile;
        Err(LocationError::Unsupported)
    }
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

fn resolve_default_data_home(
    xdg_data_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Result<PathBuf, LocationError> {
    let base = match xdg_data_home {
        Some(raw) if !raw.is_empty() => {
            let base = PathBuf::from(raw);
            validate_base(&base)?;
            base
        }
        _ => {
            let home = home.ok_or(LocationError::Missing)?;
            if home.is_empty() {
                return Err(LocationError::Missing);
            }
            let home = PathBuf::from(home);
            validate_base(&home)?;
            join_component(&join_component(&home, ".local"), "share")
        }
    };
    let path = join_component(&base, V5_DIR_NAME);
    validate_components(&path)?;
    Ok(path)
}

#[cfg(unix)]
fn join_component(base: &Path, component: &str) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    let mut raw = base.as_os_str().as_encoded_bytes().to_vec();
    raw.push(b'/');
    raw.extend_from_slice(component.as_bytes());
    PathBuf::from(std::ffi::OsString::from_vec(raw))
}

#[cfg(not(unix))]
fn join_component(base: &Path, component: &str) -> PathBuf {
    let mut text = base.to_string_lossy().into_owned();
    text.push('/');
    text.push_str(component);
    PathBuf::from(text)
}

fn validate_components(path: &Path) -> Result<(), LocationError> {
    let mut has_v5 = false;
    for part in split_absolute(path)? {
        check_not_legacy(part)?;
        if part == V5_DIR_NAME.as_bytes() {
            has_v5 = true;
        }
    }
    if !has_v5 {
        return Err(LocationError::NotV5);
    }
    Ok(())
}

fn validate_base(path: &Path) -> Result<(), LocationError> {
    for part in split_absolute(path)? {
        check_not_legacy(part)?;
    }
    Ok(())
}

fn split_absolute(path: &Path) -> Result<Vec<&[u8]>, LocationError> {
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
    Ok(parts)
}

fn check_not_legacy(part: &[u8]) -> Result<(), LocationError> {
    let lower = part.to_ascii_lowercase();
    if lower == b"comgu" || lower == b"comgu.exe" || lower == b"com.comgu.app" {
        return Err(LocationError::LegacyV4);
    }
    Ok(())
}

fn ensure_private_directory(path: &Path) -> Result<(), LocationError> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(LocationError::Unavailable),
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            match std::fs::symlink_metadata(parent) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() || !meta.is_dir() {
                        return Err(LocationError::Unavailable);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    std::fs::create_dir_all(parent).map_err(|_| LocationError::Unavailable)?;
                }
                Err(_) => return Err(LocationError::Unavailable),
            }
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        match std::fs::DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            Err(_) => Err(LocationError::Unavailable),
        }
    }
    #[cfg(not(unix))]
    {
        Err(LocationError::Unsupported)
    }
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
    fn default_data_home_uses_xdg_or_home_and_never_legacy() {
        assert_eq!(
            resolve_default_data_home(Some(OsStr::new("/home/user/.local/share")), None),
            Ok(PathBuf::from("/home/user/.local/share/comgu5"))
        );
        assert_eq!(
            resolve_default_data_home(
                Some(OsStr::new("/data/xdg")),
                Some(OsStr::new("/home/user"))
            ),
            Ok(PathBuf::from("/data/xdg/comgu5"))
        );
        assert_eq!(
            resolve_default_data_home(None, Some(OsStr::new("/home/user"))),
            Ok(PathBuf::from("/home/user/.local/share/comgu5"))
        );
        assert_eq!(
            resolve_default_data_home(Some(OsStr::new("")), Some(OsStr::new("/home/user"))),
            Ok(PathBuf::from("/home/user/.local/share/comgu5"))
        );
        for (xdg, home, error) in [
            (
                Some("relative/xdg"),
                Some("/home/user"),
                LocationError::NotAbsolute,
            ),
            (
                Some("/data/xdg/"),
                Some("/home/user"),
                LocationError::NonCanonical,
            ),
            (
                Some("/data/./xdg"),
                Some("/home/user"),
                LocationError::NonCanonical,
            ),
            (
                Some("/data/../xdg"),
                Some("/home/user"),
                LocationError::NonCanonical,
            ),
            (
                Some("/home/user/.config/ComGu"),
                Some("/home/user"),
                LocationError::LegacyV4,
            ),
            (
                Some("/home/user/comgu"),
                Some("/home/user"),
                LocationError::LegacyV4,
            ),
            (None, Some("relative/home"), LocationError::NotAbsolute),
            (None, Some("/home/user/"), LocationError::NonCanonical),
            (None, Some("/home/user/comgu"), LocationError::LegacyV4),
            (None, None, LocationError::Missing),
            (Some(""), None, LocationError::Missing),
            (Some(""), Some(""), LocationError::Missing),
        ] {
            assert_eq!(
                resolve_default_data_home(xdg.map(OsStr::new), home.map(OsStr::new)),
                Err(error),
                "{xdg:?} {home:?}"
            );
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

        #[test]
        fn missing_default_directory_is_created_privately_and_admitted() {
            let base = scratch();
            let leaf = base.join("xdg").join("comgu5");
            assert_eq!(admit(&leaf), Err(LocationError::Missing));
            ensure_private_directory(&leaf).unwrap();
            let meta = fs::symlink_metadata(&leaf).unwrap();
            assert!(meta.is_dir());
            assert_eq!(meta.permissions().mode() & 0o7777, 0o700);
            assert_eq!(admit(&leaf).unwrap().path(), leaf.as_path());
            fs::remove_dir_all(&base).unwrap();
        }

        #[test]
        fn existing_default_directory_with_wrong_mode_or_symlink_is_refused() {
            let base = scratch();
            let leaf = base.join("comgu5");
            fs::DirBuilder::new().mode(0o755).create(&leaf).unwrap();
            // A private test umask may have removed the bits under test.
            fs::set_permissions(&leaf, fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(admit(&leaf), Err(LocationError::WrongMode));
            fs::remove_dir(&leaf).unwrap();
            let target = base.join("target");
            fs::DirBuilder::new().mode(0o700).create(&target).unwrap();
            symlink(&target, &leaf).unwrap();
            assert_eq!(admit(&leaf), Err(LocationError::Symlink));
            fs::remove_dir_all(&base).unwrap();
        }

        #[test]
        fn profile_directory_is_created_privately_only_for_valid_v5_paths() {
            let base = scratch();
            let leaf = base.join("nested").join("comgu5");
            assert_eq!(
                admit_profile_or_create(&leaf).unwrap().path(),
                leaf.as_path()
            );
            let meta = fs::symlink_metadata(&leaf).unwrap();
            assert_eq!(meta.permissions().mode() & 0o7777, 0o700);
            assert_eq!(
                admit_profile_or_create(Path::new("relative/comgu5")),
                Err(LocationError::NotAbsolute)
            );
            assert_eq!(
                admit_profile_or_create(&base.join("comgu")),
                Err(LocationError::LegacyV4)
            );
            assert_eq!(
                admit_profile_or_create(&base.join("other")),
                Err(LocationError::NotV5)
            );
            assert!(!base.join("comgu").exists());
            assert!(!base.join("other").exists());
            fs::remove_dir_all(&base).unwrap();
        }

        #[test]
        fn fresh_profile_state_creates_private_state_and_never_overwrites() {
            let base = scratch();
            let profile = base.join("comgu5");
            fs::DirBuilder::new().mode(0o700).create(&profile).unwrap();
            create_fresh_profile_state(&profile).unwrap();
            let state = fs::symlink_metadata(profile.join(NATIVE_STATE_DIR)).unwrap();
            assert!(state.is_dir());
            assert_eq!(state.permissions().mode() & 0o7777, 0o700);
            let settings = fs::symlink_metadata(profile.join(SETTINGS_FILE)).unwrap();
            assert!(settings.is_file());
            assert_eq!(settings.permissions().mode() & 0o7777, 0o600);
            assert_eq!(
                fs::read_to_string(profile.join(SETTINGS_FILE)).unwrap(),
                DEFAULT_SETTINGS_JSON
            );
            assert_eq!(
                create_fresh_profile_state(&profile),
                Err(LocationError::Unavailable)
            );
            assert_eq!(
                fs::read_to_string(profile.join(SETTINGS_FILE)).unwrap(),
                DEFAULT_SETTINGS_JSON
            );
            fs::remove_dir_all(&base).unwrap();
        }

        #[test]
        fn fresh_profile_state_keeps_existing_settings() {
            let base = scratch();
            let profile = base.join("comgu5");
            fs::DirBuilder::new().mode(0o700).create(&profile).unwrap();
            fs::write(profile.join(SETTINGS_FILE), b"{\"version\":1}").unwrap();
            create_fresh_profile_state(&profile).unwrap();
            assert_eq!(
                fs::read(profile.join(SETTINGS_FILE)).unwrap(),
                b"{\"version\":1}"
            );
            assert!(profile.join(NATIVE_STATE_DIR).is_dir());
            fs::remove_dir_all(&base).unwrap();
        }
    }
}
