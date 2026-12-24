//! Shared Windows local-control client helpers: profile admission, token read
//! and deterministic pipe name.
//!
//! Self-contained (std only) so the Windows desktop app can include this exact
//! file and apply the same admission and token rules as the CLI.

use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const TOKEN_LEN: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClientError {
    Refused,
}

/// Admit one explicit absolute v5-only profile directory. The path must
/// already exist as a real, non-reparse directory with a literal `comgu5`
/// component or the fixed `ComGu5NativeState` state directory and no legacy
/// `comgu` component.
pub fn admit_profile(path: &Path) -> Result<PathBuf, ClientError> {
    validate_components(path)?;
    let canonical = fs::canonicalize(path).map_err(|_| ClientError::Refused)?;
    let canonical_text = strip_verbatim(&canonical);
    let input_text = strip_verbatim(path).replace('/', "\\");
    if canonical_text.to_lowercase() != input_text.to_lowercase() {
        return Err(ClientError::Refused);
    }
    let meta = fs::symlink_metadata(path).map_err(|_| ClientError::Refused)?;
    if !meta.file_type().is_dir()
        || meta.file_type().is_symlink()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(ClientError::Refused);
    }
    Ok(PathBuf::from(canonical_text))
}

/// Read the existing private control token. A missing, malformed, linked or
/// reparse token file is refused; nothing is created here.
pub fn read_token(profile: &Path) -> Result<String, ClientError> {
    let path = profile.join("control.token");
    let meta = fs::symlink_metadata(&path).map_err(|_| ClientError::Refused)?;
    if !meta.file_type().is_file()
        || meta.file_type().is_symlink()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || !(TOKEN_LEN as u64..=TOKEN_LEN as u64 + 1).contains(&meta.len())
    {
        return Err(ClientError::Refused);
    }
    let bytes = fs::read(&path).map_err(|_| ClientError::Refused)?;
    if bytes.len() > TOKEN_LEN + 1 {
        return Err(ClientError::Refused);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| ClientError::Refused)?;
    let text = text.strip_suffix('\n').unwrap_or(text);
    if text.len() != TOKEN_LEN || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ClientError::Refused);
    }
    Ok(text.to_owned())
}

/// Deterministic local pipe name for one profile path. The name is not a
/// credential; the 64-hex token authenticates every frame.
pub fn pipe_name(profile: &Path) -> String {
    let canonical = fs::canonicalize(profile).unwrap_or_else(|_| profile.to_path_buf());
    let text = canonical
        .to_string_lossy()
        .replace('/', "\\")
        .to_lowercase();
    let hash = fnv1a_128(text.as_bytes());
    let hex = format!("{hash:032x}");
    format!(r"\\.\pipe\comgu5-{}", &hex[..24])
}

fn fnv1a_128(bytes: &[u8]) -> u128 {
    const OFFSET: u128 = 0x6c62272e07bb014262b821756295c58d;
    const PRIME: u128 = 0x0000000001000000000000000000013b;
    let mut hash = OFFSET;
    for &byte in bytes {
        hash ^= u128::from(byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

fn validate_components(path: &Path) -> Result<(), ClientError> {
    let raw = path.as_os_str().to_string_lossy();
    if raw.is_empty() || raw.ends_with('\\') || raw.ends_with('/') {
        return Err(ClientError::Refused);
    }
    if raw
        .replace('/', "\\")
        .split('\\')
        .any(|part| part == "." || part == "..")
    {
        return Err(ClientError::Refused);
    }
    let mut components = path.components();
    if !matches!(components.next(), Some(Component::Prefix(_))) {
        return Err(ClientError::Refused);
    }
    if !matches!(components.next(), Some(Component::RootDir)) {
        return Err(ClientError::Refused);
    }
    let mut has_v5 = false;
    for component in components {
        let Component::Normal(part) = component else {
            return Err(ClientError::Refused);
        };
        let lower = part.to_string_lossy().to_ascii_lowercase();
        if lower == "comgu" || lower == "comgu.exe" || lower == "com.comgu.app" {
            return Err(ClientError::Refused);
        }
        if lower == "comgu5" || lower == "comgu5nativestate" {
            has_v5 = true;
        }
    }
    if !has_v5 {
        return Err(ClientError::Refused);
    }
    Ok(())
}

fn strip_verbatim(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        text.into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let base =
                fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
            let path = base.join(format!(
                "comgu5-winclient-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn only_explicit_absolute_v5_paths_pass_component_admission() {
        assert!(validate_components(Path::new(r"C:\Users\user\AppData\Local\comgu5")).is_ok());
        assert!(validate_components(Path::new(r"\\?\C:\Users\user\comgu5")).is_ok());
        assert!(
            validate_components(Path::new(r"C:\Users\user\AppData\Local\ComGu5NativeState"))
                .is_ok()
        );
        assert!(
            validate_components(Path::new(r"C:\Users\user\AppData\Local\comgu5nativestate"))
                .is_ok()
        );
        for bad in [
            r"",
            r"relative\comgu5",
            r"C:\Users\user\comgu5\",
            r"C:\Users\user\.\comgu5",
            r"C:\Users\user\..\comgu5",
            r"C:\Users\user\comgu5-old",
            r"C:\Users\user\ComGu5NativeState-old",
            r"C:\Users\user\comgu",
            r"C:\Users\user\comgu\comgu5",
            r"C:\Users\user\comgu\ComGu5NativeState",
            r"C:\Users\user\com.comgu.app\comgu5",
            r"C:comgu5",
        ] {
            assert!(validate_components(Path::new(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn token_accepts_only_regular_hex_files() {
        let scratch = Scratch::new();
        let path = scratch.0.join("control.token");
        assert!(read_token(&scratch.0).is_err());
        fs::write(&path, format!("{TOKEN}\n")).unwrap();
        assert_eq!(read_token(&scratch.0).unwrap(), TOKEN);
        fs::write(&path, TOKEN).unwrap();
        assert_eq!(read_token(&scratch.0).unwrap(), TOKEN);
        fs::write(&path, format!("{TOKEN}\n\n")).unwrap();
        assert!(read_token(&scratch.0).is_err());
        fs::write(&path, "z".repeat(64)).unwrap();
        assert!(read_token(&scratch.0).is_err());
    }

    #[test]
    fn pipe_name_is_deterministic_and_path_specific() {
        let first = Scratch::new();
        let second = Scratch::new();
        let name = pipe_name(&first.0);
        assert!(name.starts_with(r"\\.\pipe\comgu5-"));
        assert_eq!(name.len(), r"\\.\pipe\comgu5-".len() + 24);
        assert_eq!(name, pipe_name(&first.0));
        assert_ne!(name, pipe_name(&second.0));
    }
}
