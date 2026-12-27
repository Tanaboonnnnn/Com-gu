//! Bounded, secret-free lifecycle log under the profile directory.
//!
//! Each line is `<epoch_ms> <event> [detail]` with control characters
//! replaced and both fields truncated. The file is private (`0600` on Unix),
//! never follows a symlink, and is truncated to a rotation marker before it
//! could exceed the configured limit. Logging is best effort: a refused or
//! unavailable log file never fails the Core.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const LOG_FILE_NAME: &str = "core.log";
pub const DEFAULT_LOG_LIMIT_BYTES: usize = 64 * 1024;
const MIN_LOG_LIMIT_BYTES: usize = 1024;
const MAX_LOG_LIMIT_BYTES: usize = 1024 * 1024;
const MAX_EVENT_BYTES: usize = 48;
const MAX_DETAIL_BYTES: usize = 160;

#[derive(Clone)]
pub struct BoundedLog {
    observations: comgu_mcp_server::OwnerObservations,
    path: PathBuf,
    limit: usize,
}

impl BoundedLog {
    pub fn open(profile: &Path, limit: usize) -> Self {
        let limit = limit.clamp(MIN_LOG_LIMIT_BYTES, MAX_LOG_LIMIT_BYTES);
        let path = profile.join(LOG_FILE_NAME);
        let log = Self {
            path,
            limit,
            observations: Default::default(),
        };
        let _ = log.prepare();
        log
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    pub fn observations(&self) -> &comgu_mcp_server::OwnerObservations {
        &self.observations
    }

    pub fn event(&self, event: &str, detail: &str) {
        // Only fixed classifications and allow-listed operation names enter the feed.
        // Paths, credentials, dialog/log text and untrusted provider lines never do.
        let failed = matches!(
            event,
            "gateway_refused"
                | "connection_cleanup_unconfirmed"
                | "zrok_startup_proof_unavailable"
                | "zrok_owner_observation_unavailable"
                | "gemini_pairing_revoked"
        ) || detail.starts_with("state=refused ")
            || detail == "state=cleanup_unconfirmed";
        self.observations.observe_runtime(event, failed);
        let _ = self.try_event(event, detail);
    }

    fn prepare(&self) -> std::io::Result<()> {
        let file = open_private_append(&self.path)?;
        if file.metadata()?.len() > self.limit as u64 {
            file.set_len(0)?;
        }
        Ok(())
    }

    fn try_event(&self, event: &str, detail: &str) -> std::io::Result<()> {
        let line = format_line(event, detail);
        let mut file = open_private_append(&self.path)?;
        file.seek(SeekFrom::End(0))?;
        let len = file.metadata()?.len();
        if len.saturating_add(line.len() as u64) > self.limit as u64 {
            file.set_len(0)?;
            file.seek(SeekFrom::Start(0))?;
            let marker = format_line("log_rotated", "");
            file.write_all(marker.as_bytes())?;
        }
        file.write_all(line.as_bytes())?;
        file.flush()
    }
}

fn format_line(event: &str, detail: &str) -> String {
    let event = sanitize(event, MAX_EVENT_BYTES);
    let detail = sanitize(detail, MAX_DETAIL_BYTES);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    if detail.is_empty() {
        format!("{now} {event}\n")
    } else {
        format!("{now} {event} {detail}\n")
    }
}

fn sanitize(input: &str, max: usize) -> String {
    let mut out = String::new();
    for character in input.chars() {
        let character = if character.is_control() {
            ' '
        } else {
            character
        };
        if out.len() + character.len_utf8() > max {
            break;
        }
        out.push(character);
    }
    out
}

#[cfg(unix)]
fn open_private_append(path: &Path) -> std::io::Result<File> {
    use rustix::fs::{FileType, Mode, OFlags, fstat, open};
    use rustix::process::geteuid;
    let fd = open(
        path,
        OFlags::WRONLY | OFlags::APPEND | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .map_err(|_| std::io::Error::other("log open refused"))?;
    let stat = fstat(&fd).map_err(|_| std::io::Error::other("log stat refused"))?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
        || stat.st_uid != geteuid().as_raw()
        || stat.st_mode & 0o7777 != 0o600
        || stat.st_nlink != 1
    {
        return Err(std::io::Error::other("log file is not private"));
    }
    Ok(File::from(fd))
}

#[cfg(windows)]
fn open_private_append(path: &Path) -> std::io::Result<File> {
    use std::fs::OpenOptions;
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && (!meta.file_type().is_file()
            || meta.file_type().is_symlink()
            || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    {
        return Err(std::io::Error::other("log file is not private"));
    }
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)
}

#[cfg(not(any(unix, windows)))]
fn open_private_append(_path: &Path) -> std::io::Result<File> {
    Err(std::io::Error::other("log unsupported"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn scratch(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "comgu-core-runtime-log-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn lines_are_sanitized_and_bounded() {
        let line = format_line("event\nwith\tcontrol", &"x".repeat(500));
        assert!(line.ends_with('\n'));
        assert!(!line.contains('\n') || line.matches('\n').count() == 1);
        assert!(!line.contains('\t'));
        assert!(line.len() <= MAX_EVENT_BYTES + MAX_DETAIL_BYTES + 32);
    }

    #[test]
    fn log_file_stays_within_its_limit_and_rotates() {
        let profile = scratch("rotate");
        let log = BoundedLog::open(&profile, 1024);
        for index in 0..200 {
            log.event("test_event", &format!("index={index} {}", "y".repeat(80)));
        }
        let bytes = fs::read(log.path()).unwrap();
        assert!(bytes.len() <= 1024, "log grew to {}", bytes.len());
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("log_rotated"));
        assert!(text.contains("test_event"));
        let _ = fs::remove_dir_all(profile);
    }

    #[test]
    fn log_limit_is_clamped_to_the_supported_range() {
        let profile = scratch("clamp");
        assert_eq!(BoundedLog::open(&profile, 0).limit(), MIN_LOG_LIMIT_BYTES);
        assert_eq!(
            BoundedLog::open(&profile, usize::MAX).limit(),
            MAX_LOG_LIMIT_BYTES
        );
        assert_eq!(
            BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES).limit(),
            DEFAULT_LOG_LIMIT_BYTES
        );
        let _ = fs::remove_dir_all(profile);
    }

    #[cfg(unix)]
    #[test]
    fn log_file_is_private_and_never_follows_a_symlink() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let profile = scratch("private");
        let log = BoundedLog::open(&profile, 1024);
        log.event("first", "");
        let meta = fs::symlink_metadata(log.path()).unwrap();
        assert_eq!(meta.permissions().mode() & 0o7777, 0o600);
        let target = profile.join("target");
        fs::write(&target, b"keep").unwrap();
        fs::remove_file(log.path()).unwrap();
        symlink(&target, log.path()).unwrap();
        log.event("second", "must not reach target");
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        let _ = fs::remove_dir_all(profile);
    }
}
