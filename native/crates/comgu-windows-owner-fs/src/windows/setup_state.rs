//! One-time local setup publication under the actual first-run lock.
//!
//! Neither a staged leaf nor committed local defaults grant startup authority,
//! provider configuration, or established-profile admission.

use super::{
    HeldInternalFirstRun, HeldProductProfile, empty_receipt,
    fresh_setup::{AuthorizedFreshLocalDefaultsSetup, refuse_observed_offline},
    observe, prepare_descriptor, queried, verify_local_ntfs, verify_retained_ids, verify_security,
    widen,
};
use crate::{
    FirstRunRefusal,
    policy::{EstablishedIdentity, ExactDacl, Identity, Role},
};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    mem::{align_of, offset_of, size_of, size_of_val},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};
use windows_sys::Wdk::{
    Foundation::OBJECT_ATTRIBUTES,
    Storage::FileSystem::{
        FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_NO_RECALL,
        FILE_RENAME_INFORMATION, FILE_SYNCHRONOUS_IO_NONALERT, FILE_WRITE_THROUGH,
        FileRenameInformation, NtCreateFile, NtSetInformationFile,
    },
};
use windows_sys::Win32::{
    Foundation::{
        GENERIC_READ, GENERIC_WRITE, GetHandleInformation, HANDLE_FLAG_INHERIT,
        INVALID_HANDLE_VALUE, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, STATUS_OBJECT_NAME_COLLISION,
        STATUS_OBJECT_NAME_NOT_FOUND, STATUS_REPARSE_POINT_ENCOUNTERED, STATUS_SUCCESS,
        UNICODE_STRING,
    },
    Security::SECURITY_DESCRIPTOR,
    Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_OFFLINE,
        FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_ID_INFO, FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ, FILE_STANDARD_INFO, FILE_TYPE_DISK, GetFileType, READ_CONTROL,
        SYNCHRONIZE,
    },
};

const STAGED: [u16; b".v5-local-setup.pending".len()] = widen(b".v5-local-setup.pending");
const FINAL: [u16; b".v5-local-setup".len()] = widen(b".v5-local-setup");
const FILE_OPENED: usize = 1;
const FILE_CREATED: usize = 2;

const MARK: &[u8; 16] = b"ComGu5.Local.V1\0";
const RECORD_LEN: usize = 96;
// System appearance, no provider selected or automatic connection; reserved zeroes.
const LOCAL_DEFAULTS: [u8; 8] = [1, 0, 0, 0, 0, 0, 0, 0];

/// The fixed setup publication is not a released provider configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FreshLocalDefaultsError {
    /// This call did not create its setup record.
    NotPublished(FirstRunRefusal),
    /// A staged entry may remain. No cleanup, retry, or adoption is implied.
    StageMayRemain(FirstRunRefusal),
    /// Publication may have taken effect; no committed result may be assumed.
    PublicationUnknown(FirstRunRefusal),
}

/// Local defaults were synced and read back by the same first-run owner.
///
/// Keeps the verified read-only record handle and the same held first-run lock.
/// This phase cannot be unwrapped or recommitted as a fresh guard. No contents,
/// identifiers, paths, or established-profile grant are exposed.
pub struct CommittedFreshLocalDefaults {
    _verified: File,
    _fresh: HeldInternalFirstRun,
}

// The issuer can consume this only from a fully verified writer result.
// Construction stays private to this module; no public access or issuer.
pub(super) struct VerifiedFreshLocalDefaults {
    _sealed: (),
}

/// Publish fixed own-v5 local defaults once under the actual acquired lock.
///
/// Entry requires the genuine combined setup decision in a sealed one-shot
/// permit, not a naked first-run holder. A failure never overwrites or removes
/// any object, and must not cause a silent retry. This is verified per-file
/// sync/publication/readback, not hard-loss or established-restart proof.
pub(super) fn commit_fixed_fresh_defaults(
    permit: AuthorizedFreshLocalDefaultsSetup,
) -> Result<CommittedFreshLocalDefaults, FreshLocalDefaultsError> {
    use FirstRunRefusal::{Occupied, Unavailable, Unsafe};
    use FreshLocalDefaultsError::{NotPublished, PublicationUnknown, StageMayRemain};

    let guard = &permit.held()._guard;
    let held = held_snapshot(guard).map_err(NotPublished)?;
    let account = guard.parent.account.checked_bytes().map_err(NotPublished)?;
    // The protected file DACL has the same two non-inheriting ACEs as the
    // lock; the content and extent validators are intentionally different.
    let dacl = ExactDacl::for_object(&guard.parent.account, Role::Lock).map_err(NotPublished)?;

    if open_leaf(&guard.directory, Leaf::Probe)
        .map_err(|err| NotPublished(err.reason()))?
        .is_some()
    {
        return Err(NotPublished(Occupied));
    }
    let staged_open = open_leaf(
        &guard.directory,
        Leaf::Stage {
            account,
            dacl: &dacl,
            permit: &permit,
        },
    );
    let mut staged = staged_open
        .map_err(|error| match error {
            LeafError::BeforeCreate(reason) => NotPublished(reason),
            LeafError::Uncertain(reason) => StageMayRemain(reason),
        })?
        .ok_or(StageMayRemain(Unavailable))?;
    let staged_id = observe_record_file(&staged, 0, account, &dacl).map_err(StageMayRemain)?;
    let bytes = record_bytes(held, staged_id).ok_or(StageMayRemain(Unsafe))?;

    let stage_io = |_| StageMayRemain(Unavailable);
    permit.revalidate_write().map_err(StageMayRemain)?;
    staged.write_all(&bytes).map_err(stage_io)?;
    staged.sync_all().map_err(stage_io)?;
    verify_record(&mut staged, staged_id, &bytes, account, &dacl).map_err(StageMayRemain)?;
    let current = held_snapshot(guard).map_err(StageMayRemain)?;
    if !held.matches(current.parent, current.directory, current.lock) {
        return Err(StageMayRemain(Unsafe));
    }

    let rename = fixed_rename_input();
    permit.revalidate_write().map_err(StageMayRemain)?;
    publish_without_replace(&staged, &rename).map_err(PublicationUnknown)?;
    staged
        .sync_all()
        .map_err(|_| PublicationUnknown(Unavailable))?;
    drop(staged);
    let mut verified = open_leaf(&guard.directory, Leaf::FinalRead)
        .map_err(|error| PublicationUnknown(error.reason()))?
        .ok_or(PublicationUnknown(Unavailable))?;
    verify_record(&mut verified, staged_id, &bytes, account, &dacl).map_err(PublicationUnknown)?;
    let current = held_snapshot(guard).map_err(PublicationUnknown)?;
    if !held.matches(current.parent, current.directory, current.lock) {
        return Err(PublicationUnknown(Unsafe));
    }
    let proof = VerifiedFreshLocalDefaults { _sealed: () };
    let fresh = permit.into_held_after_verified_commit(proof);
    Ok(CommittedFreshLocalDefaults {
        _verified: verified,
        _fresh: fresh,
    })
}

/// Read fixed, initialized own-v5 local defaults under the independently
/// admitted existing reader's same live lock. No path or state replay.
/// Only the crate's Windows held-owner adapter sees the retained file; it
/// must keep that file with the same guard and cannot issue a grant from it.
pub(super) fn open_verified_local_defaults(
    guard: &HeldProductProfile,
    expected: EstablishedIdentity,
) -> Result<Option<File>, FirstRunRefusal> {
    use FirstRunRefusal::Unsafe;
    let before = read_defaults_snapshot(guard)?;
    if !expected.matches(before.parent, before.directory, before.lock) {
        return Err(Unsafe);
    }
    let account = guard.parent.account.checked_bytes()?;
    let dacl = ExactDacl::for_object(&guard.parent.account, Role::Lock)?;
    // FinalRead is fixed FILE_OPEN + FILE_OPEN_NO_RECALL. It never opens or
    // promotes a staged record and does not read contents before qualification.
    let Some(mut file) = open_leaf(&guard.directory, Leaf::FinalRead).map_err(LeafError::reason)?
    else {
        return Ok(None);
    };
    let file_id = observe_record_file(&file, RECORD_LEN as i64, account, &dacl)?;
    let encoded = record_bytes(expected, file_id).ok_or(Unsafe)?;
    verify_record(&mut file, file_id, &encoded, account, &dacl)?;
    let after = read_defaults_snapshot(guard)?;
    if !expected.matches(after.parent, after.directory, after.lock) {
        return Err(Unsafe);
    }
    Ok(Some(file))
}

fn read_defaults_snapshot(
    guard: &HeldProductProfile,
) -> Result<EstablishedIdentity, FirstRunRefusal> {
    let lock = guard.lock.as_ref().ok_or(FirstRunRefusal::Unavailable)?;
    refuse_observed_offline(&guard.parent.directory)?;
    refuse_observed_offline(&guard.directory)?;
    refuse_observed_offline(lock)?;
    held_snapshot(guard)
}

fn held_snapshot(guard: &HeldProductProfile) -> Result<EstablishedIdentity, FirstRunRefusal> {
    let account = guard.parent.account.checked_bytes()?;
    let lock = guard.lock.as_ref().ok_or(FirstRunRefusal::Unavailable)?;
    let parent = &guard.parent.directory;
    let directory = &guard.directory;
    let observed = EstablishedIdentity {
        parent: observe(parent, Role::Directory)?,
        directory: observe(directory, Role::Directory)?,
        lock: observe(lock, Role::Lock)?,
    };
    if guard.parent.ancestors.is_empty()
        || !observed.is_consistent()
        || observed.parent != guard.parent.information
    {
        return Err(FirstRunRefusal::Unsafe);
    }
    verify_local_ntfs(parent)?;
    verify_local_ntfs(directory)?;
    verify_local_ntfs(lock)?;
    let profile_dacl = ExactDacl::for_object(&guard.parent.account, Role::Directory)?;
    let lock_dacl = ExactDacl::for_object(&guard.parent.account, Role::Lock)?;
    verify_security(directory, account, &profile_dacl)?;
    verify_security(lock, account, &lock_dacl)?;
    verify_retained_ids(
        &guard.parent,
        directory,
        lock,
        observed.directory,
        observed.lock,
    )?;
    Ok(observed)
}

fn record_bytes(held: EstablishedIdentity, file: Identity) -> Option<[u8; RECORD_LEN]> {
    if !held.is_consistent()
        || !file.is_distinct_child_of(held.directory)
        || file == held.parent
        || file == held.lock
    {
        return None;
    }
    let mut bytes = [0; RECORD_LEN];
    bytes[..16].copy_from_slice(MARK);
    bytes[16..24].copy_from_slice(&held.parent.volume.to_le_bytes());
    bytes[24..40].copy_from_slice(&held.parent.id);
    bytes[40..56].copy_from_slice(&held.directory.id);
    bytes[56..72].copy_from_slice(&held.lock.id);
    bytes[72..88].copy_from_slice(&file.id);
    bytes[88..].copy_from_slice(&LOCAL_DEFAULTS);
    Some(bytes)
}

fn verify_record(
    file: &mut File,
    expected: Identity,
    bytes: &[u8; RECORD_LEN],
    account: &[u8],
    dacl: &ExactDacl,
) -> Result<(), FirstRunRefusal> {
    use FirstRunRefusal::{Unavailable, Unsafe};
    if observe_record_file(file, RECORD_LEN as i64, account, dacl)? != expected {
        return Err(Unsafe);
    }
    file.seek(SeekFrom::Start(0)).map_err(|_| Unavailable)?;
    let mut actual = [0; RECORD_LEN];
    file.read_exact(&mut actual).map_err(|_| Unavailable)?;
    if actual != *bytes || file.read(&mut [0; 1]).map_err(|_| Unavailable)? != 0 {
        return Err(Unsafe);
    }
    if observe_record_file(file, RECORD_LEN as i64, account, dacl)? != expected {
        return Err(Unsafe);
    }
    Ok(())
}

fn observe_record_file(
    file: &File,
    len: i64,
    account: &[u8],
    dacl: &ExactDacl,
) -> Result<Identity, FirstRunRefusal> {
    use FirstRunRefusal::Unsafe;
    let raw = file.as_raw_handle();
    let mut flags = 0;
    // SAFETY: read-only handle/flag queries on the same retained file.
    if unsafe { GetFileType(raw) } != FILE_TYPE_DISK
        || unsafe { GetHandleInformation(raw, &mut flags) } == 0
        || flags & HANDLE_FLAG_INHERIT != 0
    {
        return Err(Unsafe);
    }
    let tag: FILE_ATTRIBUTE_TAG_INFO = queried(file)?;
    let standard: FILE_STANDARD_INFO = queried(file)?;
    let id: FILE_ID_INFO = queried(file)?;
    let blocked = FILE_ATTRIBUTE_REPARSE_POINT
        | FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
    if tag.FileAttributes & blocked != 0
        || tag.ReparseTag != 0
        || standard.DeletePending
        || standard.Directory
        || standard.NumberOfLinks != 1
        || standard.EndOfFile != len
    {
        return Err(Unsafe);
    }
    let identity = Identity {
        volume: id.VolumeSerialNumber,
        id: id.FileId.Identifier,
    };
    if !identity.is_known() {
        return Err(Unsafe);
    }
    verify_local_ntfs(file)?;
    verify_security(file, account, dacl)?;
    Ok(identity)
}

enum Leaf<'a> {
    Stage {
        account: &'a [u8],
        dacl: &'a ExactDacl,
        permit: &'a AuthorizedFreshLocalDefaultsSetup,
    },
    Probe,
    FinalRead,
}

enum LeafError {
    BeforeCreate(FirstRunRefusal),
    Uncertain(FirstRunRefusal),
}

impl LeafError {
    fn reason(self) -> FirstRunRefusal {
        match self {
            Self::BeforeCreate(reason) | Self::Uncertain(reason) => reason,
        }
    }
}

fn open_leaf(directory: &File, leaf: Leaf<'_>) -> Result<Option<File>, LeafError> {
    use FirstRunRefusal::{Occupied, Unavailable, Unsafe};
    let mut sd = SECURITY_DESCRIPTOR::default();
    let (wide, rights, share, disposition, options, descriptor, expected, permit) = match leaf {
        Leaf::Stage {
            account,
            dacl,
            permit,
        } => {
            prepare_descriptor(&mut sd, account, dacl).map_err(LeafError::BeforeCreate)?;
            (
                &STAGED[..],
                GENERIC_READ | GENERIC_WRITE | DELETE,
                0,
                FILE_CREATE,
                FILE_WRITE_THROUGH,
                &sd as *const SECURITY_DESCRIPTOR,
                FILE_CREATED,
                Some(permit),
            )
        }
        Leaf::Probe | Leaf::FinalRead => (
            &FINAL[..],
            if matches!(leaf, Leaf::FinalRead) {
                GENERIC_READ
            } else {
                0
            },
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_OPEN_NO_RECALL,
            null(),
            FILE_OPENED,
            None,
        ),
    };
    let mut name = [0u16; STAGED.len()];
    name[..wide.len()].copy_from_slice(wide);
    let length = size_of_val(wide) as u16;
    let counted = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: name.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: directory.as_raw_handle(),
        ObjectName: &counted,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        SecurityDescriptor: descriptor.cast(),
        SecurityQualityOfService: null(),
    };
    let mut raw = null_mut();
    let mut receipt = empty_receipt();
    if let Some(permit) = permit {
        permit.revalidate_write().map_err(LeafError::BeforeCreate)?;
    }
    // SAFETY: fixed names under the retained admitted profile directory. Stage
    // creation supplies the live protected descriptor. A probe only requests
    // metadata rights; existing opens ask filters not to recall content.
    // The call is synchronous, with no inheritance, shared delete, truncate,
    // backup, or async path.
    let status = unsafe {
        NtCreateFile(
            &mut raw,
            rights | FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE,
            &attributes,
            &mut receipt,
            null(),
            FILE_ATTRIBUTE_NORMAL,
            share,
            disposition,
            FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | options,
            null(),
            0,
        )
    };
    if status != STATUS_SUCCESS {
        return match status {
            STATUS_OBJECT_NAME_NOT_FOUND if disposition == FILE_OPEN && raw.is_null() => Ok(None),
            STATUS_OBJECT_NAME_COLLISION if disposition == FILE_CREATE && raw.is_null() => {
                Err(LeafError::BeforeCreate(Occupied))
            }
            STATUS_REPARSE_POINT_ENCOUNTERED => Err(LeafError::Uncertain(Unsafe)),
            _ => Err(LeafError::Uncertain(Unavailable)),
        };
    }
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(LeafError::Uncertain(Unavailable));
    }
    // SAFETY: exact success transferred one valid handle; own it first.
    let file = File::from(unsafe { OwnedHandle::from_raw_handle(raw) });
    // SAFETY: this was a completed synchronous creation/open.
    let completion = unsafe { receipt.Anonymous.Status };
    if completion != STATUS_SUCCESS || receipt.Information != expected {
        return Err(LeafError::Uncertain(Unavailable));
    }
    Ok(Some(file))
}

const RENAME_BYTES: usize = size_of::<FILE_RENAME_INFORMATION>() + size_of_val(&FINAL);
const NAME_LENGTH_AT: usize = offset_of!(FILE_RENAME_INFORMATION, FileNameLength);
const NAME_AT: usize = offset_of!(FILE_RENAME_INFORMATION, FileName);

#[repr(C, align(8))]
struct RenameInput([u8; RENAME_BYTES]);

const _: () = {
    assert!(STAGED.len() > FINAL.len());
    assert!(align_of::<RenameInput>() >= align_of::<FILE_RENAME_INFORMATION>());
    assert!(NAME_LENGTH_AT + size_of::<u32>() <= NAME_AT);
    assert!(NAME_AT + size_of_val(&FINAL) <= RENAME_BYTES);
};

fn fixed_rename_input() -> RenameInput {
    // Zero also sets ReplaceIfExists=FALSE and RootDirectory=NULL. With a
    // simple filename that means this held file's current directory only.
    let mut input = RenameInput([0; RENAME_BYTES]);
    let bytes = (size_of_val(&FINAL) as u32).to_ne_bytes();
    input.0[NAME_LENGTH_AT..NAME_LENGTH_AT + bytes.len()].copy_from_slice(&bytes);
    for (i, unit) in FINAL.iter().enumerate() {
        let index = NAME_AT + 2 * i;
        input.0[index..index + 2].copy_from_slice(&unit.to_ne_bytes());
    }
    input
}

fn publish_without_replace(staged: &File, input: &RenameInput) -> Result<(), FirstRunRefusal> {
    let mut receipt = empty_receipt();
    // SAFETY: source is the exact owned new ordinary sync handle with delete
    // access only for renaming that source. The aligned bounded input holds
    // the documented layout, no replace/bypass flags, and a fixed final leaf.
    let status = unsafe {
        NtSetInformationFile(
            staged.as_raw_handle(),
            &mut receipt,
            input.0.as_ptr().cast(),
            input.0.len() as u32,
            FileRenameInformation,
        )
    };
    // SAFETY: the file was opened for synchronous non-alertable operations.
    let completion = unsafe { receipt.Anonymous.Status };
    if status != STATUS_SUCCESS || completion != STATUS_SUCCESS {
        return Err(FirstRunRefusal::Unavailable);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(volume: u64, byte: u8) -> Identity {
        Identity {
            volume,
            id: [byte; 16],
        }
    }

    #[test]
    fn local_defaults_bind_this_exact_four_object_tuple() {
        let held = EstablishedIdentity {
            parent: id(9, 1),
            directory: id(9, 2),
            lock: id(9, 3),
        };
        let bytes = record_bytes(held, id(9, 4)).unwrap();
        assert_eq!(&bytes[..16], MARK);
        assert_eq!(&bytes[16..24], &9u64.to_le_bytes());
        for (index, value) in (1u8..=4).enumerate() {
            let start = 24 + index * 16;
            assert_eq!(&bytes[start..start + 16], &[value; 16]);
        }
        assert_eq!(&bytes[88..], &LOCAL_DEFAULTS);
        assert_ne!(bytes, record_bytes(held, id(9, 5)).unwrap());
        assert!(record_bytes(held, id(8, 4)).is_none());
        assert!(record_bytes(held, id(9, 1)).is_none());
        assert!(record_bytes(held, id(9, 2)).is_none());
        assert!(record_bytes(held, id(9, 3)).is_none());
    }

    #[test]
    fn rename_bytes_encode_only_no_replace_same_directory_leaf() {
        let input = fixed_rename_input().0;
        assert!(input[..NAME_LENGTH_AT].iter().all(|&byte| byte == 0));
        let expected_len = (size_of_val(&FINAL) as u32).to_ne_bytes();
        assert_eq!(&input[NAME_LENGTH_AT..NAME_LENGTH_AT + 4], &expected_len);
        for (i, unit) in FINAL.iter().enumerate() {
            let index = NAME_AT + 2 * i;
            assert_eq!(&input[index..index + 2], &unit.to_ne_bytes());
        }
        assert!(
            input[NAME_AT + size_of_val(&FINAL)..]
                .iter()
                .all(|&byte| byte == 0)
        );
        assert!(!FINAL.iter().any(|&unit| matches!(unit, 0 | 47 | 58 | 92)));
    }
}
