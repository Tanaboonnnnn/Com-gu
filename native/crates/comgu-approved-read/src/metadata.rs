//! Metadata-only capability using the existing approved root confinement.
use super::{ApprovedRoot, ReadError, pin_approved_path, validate_path};
use rustix::{
    fd::OwnedFd,
    fs::{AtFlags, FileType, StatxFlags, statx},
    io::Errno,
};

const MAX_EXACT_JS_INTEGER: u64 = 9_007_199_254_740_991;
const REQUIRED_STATX: StatxFlags = StatxFlags::TYPE
    .union(StatxFlags::NLINK)
    .union(StatxFlags::SIZE)
    .union(StatxFlags::MTIME)
    // Kernel capability since 5.8. The glibc fstatat-based statx emulation
    // returns BASIC_STATS only. Require this bit, never expose its value.
    .union(StatxFlags::MNT_ID);

/// Narrowed relative-name metadata capability. It holds no content-open or
/// listing interface and cannot recover the original approved root.
pub struct ApprovedMetadataRoot {
    dir: OwnedFd,
}

/// Fields from a single pinned normal, single-link file. No paths, permissions,
/// hashes, content inspection, or directory entry information.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegularFileMetadata {
    pub bytes: u64,
    pub modified_ms: u64,
    pub created_ms: Option<u64>,
}

impl ApprovedRoot {
    /// Trusted owner-only downgrade. Authorize Metadata independently before
    /// handing out the narrowed capability; no inference from browsing, a tool
    /// name, or an old request. This is not proof of a current grant.
    ///
    /// ```compile_fail
    /// use comgu_approved_read::ApprovedRoot;
    /// fn contents_are_not_exposed(root: ApprovedRoot) {
    ///     let stat_root = root.into_metadata_only();
    ///     let _ = stat_root.read_bounded("foo.txt", 64);
    /// }
    /// ```
    pub fn into_metadata_only(self) -> ApprovedMetadataRoot {
        // The procfd reader is dropped here; only the root directory survives.
        ApprovedMetadataRoot { dir: self.dir }
    }
}
impl ApprovedMetadataRoot {
    /// Inspect one named, nonhidden file relative to this approved descriptor.
    /// The owner must recheck the current Metadata grant before lookup and
    /// before delivery. No native absolute path, normalization, glob, access
    /// to the root itself, enumeration, symlink relaxation, or data opens.
    pub fn inspect_regular(&self, relative: &str) -> Result<RegularFileMetadata, ReadError> {
        validate_path(relative)?;
        if relative
            .chars()
            .any(|c| c.is_control() || matches!(c, '*' | '?'))
        {
            return Err(ReadError::InvalidRelativePath);
        }
        if relative.split('/').any(|part| part.starts_with('.')) {
            return Err(ReadError::Denied);
        }

        let inode = pin_approved_path(&self.dir, relative)?;
        let found = statx(
            &inode,
            "",
            AtFlags::EMPTY_PATH,
            REQUIRED_STATX | StatxFlags::BTIME,
        )
        .map_err(|error| match error {
            Errno::ACCESS | Errno::PERM => ReadError::Denied,
            _ => ReadError::Unavailable,
        })?;
        project_regular(
            StatxFlags::from_bits_retain(found.stx_mask),
            found.stx_mode,
            found.stx_nlink,
            found.stx_size,
            (found.stx_mtime.tv_sec, found.stx_mtime.tv_nsec),
            (found.stx_btime.tv_sec, found.stx_btime.tv_nsec),
        )
    }
}

fn project_regular(
    supplied: StatxFlags,
    mode: u16,
    nlink: u32,
    size: u64,
    modified: (i64, u32),
    created: (i64, u32),
) -> Result<RegularFileMetadata, ReadError> {
    if !supplied.contains(REQUIRED_STATX) {
        return Err(ReadError::Unavailable);
    }
    if FileType::from_raw_mode(mode.into()) != FileType::RegularFile || nlink != 1 {
        return Err(ReadError::NotSingleLinkRegular);
    }
    if size > MAX_EXACT_JS_INTEGER {
        return Err(ReadError::TooLarge);
    }
    let modified_ms = unix_ms(modified.0, modified.1).ok_or(ReadError::Unavailable)?;
    let created_ms = if supplied.contains(StatxFlags::BTIME) {
        Some(unix_ms(created.0, created.1).ok_or(ReadError::Unavailable)?)
    } else {
        None
    };
    Ok(RegularFileMetadata {
        bytes: size,
        modified_ms,
        created_ms,
    })
}

fn unix_ms(seconds: i64, nanos: u32) -> Option<u64> {
    if nanos >= 1_000_000_000 {
        return None;
    }
    // v4's systemTimeToUnixMs clamps pre-epoch numeric values to zero.
    if seconds < 0 {
        return Some(0);
    }
    let millis = u64::try_from(seconds)
        .ok()?
        .checked_mul(1000)?
        .checked_add(u64::from(nanos / 1_000_000))?;
    (millis <= MAX_EXACT_JS_INTEGER).then_some(millis)
}

#[cfg(test)]
mod tests;
