//! Ordinary retained installation placement, not executable or peer attestation.

use super::local_activation::require_current_console;
use crate::{
    FirstRunRefusal::{self, Unavailable, Unsafe},
    policy::{Identity, Role},
    windows::{
        RetainedProfileAnchor, SecurityAllocation, empty_receipt,
        foreground_evidence::{Subject, folder, subject, verify_local_child_subject},
        fresh_setup::{
            LocalVolumeName, held_existing_read_anchor, is_guid_volume_root, local_parts,
            query_local_volume, refuse_observed_offline, same_subject,
        },
        observe, queried, verify_local_ntfs, widen,
    },
};
use std::{
    fs::File,
    mem::{size_of, size_of_val},
    os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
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
        OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, STATUS_SUCCESS, UNICODE_STRING, WAIT_TIMEOUT,
    },
    Security::{
        Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
        GetSecurityDescriptorLength, IsValidSecurityDescriptor, OWNER_SECURITY_INFORMATION,
    },
    Storage::FileSystem::{
        FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_ID_INFO,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_STANDARD_INFO, FILE_TRAVERSE, FILE_TYPE_DISK,
        GetFileType, GetFinalPathNameByHandleW, READ_CONTROL, SYNCHRONIZE, VOLUME_NAME_GUID,
        VOLUME_NAME_NT,
    },
    System::Threading::{
        GetCurrentProcess, GetProcessId, PROCESS_NAME_NATIVE, QueryFullProcessImageNameW,
        WaitForSingleObject,
    },
    UI::Shell::FOLDERID_LocalAppData,
};

const FILE_OPENED: usize = 1;
const MAX_NT_UNITS: usize = 4096;

/// Closed, native launch role, never supplied by a client or inferred from
/// which executable happens to be present. The single-app host executes the
/// same fixed Desktop leaf that the product installer ships.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InstalledCoreImage {
    StandaloneCore,
    HostedDesktop,
}

impl InstalledCoreImage {
    fn child(self) -> Child {
        match self {
            Self::StandaloneCore => Child::Core,
            Self::HostedDesktop => Child::Home,
        }
    }
}

pub(super) struct HeldProgramPlacement {
    image: InstalledCoreImage,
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
        image: InstalledCoreImage,
    ) -> Result<Self, FirstRunRefusal> {
        let installed = Self::qualify_program_files(owner, local, volume, image)?;
        installed.revalidate()?;
        same_subject(owner)?;
        Ok(installed)
    }

    fn qualify_program_files(
        owner: &Subject,
        local: &[u16],
        volume: &LocalVolumeName,
        image: InstalledCoreImage,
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
        let program = open_program_child(&directory, image.child())?;
        let program_id = observe_program(&program)?;
        if !program_id.is_distinct_child_of(directory_id) || program_id == parent.information {
            return Err(Unsafe);
        }
        let held = Self {
            image,
            program,
            program_id,
            directory,
            directory_id,
            parent,
        };
        same_subject(owner)?;
        Ok(held)
    }

    /// Prepare the one fixed sibling under the exact held installed Core.
    /// The caller must still hold the actual local owner role and have a
    /// separate authorized product pairing action. This performs no launch.
    pub(super) fn hold_home_sibling<'scope>(
        &'scope self,
        owner: &'scope Subject,
    ) -> Result<HeldHomeSibling<'scope>, FirstRunRefusal> {
        self.revalidate_owner(owner)?;
        let (program, program_id) = self.hold_home_leaf()?;
        let application = home_application_name(&self.directory, &program)?;
        let held = HeldHomeSibling {
            core: self,
            owner,
            program,
            program_id,
            application,
        };
        held.checked_application_name()?;
        Ok(held)
    }

    fn hold_home_leaf(&self) -> Result<(File, Identity), FirstRunRefusal> {
        let program = open_program_child(&self.directory, Child::Home)?;
        let program_id = observe_program(&program)?;
        self.check_home_id(program_id)?;
        verify_ordinary_owner(&program, self.parent.account.checked_bytes()?)?;
        Ok((program, program_id))
    }

    fn revalidate_home_file(&self, program: &File, id: Identity) -> Result<(), FirstRunRefusal> {
        let current = observe_program(program)?;
        self.check_home_id(current)?;
        if current != id {
            return Err(Unsafe);
        }
        verify_ordinary_owner(program, self.parent.account.checked_bytes()?)
    }

    fn revalidate_owner(&self, owner: &Subject) -> Result<(), FirstRunRefusal> {
        require_current_console(owner)?;
        same_subject(owner)?;
        let account = owner.copy_account().map_err(|_| Unsafe)?;
        if account.checked_bytes()? != self.parent.account.checked_bytes()? {
            return Err(Unsafe);
        }
        self.revalidate()?;
        same_subject(owner)?;
        require_current_console(owner)
    }

    fn check_home_id(&self, observed: Identity) -> Result<(), FirstRunRefusal> {
        if self.image != InstalledCoreImage::StandaloneCore
            || !observed.is_distinct_child_of(self.directory_id)
            || observed == self.parent.information
            || observed == self.program_id
        {
            return Err(Unsafe);
        }
        Ok(())
    }

    pub(super) fn matches_parent(&self, other: &RetainedProfileAnchor) -> bool {
        self.parent.information == other.information
    }

    pub(super) fn revalidate(&self) -> Result<(), FirstRunRefusal> {
        self.revalidate_files()?;
        // SAFETY: the pseudo-handle identifies only this running process.
        let current = unsafe { GetCurrentProcess() };
        corroborate_image_name(current, &self.program)
    }

    fn revalidate_files(&self) -> Result<(), FirstRunRefusal> {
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
        Ok(())
    }
}

/// Fixed product Home leaf under the already observed ordinary install root.
/// Both executable handles and directory/ancestor evidence stay retained.
/// This is launch-target placement only, never a process or IPC peer grant.
pub(super) struct HeldHomeSibling<'scope> {
    core: &'scope HeldProgramPlacement,
    owner: &'scope Subject,
    program: File,
    program_id: Identity,
    application: Box<[u16]>,
}

impl HeldHomeSibling<'_> {
    /// Borrow the exact NUL-terminated app target while this retained proof
    /// lives. A caller must use it only for the fixed application-name slot
    /// of the planned native launcher, with separate qualified child receipt.
    pub(super) fn checked_application_name(&self) -> Result<&[u16], FirstRunRefusal> {
        self.core.revalidate_owner(self.owner)?;
        self.core
            .revalidate_home_file(&self.program, self.program_id)?;
        let application = home_application_name(&self.core.directory, &self.program)?;
        if application != self.application {
            return Err(Unsafe);
        }
        same_subject(self.owner)?;
        require_current_console(self.owner)?;
        Ok(&self.application)
    }

    // The pending launcher supplies its actual ProcessInformation handle,
    // still suspended. A PID or the displayed process name cannot issue this.
    pub(super) fn check_returned_home(
        &self,
        process: BorrowedHandle<'_>,
        returned_pid: u32,
    ) -> Result<(), FirstRunRefusal> {
        self.checked_application_name()?;
        check_live_process(process, returned_pid)?;
        verify_local_child_subject(self.owner, process).map_err(|_| Unsafe)?;
        corroborate_image_name(process.as_raw_handle(), &self.program)?;
        self.checked_application_name()?;
        check_live_process(process, returned_pid)
    }

    pub(super) fn into_held_image(self) -> File {
        self.program
    }
}

/// Retained placement of this ordinary local Home and its candidate live Core.
/// No process creation, profile data, lease or authenticated transport is
/// implied. The read caller must verify its connected kernel endpoints.
pub struct HeldLocalHomeCorePeer<'core> {
    core: BorrowedHandle<'core>,
    core_pid: u32,
    home_owner: Subject,
    local: Box<[u16]>,
    volume: LocalVolumeName,
    installation: HeldProgramPlacement,
    home: File,
    home_id: Identity,
}

/// Confirm the actual current Home and supplied live process placements for
/// a separate inbound status check. Never discover or open a peer from a PID.
pub fn qualify_local_home_core_peer(
    core: BorrowedHandle<'_>,
) -> Result<HeldLocalHomeCorePeer<'_>, FirstRunRefusal> {
    let home_owner = subject().map_err(|_| Unsafe)?;
    require_current_console(&home_owner)?;
    let local = folder(&FOLDERID_LocalAppData).map_err(|_| Unavailable)?;
    let (drive, _) = local_parts(&local)?;
    let volume = query_local_volume(drive)?;
    // SAFETY: independently qualify the already retained candidate handle.
    let core_pid = unsafe { GetProcessId(core.as_raw_handle()) };
    check_live_process(core, core_pid)?;
    // Read only the already qualified ordinary v5 install directory and
    // fixed program metadata. No settings/profile directory or vault.
    let installation = HeldProgramPlacement::qualify_program_files(
        &home_owner,
        &local,
        &volume,
        InstalledCoreImage::StandaloneCore,
    )?;
    let (home, home_id) = installation.hold_home_leaf()?;
    let held = HeldLocalHomeCorePeer {
        core,
        core_pid,
        home_owner,
        local,
        volume,
        installation,
        home,
        home_id,
    };
    held.revalidate()?;
    Ok(held)
}

impl HeldLocalHomeCorePeer<'_> {
    pub fn revalidate(&self) -> Result<(), FirstRunRefusal> {
        require_current_console(&self.home_owner)?;
        same_subject(&self.home_owner)?;
        let current = folder(&FOLDERID_LocalAppData).map_err(|_| Unavailable)?;
        if current != self.local {
            return Err(Unsafe);
        }
        let (drive, _) = local_parts(&current)?;
        if query_local_volume(drive)? != self.volume {
            return Err(Unsafe);
        }
        check_live_process(self.core, self.core_pid)?;
        self.installation.revalidate_files()?;
        self.installation
            .revalidate_home_file(&self.home, self.home_id)?;
        // SAFETY: the pseudo-handle denotes this caller, never the candidate.
        let this = unsafe { GetCurrentProcess() };
        corroborate_image_name(this, &self.home)?;
        verify_local_child_subject(&self.home_owner, self.core).map_err(|_| Unsafe)?;
        corroborate_image_name(self.core.as_raw_handle(), &self.installation.program)?;
        same_subject(&self.home_owner)?;
        require_current_console(&self.home_owner)?;
        check_live_process(self.core, self.core_pid)
    }
}

fn check_live_process(
    process: BorrowedHandle<'_>,
    returned_pid: u32,
) -> Result<(), FirstRunRefusal> {
    // SAFETY: only this retained kernel object is queried, without waiting.
    let observed = unsafe { GetProcessId(process.as_raw_handle()) };
    let wait = unsafe { WaitForSingleObject(process.as_raw_handle(), 0) };
    if returned_pid == 0 || observed != returned_pid || wait != WAIT_TIMEOUT {
        return Err(Unsafe);
    }
    Ok(())
}

fn home_application_name(directory: &File, home: &File) -> Result<Box<[u16]>, FirstRunRefusal> {
    let directory = final_guid_name(directory)?;
    let install_leaf = widen(b"\\ComGu5NativeProgram");
    let desktop_leaf = widen(b"\\ComGu5Desktop.exe");
    let root_end = directory
        .iter()
        .position(|unit| *unit == u16::from(b'}'))
        .and_then(|offset| offset.checked_add(2))
        .ok_or(Unsafe)?;
    let root = directory.get(..root_end).ok_or(Unsafe)?;
    if !is_guid_volume_root(root) || !directory.ends_with(&install_leaf) {
        return Err(Unsafe);
    }
    let mut actual = final_guid_name(home)?;
    if actual.strip_prefix(directory.as_slice()) != Some(desktop_leaf.as_slice()) {
        return Err(Unsafe);
    }
    // CreateProcessW rejects the \\?\Volume{GUID}\ application form with
    // ERROR_INVALID_PARAMETER; the \\.\Volume{GUID}\ device form names the
    // same retained volume and is accepted for the image and its directory.
    actual[2] = u16::from(b'.');
    actual.push(0);
    Ok(actual.into_boxed_slice())
}

fn final_guid_name(file: &File) -> Result<Vec<u16>, FirstRunRefusal> {
    let mut units = [0u16; MAX_NT_UNITS];
    // SAFETY: the retained file handle and fixed output buffer are live.
    // The returned name comes only from this handle, never a DOS alias.
    let read = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            units.as_mut_ptr(),
            units.len() as u32,
            VOLUME_NAME_GUID,
        )
    };
    Ok(bounded_complete_name(&units, read)?.to_vec())
}

// Windows reports a process image name, not an image-file handle. Only
// corroborate this name against a separately retained exact installed leaf.
fn corroborate_image_name(
    process: windows_sys::Win32::Foundation::HANDLE,
    program: &File,
) -> Result<(), FirstRunRefusal> {
    let mut observed = [0u16; MAX_NT_UNITS];
    let mut expected = [0u16; MAX_NT_UNITS];
    let mut read = observed.len() as u32;
    // SAFETY: the caller keeps its process object live; the caller-owned buffer is fixed.
    if unsafe {
        QueryFullProcessImageNameW(
            process,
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
            program.as_raw_handle(),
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
    Core,
    Home,
}

fn open_program_child(parent: &File, child: Child) -> Result<File, FirstRunRefusal> {
    let mut directory = widen(b"ComGu5NativeProgram");
    let mut core = widen(b"ComGu5Core.exe");
    let mut home = widen(b"ComGu5Desktop.exe");
    let (name, rights, options): (&mut [u16], _, _) = match child {
        // Never combine FILE_DIRECTORY_FILE with FILE_OPEN_NO_RECALL. The
        // target type is subsequently checked before use as a directory.
        Child::Directory => (&mut directory, FILE_TRAVERSE, FILE_OPEN_NO_RECALL),
        Child::Core => (&mut core, 0, FILE_NON_DIRECTORY_FILE | FILE_OPEN_NO_RECALL),
        Child::Home => (&mut home, 0, FILE_NON_DIRECTORY_FILE | FILE_OPEN_NO_RECALL),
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{self, OpenOptions},
        os::windows::fs::OpenOptionsExt,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    };

    // Disposable ordinary files exercise actual held relative leaf selection,
    // not executable attestation or the installed owner/ProfileLease. The
    // hosted MSI fresh/upgrade proof exercises those real product boundaries.
    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "cg-win-placement-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            fs::create_dir(path.join("ComGu5NativeProgram")).unwrap();
            Self(path)
        }

        fn directory(&self) -> File {
            let parent = OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES | FILE_TRAVERSE)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&self.0)
                .unwrap();
            open_program_child(&parent, Child::Directory).unwrap()
        }

        fn program(&self, name: &str) -> PathBuf {
            self.0.join("ComGu5NativeProgram").join(name)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn installed_single_app_role_uses_desktop_without_legacy_core() {
        let fixture = Fixture::new();
        fs::write(fixture.program("ComGu5Desktop.exe"), b"hosted").unwrap();
        let directory = fixture.directory();
        let desktop = open_program_child(&directory, InstalledCoreImage::HostedDesktop.child())
            .expect("single-app product Desktop is the hosted image");
        assert_eq!(desktop.metadata().unwrap().len(), 6);
        assert!(observe_program(&desktop).is_ok());
        assert!(
            open_program_child(&directory, InstalledCoreImage::StandaloneCore.child()).is_err()
        );
    }

    #[test]
    fn legacy_roles_stay_distinct_through_single_app_upgrade() {
        let fixture = Fixture::new();
        let core_path = fixture.program("ComGu5Core.exe");
        let desktop_path = fixture.program("ComGu5Desktop.exe");
        fs::write(&core_path, b"core").unwrap();
        {
            let directory = fixture.directory();
            assert!(
                open_program_child(&directory, InstalledCoreImage::HostedDesktop.child()).is_err()
            );
        }
        fs::write(&desktop_path, b"home").unwrap();
        {
            let directory = fixture.directory();
            let core =
                open_program_child(&directory, InstalledCoreImage::StandaloneCore.child()).unwrap();
            let home = open_program_child(&directory, Child::Home).unwrap();
            let desktop =
                open_program_child(&directory, InstalledCoreImage::HostedDesktop.child()).unwrap();
            assert!(observe_program(&core).unwrap() != observe_program(&home).unwrap());
            assert!(observe_program(&desktop).unwrap() == observe_program(&home).unwrap());
        }
        // MajorUpgrade removes the old standalone Core; retain only the new
        // Desktop. Never infer the standalone role from the remaining leaf.
        fs::remove_file(&core_path).unwrap();
        fs::write(&desktop_path, b"hosted").unwrap();
        let directory = fixture.directory();
        let desktop =
            open_program_child(&directory, InstalledCoreImage::HostedDesktop.child()).unwrap();
        assert_eq!(desktop.metadata().unwrap().len(), 6);
        assert!(
            open_program_child(&directory, InstalledCoreImage::StandaloneCore.child()).is_err()
        );
    }
}
