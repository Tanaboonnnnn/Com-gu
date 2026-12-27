//! Held Linux owner-only zrok state I/O. The trusted Core supplies a retained
//! directory descriptor path; all record operations are relative to the
//! opened, verified directory. This is not a generic path/storage interface.
use crate::state::StateError;
use std::path::Path;

/// Closed record selector for a platform-native held owner store. No path
/// from OAuth, a renderer, or an MCP request can cross this interface.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostedOwnerRecord {
    Pairing,
    Route,
    Resume,
    Log,
}
impl HostedOwnerRecord {
    #[must_use]
    pub fn private_file_name(self) -> &'static str {
        match self {
            Self::Pairing => "zrok-native-pairing.json",
            Self::Route => "zrok-native-route.json",
            Self::Resume => "zrok-native-resume.json",
            Self::Log => "zrok-native-log.jsonl",
        }
    }
}
/// Trusted in-process owner only. Implementations must retain and verify
/// the live profile lease, exact private record identity and ACL, and
/// conditional atomic writes. No generic path fallback is permitted.
pub trait HostedOwnerRecords: std::fmt::Debug + Send + Sync {
    fn read(&self, record: HostedOwnerRecord) -> Result<Option<Vec<u8>>, StateError>;
    fn replace(&self, record: HostedOwnerRecord, bytes: &[u8]) -> Result<(), StateError>;
    /// Compare the exact prior record under the same native held lease.
    /// Legacy zrok stores do not implement this owner bootstrap operation.
    fn replace_if(
        &self,
        _record: HostedOwnerRecord,
        _before: Option<&[u8]>,
        _after: &[u8],
    ) -> Result<(), StateError> {
        Err(StateError::Io)
    }
    fn append_log(&self, line: &[u8]) -> Result<(), StateError>;
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use rustix::fd::OwnedFd;
    use rustix::fs::{
        AtFlags, FileType, Mode, OFlags, RenameFlags, fstat, open, openat, renameat, renameat_with,
        statat, unlinkat,
    };
    use rustix::io::Errno;
    use std::{
        fs::File,
        io::{Read, Write},
    };

    fn parent_leaf(path: &Path) -> Result<(OwnedFd, &str), StateError> {
        let parent = path.parent().ok_or(StateError::Io)?;
        let text = parent.to_str().ok_or(StateError::Io)?;
        let fd = text.strip_prefix("/proc/self/fd/").ok_or(StateError::Io)?;
        if fd.is_empty() || !fd.bytes().all(|b| b.is_ascii_digit()) {
            return Err(StateError::Io);
        }
        let leaf = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(StateError::Io)?;
        if !matches!(
            leaf,
            "pairing.json"
                | "gemini-route.json"
                | "gemini-zrok-route.json"
                | "gemini-zrok-resume.json"
                | "handshake-status.ndjson"
                | "tailscale-native-pairing.json"
                | "tailscale-native-route.json"
                | "tailscale-native-resume.json"
                | "tailscale-native-log.jsonl"
        ) {
            return Err(StateError::Io);
        }
        // Intentional dereference of the owner-held proc fd, then all actual
        // file opens and mutations use its newly held directory descriptor.
        let dir = open(
            parent,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| StateError::Io)?;
        let stat = fstat(&dir).map_err(|_| StateError::Io)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::Directory
            || stat.st_uid != rustix::process::geteuid().as_raw()
            || stat.st_mode & 0o7777 != 0o700
        {
            return Err(StateError::Io);
        }
        Ok((dir, leaf))
    }

    fn private_regular(stat: &rustix::fs::Stat) -> bool {
        FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
            && stat.st_uid == rustix::process::geteuid().as_raw()
            && stat.st_mode & 0o7777 == 0o600
            && stat.st_nlink == 1
            && stat.st_ino != 0
    }
    fn identity(stat: &rustix::fs::Stat) -> (u64, u64) {
        (stat.st_dev, stat.st_ino)
    }
    fn version(stat: &rustix::fs::Stat) -> (u64, u64, i64, i64, u64) {
        (
            stat.st_dev,
            stat.st_ino,
            stat.st_size,
            stat.st_ctime,
            stat.st_ctime_nsec,
        )
    }
    fn existing(dir: &OwnedFd, leaf: &str) -> Result<Option<rustix::fs::Stat>, StateError> {
        match statat(dir, leaf, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => Ok(None),
            Ok(stat) if private_regular(&stat) => Ok(Some(stat)),
            _ => Err(StateError::Io),
        }
    }
    fn named_matches(dir: &OwnedFd, leaf: &str, stat: &rustix::fs::Stat) -> bool {
        existing(dir, leaf)
            .is_ok_and(|named| named.is_some_and(|actual| identity(&actual) == identity(stat)))
    }

    pub(super) fn read(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, StateError> {
        let (dir, leaf) = parent_leaf(path)?;
        let fd = match openat(
            &dir,
            leaf,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => fd,
            Err(Errno::NOENT) => return Ok(None),
            Err(_) => return Err(StateError::Io),
        };
        let before = fstat(&fd).map_err(|_| StateError::Io)?;
        if !private_regular(&before) || before.st_size < 0 {
            return Err(StateError::Io);
        }
        if before.st_size as u64 > limit as u64 {
            return Err(StateError::TooLarge);
        }
        let mut file = File::from(fd);
        let mut bytes = Vec::with_capacity(before.st_size as usize);
        Read::take(&mut file, limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| StateError::Io)?;
        let after = fstat(&file).map_err(|_| StateError::Io)?;
        if version(&before) != version(&after)
            || !named_matches(&dir, leaf, &after)
            || bytes.len() != before.st_size as usize
        {
            return Err(StateError::Io);
        }
        if bytes.len() > limit {
            return Err(StateError::TooLarge);
        }
        Ok(Some(bytes))
    }

    pub(super) fn write(path: &Path, bytes: &[u8]) -> Result<(), StateError> {
        write_inner(path, bytes, None, crate::state::STATE_MAX_BYTES)
    }

    pub(super) fn write_expected(
        path: &Path,
        before: Option<&[u8]>,
        bytes: &[u8],
        limit: usize,
    ) -> Result<(), StateError> {
        write_inner(path, bytes, Some(before), limit)
    }

    fn write_inner(
        path: &Path,
        bytes: &[u8],
        expected: Option<Option<&[u8]>>,
        limit: usize,
    ) -> Result<(), StateError> {
        let (dir, leaf) = parent_leaf(path)?;
        if matches!(leaf, "handshake-status.ndjson" | "gemini-route.json") || bytes.len() > limit {
            return Err(StateError::TooLarge);
        }
        let original = existing(&dir, leaf)?;
        if let Some(expected) = expected {
            if read(path, limit)?.as_deref() != expected
                || existing(&dir, leaf)?.as_ref().map(version) != original.as_ref().map(version)
            {
                return Err(StateError::Io);
            }
        }
        let mut nonce = [0_u8; 16];
        crate::crypto::random_bytes(&mut nonce).map_err(|_| StateError::Crypto)?;
        let stage = format!(".{}.tmp", crate::crypto::hex(&nonce));
        let fd = openat(
            &dir,
            stage.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|_| StateError::Io)?;
        let stat = fstat(&fd).map_err(|_| StateError::Io)?;
        let mut file = File::from(fd);
        let result = (|| {
            if !private_regular(&stat) || stat.st_size != 0 {
                return Err(StateError::Io);
            }
            file.write_all(bytes).map_err(|_| StateError::Io)?;
            file.sync_all().map_err(|_| StateError::Io)?;
            let now = existing(&dir, leaf)?;
            if now.as_ref().map(version) != original.as_ref().map(version)
                || !named_matches(&dir, &stage, &stat)
            {
                return Err(StateError::Io);
            }
            if original.is_none() {
                renameat_with(&dir, stage.as_str(), &dir, leaf, RenameFlags::NOREPLACE)
                    .map_err(|_| StateError::Io)?;
            } else {
                renameat(&dir, stage.as_str(), &dir, leaf).map_err(|_| StateError::Io)?;
            }
            File::from(dir.try_clone().map_err(|_| StateError::Io)?)
                .sync_all()
                .map_err(|_| StateError::Io)?;
            if !named_matches(&dir, leaf, &stat)
                || read(path, bytes.len())?.as_deref() != Some(bytes)
            {
                return Err(StateError::Io);
            }
            Ok(())
        })();
        // Never remove a replacement/unknown target after ambiguous rename.
        // Cleanup only the still-named exact stage we newly created.
        if result.is_err() && named_matches(&dir, &stage, &stat) {
            let _ = unlinkat(&dir, stage.as_str(), AtFlags::empty());
        }
        result
    }

    pub(super) fn append(path: &Path, line: &[u8], max: u64) -> Result<(), StateError> {
        let (dir, leaf) = parent_leaf(path)?;
        if leaf != "handshake-status.ndjson" || line.len() as u64 > max {
            return Err(StateError::TooLarge);
        }
        let fd = openat(
            &dir,
            leaf,
            OFlags::WRONLY
                | OFlags::APPEND
                | OFlags::CREATE
                | OFlags::NOFOLLOW
                | OFlags::NONBLOCK
                | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|_| StateError::Io)?;
        let info = fstat(&fd).map_err(|_| StateError::Io)?;
        if !private_regular(&info) || info.st_size < 0 || !named_matches(&dir, leaf, &info) {
            return Err(StateError::Io);
        }
        let mut file = File::from(fd);
        if (info.st_size as u64).saturating_add(line.len() as u64) > max {
            file.set_len(0).map_err(|_| StateError::Io)?;
        }
        file.write_all(line).map_err(|_| StateError::Io)
    }
}

pub(crate) fn read(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, StateError> {
    #[cfg(target_os = "linux")]
    {
        linux::read(path, limit)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (path, limit);
        Err(StateError::Io)
    }
}
pub fn write(path: &Path, bytes: &[u8]) -> Result<(), StateError> {
    #[cfg(target_os = "linux")]
    {
        linux::write(path, bytes)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (path, bytes);
        Err(StateError::Io)
    }
}
pub(crate) fn append(path: &Path, line: &[u8], max: u64) -> Result<(), StateError> {
    #[cfg(target_os = "linux")]
    {
        linux::append(path, line, max)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (path, line, max);
        Err(StateError::Io)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{
        fs,
        os::fd::AsRawFd,
        os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    };
    #[test]
    fn owner_records_refuse_links_and_nonprivate_objects_without_modifying_them() {
        let mut nonce = [0_u8; 16];
        crate::crypto::random_bytes(&mut nonce).unwrap();
        let root = std::env::temp_dir().join(format!(
            "comgu-zrok-record-test-{}",
            crate::crypto::hex(&nonce)
        ));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let fixture = Fixture(root);
        let directory = fs::File::open(&fixture.0).unwrap();
        let held = std::path::PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()));
        let pairing = held.join("pairing.json");
        let outside = fixture.0.join("sentinel");
        fs::write(&outside, b"untouched").unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&outside, &pairing).unwrap();
        assert!(read(&pairing, 32).is_err());
        assert!(write(&pairing, b"bad").is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"untouched");
        fs::remove_file(&pairing).unwrap();
        fs::hard_link(&outside, &pairing).unwrap();
        assert!(read(&pairing, 32).is_err());
        assert!(write(&pairing, b"bad").is_err());
        fs::remove_file(&pairing).unwrap();
        write(&pairing, b"first").unwrap();
        assert_eq!(read(&pairing, 32).unwrap().unwrap(), b"first");
        write(&pairing, b"second").unwrap();
        assert_eq!(read(&pairing, 32).unwrap().unwrap(), b"second");
        fs::set_permissions(&pairing, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read(&pairing, 32).is_err());
        assert!(write(&pairing, b"bad").is_err());
        assert_eq!(fs::read(&pairing).unwrap(), b"second");
        let log = held.join("handshake-status.ndjson");
        symlink(&outside, &log).unwrap();
        assert!(append(&log, b"bad", 32).is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"untouched");
    }
}

// Only these distinct records can be addressed by a held Tailscale owner fd.
#[cfg(target_os = "linux")]
fn tailscale_path(
    dir: &rustix::fd::OwnedFd,
    record: HostedOwnerRecord,
) -> (std::path::PathBuf, usize) {
    use std::os::fd::AsRawFd;
    let (leaf, limit) = match record {
        HostedOwnerRecord::Pairing => (
            "tailscale-native-pairing.json",
            crate::state::STATE_MAX_BYTES,
        ),
        HostedOwnerRecord::Route => ("tailscale-native-route.json", 4096),
        HostedOwnerRecord::Resume => ("tailscale-native-resume.json", 4096),
        HostedOwnerRecord::Log => ("tailscale-native-log.jsonl", 16_384),
    };
    (
        std::path::PathBuf::from(format!("/proc/self/fd/{}/{leaf}", dir.as_raw_fd())),
        limit,
    )
}

#[cfg(target_os = "linux")]
pub fn read_tailscale_record(
    dir: &rustix::fd::OwnedFd,
    record: HostedOwnerRecord,
) -> Result<Option<Vec<u8>>, StateError> {
    let (path, limit) = tailscale_path(dir, record);
    linux::read(&path, limit)
}

#[cfg(target_os = "linux")]
pub fn replace_tailscale_record(
    dir: &rustix::fd::OwnedFd,
    record: HostedOwnerRecord,
    before: Option<&[u8]>,
    after: &[u8],
) -> Result<(), StateError> {
    let (path, limit) = tailscale_path(dir, record);
    linux::write_expected(&path, before, after, limit)
}
