//! Open an established internal v5 namespace without create or recovery.

mod restart_state;
pub use restart_state::{
    ApprovedDisabledConnectorDefaults, ApprovedLocalWorkspacePreview, ApprovedPrepareLocalCoreMcp,
    ApprovedVerifyLocalCoreMcp, ApprovedWorkspaceInspection, ConnectorSaveNotice,
    LocalWorkspaceIntent, LocalWorkspacePreviewOffer, LocalWorkspaceResult, PrepareCoreMcpNotice,
    VerifyCoreMcpNotice,
};
pub use restart_state::{
    ApprovedInstalledV5DefaultsRead, ExistingLocalDefaultsError, HeldExistingLocalDefaults,
    HomeCoreObservation, LocalCoreActivationError, LocalCoreDefaults, LocalCoreHomeAttempt,
    LocalCoreHomeOffer, LocalCoreStop, read_existing_local_defaults, run_own_local_core_activation,
    run_own_local_core_hosted, run_own_local_core_start_or_setup, run_own_local_core_with_home,
    run_own_local_core_with_preview,
};
pub use restart_state::{HeldLocalHomeCorePeer, qualify_local_home_core_peer};
pub(super) use restart_state::{
    InstalledFreshOrigin, WorkspacePaintAuthority, WorkspaceReadBinding,
};

use super::{
    AdmittedInternalParent, DIRECTORY_NAME, HeldProductProfile, LOCK_NAME, RetainedProfileAnchor,
    empty_receipt, fresh_setup::refuse_observed_offline, observe, verify_local_ntfs,
    verify_retained_ids, verify_security,
};
use crate::{
    FirstRunRefusal,
    policy::{EstablishedIdentity, ExactDacl, Role},
};
use std::{
    fs::{File, TryLockError},
    mem::{size_of, size_of_val},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};
use windows_sys::Wdk::{
    Foundation::OBJECT_ATTRIBUTES,
    Storage::FileSystem::{
        FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_NO_RECALL,
        FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
    },
};
use windows_sys::Win32::{
    Foundation::{
        GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE,
        STATUS_OBJECT_NAME_NOT_FOUND, STATUS_REPARSE_POINT_ENCOUNTERED, STATUS_SUCCESS,
        UNICODE_STRING,
    },
    Storage::FileSystem::{
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, READ_CONTROL,
        SYNCHRONIZE,
    },
};

// IO_STATUS_BLOCK.Information: FILE_OPENED, never FILE_CREATED.
const FILE_OPENED: usize = 1;

/// A separately authorized binding of an already established clean v5 owner.
///
/// There is no current issuer. A future trusted coordinator must prove a still
/// qualified local parent and a committed v5 setup bound to these exact current
/// objects. A caller's path, a marker, an old profile, a stored ID, or the
/// preliminary folder evidence cannot construct this type or prove setup.
/// This adapter does not inspect, accept or recover any setup/legacy record.
pub struct AdmittedExistingInternalProfile {
    parent: AdmittedInternalParent,
    established: EstablishedIdentity,
}

/// The reopened product directory and its acquired exclusive lock.
///
/// Retains the same owned lifetime as the first-run guard but cannot serve as
/// first-run evidence. No raw handle, path, settings, or readiness is exposed.
pub struct HeldInternalExisting {
    _guard: HeldProductProfile,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReopenInternalError {
    /// A fixed required name is absent; this is not permission to create it.
    Missing,
    /// Location, object, type, or protected ownership did not qualify.
    Unsafe,
    /// A required observation or open did not complete as expected.
    Unavailable,
    /// Only a true kernel lock that would block is reported as busy.
    Busy,
}

/// Reopen only the established internal v5 directory and its existing lock.
///
/// No directory, file, marker or settings is created, repaired, or adopted.
/// The result confers neither a new grant nor access to v5 storage or startup.
pub fn reopen_internal_profile(
    admission: AdmittedExistingInternalProfile,
) -> Result<HeldInternalExisting, ReopenInternalError> {
    let AdmittedExistingInternalProfile {
        parent,
        established,
    } = admission;
    match lock_existing_profile(parent.anchor, ExistingExpectation::Bound(established))? {
        ExistingProfileProbe::Locked(locked) => Ok(HeldInternalExisting {
            _guard: locked.guard,
        }),
        ExistingProfileProbe::RootAbsent(_) => Err(ReopenInternalError::Missing),
    }
}

#[derive(Clone, Copy)]
enum ExistingExpectation {
    Bound(EstablishedIdentity),
    LocalDefaultsRead,
}

impl ExistingExpectation {
    fn bound(self) -> Option<EstablishedIdentity> {
        match self {
            Self::Bound(identity) => Some(identity),
            Self::LocalDefaultsRead => None,
        }
    }

    fn directory_options(self) -> u32 {
        match self {
            Self::Bound(_) => FILE_DIRECTORY_FILE,
            Self::LocalDefaultsRead => FILE_OPEN_NO_RECALL,
        }
    }

    fn lock_access(self) -> u32 {
        match self {
            Self::Bound(_) => GENERIC_WRITE,
            Self::LocalDefaultsRead => GENERIC_READ,
        }
    }

    fn lock_options(self) -> u32 {
        match self {
            Self::Bound(_) => FILE_NON_DIRECTORY_FILE,
            Self::LocalDefaultsRead => FILE_NON_DIRECTORY_FILE | FILE_OPEN_NO_RECALL,
        }
    }

    fn verify_metadata(self, file: &File) -> Result<(), FirstRunRefusal> {
        match self {
            Self::Bound(_) => Ok(()),
            Self::LocalDefaultsRead => refuse_observed_offline(file),
        }
    }
}

// Scope is supplied by a real distinct owner-side admission before any open.
// A live lock and an observed tuple alone confer no existing setup authority.
struct LockedExistingProfile {
    guard: HeldProductProfile,
    identity: EstablishedIdentity,
}

enum ExistingProfileProbe {
    Locked(LockedExistingProfile),
    RootAbsent(RetainedProfileAnchor),
}

fn lock_existing_profile(
    parent: RetainedProfileAnchor,
    expected: ExistingExpectation,
) -> Result<ExistingProfileProbe, ReopenInternalError> {
    use ReopenInternalError::Unsafe;
    let bound = expected.bound();
    if parent.ancestors.is_empty()
        || bound.is_some_and(|value| parent.information != value.parent || !value.is_consistent())
    {
        return Err(Unsafe);
    }

    let account = parent
        .account
        .checked_bytes()
        .map_err(observation_refusal)?;
    let parent_id = observe(&parent.directory, Role::Directory).map_err(observation_refusal)?;
    if parent_id != parent.information {
        return Err(Unsafe);
    }
    verify_local_ntfs(&parent.directory).map_err(observation_refusal)?;
    expected
        .verify_metadata(&parent.directory)
        .map_err(observation_refusal)?;
    let profile_dacl =
        ExactDacl::for_object(&parent.account, Role::Directory).map_err(observation_refusal)?;
    let lock_dacl =
        ExactDacl::for_object(&parent.account, Role::Lock).map_err(observation_refusal)?;

    // Only absence of the fixed first child under the qualified live parent
    // is fresh-setup evidence. Missing lock and all later failures stay errors.
    let directory = match open_existing_child(&parent.directory, Role::Directory, expected) {
        Ok(directory) => directory,
        Err(ReopenInternalError::Missing) => return Ok(ExistingProfileProbe::RootAbsent(parent)),
        Err(error) => return Err(error),
    };
    let directory_id = observe(&directory, Role::Directory).map_err(observation_refusal)?;
    if !directory_id.is_distinct_child_of(parent_id)
        || bound.is_some_and(|value| value.directory != directory_id)
    {
        return Err(Unsafe);
    }
    verify_local_ntfs(&directory).map_err(observation_refusal)?;
    expected
        .verify_metadata(&directory)
        .map_err(observation_refusal)?;
    verify_security(&directory, account, &profile_dacl).map_err(observation_refusal)?;

    let lock = open_existing_child(&directory, Role::Lock, expected)?;
    let lock_id = observe(&lock, Role::Lock).map_err(observation_refusal)?;
    let identity = EstablishedIdentity {
        parent: parent_id,
        directory: directory_id,
        lock: lock_id,
    };
    if !identity.is_consistent()
        || bound.is_some_and(|value| !value.matches(parent_id, directory_id, lock_id))
    {
        return Err(Unsafe);
    }
    verify_local_ntfs(&lock).map_err(observation_refusal)?;
    expected
        .verify_metadata(&lock)
        .map_err(observation_refusal)?;
    verify_security(&lock, account, &lock_dacl).map_err(observation_refusal)?;

    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err(ReopenInternalError::Busy),
        Err(TryLockError::Error(_)) => return Err(ReopenInternalError::Unavailable),
    }
    let guard = HeldProductProfile::new(lock, directory, parent);
    let lock = guard
        .lock
        .as_ref()
        .ok_or(ReopenInternalError::Unavailable)?;
    // Point-in-time role observations under this exact kernel lock; there is
    // no claim about other same-authority shell/process activity.
    verify_retained_ids(&guard.parent, &guard.directory, lock, directory_id, lock_id)
        .map_err(observation_refusal)?;
    expected
        .verify_metadata(&guard.parent.directory)
        .map_err(observation_refusal)?;
    expected
        .verify_metadata(&guard.directory)
        .map_err(observation_refusal)?;
    expected
        .verify_metadata(lock)
        .map_err(observation_refusal)?;
    let account = guard
        .parent
        .account
        .checked_bytes()
        .map_err(observation_refusal)?;
    verify_security(&guard.directory, account, &profile_dacl).map_err(observation_refusal)?;
    verify_security(lock, account, &lock_dacl).map_err(observation_refusal)?;
    Ok(ExistingProfileProbe::Locked(LockedExistingProfile {
        guard,
        identity,
    }))
}

fn observation_refusal(refusal: FirstRunRefusal) -> ReopenInternalError {
    match refusal {
        FirstRunRefusal::Unsafe => ReopenInternalError::Unsafe,
        _ => ReopenInternalError::Unavailable,
    }
}

fn open_existing_child(
    parent: &File,
    role: Role,
    expected: ExistingExpectation,
) -> Result<File, ReopenInternalError> {
    let (wide, rights, kind): (&[u16], _, _) = match role {
        Role::Directory => (&DIRECTORY_NAME, FILE_TRAVERSE, expected.directory_options()),
        Role::Lock => (&LOCK_NAME, expected.lock_access(), expected.lock_options()),
    };
    let mut name = [0; DIRECTORY_NAME.len()];
    name[..wide.len()].copy_from_slice(wide);
    let length = size_of_val(wide) as u16;
    let counted = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: name.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &counted,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        SecurityDescriptor: null(),
        SecurityQualityOfService: null(),
    };
    let mut raw = null_mut();
    let mut receipt = empty_receipt();
    // SAFETY: the fixed name is relative to the held ordinary parent, the
    // call uses documented synchronous FILE_OPEN, and all stack slots are
    // live until it completes. FILE_OPEN cannot install a security descriptor
    // or create an object. The settings-read scope asks filters not to recall
    // content on open, with no fallback to a less constrained open. No delete
    // sharing, inheritance or backup intent.
    let status = unsafe {
        NtCreateFile(
            &mut raw,
            rights | FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE,
            &attributes,
            &mut receipt,
            null(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_OPEN,
            kind | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    };
    if status != STATUS_SUCCESS {
        return Err(match status {
            STATUS_OBJECT_NAME_NOT_FOUND if raw.is_null() => ReopenInternalError::Missing,
            STATUS_REPARSE_POINT_ENCOUNTERED => ReopenInternalError::Unsafe,
            _ => ReopenInternalError::Unavailable,
        });
    }
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(ReopenInternalError::Unavailable);
    }
    // SAFETY: only the exact successful call transferred a valid open handle;
    // own it before rejecting any unexpected completion/action receipt.
    let file = File::from(unsafe { OwnedHandle::from_raw_handle(raw) });
    // SAFETY: completed synchronous NtCreateFile uses this status field.
    let completion = unsafe { receipt.Anonymous.Status };
    if completion != STATUS_SUCCESS || receipt.Information != FILE_OPENED {
        return Err(ReopenInternalError::Unavailable);
    }
    Ok(file)
}
