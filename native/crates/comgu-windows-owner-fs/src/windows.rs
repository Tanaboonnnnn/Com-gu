//! Windows-owned FFI boundary. Only fixed children of already admitted handles.

mod foreground_evidence;
mod fresh_setup;
mod private_settings;
mod provider_secret;
pub use provider_secret::{open_provider_secret, seal_provider_secret};
mod reopen;
mod setup_state;
pub use private_settings::{
    HeldTailscaleRecordStore, HeldZrokRecordStore, HostedTailscaleRecord, HostedZrokRecord,
    private_settings_profile_is_installed, private_settings_setup_available, read_private_settings,
    write_private_settings,
};
mod workspace_preview;
// Host-only held editor; exporting the primitive does not expose an MCP tool.
mod workspace_edit;
pub use foreground_evidence::{
    ApprovedForegroundEvidenceRead, ForegroundFolderEvidence, ForegroundFolderRefusal,
    observe_foreground_folders,
};
pub use fresh_setup::{
    ApprovedForegroundFreshLocalDefaults, ApprovedForegroundFreshSetup,
    ConfirmedFreshLocalDefaultsError, FreshSetupApprovalError, confirm_fresh_local_defaults_setup,
    confirm_fresh_setup as confirm_fresh_internal_setup, create_confirmed_internal_first_run,
    initialize_confirmed_fresh_local_defaults,
};
pub use reopen::{
    AdmittedExistingInternalProfile, HeldInternalExisting, ReopenInternalError,
    reopen_internal_profile,
};
pub use reopen::{
    ApprovedDisabledConnectorDefaults, ApprovedLocalWorkspacePreview, ApprovedPrepareLocalCoreMcp,
    ApprovedVerifyLocalCoreMcp, ApprovedWorkspaceInspection, ConnectorSaveNotice,
    LocalWorkspaceIntent, LocalWorkspacePreviewOffer, LocalWorkspaceResult, PrepareCoreMcpNotice,
    VerifyCoreMcpNotice,
};
pub use reopen::{
    ApprovedInstalledV5DefaultsRead, ExistingLocalDefaultsError, HeldExistingLocalDefaults,
    HomeCoreObservation, LocalCoreActivationError, LocalCoreDefaults, LocalCoreHomeAttempt,
    LocalCoreHomeOffer, LocalCoreStop, read_existing_local_defaults, run_own_local_core_activation,
    run_own_local_core_hosted, run_own_local_core_start_or_setup, run_own_local_core_with_home,
    run_own_local_core_with_preview,
};
pub use reopen::{HeldLocalHomeCorePeer, qualify_local_home_core_peer};
use reopen::{WorkspacePaintAuthority, WorkspaceReadBinding};
pub use setup_state::{
    CommittedFreshLocalDefaults, DisabledConnectorOutcome, DisabledConnectorWriteError,
    FreshLocalDefaultsError, PrepareLocalMcpError, PreparedLocalCoreMcp,
    VerifiedDisabledConnectorDefaults, VerifiedLocalCoreMcp, VerifyLocalMcpError,
};
pub use workspace_edit::{
    EditAuthority as WorkspaceEditAuthority, EditFailure as WorkspaceEditFailure, HeldEditRoot,
    VerifiedBytes as VerifiedWorkspaceEdit,
};
pub use workspace_preview::{
    CompletedLocalWorkspaceRead, HeldLocalWorkspaceQualification, LocalWorkspacePreview,
    LocalWorkspacePublishHold,
};

use crate::{
    FirstRunError, FirstRunRefusal,
    policy::{
        AccountSid, CreateRefusal, ExactDacl, Identity, Role, creation_descriptor_flags_match,
        descriptor_layout_matches,
    },
};
use std::{
    fs::{File, TryLockError},
    mem::{size_of, size_of_val},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    slice,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
};
use windows_sys::Wdk::{
    Foundation::OBJECT_ATTRIBUTES,
    Storage::FileSystem::{
        FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_SYNCHRONOUS_IO_NONALERT,
        FileFsDeviceInformation, NtCreateFile, NtQueryVolumeInformationFile,
    },
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_SUCCESS, GENERIC_WRITE, GetHandleInformation, HANDLE_FLAG_INHERIT,
        INVALID_HANDLE_VALUE, LocalFree, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE,
        STATUS_OBJECT_NAME_COLLISION, STATUS_PENDING, STATUS_REPARSE_POINT_ENCOUNTERED,
        STATUS_SUCCESS, UNICODE_STRING,
    },
    Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
    Security::{
        ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation, DACL_SECURITY_INFORMATION,
        GetAce, GetAclInformation, GetSecurityDescriptorControl, GetSecurityDescriptorLength,
        InitializeSecurityDescriptor, IsValidAcl, IsValidSecurityDescriptor,
        OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED,
        SECURITY_DESCRIPTOR, SetSecurityDescriptorControl, SetSecurityDescriptorDacl,
        SetSecurityDescriptorOwner,
    },
    Storage::FileSystem::{
        FILE_ADD_FILE, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_TAG_INFO, FILE_CASE_SENSITIVE_INFO, FILE_DEVICE_DISK, FILE_ID_INFO,
        FILE_INFO_BY_HANDLE_CLASS, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FILE_STANDARD_INFO, FILE_TRAVERSE, FILE_TYPE_DISK, FileAttributeTagInfo,
        FileCaseSensitiveInfo, FileIdInfo, FileStandardInfo, GetFileInformationByHandleEx,
        GetFileType, GetVolumeInformationByHandleW, READ_CONTROL, SYNCHRONIZE,
    },
    System::IO::{IO_STATUS_BLOCK, IO_STATUS_BLOCK_0},
};

// Counted UTF-16, with no separator, stream delimiter or terminator in the name.
// Private v5 state namespace, separate from the MSI binary/uninstall leaf.
const DIRECTORY_NAME: [u16; 17] = widen(b"ComGu5NativeState");
const LOCK_NAME: [u16; 16] = widen(b".v5-profile.lock");

const fn widen<const N: usize>(ascii: &[u8; N]) -> [u16; N] {
    let mut wide = [0; N];
    let mut i = 0;
    while i < N {
        wide[i] = ascii[i] as u16;
        i += 1;
    }
    wide
}

// NtCreateFile's IO_STATUS_BLOCK.Information receipt for a newly created object.
const FILE_CREATED: usize = 2;
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
// Win32 volume flags and published FileFsDeviceInformation characteristics.
const FILE_PERSISTENT_ACLS: u32 = 0x0000_0008;
const FILE_DEVICE_DISK_FILE_SYSTEM: u32 = 0x0000_0008;
const FILE_REMOTE_DEVICE: u32 = 0x0000_0010;
const FILE_REMOVABLE_MEDIA: u32 = 0x0000_0001;
const NTFS_NAME: [u16; 5] = [78, 84, 70, 83, 0];

#[repr(C)]
#[derive(Default)]
struct DeviceInformation {
    device_type: u32,
    characteristics: u32,
}

const _: () = assert!(size_of::<DeviceInformation>() == 8);

/// The fixed own-v5 profile directory under the current account's local app
/// data folder. This is a path observation only: it grants no access, lease
/// or authority and does not create or verify the directory.
pub fn installed_profile_path() -> Result<std::path::PathBuf, FirstRunRefusal> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    let local = foreground_evidence::folder(&windows_sys::Win32::UI::Shell::FOLDERID_LocalAppData)
        .map_err(|_| FirstRunRefusal::Unavailable)?;
    let mut units = local.into_vec();
    units.push(u16::from(b'\\'));
    units.extend_from_slice(&DIRECTORY_NAME);
    Ok(std::path::PathBuf::from(OsString::from_wide(&units)))
}

/// An already authorized same-account local NTFS parent and retained ancestry.
///
/// The private confirmed fresh setup path qualifies this exact parent from
/// then-current local account and protected OS folder observations. No public
/// constructor, caller path, raw handle, token claim or WebView cache can issue
/// a parent. Ordinary ancestry is retained; the final synchronous directory
/// handle requests only the namespace right needed for fresh creation.
/// Established profile reopening still requires its own separate admission.
pub struct AdmittedInternalParent {
    anchor: RetainedProfileAnchor,
}

// Physical retention shared with the distinct read-only restart role. This
// representation has no public constructor and does not grant fresh create.
struct RetainedProfileAnchor {
    directory: File,
    ancestors: Box<[File]>,
    information: Identity,
    account: AccountSid,
}

/// A new first-run directory and its acquired, held same-object kernel lock.
///
/// No raw handle/path access or existing-state authority is exposed. A future
/// owner must retain this value through actual drain and join.
pub struct HeldInternalFirstRun {
    _guard: HeldProductProfile,
}

struct HeldProductProfile {
    core_mcp_activation: Option<Arc<()>>,
    physical: Arc<PhysicalProfileLease>,
}

struct PhysicalProfileLease {
    zrok_records: std::sync::Mutex<()>,
    tailscale_records: std::sync::Mutex<()>,
    active: Arc<AtomicBool>,
    lock: Option<File>,
    directory: File,
    parent: RetainedProfileAnchor,
}

impl HeldProductProfile {
    fn new(lock: File, directory: File, parent: RetainedProfileAnchor) -> Self {
        Self {
            core_mcp_activation: None,
            physical: Arc::new(PhysicalProfileLease {
                zrok_records: std::sync::Mutex::new(()),
                tailscale_records: std::sync::Mutex::new(()),
                active: Arc::new(AtomicBool::new(true)),
                lock: Some(lock),
                directory,
                parent,
            }),
        }
    }

    fn paint_lease(&self) -> PaintLease {
        PaintLease {
            physical: Arc::downgrade(&self.physical),
            active: Arc::clone(&self.physical.active),
        }
    }
}

impl std::ops::Deref for HeldProductProfile {
    type Target = PhysicalProfileLease;

    fn deref(&self) -> &Self::Target {
        &self.physical
    }
}

impl Drop for HeldProductProfile {
    fn drop(&mut self) {
        // The sole logical owner withdraws new paints, including on unwind.
        // A paint already admitted can briefly retain the physical lock.
        self.physical.active.store(false, Ordering::Release);
    }
}

impl Drop for PhysicalProfileLease {
    fn drop(&mut self) {
        // Release the actual kernel lock before either directory. No reopen,
        // deletion, GUI acknowledgement or dependency on queued UI work.
        if let Some(lock) = self.lock.take() {
            let _ = lock.unlock();
            drop(lock);
        }
    }
}

// No accessor or return of the real guard or a platform handle.
struct PaintLease {
    physical: Weak<PhysicalProfileLease>,
    active: Arc<AtomicBool>,
}

struct PaintPin(Arc<PhysicalProfileLease>);

impl PaintLease {
    fn try_pin(&self) -> Option<PaintPin> {
        let held = self.physical.upgrade()?;
        held.active
            .load(Ordering::Acquire)
            .then_some(PaintPin(held))
    }

    // Cheap housekeeping only. Never painting admission or physical custody.
    fn revoked(&self) -> bool {
        !self.active.load(Ordering::Acquire)
    }
}

impl PaintPin {
    fn is_current(&self) -> bool {
        self.0.active.load(Ordering::Acquire)
    }
}

/// Create one fixed new directory and lock relative to already-held objects.
///
/// The two creates are not a filesystem transaction. Refusal can leave an
/// inert occupied directory. A later call will refuse it, not adopt or repair it.
fn create_internal_first_run(
    parent: AdmittedInternalParent,
    approval: &fresh_setup::FreshApprovalContext,
) -> Result<HeldInternalFirstRun, FirstRunError> {
    use FirstRunError::{MayHaveLeftInertObjects, NoNewRoot};

    let parent = parent.anchor;
    if parent.ancestors.is_empty() {
        return Err(NoNewRoot(FirstRunRefusal::Unsafe));
    }
    let account = parent.account.checked_bytes().map_err(NoNewRoot)?;
    let parent_id = observe(&parent.directory, Role::Directory).map_err(NoNewRoot)?;
    if parent_id != parent.information {
        return Err(NoNewRoot(FirstRunRefusal::Unsafe));
    }
    verify_local_ntfs(&parent.directory).map_err(NoNewRoot)?;
    let profile_dacl =
        ExactDacl::for_object(&parent.account, Role::Directory).map_err(NoNewRoot)?;
    let lock_dacl = ExactDacl::for_object(&parent.account, Role::Lock).map_err(NoNewRoot)?;

    let directory = create_child(
        &parent.directory,
        Role::Directory,
        account,
        &profile_dacl,
        approval,
    )
    .map_err(CreateRefusal::first_child)?;
    let id = observe(&directory, Role::Directory).map_err(MayHaveLeftInertObjects)?;
    if !id.is_distinct_child_of(parent_id) {
        return Err(MayHaveLeftInertObjects(FirstRunRefusal::Unsafe));
    }
    verify_local_ntfs(&directory).map_err(MayHaveLeftInertObjects)?;
    verify_security(&directory, account, &profile_dacl).map_err(MayHaveLeftInertObjects)?;

    let lock = create_child(&directory, Role::Lock, account, &lock_dacl, approval)
        .map_err(CreateRefusal::after_root)?;
    let lock_id = observe(&lock, Role::Lock).map_err(MayHaveLeftInertObjects)?;
    if !lock_id.is_distinct_child_of(id) || lock_id == parent_id {
        return Err(MayHaveLeftInertObjects(FirstRunRefusal::Unsafe));
    }
    verify_local_ntfs(&parent.directory).map_err(MayHaveLeftInertObjects)?;
    verify_local_ntfs(&directory).map_err(MayHaveLeftInertObjects)?;
    verify_local_ntfs(&lock).map_err(MayHaveLeftInertObjects)?;
    verify_retained_ids(&parent, &directory, &lock, id, lock_id)
        .map_err(MayHaveLeftInertObjects)?;
    verify_security(&lock, account, &lock_dacl).map_err(MayHaveLeftInertObjects)?;

    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            return Err(MayHaveLeftInertObjects(FirstRunRefusal::Busy));
        }
        Err(TryLockError::Error(_)) => {
            return Err(MayHaveLeftInertObjects(FirstRunRefusal::Unavailable));
        }
    }
    let held = HeldProductProfile::new(lock, directory, parent);
    let locked = held
        .lock
        .as_ref()
        .ok_or(MayHaveLeftInertObjects(FirstRunRefusal::Unavailable))?;
    // These are point-in-time observations of the same retained handles, not
    // an immutable name/right assertion about other same-authority processes.
    verify_retained_ids(&held.parent, &held.directory, locked, id, lock_id)
        .map_err(MayHaveLeftInertObjects)?;
    let account = held
        .parent
        .account
        .checked_bytes()
        .map_err(MayHaveLeftInertObjects)?;
    verify_security(&held.directory, account, &profile_dacl).map_err(MayHaveLeftInertObjects)?;
    verify_security(locked, account, &lock_dacl).map_err(MayHaveLeftInertObjects)?;
    Ok(HeldInternalFirstRun { _guard: held })
}

fn verify_retained_ids(
    parent: &RetainedProfileAnchor,
    directory: &File,
    lock: &File,
    directory_id: Identity,
    lock_id: Identity,
) -> Result<(), FirstRunRefusal> {
    if observe(&parent.directory, Role::Directory)? != parent.information
        || observe(directory, Role::Directory)? != directory_id
        || observe(lock, Role::Lock)? != lock_id
    {
        return Err(FirstRunRefusal::Unsafe);
    }
    Ok(())
}

fn create_child(
    parent: &File,
    role: Role,
    account: &[u8],
    dacl: &ExactDacl,
    approval: &fresh_setup::FreshApprovalContext,
) -> Result<File, CreateRefusal> {
    let (wide, rights, kind): (&[u16], _, _) = match role {
        Role::Directory => (
            &DIRECTORY_NAME,
            FILE_ADD_FILE | FILE_TRAVERSE,
            FILE_DIRECTORY_FILE,
        ),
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
    let mut sd = SECURITY_DESCRIPTOR::default();
    prepare_descriptor(&mut sd, account, dacl).map_err(CreateRefusal::BeforeCall)?;

    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &counted,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        SecurityDescriptor: &sd,
        SecurityQualityOfService: null(),
    };
    let mut raw = null_mut();
    let mut receipt = empty_receipt();
    // Keep the same one-use scope through each actual CREATE disposition.
    // Failure before the second call leaves the existing inert-root outcome.
    approval
        .revalidate_scope()
        .map_err(CreateRefusal::BeforeCall)?;
    // SAFETY: the documented synchronous file creation call completes before
    // any of its live stack inputs or outputs end. There is no asynchronous
    // stream/OVERLAPPED submission or asynchronous ownership path here.
    // The fixed name is relative to the retained authorized ordinary parent.
    let status = unsafe {
        NtCreateFile(
            &mut raw,
            rights | FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE,
            &attributes,
            &mut receipt,
            null(),
            FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_CREATE,
            kind | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    };
    if status != STATUS_SUCCESS {
        return Err(match status {
            STATUS_OBJECT_NAME_COLLISION if raw.is_null() => CreateRefusal::KnownCollision,
            STATUS_REPARSE_POINT_ENCOUNTERED => {
                CreateRefusal::Indeterminate(FirstRunRefusal::Unsafe)
            }
            _ => CreateRefusal::Indeterminate(FirstRunRefusal::Unavailable),
        });
    }
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(CreateRefusal::Indeterminate(FirstRunRefusal::Unavailable));
    }
    // SAFETY: exact documented STATUS_SUCCESS transferred a valid owned
    // NT handle. Own it before rejecting a bad completion/creation receipt.
    let file = File::from(unsafe { OwnedHandle::from_raw_handle(raw) });
    // SAFETY: completed synchronous NtCreateFile uses the status field.
    let completion = unsafe { receipt.Anonymous.Status };
    if completion != STATUS_SUCCESS || receipt.Information != FILE_CREATED {
        return Err(CreateRefusal::Indeterminate(FirstRunRefusal::Unavailable));
    }
    Ok(file)
}

fn empty_receipt() -> IO_STATUS_BLOCK {
    IO_STATUS_BLOCK {
        Anonymous: IO_STATUS_BLOCK_0 {
            Status: STATUS_PENDING,
        },
        Information: 0,
    }
}

fn prepare_descriptor(
    sd: &mut SECURITY_DESCRIPTOR,
    account: &[u8],
    dacl: &ExactDacl,
) -> Result<(), FirstRunRefusal> {
    let sd_ptr = (sd as *mut SECURITY_DESCRIPTOR).cast();
    let owner: PSID = account.as_ptr().cast_mut().cast();
    let acl = dacl.as_bytes().as_ptr().cast::<ACL>();
    let mut control = 0;
    let mut revision = 0;
    // SAFETY: the fully bounded/aligned owner and ACL live in the caller
    // through the create. This sets only our stack descriptor, not an object.
    // Attribute setters borrow the exact known buffers as documented.
    let complete = unsafe {
        InitializeSecurityDescriptor(sd_ptr, SECURITY_DESCRIPTOR_REVISION) != 0
            && IsValidAcl(acl) != 0
            && SetSecurityDescriptorOwner(sd_ptr, owner, 0) != 0
            && SetSecurityDescriptorDacl(sd_ptr, 1, acl, 0) != 0
            && SetSecurityDescriptorControl(sd_ptr, SE_DACL_PROTECTED, SE_DACL_PROTECTED) != 0
            && IsValidSecurityDescriptor(sd_ptr) != 0
            && GetSecurityDescriptorControl(sd_ptr, &mut control, &mut revision) != 0
    };
    if !complete
        || !creation_descriptor_flags_match(revision, control)
        || sd.Owner != owner
        || sd.Dacl.cast_const() != acl
    {
        return Err(FirstRunRefusal::Unsafe);
    }
    Ok(())
}

fn verify_local_ntfs(file: &File) -> Result<(), FirstRunRefusal> {
    let mut device = DeviceInformation::default();
    let mut receipt = empty_receipt();
    // SAFETY: this is a retained synchronous handle and the documented
    // FILE_FS_DEVICE_INFORMATION layout is two native u32 fields. The query
    // is complete before our output scope ends; no asynchronous handle enters.
    let status = unsafe {
        NtQueryVolumeInformationFile(
            file.as_raw_handle(),
            &mut receipt,
            (&mut device as *mut DeviceInformation).cast(),
            size_of::<DeviceInformation>() as u32,
            FileFsDeviceInformation,
        )
    };
    if status != STATUS_SUCCESS
        || unsafe { receipt.Anonymous.Status } != STATUS_SUCCESS
        || receipt.Information != size_of::<DeviceInformation>()
    {
        return Err(FirstRunRefusal::Unavailable);
    }
    let local_disk_type = matches!(
        device.device_type,
        FILE_DEVICE_DISK | FILE_DEVICE_DISK_FILE_SYSTEM
    );
    let blocked_bits = device.characteristics & (FILE_REMOTE_DEVICE | FILE_REMOVABLE_MEDIA);
    if !local_disk_type || blocked_bits != 0 {
        return Err(FirstRunRefusal::Unsafe);
    }

    let mut flags = 0;
    let mut name = [0u16; 16];
    // SAFETY: same owned file and bounded typed output buffers; no paths,
    // volume labels, credentials or new handles are requested.
    let observed = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            &mut flags,
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    if observed == 0 {
        return Err(FirstRunRefusal::Unavailable);
    }
    if !name.starts_with(&NTFS_NAME) || flags & FILE_PERSISTENT_ACLS == 0 {
        return Err(FirstRunRefusal::Unsafe);
    }
    Ok(())
}

/// Obtain only the object identity of an already-admitted directory. No
/// directory enumeration, reads, writes, or authorization by path occurs here.
pub fn workspace_directory_identity(path: &std::path::Path) -> Result<Vec<u8>, FirstRunRefusal> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    };
    let file = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| FirstRunRefusal::Unavailable)?;
    let id = observe(&file, Role::Directory)?;
    let mut bytes = id.volume.to_be_bytes().to_vec();
    bytes.extend_from_slice(&id.id);
    Ok(bytes)
}

fn observe(file: &File, role: Role) -> Result<Identity, FirstRunRefusal> {
    let raw = file.as_raw_handle();
    let mut flags = 0;
    // SAFETY: both accesses borrow a live file and the flags out-slot is writable.
    if unsafe { GetFileType(raw) } != FILE_TYPE_DISK
        || unsafe { GetHandleInformation(raw, &mut flags) } == 0
        || flags & HANDLE_FLAG_INHERIT != 0
    {
        return Err(FirstRunRefusal::Unsafe);
    }
    let tag: FILE_ATTRIBUTE_TAG_INFO = queried(file)?;
    let standard: FILE_STANDARD_INFO = queried(file)?;
    let id: FILE_ID_INFO = queried(file)?;
    if role == Role::Directory {
        let case: FILE_CASE_SENSITIVE_INFO = queried(file)?;
        if case.Flags != 0 {
            return Err(FirstRunRefusal::Unsafe);
        }
    }
    if tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || tag.ReparseTag != 0
        || standard.DeletePending
        || standard.Directory != (role == Role::Directory)
        || (role == Role::Lock && (standard.NumberOfLinks != 1 || standard.EndOfFile != 0))
    {
        return Err(FirstRunRefusal::Unsafe);
    }
    let identity = Identity {
        volume: id.VolumeSerialNumber,
        id: id.FileId.Identifier,
    };
    if !identity.is_known() {
        return Err(FirstRunRefusal::Unsafe);
    }
    Ok(identity)
}

trait HandleInfo: Default {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS;
}

impl HandleInfo for FILE_ATTRIBUTE_TAG_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileAttributeTagInfo;
}

impl HandleInfo for FILE_CASE_SENSITIVE_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileCaseSensitiveInfo;
}

impl HandleInfo for FILE_STANDARD_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileStandardInfo;
}

impl HandleInfo for FILE_ID_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileIdInfo;
}

fn queried<T: HandleInfo>(file: &File) -> Result<T, FirstRunRefusal> {
    let mut out = T::default();
    // SAFETY: private HandleInfo impls pair the documented query class with
    // the exact generated struct. The owned file and output slot are live.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            T::CLASS,
            (&mut out as *mut T).cast(),
            size_of::<T>() as u32,
        )
    };
    if ok == 0 {
        return Err(FirstRunRefusal::Unavailable);
    }
    Ok(out)
}

struct SecurityAllocation(PSECURITY_DESCRIPTOR);

impl Drop for SecurityAllocation {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: GetSecurityInfo transfers this allocation for LocalFree.
            unsafe { LocalFree(self.0) };
        }
    }
}

fn verify_security(
    file: &File,
    account: &[u8],
    expected: &ExactDacl,
) -> Result<(), FirstRunRefusal> {
    verify_security_layout(file, account, expected, descriptor_layout_matches)
}

type SecurityLayout = fn(u32, u16, usize, usize, usize, usize, usize) -> bool;

fn verify_security_layout(
    file: &File,
    account: &[u8],
    expected: &ExactDacl,
    layout: SecurityLayout,
) -> Result<(), FirstRunRefusal> {
    let mut descriptor = null_mut();
    let mut owner = null_mut();
    let mut acl = null_mut();
    // SAFETY: the file is live and all supplied out-slots are writable.
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS || descriptor.is_null() {
        return Err(FirstRunRefusal::Unavailable);
    }
    // GetSecurityInfo transfers this allocation only on documented success.
    let allocated = SecurityAllocation(descriptor);
    if owner.is_null() || acl.is_null() || !acl.is_aligned() {
        return Err(FirstRunRefusal::Unsafe);
    }
    let mut control = 0;
    let mut revision = 0;
    // SAFETY: the successful GetSecurityInfo allocation remains owned here.
    let valid = unsafe {
        IsValidSecurityDescriptor(allocated.0) != 0
            && GetSecurityDescriptorControl(allocated.0, &mut control, &mut revision) != 0
    };
    if !valid {
        return Err(FirstRunRefusal::Unsafe);
    }
    // SAFETY: this is the structurally validated OS-owned descriptor.
    let len = unsafe { GetSecurityDescriptorLength(allocated.0) } as usize;
    let base = allocated.0.addr();
    let owner_offset = owner
        .addr()
        .checked_sub(base)
        .ok_or(FirstRunRefusal::Unsafe)?;
    let acl_offset = acl
        .addr()
        .checked_sub(base)
        .ok_or(FirstRunRefusal::Unsafe)?;
    if !layout(
        revision,
        control,
        len,
        owner_offset,
        account.len(),
        acl_offset,
        expected.as_bytes().len(),
    ) {
        return Err(FirstRunRefusal::Unsafe);
    }
    // SAFETY: the Windows SID header fields and ACL header are initialized.
    // Both fixed headers are contained in the checked descriptor locations.
    let sid_header = unsafe { slice::from_raw_parts(owner.cast::<u8>(), 2) };
    // SAFETY: the aligned ACL header is inside the checked descriptor extent.
    let header = unsafe { &*acl };
    if sid_header[0] != 1
        || account.len() != 8 + 4 * usize::from(sid_header[1])
        || !expected.header_matches(header.AclRevision, header.AclSize, header.AceCount)
    {
        return Err(FirstRunRefusal::Unsafe);
    }
    // SAFETY: same SID representation length is now checked. Read only its
    // actual initialized bytes, never bytes after a shorter observed SID.
    let actual_owner = unsafe { slice::from_raw_parts(owner.cast::<u8>(), account.len()) };
    if actual_owner != account {
        return Err(FirstRunRefusal::Unsafe);
    }

    let mut usage = ACL_SIZE_INFORMATION::default();
    // SAFETY: the observed ACL's full declared extent has been checked and
    // the size-information output is a typed writable local.
    let ok = unsafe {
        GetAclInformation(
            acl,
            (&mut usage as *mut ACL_SIZE_INFORMATION).cast(),
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    };
    if ok == 0
        || usage.AceCount != 2
        || usage.AclBytesInUse as usize != expected.as_bytes().len()
        || usage.AclBytesFree != 0
    {
        return Err(FirstRunRefusal::Unsafe);
    }

    for (index, offset, ace) in expected.aces() {
        let mut raw = null_mut();
        // SAFETY: the OS ACL is live with two bounded validated entries, and
        // raw is a writable local out-slot.
        let ok = unsafe { GetAce(acl, index, &mut raw) };
        if ok == 0 || raw.is_null() || raw.addr().checked_sub(acl.addr()) != Some(offset) {
            return Err(FirstRunRefusal::Unsafe);
        }
        let raw = raw.cast::<ACE_HEADER>();
        if !raw.is_aligned() {
            return Err(FirstRunRefusal::Unsafe);
        }
        // SAFETY: the expected entry starts within the prechecked ACL span;
        // GetAce returned that exact address and initializes the ACE header.
        let h = unsafe { &*raw };
        if h.AceType != ace[0] || h.AceFlags != ace[1] || usize::from(h.AceSize) != ace.len() {
            return Err(FirstRunRefusal::Unsafe);
        }
        // SAFETY: only the two exact access ACE kinds and validated declared
        // sizes are read. Neither ACE has unused bytes or descriptor padding.
        let bytes = unsafe { slice::from_raw_parts(raw.cast::<u8>(), ace.len()) };
        if bytes != ace {
            return Err(FirstRunRefusal::Unsafe);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_profile_path_is_the_fixed_local_app_data_child() {
        let path = installed_profile_path().unwrap();
        assert!(path.is_absolute());
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("ComGu5NativeState")
        );
        assert_eq!(
            path.parent()
                .and_then(|parent| parent.file_name())
                .and_then(|name| name.to_str()),
            Some("Local")
        );
    }
}
