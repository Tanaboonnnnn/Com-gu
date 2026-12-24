//! Private control token file handling for one admitted v5 profile.
//!
//! The token is the shared 64-hex-character secret between the Core owner and
//! local clients. Reading never follows a symlink and fails closed on any
//! ownership, mode, type or content mismatch. Creating a missing token is a
//! mutable operation and must only happen while the caller holds the profile
//! lease.

use crate::Challenge;
use std::fmt;
use std::path::Path;

pub const TOKEN_NAME: &str = "control.token";
const TOKEN_LEN: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TokenError {
    Missing,
    Unsafe,
    Unavailable,
    Unsupported,
}

pub struct ControlToken(String);

impl ControlToken {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn challenge(&self) -> Result<Challenge, TokenError> {
        Challenge::from_verified_profile(&self.0).map_err(|_| TokenError::Unsafe)
    }
}

impl fmt::Debug for ControlToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ControlToken(..)")
    }
}

/// Read and validate the existing private token file. A missing token is
/// reported separately from an unsafe one; neither is created here.
pub fn read_token(profile: &Path) -> Result<ControlToken, TokenError> {
    imp::read_token(profile)
}

/// Return the existing valid token, or create one when it is missing. The
/// caller must already hold the profile lease before calling this.
pub fn ensure_token(profile: &Path) -> Result<ControlToken, TokenError> {
    imp::ensure_token(profile)
}

fn parse_token(bytes: &[u8]) -> Result<ControlToken, TokenError> {
    let text = std::str::from_utf8(bytes).map_err(|_| TokenError::Unsafe)?;
    let text = text.strip_suffix('\n').unwrap_or(text);
    if text.len() != TOKEN_LEN || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(TokenError::Unsafe);
    }
    Ok(ControlToken(text.to_owned()))
}

#[cfg(unix)]
mod imp {
    use super::*;
    use rustix::fs::{FileType, Mode, OFlags, fstat, open};
    use rustix::io::Errno;
    use rustix::process::geteuid;
    use std::fs::File;
    use std::io::{Read, Write};

    pub(super) fn read_token(profile: &Path) -> Result<ControlToken, TokenError> {
        let owner = geteuid().as_raw();
        let fd = open(
            profile.join(TOKEN_NAME),
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|error| match error {
            Errno::NOENT => TokenError::Missing,
            Errno::LOOP => TokenError::Unsafe,
            _ => TokenError::Unavailable,
        })?;
        let before = fstat(&fd).map_err(|_| TokenError::Unavailable)?;
        if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile
            || before.st_uid != owner
            || before.st_mode & 0o7777 != 0o600
            || before.st_nlink != 1
            || !(TOKEN_LEN as i64..=TOKEN_LEN as i64 + 1).contains(&before.st_size)
        {
            return Err(TokenError::Unsafe);
        }
        let mut file = File::from(fd);
        let mut bytes = Vec::with_capacity(TOKEN_LEN + 1);
        Read::take(&mut file, TOKEN_LEN as u64 + 2)
            .read_to_end(&mut bytes)
            .map_err(|_| TokenError::Unavailable)?;
        let after = fstat(&file).map_err(|_| TokenError::Unavailable)?;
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
            return Err(TokenError::Unavailable);
        }
        parse_token(&bytes)
    }

    pub(super) fn ensure_token(profile: &Path) -> Result<ControlToken, TokenError> {
        match read_token(profile) {
            Ok(token) => return Ok(token),
            Err(TokenError::Missing) => {}
            Err(error) => return Err(error),
        }
        let secret = random_secret()?;
        let path = profile.join(TOKEN_NAME);
        let fd = match open(
            &path,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        ) {
            Ok(fd) => fd,
            Err(Errno::EXIST) => return read_token(profile),
            Err(_) => return Err(TokenError::Unavailable),
        };
        let mut file = File::from(fd);
        let mut line = secret;
        line.push('\n');
        if file.write_all(line.as_bytes()).is_err() {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(TokenError::Unavailable);
        }
        let stat = fstat(&file).map_err(|_| TokenError::Unavailable)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
            || stat.st_uid != geteuid().as_raw()
            || stat.st_mode & 0o7777 != 0o600
            || stat.st_nlink != 1
        {
            return Err(TokenError::Unsafe);
        }
        drop(file);
        read_token(profile)
    }

    fn random_secret() -> Result<String, TokenError> {
        let mut bytes = [0_u8; 32];
        let mut source = File::open("/dev/urandom").map_err(|_| TokenError::Unavailable)?;
        source
            .read_exact(&mut bytes)
            .map_err(|_| TokenError::Unavailable)?;
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut secret = String::with_capacity(TOKEN_LEN);
        for byte in bytes {
            secret.push(HEX[(byte >> 4) as usize] as char);
            secret.push(HEX[(byte & 15) as usize] as char);
        }
        Ok(secret)
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

    pub(super) fn read_token(profile: &Path) -> Result<ControlToken, TokenError> {
        let path = profile.join(TOKEN_NAME);
        let meta = fs::symlink_metadata(&path).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => TokenError::Missing,
            _ => TokenError::Unavailable,
        })?;
        if !meta.file_type().is_file()
            || meta.file_type().is_symlink()
            || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || !(TOKEN_LEN as u64..=TOKEN_LEN as u64 + 1).contains(&meta.len())
        {
            return Err(TokenError::Unsafe);
        }
        let bytes = fs::read(&path).map_err(|_| TokenError::Unavailable)?;
        if bytes.len() > TOKEN_LEN + 1 {
            return Err(TokenError::Unsafe);
        }
        parse_token(&bytes)
    }

    pub(super) fn ensure_token(profile: &Path) -> Result<ControlToken, TokenError> {
        match read_token(profile) {
            Ok(token) => return Ok(token),
            Err(TokenError::Missing) => {}
            Err(error) => return Err(error),
        }
        let secret = random_secret()?;
        let path = profile.join(TOKEN_NAME);
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return read_token(profile);
            }
            Err(_) => return Err(TokenError::Unavailable),
        };
        let mut line = secret;
        line.push('\n');
        if file.write_all(line.as_bytes()).is_err() {
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(TokenError::Unavailable);
        }
        drop(file);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(_) => return Err(TokenError::Unavailable),
        };
        if !meta.file_type().is_file()
            || meta.file_type().is_symlink()
            || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || meta.len() != line.len() as u64
        {
            let _ = fs::remove_file(&path);
            return Err(TokenError::Unsafe);
        }
        read_token(profile)
    }

    fn random_secret() -> Result<String, TokenError> {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|_| TokenError::Unavailable)?;
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut secret = String::with_capacity(TOKEN_LEN);
        for byte in bytes {
            secret.push(HEX[(byte >> 4) as usize] as char);
            secret.push(HEX[(byte & 15) as usize] as char);
        }
        Ok(secret)
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    use super::*;

    pub(super) fn read_token(_profile: &Path) -> Result<ControlToken, TokenError> {
        Err(TokenError::Unsupported)
    }

    pub(super) fn ensure_token(_profile: &Path) -> Result<ControlToken, TokenError> {
        Err(TokenError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "comgu5-token-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            }
            #[cfg(not(unix))]
            {
                fs::create_dir_all(&path).unwrap();
            }
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn missing_and_malformed_tokens_are_separate_refusals() {
        let scratch = Scratch::new();
        assert_eq!(read_token(&scratch.0).unwrap_err(), TokenError::Missing);
        for bad in ["", "abc", &"z".repeat(64), &"a".repeat(63)] {
            fs::write(scratch.0.join(TOKEN_NAME), bad).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(
                    scratch.0.join(TOKEN_NAME),
                    fs::Permissions::from_mode(0o600),
                )
                .unwrap();
            }
            assert_eq!(read_token(&scratch.0).unwrap_err(), TokenError::Unsafe);
        }
    }

    #[cfg(unix)]
    #[test]
    fn unix_token_requires_private_owned_regular_file_and_never_follows_links() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let scratch = Scratch::new();
        let path = scratch.0.join(TOKEN_NAME);
        fs::write(&path, format!("{TOKEN}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read_token(&scratch.0).unwrap().as_str(), TOKEN);
        fs::write(&path, TOKEN).unwrap();
        assert_eq!(read_token(&scratch.0).unwrap().as_str(), TOKEN);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(read_token(&scratch.0).unwrap_err(), TokenError::Unsafe);
        fs::remove_file(&path).unwrap();
        let other = scratch.0.join("other");
        fs::write(&other, format!("{TOKEN}\n")).unwrap();
        fs::set_permissions(&other, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&other, &path).unwrap();
        assert_eq!(read_token(&scratch.0).unwrap_err(), TokenError::Unsafe);
    }

    #[cfg(unix)]
    #[test]
    fn unix_ensure_creates_a_private_token_once_and_refuses_invalid_existing() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new();
        let created = ensure_token(&scratch.0).unwrap();
        assert_eq!(created.as_str().len(), 64);
        assert!(
            created
                .as_str()
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        );
        let meta = fs::symlink_metadata(scratch.0.join(TOKEN_NAME)).unwrap();
        assert_eq!(meta.permissions().mode() & 0o7777, 0o600);
        assert_eq!(ensure_token(&scratch.0).unwrap().as_str(), created.as_str());
        fs::write(scratch.0.join(TOKEN_NAME), "not-a-token").unwrap();
        fs::set_permissions(
            scratch.0.join(TOKEN_NAME),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        assert_eq!(ensure_token(&scratch.0).unwrap_err(), TokenError::Unsafe);
        assert_eq!(
            fs::read_to_string(scratch.0.join(TOKEN_NAME)).unwrap(),
            "not-a-token"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_token_accepts_only_regular_hex_files() {
        let scratch = Scratch::new();
        let path = scratch.0.join(TOKEN_NAME);
        fs::write(&path, format!("{TOKEN}\n")).unwrap();
        assert_eq!(read_token(&scratch.0).unwrap().as_str(), TOKEN);
        fs::write(&path, TOKEN).unwrap();
        assert_eq!(read_token(&scratch.0).unwrap().as_str(), TOKEN);
        fs::write(&path, format!("{TOKEN}\n\n")).unwrap();
        assert_eq!(read_token(&scratch.0).unwrap_err(), TokenError::Unsafe);
    }

    #[cfg(windows)]
    #[test]
    fn windows_ensure_creates_a_private_token_once_and_refuses_invalid_existing() {
        let scratch = Scratch::new();
        let created = ensure_token(&scratch.0).unwrap();
        assert_eq!(created.as_str().len(), 64);
        assert!(
            created
                .as_str()
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        );
        let meta = fs::symlink_metadata(scratch.0.join(TOKEN_NAME)).unwrap();
        assert!(meta.file_type().is_file());
        assert!(!meta.file_type().is_symlink());
        assert_eq!(meta.len(), 65);
        assert_eq!(ensure_token(&scratch.0).unwrap().as_str(), created.as_str());
        fs::write(scratch.0.join(TOKEN_NAME), "not-a-token").unwrap();
        assert_eq!(ensure_token(&scratch.0).unwrap_err(), TokenError::Unsafe);
        assert_eq!(
            fs::read_to_string(scratch.0.join(TOKEN_NAME)).unwrap(),
            "not-a-token"
        );
    }
}
