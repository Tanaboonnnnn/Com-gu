//! Fixed installed v5 private settings record, not a generic file API.
//! The owner caller must hold its existing exclusive ProfileLease for a write.
//! We do not acquire a second lock or modify existing security descriptors.
//! No caller-provided relative filename, credential, or arbitrary root is
//! accepted. A synthetic private-directory seam is private to the tests.

use super::{
    HeldProductProfile, Identity, PaintLease, PaintPin, Role, empty_receipt,
    foreground_evidence::{Subject, subject},
    fresh_setup::{HeldWorkspaceDirectory, require_normalized_name, same_subject},
    installed_profile_path, prepare_descriptor, queried, verify_local_ntfs, verify_security,
    verify_security_layout,
};
use crate::{
    FirstRunRefusal,
    policy::{AccountSid, ExactDacl, inherited_settings_descriptor_layout_matches},
};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    mem::{offset_of, size_of, size_of_val},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{Arc, atomic::Ordering},
};
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_NO_RECALL,
            FILE_RENAME_INFORMATION, FILE_SYNCHRONOUS_IO_NONALERT, FileRenameInformation,
            NtCreateFile, NtSetInformationFile,
        },
    },
    Win32::{
        Foundation::{
            GENERIC_READ, GENERIC_WRITE, GetHandleInformation, HANDLE_FLAG_INHERIT,
            INVALID_HANDLE_VALUE, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, STATUS_ACCESS_DENIED,
            STATUS_OBJECT_NAME_COLLISION, STATUS_OBJECT_NAME_NOT_FOUND, STATUS_PENDING,
            STATUS_REPARSE_POINT_ENCOUNTERED, STATUS_SHARING_VIOLATION, STATUS_SUCCESS,
            UNICODE_STRING,
        },
        Security::{
            Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
            SECURITY_DESCRIPTOR,
        },
        Storage::FileSystem::{
            DELETE, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO,
            FILE_DISPOSITION_INFO, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO,
            FILE_TYPE_DISK, FileDispositionInfo, GetFileType, READ_CONTROL, SYNCHRONIZE,
            SetFileInformationByHandle,
        },
    },
};
use zeroize::Zeroize;

const FINAL: [u16; 13] = super::widen(b"settings.json");
const MAX_BYTES: usize = 256 * 1024;
const FILE_CREATED: usize = 2;
const FILE_OPENED: usize = 1;

/// Only these four fixed private records may be opened for the hosted
/// zrok OAuth owner. No path or arbitrary filename can cross this API.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostedZrokRecord {
    Pairing,
    Route,
    Resume,
    Log,
}

impl HostedZrokRecord {
    const ALL: [Self; 4] = [Self::Pairing, Self::Route, Self::Resume, Self::Log];
    fn name(self) -> &'static [u16] {
        const PAIRING: [u16; 24] = super::widen(b"zrok-native-pairing.json");
        const ROUTE: [u16; 22] = super::widen(b"zrok-native-route.json");
        const RESUME: [u16; 23] = super::widen(b"zrok-native-resume.json");
        const LOG: [u16; 21] = super::widen(b"zrok-native-log.jsonl");
        match self {
            Self::Pairing => &PAIRING,
            Self::Route => &ROUTE,
            Self::Resume => &RESUME,
            Self::Log => &LOG,
        }
    }
    fn limit(self) -> usize {
        match self {
            Self::Pairing => 64 * 1024,
            Self::Route | Self::Resume => 4096,
            Self::Log => 16_384,
        }
    }
}
/// Only these four fixed private records may be opened for the hosted
/// tailscale OAuth owner. No path or arbitrary filename can cross this API.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostedTailscaleRecord {
    Pairing,
    Route,
    Resume,
    Log,
}

impl HostedTailscaleRecord {
    const ALL: [Self; 4] = [Self::Pairing, Self::Route, Self::Resume, Self::Log];
    fn name(self) -> &'static [u16] {
        const PAIRING: [u16; 29] = super::widen(b"tailscale-native-pairing.json");
        const ROUTE: [u16; 27] = super::widen(b"tailscale-native-route.json");
        const RESUME: [u16; 28] = super::widen(b"tailscale-native-resume.json");
        const LOG: [u16; 26] = super::widen(b"tailscale-native-log.jsonl");
        match self {
            Self::Pairing => &PAIRING,
            Self::Route => &ROUTE,
            Self::Resume => &RESUME,
            Self::Log => &LOG,
        }
    }
    fn limit(self) -> usize {
        match self {
            Self::Pairing => 64 * 1024,
            Self::Route | Self::Resume => 4096,
            Self::Log => 16_384,
        }
    }
}
#[derive(Clone, Copy)]
enum Record {
    Settings,
    Zrok(HostedZrokRecord),
    Tailscale(HostedTailscaleRecord),
}
impl Record {
    fn name(self) -> &'static [u16] {
        match self {
            Self::Settings => &FINAL,
            Self::Zrok(record) => record.name(),
            Self::Tailscale(record) => record.name(),
        }
    }
    fn limit(self) -> usize {
        match self {
            Self::Settings => MAX_BYTES,
            Self::Zrok(record) => record.limit(),
            Self::Tailscale(record) => record.limit(),
        }
    }
}

/// A cloneable record-only handle minted by the actual committed local
/// Windows owner. Clones keep no independent lease: each operation pins
/// the original live logical owner and rechecks its exact directory ID.
#[derive(Clone)]
pub struct HeldZrokRecordStore {
    lease: Arc<PaintLease>,
    profile: PathBuf,
}
impl std::fmt::Debug for HeldZrokRecordStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeldZrokRecordStore")
            .finish_non_exhaustive()
    }
}
pub(super) fn zrok_record_store(
    guard: &HeldProductProfile,
) -> Result<HeldZrokRecordStore, FirstRunRefusal> {
    let store = HeldZrokRecordStore {
        lease: Arc::new(guard.paint_lease()),
        profile: installed_profile_path()?,
    };
    if !store.available() {
        return Err(FirstRunRefusal::Unsafe);
    }
    Ok(store)
}
impl HeldZrokRecordStore {
    fn open(&self, write: bool) -> Result<(SettingsArea, Subject, PaintPin), FirstRunRefusal> {
        let pin = self.lease.try_pin().ok_or(FirstRunRefusal::Unsafe)?;
        let (area, account) = open_installed(&self.profile, write)?;
        self.check(&area, &account, &pin)?;
        Ok((area, account, pin))
    }
    fn check(
        &self,
        area: &SettingsArea,
        account: &Subject,
        pin: &PaintPin,
    ) -> Result<(), FirstRunRefusal> {
        if !pin.0.active.load(Ordering::Acquire) {
            return Err(FirstRunRefusal::Unsafe);
        }
        check_subject(&self.profile, account)?;
        area.revalidate()?;
        let (_, actual, _) = area.ancestry.project()?;
        let held: FILE_ID_INFO = queried(&pin.0.directory)?;
        let held = Identity {
            volume: held.VolumeSerialNumber,
            id: held.FileId.Identifier,
        };
        if actual != held || !held.is_known() {
            return Err(FirstRunRefusal::Unsafe);
        }
        Ok(())
    }
    /// Verify only metadata and exact private ACLs; no OAuth data is read.
    pub fn available(&self) -> bool {
        let Ok((area, account, pin)) = self.open(true) else {
            return false;
        };
        let Ok(_records) = pin.0.zrok_records.lock() else {
            return false;
        };
        HostedZrokRecord::ALL
            .iter()
            .all(|name| area.current_named(Record::Zrok(*name)).is_ok())
            && self.check(&area, &account, &pin).is_ok()
    }
    pub fn read(&self, name: HostedZrokRecord) -> Result<Option<Vec<u8>>, FirstRunRefusal> {
        let (area, account, pin) = self.open(false)?;
        let _records = pin
            .0
            .zrok_records
            .lock()
            .map_err(|_| FirstRunRefusal::Unsafe)?;
        let record = Record::Zrok(name);
        let Some(mut file) = area.current_named(record)? else {
            self.check(&area, &account, &pin)?;
            return Ok(None);
        };
        self.check(&area, &account, &pin)?;
        let mut snapshot = area.snapshot_bounded(&mut file, record.name(), true, record.limit())?;
        self.check(&area, &account, &pin)?;
        Ok(Some(std::mem::take(&mut snapshot.bytes)))
    }
    pub fn write(
        &self,
        name: HostedZrokRecord,
        before: Option<&[u8]>,
        after: &[u8],
    ) -> Result<(), FirstRunRefusal> {
        let (area, account, pin) = self.open(true)?;
        let _records = pin
            .0
            .zrok_records
            .lock()
            .map_err(|_| FirstRunRefusal::Unsafe)?;
        area.write_named(Record::Zrok(name), before, after, || {
            self.check(&area, &account, &pin)
        })
    }
    /// Same currently admitted fixed profile, with no additional lock acquired.
    pub fn owns_profile(&self, profile: &Path) -> bool {
        profile.as_os_str() == self.profile.as_os_str() && self.open(false).is_ok()
    }
    /// Check a trusted approved root by the actual held local NTFS ancestry,
    /// not by drive-letter casing or lexical containment. No data is read.
    pub fn workspace_disjoint(&self, workspace: &Path) -> bool {
        let Ok((area, account, pin)) = self.open(false) else {
            return false;
        };
        let Ok(identity) = super::workspace_directory_identity(workspace) else {
            return false;
        };
        let Ok(identity) = <[u8; 24]>::try_from(identity) else {
            return false;
        };
        let Ok(root) = HeldWorkspaceDirectory::open_trusted_edit(workspace, &identity) else {
            return false;
        };
        root.require_appdata_disjoint(&pin.0).is_ok() && self.check(&area, &account, &pin).is_ok()
    }
    /// Replace one fixed record conditional on its observed private version.
    /// Every instance minted by this profile shares the same records gate.
    pub fn replace(&self, name: HostedZrokRecord, after: &[u8]) -> Result<(), FirstRunRefusal> {
        let (area, account, pin) = self.open(true)?;
        let _records = pin
            .0
            .zrok_records
            .lock()
            .map_err(|_| FirstRunRefusal::Unsafe)?;
        self.check(&area, &account, &pin)?;
        let record = Record::Zrok(name);
        let previous = area.record_snapshot(record)?;
        area.write_named(
            record,
            previous.as_ref().map(|s| s.bytes.as_slice()),
            after,
            || self.check(&area, &account, &pin),
        )
    }
    /// Same private conditional stage for bounded diagnostic log, preserving
    /// the original append order and clearing only on exceeding its cap.
    pub fn append_log(&self, line: &[u8]) -> Result<(), FirstRunRefusal> {
        let (area, account, pin) = self.open(true)?;
        let _records = pin
            .0
            .zrok_records
            .lock()
            .map_err(|_| FirstRunRefusal::Unsafe)?;
        self.check(&area, &account, &pin)?;
        let record = Record::Zrok(HostedZrokRecord::Log);
        if line.is_empty() || line.len() > record.limit() {
            return Err(FirstRunRefusal::Unsafe);
        }
        let previous = area.record_snapshot(record)?;
        let before = previous.as_ref().map(|s| s.bytes.as_slice());
        let mut next = Vec::new();
        if let Some(before) = before
            && before.len() + line.len() <= record.limit()
        {
            next.extend_from_slice(before);
        }
        next.extend_from_slice(line);
        area.write_named(record, before, &next, || self.check(&area, &account, &pin))
    }
}

fn subject_error(_: super::foreground_evidence::ForegroundFolderRefusal) -> FirstRunRefusal {
    FirstRunRefusal::Unsafe
}

/// Exact selector, independent of ACL success. Errors must not select a
/// relaxed fallback; the Windows product always uses this fixed path.
pub fn private_settings_profile_is_installed(profile: &Path) -> Result<bool, FirstRunRefusal> {
    Ok(installed_profile_path()?.as_os_str() == profile.as_os_str())
}

/// Availability is a verify-only hint; never a permit to skip revalidation.
/// A missing settings file is valid; a foreign/insecure file is not.
pub fn private_settings_setup_available(profile: &Path) -> bool {
    let Ok((area, owner)) = open_installed(profile, true) else {
        return false;
    };
    check_subject(profile, &owner).is_ok() && area.revalidate().is_ok() && area.current().is_ok()
}

/// Read a bounded snapshot only after verifying its actual held regular file
/// and exact private owner/DACL. No data is read from unqualified objects.
pub fn read_private_settings(profile: &Path) -> Result<Option<Vec<u8>>, FirstRunRefusal> {
    let (area, owner) = open_installed(profile, false)?;
    let Some(mut current) = area.current()? else {
        return Ok(None);
    };
    check_subject(profile, &owner)?;
    let mut snapshot = area.snapshot(&mut current, &FINAL, true)?;
    check_subject(profile, &owner)?;
    area.revalidate()?;
    Ok(Some(std::mem::take(&mut snapshot.bytes)))
}

/// Conditional same-user atomic save under the caller's already-held local
/// v5 profile lease. before is the previously read complete snapshot, None
/// means expected absence. No application lock or file is created a second time.
pub fn write_private_settings(
    profile: &Path,
    before: Option<&[u8]>,
    after: &[u8],
) -> Result<(), FirstRunRefusal> {
    let (area, owner) = open_installed(profile, true)?;
    area.write(before, after, || check_subject(profile, &owner))
}

fn check_subject(profile: &Path, owner: &Subject) -> Result<(), FirstRunRefusal> {
    if installed_profile_path()?.as_os_str() != profile.as_os_str() {
        return Err(FirstRunRefusal::Unsafe);
    }
    same_subject(owner)
}
fn open_installed(profile: &Path, write: bool) -> Result<(SettingsArea, Subject), FirstRunRefusal> {
    let owner = subject().map_err(subject_error)?;
    check_subject(profile, &owner)?;
    let account = owner.copy_account().map_err(subject_error)?;
    let area = SettingsArea::open(profile, account, write)?;
    check_subject(profile, &owner)?;
    Ok((area, owner))
}

/// A cloneable record-only handle minted by the actual committed local
/// Windows owner. Clones keep no independent lease: each operation pins
/// the original live logical owner and rechecks its exact directory ID.
#[derive(Clone)]
pub struct HeldTailscaleRecordStore {
    lease: Arc<PaintLease>,
    profile: PathBuf,
}
impl std::fmt::Debug for HeldTailscaleRecordStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeldTailscaleRecordStore")
            .finish_non_exhaustive()
    }
}
pub(super) fn tailscale_record_store(
    guard: &HeldProductProfile,
) -> Result<HeldTailscaleRecordStore, FirstRunRefusal> {
    let store = HeldTailscaleRecordStore {
        lease: Arc::new(guard.paint_lease()),
        profile: installed_profile_path()?,
    };
    if !store.available() {
        return Err(FirstRunRefusal::Unsafe);
    }
    Ok(store)
}
impl HeldTailscaleRecordStore {
    fn open(&self, write: bool) -> Result<(SettingsArea, Subject, PaintPin), FirstRunRefusal> {
        let pin = self.lease.try_pin().ok_or(FirstRunRefusal::Unsafe)?;
        let (area, account) = open_installed(&self.profile, write)?;
        self.check(&area, &account, &pin)?;
        Ok((area, account, pin))
    }
    fn check(
        &self,
        area: &SettingsArea,
        account: &Subject,
        pin: &PaintPin,
    ) -> Result<(), FirstRunRefusal> {
        if !pin.0.active.load(Ordering::Acquire) {
            return Err(FirstRunRefusal::Unsafe);
        }
        check_subject(&self.profile, account)?;
        area.revalidate()?;
        let (_, actual, _) = area.ancestry.project()?;
        let held: FILE_ID_INFO = queried(&pin.0.directory)?;
        let held = Identity {
            volume: held.VolumeSerialNumber,
            id: held.FileId.Identifier,
        };
        if actual != held || !held.is_known() {
            return Err(FirstRunRefusal::Unsafe);
        }
        Ok(())
    }
    /// Verify only metadata and exact private ACLs; no OAuth data is read.
    pub fn available(&self) -> bool {
        let Ok((area, account, pin)) = self.open(true) else {
            return false;
        };
        let Ok(_records) = pin.0.tailscale_records.lock() else {
            return false;
        };
        HostedTailscaleRecord::ALL
            .iter()
            .all(|name| area.current_named(Record::Tailscale(*name)).is_ok())
            && self.check(&area, &account, &pin).is_ok()
    }
    pub fn read(&self, name: HostedTailscaleRecord) -> Result<Option<Vec<u8>>, FirstRunRefusal> {
        let (area, account, pin) = self.open(false)?;
        let _records = pin
            .0
            .tailscale_records
            .lock()
            .map_err(|_| FirstRunRefusal::Unsafe)?;
        let record = Record::Tailscale(name);
        let Some(mut file) = area.current_named(record)? else {
            self.check(&area, &account, &pin)?;
            return Ok(None);
        };
        self.check(&area, &account, &pin)?;
        let mut snapshot = area.snapshot_bounded(&mut file, record.name(), true, record.limit())?;
        self.check(&area, &account, &pin)?;
        Ok(Some(std::mem::take(&mut snapshot.bytes)))
    }
    pub fn write(
        &self,
        name: HostedTailscaleRecord,
        before: Option<&[u8]>,
        after: &[u8],
    ) -> Result<(), FirstRunRefusal> {
        let (area, account, pin) = self.open(true)?;
        let _records = pin
            .0
            .tailscale_records
            .lock()
            .map_err(|_| FirstRunRefusal::Unsafe)?;
        area.write_named(Record::Tailscale(name), before, after, || {
            self.check(&area, &account, &pin)
        })
    }
    /// Same currently admitted fixed profile, with no additional lock acquired.
    pub fn owns_profile(&self, profile: &Path) -> bool {
        profile.as_os_str() == self.profile.as_os_str() && self.open(false).is_ok()
    }
    /// Check a trusted approved root by the actual held local NTFS ancestry,
    /// not by drive-letter casing or lexical containment. No data is read.
    pub fn workspace_disjoint(&self, workspace: &Path) -> bool {
        let Ok((area, account, pin)) = self.open(false) else {
            return false;
        };
        let Ok(identity) = super::workspace_directory_identity(workspace) else {
            return false;
        };
        let Ok(identity) = <[u8; 24]>::try_from(identity) else {
            return false;
        };
        let Ok(root) = HeldWorkspaceDirectory::open_trusted_edit(workspace, &identity) else {
            return false;
        };
        root.require_appdata_disjoint(&pin.0).is_ok() && self.check(&area, &account, &pin).is_ok()
    }
    /// Replace one fixed record conditional on its observed private version.
    /// Every instance minted by this profile shares the same records gate.
    pub fn replace(
        &self,
        name: HostedTailscaleRecord,
        after: &[u8],
    ) -> Result<(), FirstRunRefusal> {
        let (area, account, pin) = self.open(true)?;
        let _records = pin
            .0
            .tailscale_records
            .lock()
            .map_err(|_| FirstRunRefusal::Unsafe)?;
        self.check(&area, &account, &pin)?;
        let record = Record::Tailscale(name);
        let previous = area.record_snapshot(record)?;
        area.write_named(
            record,
            previous.as_ref().map(|s| s.bytes.as_slice()),
            after,
            || self.check(&area, &account, &pin),
        )
    }
    /// Same private conditional stage for bounded diagnostic log, preserving
    /// the original append order and clearing only on exceeding its cap.
    pub fn append_log(&self, line: &[u8]) -> Result<(), FirstRunRefusal> {
        let (area, account, pin) = self.open(true)?;
        let _records = pin
            .0
            .tailscale_records
            .lock()
            .map_err(|_| FirstRunRefusal::Unsafe)?;
        self.check(&area, &account, &pin)?;
        let record = Record::Tailscale(HostedTailscaleRecord::Log);
        if line.is_empty() || line.len() > record.limit() {
            return Err(FirstRunRefusal::Unsafe);
        }
        let previous = area.record_snapshot(record)?;
        let before = previous.as_ref().map(|s| s.bytes.as_slice());
        let mut next = Vec::new();
        if let Some(before) = before
            && before.len() + line.len() <= record.limit()
        {
            next.extend_from_slice(before);
        }
        next.extend_from_slice(line);
        area.write_named(record, before, &next, || self.check(&area, &account, &pin))
    }
}

struct SettingsArea {
    ancestry: HeldWorkspaceDirectory,
    account: AccountSid,
}
impl SettingsArea {
    fn open(profile: &Path, account: AccountSid, write: bool) -> Result<Self, FirstRunRefusal> {
        let area = Self {
            ancestry: HeldWorkspaceDirectory::open_settings(profile, write)?,
            account,
        };
        area.revalidate()?;
        Ok(area)
    }
    fn revalidate(&self) -> Result<(), FirstRunRefusal> {
        self.ancestry.revalidate()?;
        let (directory, _, _) = self.ancestry.project()?;
        let exact = ExactDacl::for_object(&self.account, Role::Directory)?;
        verify_security(directory, self.account.checked_bytes()?, &exact)
    }
    fn current(&self) -> Result<Option<File>, FirstRunRefusal> {
        self.current_named(Record::Settings)
    }
    fn current_named(&self, record: Record) -> Result<Option<File>, FirstRunRefusal> {
        self.revalidate()?;
        // Keep the observed file protected against delete/write through comparison.
        let file = self.open_leaf(record.name(), FILE_READ_DATA, FILE_SHARE_READ, None)?;
        if let Some(ref file) = file
            && self.inspect(file, record.name(), true)?.size > record.limit()
        {
            return Err(FirstRunRefusal::Unsafe);
        }
        Ok(file)
    }
    fn record_snapshot(&self, record: Record) -> Result<Option<Snapshot>, FirstRunRefusal> {
        self.current_named(record)?
            .map(|mut file| self.snapshot_bounded(&mut file, record.name(), true, record.limit()))
            .transpose()
    }
    fn open_leaf(
        &self,
        name: &[u16],
        access: u32,
        share: u32,
        creation: Option<&mut SECURITY_DESCRIPTOR>,
    ) -> Result<Option<File>, FirstRunRefusal> {
        let (directory, _, _) = self.ancestry.project()?;
        // Only fixed leaf names or our own bounded ASCII stage are supplied.
        if name.is_empty()
            || name.len() > 64
            || !name
                .iter()
                .all(|v| matches!(*v, 45|46|48..=57|65..=90|97..=122))
        {
            return Err(FirstRunRefusal::Unsafe);
        }
        let mut wide = name.to_vec();
        let size = size_of_val(wide.as_slice()) as u16;
        let literal = UNICODE_STRING {
            Length: size,
            MaximumLength: size,
            Buffer: wide.as_mut_ptr(),
        };
        let (disposition, descriptor, expected, options) = match creation {
            Some(sd) => (
                FILE_CREATE,
                (sd as *mut SECURITY_DESCRIPTOR).cast(),
                FILE_CREATED,
                0,
            ),
            None => (FILE_OPEN, null_mut(), FILE_OPENED, FILE_OPEN_NO_RECALL),
        };
        let attrs = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: directory.as_raw_handle(),
            ObjectName: &literal,
            Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
            SecurityDescriptor: descriptor,
            SecurityQualityOfService: null(),
        };
        let mut raw = null_mut();
        let mut receipt = empty_receipt();
        // SAFETY: exact one-component counted name below retained qualified
        // profile; no reparse, truncate, create-if-present or path fallback.
        // Creation uses the complete live explicit owner/DACL descriptor.
        let status = unsafe {
            NtCreateFile(
                &mut raw,
                access | FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE,
                &attrs,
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
                STATUS_OBJECT_NAME_NOT_FOUND if disposition == FILE_OPEN && raw.is_null() => {
                    Ok(None)
                }
                STATUS_OBJECT_NAME_COLLISION if disposition == FILE_CREATE && raw.is_null() => {
                    Err(FirstRunRefusal::Occupied)
                }
                STATUS_REPARSE_POINT_ENCOUNTERED => Err(FirstRunRefusal::Unsafe),
                _ => Err(FirstRunRefusal::Unavailable),
            };
        }
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            return Err(FirstRunRefusal::Unavailable);
        }
        // SAFETY: documented synchronous exact success transfers an owned handle.
        let file = File::from(unsafe { OwnedHandle::from_raw_handle(raw) });
        // SAFETY: completed synchronous create receipt is initialized.
        if unsafe { receipt.Anonymous.Status } != STATUS_SUCCESS || receipt.Information != expected
        {
            return Err(FirstRunRefusal::Unavailable);
        }
        Ok(Some(file))
    }
    fn inspect(
        &self,
        file: &File,
        name: &[u16],
        accept_inherited: bool,
    ) -> Result<Stamp, FirstRunRefusal> {
        self.revalidate()?;
        verify_local_ntfs(file)?;
        let raw = file.as_raw_handle();
        let mut flags = 0;
        // SAFETY: owned file handle, fixed output flags; never inspect data.
        if unsafe { GetFileType(raw) } != FILE_TYPE_DISK
            || unsafe { GetHandleInformation(raw, &mut flags) } == 0
            || flags & HANDLE_FLAG_INHERIT != 0
        {
            return Err(FirstRunRefusal::Unsafe);
        }
        let tag: FILE_ATTRIBUTE_TAG_INFO = queried(file)?;
        let info: FILE_STANDARD_INFO = queried(file)?;
        let id: FILE_ID_INFO = queried(file)?;
        let basic: FILE_BASIC_INFO = queried(file)?;
        let identity = Identity {
            volume: id.VolumeSerialNumber,
            id: id.FileId.Identifier,
        };
        let (_, parent, base) = self.ancestry.project()?;
        let size = usize::try_from(info.EndOfFile).map_err(|_| FirstRunRefusal::Unsafe)?;
        if tag.FileAttributes
            & (FILE_ATTRIBUTE_REPARSE_POINT
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
                | FILE_ATTRIBUTE_OFFLINE)
            != 0
            || tag.ReparseTag != 0
            || info.Directory
            || info.DeletePending
            || info.NumberOfLinks != 1
            || !identity.is_distinct_child_of(parent)
            || !identity.is_known()
            || size > MAX_BYTES
        {
            return Err(FirstRunRefusal::Unsafe);
        }
        let mut exact = base.to_vec();
        exact.push(92);
        exact.extend_from_slice(name);
        require_normalized_name(file, &exact)?;
        let account = self.account.checked_bytes()?;
        let protected = ExactDacl::for_object(&self.account, Role::Lock)?;
        match verify_security(file, account, &protected) {
            Ok(()) => {}
            Err(FirstRunRefusal::Unsafe) if accept_inherited => {
                // Profile exact private protected DACL was positively verified
                // above. Only the equivalent inherited two effective file
                // ACEs are accepted; no null, default or broad ACL fallback.
                let inherited = ExactDacl::for_inherited_settings_file(&self.account)?;
                verify_security_layout(
                    file,
                    account,
                    &inherited,
                    inherited_settings_descriptor_layout_matches,
                )?;
            }
            Err(error) => return Err(error),
        }
        Ok(Stamp {
            identity,
            size,
            last_write: basic.LastWriteTime,
            change: basic.ChangeTime,
        })
    }
    fn snapshot(
        &self,
        file: &mut File,
        name: &[u16],
        inherited: bool,
    ) -> Result<Snapshot, FirstRunRefusal> {
        self.snapshot_bounded(file, name, inherited, MAX_BYTES)
    }
    fn snapshot_bounded(
        &self,
        file: &mut File,
        name: &[u16],
        inherited: bool,
        limit: usize,
    ) -> Result<Snapshot, FirstRunRefusal> {
        let stamp = self.inspect(file, name, inherited)?;
        if stamp.size > limit {
            return Err(FirstRunRefusal::Unsafe);
        }
        file.seek(SeekFrom::Start(0))
            .map_err(|_| FirstRunRefusal::Unavailable)?;
        let mut snapshot = Snapshot {
            stamp,
            bytes: Vec::with_capacity(stamp.size),
        };
        file.take(limit as u64 + 1)
            .read_to_end(&mut snapshot.bytes)
            .map_err(|_| FirstRunRefusal::Unavailable)?;
        if snapshot.bytes.len() != stamp.size || self.inspect(file, name, inherited)? != stamp {
            return Err(FirstRunRefusal::Unavailable);
        }
        Ok(snapshot)
    }
    fn write(
        &self,
        before: Option<&[u8]>,
        after: &[u8],
        owner_check: impl Fn() -> Result<(), FirstRunRefusal>,
    ) -> Result<(), FirstRunRefusal> {
        self.write_named(Record::Settings, before, after, owner_check)
    }
    fn write_named(
        &self,
        record: Record,
        before: Option<&[u8]>,
        after: &[u8],
        owner_check: impl Fn() -> Result<(), FirstRunRefusal>,
    ) -> Result<(), FirstRunRefusal> {
        let limit = record.limit();
        let final_name = record.name();
        if after.is_empty() || after.len() > limit || before.is_some_and(|b| b.len() > limit) {
            return Err(FirstRunRefusal::Unsafe);
        }
        owner_check()?;
        let mut old = self.current_named(record)?;
        let previous = old
            .as_mut()
            .map(|file| self.snapshot_bounded(file, final_name, true, limit))
            .transpose()?;
        if previous.as_ref().map(|s| s.bytes.as_slice()) != before {
            return Err(FirstRunRefusal::Busy);
        }

        let name = stage_name()?;
        let dacl = ExactDacl::for_object(&self.account, Role::Lock)?;
        let mut descriptor = SECURITY_DESCRIPTOR::default();
        prepare_descriptor(&mut descriptor, self.account.checked_bytes()?, &dacl)?;
        owner_check()?;
        self.revalidate()?;
        let mut stage = self
            .open_leaf(
                &name,
                GENERIC_READ | GENERIC_WRITE | DELETE,
                FILE_SHARE_READ,
                Some(&mut descriptor),
            )?
            .ok_or(FirstRunRefusal::Unavailable)?;
        let initial = self.inspect(&stage, &name, false)?;
        if initial.size != 0 {
            return Err(FirstRunRefusal::Unsafe);
        }
        let mut cleanup_allowed = true;
        let result = (|| {
            stage
                .write_all(after)
                .and_then(|_| stage.sync_all())
                .map_err(|_| FirstRunRefusal::Unavailable)?;
            let staged = self.snapshot(&mut stage, &name, false)?;
            if staged.stamp.identity != initial.identity || staged.bytes != after {
                return Err(FirstRunRefusal::Unsafe);
            }
            owner_check()?;
            self.revalidate()?;
            if let (Some(file), Some(expected)) = (old.as_mut(), previous.as_ref()) {
                let latest = self.snapshot_bounded(file, final_name, true, limit)?;
                if latest.stamp != expected.stamp || latest.bytes != expected.bytes {
                    return Err(FirstRunRefusal::Busy);
                }
            } else if self.current_named(record)?.is_some() {
                return Err(FirstRunRefusal::Busy);
            }
            // The old no-delete/no-write share protected the observed object
            // through comparison; release it for Windows's ordinary atomic
            // replacement. The caller's existing ProfileLease serializes all
            // cooperating ComGu writers (not arbitrary same-account code).
            owner_check()?;
            self.revalidate()?;
            drop(old.take());
            cleanup_allowed = false;
            match rename_to_record(&stage, record, previous.is_some()) {
                RenameOutcome::Published => {}
                RenameOutcome::Refused => {
                    // The synchronous native call definitely refused the rename.
                    // Cleanup still requires the original held stage identity/name.
                    cleanup_allowed = true;
                    return Err(FirstRunRefusal::Unavailable);
                }
                RenameOutcome::Uncertain => return Err(FirstRunRefusal::Unavailable),
            }
            // Hosted publication requires the post-rename held record to be
            // flushed and verified, not merely the pre-rename stage data.
            if matches!(record, Record::Zrok(_) | Record::Tailscale(_)) {
                stage.sync_all().map_err(|_| FirstRunRefusal::Unavailable)?;
            }
            let final_readback = self.snapshot_bounded(&mut stage, final_name, false, limit)?;
            if final_readback.stamp.identity != initial.identity || final_readback.bytes != after {
                return Err(FirstRunRefusal::Unsafe);
            }
            // A final metadata-only literal lookup agrees with the actual
            // held source even though the exclusive writer is still open.
            let named = self
                .open_leaf(
                    final_name,
                    0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    None,
                )?
                .ok_or(FirstRunRefusal::Unavailable)?;
            let final_stamp = self.inspect(&named, final_name, false)?;
            if final_stamp != final_readback.stamp {
                return Err(FirstRunRefusal::Unsafe);
            }
            owner_check()?;
            Ok(())
        })();
        // Delete only the known owned stage by its actual handle before a
        // rename or after a definite synchronous refusal. An uncertain or
        // successful publication is never cleaned up or retried here.
        if result.is_err()
            && cleanup_allowed
            && owner_check().is_ok()
            && self
                .inspect(&stage, &name, false)
                .is_ok_and(|stamp| stamp.identity == initial.identity)
        {
            let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
            // SAFETY: this is the same verified create-only stage, with DELETE
            // access and no sharing of deletion. Its exact original name and
            // identity were reverified; no rename succeeded or remains pending.
            let _ = unsafe {
                SetFileInformationByHandle(
                    stage.as_raw_handle(),
                    FileDispositionInfo,
                    (&disposition as *const FILE_DISPOSITION_INFO).cast(),
                    size_of::<FILE_DISPOSITION_INFO>() as u32,
                )
            };
        }
        result
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Stamp {
    identity: Identity,
    size: usize,
    last_write: i64,
    change: i64,
}
struct Snapshot {
    stamp: Stamp,
    bytes: Vec<u8>,
}
impl Drop for Snapshot {
    fn drop(&mut self) {
        self.bytes.as_mut_slice().zeroize();
    }
}
fn stage_name() -> Result<Vec<u16>, FirstRunRefusal> {
    let mut nonce = [0u8; 16];
    // SAFETY: default OS-preferred RNG, fixed writable nonce buffer; no
    // credentials, provider, or network involvement.
    if unsafe {
        BCryptGenRandom(
            null_mut(),
            nonce.as_mut_ptr(),
            nonce.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } != STATUS_SUCCESS
    {
        return Err(FirstRunRefusal::Unavailable);
    }
    let mut name = ".settings-stage-".to_owned();
    use std::fmt::Write;
    for byte in nonce {
        write!(&mut name, "{byte:02x}").map_err(|_| FirstRunRefusal::Unavailable)?;
    }
    Ok(name.encode_utf16().collect())
}

const RENAME_BYTES: usize = size_of::<FILE_RENAME_INFORMATION>() + 64 * size_of::<u16>();
const NAME_LENGTH_AT: usize = offset_of!(FILE_RENAME_INFORMATION, FileNameLength);
const NAME_AT: usize = offset_of!(FILE_RENAME_INFORMATION, FileName);
#[repr(C, align(8))]
struct RenameInput([u8; RENAME_BYTES]);
const _: () = {
    assert!(std::mem::align_of::<RenameInput>() >= std::mem::align_of::<FILE_RENAME_INFORMATION>());
    assert!(NAME_AT + 64 * size_of::<u16>() <= RENAME_BYTES);
};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RenameOutcome {
    Published,
    Refused,
    Uncertain,
}

fn rename_outcome(status: i32, completion: i32, information: usize) -> RenameOutcome {
    if status == STATUS_SUCCESS && completion == STATUS_SUCCESS {
        return RenameOutcome::Published;
    }
    // The synchronous return status is authoritative unless STATUS_PENDING.
    // Recognize only explicit, ordinary rename refusals, with a compatible
    // error receipt or its untouched sentinel; never classify a contradictory
    // receipt, unknown error, warning, or pending operation as safe to delete.
    // NTFS can refuse an open replacement target with ACCESS_DENIED rather
    // than SHARING_VIOLATION. See MS-FSA FileRenameInformation and IO_STATUS_BLOCK.
    if matches!(
        status,
        STATUS_ACCESS_DENIED | STATUS_SHARING_VIOLATION | STATUS_OBJECT_NAME_COLLISION
    ) && information == 0
        && (completion == status || completion == STATUS_PENDING)
    {
        return RenameOutcome::Refused;
    }
    RenameOutcome::Uncertain
}

fn rename_to_record(stage: &File, record: Record, replace: bool) -> RenameOutcome {
    // Standard ReplaceIfExists BOOLEAN; RootDirectory stays NULL, so this is
    // only the fixed destination in the source's existing directory.
    // No POSIX, force, bypass, or arbitrary destination flags.
    let mut input = RenameInput([0; RENAME_BYTES]);
    input.0[0] = u8::from(replace);
    let name = record.name();
    let size = (size_of_val(name) as u32).to_ne_bytes();
    input.0[NAME_LENGTH_AT..NAME_LENGTH_AT + 4].copy_from_slice(&size);
    for (i, unit) in name.iter().enumerate() {
        let at = NAME_AT + i * 2;
        input.0[at..at + 2].copy_from_slice(&unit.to_ne_bytes());
    }
    let mut receipt = empty_receipt();
    // SAFETY: aligned bounded documented layout, held ordinary create-only
    // stage with DELETE access, exact one-component destination.
    let status = unsafe {
        NtSetInformationFile(
            stage.as_raw_handle(),
            &mut receipt,
            input.0.as_ptr().cast(),
            (size_of::<FILE_RENAME_INFORMATION>() + size_of_val(name)) as u32,
            FileRenameInformation,
        )
    };
    // The stage was opened FILE_SYNCHRONOUS_IO_NONALERT. A pending return
    // would be unexpected; never use its completion receipt for cleanup.
    if status == STATUS_PENDING {
        return RenameOutcome::Uncertain;
    }
    // SAFETY: receipt was initialized to the sentinel, and this synchronous
    // return is nonpending. An early refusal may leave the sentinel intact.
    rename_outcome(
        status,
        unsafe { receipt.Anonymous.Status },
        receipt.Information,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::windows::ffi::OsStrExt, path::PathBuf};
    use windows_sys::Win32::{
        Foundation::ERROR_SUCCESS,
        Security::{
            ACE_HEADER, ACL, ACL_REVISION,
            Authorization::{GetSecurityInfo, SE_FILE_OBJECT, SetSecurityInfo},
            DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetSecurityDescriptorControl,
            InitializeAcl, IsValidAcl, IsValidSecurityDescriptor, IsValidSid,
            OWNER_SECURITY_INFORMATION, SECURITY_ATTRIBUTES, UNPROTECTED_DACL_SECURITY_INFORMATION,
        },
        Storage::FileSystem::{CreateDirectoryW, WRITE_DAC},
    };

    struct Fixture {
        path: PathBuf,
        account: AccountSid,
    }
    impl Fixture {
        fn new() -> Self {
            let account = super::super::foreground_evidence::fixture_account().unwrap();
            let dacl = ExactDacl::for_object(&account, Role::Directory).unwrap();
            let mut sd = SECURITY_DESCRIPTOR::default();
            prepare_descriptor(&mut sd, account.checked_bytes().unwrap(), &dacl).unwrap();
            let name = String::from_utf16(&stage_name().unwrap()).unwrap();
            let path = std::env::temp_dir().join(name);
            let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
            wide.push(0);
            let attrs = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: (&mut sd as *mut SECURITY_DESCRIPTOR).cast(),
                bInheritHandle: 0,
            };
            // SAFETY: unique synthetic test directory only, exact explicit
            // owner and protected DACL; a collision is a fail, never adoption.
            assert_ne!(unsafe { CreateDirectoryW(wide.as_ptr(), &attrs) }, 0);
            Self { path, account }
        }
        fn area(&self) -> SettingsArea {
            let canonical = self.path.canonicalize().unwrap();
            let raw = canonical.to_str().unwrap();
            let clean = PathBuf::from(raw.strip_prefix(r"\\?\").unwrap_or(raw));
            let account =
                AccountSid::from_observed_bytes(self.account.checked_bytes().unwrap()).unwrap();
            // Internal fixture only. Production open_installed always checks
            // ordinary subject + OS-known fixed path before opening an area.
            SettingsArea::open(&clean, account, true).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.path.join("settings.json"));
            for name in HostedZrokRecord::ALL {
                let _ = fs::remove_file(self.path.join(String::from_utf16(name.name()).unwrap()));
            }
            let _ = fs::remove_dir(&self.path);
        }
    }

    #[test]
    fn fixed_hosted_zrok_records_use_conditional_private_atomic_stage() {
        let fixture = Fixture::new();
        let area = fixture.area();
        for name in HostedZrokRecord::ALL {
            let record = Record::Zrok(name);
            assert!(area.current_named(record).unwrap().is_none());
            area.write_named(record, None, b"synthetic first", || Ok(()))
                .unwrap();
            assert_eq!(
                area.write_named(record, Some(b"wrong"), b"bad", || Ok(())),
                Err(FirstRunRefusal::Busy)
            );
            area.write_named(
                record,
                Some(b"synthetic first"),
                b"synthetic second",
                || Ok(()),
            )
            .unwrap();
            let mut file = area.current_named(record).unwrap().unwrap();
            assert_eq!(
                area.snapshot_bounded(&mut file, record.name(), false, record.limit())
                    .unwrap()
                    .bytes,
                b"synthetic second"
            );
            drop(file);
            assert_eq!(
                area.write_named(
                    record,
                    Some(b"synthetic second"),
                    &vec![b'a'; record.limit() + 1],
                    || Ok(())
                ),
                Err(FirstRunRefusal::Unsafe)
            );
        }
        assert!(
            area.current().unwrap().is_none(),
            "zrok never changes settings"
        );
    }

    #[test]
    fn tailscale_private_records_never_touch_zrok_or_settings() {
        let fixture = Fixture::new();
        let area = fixture.area();
        let zrok = Record::Zrok(HostedZrokRecord::Pairing);
        area.write_named(zrok, None, b"zrok fixture", || Ok(()))
            .unwrap();
        for name in HostedTailscaleRecord::ALL {
            let record = Record::Tailscale(name);
            assert!(area.current_named(record).unwrap().is_none());
            area.write_named(record, None, b"tail fixture", || Ok(()))
                .unwrap();
            assert_eq!(
                area.write_named(record, None, b"not absent", || Ok(())),
                Err(FirstRunRefusal::Busy)
            );
        }
        let mut file = area.current_named(zrok).unwrap().unwrap();
        assert_eq!(
            area.snapshot_bounded(&mut file, zrok.name(), false, zrok.limit())
                .unwrap()
                .bytes,
            b"zrok fixture"
        );
        assert!(area.current().unwrap().is_none());
    }

    #[test]
    fn hosted_pairing_record_reopen_preserves_all_refresh_verifier_bytes() {
        // Disposable native NTFS fixture only. Representative serialized
        // digests and expiries, never actual account/client/token material.
        let fixture = Fixture::new();
        let record = Record::Zrok(HostedZrokRecord::Pairing);
        let paired = br#"{"version":1,"issuer":"https://fixture.shares.zrok.io","routeKind":"zrok2","grantScope":"synthetic","paired":true,"client":{"id":"synthetic","secret":"digest-only","authMethod":"client_secret_basic"},"tokens":{"access":"digest-A","accessUntil":1700000900000,"refresh":"digest-R","refreshUntil":1702592000000}}"#;
        let rotated = br#"{"version":1,"issuer":"https://fixture.shares.zrok.io","routeKind":"zrok2","grantScope":"synthetic","paired":true,"client":{"id":"synthetic","secret":"digest-only","authMethod":"client_secret_basic"},"tokens":{"access":"digest-B","accessUntil":1700001800001,"refresh":"digest-S","refreshUntil":1702592900001}}"#;
        {
            let area = fixture.area();
            area.write_named(record, None, paired, || Ok(())).unwrap();
        }
        {
            let reopened = fixture.area();
            let snapshot = reopened.record_snapshot(record).unwrap().unwrap();
            assert_eq!(snapshot.bytes, paired);
            reopened
                .write_named(record, Some(paired), rotated, || Ok(()))
                .unwrap();
        }
        let reopened = fixture.area();
        assert_eq!(
            reopened.record_snapshot(record).unwrap().unwrap().bytes,
            rotated
        );
        assert!(
            reopened.current().unwrap().is_none(),
            "OAuth record never overwrites settings"
        );
    }

    #[test]
    fn hosted_record_hardlink_refuses_without_touching_source() {
        let fixture = Fixture::new();
        let area = fixture.area();
        let record = Record::Zrok(HostedZrokRecord::Pairing);
        area.write_named(record, None, b"synthetic pairing", || Ok(()))
            .unwrap();
        let path = fixture
            .path
            .join(String::from_utf16(record.name()).unwrap());
        let alias = fixture.path.join("synthetic-alias");
        fs::hard_link(&path, &alias).unwrap();
        assert!(area.current_named(record).is_err());
        assert_eq!(
            area.write_named(
                record,
                Some(b"synthetic pairing"),
                b"must not change",
                || Ok(())
            ),
            Err(FirstRunRefusal::Unsafe)
        );
        assert_eq!(fs::read(&alias).unwrap(), b"synthetic pairing");
        fs::remove_file(&alias).unwrap();
        let mut original = area.current_named(record).unwrap().unwrap();
        assert_eq!(
            area.snapshot_bounded(&mut original, record.name(), false, record.limit())
                .unwrap()
                .bytes,
            b"synthetic pairing"
        );
    }

    #[test]
    fn fresh_private_settings_are_verified_then_atomically_replaced() {
        let fixture = Fixture::new();
        let area = fixture.area();
        assert!(area.current().unwrap().is_none());
        area.write(None, b"synthetic first", || Ok(())).unwrap();
        let mut first = area.current().unwrap().unwrap();
        let snapshot = area.snapshot(&mut first, &FINAL, true).unwrap();
        assert_eq!(snapshot.bytes, b"synthetic first");
        let first_id = snapshot.stamp.identity;
        drop(first);
        assert_eq!(
            area.write(Some(b"wrong"), b"do not save", || Ok(())),
            Err(FirstRunRefusal::Busy)
        );
        area.write(Some(b"synthetic first"), b"synthetic second", || Ok(()))
            .unwrap();
        let mut final_file = area.current().unwrap().unwrap();
        let saved = area.snapshot(&mut final_file, &FINAL, true).unwrap();
        assert!(saved.stamp.identity != first_id);
        assert_eq!(saved.bytes, b"synthetic second");
    }

    #[test]
    fn rename_receipts_allow_only_definite_ordinary_refusals() {
        for status in [
            STATUS_ACCESS_DENIED,
            STATUS_SHARING_VIOLATION,
            STATUS_OBJECT_NAME_COLLISION,
        ] {
            assert_eq!(rename_outcome(status, status, 0), RenameOutcome::Refused);
            assert_eq!(
                rename_outcome(status, STATUS_PENDING, 0),
                RenameOutcome::Refused
            );
            assert_eq!(
                rename_outcome(status, STATUS_SUCCESS, 0),
                RenameOutcome::Uncertain
            );
            assert_eq!(rename_outcome(status, status, 1), RenameOutcome::Uncertain);
        }
        assert_eq!(
            rename_outcome(STATUS_SUCCESS, STATUS_SUCCESS, 0),
            RenameOutcome::Published
        );
        assert_eq!(
            rename_outcome(STATUS_SUCCESS, STATUS_PENDING, 0),
            RenameOutcome::Uncertain
        );
        assert_eq!(
            rename_outcome(STATUS_PENDING, STATUS_ACCESS_DENIED, 0),
            RenameOutcome::Uncertain
        );
        assert_eq!(
            rename_outcome(
                STATUS_REPARSE_POINT_ENCOUNTERED,
                STATUS_REPARSE_POINT_ENCOUNTERED,
                0
            ),
            RenameOutcome::Uncertain
        );
    }

    #[test]
    fn open_replacement_refuses_rename_and_cleans_only_own_stage() {
        let fixture = Fixture::new();
        let area = fixture.area();
        area.write(None, b"synthetic original", || Ok(())).unwrap();
        // A second ordinary read handle shares neither write nor delete.
        // Unlike the writer's own old handle, it remains open through rename,
        // causing NTFS to refuse replacement without touching the old bytes.
        let mut blocker = area.current().unwrap().unwrap();
        let original = area.snapshot(&mut blocker, &FINAL, true).unwrap();
        let checks = std::cell::Cell::new(0);
        assert_eq!(
            area.write(Some(b"synthetic original"), b"must not publish", || {
                checks.set(checks.get() + 1);
                Ok(())
            }),
            Err(FirstRunRefusal::Unavailable)
        );
        // Four owner checks precede native rename; a fifth authorizes cleanup
        // after a definite refusal. This catches an early precondition failure.
        assert_eq!(checks.get(), 5);
        let still_old = area.snapshot(&mut blocker, &FINAL, true).unwrap();
        assert_eq!(still_old.bytes, original.bytes);
        assert!(still_old.stamp.identity == original.stamp.identity);
        drop(blocker);
        let mut named = area.current().unwrap().unwrap();
        let named_old = area.snapshot(&mut named, &FINAL, true).unwrap();
        assert_eq!(named_old.bytes, original.bytes);
        assert!(named_old.stamp.identity == original.stamp.identity);
        // No leftover .settings-stage-* file. Enumeration is confined to this
        // synthetic private fixture and never used for production cleanup.
        let names = fs::read_dir(&fixture.path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        assert_eq!(names, vec![std::ffi::OsString::from("settings.json")]);
    }

    #[test]
    fn post_publication_refusal_never_deletes_new_settings() {
        let fixture = Fixture::new();
        let area = fixture.area();
        area.write(None, b"synthetic original", || Ok(())).unwrap();
        let checks = std::cell::Cell::new(0);
        assert_eq!(
            area.write(Some(b"synthetic original"), b"already published", || {
                checks.set(checks.get() + 1);
                if checks.get() == 5 {
                    return Err(FirstRunRefusal::Unsafe);
                }
                Ok(())
            }),
            Err(FirstRunRefusal::Unsafe)
        );
        assert_eq!(checks.get(), 5);
        let mut named = area.current().unwrap().unwrap();
        assert_eq!(
            area.snapshot(&mut named, &FINAL, true).unwrap().bytes,
            b"already published"
        );
    }

    // Test-only diagnostics on a disposable, empty fixture. No SID bytes,
    // account name, path, credential, or file data leave the process.
    fn describe_fixture_acl(file: &File, account: &[u8]) {
        let mut descriptor = null_mut();
        let mut owner = null_mut();
        let mut acl = null_mut();
        // SAFETY: live synthetic file and writable output slots.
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
            eprintln!("inherited fixture GetSecurityInfo status={status}");
            return;
        }
        let allocated = super::super::SecurityAllocation(descriptor);
        let mut control = 0;
        let mut revision = 0;
        // SAFETY: OS-owned live descriptor and bounded output slots.
        let valid = unsafe {
            IsValidSecurityDescriptor(allocated.0) != 0
                && GetSecurityDescriptorControl(allocated.0, &mut control, &mut revision) != 0
        };
        if !valid || owner.is_null() || acl.is_null() || !acl.is_aligned() {
            eprintln!(
                "inherited fixture descriptor valid={valid} owner_present={} acl_present={}",
                !owner.is_null(),
                !acl.is_null()
            );
            return;
        }
        // SAFETY: successful OS descriptor; observe only equality, not SID.
        let exact_owner = unsafe {
            IsValidSid(owner) != 0 && EqualSid(owner, account.as_ptr().cast_mut().cast()) != 0
        };
        // SAFETY: OS-supplied aligned ACL pointer in the valid descriptor.
        if unsafe { IsValidAcl(acl) } == 0 {
            eprintln!("inherited fixture invalid ACL owner_matches={exact_owner}");
            return;
        }
        // SAFETY: validated live ACL header.
        let header = unsafe { &*acl };
        eprintln!(
            "inherited fixture owner_matches={exact_owner} revision={revision} control={control:#06x} acl_revision={} acl_size={} ace_count={}",
            header.AclRevision, header.AclSize, header.AceCount
        );
        for index in 0..u32::from(header.AceCount.min(8)) {
            let mut raw = null_mut();
            // SAFETY: validated ACL and bounded ACE index, writable out-slot.
            if unsafe { GetAce(acl, index, &mut raw) } == 0 || raw.is_null() {
                continue;
            }
            let raw = raw.cast::<ACE_HEADER>();
            if !raw.is_aligned() {
                continue;
            }
            // SAFETY: GetAce returned a validated ACL entry header.
            let ace = unsafe { &*raw };
            if matches!(ace.AceType, 0 | 1) && ace.AceSize >= 8 {
                // SAFETY: access-allowed/denied ACE has the initialized
                // four-byte mask at offset 4; unaligned read is explicit.
                let mask = unsafe { raw.cast::<u8>().add(4).cast::<u32>().read_unaligned() };
                eprintln!(
                    "inherited fixture ACE index={index} type={} flags={:#04x} mask={mask:#010x}",
                    ace.AceType, ace.AceFlags
                );
            }
        }
    }

    #[test]
    fn exact_inherited_private_file_is_readable_then_replaced_by_protected_stage() {
        let fixture = Fixture::new();
        let area = fixture.area();
        // Test only: generate a genuinely inherited ACL using the OS's
        // automatic-inheritance API. Merely omitting the DACL in NtCreateFile
        // does not establish that the modern inheritance algorithm ran.
        // Start with an empty, newly created, exactly protected fixture file;
        // neither a user's existing file nor its owner is modified.
        let account = area.account.checked_bytes().unwrap();
        let initial = ExactDacl::for_object(&area.account, Role::Lock).unwrap();
        let mut sd = SECURITY_DESCRIPTOR::default();
        prepare_descriptor(&mut sd, account, &initial).unwrap();
        let mut file = area
            .open_leaf(
                &FINAL,
                GENERIC_READ | GENERIC_WRITE | WRITE_DAC,
                FILE_SHARE_READ,
                Some(&mut sd),
            )
            .unwrap()
            .unwrap();
        area.inspect(&file, &FINAL, false).unwrap();
        let mut empty = ACL::default();
        // SAFETY: aligned stack ACL, exactly its typed extent. Empty is not
        // a NULL DACL: it grants no explicit access to anyone.
        assert_ne!(
            unsafe { InitializeAcl(&mut empty, size_of::<ACL>() as u32, ACL_REVISION) },
            0
        );
        // SAFETY: fixed new synthetic file, no owner/group/SACL change. Ask
        // Windows to apply its actual inherited ACL from the already verified
        // protected fixture parent; never hand-build the resulting ACE flags.
        let status = unsafe {
            SetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | UNPROTECTED_DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &empty,
                null_mut(),
            )
        };
        assert_eq!(status, ERROR_SUCCESS, "synthetic file inheritance status");
        assert!(area.inspect(&file, &FINAL, false).is_err());
        if let Err(error) = area.inspect(&file, &FINAL, true) {
            describe_fixture_acl(&file, account);
            panic!("OS did not create exact private inherited settings ACL: {error:?}");
        }
        file.write_all(b"synthetic inherited").unwrap();
        file.sync_all().unwrap();
        drop(file);
        area.write(Some(b"synthetic inherited"), b"synthetic protected", || {
            Ok(())
        })
        .unwrap();
        let mut protected = area.current().unwrap().unwrap();
        assert_eq!(
            area.snapshot(&mut protected, &FINAL, false).unwrap().bytes,
            b"synthetic protected"
        );
    }
}
