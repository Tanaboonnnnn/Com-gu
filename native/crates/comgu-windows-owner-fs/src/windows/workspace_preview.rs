//! Bounded, explicit native read. This is not a general file engine or MCP route.

use super::{
    HeldProductProfile, Identity, PaintLease, PaintPin, WorkspacePaintAuthority,
    WorkspaceReadBinding, empty_receipt,
    foreground_evidence::{Subject, default_folder, folder},
    fresh_setup::{
        HeldWorkspaceDirectory, LocalVolumeName, local_parts, query_local_volume,
        require_normalized_name, same_subject,
    },
    queried, verify_local_ntfs, widen,
};
use crate::{
    ApprovedLocalWorkspacePreview, ApprovedWorkspaceInspection, FirstRunRefusal,
    LocalWorkspacePreviewOffer,
};
use std::{
    fs::File,
    io::Read,
    mem::{size_of, size_of_val},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    time::Duration,
};
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_NO_RECALL, FILE_SYNCHRONOUS_IO_NONALERT,
            NtCreateFile,
        },
    },
    Win32::{
        Foundation::{
            GetHandleInformation, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, OBJ_DONT_REPARSE,
            STATUS_SUCCESS, UNICODE_STRING,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, FILE_ATTRIBUTE_TAG_INFO,
            FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_DESCRIPTOR,
            FILE_ID_DESCRIPTOR_0, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
            FILE_SHARE_READ, FILE_STANDARD_INFO, FILE_TYPE_DISK, FileIdType,
            GetFileInformationByHandle, GetFileType, OpenFileById, SYNCHRONIZE,
        },
        UI::Shell::{FOLDERID_Documents, FOLDERID_Profile},
    },
};
use zeroize::Zeroizing;

const FILE_OPENED: usize = 1;
const CAP: usize = 16 * 1024;
const DISPLAY: usize = 512;
const MAX_LINES: usize = 6;
const MAX_UNITS_PER_ROW: usize = 72;

// Neither owner/transport callers nor an ordinary UI control expose the contents.
pub struct LocalWorkspacePreview {
    text: Box<Zeroizing<[u16; DISPLAY]>>,
    used: usize,
    scope: WorkspacePaintAuthority,
    lease: PaintLease,
    _custody: Box<WorkspaceDeliveryCustody>,
}

impl LocalWorkspacePreview {
    pub(super) fn paint_pin(&self) -> Option<PaintPin> {
        self.lease.try_pin()
    }

    pub(super) fn text(&self) -> &[u16] {
        &self.text[..self.used]
    }

    pub(super) fn scope(&self) -> &WorkspacePaintAuthority {
        &self.scope
    }

    pub(super) fn expired(&self) -> bool {
        self.scope.check_live().is_err() || self.lease.revoked()
    }
}

#[derive(Eq, PartialEq)]
pub(super) struct WorkspaceRole {
    documents: Box<[u16]>,
    volume: LocalVolumeName,
}

impl WorkspaceRole {
    pub(super) fn observe(owner: &Subject) -> Result<Self, FirstRunRefusal> {
        use FirstRunRefusal::{Unavailable, Unsafe};

        same_subject(owner)?;
        let token_profile = owner.user_profile_path().map_err(|_| Unavailable)?;
        let profile = folder(&FOLDERID_Profile).map_err(|_| Unavailable)?;
        let documents = folder(&FOLDERID_Documents).map_err(|_| Unavailable)?;
        // Denial corroboration only. The worker qualifies actual ancestry
        // and normalized spelling through its retained local NTFS handles.
        if token_profile != profile
            || default_folder(&FOLDERID_Profile).map_err(|_| Unavailable)? != profile
            || default_folder(&FOLDERID_Documents).map_err(|_| Unavailable)? != documents
        {
            return Err(Unsafe);
        }
        let (drive, parts) = local_parts(&profile)?;
        if parts.len() != 2 || parts[0] != widen(b"Users") {
            return Err(Unsafe);
        }
        let suffix = documents.strip_prefix(profile.as_ref()).ok_or(Unsafe)?;
        if suffix != widen(b"\\Documents") {
            return Err(Unsafe);
        }
        let volume = query_local_volume(drive)?;
        same_subject(owner)?;
        Ok(Self { documents, volume })
    }
}

pub(super) struct WorkspaceChoice {
    project: String,
    leaf: String,
    start: usize,
    end: usize,
}

impl WorkspaceChoice {
    pub(super) fn parse(input: &[u16]) -> Option<Self> {
        if input.is_empty() || input.len() > 79 {
            return None;
        }
        let ascii = input
            .iter()
            .map(|unit| u8::try_from(*unit).ok())
            .collect::<Option<Vec<_>>>()?;
        let request = std::str::from_utf8(&ascii).ok()?;
        let (path, range) = request.split_once(':')?;
        let (project, leaf) = path.split_once('/')?;
        if !component(project) || !component(leaf.strip_suffix(".txt")?) {
            return None;
        }
        let (start, end) = range.split_once('-')?;
        let start = number(start)?;
        let end = number(end)?;
        if end < start || end - start >= MAX_LINES {
            return None;
        }
        Some(Self {
            project: project.into(),
            leaf: leaf.into(),
            start,
            end,
        })
    }

    pub(super) fn consent_text(&self) -> Vec<u16> {
        format!(
            "Read lines {} to {} from the verified Documents/{}/{}?\r\n\r\n\
             The text is a brief private snapshot in this Core window. The read-only \
             handle may briefly prevent changes while reading. Nothing is sent or saved.\0",
            self.start, self.end, self.project, self.leaf,
        )
        .encode_utf16()
        .collect()
    }
}

fn component(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 32
        || !bytes[0].is_ascii_alphanumeric()
        || !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return false;
    }
    let upper = value.to_ascii_uppercase();
    !matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !(upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit())
}

fn number(value: &str) -> Option<usize> {
    let bytes = value.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 4
        || bytes[0] == b'0'
        || !bytes.iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    value.parse().ok()
}

/// One bounded parked qualification. Contains actual retained metadata handles,
/// and grants nothing by its existence. Used only by the owning StatusHost.
pub struct HeldLocalWorkspaceQualification {
    binding: WorkspaceReadBinding,
    workspace: HeldWorkspaceDirectory,
    metadata: File,
    admitted: FileBinding,
    canonical: Vec<u16>,
}

impl HeldLocalWorkspaceQualification {
    pub fn remaining(&self) -> Option<Duration> {
        self.binding.remaining()
    }

    pub fn matches_content(&self, approval: &ApprovedLocalWorkspacePreview) -> bool {
        self.binding.matches(approval)
    }

    pub fn matches_offer(&self, offer: &LocalWorkspacePreviewOffer) -> bool {
        self.binding.matches_offer(offer)
    }
}

// Retain physical objects, not any reusable workspace selector or source bytes.
struct WorkspaceDeliveryCustody {
    _ancestry: Box<[File]>,
    _metadata: File,
}

/// Final bounded snapshot and one remaining read share. No data accessor.
pub struct CompletedLocalWorkspaceRead {
    view: LocalWorkspacePreview,
    source: LocalWorkspacePublishHold,
}

/// Keep the original read share through the immediate mailbox reply only.
pub struct LocalWorkspacePublishHold {
    _source: File,
}

impl CompletedLocalWorkspaceRead {
    pub fn for_reply(self) -> Option<(LocalWorkspacePreview, LocalWorkspacePublishHold)> {
        (!self.view.expired()).then_some((self.view, self.source))
    }
}

pub(super) fn inspect(
    owner: &HeldProductProfile,
    permit: ApprovedWorkspaceInspection,
) -> Result<(HeldLocalWorkspaceQualification, LocalWorkspacePreviewOffer), FirstRunRefusal> {
    permit.revalidate_held(owner)?;
    let (choice, role) = permit.selection();
    let project: Vec<u16> = choice.project.encode_utf16().collect();
    let name: Vec<u16> = choice.leaf.encode_utf16().collect();
    let workspace = HeldWorkspaceDirectory::open(&role.documents, &role.volume, &project)?;
    workspace.require_appdata_disjoint(owner)?;
    let (directory, directory_id, path) = workspace.project()?;
    let mut canonical = path.to_vec();
    canonical.push(92);
    canonical.extend_from_slice(&name);

    permit.check_live()?;
    let metadata = open_metadata(directory, &name)?;
    let admitted = observe(&metadata, &canonical, directory_id)?;
    workspace.revalidate()?;
    workspace.require_appdata_disjoint(owner)?;
    permit.revalidate_held(owner)?;
    let (binding, offer) = permit.qualify();
    let qualified = HeldLocalWorkspaceQualification {
        binding,
        workspace,
        metadata,
        admitted,
        canonical,
    };
    Ok((qualified, offer))
}

pub(super) fn read(
    owner: &HeldProductProfile,
    qualified: HeldLocalWorkspaceQualification,
    permit: ApprovedLocalWorkspacePreview,
) -> Result<CompletedLocalWorkspaceRead, FirstRunRefusal> {
    use FirstRunRefusal::{Unavailable, Unsafe};

    if !qualified.matches_content(&permit) || qualified.remaining().is_none() {
        return Err(Unsafe);
    }
    permit.revalidate_held(owner)?;
    let HeldLocalWorkspaceQualification {
        workspace,
        metadata,
        admitted,
        canonical,
        ..
    } = qualified;
    let choice = permit.selection();
    let name: Vec<u16> = choice.leaf.encode_utf16().collect();
    let (directory, directory_id, _) = workspace.project()?;
    workspace.revalidate()?;
    workspace.require_appdata_disjoint(owner)?;
    let literal_again = open_metadata(directory, &name)?;
    if observe(&literal_again, &canonical, directory_id)? != admitted
        || observe(&metadata, &canonical, directory_id)? != admitted
    {
        return Err(Unsafe);
    }

    permit.revalidate_held(owner)?;
    permit.check_live()?;
    let mut source = open_by_id(&metadata, admitted.index)?;
    if observe(&source, &canonical, directory_id)? != admitted {
        return Err(Unsafe);
    }
    let mut bytes = Zeroizing::new([0_u8; CAP + 1]);
    permit.revalidate_held(owner)?;
    permit.check_live()?;
    source
        .read_exact(&mut bytes[..admitted.size])
        .map_err(|_| Unavailable)?;
    permit.check_live()?;
    if source
        .read(&mut bytes[admitted.size..=admitted.size])
        .map_err(|_| Unavailable)?
        != 0
    {
        return Err(Unsafe);
    }
    let (text, used) = numbered(&bytes[..admitted.size], choice)?;
    let named_again = open_metadata(directory, &name)?;
    if observe(&named_again, &canonical, directory_id)? != admitted
        || observe(&source, &canonical, directory_id)? != admitted
    {
        return Err(Unsafe);
    }
    workspace.revalidate()?;
    workspace.require_appdata_disjoint(owner)?;
    permit.revalidate_held(owner)?;
    permit.check_live()?;
    let view = LocalWorkspacePreview {
        text,
        used,
        scope: permit.into_paint_scope(),
        lease: owner.paint_lease(),
        _custody: Box::new(WorkspaceDeliveryCustody {
            _ancestry: workspace.into_handles(),
            _metadata: metadata,
        }),
    };
    Ok(CompletedLocalWorkspaceRead {
        view,
        source: LocalWorkspacePublishHold { _source: source },
    })
}

#[derive(Eq, PartialEq)]
struct FileBinding {
    identity: Identity,
    index: u64,
    size: usize,
}

fn observe(
    file: &File,
    canonical: &[u16],
    directory: Identity,
) -> Result<FileBinding, FirstRunRefusal> {
    use FirstRunRefusal::{Unavailable, Unsafe};

    let raw = file.as_raw_handle();
    let mut flags = 0;
    // SAFETY: live held file and writable fixed-size output.
    if unsafe { GetFileType(raw) } != FILE_TYPE_DISK
        || unsafe { GetHandleInformation(raw, &mut flags) } == 0
        || flags & HANDLE_FLAG_INHERIT != 0
    {
        return Err(Unsafe);
    }
    verify_local_ntfs(file)?;
    let tag: FILE_ATTRIBUTE_TAG_INFO = queried(file)?;
    let details: FILE_STANDARD_INFO = queried(file)?;
    let full_id: FILE_ID_INFO = queried(file)?;
    let blocked = FILE_ATTRIBUTE_HIDDEN
        | FILE_ATTRIBUTE_SYSTEM
        | FILE_ATTRIBUTE_REPARSE_POINT
        | FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
    if tag.FileAttributes & blocked != 0
        || tag.ReparseTag != 0
        || details.Directory
        || details.DeletePending
        || details.NumberOfLinks != 1
    {
        return Err(Unsafe);
    }
    let identity = Identity {
        volume: full_id.VolumeSerialNumber,
        id: full_id.FileId.Identifier,
    };
    if !identity.is_known() || !identity.is_distinct_child_of(directory) {
        return Err(Unsafe);
    }
    require_normalized_name(file, canonical)?;

    let mut separate = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: query the native NTFS index independently, never truncate the full ID.
    if unsafe { GetFileInformationByHandle(raw, &mut separate) } == 0 {
        return Err(Unavailable);
    }
    let index = (u64::from(separate.nFileIndexHigh) << 32) | u64::from(separate.nFileIndexLow);
    let size = usize::try_from(details.EndOfFile).map_err(|_| Unsafe)?;
    if index == 0 || size > CAP {
        return Err(Unsafe);
    }
    Ok(FileBinding {
        identity,
        index,
        size,
    })
}

fn open_metadata(directory: &File, name: &[u16]) -> Result<File, FirstRunRefusal> {
    let mut name = name.to_vec();
    let extent = size_of_val(name.as_slice()) as u16;
    let literal = UNICODE_STRING {
        Length: extent,
        MaximumLength: extent,
        Buffer: name.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: directory.as_raw_handle(),
        ObjectName: &literal,
        Attributes: OBJ_DONT_REPARSE,
        SecurityDescriptor: null(),
        SecurityQualityOfService: null(),
    };
    let mut raw = null_mut();
    let mut receipt = empty_receipt();
    // SAFETY: one validated direct literal, held synchronous parent, no content
    // data access, no write/delete sharing, creation, fallback or reparse.
    let status = unsafe {
        NtCreateFile(
            &mut raw,
            FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            &attributes,
            &mut receipt,
            null(),
            0,
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_NO_RECALL | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    };
    if status != STATUS_SUCCESS || raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(FirstRunRefusal::Unavailable);
    }
    // SAFETY: documented synchronous NtCreateFile success transferred a file.
    let file = File::from(unsafe { OwnedHandle::from_raw_handle(raw) });
    // SAFETY: read the completed synchronous receipt on exact success only.
    if unsafe { receipt.Anonymous.Status } != STATUS_SUCCESS || receipt.Information != FILE_OPENED {
        return Err(FirstRunRefusal::Unavailable);
    }
    Ok(file)
}

fn open_by_id(metadata: &File, index: u64) -> Result<File, FirstRunRefusal> {
    let mut native = FILE_ID_DESCRIPTOR_0::default();
    native.FileId = i64::from_ne_bytes(index.to_ne_bytes());
    let descriptor = FILE_ID_DESCRIPTOR {
        dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: FileIdType,
        Anonymous: native,
    };
    // SAFETY: original retained metadata file on qualified local NTFS; exact
    // native index, read only, no inheritance, and no data-capable name open.
    let raw = unsafe {
        OpenFileById(
            metadata.as_raw_handle(),
            &descriptor,
            FILE_READ_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_SHARE_READ,
            null(),
            FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_OPEN_REPARSE_POINT,
        )
    };
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(FirstRunRefusal::Unavailable);
    }
    // SAFETY: documented success returns one owned handle.
    Ok(File::from(unsafe { OwnedHandle::from_raw_handle(raw) }))
}

type NumberedPreview = (Box<Zeroizing<[u16; DISPLAY]>>, usize);

fn numbered(raw: &[u8], request: &WorkspaceChoice) -> Result<NumberedPreview, FirstRunRefusal> {
    use FirstRunRefusal::Unsafe;

    let text = std::str::from_utf8(raw).map_err(|_| Unsafe)?;
    // v4.1.7 strips a leading UTF-8 byte-order mark before numbering, up to two in
    // practice because TextDecoder drops one and stripBom the next. v5 strips
    // exactly one; a second, or any embedded mark, still fails the display check.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut wide = Box::new(Zeroizing::new([0; DISPLAY]));
    let mut used = 0;
    for (offset, row) in text.lines().enumerate() {
        let line = offset + 1;
        if line < request.start {
            continue;
        }
        if line > request.end {
            break;
        }
        let count = row.encode_utf16().count();
        if count > MAX_UNITS_PER_ROW || row.chars().any(unsupported_display_char) {
            return Err(Unsafe);
        }
        let prefix = format!("{line}: ");
        for unit in prefix
            .encode_utf16()
            .chain(row.encode_utf16())
            .chain([13, 10])
        {
            *wide.get_mut(used).ok_or(Unsafe)? = unit;
            used += 1;
        }
    }
    if used == 0 {
        let empty = widen(b"No lines in the requested range.");
        wide[..empty.len()].copy_from_slice(&empty);
        used = empty.len();
    }
    Ok((wide, used))
}

fn unsupported_display_char(value: char) -> bool {
    value.is_control()
        || matches!(value, '\u{061c}' | '\u{200e}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{206f}' | '\u{feff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(input: &str) -> Option<WorkspaceChoice> {
        WorkspaceChoice::parse(&input.encode_utf16().collect::<Vec<_>>())
    }

    #[test]
    fn accepts_only_literal_owned_project_leaf_and_bounded_line_range() {
        assert!(parse("Project_9/notes.txt:2-7").is_some());
        for invalid in [
            "Project/../notes.txt:1-2",
            "Project/notes.txt:1-7",
            "Project/COM1.txt:1-2",
            "Project/notes.txt::$DATA:1-2",
            "Project/notes.txt:01-2",
            "\\Project/notes.txt:1-2",
        ] {
            assert!(parse(invalid).is_none());
        }
    }

    #[test]
    fn only_the_requested_literal_rows_become_the_preview() {
        let request = parse("Project/notes.txt:2-3").unwrap();
        let sample = b"omit\r\nline & literal\r\nthird\r\nnot selected";
        let (units, used) = numbered(sample, &request).unwrap();
        assert_eq!(
            String::from_utf16_lossy(&units[..used]),
            "2: line & literal\r\n3: third\r\n"
        );
        assert!(numbered(b"one\nunsafe\0", &request).is_err());
        assert!(numbered(b"one\n\xff", &request).is_err());
    }

    #[test]
    fn one_leading_byte_order_mark_is_skipped_before_numbering() {
        let sample = b"\xef\xbb\xbfone\r\ntwo\r\nthree";
        let request = parse("Project/notes.txt:1-2").unwrap();
        let (units, used) = numbered(sample, &request).unwrap();
        assert_eq!(
            String::from_utf16_lossy(&units[..used]),
            "1: one\r\n2: two\r\n"
        );
        let later = parse("Project/notes.txt:2-3").unwrap();
        let (units, used) = numbered(sample, &later).unwrap();
        assert_eq!(
            String::from_utf16_lossy(&units[..used]),
            "2: two\r\n3: three\r\n"
        );
    }

    #[test]
    fn a_second_or_embedded_byte_order_mark_is_still_unsafe() {
        let request = parse("Project/notes.txt:1-2").unwrap();
        assert!(numbered(b"\xef\xbb\xbf\xef\xbb\xbfone\ntwo", &request).is_err());
        assert!(numbered(b"one\xef\xbb\xbftwo\nthree", &request).is_err());
    }

    #[test]
    fn a_byte_order_mark_only_file_matches_an_empty_one() {
        let request = parse("Project/notes.txt:1-2").unwrap();
        let (bom_units, bom_used) = numbered(b"\xef\xbb\xbf", &request).unwrap();
        let (empty_units, empty_used) = numbered(b"", &request).unwrap();
        assert_eq!(bom_units[..bom_used], empty_units[..empty_used]);
        assert_eq!(
            String::from_utf16_lossy(&bom_units[..bom_used]),
            "No lines in the requested range."
        );
    }
}
