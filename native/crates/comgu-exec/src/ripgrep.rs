//! Bundled ripgrep discovery (v4 `src/main/ripgrep.ts` parity).
//!
//! The app ships ripgrep beside its resources and puts that directory first on
//! the child PATH. `locate_bundled_ripgrep` looks only at packaged/staged
//! locations next to the running executable; `locate_ripgrep` falls back to an
//! existing installation on the inherited PATH.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub fn ripgrep_executable_name() -> &'static str {
    if cfg!(windows) { "rg.exe" } else { "rg" }
}

fn is_executable_file(candidate: &Path) -> bool {
    let Ok(metadata) = fs::metadata(candidate) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    true
}

fn path_candidate() -> Option<PathBuf> {
    let file_name = ripgrep_executable_name();
    let raw_path = if cfg!(windows) {
        env::var("PATH")
            .or_else(|_| env::var("Path"))
            .unwrap_or_default()
    } else {
        env::var("PATH").unwrap_or_default()
    };
    let separator = if cfg!(windows) { ';' } else { ':' };
    for raw in raw_path.split(separator) {
        let dir = raw.trim().trim_matches('"');
        if dir.is_empty() {
            continue;
        }
        let candidate = Path::new(dir).join(file_name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Locate only the packaged or locally staged ripgrep.
pub fn locate_bundled_ripgrep() -> Option<PathBuf> {
    let file_name = ripgrep_executable_name();
    let exe = env::current_exe().ok()?;
    let dir = exe.parent()?;
    let candidates = [
        dir.join("resources").join("rg").join(file_name),
        dir.join("rg").join(file_name),
        dir.join("..").join("resources").join("rg").join(file_name),
        dir.join("..")
            .join("..")
            .join("resources")
            .join("rg")
            .join(file_name),
        dir.join("..")
            .join("..")
            .join("..")
            .join("resources")
            .join("rg")
            .join(file_name),
    ];
    candidates
        .into_iter()
        .find(|candidate| is_executable_file(candidate))
}

/// Locate the bundled ripgrep first, then an existing user installation as a fallback.
pub fn locate_ripgrep() -> Option<PathBuf> {
    locate_bundled_ripgrep().or_else(path_candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executable_name_matches_the_platform() {
        if cfg!(windows) {
            assert_eq!(ripgrep_executable_name(), "rg.exe");
        } else {
            assert_eq!(ripgrep_executable_name(), "rg");
        }
    }
}
