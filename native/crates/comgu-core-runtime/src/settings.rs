//! Bounded, strictly validated v5 profile settings.
//!
//! `<profile>/settings.json` is the v5-owned settings source for approved
//! roots, connection enablement flags and the read-only switch. It never
//! carries credentials, tokens or keys and never imports v4 settings. A
//! missing file means an unconfigured profile (no roots, no connections,
//! read-write); a present file is validated strictly and any malformed,
//! oversized, unknown or invalid content refuses startup.

use crate::connections::{ConnectionConfig, ConnectionEnablement};
use comgu_files::valid_alias;
use comgu_mcp_server::strict_json;
use serde_json::Value;
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

pub const SETTINGS_FILE: &str = "settings.json";
pub const SETTINGS_VERSION: u64 = 1;
pub const MAX_SETTINGS_BYTES: usize = 256 * 1024;
pub const MAX_APPROVED_ROOTS: usize = 32;
pub const MAX_ROOT_PATH_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsError {
    Unsafe,
    TooLarge,
    Malformed,
    UnknownField,
    InvalidValue,
    InvalidRoot,
    Unavailable,
}

impl fmt::Display for SettingsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Unsafe => "the settings file is not a safe regular file",
            Self::TooLarge => "the settings file is too large",
            Self::Malformed => "the settings file is not valid JSON",
            Self::UnknownField => "the settings file contains an unknown field",
            Self::InvalidValue => "the settings file contains an invalid value",
            Self::InvalidRoot => "an approved root is invalid",
            Self::Unavailable => "the settings file could not be read",
        })
    }
}

impl std::error::Error for SettingsError {}

/// One canonical approved root directory under a validated lowercase alias.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovedRoot {
    pub alias: String,
    pub path: PathBuf,
}

/// Validated v5 profile settings. The default is an unconfigured profile.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub approved_roots: Vec<ApprovedRoot>,
    pub connections: ConnectionEnablement,
    pub read_only: bool,
}

impl Settings {
    /// Load `<profile>/settings.json`. A missing file is an unconfigured
    /// profile; any present file is validated strictly and fails closed.
    pub fn load(profile: &Path) -> Result<Self, SettingsError> {
        let Some(bytes) = read_bounded(&profile.join(SETTINGS_FILE))? else {
            return Ok(Self::default());
        };
        Self::parse(&bytes)
    }

    /// Approved roots as `(alias, canonical path)` pairs for the File engine.
    #[must_use]
    pub fn root_pairs(&self) -> Vec<(String, PathBuf)> {
        self.approved_roots
            .iter()
            .map(|root| (root.alias.clone(), root.path.clone()))
            .collect()
    }

    /// Connection configuration derived from the enablement flags.
    #[must_use]
    pub fn connection_config(&self) -> ConnectionConfig {
        ConnectionConfig::from_settings(self)
    }

    fn parse(bytes: &[u8]) -> Result<Self, SettingsError> {
        if bytes.len() > MAX_SETTINGS_BYTES {
            return Err(SettingsError::TooLarge);
        }
        let value = strict_json::parse(bytes).map_err(|_| SettingsError::Malformed)?;
        let object = value.as_object().ok_or(SettingsError::InvalidValue)?;
        if object.keys().any(|key| {
            !matches!(
                key.as_str(),
                "version" | "approved_roots" | "connections" | "read_only"
            )
        }) {
            return Err(SettingsError::UnknownField);
        }
        if object.get("version").and_then(Value::as_u64) != Some(SETTINGS_VERSION) {
            return Err(SettingsError::InvalidValue);
        }
        let roots_value = object
            .get("approved_roots")
            .ok_or(SettingsError::InvalidValue)?;
        let roots_array = roots_value.as_array().ok_or(SettingsError::InvalidValue)?;
        if roots_array.len() > MAX_APPROVED_ROOTS {
            return Err(SettingsError::InvalidRoot);
        }
        let mut approved_roots = Vec::with_capacity(roots_array.len());
        for entry in roots_array {
            let entry = entry.as_object().ok_or(SettingsError::InvalidRoot)?;
            if entry
                .keys()
                .any(|key| !matches!(key.as_str(), "alias" | "path"))
            {
                return Err(SettingsError::UnknownField);
            }
            let alias = entry
                .get("alias")
                .and_then(Value::as_str)
                .ok_or(SettingsError::InvalidRoot)?;
            let path = entry
                .get("path")
                .and_then(Value::as_str)
                .ok_or(SettingsError::InvalidRoot)?;
            approved_roots.push(validate_root(alias, path)?);
        }
        check_root_overlaps(&approved_roots)?;
        let connections_value = object
            .get("connections")
            .ok_or(SettingsError::InvalidValue)?;
        let connections_object = connections_value
            .as_object()
            .ok_or(SettingsError::InvalidValue)?;
        if connections_object.keys().any(|key| {
            !matches!(
                key.as_str(),
                "gemini_gateway" | "tailscale" | "zrok2" | "openai_tunnel"
            )
        }) {
            return Err(SettingsError::UnknownField);
        }
        let flag = |name: &str| -> Result<bool, SettingsError> {
            connections_object
                .get(name)
                .and_then(Value::as_bool)
                .ok_or(SettingsError::InvalidValue)
        };
        let connections = ConnectionEnablement {
            gemini_gateway: flag("gemini_gateway")?,
            tailscale: flag("tailscale")?,
            zrok2: flag("zrok2")?,
            openai_tunnel: flag("openai_tunnel")?,
        };
        let read_only = object
            .get("read_only")
            .and_then(Value::as_bool)
            .ok_or(SettingsError::InvalidValue)?;
        Ok(Self {
            approved_roots,
            connections,
            read_only,
        })
    }
}

fn validate_root(alias: &str, path: &str) -> Result<ApprovedRoot, SettingsError> {
    if !valid_alias(alias) {
        return Err(SettingsError::InvalidRoot);
    }
    if path.is_empty()
        || path.len() > MAX_ROOT_PATH_BYTES
        || path.chars().any(char::is_control)
        || path.starts_with(r"\\")
        || path.starts_with("//")
    {
        return Err(SettingsError::InvalidRoot);
    }
    let raw = Path::new(path);
    if !raw.is_absolute() {
        return Err(SettingsError::InvalidRoot);
    }
    let canonical = fs::canonicalize(raw).map_err(|_| SettingsError::InvalidRoot)?;
    let canonical = normalize_canonical(canonical)?;
    let meta = fs::metadata(&canonical).map_err(|_| SettingsError::InvalidRoot)?;
    if !meta.is_dir() || is_filesystem_root(&canonical) {
        return Err(SettingsError::InvalidRoot);
    }
    Ok(ApprovedRoot {
        alias: alias.to_owned(),
        path: canonical,
    })
}

#[cfg(windows)]
fn normalize_canonical(path: PathBuf) -> Result<PathBuf, SettingsError> {
    let text = path.to_string_lossy();
    if text.starts_with(r"\\?\UNC\") {
        return Err(SettingsError::InvalidRoot);
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        let stripped = PathBuf::from(rest);
        if stripped.to_string_lossy().starts_with(r"\\") {
            return Err(SettingsError::InvalidRoot);
        }
        return Ok(stripped);
    }
    if text.starts_with(r"\\") {
        return Err(SettingsError::InvalidRoot);
    }
    Ok(path)
}

#[cfg(not(windows))]
fn normalize_canonical(path: PathBuf) -> Result<PathBuf, SettingsError> {
    Ok(path)
}

fn is_filesystem_root(path: &Path) -> bool {
    #[cfg(windows)]
    {
        path.parent().is_none()
    }
    #[cfg(not(windows))]
    {
        path == Path::new("/")
    }
}

fn check_root_overlaps(roots: &[ApprovedRoot]) -> Result<(), SettingsError> {
    for (index, root) in roots.iter().enumerate() {
        for other in &roots[..index] {
            if root.alias.eq_ignore_ascii_case(&other.alias)
                || is_contained(&root.path, &other.path)
                || is_contained(&other.path, &root.path)
            {
                return Err(SettingsError::InvalidRoot);
            }
        }
    }
    Ok(())
}

fn is_contained(parent: &Path, child: &Path) -> bool {
    let mut parent_components = parent.components();
    let mut child_components = child.components();
    loop {
        match (parent_components.next(), child_components.next()) {
            (Some(left), Some(right)) => {
                if !component_eq(&left, &right) {
                    return false;
                }
            }
            (Some(_), None) => return false,
            (None, _) => return true,
        }
    }
}

fn component_eq(left: &Component<'_>, right: &Component<'_>) -> bool {
    #[cfg(windows)]
    {
        left.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

#[cfg(unix)]
fn read_bounded(path: &Path) -> Result<Option<Vec<u8>>, SettingsError> {
    use rustix::fs::{FileType, Mode, OFlags, fstat, open};
    use rustix::io::Errno;
    use rustix::process::geteuid;
    use std::io::Read;
    let owner = geteuid().as_raw();
    let fd = match open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(None),
        Err(Errno::LOOP) => return Err(SettingsError::Unsafe),
        Err(_) => return Err(SettingsError::Unavailable),
    };
    let before = fstat(&fd).map_err(|_| SettingsError::Unavailable)?;
    if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile
        || before.st_uid != owner
        || before.st_nlink != 1
    {
        return Err(SettingsError::Unsafe);
    }
    if before.st_size < 0 || before.st_size as u64 > MAX_SETTINGS_BYTES as u64 {
        return Err(SettingsError::TooLarge);
    }
    let mut file = fs::File::from(fd);
    let mut bytes = Vec::with_capacity(before.st_size as usize);
    Read::take(&mut file, MAX_SETTINGS_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| SettingsError::Unavailable)?;
    let after = fstat(&file).map_err(|_| SettingsError::Unavailable)?;
    if (
        before.st_dev,
        before.st_ino,
        before.st_size,
        before.st_mtime,
        before.st_mtime_nsec,
        before.st_ctime,
        before.st_ctime_nsec,
    ) != (
        after.st_dev,
        after.st_ino,
        after.st_size,
        after.st_mtime,
        after.st_mtime_nsec,
        after.st_ctime,
        after.st_ctime_nsec,
    ) {
        return Err(SettingsError::Unavailable);
    }
    if bytes.len() > MAX_SETTINGS_BYTES {
        return Err(SettingsError::TooLarge);
    }
    Ok(Some(bytes))
}

#[cfg(windows)]
fn read_bounded(path: &Path) -> Result<Option<Vec<u8>>, SettingsError> {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(SettingsError::Unavailable),
    };
    if !meta.file_type().is_file()
        || meta.file_type().is_symlink()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(SettingsError::Unsafe);
    }
    if meta.len() > MAX_SETTINGS_BYTES as u64 {
        return Err(SettingsError::TooLarge);
    }
    let bytes = fs::read(path).map_err(|_| SettingsError::Unavailable)?;
    if bytes.len() > MAX_SETTINGS_BYTES {
        return Err(SettingsError::TooLarge);
    }
    Ok(Some(bytes))
}

#[cfg(not(any(unix, windows)))]
fn read_bounded(_path: &Path) -> Result<Option<Vec<u8>>, SettingsError> {
    Err(SettingsError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "comgu-settings-{label}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn dir(&self, rel: &str) -> PathBuf {
            let path = self.0.join(rel);
            fs::create_dir_all(&path).unwrap();
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn canonical(path: &Path) -> PathBuf {
        let canonical = fs::canonicalize(path).unwrap();
        #[cfg(windows)]
        {
            let text = canonical.to_string_lossy();
            if let Some(rest) = text.strip_prefix(r"\\?\") {
                return PathBuf::from(rest);
            }
        }
        canonical
    }

    fn valid_json(roots: &[(&str, &Path)], flags: [bool; 4], read_only: bool) -> Vec<u8> {
        let roots: Vec<String> = roots
            .iter()
            .map(|(alias, path)| {
                format!(
                    "{{\"alias\":{},\"path\":{}}}",
                    serde_json::to_string(alias).unwrap(),
                    serde_json::to_string(path.to_string_lossy().as_ref()).unwrap()
                )
            })
            .collect();
        format!(
            "{{\"version\":1,\"approved_roots\":[{}],\"connections\":{{\"gemini_gateway\":{},\"tailscale\":{},\"zrok2\":{},\"openai_tunnel\":{}}},\"read_only\":{}}}",
            roots.join(","),
            flags[0], flags[1], flags[2], flags[3], read_only
        )
        .into_bytes()
    }

    #[test]
    fn missing_file_is_an_unconfigured_profile() {
        let scratch = Scratch::new("missing");
        assert_eq!(Settings::load(&scratch.0), Ok(Settings::default()));
    }

    #[test]
    fn valid_settings_parse_and_canonicalize_roots() {
        let scratch = Scratch::new("valid");
        let root = scratch.dir("root");
        scratch.dir("root/sub");
        let other = scratch.dir("root/other");
        let spelling = root.join("sub").join("..").join("other");
        let bytes = valid_json(&[("project", &spelling)], [true, false, true, false], true);
        let settings = Settings::parse(&bytes).unwrap();
        assert_eq!(
            settings.approved_roots,
            vec![ApprovedRoot {
                alias: "project".to_owned(),
                path: canonical(&other),
            }]
        );
        assert_eq!(
            settings.connections,
            ConnectionEnablement {
                gemini_gateway: true,
                tailscale: false,
                zrok2: true,
                openai_tunnel: false,
            }
        );
        assert!(settings.read_only);
        assert_eq!(
            settings.root_pairs(),
            vec![("project".to_owned(), canonical(&other))]
        );
    }

    #[test]
    fn malformed_duplicate_and_unknown_fields_are_refused() {
        let scratch = Scratch::new("shape");
        let root = scratch.dir("root");
        assert_eq!(Settings::parse(b"{"), Err(SettingsError::Malformed));
        assert_eq!(Settings::parse(b""), Err(SettingsError::Malformed));
        assert_eq!(
            Settings::parse(b"{\"version\":1,\"version\":1}"),
            Err(SettingsError::Malformed)
        );
        let valid =
            String::from_utf8(valid_json(&[("project", &root)], [false; 4], false)).unwrap();
        let unknown = valid.replace("\"read_only\":false", "\"read_only\":false,\"extra\":true");
        assert_eq!(
            Settings::parse(unknown.as_bytes()),
            Err(SettingsError::UnknownField)
        );
        let unknown_connection = valid.replace(
            "\"openai_tunnel\":false",
            "\"openai_tunnel\":false,\"cloudflared\":true",
        );
        assert_eq!(
            Settings::parse(unknown_connection.as_bytes()),
            Err(SettingsError::UnknownField)
        );
        let unknown_root = valid.replace(
            "\"alias\":\"project\"",
            "\"alias\":\"project\",\"enabled\":true",
        );
        assert_eq!(
            Settings::parse(unknown_root.as_bytes()),
            Err(SettingsError::UnknownField)
        );
        let secret_top = valid.replace(
            "\"read_only\":false",
            "\"read_only\":false,\"api_key\":\"sk-test\"",
        );
        assert_eq!(
            Settings::parse(secret_top.as_bytes()),
            Err(SettingsError::UnknownField)
        );
        let secret_connection = valid.replace(
            "\"openai_tunnel\":false",
            "\"openai_tunnel\":false,\"api_key\":\"sk-test\"",
        );
        assert_eq!(
            Settings::parse(secret_connection.as_bytes()),
            Err(SettingsError::UnknownField)
        );
        let missing = valid.replace(",\"read_only\":false", "");
        assert_eq!(
            Settings::parse(missing.as_bytes()),
            Err(SettingsError::InvalidValue)
        );
        let wrong_type = valid.replace("\"read_only\":false", "\"read_only\":\"no\"");
        assert_eq!(
            Settings::parse(wrong_type.as_bytes()),
            Err(SettingsError::InvalidValue)
        );
        let wrong_flag = valid.replace("\"tailscale\":false", "\"tailscale\":1");
        assert_eq!(
            Settings::parse(wrong_flag.as_bytes()),
            Err(SettingsError::InvalidValue)
        );
        let version = valid.replace("\"version\":1", "\"version\":2");
        assert_eq!(
            Settings::parse(version.as_bytes()),
            Err(SettingsError::InvalidValue)
        );
        let float_version = valid.replace("\"version\":1", "\"version\":1.0");
        assert_eq!(
            Settings::parse(float_version.as_bytes()),
            Err(SettingsError::InvalidValue)
        );
        let not_object = b"[]";
        assert_eq!(
            Settings::parse(not_object),
            Err(SettingsError::InvalidValue)
        );
    }

    #[test]
    fn invalid_roots_are_refused() {
        let scratch = Scratch::new("roots");
        let root = scratch.dir("root");
        let child = scratch.dir("root/child");
        let file = scratch.0.join("file.txt");
        fs::write(&file, b"x").unwrap();
        let too_many: Vec<PathBuf> = (0..=MAX_APPROVED_ROOTS)
            .map(|index| scratch.dir(&format!("many/{index}")))
            .collect();
        let too_many_roots: Vec<String> = too_many
            .iter()
            .enumerate()
            .map(|(index, path)| {
                format!(
                    "{{\"alias\":\"root{index}\",\"path\":{}}}",
                    serde_json::to_string(path.to_string_lossy().as_ref()).unwrap()
                )
            })
            .collect();
        let too_many_json = format!(
            "{{\"version\":1,\"approved_roots\":[{}],\"connections\":{{\"gemini_gateway\":false,\"tailscale\":false,\"zrok2\":false,\"openai_tunnel\":false}},\"read_only\":false}}",
            too_many_roots.join(",")
        );
        let cases: Vec<Vec<u8>> = vec![
            valid_json(
                &[("project", Path::new("relative/path"))],
                [false; 4],
                false,
            ),
            valid_json(
                &[("project", Path::new(r"\\server\share"))],
                [false; 4],
                false,
            ),
            valid_json(
                &[("project", Path::new("//server/share"))],
                [false; 4],
                false,
            ),
            valid_json(&[("project", Path::new("/"))], [false; 4], false),
            valid_json(
                &[("project", &scratch.0.join("missing"))],
                [false; 4],
                false,
            ),
            valid_json(&[("project", &file)], [false; 4], false),
            valid_json(&[("Bad Alias", &root)], [false; 4], false),
            valid_json(&[("skills", &root)], [false; 4], false),
            valid_json(
                &[("project", &root), ("project", &child)],
                [false; 4],
                false,
            ),
            valid_json(&[("project", &root), ("other", &root)], [false; 4], false),
            valid_json(&[("project", &root), ("other", &child)], [false; 4], false),
            valid_json(&[("project", &child), ("other", &root)], [false; 4], false),
            too_many_json.into_bytes(),
        ];
        for bytes in cases {
            assert_eq!(
                Settings::parse(&bytes),
                Err(SettingsError::InvalidRoot),
                "{}",
                String::from_utf8_lossy(&bytes)
            );
        }
        let long_path = format!("/{}", "a".repeat(MAX_ROOT_PATH_BYTES));
        let long = valid_json(&[("project", Path::new(&long_path))], [false; 4], false);
        assert_eq!(Settings::parse(&long), Err(SettingsError::InvalidRoot));
        let control = valid_json(&[("project", Path::new("/tmp/a\nb"))], [false; 4], false);
        assert_eq!(Settings::parse(&control), Err(SettingsError::InvalidRoot));
        #[cfg(windows)]
        {
            let drive_root = Path::new(r"C:\");
            let bytes = valid_json(&[("project", drive_root)], [false; 4], false);
            assert_eq!(Settings::parse(&bytes), Err(SettingsError::InvalidRoot));
        }
    }

    #[test]
    fn oversized_input_is_refused() {
        let bytes = vec![b' '; MAX_SETTINGS_BYTES + 1];
        assert_eq!(Settings::parse(&bytes), Err(SettingsError::TooLarge));
        let scratch = Scratch::new("oversized");
        fs::write(scratch.0.join(SETTINGS_FILE), &bytes).unwrap();
        assert_eq!(Settings::load(&scratch.0), Err(SettingsError::TooLarge));
    }

    #[test]
    fn unsafe_file_shapes_are_refused() {
        let scratch = Scratch::new("unsafe");
        fs::create_dir(scratch.0.join(SETTINGS_FILE)).unwrap();
        assert_eq!(Settings::load(&scratch.0), Err(SettingsError::Unsafe));
        #[cfg(unix)]
        {
            let target = scratch.0.join("target.json");
            fs::write(&target, valid_json(&[], [false; 4], false)).unwrap();
            let profile = scratch.dir("profile");
            std::os::unix::fs::symlink(&target, profile.join(SETTINGS_FILE)).unwrap();
            assert_eq!(Settings::load(&profile), Err(SettingsError::Unsafe));
        }
    }

    #[test]
    fn connection_config_maps_enablement_flags() {
        let scratch = Scratch::new("connections");
        let root = scratch.dir("root");
        let disabled = Settings::parse(&valid_json(&[], [false; 4], false)).unwrap();
        let config = disabled.connection_config();
        assert!(config.gateway.is_none());
        assert!(config.tailscale.is_none());
        assert!(config.zrok.is_none());
        assert!(config.openai.is_none());
        assert_eq!(
            config.effective_enablement(),
            ConnectionEnablement::default()
        );

        let enabled =
            Settings::parse(&valid_json(&[("project", &root)], [true; 4], false)).unwrap();
        let config = enabled.connection_config();
        assert!(config.gateway.is_some());
        assert!(config.tailscale.is_none());
        assert!(config.zrok.is_none());
        assert!(config.openai.is_none());
        assert_eq!(
            config.effective_enablement(),
            ConnectionEnablement {
                gemini_gateway: true,
                tailscale: true,
                zrok2: true,
                openai_tunnel: true,
            }
        );
    }
}
