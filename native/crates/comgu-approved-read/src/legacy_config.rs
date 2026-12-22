//! Fixed, read-only input for Linux standalone CLI v4.1.7 preferences migration.
//!
//! The caller must separately authorize access to the application-data
//! directory. The v4 directory/marker rules select a source, never grant access.

use crate::{ApprovedRoot, LOOKUP, ReadError, read_limited, require_regular};
use rustix::{
    fd::{AsFd, OwnedFd},
    fs::{FileType, Mode, OFlags, Stat, fstat, openat2},
    io::{Errno, FdFlags, fcntl_getfd},
    process::geteuid,
};
use std::fs::File;

const HISTORICAL: &str = "chat-on-steroids";
const CURRENT: &str = "ComGu";
const CONFIG: &str = "config.json";
const MAX_CONFIG_BYTES: usize = 512 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum V417SourceError {
    Unsafe,
    Unavailable,
    Changed,
    TooLarge,
}

/// Observations within a specifically approved existing app-data directory.
/// Neither of the absence variants authorizes fresh-install behavior.
#[derive(Debug, Eq, PartialEq)]
pub enum ExistingV417Input<T> {
    NoDirectoryObserved,
    ExistingWithoutConfig,
    Projected(T),
}

/// Feed verified existing config bytes to the migration projection at most
/// once. No directory name, filesystem handle or credential file is returned.
///
/// This is the Linux standalone CLI default directory-name contract from
/// v4.1.7, not Desktop/Electron, an explicit `--profile` override, a v5
/// selector, or discovery of an app-data path. The fd must come from a
/// trusted local host that already has approval to read this app-data source;
/// never use a requester path or fd. A trusted migration projection must
/// return only its derived result, not raw config or secret fields.
pub fn with_v417_linux_cli_config<T>(
    approved_app_data: OwnedFd,
    project: impl FnOnce(&[u8]) -> T,
) -> Result<ExistingV417Input<T>, V417SourceError> {
    let flags = fcntl_getfd(&approved_app_data).map_err(|_| V417SourceError::Unavailable)?;
    if !flags.contains(FdFlags::CLOEXEC) {
        return Err(V417SourceError::Unsafe);
    }
    let owner = geteuid().as_raw();
    let first = observe(&approved_app_data, owner)?;
    let Some(pinned) = first.config else {
        confirm(&approved_app_data, owner, &first.evidence)?;
        return Ok(if first.evidence.selected.is_some() {
            ExistingV417Input::ExistingWithoutConfig
        } else {
            ExistingV417Input::NoDirectoryObserved
        });
    };
    let root = ApprovedRoot::from_trusted_directory(approved_app_data).map_err(read_error)?;
    let bytes = read_config(&root, owner, &first.evidence, pinned)?;
    Ok(ExistingV417Input::Projected(project(&bytes)))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Version {
    device: u64,
    inode: u64,
    size: i128,
    modified: [i128; 2],
    changed: [i128; 2],
}

struct Pinned {
    fd: OwnedFd,
    version: Version,
}

#[derive(Debug, Eq, PartialEq)]
struct Evidence {
    app_data: Version,
    historical: Option<Version>,
    markers: [Option<Version>; 3],
    selected: Option<Version>,
    config: Option<Version>,
}

struct Observation {
    evidence: Evidence,
    config: Option<Pinned>,
}

fn observe(app_data: &OwnedFd, owner: u32) -> Result<Observation, V417SourceError> {
    let app_data_version = stat_version(app_data, owner, FileType::Directory)?;
    let historical = pin(app_data, HISTORICAL, owner, FileType::Directory)?;
    let mut markers = [None; 3];
    let mut historical_config = None;
    if let Some(dir) = &historical {
        let local_state = pin(&dir.fd, "Local State", owner, FileType::RegularFile)?;
        historical_config = pin(&dir.fd, CONFIG, owner, FileType::RegularFile)?;
        let secrets = pin(&dir.fd, "secrets.bin", owner, FileType::RegularFile)?;
        markers = [
            local_state.as_ref().map(|file| file.version),
            historical_config.as_ref().map(|file| file.version),
            secrets.as_ref().map(|file| file.version),
        ];
    }

    // v4 intentionally prefers the old name even when only a credential
    // marker is present. Presence selects that directory, never its content.
    let (selected, config) = if markers.iter().any(Option::is_some) {
        let selected = historical.as_ref().map(|dir| dir.version);
        (selected, historical_config)
    } else if let Some(current) = pin(app_data, CURRENT, owner, FileType::Directory)? {
        let config = pin(&current.fd, CONFIG, owner, FileType::RegularFile)?;
        (Some(current.version), config)
    } else {
        (None, None)
    };
    Ok(Observation {
        evidence: Evidence {
            app_data: app_data_version,
            historical: historical.as_ref().map(|dir| dir.version),
            markers,
            selected,
            config: config.as_ref().map(|file| file.version),
        },
        config,
    })
}

fn confirm(app_data: &OwnedFd, owner: u32, before: &Evidence) -> Result<(), V417SourceError> {
    let after = observe(app_data, owner)?;
    if after.evidence != *before {
        return Err(V417SourceError::Changed);
    }
    Ok(())
}

fn pin(
    dir: &OwnedFd,
    name: &'static str,
    owner: u32,
    kind: FileType,
) -> Result<Option<Pinned>, V417SourceError> {
    let mut flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    if kind == FileType::Directory {
        flags |= OFlags::DIRECTORY;
    }
    let fd = match openat2(dir, name, flags, Mode::empty(), LOOKUP) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(None),
        Err(Errno::ACCESS | Errno::PERM | Errno::LOOP | Errno::XDEV | Errno::NOTDIR) => {
            return Err(V417SourceError::Unsafe);
        }
        Err(_) => return Err(V417SourceError::Unavailable),
    };
    let version = stat_version(&fd, owner, kind)?;
    Ok(Some(Pinned { fd, version }))
}

fn approved_stat(fd: impl AsFd, owner: u32, kind: FileType) -> Result<Stat, V417SourceError> {
    let info = fstat(fd).map_err(|_| V417SourceError::Unavailable)?;
    if FileType::from_raw_mode(info.st_mode) != kind
        || info.st_uid != owner
        || info.st_mode & 0o022 != 0
        || info.st_nlink == 0
        || (kind == FileType::RegularFile && info.st_nlink != 1)
    {
        return Err(V417SourceError::Unsafe);
    }
    Ok(info)
}

fn stat_version(fd: &OwnedFd, owner: u32, kind: FileType) -> Result<Version, V417SourceError> {
    approved_stat(fd, owner, kind).map(version)
}

fn version(info: Stat) -> Version {
    Version {
        device: info.st_dev,
        inode: info.st_ino,
        size: i128::from(info.st_size),
        modified: [i128::from(info.st_mtime), i128::from(info.st_mtime_nsec)],
        changed: [i128::from(info.st_ctime), i128::from(info.st_ctime_nsec)],
    }
}

fn read_config(
    root: &ApprovedRoot,
    owner: u32,
    before: &Evidence,
    pinned: Pinned,
) -> Result<Vec<u8>, V417SourceError> {
    confirm(&root.dir, owner, before)?;
    let info = approved_stat(&pinned.fd, owner, FileType::RegularFile)?;
    require_regular(&info, MAX_CONFIG_BYTES).map_err(read_error)?;
    if version(info) != pinned.version {
        return Err(V417SourceError::Changed);
    }
    let reader = root.open_pinned_reader(&pinned.fd).map_err(read_error)?;
    if stat_version(&reader, owner, FileType::RegularFile)? != pinned.version {
        return Err(V417SourceError::Changed);
    }
    let mut reader = File::from(reader);
    let bytes = read_limited(&mut reader, MAX_CONFIG_BYTES).map_err(read_error)?;
    confirm_read(root, owner, before, &reader, pinned.version, bytes.len())?;
    Ok(bytes)
}

fn confirm_read(
    root: &ApprovedRoot,
    owner: u32,
    before: &Evidence,
    reader: &File,
    expected: Version,
    length: usize,
) -> Result<(), V417SourceError> {
    let after = approved_stat(reader, owner, FileType::RegularFile)?;
    if version(after) != expected || length as i128 != expected.size {
        return Err(V417SourceError::Changed);
    }
    confirm(&root.dir, owner, before)
}

fn read_error(error: ReadError) -> V417SourceError {
    match error {
        ReadError::Denied | ReadError::InvalidRoot | ReadError::NotSingleLinkRegular => {
            V417SourceError::Unsafe
        }
        ReadError::TooLarge => V417SourceError::TooLarge,
        _ => V417SourceError::Unavailable,
    }
}

#[cfg(test)]
mod tests;
