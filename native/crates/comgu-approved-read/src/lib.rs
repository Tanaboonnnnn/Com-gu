#![forbid(unsafe_code)]
//! Linux-only, bounded, read-only candidate for a trusted local directory.
#![cfg(target_os = "linux")]

use rustix::{
    fd::OwnedFd,
    fs::{
        CWD, FileType, Mode, OFlags, PROC_SUPER_MAGIC, ResolveFlags, Stat, fstat, fstatfs, openat,
        openat2,
    },
    io::{Errno, FdFlags, fcntl_setfd},
};
use std::{error::Error, fmt, fs::File, io::Read, os::fd::AsRawFd};

pub mod browse;
pub mod legacy_config;
mod metadata;
pub mod text;

pub use metadata::{ApprovedMetadataRoot, RegularFileMetadata};

pub const MAX_READ_BYTES: usize = 1 << 20;
const MAX_PATH_BYTES: usize = 4095;
const MAX_COMPONENT_BYTES: usize = 255;
const MAX_COMPONENTS: usize = 32;
const LOOKUP: ResolveFlags = ResolveFlags::BENEATH
    .union(ResolveFlags::NO_MAGICLINKS)
    .union(ResolveFlags::NO_SYMLINKS)
    .union(ResolveFlags::NO_XDEV);

/// Path-free failure classes; do not return OS error details or paths to callers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadError {
    InvalidRoot,
    InvalidRelativePath,
    InvalidLimit,
    NotFound,
    Denied,
    NotSingleLinkRegular,
    TooLarge,
    Unavailable,
    ReadFailed,
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidRoot => "invalid approved directory",
            Self::InvalidRelativePath => "invalid relative file path",
            Self::InvalidLimit => "invalid read byte limit",
            Self::NotFound => "file not found",
            Self::Denied => "file access denied",
            Self::NotSingleLinkRegular => "only single-link regular files are supported",
            Self::TooLarge => "file exceeds read byte limit",
            Self::Unavailable => "approved-root read is unavailable",
            Self::ReadFailed => "file read failed",
        })
    }
}
impl Error for ReadError {}

/// Holds a trusted local directory capability; this is not RPC authorization.
pub struct ApprovedRoot {
    dir: OwnedFd,
    proc_fd: OwnedFd,
}
impl ApprovedRoot {
    /// Consumes a directory descriptor obtained by trusted local host code.
    ///
    /// The host must select an approved ordinary local filesystem root and make
    /// its independent authorization/scope decision before supplying the fd.
    /// Do not feed this constructor an arbitrary path, client fd, or RPC data.
    /// Requires a trusted Linux mount namespace and kernel procfs.
    pub fn from_trusted_directory(dir: OwnedFd) -> Result<Self, ReadError> {
        let info = fstat(&dir).map_err(|_| ReadError::InvalidRoot)?;
        if FileType::from_raw_mode(info.st_mode) != FileType::Directory {
            return Err(ReadError::InvalidRoot);
        }
        fcntl_setfd(&dir, FdFlags::CLOEXEC).map_err(|_| ReadError::Unavailable)?;

        // Keep a directory fd for kernel procfs; no requester path is used here.
        let proc = openat2(
            CWD,
            "/proc",
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS,
        )
        .map_err(|_| ReadError::Unavailable)?;
        if fstatfs(&proc).map_err(|_| ReadError::Unavailable)?.f_type != PROC_SUPER_MAGIC {
            return Err(ReadError::Unavailable);
        }

        // Kernel-generated "self" is a relative symlink inside verified procfs.
        // Permit that one ordinary symlink while forbidding any mount/magic jump.
        let proc_fd = openat2(
            &proc,
            "self/fd",
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_MAGICLINKS | ResolveFlags::NO_XDEV,
        )
        .map_err(|_| ReadError::Unavailable)?;
        Ok(Self { dir, proc_fd })
    }

    /// Read up to limit bytes, returning no partial data if it is exceeded.
    ///
    /// Relative paths are nonempty slash-separated UTF-8 names restricted to this
    /// descriptor. Limit may be 0 (only empty files) and never exceeds 1 MiB.
    /// No snapshot is promised under concurrent file content changes.
    pub fn read_bounded(&self, relative: &str, limit: usize) -> Result<Vec<u8>, ReadError> {
        validate_path(relative)?;
        if limit > MAX_READ_BYTES {
            return Err(ReadError::InvalidLimit);
        }

        // O_PATH pins the inode but does not invoke a device or FIFO open.
        // All resolution of requester input occurs in this one kernel lookup.
        let pinned = pin_approved_path(&self.dir, relative)?;
        let before = fstat(&pinned).map_err(|_| ReadError::ReadFailed)?;
        require_regular(&before, limit)?;

        // Open only the existing pinned regular object. This is the intentional
        // internal procfd dereference: the name comes from the still-owned fd,
        // not from the request. Never reopen the original path for data access.
        let reader = self.open_pinned_reader(&pinned)?;
        let after = fstat(&reader).map_err(|_| ReadError::ReadFailed)?;
        if (before.st_dev, before.st_ino) != (after.st_dev, after.st_ino) {
            return Err(ReadError::Denied);
        }
        require_regular(&after, limit)?;
        read_limited(File::from(reader), limit)
    }

    // Only internal callers which pinned and checked a regular file may use
    // this. The fd is still owned during the procfs dereference.
    fn open_pinned_reader(&self, pinned: &OwnedFd) -> Result<OwnedFd, ReadError> {
        openat(
            &self.proc_fd,
            pinned.as_raw_fd().to_string().as_str(),
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY,
            Mode::empty(),
        )
        .map_err(|code| match code {
            Errno::ACCESS | Errno::PERM => ReadError::Denied,
            _ => ReadError::Unavailable,
        })
    }
}

// After literal path validation, both bounded read and metadata pin through
// the same single confined kernel lookup with no raw path fallback.
fn pin_approved_path(dir: &OwnedFd, relative: &str) -> Result<OwnedFd, ReadError> {
    openat2(
        dir,
        relative,
        OFlags::PATH | OFlags::CLOEXEC,
        Mode::empty(),
        LOOKUP,
    )
    .map_err(map_lookup)
}

fn validate_path(relative: &str) -> Result<(), ReadError> {
    let bytes = relative.as_bytes();
    if bytes.len() > MAX_PATH_BYTES || bytes.contains(&b'\0') || bytes.contains(&b'\\') {
        return Err(ReadError::InvalidRelativePath);
    }
    for (i, part) in bytes.split(|b| *b == b'/').enumerate() {
        if i >= MAX_COMPONENTS
            || part.is_empty()
            || part.len() > MAX_COMPONENT_BYTES
            || part == b"."
            || part == b".."
        {
            return Err(ReadError::InvalidRelativePath);
        }
    }
    Ok(())
}

fn map_lookup(error: Errno) -> ReadError {
    match error {
        Errno::NOENT => ReadError::NotFound,
        Errno::LOOP | Errno::XDEV | Errno::ACCESS | Errno::PERM | Errno::NOTDIR | Errno::AGAIN => {
            ReadError::Denied
        }
        Errno::NOSYS | Errno::INVAL => ReadError::Unavailable,
        _ => ReadError::ReadFailed,
    }
}
fn require_regular(info: &Stat, limit: usize) -> Result<(), ReadError> {
    if FileType::from_raw_mode(info.st_mode) != FileType::RegularFile || info.st_nlink != 1 {
        return Err(ReadError::NotSingleLinkRegular);
    }
    let size = usize::try_from(info.st_size).map_err(|_| ReadError::TooLarge)?;
    if size > limit {
        return Err(ReadError::TooLarge);
    }
    Ok(())
}
fn read_limited(mut reader: impl Read, limit: usize) -> Result<Vec<u8>, ReadError> {
    // Even if contents grow after both metadata checks, never request a buffer larger than
    // the output cap or consume more than one extra sentinel byte.
    let mut buffer = [0u8; 8192];
    let mut result = Vec::new();
    result
        .try_reserve_exact(limit)
        .map_err(|_| ReadError::Unavailable)?;
    loop {
        let left = limit - result.len();
        let count = buffer.len().min(left + 1);
        let n = reader
            .read(&mut buffer[..count])
            .map_err(|_| ReadError::ReadFailed)?;
        if n == 0 {
            return Ok(result);
        }
        if n > left {
            return Err(ReadError::TooLarge);
        }
        result.extend_from_slice(&buffer[..n]);
    }
}
#[cfg(test)]
mod tests;
