//! Open an established internal v5 namespace without create or recovery.

use super::{
    AdmittedInternalParent, DIRECTORY_NAME, HeldProductProfile, LOCK_NAME, empty_receipt, observe,
    verify_local_ntfs, verify_retained_ids, verify_security,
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
        FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_SYNCHRONOUS_IO_NONALERT,
        NtCreateFile,
    },
};
use windows_sys::Win32::{
    Foundation::{
        GENERIC_WRITE, INVALID_HANDLE_VALUE, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE,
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
    if parent.ancestors.is_empty()
        || parent.information != established.parent
        || !established.is_consistent()
    {
        return Err(ReopenInternalError::Unsafe);
    }

    let account = parent
        .account
        .checked_bytes()
        .map_err(observation_refusal)?;
    let parent_id = observe(&parent.directory, Role::Directory).map_err(observation_refusal)?;
    if parent_id != established.parent {
        return Err(ReopenInternalError::Unsafe);
    }
    verify_local_ntfs(&parent.directory).map_err(observation_refusal)?;
    let profile_dacl =
        ExactDacl::for_object(&parent.account, Role::Directory).map_err(observation_refusal)?;
    let lock_dacl =
        ExactDacl::for_object(&parent.account, Role::Lock).map_err(observation_refusal)?;

    let directory = open_existing_child(&parent.directory, Role::Directory)?;
    let directory_id = observe(&directory, Role::Directory).map_err(observation_refusal)?;
    if directory_id != established.directory {
        return Err(ReopenInternalError::Unsafe);
    }
    verify_local_ntfs(&directory).map_err(observation_refusal)?;
    verify_security(&directory, account, &profile_dacl).map_err(observation_refusal)?;

    let lock = open_existing_child(&directory, Role::Lock)?;
    let lock_id = observe(&lock, Role::Lock).map_err(observation_refusal)?;
    if !established.matches(parent_id, directory_id, lock_id) {
        return Err(ReopenInternalError::Unsafe);
    }
    verify_local_ntfs(&lock).map_err(observation_refusal)?;
    verify_security(&lock, account, &lock_dacl).map_err(observation_refusal)?;

    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err(ReopenInternalError::Busy),
        Err(TryLockError::Error(_)) => return Err(ReopenInternalError::Unavailable),
    }
    let guard = HeldProductProfile {
        lock: Some(lock),
        directory,
        parent,
    };
    let lock = guard
        .lock
        .as_ref()
        .ok_or(ReopenInternalError::Unavailable)?;
    // Recheck the actual retained handles under the lock. This observes the
    // previously qualified namespace at this point, not continuous immunity
    // to another process with authority to change that namespace.
    verify_retained_ids(
        &guard.parent,
        &guard.directory,
        lock,
        established.directory,
        established.lock,
    )
    .map_err(observation_refusal)?;
    let account = guard
        .parent
        .account
        .checked_bytes()
        .map_err(observation_refusal)?;
    verify_security(&guard.directory, account, &profile_dacl).map_err(observation_refusal)?;
    verify_security(lock, account, &lock_dacl).map_err(observation_refusal)?;
    Ok(HeldInternalExisting { _guard: guard })
}

fn observation_refusal(refusal: FirstRunRefusal) -> ReopenInternalError {
    match refusal {
        FirstRunRefusal::Unsafe => ReopenInternalError::Unsafe,
        _ => ReopenInternalError::Unavailable,
    }
}

fn open_existing_child(parent: &File, role: Role) -> Result<File, ReopenInternalError> {
    let (wide, rights, kind): (&[u16], _, _) = match role {
        Role::Directory => (&DIRECTORY_NAME, FILE_TRAVERSE, FILE_DIRECTORY_FILE),
        Role::Lock => (&LOCK_NAME, GENERIC_WRITE, FILE_NON_DIRECTORY_FILE),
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
    // or create an object. No delete sharing, inheritance or backup intent.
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
