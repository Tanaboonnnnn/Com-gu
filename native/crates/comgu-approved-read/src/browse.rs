//! Linux one-level name enumeration for an independently authorized Browse root.

use super::{LOOKUP, MAX_COMPONENT_BYTES, validate_path};
use rustix::{
    fd::OwnedFd,
    fs::{FileType, Mode, OFlags, RawDir, Stat, fstat, openat2},
    io::{Errno, FdFlags, fcntl_getfd},
};
use std::collections::{BTreeSet, BinaryHeap};
use std::{fmt, mem::MaybeUninit};

const MAX_RETURNED: usize = 200;
const MAX_SCANNED: usize = 4096;
// Ordinary local directory records fit within this fixed buffer. Reject a
// stream that requires a larger record rather than growing untrusted input.
const STREAM_BYTES: usize = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowseError {
    InvalidRoot,
    InvalidRelativePath,
    NotFound,
    Denied,
    Unavailable,
    ScanLimit,
    UnsafeName,
    Changed,
}

/// This internal capability carries no file-content permissions. It is not
/// constructible from an existing ApprovedRoot read capability.
///
/// ```compile_fail
/// use comgu_approved_read::ApprovedRoot;
/// fn read_is_not_browse(root: ApprovedRoot) {
///     let _ = root.list_one_level(None);
/// }
/// ```
pub struct ApprovedBrowseRoot(OwnedFd);

/// A kernel directory-entry hint, not a child access or confinement proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BrowseKind {
    Directory,
    RegularFile,
    Other,
}

pub struct BrowseEntry {
    name: String,
    kind: BrowseKind,
}

impl BrowseEntry {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn kind(&self) -> BrowseKind {
        self.kind
    }
}

impl fmt::Debug for BrowseEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrowseEntry")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

pub struct BrowseListing {
    entries: Vec<BrowseEntry>,
    truncated: bool,
}

impl BrowseListing {
    pub fn entries(&self) -> &[BrowseEntry] {
        &self.entries
    }

    /// More representable entries were seen than the bounded returned page.
    /// An exceeded scan budget instead returns no listing.
    pub fn truncated(&self) -> bool {
        self.truncated
    }
}

impl fmt::Debug for BrowseListing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrowseListing")
            .field("entry_count", &self.entries.len())
            .field("truncated", &self.truncated)
            .finish()
    }
}

impl ApprovedBrowseRoot {
    /// Consume the ordinary local directory chosen by trusted host code after
    /// separately verifying Browse authority for this caller/root. Neither an
    /// owned descriptor nor a previous file grant authorizes browsing. Never
    /// accept a caller-provided fd, an arbitrary path, or a remote filesystem.
    /// The already-owned descriptor must not be inheritable by child execs.
    pub fn from_trusted_browse_directory(dir: OwnedFd) -> Result<Self, BrowseError> {
        let stat = fstat(&dir).map_err(|_| BrowseError::InvalidRoot)?;
        if !is_live_directory(&stat) {
            return Err(BrowseError::InvalidRoot);
        }
        let flags = fcntl_getfd(&dir).map_err(|_| BrowseError::Unavailable)?;
        if !flags.contains(FdFlags::CLOEXEC) {
            return Err(BrowseError::InvalidRoot);
        }
        Ok(Self(dir))
    }

    /// List one level of the literal relative directory; None selects the
    /// already-bound root, not an empty path, alias, or current directory.
    ///
    /// One confined kernel lookup, then only iteration on that opened
    /// directory. Never open, stat, traverse, or read a child entry.
    /// The result is a bounded historical observation, not atomic proof or
    /// current permission. The caller must check live authority before
    /// invocation and again before delivery.
    pub fn list_one_level(&self, relative: Option<&str>) -> Result<BrowseListing, BrowseError> {
        self.list_bounded(relative, MAX_SCANNED)
    }

    fn list_bounded(
        &self,
        relative: Option<&str>,
        scan_limit: usize,
    ) -> Result<BrowseListing, BrowseError> {
        let path = match relative {
            None => ".", // fixed descriptor-relative lookup, never a user dot component
            Some(relative) => {
                validate_path(relative).map_err(|_| BrowseError::InvalidRelativePath)?;
                if relative.chars().any(char::is_control) {
                    return Err(BrowseError::InvalidRelativePath);
                }
                relative
            }
        };
        let opened = openat2(
            &self.0,
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
            LOOKUP,
        )
        .map_err(map_directory_error)?;
        let before = fstat(&opened).map_err(map_stream_error)?;
        if !is_live_directory(&before) {
            return Err(BrowseError::Changed);
        }
        let mut listing = PendingListing::new(scan_limit)?;
        let mut buffer = [MaybeUninit::uninit(); STREAM_BYTES];
        // Unlike rustix Dir, RawDir preserves getdents64 errors. Borrow the
        // opened fd so the final observation never resolves the path again.
        let mut stream = RawDir::new(&opened, &mut buffer);
        while let Some(entry) = stream.next() {
            listing.observe(
                entry
                    .as_ref()
                    .map(|entry| (entry.file_name().to_bytes(), entry.file_type()))
                    .map_err(|&error| error),
            )?;
        }
        listing.finish(&before, || fstat(&opened))
    }
}

struct PendingListing {
    scan_limit: usize,
    seen: usize,
    saw_dot: bool,
    saw_dotdot: bool,
    retained: BinaryHeap<(bool, String, BrowseKind)>,
}

impl PendingListing {
    fn new(scan_limit: usize) -> Result<Self, BrowseError> {
        let mut retained = BinaryHeap::new();
        retained
            .try_reserve_exact(MAX_RETURNED)
            .map_err(|_| BrowseError::Unavailable)?;
        Ok(Self {
            scan_limit,
            seen: 0,
            saw_dot: false,
            saw_dotdot: false,
            retained,
        })
    }

    fn observe(&mut self, entry: Result<(&[u8], FileType), Errno>) -> Result<(), BrowseError> {
        let (bytes, file_type) = entry.map_err(map_stream_error)?;
        let dot = match bytes {
            b"." => Some(&mut self.saw_dot),
            b".." => Some(&mut self.saw_dotdot),
            _ => None,
        };
        if let Some(saw) = dot {
            if std::mem::replace(saw, true) {
                return Err(BrowseError::Changed);
            }
            return Ok(());
        }
        if self.seen == self.scan_limit {
            return Err(BrowseError::ScanLimit);
        }
        self.seen += 1;
        let name = valid_name(bytes)?;
        let kind = match file_type {
            FileType::Directory => BrowseKind::Directory,
            FileType::RegularFile => BrowseKind::RegularFile,
            _ => BrowseKind::Other,
        };
        let non_dir = kind != BrowseKind::Directory;
        if self.retained.len() == MAX_RETURNED {
            if self.retained.peek().is_some_and(|(dir, existing, k)| {
                (non_dir, name, kind) >= (*dir, existing.as_str(), *k)
            }) {
                return Ok(());
            }
            self.retained.pop();
        }
        self.retained.push((non_dir, name.to_owned(), kind));
        Ok(())
    }

    fn finish(
        self,
        before: &Stat,
        observe_opened: impl FnOnce() -> Result<Stat, Errno>,
    ) -> Result<BrowseListing, BrowseError> {
        let selected = self.retained.into_sorted_vec();
        {
            let mut names = BTreeSet::new();
            if selected
                .iter()
                .any(|(_, name, _)| !names.insert(name.as_str()))
            {
                return Err(BrowseError::Changed);
            }
        }
        let after = observe_opened().map_err(map_stream_error)?;
        // Directory access can change atime. Other observations may expose
        // mutation but cannot certify an atomic snapshot or live path identity.
        if !is_live_directory(&after)
            || before.st_dev != after.st_dev
            || before.st_ino != after.st_ino
            || before.st_nlink != after.st_nlink
            || before.st_mtime != after.st_mtime
            || before.st_mtime_nsec != after.st_mtime_nsec
            || before.st_ctime != after.st_ctime
            || before.st_ctime_nsec != after.st_ctime_nsec
        {
            return Err(BrowseError::Changed);
        }
        Ok(BrowseListing {
            entries: selected
                .into_iter()
                .map(|(_, name, kind)| BrowseEntry { name, kind })
                .collect(),
            truncated: self.seen > MAX_RETURNED,
        })
    }
}

fn is_live_directory(stat: &Stat) -> bool {
    stat.st_nlink != 0 && FileType::from_raw_mode(stat.st_mode) == FileType::Directory
}

fn map_stream_error(error: Errno) -> BrowseError {
    match error {
        // This applies only after a successful confined open. A namespace
        // lookup ENOENT remains NotFound, not a mid-observation disappearance.
        Errno::NOENT | Errno::STALE => BrowseError::Changed,
        _ => BrowseError::Unavailable,
    }
}

fn valid_name(bytes: &[u8]) -> Result<&str, BrowseError> {
    if bytes.is_empty() || bytes.len() > MAX_COMPONENT_BYTES {
        return Err(BrowseError::UnsafeName);
    }
    let name = std::str::from_utf8(bytes).map_err(|_| BrowseError::UnsafeName)?;
    if name
        .chars()
        .any(|c| c.is_control() || c == '/' || c == '\\')
    {
        return Err(BrowseError::UnsafeName);
    }
    Ok(name)
}

fn map_directory_error(error: Errno) -> BrowseError {
    match error {
        Errno::NOENT => BrowseError::NotFound,
        Errno::LOOP | Errno::XDEV | Errno::ACCESS | Errno::PERM | Errno::NOTDIR | Errno::AGAIN => {
            BrowseError::Denied
        }
        _ => BrowseError::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::fs::{Mode, OFlags, open};
    use std::fs;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "comgu-one-level-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, AtomicOrdering::Relaxed)
            ));
            private_dir(&path);
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn private_dir(path: &Path) {
        fs::DirBuilder::new().mode(0o700).create(path).unwrap();
    }

    fn root(path: &Path) -> ApprovedBrowseRoot {
        let fd = open(
            path,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap();
        ApprovedBrowseRoot::from_trusted_browse_directory(fd).unwrap()
    }

    #[test]
    fn held_browse_root_lists_one_intended_level_after_path_replacement() {
        let scratch = Scratch::new();
        let selected = scratch.0.join("selected");
        let moved = scratch.0.join("moved");
        let outside = scratch.0.join("outside");
        for path in [&selected, &outside] {
            private_dir(path);
        }
        let sub = selected.join("sub");
        private_dir(&sub);
        private_dir(&sub.join("z-dir"));
        fs::write(sub.join("z-dir/nested-never-listed"), b"inert").unwrap();
        fs::write(sub.join("a-file"), b"inert").unwrap();
        fs::write(outside.join("outside-never-listed"), b"inert").unwrap();
        symlink(&outside, sub.join("b-link")).unwrap();

        let browse = root(&selected);
        fs::rename(&selected, &moved).unwrap();
        private_dir(&selected);
        private_dir(&selected.join("sub"));
        fs::write(selected.join("sub/replacement-never-listed"), b"inert").unwrap();

        let result = browse.list_one_level(Some("sub")).unwrap();
        let snapshot = result
            .entries()
            .iter()
            .map(|entry| (entry.name(), entry.kind()))
            .collect::<Vec<_>>();
        assert_eq!(
            snapshot,
            [
                ("z-dir", BrowseKind::Directory),
                ("a-file", BrowseKind::RegularFile),
                ("b-link", BrowseKind::Other),
            ]
        );
        assert!(!result.truncated());
        assert_eq!(
            browse.list_one_level(Some("sub/b-link")).unwrap_err(),
            BrowseError::Denied
        );
    }

    #[test]
    fn rejects_unconfined_input_and_non_directory_descriptors() {
        let scratch = Scratch::new();
        let file = scratch.0.join("only-file");
        fs::write(&file, b"inert").unwrap();
        let fd = fs::File::open(&file).unwrap().into();
        assert!(matches!(
            ApprovedBrowseRoot::from_trusted_browse_directory(fd),
            Err(BrowseError::InvalidRoot)
        ));
        let browse = root(&scratch.0);
        for invalid in [
            "",
            "../outside",
            "/unapproved",
            "folder//nested",
            "folder/.",
            "folder/..",
            "folder/",
            "fold\\er",
            "hidden\nname",
            "hidden\0name",
        ] {
            assert_eq!(
                browse.list_one_level(Some(invalid)).unwrap_err(),
                BrowseError::InvalidRelativePath
            );
        }
        assert_eq!(
            browse.list_one_level(Some("only-file")).unwrap_err(),
            BrowseError::Denied
        );
        assert_eq!(
            browse.list_one_level(Some("absent")).unwrap_err(),
            BrowseError::NotFound
        );
    }

    #[test]
    fn caps_sorted_page_and_reads_directory_even_when_child_content_is_unreadable() {
        let scratch = Scratch::new();
        let browse = root(&scratch.0);
        assert!(browse.list_one_level(None).unwrap().entries().is_empty());
        private_dir(&scratch.0.join("z-folder"));
        for n in (0..=200).rev() {
            fs::write(scratch.0.join(format!("file-{n:03}")), b"inert").unwrap();
        }
        fs::set_permissions(
            scratch.0.join("file-000"),
            fs::Permissions::from_mode(0o000),
        )
        .unwrap();

        for _ in 0..2 {
            let listing = browse.list_one_level(None).unwrap();
            assert!(listing.truncated());
            assert_eq!(listing.entries().len(), 200);
            assert_eq!(listing.entries()[0].name(), "z-folder");
            assert_eq!(listing.entries()[1].name(), "file-000");
            assert_eq!(listing.entries()[199].name(), "file-198");
            assert!(!format!("{listing:?}").contains("file-000"));
            assert!(!format!("{:?}", listing.entries()[1]).contains("file-000"));
        }
    }

    #[test]
    fn exceeds_scan_budget_without_returning_partial_output() {
        let scratch = Scratch::new();
        for name in ["one", "two", "three"] {
            fs::write(scratch.0.join(name), b"inert").unwrap();
        }
        let browse = root(&scratch.0);
        assert_eq!(
            browse.list_bounded(None, 2).unwrap_err(),
            BrowseError::ScanLimit
        );
        let complete = browse.list_bounded(None, 3).unwrap();
        assert_eq!(complete.entries().len(), 3);
        assert!(!complete.truncated());
    }

    #[test]
    fn unsafe_kernel_names_do_not_leak_or_become_a_false_empty_result() {
        let scratch = Scratch::new();
        let browse = root(&scratch.0);
        for name in [
            std::ffi::OsString::from("hidden\nname"),
            std::ffi::OsString::from_vec(vec![b'x', 0xff]),
        ] {
            let bad = scratch.0.join(name);
            fs::write(&bad, b"inert").unwrap();
            assert_eq!(
                browse.list_one_level(None).unwrap_err(),
                BrowseError::UnsafeName
            );
            fs::remove_file(bad).unwrap();
        }
    }

    #[test]
    fn stream_errors_are_not_lookup_failures_or_clean_end() {
        for (errno, expected) in [
            (Errno::NOENT, BrowseError::Changed),
            (Errno::STALE, BrowseError::Changed),
            (Errno::IO, BrowseError::Unavailable),
            (Errno::INVAL, BrowseError::Unavailable),
            (Errno::INTR, BrowseError::Unavailable),
        ] {
            let mut pending = PendingListing::new(4).unwrap();
            pending
                .observe(Ok((b"staged", FileType::RegularFile)))
                .unwrap();
            assert_eq!(pending.observe(Err(errno)), Err(expected));
        }
        assert_eq!(map_directory_error(Errno::NOENT), BrowseError::NotFound);
    }

    #[test]
    fn clean_end_refuses_detached_changed_or_unobservable_post_state() {
        let scratch = Scratch::new();
        let browse = root(&scratch.0);
        let before = fstat(&browse.0).unwrap();
        let staged = || {
            let mut pending = PendingListing::new(4).unwrap();
            pending
                .observe(Ok((b"staged", FileType::RegularFile)))
                .unwrap();
            pending
        };

        let mut detached = before;
        detached.st_nlink = 0;
        assert_eq!(
            staged().finish(&before, || Ok(detached)).unwrap_err(),
            BrowseError::Changed
        );
        let mut changed = before;
        changed.st_mtime_nsec ^= 1;
        assert_eq!(
            staged().finish(&before, || Ok(changed)).unwrap_err(),
            BrowseError::Changed
        );
        let mut changed = before;
        changed.st_ctime_nsec ^= 1;
        assert_eq!(
            staged().finish(&before, || Ok(changed)).unwrap_err(),
            BrowseError::Changed
        );
        for (errno, expected) in [
            (Errno::NOENT, BrowseError::Changed),
            (Errno::STALE, BrowseError::Changed),
            (Errno::IO, BrowseError::Unavailable),
        ] {
            assert_eq!(
                staged().finish(&before, || Err(errno)).unwrap_err(),
                expected
            );
        }

        let mut accessed = before;
        accessed.st_atime_nsec ^= 1;
        let listing = staged().finish(&before, || Ok(accessed)).unwrap();
        assert_eq!(listing.entries()[0].name(), "staged");
        assert_eq!(listing.entries().len(), 1);
        let empty = PendingListing::new(4)
            .unwrap()
            .finish(&before, || Ok(before))
            .unwrap();
        assert!(empty.entries().is_empty());
    }

    #[test]
    fn unexpected_repeated_dot_records_fail_closed() {
        for dot in [b".".as_slice(), b"..".as_slice()] {
            let mut pending = PendingListing::new(4).unwrap();
            pending.observe(Ok((dot, FileType::Directory))).unwrap();
            assert_eq!(
                pending.observe(Ok((dot, FileType::Directory))),
                Err(BrowseError::Changed)
            );
        }
    }

    #[test]
    fn unsafe_mount_and_symlink_fail_without_a_fallback_class() {
        use rustix::fs::ResolveFlags;
        assert!(LOOKUP.contains(
            ResolveFlags::BENEATH
                | ResolveFlags::NO_SYMLINKS
                | ResolveFlags::NO_MAGICLINKS
                | ResolveFlags::NO_XDEV
        ));
        assert_eq!(map_directory_error(Errno::XDEV), BrowseError::Denied);
        assert_eq!(map_directory_error(Errno::LOOP), BrowseError::Denied);
        assert_eq!(map_directory_error(Errno::NOSYS), BrowseError::Unavailable);
    }
}
