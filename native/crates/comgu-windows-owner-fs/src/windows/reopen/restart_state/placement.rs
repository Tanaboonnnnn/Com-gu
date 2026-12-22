//! Ordinary retained installation placement, not executable or peer attestation.

use crate::{
    FirstRunRefusal::{self, Unavailable, Unsafe},
    policy::{Identity, Role},
    windows::{
        RetainedProfileAnchor, SecurityAllocation, empty_receipt,
        foreground_evidence::Subject,
        fresh_setup::{
            LocalVolumeName, held_existing_read_anchor, refuse_observed_offline, same_subject,
        },
        observe, queried, verify_local_ntfs, widen,
    },
};
use std::{
    fs::File,
    mem::{size_of, size_of_val},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    slice,
};
use windows_sys::Wdk::{
    Foundation::OBJECT_ATTRIBUTES,
    Storage::FileSystem::{
        FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_NO_RECALL, FILE_SYNCHRONOUS_IO_NONALERT,
        NtCreateFile,
    },
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_SUCCESS, GetHandleInformation, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
        OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, STATUS_SUCCESS, UNICODE_STRING,
    },
    Security::{
        Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
        GetSecurityDescriptorLength, IsValidSecurityDescriptor, OWNER_SECURITY_INFORMATION,
    },
    Storage::FileSystem::{
        FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_ID_INFO,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_STANDARD_INFO, FILE_TRAVERSE, FILE_TYPE_DISK,
        GetFileType, GetFinalPathNameByHandleW, READ_CONTROL, SYNCHRONIZE, VOLUME_NAME_NT,
    },
    System::Threading::{GetCurrentProcess, PROCESS_NAME_NATIVE, QueryFullProcessImageNameW},
};

const FILE_OPENED: usize = 1;
const MAX_NT_UNITS: usize = 4096;

pub(super) struct HeldProgramPlacement {
    program: File,
    program_id: Identity,
    directory: File,
    directory_id: Identity,
    parent: RetainedProfileAnchor,
}

impl HeldProgramPlacement {
    pub(super) fn qualify(
        owner: &Subject,
        local: &[u16],
        volume: &LocalVolumeName,
    ) -> Result<Self, FirstRunRefusal> {
        same_subject(owner)?;
        let account = owner.copy_account().map_err(|_| Unsafe)?;
        let parent = held_existing_read_anchor(local, volume, account)?;
        let directory = open_program_child(&parent.directory, Child::Directory)?;
        verify_local_ntfs(&directory)?;
        refuse_observed_offline(&directory)?;
        let directory_id = observe(&directory, Role::Directory)?;
        if !directory_id.is_distinct_child_of(parent.information) {
            return Err(Unsafe);
        }
        let program = open_program_child(&directory, Child::Program)?;
        let program_id = observe_program(&program)?;
        if !program_id.is_distinct_child_of(directory_id) || program_id == parent.information {
            return Err(Unsafe);
        }
        let held = Self {
            program,
            program_id,
            directory,
            directory_id,
            parent,
        };
        held.revalidate()?;
        same_subject(owner)?;
        Ok(held)
    }

    pub(super) fn matches_parent(&self, other: &RetainedProfileAnchor) -> bool {
        self.parent.information == other.information
    }

    pub(super) fn revalidate(&self) -> Result<(), FirstRunRefusal> {
        refuse_observed_offline(&self.parent.directory)?;
        refuse_observed_offline(&self.directory)?;
        verify_local_ntfs(&self.parent.directory)?;
        verify_local_ntfs(&self.directory)?;
        let account = self.parent.account.checked_bytes()?;
        verify_ordinary_owner(&self.directory, account)?;
        verify_ordinary_owner(&self.program, account)?;
        if observe(&self.parent.directory, Role::Directory)? != self.parent.information
            || observe(&self.directory, Role::Directory)? != self.directory_id
            || observe_program(&self.program)? != self.program_id
        {
            return Err(Unsafe);
        }
        // The current-process API supplies a *name only*. It is never opened
        // or accepted as an image-file object/authorization. Exact equality
        // only corroborates placement under the already opened fixed role.
        let mut observed = [0u16; MAX_NT_UNITS];
        let mut expected = [0u16; MAX_NT_UNITS];
        let mut read = observed.len() as u32;
        // SAFETY: current process pseudo-handle; both output pointers are live.
        if unsafe {
            QueryFullProcessImageNameW(
                GetCurrentProcess(),
                PROCESS_NAME_NATIVE,
                observed.as_mut_ptr(),
                &mut read,
            )
        } == 0
        {
            return Err(Unavailable);
        }
        // SAFETY: the ordinary program handle and bounded name buffer are live.
        let qualified = unsafe {
            GetFinalPathNameByHandleW(
                self.program.as_raw_handle(),
                expected.as_mut_ptr(),
                expected.len() as u32,
                VOLUME_NAME_NT,
            )
        };
        let observed = bounded_complete_name(&observed, read)?;
        let qualified = bounded_complete_name(&expected, qualified)?;
        if observed != qualified {
            return Err(Unsafe);
        }
        Ok(())
    }
}

fn bounded_complete_name(input: &[u16], used: u32) -> Result<&[u16], FirstRunRefusal> {
    let n = used as usize;
    if n == 0 || n >= input.len() || input[n] != 0 {
        return Err(Unavailable);
    }
    let units = &input[..n];
    if units.contains(&0) || char::decode_utf16(units.iter().copied()).any(|c| c.is_err()) {
        return Err(Unsafe);
    }
    Ok(units)
}

fn observe_program(program: &File) -> Result<Identity, FirstRunRefusal> {
    let mut flags = 0;
    // SAFETY: only metadata is queried from the live synchronous file.
    if unsafe { GetFileType(program.as_raw_handle()) } != FILE_TYPE_DISK
        || unsafe { GetHandleInformation(program.as_raw_handle(), &mut flags) } == 0
        || flags & HANDLE_FLAG_INHERIT != 0
    {
        return Err(Unsafe);
    }
    refuse_observed_offline(program)?;
    verify_local_ntfs(program)?;
    let tag: FILE_ATTRIBUTE_TAG_INFO = queried(program)?;
    let standard: FILE_STANDARD_INFO = queried(program)?;
    let information: FILE_ID_INFO = queried(program)?;
    let id = Identity {
        volume: information.VolumeSerialNumber,
        id: information.FileId.Identifier,
    };
    if tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || tag.ReparseTag != 0
        || standard.DeletePending
        || standard.Directory
        || standard.NumberOfLinks != 1
        || standard.EndOfFile <= 0
        || !id.is_known()
    {
        return Err(Unsafe);
    }
    Ok(id)
}

// Installer ACLs need not equal the special protected v5 settings ACL.
fn verify_ordinary_owner(file: &File, account: &[u8]) -> Result<(), FirstRunRefusal> {
    let mut owner = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: file is held with READ_CONTROL and output slots are initialized.
    let result = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        )
    };
    if result != ERROR_SUCCESS || descriptor.is_null() {
        return Err(Unavailable);
    }
    let allocation = SecurityAllocation(descriptor);
    // SAFETY: the successful OS output remains owned by the allocation.
    if owner.is_null() || unsafe { IsValidSecurityDescriptor(allocation.0) } == 0 {
        return Err(Unsafe);
    }
    // SAFETY: this descriptor was validated above.
    let extent = unsafe { GetSecurityDescriptorLength(allocation.0) } as usize;
    let offset = owner
        .addr()
        .checked_sub(allocation.0.addr())
        .ok_or(Unsafe)?;
    let end = offset.checked_add(account.len()).ok_or(Unsafe)?;
    if extent > 4096 || end > extent {
        return Err(Unsafe);
    }
    // SAFETY: the account extent fits within the descriptor, and only the
    // first SID header bytes are read until the observed exact extent is known.
    let header = unsafe { slice::from_raw_parts(owner.cast::<u8>(), 2) };
    if header[0] != 1 || account.len() != 8 + 4 * usize::from(header[1]) {
        return Err(Unsafe);
    }
    // SAFETY: same verified extent, now bounded by the actual returned SID.
    if unsafe { slice::from_raw_parts(owner.cast::<u8>(), account.len()) } != account {
        return Err(Unsafe);
    }
    Ok(())
}

enum Child {
    Directory,
    Program,
}

fn open_program_child(parent: &File, child: Child) -> Result<File, FirstRunRefusal> {
    let mut directory = widen(b"ComGu5NativeProgram");
    let mut program = widen(b"ComGu5Core.exe");
    let (name, rights, options): (&mut [u16], _, _) = match child {
        // Never combine FILE_DIRECTORY_FILE with FILE_OPEN_NO_RECALL. The
        // target type is subsequently checked before use as a directory.
        Child::Directory => (&mut directory, FILE_TRAVERSE, FILE_OPEN_NO_RECALL),
        Child::Program => (
            &mut program,
            0,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_NO_RECALL,
        ),
    };
    let length = size_of_val(name) as u16;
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
    // SAFETY: fixed ordinary names, held relative parent, synchronous output
    // storage, no fallback, file creation, writes, truncation or inheritance.
    let status = unsafe {
        NtCreateFile(
            &mut raw,
            rights | FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE,
            &attributes,
            &mut receipt,
            null(),
            FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ,
            FILE_OPEN,
            options | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    };
    if status != STATUS_SUCCESS || raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(Unavailable);
    }
    // SAFETY: only documented successful NtCreateFile transfers this valid handle.
    let owned = unsafe { OwnedHandle::from_raw_handle(raw) };
    // SAFETY: receipt was completed by the synchronous successful syscall.
    if unsafe { receipt.Anonymous.Status } != STATUS_SUCCESS || receipt.Information != FILE_OPENED {
        return Err(Unavailable);
    }
    Ok(File::from(owned))
}
