#![forbid(unsafe_code)]
//! Experimental profile lease for the unshipped native Core.

use std::path::Path;

mod native_state;

#[cfg(windows)]
pub use comgu_windows_owner_fs::{
    HeldEditRoot, VerifiedWorkspaceEdit, WorkspaceEditAuthority, WorkspaceEditFailure,
    workspace_directory_identity,
};
#[cfg(windows)]
pub use comgu_windows_owner_fs::{
    HeldTailscaleRecordStore, HeldZrokRecordStore, HostedTailscaleRecord, HostedZrokRecord,
    open_provider_secret, private_settings_profile_is_installed, private_settings_setup_available,
    read_private_settings, seal_provider_secret, write_private_settings,
};
pub use native_state::{NativeStateDir, NativeStateDirError};

#[cfg(windows)]
pub use comgu_windows_owner_fs::{
    ApprovedDisabledConnectorDefaults, ApprovedLocalWorkspacePreview, ApprovedPrepareLocalCoreMcp,
    ApprovedVerifyLocalCoreMcp, ApprovedWorkspaceInspection, CompletedLocalWorkspaceRead,
    DisabledConnectorOutcome, DisabledConnectorWriteError, FirstRunRefusal,
    HeldLocalWorkspaceQualification, LocalWorkspacePreview, LocalWorkspacePreviewOffer,
    PrepareLocalMcpError, PreparedLocalCoreMcp, VerifiedDisabledConnectorDefaults,
    VerifiedLocalCoreMcp, VerifyLocalMcpError,
};

#[cfg(unix)]
const LOCK_NAME: &str = ".v5-profile.lock";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseError {
    Busy,
    UnsafeProfile,
    Unavailable,
    Unsupported,
}

/// Owns a v5-only profile admission lease. No v4 lock is opened or changed.
///
/// A holder must use the checked constructor, even on an unsupported target.
/// ```compile_fail
/// let _ = comgu_profile::ProfileLease {};
/// ```
#[cfg_attr(not(windows), derive(Debug))]
pub struct ProfileLease {
    #[cfg(unix)]
    _directory: rustix::fd::OwnedFd,
    #[cfg(unix)]
    _lock: std::fs::File,
    #[cfg(windows)]
    _windows_guard: WindowsGuard,
    #[cfg(not(any(unix, windows)))]
    _unsupported: std::convert::Infallible,
}

#[cfg(windows)]
enum WindowsGuard {
    FirstRun {
        _guard: comgu_windows_owner_fs::HeldInternalFirstRun,
    },
    Existing {
        _guard: comgu_windows_owner_fs::HeldInternalExisting,
    },
    CommittedFresh {
        _guard: comgu_windows_owner_fs::CommittedFreshLocalDefaults,
    },
    ExistingDefaults {
        _guard: comgu_windows_owner_fs::HeldExistingLocalDefaults,
    },
}

#[cfg(windows)]
impl std::fmt::Debug for ProfileLease {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ProfileLease { .. }")
    }
}

impl ProfileLease {
    /// The path comes from an already authorized, local v5 profile selector.
    /// This does not authorize a path supplied by an RPC caller. Opening the
    /// last directory component and its lock are no-follow operations.
    #[cfg(unix)]
    pub fn try_acquire(profile: &Path) -> Result<Self, LeaseError> {
        use rustix::fs::{Mode, OFlags, open};
        use std::os::unix::ffi::OsStrExt;

        let raw = profile.as_os_str().as_bytes();
        // Reject spellings that would make the requested profile cease to be
        // the actual last component seen by the no-follow directory open.
        if raw.len() < 2
            || raw[0] != b'/'
            || raw[1..]
                .split(|byte| *byte == b'/')
                .any(|part| part.is_empty() || part == b"." || part == b"..")
        {
            return Err(LeaseError::UnsafeProfile);
        }
        let directory = open(
            profile,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| LeaseError::UnsafeProfile)?;
        Self::lock_in_directory(directory)
    }

    /// Workspace owner boundary: consume an already opened, authorized local v5
    /// profile directory. Only a trusted selector can establish that authority;
    /// Unix descriptor flags, owner and permissions do not select a profile or
    /// authorize a request. Never pass a caller-supplied or legacy profile.
    ///
    /// The descriptor must be owned and close-on-exec. The target is checked at
    /// admission, not reopened by path. No lock is created before these checks.
    ///
    /// ```compile_fail
    /// use comgu_profile::ProfileLease;
    /// use std::os::fd::OwnedFd;
    /// fn borrowed_is_not_accepted(directory: &OwnedFd) {
    ///     let _ = ProfileLease::try_acquire_from_owned_directory(directory);
    /// }
    /// ```
    #[cfg(unix)]
    pub fn try_acquire_from_owned_directory(
        directory: rustix::fd::OwnedFd,
    ) -> Result<Self, LeaseError> {
        let flags = rustix::io::fcntl_getfd(&directory).map_err(|_| LeaseError::Unavailable)?;
        require_close_on_exec(flags)?;
        Self::lock_in_directory(directory)
    }

    #[cfg(unix)]
    fn lock_in_directory(directory: rustix::fd::OwnedFd) -> Result<Self, LeaseError> {
        use rustix::fs::{AtFlags, FileType, Mode, OFlags, fstat, openat, statat};
        use rustix::process::geteuid;
        use std::fs::TryLockError;

        let profile_stat = fstat(&directory).map_err(|_| LeaseError::Unavailable)?;
        let owner = geteuid().as_raw();
        if FileType::from_raw_mode(profile_stat.st_mode) != FileType::Directory
            || profile_stat.st_uid != owner
            || profile_stat.st_mode & 0o077 != 0
        {
            return Err(LeaseError::UnsafeProfile);
        }

        // No truncation and no unconditional unlink: process loss releases the
        // kernel lock on this inode. Removing the file could split ownership.
        let fd = openat(
            &directory,
            LOCK_NAME,
            OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|_| LeaseError::UnsafeProfile)?;
        let lock_stat = fstat(&fd).map_err(|_| LeaseError::Unavailable)?;
        if FileType::from_raw_mode(lock_stat.st_mode) != FileType::RegularFile
            || lock_stat.st_uid != owner
            || lock_stat.st_mode & 0o077 != 0
            || lock_stat.st_nlink != 1
        {
            return Err(LeaseError::UnsafeProfile);
        }
        let lock = std::fs::File::from(fd);
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(LeaseError::Busy),
            Err(TryLockError::Error(_)) => return Err(LeaseError::Unavailable),
        }
        let current = statat(&directory, LOCK_NAME, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|_| LeaseError::UnsafeProfile)?;
        if current.st_dev != lock_stat.st_dev
            || current.st_ino != lock_stat.st_ino
            || current.st_nlink != 1
            || current.st_uid != owner
            || current.st_mode & 0o077 != 0
        {
            return Err(LeaseError::UnsafeProfile);
        }
        Ok(Self {
            _directory: directory,
            _lock: lock,
        })
    }

    /// Fixed Linux-only hosted zrok state leaf under the actual leased
    /// directory. No arbitrary path input, no ownership/ACL changes and no
    /// adoption of an unexpected object after a racing create.
    #[cfg(target_os = "linux")]
    pub fn open_zrok_owner_dir(
        &self,
        create: bool,
    ) -> Result<Option<rustix::fd::OwnedFd>, LeaseError> {
        self.open_fixed_owner_dir("gemini-zrok-native", create)
    }

    /// Separate held private Tailscale owner directory. No zrok state is read.
    #[cfg(target_os = "linux")]
    pub fn open_tailscale_owner_dir(
        &self,
        create: bool,
    ) -> Result<Option<rustix::fd::OwnedFd>, LeaseError> {
        self.open_fixed_owner_dir("gemini-tailscale-native", create)
    }

    /// Existing generic gateway directory, never a creation or repair path.
    #[cfg(target_os = "linux")]
    pub fn open_retained_gemini_dir(&self) -> Result<Option<rustix::fd::OwnedFd>, LeaseError> {
        self.open_fixed_owner_dir("gemini", false)
    }

    #[cfg(target_os = "linux")]
    fn open_fixed_owner_dir(
        &self,
        name: &str,
        create: bool,
    ) -> Result<Option<rustix::fd::OwnedFd>, LeaseError> {
        use rustix::fs::{AtFlags, FileType, Mode, OFlags, fstat, mkdirat, openat, statat};
        use rustix::io::Errno;
        let owner = rustix::process::geteuid().as_raw();
        let parent = fstat(&self._directory).map_err(|_| LeaseError::Unavailable)?;
        if FileType::from_raw_mode(parent.st_mode) != FileType::Directory
            || parent.st_uid != owner
            || parent.st_mode & 0o077 != 0
        {
            return Err(LeaseError::UnsafeProfile);
        }
        let open = || {
            openat(
                &self._directory,
                name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
        };
        let directory = match open() {
            Ok(fd) => fd,
            Err(Errno::NOENT) if !create => return Ok(None),
            Err(Errno::NOENT) => {
                mkdirat(&self._directory, name, Mode::RWXU)
                    .map_err(|_| LeaseError::UnsafeProfile)?;
                rustix::fs::fsync(&self._directory).map_err(|_| LeaseError::Unavailable)?;
                open().map_err(|_| LeaseError::UnsafeProfile)?
            }
            Err(_) => return Err(LeaseError::UnsafeProfile),
        };
        let admitted = fstat(&directory).map_err(|_| LeaseError::Unavailable)?;
        let named = statat(&self._directory, name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|_| LeaseError::UnsafeProfile)?;
        if FileType::from_raw_mode(admitted.st_mode) != FileType::Directory
            || admitted.st_uid != owner
            || admitted.st_mode & 0o7777 != 0o700
            || admitted.st_dev != parent.st_dev
            || admitted.st_ino == 0
            || named.st_dev != admitted.st_dev
            || named.st_ino != admitted.st_ino
        {
            return Err(LeaseError::UnsafeProfile);
        }
        Ok(Some(directory))
    }

    /// Recheck that the lexical owner-selected profile still names this
    /// already leased directory rather than an alias or replacement.
    #[cfg(target_os = "linux")]
    pub fn owns_zrok_profile(&self, profile: &Path) -> bool {
        use rustix::fs::{Mode, OFlags, fstat, open};
        let Ok(canonical) = std::fs::canonicalize(profile) else {
            return false;
        };
        if canonical != profile {
            return false;
        }
        let Ok(fd) = open(
            profile,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) else {
            return false;
        };
        let (Ok(actual), Ok(held)) = (fstat(&fd), fstat(&self._directory)) else {
            return false;
        };
        actual.st_dev == held.st_dev
            && actual.st_ino == held.st_ino
            && actual.st_uid == rustix::process::geteuid().as_raw()
            && actual.st_mode & 0o077 == 0
    }

    /// Transfers the genuine Windows first-run guard and its already held lock.
    ///
    /// The guard came from a separate admitted owner. This neither discovers nor
    /// creates a profile, opens native state, or starts a runtime. It retains
    /// the whole guard intact; dropping the lease releases it.
    ///
    /// ```compile_fail
    /// use comgu_profile::ProfileLease;
    /// use comgu_windows_owner_fs::HeldInternalFirstRun;
    /// fn borrowed_is_not_accepted(guard: &HeldInternalFirstRun) {
    ///     let _ = ProfileLease::from_windows_first_run(guard);
    /// }
    /// ```
    #[cfg(windows)]
    #[must_use = "dropping the lease releases the held first-run lock"]
    pub fn from_windows_first_run(guard: comgu_windows_owner_fs::HeldInternalFirstRun) -> Self {
        Self {
            _windows_guard: WindowsGuard::FirstRun { _guard: guard },
        }
    }

    /// Move an actual committed fresh local setup and its still-held Windows lock.
    ///
    /// This retains both record observation and ownership through drain. It
    /// neither issues an established profile nor makes an IPC or provider ready.
    ///
    /// ```compile_fail
    /// use comgu_profile::ProfileLease;
    /// use comgu_windows_owner_fs::HeldInternalFirstRun;
    /// fn unspent_is_not_committed(fresh: HeldInternalFirstRun) {
    ///     let _ = ProfileLease::from_windows_committed_fresh(fresh);
    /// }
    /// ```
    #[cfg(windows)]
    #[must_use = "dropping the lease releases the committed first-run lock"]
    pub fn from_windows_committed_fresh(
        guard: comgu_windows_owner_fs::CommittedFreshLocalDefaults,
    ) -> Self {
        Self {
            _windows_guard: WindowsGuard::CommittedFresh { _guard: guard },
        }
    }

    /// Transfer an already reopened established v5 directory and exclusive lock.
    ///
    /// This cannot initialize a new profile or make a pooled path an owner.
    /// Native state access and public Windows startup remain unsupported.
    ///
    /// ```compile_fail
    /// use comgu_profile::ProfileLease;
    /// use comgu_windows_owner_fs::HeldInternalExisting;
    /// fn borrowed_is_not_accepted(guard: &HeldInternalExisting) {
    ///     let _ = ProfileLease::from_windows_existing(guard);
    /// }
    /// ```
    #[cfg(windows)]
    #[must_use = "dropping the lease releases the reopened v5 lock"]
    pub fn from_windows_existing(guard: comgu_windows_owner_fs::HeldInternalExisting) -> Self {
        Self {
            _windows_guard: WindowsGuard::Existing { _guard: guard },
        }
    }

    /// Own the verified existing settings observation and its same Windows lock.
    /// This is not provider/IPC readiness or a new installed-role authorization.
    #[cfg(windows)]
    #[must_use = "dropping the lease releases the verified existing lock"]
    pub fn from_windows_existing_local_defaults(
        guard: comgu_windows_owner_fs::HeldExistingLocalDefaults,
    ) -> Self {
        Self {
            _windows_guard: WindowsGuard::ExistingDefaults { _guard: guard },
        }
    }

    /// Consume one deliberate private Windows disabled-record decision on the
    /// original live profile owner. No generic settings or credential access.
    #[cfg(windows)]
    pub fn save_disabled_connector_defaults(
        &self,
        permit: ApprovedDisabledConnectorDefaults,
    ) -> Result<VerifiedDisabledConnectorDefaults, DisabledConnectorWriteError> {
        match &self._windows_guard {
            WindowsGuard::CommittedFresh { _guard } => {
                _guard.save_disabled_connector_defaults(permit)
            }
            WindowsGuard::ExistingDefaults { _guard } => {
                _guard.save_disabled_connector_defaults(permit)
            }
            WindowsGuard::FirstRun { .. } | WindowsGuard::Existing { .. } => {
                Err(DisabledConnectorWriteError::NotPublished(
                    comgu_windows_owner_fs::FirstRunRefusal::Unsafe,
                ))
            }
        }
    }

    /// Consume a distinct Core-only decision while owning the same live
    /// installed activation. This does not permit retrieving or using a key.
    #[cfg(windows)]
    pub fn prepare_local_core_mcp(
        &self,
        permit: ApprovedPrepareLocalCoreMcp,
    ) -> Result<PreparedLocalCoreMcp, PrepareLocalMcpError> {
        match &self._windows_guard {
            WindowsGuard::CommittedFresh { _guard } => _guard.prepare_local_core_mcp(permit),
            WindowsGuard::ExistingDefaults { _guard } => _guard.prepare_local_core_mcp(permit),
            WindowsGuard::FirstRun { .. } | WindowsGuard::Existing { .. } => Err(
                PrepareLocalMcpError::NotPublished(comgu_windows_owner_fs::FirstRunRefusal::Unsafe),
            ),
        }
    }

    /// Read-only verification under the original approved Windows owner.
    /// A positive result grants neither the key nor activation permission.
    /// Metadata-only native qualification under the same committed owner.
    #[cfg(windows)]
    pub fn inspect_local_workspace(
        &self,
        permit: ApprovedWorkspaceInspection,
    ) -> Result<(HeldLocalWorkspaceQualification, LocalWorkspacePreviewOffer), FirstRunRefusal>
    {
        match &self._windows_guard {
            WindowsGuard::CommittedFresh { _guard } => _guard.inspect_local_workspace(permit),
            WindowsGuard::ExistingDefaults { _guard } => _guard.inspect_local_workspace(permit),
            _ => Err(FirstRunRefusal::Unsafe),
        }
    }

    /// Read only the matching qualified object after distinct actual consent.
    #[cfg(windows)]
    pub fn preview_local_workspace(
        &self,
        qualified: HeldLocalWorkspaceQualification,
        permit: ApprovedLocalWorkspacePreview,
    ) -> Result<CompletedLocalWorkspaceRead, FirstRunRefusal> {
        match &self._windows_guard {
            WindowsGuard::CommittedFresh { _guard } => {
                _guard.preview_local_workspace(qualified, permit)
            }
            WindowsGuard::ExistingDefaults { _guard } => {
                _guard.preview_local_workspace(qualified, permit)
            }
            _ => Err(FirstRunRefusal::Unsafe),
        }
    }

    #[cfg(windows)]
    pub fn verify_local_core_mcp(
        &self,
        permit: ApprovedVerifyLocalCoreMcp,
    ) -> Result<VerifiedLocalCoreMcp<'_>, VerifyLocalMcpError> {
        match &self._windows_guard {
            WindowsGuard::CommittedFresh { _guard } => _guard.verify_local_core_mcp(permit),
            WindowsGuard::ExistingDefaults { _guard } => _guard.verify_local_core_mcp(permit),
            WindowsGuard::FirstRun { .. } | WindowsGuard::Existing { .. } => Err(
                VerifyLocalMcpError::NotVerified(comgu_windows_owner_fs::FirstRunRefusal::Unsafe),
            ),
        }
    }

    /// Confirm this exact installed Windows profile is still held by the
    /// ordinary committed owner, without opening or acquiring another lock.
    #[cfg(windows)]
    pub fn owns_zrok_profile(&self, profile: &Path) -> bool {
        self.hosted_zrok_records()
            .is_ok_and(|records| records.owns_profile(profile))
    }

    /// Exact closed hosted OAuth record store from the original committed
    /// owner, not a caller-supplied directory or another acquired lock.
    #[cfg(windows)]
    pub fn hosted_zrok_records(&self) -> Result<HeldZrokRecordStore, FirstRunRefusal> {
        match &self._windows_guard {
            WindowsGuard::CommittedFresh { _guard } => _guard.hosted_zrok_records(),
            WindowsGuard::ExistingDefaults { _guard } => _guard.hosted_zrok_records(),
            _ => Err(FirstRunRefusal::Unsafe),
        }
    }

    #[cfg(windows)]
    pub fn hosted_tailscale_records(&self) -> Result<HeldTailscaleRecordStore, FirstRunRefusal> {
        match &self._windows_guard {
            WindowsGuard::CommittedFresh { _guard } => _guard.hosted_tailscale_records(),
            WindowsGuard::ExistingDefaults { _guard } => _guard.hosted_tailscale_records(),
            _ => Err(FirstRunRefusal::Unsafe),
        }
    }

    /// No fall-through to a best-effort lock on an unqualified platform.
    #[cfg(not(unix))]
    pub fn try_acquire(_profile: &Path) -> Result<Self, LeaseError> {
        Err(LeaseError::Unsupported)
    }
}

#[cfg(unix)]
fn require_close_on_exec(flags: rustix::io::FdFlags) -> Result<(), LeaseError> {
    if flags.contains(rustix::io::FdFlags::CLOEXEC) {
        Ok(())
    } else {
        Err(LeaseError::UnsafeProfile)
    }
}

#[cfg(unix)]
impl Drop for ProfileLease {
    fn drop(&mut self) {
        // Closing one handle can leave the shared kernel file description
        // alive briefly in a concurrent fork. Explicitly end ownership before
        // dropping the handle. A killed process still relies on kernel close.
        let _ = self._lock.unlock();
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn windows_path_acquisition_remains_unsupported() {
        assert_eq!(
            ProfileLease::try_acquire(Path::new("")).unwrap_err(),
            LeaseError::Unsupported
        );
    }

    #[test]
    fn windows_held_first_run_lease_is_owned_and_send() {
        fn assert_send<T: Send>() {}
        assert_send::<ProfileLease>();
        let _: fn(comgu_windows_owner_fs::HeldInternalFirstRun) -> ProfileLease =
            ProfileLease::from_windows_first_run;
    }

    #[test]
    fn windows_committed_fresh_lease_owns_the_phase_bound_setup() {
        fn assert_send<T: Send>() {}
        assert_send::<comgu_windows_owner_fs::CommittedFreshLocalDefaults>();
        let _: fn(comgu_windows_owner_fs::CommittedFreshLocalDefaults) -> ProfileLease =
            ProfileLease::from_windows_committed_fresh;
    }

    #[test]
    fn windows_reopened_lease_accepts_only_the_owned_existing_guard() {
        fn assert_send<T: Send>() {}
        assert_send::<comgu_windows_owner_fs::HeldInternalExisting>();
        let _: fn(comgu_windows_owner_fs::HeldInternalExisting) -> ProfileLease =
            ProfileLease::from_windows_existing;
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::DirBuilderExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Profile(PathBuf);
    impl Profile {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "comgu-v5-profile-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Profile {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn open_synthetic_directory(path: &Path) -> rustix::fd::OwnedFd {
        use rustix::fs::{Mode, OFlags, open};
        open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap()
    }

    #[test]
    fn approved_fd_lease_stays_on_selected_directory_after_path_replacement() {
        let scratch = Profile::new();
        let selected = scratch.0.join("selected");
        let moved = scratch.0.join("moved");
        fs::DirBuilder::new().mode(0o700).create(&selected).unwrap();
        let descriptor = open_synthetic_directory(&selected);
        fs::rename(&selected, &moved).unwrap();
        fs::DirBuilder::new().mode(0o700).create(&selected).unwrap();

        let lease = ProfileLease::try_acquire_from_owned_directory(descriptor).unwrap();
        assert!(moved.join(LOCK_NAME).is_file());
        assert!(!selected.join(LOCK_NAME).exists());
        assert_eq!(
            ProfileLease::try_acquire_from_owned_directory(open_synthetic_directory(&moved))
                .unwrap_err(),
            LeaseError::Busy
        );
        assert_eq!(
            ProfileLease::try_acquire(&moved).unwrap_err(),
            LeaseError::Busy
        );

        drop(lease);
        let next = ProfileLease::try_acquire_from_owned_directory(open_synthetic_directory(&moved))
            .unwrap();
        drop(next);
        assert!(!selected.join(LOCK_NAME).exists());
    }

    #[test]
    fn approved_fd_checks_current_type_and_private_mode_before_creating_lock() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Profile::new();
        let inert = scratch.0.join("inert");
        fs::write(&inert, b"synthetic").unwrap();
        fs::set_permissions(&inert, fs::Permissions::from_mode(0o600)).unwrap();
        let file = fs::File::open(inert).unwrap().into();
        assert_eq!(
            ProfileLease::try_acquire_from_owned_directory(file).unwrap_err(),
            LeaseError::UnsafeProfile
        );

        let previously_private = open_synthetic_directory(&scratch.0);
        fs::set_permissions(&scratch.0, fs::Permissions::from_mode(0o750)).unwrap();
        assert_eq!(
            ProfileLease::try_acquire_from_owned_directory(previously_private).unwrap_err(),
            LeaseError::UnsafeProfile
        );
        assert!(!scratch.0.join(LOCK_NAME).exists());
    }

    #[test]
    fn approved_fd_uses_same_nofollow_lock_boundary_as_path_wrapper() {
        use std::os::unix::fs::symlink;
        let scratch = Profile::new();
        let inert = scratch.0.join("inert");
        fs::write(&inert, b"synthetic").unwrap();
        let lock = scratch.0.join(LOCK_NAME);
        symlink(&inert, &lock).unwrap();
        let descriptor = open_synthetic_directory(&scratch.0);

        assert_eq!(
            ProfileLease::try_acquire_from_owned_directory(descriptor).unwrap_err(),
            LeaseError::UnsafeProfile
        );
        assert!(fs::symlink_metadata(lock).unwrap().is_symlink());
        assert_eq!(fs::read(inert).unwrap(), b"synthetic");
    }

    #[test]
    fn supplied_descriptor_policy_requires_close_on_exec() {
        use rustix::io::FdFlags;
        assert_eq!(require_close_on_exec(FdFlags::CLOEXEC), Ok(()));
        assert_eq!(
            require_close_on_exec(FdFlags::empty()),
            Err(LeaseError::UnsafeProfile)
        );
    }

    #[test]
    fn second_owner_is_denied_and_close_allows_reacquisition() {
        let profile = Profile::new();
        let first = ProfileLease::try_acquire(&profile.0).unwrap();
        assert_eq!(
            ProfileLease::try_acquire(&profile.0).unwrap_err(),
            LeaseError::Busy
        );
        drop(first);
        let second = ProfileLease::try_acquire(&profile.0).unwrap();
        assert!(profile.0.join(LOCK_NAME).exists());
        drop(second);
    }

    #[test]
    fn drop_releases_even_if_the_kernel_file_description_is_still_referenced() {
        let profile = Profile::new();
        let first = ProfileLease::try_acquire(&profile.0).unwrap();
        // A fork can briefly retain such a reference prior to exec, even when
        // the descriptor is marked close-on-exec.
        let duplicate = first._lock.try_clone().unwrap();
        drop(first);
        let next = ProfileLease::try_acquire(&profile.0).unwrap();
        drop(duplicate);
        drop(next);
    }

    #[test]
    fn rejects_shareable_directory_and_symlink_without_mutating_targets() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let profile = Profile::new();
        fs::set_permissions(&profile.0, fs::Permissions::from_mode(0o750)).unwrap();
        assert_eq!(
            ProfileLease::try_acquire(&profile.0).unwrap_err(),
            LeaseError::UnsafeProfile
        );
        assert!(!profile.0.join(LOCK_NAME).exists());
        fs::set_permissions(&profile.0, fs::Permissions::from_mode(0o700)).unwrap();
        let other = Profile::new();
        let target = other.0.join("inert");
        fs::write(&target, b"unchanged").unwrap();
        symlink(&target, profile.0.join(LOCK_NAME)).unwrap();
        assert!(ProfileLease::try_acquire(&profile.0).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"unchanged");
        let directory_link = other.0.join("profile");
        symlink(&profile.0, &directory_link).unwrap();
        assert!(ProfileLease::try_acquire(&directory_link).is_err());
    }
    const FIXTURE_MARKER: &str = ".comgu-lease-fixture";
    const FIXTURE_MARKER_CONTENT: &[u8] = b"comgu v5 subprocess fixture only";

    // Ordinary test suites ignore this. Accept only a synthetic fixture name,
    // never a caller-provided path, and check its parent-created marker.
    #[test]
    #[ignore = "only the subprocess parent invokes this with a synthetic fixture"]
    fn lease_test_child() {
        use std::io::Write;
        let Ok(name) = std::env::var("COMGU_FIXTURE_PROFILE_NAME") else {
            return;
        };
        let fields: Vec<_> = name.split('-').collect();
        assert!(
            fields.len() == 5
                && fields[..3] == ["comgu", "v5", "profile"]
                && fields[3..].iter().all(|x| !x.is_empty()
                    && x.len() <= 20
                    && x.bytes().all(|b| b.is_ascii_digit()))
        );
        let path = std::env::temp_dir().join(name);
        let marker = path.join(FIXTURE_MARKER);
        let meta = fs::symlink_metadata(&marker).unwrap();
        assert!(meta.is_file() && meta.len() == FIXTURE_MARKER_CONTENT.len() as u64);
        assert_eq!(fs::read(marker).unwrap(), FIXTURE_MARKER_CONTENT);
        let _lease = ProfileLease::try_acquire(&path).unwrap();
        println!("COMGU_FIXTURE_LEASE_READY");
        std::io::stdout().flush().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(10));
    }

    #[test]
    fn kernel_releases_lease_after_owned_test_child_is_killed() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        use std::sync::mpsc;
        use std::time::Duration;

        let profile = Profile::new();
        fs::write(profile.0.join(FIXTURE_MARKER), FIXTURE_MARKER_CONTENT).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::lease_test_child",
                "--ignored",
                "--nocapture",
            ])
            .env("COMGU_FIXTURE_PROFILE_NAME", profile.0.file_name().unwrap())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, ready) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            let saw_ready = BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
                .any(|line| line.contains("COMGU_FIXTURE_LEASE_READY"));
            let _ = send.send(saw_ready);
        });
        let saw_ready = ready.recv_timeout(Duration::from_secs(4)) == Ok(true);
        let observed = ProfileLease::try_acquire(&profile.0);
        let kill = child.kill();
        let status = child.wait();
        reader.join().unwrap();
        assert!(saw_ready, "fixture child did not prove it owned the lease");
        assert_eq!(observed.unwrap_err(), LeaseError::Busy);
        kill.unwrap();
        assert!(!status.unwrap().success());
        assert!(ProfileLease::try_acquire(&profile.0).is_ok());
    }
    #[test]
    fn refuses_non_normal_profile_path_spelling() {
        let profile = Profile::new();
        let mut trailing = profile.0.as_os_str().to_owned();
        trailing.push("/");
        for candidate in [
            PathBuf::from(trailing),
            profile.0.join("."),
            profile.0.join("nested/.."),
        ] {
            assert!(matches!(
                ProfileLease::try_acquire(&candidate),
                Err(LeaseError::UnsafeProfile)
            ));
        }
        assert!(!profile.0.join(LOCK_NAME).exists());
    }
}
