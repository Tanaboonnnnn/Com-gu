//! Explicit local first-run consent and a retained, ordinary Windows parent.
//! No legacy profile, provider authority, automatic startup, or restart binding.

use super::{
    AdmittedInternalParent, HeldInternalFirstRun, RetainedProfileAnchor, create_internal_first_run,
    empty_receipt,
    foreground_evidence::{Subject, folder, subject},
    observe, queried,
    reopen::InstalledFreshOrigin,
    setup_state::{
        CommittedFreshLocalDefaults, FreshLocalDefaultsError, VerifiedFreshLocalDefaults,
        commit_fixed_fresh_defaults,
    },
    verify_local_ntfs, widen,
};
use crate::{
    FirstRunError, FirstRunRefusal,
    policy::{AccountSid, Identity, Role},
};
use std::{
    fs::File,
    mem::{size_of, size_of_val},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows_sys::Wdk::{
    Foundation::OBJECT_ATTRIBUTES,
    Storage::FileSystem::{
        FILE_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_NO_RECALL, FILE_SYNCHRONOUS_IO_NONALERT,
        NtCreateFile,
    },
};
use windows_sys::Win32::{
    Foundation::{
        HWND, INVALID_HANDLE_VALUE, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE,
        STATUS_REPARSE_POINT_ENCOUNTERED, STATUS_SUCCESS, UNICODE_STRING,
    },
    Storage::FileSystem::{
        FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY, FILE_ATTRIBUTE_OFFLINE,
        FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_TAG_INFO, FILE_NAME_NORMALIZED,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
        GetFinalPathNameByHandleW, QueryDosDeviceW, READ_CONTROL, SYNCHRONIZE, VOLUME_NAME_GUID,
    },
    System::Threading::{GetCurrentProcessId, GetCurrentThreadId},
    UI::{
        Shell::FOLDERID_LocalAppData,
        WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId, IDNO, IDYES, MB_DEFBUTTON2,
            MB_ICONWARNING, MB_YESNO, MessageBoxW,
        },
    },
};

const MAX_COMPONENTS: usize = 64;
const MAX_COMPONENT_UNITS: usize = 255;
const CONSENT_AGE: Duration = Duration::from_secs(30);
const FILE_OPENED: usize = 1;
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct OneDecision;

impl OneDecision {
    fn take() -> Result<Self, FreshSetupApprovalError> {
        IN_FLIGHT
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| FreshSetupApprovalError::Busy)?;
        Ok(Self)
    }
}

impl Drop for OneDecision {
    fn drop(&mut self) {
        IN_FLIGHT.store(false, Ordering::Release);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FreshSetupApprovalError {
    Declined,
    Busy,
    Unqualified,
    Unavailable,
}

/// An expiring, non-cloneable result of local native foreground confirmation.
/// Contains no supplied path or settings authority. It can only be consumed by
/// the fixed, fresh v5 first-run operation.
pub struct ApprovedForegroundFreshSetup(FreshApprovalContext);

/// A separate one-use decision explicitly authorizing fixed local defaults.
/// It does not authorize a provider, startup, or access to pre-v5 data.
pub struct ApprovedForegroundFreshLocalDefaults(FreshApprovalContext);

/// An acquisition failure remains distinct from failure after a fresh lock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfirmedFreshLocalDefaultsError {
    Acquisition(FirstRunError),
    LocalDefaults(FreshLocalDefaultsError),
}

enum IntendedSetup {
    FolderOnly,
    FolderAndLocalDefaults,
}

pub(super) struct FreshApprovalContext {
    owner: Subject,
    local: Box<[u16]>,
    volume: LocalVolumeName,
    approved_at: Instant,
    origin: Option<InstalledFreshOrigin>,
    _one_decision: OneDecision,
}

pub(super) fn current_foreground() -> Result<HWND, FreshSetupApprovalError> {
    // SAFETY: these queries transfer no handles; the process-ID out slot is local.
    let window = unsafe { GetForegroundWindow() };
    if window.is_null() {
        return Err(FreshSetupApprovalError::Unqualified);
    }
    let mut process = 0;
    // SAFETY: the HWND is used only as an OS query operand, never dereferenced.
    let thread = unsafe { GetWindowThreadProcessId(window, &mut process) };
    // SAFETY: these pseudo-identity queries have no caller-controlled inputs.
    let local_thread = unsafe { GetCurrentThreadId() };
    // SAFETY: this process ID query has no caller-controlled inputs.
    let local_process = unsafe { GetCurrentProcessId() };
    if thread == 0 || thread != local_thread || process != local_process {
        return Err(FreshSetupApprovalError::Unqualified);
    }
    Ok(window)
}

/// Call only from the installed Core's explicit native Setup action on the
/// foreground UI thread. No file is opened here. An event ID alone is not consent.
pub fn confirm_fresh_setup() -> Result<ApprovedForegroundFreshSetup, FreshSetupApprovalError> {
    confirm_fresh_context(IntendedSetup::FolderOnly).map(ApprovedForegroundFreshSetup)
}

/// Ask once from the installed Core's explicit native Setup action on its
/// own foreground UI thread. The answer grants only the named local effects.
pub fn confirm_fresh_local_defaults_setup()
-> Result<ApprovedForegroundFreshLocalDefaults, FreshSetupApprovalError> {
    confirm_fresh_context(IntendedSetup::FolderAndLocalDefaults)
        .map(ApprovedForegroundFreshLocalDefaults)
}

fn foreground_refusal_marker(stage: &'static str) -> String {
    format!("COMGU_FRESH_SETUP_REFUSED:FOREGROUND:{stage}")
}

fn record_foreground_refusal(stage: &'static str) {
    use std::io::Write as _;
    let _ = writeln!(
        std::io::stderr().lock(),
        "{}",
        foreground_refusal_marker(stage)
    );
}

fn require_same_foreground(
    window: HWND,
    stage: &'static str,
) -> Result<(), FreshSetupApprovalError> {
    match current_foreground() {
        Ok(current) if current == window => Ok(()),
        Ok(_) => {
            record_foreground_refusal(stage);
            Err(FreshSetupApprovalError::Unqualified)
        }
        Err(error) => {
            record_foreground_refusal(stage);
            Err(error)
        }
    }
}

fn confirm_fresh_context(
    intended: IntendedSetup,
) -> Result<FreshApprovalContext, FreshSetupApprovalError> {
    let one_decision = OneDecision::take()?;
    let window = match current_foreground() {
        Ok(window) => window,
        Err(error) => {
            record_foreground_refusal("INITIAL");
            return Err(error);
        }
    };
    let owner = subject().map_err(|_| FreshSetupApprovalError::Unqualified)?;
    // Shell DONT_VERIFY and the DOS mapping are metadata-only observations.
    // Anchor the decision to their exact values before human confirmation.
    let local = folder(&FOLDERID_LocalAppData).map_err(|_| FreshSetupApprovalError::Unavailable)?;
    let (drive, _) = local_parts(&local).map_err(|_| FreshSetupApprovalError::Unqualified)?;
    let volume = query_local_volume(drive).map_err(|_| FreshSetupApprovalError::Unqualified)?;
    same_subject(&owner).map_err(|_| FreshSetupApprovalError::Unqualified)?;

    let folder_text =
        widen(b"Create the separate ComGu 5 data folder? ComGu 4 is left unchanged.\0");
    let defaults_text = widen(
        b"Set up ComGu 5 on this account?\r\n\r\n\
          This creates a separate ComGu 5 data folder and saves the local default settings. \
          It does not change existing ComGu data, connections, credentials, or startup settings.\0",
    );
    let text: &[u16] = match intended {
        IntendedSetup::FolderOnly => &folder_text,
        IntendedSetup::FolderAndLocalDefaults => &defaults_text,
    };
    let title = widen(b"ComGu 5 setup\0");
    require_same_foreground(window, "BEFORE_DIALOG")?;
    // SAFETY: the actual current process/thread window and both NUL terminated
    // buffers are live for the synchronous modal call. No privileged dialog.
    let approved_at = match unsafe {
        MessageBoxW(
            window,
            text.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
        )
    } {
        IDYES => Instant::now(),
        IDNO => return Err(FreshSetupApprovalError::Declined),
        _ => return Err(FreshSetupApprovalError::Unavailable),
    };
    require_same_foreground(window, "AFTER_DIALOG")?;
    let approval = FreshApprovalContext {
        owner,
        local,
        volume,
        approved_at,
        origin: None,
        _one_decision: one_decision,
    };
    approval
        .revalidate_scope()
        .map_err(|_| FreshSetupApprovalError::Unqualified)?;
    require_same_foreground(window, "FINAL")?;
    if approval.approved_at.elapsed() > CONSENT_AGE {
        return Err(FreshSetupApprovalError::Unqualified);
    }
    Ok(approval)
}

/// Consume the native decision off the UI thread. Only the genuine fresh directory
/// and lock may be created, using the unchanged exclusive-create operation.
pub fn create_confirmed_internal_first_run(
    approval: ApprovedForegroundFreshSetup,
) -> Result<HeldInternalFirstRun, FirstRunError> {
    acquire_confirmed_fresh(&approval.0)
}

/// Complete both locally approved effects on the dedicated Core owner
/// worker. No intermediate permit or uncommitted guard escapes on this path.
pub fn initialize_confirmed_fresh_local_defaults(
    approval: ApprovedForegroundFreshLocalDefaults,
) -> Result<CommittedFreshLocalDefaults, ConfirmedFreshLocalDefaultsError> {
    let held = acquire_confirmed_fresh(&approval.0)
        .map_err(ConfirmedFreshLocalDefaultsError::Acquisition)?;
    let permit = AuthorizedFreshLocalDefaultsSetup { held, approval };
    commit_fixed_fresh_defaults(permit).map_err(ConfirmedFreshLocalDefaultsError::LocalDefaults)
}

// Bind the native Yes to this exact installed owner's earlier qualified
// missing-root observation. Both are required on the product path.
pub(super) fn initialize_installed_fresh_local_defaults(
    mut approval: ApprovedForegroundFreshLocalDefaults,
    origin: InstalledFreshOrigin,
) -> Result<CommittedFreshLocalDefaults, ConfirmedFreshLocalDefaultsError> {
    approval.0.origin = Some(origin);
    initialize_confirmed_fresh_local_defaults(approval)
}

// The first-run guard drops before the in-flight decision on the error path.
pub(super) struct AuthorizedFreshLocalDefaultsSetup {
    held: HeldInternalFirstRun,
    approval: ApprovedForegroundFreshLocalDefaults,
}

impl AuthorizedFreshLocalDefaultsSetup {
    pub(super) fn held(&self) -> &HeldInternalFirstRun {
        &self.held
    }

    pub(super) fn revalidate_write(&self) -> Result<(), FirstRunRefusal> {
        self.approval.0.revalidate_scope()
    }

    pub(super) fn into_held_after_verified_commit(
        self,
        _proof: VerifiedFreshLocalDefaults,
    ) -> HeldInternalFirstRun {
        self.held
    }
}

fn acquire_confirmed_fresh(
    approval: &FreshApprovalContext,
) -> Result<HeldInternalFirstRun, FirstRunError> {
    approval
        .revalidate_scope()
        .map_err(FirstRunError::NoNewRoot)?;
    let inspect_parent = held_local_parent(&approval.local, &approval.volume, ParentUse::Fresh);
    let parent = inspect_parent.map_err(FirstRunError::NoNewRoot)?;
    let account = approval
        .owner
        .copy_account()
        .map_err(|_| FirstRunError::NoNewRoot(FirstRunRefusal::Unsafe))?;
    let anchor = parent.into_anchor(account);
    if approval
        .origin
        .as_ref()
        .is_some_and(|origin| !origin.matches_parent(&anchor))
    {
        return Err(FirstRunError::NoNewRoot(FirstRunRefusal::Unsafe));
    }
    create_internal_first_run(AdmittedInternalParent { anchor }, approval)
}

impl FreshApprovalContext {
    pub(super) fn revalidate_scope(&self) -> Result<(), FirstRunRefusal> {
        if self.approved_at.elapsed() > CONSENT_AGE {
            return Err(FirstRunRefusal::Unsafe);
        }
        same_subject(&self.owner)?;
        let current = folder(&FOLDERID_LocalAppData).map_err(|_| FirstRunRefusal::Unavailable)?;
        if current != self.local {
            return Err(FirstRunRefusal::Unsafe);
        }
        let (drive, _) = local_parts(&current)?;
        if query_local_volume(drive)? != self.volume {
            return Err(FirstRunRefusal::Unsafe);
        }
        if let Some(origin) = &self.origin {
            origin.revalidate(&self.owner, &self.local, &self.volume)?;
        }
        same_subject(&self.owner)?;
        if self.approved_at.elapsed() > CONSENT_AGE {
            return Err(FirstRunRefusal::Unsafe);
        }
        // The account observation above can block. Check the live worker
        // reservation once more without I/O immediately before the effect.
        if let Some(origin) = &self.origin {
            origin.require_reserved()?;
        }
        Ok(())
    }
}

pub(super) fn same_subject(expected: &Subject) -> Result<(), FirstRunRefusal> {
    let current = subject().map_err(|_| FirstRunRefusal::Unsafe)?;
    if !expected
        .same_observation(&current)
        .map_err(|_| FirstRunRefusal::Unsafe)?
    {
        return Err(FirstRunRefusal::Unsafe);
    }
    Ok(())
}

struct HeldLocalParent {
    directory: File,
    ancestors: Box<[File]>,
    identity: super::Identity,
}

impl HeldLocalParent {
    fn into_anchor(self, account: AccountSid) -> RetainedProfileAnchor {
        RetainedProfileAnchor {
            directory: self.directory,
            ancestors: self.ancestors,
            information: self.identity,
            account,
        }
    }
}

#[derive(Clone, Copy)]
enum ParentUse {
    Fresh,
    ExistingRead,
    SettingsRead,
    SettingsWrite,
}

impl ParentUse {
    fn options(self) -> u32 {
        match self {
            Self::Fresh => FILE_DIRECTORY_FILE,
            // Windows does not document combining DIRECTORY_FILE with
            // NO_RECALL. Only metadata opens, with mandatory typed checks.
            Self::ExistingRead | Self::SettingsRead | Self::SettingsWrite => FILE_OPEN_NO_RECALL,
        }
    }

    fn leaf_access(self, final_parent: bool) -> u32 {
        match self {
            Self::Fresh if final_parent => FILE_ADD_SUBDIRECTORY,
            Self::SettingsRead if final_parent => READ_CONTROL,
            Self::SettingsWrite if final_parent => READ_CONTROL | FILE_ADD_FILE,
            _ => 0,
        }
    }
}

pub(super) fn held_existing_read_anchor(
    candidate: &[u16],
    approved_volume: &LocalVolumeName,
    account: AccountSid,
) -> Result<RetainedProfileAnchor, FirstRunRefusal> {
    held_local_parent(candidate, approved_volume, ParentUse::ExistingRead)
        .map(|parent| parent.into_anchor(account))
}

fn held_local_parent(
    candidate: &[u16],
    approved_volume: &LocalVolumeName,
    usage: ParentUse,
) -> Result<HeldLocalParent, FirstRunRefusal> {
    let (drive, parts) = local_parts(candidate)?;
    if query_local_volume(drive)? != *approved_volume {
        return Err(FirstRunRefusal::Unsafe);
    }
    let (root, root_guid) = volume_root(approved_volume, usage)?;
    let root_id = observe(&root, Role::Directory)?;
    let mut retained = Vec::with_capacity(parts.len() + 1);
    retained.push((root, root_id));
    for (index, part) in parts.iter().enumerate() {
        let (previous, parent_id) = retained.last().ok_or(FirstRunRefusal::Unsafe)?;
        refuse_observed_offline(previous)?;
        let at = DirectoryAt::Relative {
            parent: previous,
            part,
            final_parent: index + 1 == parts.len(),
        };
        let child = open_directory(at, usage)?;
        let id = observe(&child, Role::Directory)?;
        if !id.is_distinct_child_of(*parent_id) || retained.iter().any(|(_, old)| *old == id) {
            return Err(FirstRunRefusal::Unsafe);
        }
        verify_local_ntfs(&child)?;
        retained.push((child, id));
    }
    // Requery the role mapping, but never open the DOS drive. Compare both
    // the native-root handle identity and its OS volume GUID across the walk.
    if query_local_volume(drive)? != *approved_volume {
        return Err(FirstRunRefusal::Unsafe);
    }
    let (second_root, second_guid) = volume_root(approved_volume, usage)?;
    if observe(&second_root, Role::Directory)? != root_id || second_guid != root_guid {
        return Err(FirstRunRefusal::Unsafe);
    }
    for (dir, expected) in &retained {
        refuse_observed_offline(dir)?;
        if observe(dir, Role::Directory)? != *expected {
            return Err(FirstRunRefusal::Unsafe);
        }
    }
    let (directory, identity) = retained.pop().ok_or(FirstRunRefusal::Unsafe)?;
    let ancestors = retained
        .into_iter()
        .map(|(file, _)| file)
        .collect::<Vec<_>>()
        .into_boxed_slice();
    Ok(HeldLocalParent {
        directory,
        ancestors,
        identity,
    })
}

pub(super) fn local_parts(candidate: &[u16]) -> Result<(&[u16], Vec<&[u16]>), FirstRunRefusal> {
    let Some((root, tail)) = candidate.split_at_checked(3) else {
        return Err(FirstRunRefusal::Unsafe);
    };
    if !matches!(root[0], 65..=90 | 97..=122) || root[1..] != [58, 92] || tail.is_empty() {
        return Err(FirstRunRefusal::Unsafe);
    }
    let mut parts = Vec::new();
    for part in tail.split(|unit| *unit == 92) {
        if parts.len() == MAX_COMPONENTS || !ordinary_component(part) {
            return Err(FirstRunRefusal::Unsafe);
        }
        parts.push(part);
    }
    Ok((root, parts))
}

fn ordinary_component(part: &[u16]) -> bool {
    !part.is_empty()
        && part.len() <= MAX_COMPONENT_UNITS
        && !matches!(part.last().copied(), Some(32 | 46))
        && part
            .iter()
            .all(|unit| !matches!(*unit, 0..=31 | 34 | 42 | 47 | 58 | 60 | 62 | 63 | 92 | 124))
        && char::decode_utf16(part.iter().copied()).all(|decoded| decoded.is_ok())
}

#[derive(Eq, PartialEq)]
pub(super) struct LocalVolumeName(Box<[u16]>);

pub(super) fn query_local_volume(drive: &[u16]) -> Result<LocalVolumeName, FirstRunRefusal> {
    if !matches!(drive, [65..=90 | 97..=122, 58, 92]) {
        return Err(FirstRunRefusal::Unsafe);
    }
    let drive = [drive[0], drive[1], 0];
    let mut output = [0u16; 256];
    // SAFETY: the input drive name ends in NUL, and the fixed out buffer
    // is writable. This queries Object Manager names; no filesystem is opened.
    let used = unsafe { QueryDosDeviceW(drive.as_ptr(), output.as_mut_ptr(), output.len() as u32) }
        as usize;
    if used == 0 || used > output.len() {
        return Err(FirstRunRefusal::Unavailable);
    }
    one_native_volume(&output[..used]).ok_or(FirstRunRefusal::Unsafe)
}

fn one_native_volume(output: &[u16]) -> Option<LocalVolumeName> {
    // QueryDosDevice reports old mappings as additional NUL-terminated
    // strings. Refuse all such lists, aliases, remote devices and suffixes.
    let name = output.strip_suffix(&[0, 0])?;
    let prefix = widen(b"\\Device\\HarddiskVolume");
    let number = name.strip_prefix(prefix.as_slice())?;
    if number.is_empty()
        || number.len() > 10
        || !matches!(number[0], 49..=57)
        || !number.iter().all(|digit| matches!(*digit, 48..=57))
    {
        return None;
    }
    let mut rooted = name.to_vec();
    rooted.push(92);
    Some(LocalVolumeName(rooted.into_boxed_slice()))
}

pub(super) fn refuse_observed_offline(file: &File) -> Result<(), FirstRunRefusal> {
    // These handle attributes can reveal offline or virtualized contents.
    // A clear result is not a no-recall guarantee for a directory open.
    let tag: FILE_ATTRIBUTE_TAG_INFO = queried(file)?;
    if tag.FileAttributes & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS) != 0 {
        return Err(FirstRunRefusal::Unsafe);
    }
    Ok(())
}

fn volume_root(
    name: &LocalVolumeName,
    usage: ParentUse,
) -> Result<(File, Box<[u16]>), FirstRunRefusal> {
    let file = open_directory(DirectoryAt::NativeVolume(name), usage)?;
    refuse_observed_offline(&file)?;
    verify_local_ntfs(&file)?;
    if !matches!(usage, ParentUse::Fresh) {
        observe(&file, Role::Directory)?;
    }
    let mut actual = [0u16; 64];
    // SAFETY: borrow the owned root handle and writable fixed-size stack buffer.
    let length = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            actual.as_mut_ptr(),
            actual.len() as u32,
            FILE_NAME_NORMALIZED | VOLUME_NAME_GUID,
        )
    } as usize;
    if length == 0 || length >= actual.len() {
        return Err(FirstRunRefusal::Unavailable);
    }
    if !is_guid_volume_root(&actual[..length]) {
        return Err(FirstRunRefusal::Unsafe);
    }
    Ok((file, actual[..length].into()))
}

// Held metadata-only ancestry for the explicit direct read and separately
// host-approved edit root. Neither grants content authority by its existence;
// both use the existing no-create directory access, not fresh app-data rights.
pub(super) struct HeldWorkspaceDirectory {
    chain: Vec<(File, Identity, Vec<u16>)>,
}

impl HeldWorkspaceDirectory {
    pub(super) fn open(
        documents: &[u16],
        mapped: &LocalVolumeName,
        project: &[u16],
    ) -> Result<Self, FirstRunRefusal> {
        let (drive, parts) = local_parts(documents)?;
        if parts.len() != 3 || query_local_volume(drive)? != *mapped {
            return Err(FirstRunRefusal::Unsafe);
        }
        Self::open_chain(
            drive,
            parts.into_iter().chain(std::iter::once(project)),
            mapped,
            ParentUse::ExistingRead,
        )
    }

    /// Only a trusted host-supplied canonical approved path and the exact
    /// previously approved object ID may enter the edit root walker. Never
    /// construct this from a remote request's root selector.
    pub(super) fn open_trusted_edit(
        path: &std::path::Path,
        expected: &[u8; 24],
    ) -> Result<Self, FirstRunRefusal> {
        use std::os::windows::ffi::OsStrExt;
        let candidate: Vec<_> = path.as_os_str().encode_wide().collect();
        if candidate.len() >= 1024 {
            return Err(FirstRunRefusal::Unsafe);
        }
        let (drive, parts) = local_parts(&candidate)?;
        let mapped = query_local_volume(drive)?;
        let held = Self::open_chain(drive, parts, &mapped, ParentUse::ExistingRead)?;
        let (_, actual, _) = held.project()?;
        let mut identity = [0u8; 24];
        identity[..8].copy_from_slice(&actual.volume.to_be_bytes());
        identity[8..].copy_from_slice(&actual.id);
        if &identity != expected {
            return Err(FirstRunRefusal::Unsafe);
        }
        Ok(held)
    }

    // Private settings backend supplies only an OS-known fixed installed
    // path. It separately verifies this final directory's exact private ACL.
    pub(super) fn open_settings(
        path: &std::path::Path,
        write: bool,
    ) -> Result<Self, FirstRunRefusal> {
        use std::os::windows::ffi::OsStrExt;
        let candidate: Vec<_> = path.as_os_str().encode_wide().collect();
        if candidate.len() >= 1024 {
            return Err(FirstRunRefusal::Unsafe);
        }
        let (drive, parts) = local_parts(&candidate)?;
        let mapped = query_local_volume(drive)?;
        let usage = if write {
            ParentUse::SettingsWrite
        } else {
            ParentUse::SettingsRead
        };
        Self::open_chain(drive, parts, &mapped, usage)
    }

    fn open_chain<'a>(
        drive: &[u16],
        parts: impl IntoIterator<Item = &'a [u16]>,
        mapped: &LocalVolumeName,
        usage: ParentUse,
    ) -> Result<Self, FirstRunRefusal> {
        let (root, guid) = volume_root(mapped, usage)?;
        let root_id = workspace_directory_identity(&root)?;
        let mut canonical = guid.into_vec();
        let mut chain = vec![(root, root_id, canonical.clone())];
        let mut parts = parts.into_iter().peekable();
        while let Some(part) = parts.next() {
            let (parent, parent_id, _) = chain.last().ok_or(FirstRunRefusal::Unsafe)?;
            let child = open_directory(
                DirectoryAt::Relative {
                    parent,
                    part,
                    final_parent: parts.peek().is_none(),
                },
                usage,
            )?;
            let id = workspace_directory_identity(&child)?;
            if !id.is_distinct_child_of(*parent_id)
                || chain.iter().any(|(_, existing, _)| *existing == id)
            {
                return Err(FirstRunRefusal::Unsafe);
            }
            if canonical.last() != Some(&92) {
                canonical.push(92);
            }
            canonical.extend_from_slice(part);
            require_normalized_name(&child, &canonical)?;
            chain.push((child, id, canonical.clone()));
        }
        let (again, again_guid) = volume_root(mapped, usage)?;
        if query_local_volume(drive)? != *mapped
            || workspace_directory_identity(&again)? != root_id
            || Some(again_guid.as_ref()) != chain.first().map(|entry| entry.2.as_slice())
        {
            return Err(FirstRunRefusal::Unsafe);
        }
        let result = Self { chain };
        result.revalidate()?;
        Ok(result)
    }

    pub(super) fn revalidate(&self) -> Result<(), FirstRunRefusal> {
        for (file, id, exact) in &self.chain {
            if workspace_directory_identity(file)? != *id {
                return Err(FirstRunRefusal::Unsafe);
            }
            require_normalized_name(file, exact)?;
        }
        Ok(())
    }

    // The two rooted walks already hold each actual local NTFS directory
    // object. This is containment by physical identity, not lexical case or
    // by comparing only today's two terminal path spellings.
    pub(super) fn require_appdata_disjoint(
        &self,
        owner: &super::PhysicalProfileLease,
    ) -> Result<(), FirstRunRefusal> {
        use FirstRunRefusal::Unsafe;

        if owner.parent.ancestors.is_empty() {
            return Err(Unsafe);
        }
        let (_, project, _) = self.project()?;
        let protected_parent = workspace_directory_identity(&owner.parent.directory)?;
        let protected_state = workspace_directory_identity(&owner.directory)?;
        if protected_parent != owner.parent.information
            || project == protected_state
            || self.chain.iter().any(|(_, id, _)| *id == protected_parent)
        {
            return Err(Unsafe);
        }
        for ancestor in owner.parent.ancestors.as_ref() {
            if workspace_directory_identity(ancestor)? == project {
                return Err(Unsafe);
            }
        }
        Ok(())
    }

    pub(super) fn into_handles(self) -> Box<[File]> {
        self.chain
            .into_iter()
            .map(|(handle, _, _)| handle)
            .collect::<Vec<_>>()
            .into_boxed_slice()
    }

    pub(super) fn project(&self) -> Result<(&File, Identity, &[u16]), FirstRunRefusal> {
        self.chain
            .last()
            .map(|(file, id, path)| (file, *id, path.as_slice()))
            .ok_or(FirstRunRefusal::Unsafe)
    }
}

fn workspace_directory_identity(file: &File) -> Result<Identity, FirstRunRefusal> {
    refuse_observed_offline(file)?;
    let tag: FILE_ATTRIBUTE_TAG_INFO = queried(file)?;
    if tag.FileAttributes & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_RECALL_ON_OPEN
        != 0
    {
        return Err(FirstRunRefusal::Unsafe);
    }
    verify_local_ntfs(file)?;
    observe(file, Role::Directory)
}

// Only called after positive local NTFS/ordinary handle qualification.
pub(super) fn require_normalized_name(file: &File, exact: &[u16]) -> Result<(), FirstRunRefusal> {
    let mut actual = [0u16; 1024];
    // SAFETY: scoped handle, fixed buffer; no alias/opened fallback.
    let length = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            actual.as_mut_ptr(),
            actual.len() as u32,
            FILE_NAME_NORMALIZED | VOLUME_NAME_GUID,
        )
    } as usize;
    if length == 0 || length >= actual.len() || &actual[..length] != exact {
        return Err(FirstRunRefusal::Unsafe);
    }
    Ok(())
}

pub(super) fn is_guid_volume_root(path: &[u16]) -> bool {
    let prefix = widen(b"\\\\?\\Volume{");
    let suffix = widen(b"}\\");
    path.strip_prefix(prefix.as_slice())
        .and_then(|tail| tail.strip_suffix(suffix.as_slice()))
        .is_some_and(|guid| {
            guid.len() == 36
                && guid.iter().enumerate().all(|(index, unit)| {
                    if matches!(index, 8 | 13 | 18 | 23) {
                        *unit == 45
                    } else {
                        matches!(*unit, 48..=57 | 65..=70 | 97..=102)
                    }
                })
        })
}

enum DirectoryAt<'a> {
    NativeVolume(&'a LocalVolumeName),
    Relative {
        parent: &'a File,
        part: &'a [u16],
        final_parent: bool,
    },
}

fn open_directory(at: DirectoryAt<'_>, usage: ParentUse) -> Result<File, FirstRunRefusal> {
    let read = FILE_READ_ATTRIBUTES | FILE_TRAVERSE | SYNCHRONIZE;
    let (root, units, rights) = match at {
        // No DOS link is opened. This sealed absolute NT name is only the
        // directly mapped local volume device, with a single root separator.
        DirectoryAt::NativeVolume(volume) => (null_mut(), volume.0.as_ref(), read),
        DirectoryAt::Relative {
            parent,
            part,
            final_parent,
        } => {
            if !ordinary_component(part) {
                return Err(FirstRunRefusal::Unsafe);
            }
            // Let Windows authorize only the final namespace operation.
            let add = usage.leaf_access(final_parent);
            (parent.as_raw_handle(), part, read | add)
        }
    };
    let mut name = [0u16; MAX_COMPONENT_UNITS];
    name[..units.len()].copy_from_slice(units);
    let length = size_of_val(units) as u16;
    let counted = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: name.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: root,
        ObjectName: &counted,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        SecurityDescriptor: null(),
        SecurityQualityOfService: null(),
    };
    let mut raw = null_mut();
    let mut receipt = empty_receipt();
    // SAFETY: inputs are live through synchronous completion. The name is
    // either the exact typed NT volume root or one validated component
    // relative to an already held synchronous parent. FILE_OPEN is nonmutating.
    let status = unsafe {
        NtCreateFile(
            &mut raw,
            rights,
            &attributes,
            &mut receipt,
            null(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_OPEN,
            usage.options() | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    };
    if status != STATUS_SUCCESS {
        return Err(if status == STATUS_REPARSE_POINT_ENCOUNTERED {
            FirstRunRefusal::Unsafe
        } else {
            FirstRunRefusal::Unavailable
        });
    }
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(FirstRunRefusal::Unavailable);
    }
    // SAFETY: documented synchronous success transferred the unique handle.
    let file = File::from(unsafe { OwnedHandle::from_raw_handle(raw) });
    // SAFETY: only read the completed synchronous status on the exact success path.
    if unsafe { receipt.Anonymous.Status } != STATUS_SUCCESS || receipt.Information != FILE_OPENED {
        return Err(FirstRunRefusal::Unavailable);
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_the_actual_folder_parser_without_opening_a_path() {
        let input: Vec<_> = "C:\\Users\\\u{e1c}\u{e39}\u{e49}\u{e43}\u{e0a}\u{e49}\\AppData\\Local"
            .encode_utf16()
            .collect();
        let (root, parts) = local_parts(&input).unwrap();
        assert_eq!(root, widen(b"C:\\"));
        assert_eq!(parts.len(), 4);
        for invalid in [
            r"C:\",
            r"C:\Users\..\Local",
            r"C:\Users\Alias.\Local",
            r"C:\Users\Profile:stream",
            r"C:\\Users\Local",
            r"\\server\share\Local",
            r"C:Users\Local",
        ] {
            assert!(local_parts(&invalid.encode_utf16().collect::<Vec<_>>()).is_err());
        }
    }

    #[test]
    fn dos_mapping_must_be_one_direct_native_volume() {
        let valid = widen(b"\\Device\\HarddiskVolume7\0\0");
        let parsed = one_native_volume(&valid).unwrap();
        assert_eq!(parsed.0.as_ref(), widen(b"\\Device\\HarddiskVolume7\\"));
        for invalid in [
            "\\Device\\HarddiskVolume7\\dir\0\0",
            "\\Device\\Mup\\server\\share\0\0",
            "\\??\\C:\\alias\0\0",
            "\\Device\\HarddiskVolume7\0\\Device\\HarddiskVolume8\0\0",
            "\\Device\\HarddiskVolume7\0",
        ] {
            assert!(one_native_volume(&invalid.encode_utf16().collect::<Vec<_>>()).is_none());
        }
    }

    #[test]
    fn foreground_refusal_markers_are_fixed() {
        assert_eq!(
            foreground_refusal_marker("INITIAL"),
            "COMGU_FRESH_SETUP_REFUSED:FOREGROUND:INITIAL"
        );
        assert_eq!(
            foreground_refusal_marker("BEFORE_DIALOG"),
            "COMGU_FRESH_SETUP_REFUSED:FOREGROUND:BEFORE_DIALOG"
        );
        assert_eq!(
            foreground_refusal_marker("AFTER_DIALOG"),
            "COMGU_FRESH_SETUP_REFUSED:FOREGROUND:AFTER_DIALOG"
        );
        assert_eq!(
            foreground_refusal_marker("FINAL"),
            "COMGU_FRESH_SETUP_REFUSED:FOREGROUND:FINAL"
        );
    }

    #[test]
    fn volume_root_shape_does_not_admit_a_drive_mapped_to_a_subdirectory() {
        let volume = r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\";
        assert!(is_guid_volume_root(
            &volume.encode_utf16().collect::<Vec<_>>()
        ));
        let child = format!("{volume}directory");
        assert!(!is_guid_volume_root(
            &child.encode_utf16().collect::<Vec<_>>()
        ));
    }
}
