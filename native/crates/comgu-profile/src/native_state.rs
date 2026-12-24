//! Descriptor-only internal admission for the fixed v5 native state directory.

use super::ProfileLease;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeStateDirError {
    PermissionDenied,
    Unsafe,
    Unavailable,
    Unsupported,
}

/// An admitted native state directory under one still-held profile lease.
/// It does not expose a path or a file descriptor to its caller.
///
/// ```compile_fail
/// use comgu_profile::ProfileLease;
/// fn cannot_outlive_profile_lease(lease: ProfileLease) {
///     let state = lease.open_existing_native_state().unwrap();
///     drop(lease);
///     drop(state);
/// }
/// ```
pub struct NativeStateDir<'lease> {
    #[cfg(target_os = "linux")]
    _directory: rustix::fd::OwnedFd,
    _lease: &'lease ProfileLease,
    #[cfg(not(target_os = "linux"))]
    _unsupported: std::convert::Infallible,
}

impl ProfileLease {
    /// Inspect only the existing fixed native-state-v5 directory beneath this
    /// already authorized v5 profile lease. No discovery or creation is allowed;
    /// neither SQLite nor state contents are opened. None is absence at the
    /// checks, not permission to initialize or evidence of historic absence.
    /// An admitted directory is held by descriptor, not reopened by path.
    pub fn open_existing_native_state(
        &self,
    ) -> Result<Option<NativeStateDir<'_>>, NativeStateDirError> {
        #[cfg(target_os = "linux")]
        {
            linux::open_existing(self)
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(NativeStateDirError::Unsupported)
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use rustix::fd::OwnedFd;
    use rustix::fs::{FileType, Mode, OFlags, ResolveFlags, fstat, openat2};
    use rustix::io::Errno;
    use rustix::process::geteuid;

    const STATE_DIR: &str = "native-state-v5";
    const LOOKUP: ResolveFlags = ResolveFlags::BENEATH
        .union(ResolveFlags::NO_SYMLINKS)
        .union(ResolveFlags::NO_MAGICLINKS)
        .union(ResolveFlags::NO_XDEV);

    type Identity = (u64, u64);

    struct Observed {
        directory: OwnedFd,
        identity: Identity,
    }

    pub(super) fn open_existing(
        lease: &ProfileLease,
    ) -> Result<Option<NativeStateDir<'_>>, NativeStateDirError> {
        let root = &lease._directory;
        let owner = geteuid().as_raw();
        let anchor = private_identity(root, owner, false)?;
        let first = observe(root, owner)?;
        let second = observe(root, owner)?;
        unchanged(
            first.as_ref().map(|opened| opened.identity),
            second.as_ref().map(|opened| opened.identity),
        )?;
        if private_identity(root, owner, false)? != anchor {
            return Err(NativeStateDirError::Unavailable);
        }

        Ok(first.map(|opened| NativeStateDir {
            _directory: opened.directory,
            _lease: lease,
        }))
    }

    fn observe(root: &OwnedFd, owner: u32) -> Result<Option<Observed>, NativeStateDirError> {
        let opened = openat2(
            root,
            STATE_DIR,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
            LOOKUP,
        );
        let directory = match opened {
            Ok(directory) => directory,
            // This is one literal child component of the live pinned parent.
            Err(Errno::NOENT) => return Ok(None),
            Err(error) => return Err(open_error(error)),
        };
        let identity = private_identity(&directory, owner, true)?;
        Ok(Some(Observed {
            directory,
            identity,
        }))
    }

    fn private_identity(
        directory: &OwnedFd,
        owner: u32,
        exact: bool,
    ) -> Result<Identity, NativeStateDirError> {
        let meta = fstat(directory).map_err(|err| match err {
            Errno::ACCESS | Errno::PERM => NativeStateDirError::PermissionDenied,
            _ => NativeStateDirError::Unavailable,
        })?;
        let mode = meta.st_mode & 0o7777;
        if FileType::from_raw_mode(meta.st_mode) != FileType::Directory
            || meta.st_uid != owner
            || mode & 0o077 != 0
            || (exact && mode != 0o700)
        {
            return Err(NativeStateDirError::Unsafe);
        }
        if meta.st_nlink == 0 {
            return Err(NativeStateDirError::Unavailable);
        }
        Ok((meta.st_dev, meta.st_ino))
    }

    fn unchanged(old: Option<Identity>, new: Option<Identity>) -> Result<(), NativeStateDirError> {
        if old == new {
            Ok(())
        } else {
            Err(NativeStateDirError::Unavailable)
        }
    }

    fn open_error(error: Errno) -> NativeStateDirError {
        match error {
            Errno::ACCESS | Errno::PERM => NativeStateDirError::PermissionDenied,
            Errno::LOOP | Errno::NOTDIR | Errno::XDEV => NativeStateDirError::Unsafe,
            Errno::NOSYS => NativeStateDirError::Unsupported,
            _ => NativeStateDirError::Unavailable,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use rustix::fs::{Mode, OFlags, open};
        use std::fs;
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink};
        use std::path::{Path, PathBuf};
        use std::sync::atomic::{AtomicU64, Ordering};

        struct Scratch(PathBuf);

        impl Scratch {
            fn new() -> Self {
                static NEXT: AtomicU64 = AtomicU64::new(0);
                let path = std::env::temp_dir().join(format!(
                    "comgu-state-admission-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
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

        #[test]
        fn absent_state_does_not_create_a_directory_or_sidecars() {
            let scratch = Scratch::new();
            let lease = ProfileLease::try_acquire(&scratch.0).unwrap();
            assert!(matches!(lease.open_existing_native_state(), Ok(None)));
            let leaves: Vec<_> = fs::read_dir(&scratch.0)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            assert_eq!(leaves, [crate::LOCK_NAME]);
        }

        #[test]
        fn state_is_bound_to_approved_profile_even_after_replacement_at_old_name() {
            let scratch = Scratch::new();
            let selected = scratch.0.join("selected");
            let moved = scratch.0.join("moved");
            private_dir(&selected);
            private_dir(&selected.join(STATE_DIR));
            let lease = ProfileLease::try_acquire(&selected).unwrap();
            fs::rename(&selected, &moved).unwrap();
            private_dir(&selected);
            private_dir(&selected.join(STATE_DIR));

            let admitted = lease.open_existing_native_state().unwrap().unwrap();
            let data = fstat(&admitted._directory).unwrap();
            let approved = fs::metadata(moved.join(STATE_DIR)).unwrap();
            let replacement = fs::metadata(selected.join(STATE_DIR)).unwrap();
            assert_eq!((data.st_dev, data.st_ino), (approved.dev(), approved.ino()));
            assert_ne!(
                (data.st_dev, data.st_ino),
                (replacement.dev(), replacement.ino())
            );
        }

        #[test]
        fn invalid_state_leaf_and_shareable_directories_are_not_absence() {
            let scratch = Scratch::new();
            let selected = scratch.0.join("selected");
            let other = scratch.0.join("other");
            private_dir(&selected);
            private_dir(&other);
            let lease = ProfileLease::try_acquire(&selected).unwrap();
            let leaf = selected.join(STATE_DIR);

            symlink(&other, &leaf).unwrap();
            assert!(matches!(
                lease.open_existing_native_state(),
                Err(NativeStateDirError::Unsafe)
            ));
            assert!(fs::read_dir(&other).unwrap().next().is_none());
            fs::remove_file(&leaf).unwrap();

            fs::write(&leaf, b"synthetic").unwrap();
            fs::set_permissions(&leaf, fs::Permissions::from_mode(0o600)).unwrap();
            assert!(matches!(
                lease.open_existing_native_state(),
                Err(NativeStateDirError::Unsafe)
            ));
            assert_eq!(fs::read(&leaf).unwrap(), b"synthetic");
            fs::remove_file(&leaf).unwrap();

            private_dir(&leaf);
            fs::set_permissions(&leaf, fs::Permissions::from_mode(0o750)).unwrap();
            assert!(matches!(
                lease.open_existing_native_state(),
                Err(NativeStateDirError::Unsafe)
            ));
            assert!(fs::read_dir(&leaf).unwrap().next().is_none());
        }

        #[test]
        fn detached_directory_is_not_an_admitted_state_root() {
            let scratch = Scratch::new();
            let leaf = scratch.0.join(STATE_DIR);
            private_dir(&leaf);
            let fd = open(
                &leaf,
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY,
                Mode::empty(),
            )
            .unwrap();
            fs::remove_dir(&leaf).unwrap();
            assert_eq!(
                private_identity(&fd, geteuid().as_raw(), true),
                Err(NativeStateDirError::Unavailable)
            );
        }

        #[test]
        fn racing_name_changes_never_become_absence_or_new_authority() {
            let old = Some((1, 2));
            let other = Some((1, 3));
            assert_eq!(unchanged(None, None), Ok(()));
            assert_eq!(unchanged(old, old), Ok(()));
            for (first, second) in [(None, old), (old, None), (old, other)] {
                assert_eq!(
                    unchanged(first, second),
                    Err(NativeStateDirError::Unavailable)
                );
            }
        }

        #[test]
        fn openat2_policy_separates_permissions_mount_and_unavailable() {
            assert!(LOOKUP.contains(
                ResolveFlags::BENEATH
                    | ResolveFlags::NO_SYMLINKS
                    | ResolveFlags::NO_MAGICLINKS
                    | ResolveFlags::NO_XDEV
            ));
            assert_eq!(
                open_error(Errno::ACCESS),
                NativeStateDirError::PermissionDenied
            );
            assert_eq!(
                open_error(Errno::PERM),
                NativeStateDirError::PermissionDenied
            );
            assert_eq!(open_error(Errno::XDEV), NativeStateDirError::Unsafe);
            assert_eq!(open_error(Errno::LOOP), NativeStateDirError::Unsafe);
            assert_eq!(open_error(Errno::NOTDIR), NativeStateDirError::Unsafe);
            assert_eq!(open_error(Errno::NOSYS), NativeStateDirError::Unsupported);
            assert_eq!(open_error(Errno::AGAIN), NativeStateDirError::Unavailable);
        }
    }
}
