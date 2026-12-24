#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use comgu_files::{ApprovedRoots, FileError, RootAuthority, RootSnapshot};

pub struct Scratch {
    pub path: PathBuf,
}

impl Scratch {
    pub fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = match std::env::var_os("COMGU_TEST_TMP") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => std::env::temp_dir(),
        };
        fs::create_dir_all(&base).unwrap();
        let path = base.join(format!(
            "comgu-files-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self { path }
    }

    pub fn dir(&self, rel: &str) -> PathBuf {
        let path = self.path.join(rel);
        fs::create_dir_all(&path).unwrap();
        path
    }

    pub fn file(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, bytes).unwrap();
        path
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.path.join(rel)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub fn approved_root(alias: &str, root: &Path) -> Arc<ApprovedRoots> {
    let roots = Arc::new(ApprovedRoots::new());
    roots.add_root(alias, root).unwrap();
    roots
}

pub fn native(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub fn assert_no_physical_leak(error: &FileError, root: &Path) {
    let text = format!("{error} {error:?}");
    let raw = root.to_string_lossy().into_owned();
    assert!(
        !text.contains(&raw),
        "error leaked physical root {raw:?}: {text}"
    );
    if let Ok(canonical) = fs::canonicalize(root) {
        let canonical = canonical.to_string_lossy().into_owned();
        assert!(
            !text.contains(&canonical),
            "error leaked canonical root {canonical:?}: {text}"
        );
        let stripped = canonical.strip_prefix(r"\\?\").unwrap_or(&canonical);
        assert!(
            !text.contains(stripped),
            "error leaked canonical root {stripped:?}: {text}"
        );
    }
}

pub struct FlipAuthority {
    pub inner: Arc<ApprovedRoots>,
    pub alias: String,
    pub calls: AtomicUsize,
    pub disable_on: usize,
}

impl FlipAuthority {
    pub fn new(inner: Arc<ApprovedRoots>, alias: &str, disable_on: usize) -> Self {
        Self {
            inner,
            alias: alias.to_owned(),
            calls: AtomicUsize::new(0),
            disable_on,
        }
    }
}

impl RootAuthority for FlipAuthority {
    fn snapshot(&self) -> RootSnapshot {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if call == self.disable_on {
            self.inner.set_enabled(&self.alias, false);
        }
        self.inner.snapshot()
    }
}

#[cfg(unix)]
pub fn create_dir_link(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[cfg(windows)]
pub fn create_dir_link(target: &Path, link: &Path) -> bool {
    if std::os::windows::fs::symlink_dir(target, link).is_ok() {
        return true;
    }
    let script = format!(
        "New-Item -ItemType Junction -Path '{}' -Target '{}' | Out-Null",
        link.to_string_lossy().replace('\'', "''"),
        target.to_string_lossy().replace('\'', "''")
    );
    std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
        && fs::symlink_metadata(link).is_ok()
}

#[cfg(not(any(unix, windows)))]
pub fn create_dir_link(_target: &Path, _link: &Path) -> bool {
    false
}

#[cfg(unix)]
pub fn create_file_link(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[cfg(windows)]
pub fn create_file_link(target: &Path, link: &Path) -> bool {
    std::os::windows::fs::symlink_file(target, link).is_ok()
}

#[cfg(not(any(unix, windows)))]
pub fn create_file_link(_target: &Path, _link: &Path) -> bool {
    false
}

pub fn hex(input: &str) -> Vec<u8> {
    input
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}
