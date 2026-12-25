//! Persistent per-profile MCP route credentials.
//!
//! The three independent 43-byte base64url route tokens (Core, Desktop and the
//! Gemini combined surface) live in one private `mcp-routes.json` file under
//! the approved profile directory. Reading fails closed on any ownership,
//! mode, type, size or shape mismatch; a missing file is created once while
//! the caller holds the profile lease. Values are never logged or formatted.

use comgu_mcp_server::strict_json;
use std::fmt;
use std::fs;
use std::path::Path;

pub const ROUTE_TOKENS_FILE: &str = "mcp-routes.json";
const TOKEN_LEN: usize = 43;
const MAX_FILE_BYTES: usize = 1024;
const FORMAT_VERSION: u64 = 1;

#[derive(Clone, PartialEq, Eq)]
pub struct RouteTokens {
    core: String,
    desktop: String,
    gemini: String,
    gemini_scope: Option<String>,
}

impl fmt::Debug for RouteTokens {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RouteTokens([redacted])")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenFileError {
    Missing,
    Unsafe,
    Unavailable,
    Unsupported,
}

impl RouteTokens {
    pub fn core(&self) -> &str {
        &self.core
    }

    pub fn desktop(&self) -> &str {
        &self.desktop
    }

    pub fn gemini(&self) -> &str {
        &self.gemini
    }

    /// Read and validate the existing route token file. A missing file is
    /// reported separately from an unsafe one; neither is created here.
    pub fn load(profile: &Path) -> Result<Self, TokenFileError> {
        let bytes = read_private(&profile.join(ROUTE_TOKENS_FILE))?;
        parse(&bytes)
    }

    /// Return the existing valid tokens, or create one private file when it
    /// is missing. The caller must already hold the profile lease.
    pub fn load_or_create(profile: &Path) -> Result<Self, TokenFileError> {
        match Self::load(profile) {
            Ok(tokens) => Ok(tokens),
            Err(TokenFileError::Missing) => create(profile),
            Err(error) => Err(error),
        }
    }

    /// Bind the raw Gemini credential to the exact authorized grant. The old
    /// unbound token is never adopted by a new grant. Both the replacement
    /// token and its binding commit in one private atomic file; Core/Desktop
    /// route identities are preserved.
    pub(crate) fn for_grant(
        profile: &Path,
        scope: Option<[u8; 32]>,
    ) -> Result<Self, TokenFileError> {
        let mut tokens = Self::load_or_create(profile)?;
        let scope = scope.map(|digest| comgu_gemini_gateway::crypto::hex(&digest));
        if scope.is_some() && tokens.gemini_scope == scope {
            return Ok(tokens);
        }
        let new = random_token()?;
        if new == tokens.gemini || new == tokens.core || new == tokens.desktop {
            return Err(TokenFileError::Unavailable);
        }
        tokens.gemini = new;
        tokens.gemini_scope = scope;
        let mut body = serde_json::json!({"version": FORMAT_VERSION,
            "core":tokens.core,"desktop":tokens.desktop,"gemini":tokens.gemini});
        if let Some(binding) = &tokens.gemini_scope {
            body["geminiGrantScope"] = serde_json::json!(binding);
        }
        let path = profile.join(ROUTE_TOKENS_FILE);
        let body = serde_json::to_vec(&body).map_err(|_| TokenFileError::Unsafe)?;
        comgu_gemini_gateway::state::write_private_atomic(&path, &body)
            .map_err(|_| TokenFileError::Unavailable)?;
        // Confirm committed token and binding before any listener is started.
        if Self::load(profile)? != tokens {
            return Err(TokenFileError::Unavailable);
        }
        Ok(tokens)
    }
}

fn parse(bytes: &[u8]) -> Result<RouteTokens, TokenFileError> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(TokenFileError::Unsafe);
    }
    let value = strict_json::parse(bytes).map_err(|_| TokenFileError::Unsafe)?;
    let object = value.as_object().ok_or(TokenFileError::Unsafe)?;
    if object.len() != 4 && !(object.len() == 5 && object.contains_key("geminiGrantScope")) {
        return Err(TokenFileError::Unsafe);
    }
    let version = object
        .get("version")
        .and_then(|value| value.as_u64())
        .ok_or(TokenFileError::Unsafe)?;
    if version != FORMAT_VERSION {
        return Err(TokenFileError::Unsafe);
    }
    let core = token_field(object, "core")?;
    let desktop = token_field(object, "desktop")?;
    let gemini = token_field(object, "gemini")?;
    if core == desktop || core == gemini || desktop == gemini {
        return Err(TokenFileError::Unsafe);
    }
    let gemini_scope = match object.get("geminiGrantScope") {
        None => None,
        Some(value) => {
            let digest = value.as_str().ok_or(TokenFileError::Unsafe)?;
            if digest.len() != 64
                || !digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(TokenFileError::Unsafe);
            }
            Some(digest.to_owned())
        }
    };
    Ok(RouteTokens {
        core,
        desktop,
        gemini,
        gemini_scope,
    })
}

fn token_field(
    object: &serde_json::Map<String, serde_json::Value>,
    name: &str,
) -> Result<String, TokenFileError> {
    let token = object
        .get(name)
        .and_then(|value| value.as_str())
        .ok_or(TokenFileError::Unsafe)?;
    if token.len() != TOKEN_LEN
        || !token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(TokenFileError::Unsafe);
    }
    Ok(token.to_owned())
}

#[cfg(unix)]
fn read_private(path: &Path) -> Result<Vec<u8>, TokenFileError> {
    use rustix::fs::{FileType, Mode, OFlags, fstat, open};
    use rustix::io::Errno;
    use rustix::process::geteuid;
    use std::io::Read;
    let owner = geteuid().as_raw();
    let fd = open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .map_err(|error| match error {
        Errno::NOENT => TokenFileError::Missing,
        Errno::LOOP => TokenFileError::Unsafe,
        _ => TokenFileError::Unavailable,
    })?;
    let before = fstat(&fd).map_err(|_| TokenFileError::Unavailable)?;
    if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile
        || before.st_uid != owner
        || before.st_mode & 0o7777 != 0o600
        || before.st_nlink != 1
        || before.st_size <= 0
        || before.st_size > MAX_FILE_BYTES as i64
    {
        return Err(TokenFileError::Unsafe);
    }
    let mut file = fs::File::from(fd);
    let mut bytes = Vec::with_capacity(before.st_size as usize);
    Read::take(&mut file, MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| TokenFileError::Unavailable)?;
    let after = fstat(&file).map_err(|_| TokenFileError::Unavailable)?;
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
        return Err(TokenFileError::Unavailable);
    }
    if bytes.len() > MAX_FILE_BYTES {
        return Err(TokenFileError::Unsafe);
    }
    Ok(bytes)
}

#[cfg(windows)]
fn read_private(path: &Path) -> Result<Vec<u8>, TokenFileError> {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let meta = fs::symlink_metadata(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => TokenFileError::Missing,
        _ => TokenFileError::Unavailable,
    })?;
    if !meta.file_type().is_file()
        || meta.file_type().is_symlink()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || meta.len() == 0
        || meta.len() > MAX_FILE_BYTES as u64
    {
        return Err(TokenFileError::Unsafe);
    }
    let bytes = fs::read(path).map_err(|_| TokenFileError::Unavailable)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(TokenFileError::Unsafe);
    }
    Ok(bytes)
}

#[cfg(not(any(unix, windows)))]
fn read_private(_path: &Path) -> Result<Vec<u8>, TokenFileError> {
    Err(TokenFileError::Unsupported)
}

#[cfg(unix)]
fn create(profile: &Path) -> Result<RouteTokens, TokenFileError> {
    use rustix::fs::{FileType, Mode, OFlags, fstat, open};
    use rustix::io::Errno;
    use rustix::process::geteuid;
    use std::io::Write;
    let tokens = RouteTokens {
        core: random_token()?,
        desktop: random_token()?,
        gemini: random_token()?,
        gemini_scope: None,
    };
    if tokens.core == tokens.desktop
        || tokens.core == tokens.gemini
        || tokens.desktop == tokens.gemini
    {
        return Err(TokenFileError::Unavailable);
    }
    let body = format!(
        "{{\"version\":{FORMAT_VERSION},\"core\":\"{}\",\"desktop\":\"{}\",\"gemini\":\"{}\"}}\n",
        tokens.core, tokens.desktop, tokens.gemini
    );
    let path = profile.join(ROUTE_TOKENS_FILE);
    let fd = match open(
        &path,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    ) {
        Ok(fd) => fd,
        Err(Errno::EXIST) => return RouteTokens::load(profile),
        Err(_) => return Err(TokenFileError::Unavailable),
    };
    let mut file = fs::File::from(fd);
    if file.write_all(body.as_bytes()).is_err() || file.sync_all().is_err() {
        drop(file);
        let _ = fs::remove_file(&path);
        return Err(TokenFileError::Unavailable);
    }
    let stat = fstat(&file).map_err(|_| TokenFileError::Unavailable)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
        || stat.st_uid != geteuid().as_raw()
        || stat.st_mode & 0o7777 != 0o600
        || stat.st_nlink != 1
    {
        drop(file);
        let _ = fs::remove_file(&path);
        return Err(TokenFileError::Unsafe);
    }
    drop(file);
    RouteTokens::load(profile)
}

#[cfg(windows)]
fn create(profile: &Path) -> Result<RouteTokens, TokenFileError> {
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let tokens = RouteTokens {
        core: random_token()?,
        desktop: random_token()?,
        gemini: random_token()?,
        gemini_scope: None,
    };
    if tokens.core == tokens.desktop
        || tokens.core == tokens.gemini
        || tokens.desktop == tokens.gemini
    {
        return Err(TokenFileError::Unavailable);
    }
    let body = format!(
        "{{\"version\":{FORMAT_VERSION},\"core\":\"{}\",\"desktop\":\"{}\",\"gemini\":\"{}\"}}\n",
        tokens.core, tokens.desktop, tokens.gemini
    );
    let path = profile.join(ROUTE_TOKENS_FILE);
    let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return RouteTokens::load(profile);
        }
        Err(_) => return Err(TokenFileError::Unavailable),
    };
    if file.write_all(body.as_bytes()).is_err() || file.sync_all().is_err() {
        drop(file);
        let _ = fs::remove_file(&path);
        return Err(TokenFileError::Unavailable);
    }
    drop(file);
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(_) => return Err(TokenFileError::Unavailable),
    };
    if !meta.file_type().is_file()
        || meta.file_type().is_symlink()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || meta.len() != body.len() as u64
    {
        let _ = fs::remove_file(&path);
        return Err(TokenFileError::Unsafe);
    }
    RouteTokens::load(profile)
}

#[cfg(not(any(unix, windows)))]
fn create(_profile: &Path) -> Result<RouteTokens, TokenFileError> {
    Err(TokenFileError::Unsupported)
}

fn random_token() -> Result<String, TokenFileError> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| TokenFileError::Unavailable)?;
    Ok(encode_token(&bytes))
}

fn encode_token(bytes: &[u8; 32]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(TOKEN_LEN);
    let mut index = 0;
    while index + 3 <= bytes.len() {
        let first = bytes[index] as usize;
        let second = bytes[index + 1] as usize;
        let third = bytes[index + 2] as usize;
        out.push(ALPHABET[first >> 2] as char);
        out.push(ALPHABET[((first & 0x03) << 4) | (second >> 4)] as char);
        out.push(ALPHABET[((second & 0x0f) << 2) | (third >> 6)] as char);
        out.push(ALPHABET[third & 0x3f] as char);
        index += 3;
    }
    let remaining = &bytes[index..];
    if remaining.len() == 2 {
        let first = remaining[0] as usize;
        let second = remaining[1] as usize;
        out.push(ALPHABET[first >> 2] as char);
        out.push(ALPHABET[((first & 0x03) << 4) | (second >> 4)] as char);
        out.push(ALPHABET[(second & 0x0f) << 2] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CORE: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    const DESKTOP: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
    const GEMINI: &str = "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC";

    fn valid_body() -> Vec<u8> {
        format!(
            "{{\"version\":1,\"core\":\"{CORE}\",\"desktop\":\"{DESKTOP}\",\"gemini\":\"{GEMINI}\"}}\n"
        )
        .into_bytes()
    }

    fn scratch(label: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "comgu-core-runtime-tokens-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn parse_accepts_only_the_exact_three_token_shape() {
        let tokens = parse(&valid_body()).unwrap();
        assert_eq!(tokens.core(), CORE);
        assert_eq!(tokens.desktop(), DESKTOP);
        assert_eq!(tokens.gemini(), GEMINI);
        assert_eq!(format!("{tokens:?}"), "RouteTokens([redacted])");
        let bad = [
            b"not json".to_vec(),
            b"[]".to_vec(),
            format!(
                "{{\"version\":1,\"core\":\"{CORE}\",\"desktop\":\"{DESKTOP}\"}}\n"
            )
            .into_bytes(),
            format!(
                "{{\"version\":1,\"core\":\"{CORE}\",\"desktop\":\"{DESKTOP}\",\"gemini\":\"{GEMINI}\",\"extra\":\"x\"}}\n"
            )
            .into_bytes(),
            format!(
                "{{\"version\":2,\"core\":\"{CORE}\",\"desktop\":\"{DESKTOP}\",\"gemini\":\"{GEMINI}\"}}\n"
            )
            .into_bytes(),
            format!(
                "{{\"version\":1,\"core\":\"{CORE}\",\"desktop\":\"{CORE}\",\"gemini\":\"{GEMINI}\"}}\n"
            )
            .into_bytes(),
            format!(
                "{{\"version\":1,\"core\":\"{CORE}\",\"core\":\"{CORE}\",\"desktop\":\"{DESKTOP}\",\"gemini\":\"{GEMINI}\"}}\n"
            )
            .into_bytes(),
            format!(
                "{{\"version\":1,\"core\":\"{}\",\"desktop\":\"{DESKTOP}\",\"gemini\":\"{GEMINI}\"}}\n",
                "A".repeat(42)
            )
            .into_bytes(),
            format!(
                "{{\"version\":1,\"core\":\"{}!\",\"desktop\":\"{DESKTOP}\",\"gemini\":\"{GEMINI}\"}}\n",
                "A".repeat(42)
            )
            .into_bytes(),
        ];
        for body in bad {
            assert_eq!(
                parse(&body),
                Err(TokenFileError::Unsafe),
                "{:?}",
                String::from_utf8_lossy(&body)
            );
        }
    }

    #[test]
    fn parse_rejects_bodies_over_the_file_bound() {
        let mut oversized = valid_body();
        oversized.resize(MAX_FILE_BYTES + 1, b' ');
        assert_eq!(parse(&oversized), Err(TokenFileError::Unsafe));
        let mut exact = valid_body();
        exact.resize(MAX_FILE_BYTES, b' ');
        assert!(parse(&exact).is_ok());
    }

    #[test]
    fn encode_token_is_43_base64url_characters() {
        let token = encode_token(&[0xff; 32]);
        assert_eq!(token.len(), 43);
        assert!(
            token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        );
        let zero = encode_token(&[0; 32]);
        assert_eq!(zero.len(), 43);
        assert!(zero.bytes().all(|byte| byte == b'A'));
    }

    #[test]
    fn load_or_create_writes_one_private_file_and_reuses_it() {
        let profile = scratch("create");
        assert_eq!(
            RouteTokens::load(&profile).unwrap_err(),
            TokenFileError::Missing
        );
        let first = RouteTokens::load_or_create(&profile).unwrap();
        assert_eq!(first.core().len(), 43);
        assert_ne!(first.core(), first.desktop());
        assert_ne!(first.core(), first.gemini());
        assert_ne!(first.desktop(), first.gemini());
        let meta = fs::symlink_metadata(profile.join(ROUTE_TOKENS_FILE)).unwrap();
        assert!(meta.file_type().is_file());
        assert!(!meta.file_type().is_symlink());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(meta.permissions().mode() & 0o7777, 0o600);
        }
        let second = RouteTokens::load_or_create(&profile).unwrap();
        assert_eq!(first, second);
        let _ = fs::remove_dir_all(profile);
    }

    #[cfg(windows)]
    #[test]
    fn windows_load_refuses_corrupt_or_non_file_route_tokens() {
        let profile = scratch("windows-unsafe");
        let path = profile.join(ROUTE_TOKENS_FILE);
        fs::write(&path, valid_body()).unwrap();
        assert!(RouteTokens::load(&profile).is_ok());
        fs::write(&path, b"corrupt").unwrap();
        assert_eq!(
            RouteTokens::load(&profile).unwrap_err(),
            TokenFileError::Unsafe
        );
        assert_eq!(
            RouteTokens::load_or_create(&profile).unwrap_err(),
            TokenFileError::Unsafe
        );
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert_eq!(
            RouteTokens::load(&profile).unwrap_err(),
            TokenFileError::Unsafe
        );
        let _ = fs::remove_dir_all(profile);
    }

    #[cfg(unix)]
    #[test]
    fn load_refuses_unsafe_or_corrupt_files() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let profile = scratch("unsafe");
        let path = profile.join(ROUTE_TOKENS_FILE);
        fs::write(&path, valid_body()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(RouteTokens::load(&profile).is_ok());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            RouteTokens::load(&profile).unwrap_err(),
            TokenFileError::Unsafe
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let mut oversized = valid_body();
        oversized.resize(MAX_FILE_BYTES + 1, b' ');
        fs::write(&path, &oversized).unwrap();
        assert_eq!(
            RouteTokens::load(&profile).unwrap_err(),
            TokenFileError::Unsafe
        );
        fs::write(&path, b"corrupt").unwrap();
        assert_eq!(
            RouteTokens::load(&profile).unwrap_err(),
            TokenFileError::Unsafe
        );
        assert_eq!(
            RouteTokens::load_or_create(&profile).unwrap_err(),
            TokenFileError::Unsafe
        );
        fs::remove_file(&path).unwrap();
        let other = profile.join("other");
        fs::write(&other, valid_body()).unwrap();
        fs::set_permissions(&other, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&other, &path).unwrap();
        assert_eq!(
            RouteTokens::load(&profile).unwrap_err(),
            TokenFileError::Unsafe
        );
        let _ = fs::remove_dir_all(profile);
    }
}
