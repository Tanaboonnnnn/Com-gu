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

#[cfg(windows)]
pub fn admit(path: &Path) -> Result<PathBuf, ()> {
    windows::admit(path)
}

#[cfg(not(any(unix, windows)))]
pub fn admit(_path: &Path) -> Result<PathBuf, ()> {
    Err(())
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::fs;
    use std::os::windows::fs::MetadataExt;
    use std::path::Component;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

    pub(super) fn admit(path: &Path) -> Result<PathBuf, ()> {
        validate_components(path)?;
        let canonical = fs::canonicalize(path).map_err(|_| ())?;
        let canonical_text = strip_verbatim(&canonical);
        let input_text = strip_verbatim(path).replace('/', "\\");
        if canonical_text.to_lowercase() != input_text.to_lowercase() {
            return Err(());
        }
        let meta = fs::symlink_metadata(path).map_err(|_| ())?;
        if !meta.file_type().is_dir()
            || meta.file_type().is_symlink()
            || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            return Err(());
        }
        Ok(PathBuf::from(canonical_text))
    }

    fn validate_components(path: &Path) -> Result<(), ()> {
        let raw = path.as_os_str().to_string_lossy();
        if raw.is_empty() || raw.ends_with('\\') || raw.ends_with('/') {
            return Err(());
        }
        if raw
            .replace('/', "\\")
            .split('\\')
            .any(|part| part == "." || part == "..")
        {
            return Err(());
        }
        let mut components = path.components();
        if !matches!(components.next(), Some(Component::Prefix(_))) {
            return Err(());
        }
        if !matches!(components.next(), Some(Component::RootDir)) {
            return Err(());
        }
        let mut has_v5 = false;
        for component in components {
            let Component::Normal(part) = component else {
                return Err(());
            };
            let lower = part.to_string_lossy().to_ascii_lowercase();
            if lower == "comgu" || lower == "comgu.exe" || lower == "com.comgu.app" {
                return Err(());
            }
            if lower == "comgu5" {
                has_v5 = true;
            }
        }
        if !has_v5 {
            return Err(());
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

        #[test]
        fn only_explicit_absolute_v5_paths_pass_component_admission() {
            assert!(validate_components(Path::new(r"C:\Users\user\AppData\Local\comgu5")).is_ok());
            assert!(validate_components(Path::new(r"\\?\C:\Users\user\comgu5")).is_ok());
            for bad in [
                r"",
                r"relative\comgu5",
                r"C:\Users\user\comgu5\",
                r"C:\Users\user\.\comgu5",
                r"C:\Users\user\..\comgu5",
                r"C:\Users\user\comgu5-old",
                r"C:\Users\user\comgu",
                r"C:\Users\user\comgu\comgu5",
                r"C:\Users\user\com.comgu.app\comgu5",
                r"C:comgu5",
            ] {
                assert!(validate_components(Path::new(bad)).is_err(), "{bad}");
            }
        }
    }
}
