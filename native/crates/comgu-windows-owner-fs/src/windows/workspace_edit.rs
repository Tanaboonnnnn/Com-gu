//! Conditional edit primitive for one host-approved NTFS directory.
//! The runtime must own the exact grant/epoch and a shared mutation claim
//! across all editing paths before dispatch. Never accept a root from RPC.
//! An existing explicit owner directory is retained; data opens are by file ID
//! only, after literal no-reparse metadata lookup and full identity checks.

use super::{
    HandleInfo, Identity, Role, empty_receipt,
    fresh_setup::{HeldWorkspaceDirectory, require_normalized_name},
    observe, queried, verify_local_ntfs,
};
use crate::FirstRunRefusal;
use std::{
    fs::File,
    mem::{size_of, size_of_val},
    os::windows::{
        fs::FileExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
};
use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE_FLAG_INHERIT};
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
            GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE, OBJ_DONT_REPARSE, STATUS_SUCCESS,
            UNICODE_STRING,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, FILE_ATTRIBUTE_TAG_INFO,
            FILE_BASIC_INFO, FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0, FILE_ID_INFO, FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO, FILE_TRAVERSE, FILE_TYPE_DISK,
            FileBasicInfo, FileIdType, GetFileInformationByHandle, GetFileType, OpenFileById,
            SYNCHRONIZE,
        },
    },
};
use zeroize::Zeroize;
// Keep the pinned existing no-alloc zeroize configuration. Only this
// private bounded byte buffer owns text and clears its initialized bytes.
struct PrivateBytes(Vec<u8>);
impl std::ops::Deref for PrivateBytes {
    type Target = Vec<u8>;
    fn deref(&self) -> &Vec<u8> {
        &self.0
    }
}
impl std::ops::DerefMut for PrivateBytes {
    fn deref_mut(&mut self) -> &mut Vec<u8> {
        &mut self.0
    }
}
impl Drop for PrivateBytes {
    fn drop(&mut self) {
        self.0.as_mut_slice().zeroize();
    }
}

use crate::workspace_edit_contract::{MAX_BYTES, WriteFailure, components, plain_text};
const FILE_OPENED: usize = 1;
const BLOCKED: u32 = FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_RECALL_ON_OPEN
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
// FILE_FLAG_OPEN_NO_RECALL is not a general guarantee against virtual storage;
// explicit local NTFS and ordinary handle qualification also remain mandatory.

impl HandleInfo for FILE_BASIC_INFO {
    const CLASS: windows_sys::Win32::Storage::FileSystem::FILE_INFO_BY_HANDLE_CLASS = FileBasicInfo;
}

/// No lease can be inferred from a file handle. A trusted host must hold the
/// same editing claim as ChatGPT and verify the current exact root identity,
/// pairing grant/epoch, folder permissions, read/edit and read-only switch.
/// The final synchronous check must not perform I/O or wait.
pub trait EditAuthority {
    fn revalidate(&self, root: &[u8; 24]) -> bool;
    fn still_enabled(&self) -> bool;
}

#[derive(Debug, Eq, PartialEq)]
pub enum EditFailure<E> {
    Plan(E),
    Unsafe,
    Disabled,
    Conflict,
    Unavailable,
    OriginalVerified,
    Unconfirmed,
}
impl<E> From<FirstRunRefusal> for EditFailure<E> {
    fn from(error: FirstRunRefusal) -> Self {
        match error {
            FirstRunRefusal::Unsafe | FirstRunRefusal::Occupied => Self::Unsafe,
            FirstRunRefusal::Busy => Self::Conflict,
            FirstRunRefusal::Unavailable => Self::Unavailable,
        }
    }
}

/// No raw file handle or canonical path leaves this object; the trusted
/// planner sees only one bounded original and verified readback. Constructor is
/// restricted to a locally acquired approved directory; this module does not
/// author or authorize such a capability from a string.
pub struct HeldEditRoot {
    approval: HeldWorkspaceDirectory,
    directory: Dir,
}
struct Dir {
    file: File,
    identity: Identity,
    name: Vec<u16>,
}

impl HeldEditRoot {
    /// The path is a canonical absolute local path supplied by the profile
    /// owner from an approved workspace, and expected is its previously
    /// pinned native volume/FileId identity. The rooted walk rejects reparse
    /// ancestors and holds every directory without delete sharing for this
    /// edit. No path or identity supplied by RPC may be used here.
    pub fn from_trusted_path(
        path: &std::path::Path,
        expected: &[u8; 24],
    ) -> Result<Self, FirstRunRefusal> {
        let approval = HeldWorkspaceDirectory::open_trusted_edit(path, expected)?;
        let (file, identity, name) = approval.project()?;
        let directory = Dir {
            file: file.try_clone().map_err(|_| FirstRunRefusal::Unavailable)?,
            identity,
            name: name.to_vec(),
        };
        let root = Self {
            approval,
            directory,
        };
        root.revalidate()?;
        if &root.identity() != expected {
            return Err(FirstRunRefusal::Unsafe);
        }
        Ok(root)
    }

    fn revalidate(&self) -> Result<(), FirstRunRefusal> {
        self.approval.revalidate()?;
        self.directory.revalidate()
    }

    pub fn identity(&self) -> [u8; 24] {
        let mut value = [0; 24];
        value[..8].copy_from_slice(&self.directory.identity.volume.to_be_bytes());
        value[8..].copy_from_slice(&self.directory.identity.id);
        value
    }

    /// The trusted planner checks the exact expected digest and returns one
    /// bounded replacement. This primitive independently rechecks metadata
    /// and raw bytes before writing that replacement. The returned bytes are
    /// the actual readback, never a predicted success receipt.
    pub fn replace<E>(
        &self,
        relative: &str,
        authority: &impl EditAuthority,
        plan: impl FnOnce(&[u8]) -> Result<Vec<u8>, E>,
    ) -> Result<VerifiedBytes, EditFailure<E>> {
        self.replace_with_writer(relative, authority, plan, write_replacement)
    }

    fn replace_with_writer<E>(
        &self,
        relative: &str,
        authority: &impl EditAuthority,
        plan: impl FnOnce(&[u8]) -> Result<Vec<u8>, E>,
        writer: impl FnOnce(&File, &[u8]) -> Result<(), WriteFailure>,
    ) -> Result<VerifiedBytes, EditFailure<E>> {
        let root = self.identity();
        if !authority.revalidate(&root) {
            return Err(EditFailure::Disabled);
        }
        let target = self.pin(relative)?;
        // No content read, write, truncate or data-capable literal open occurs
        // before the ordinary singleton target is qualified.
        if !authority.revalidate(&root) {
            return Err(EditFailure::Disabled);
        }
        let data = open_by_id(&target.metadata, target.initial.index)?;
        let before = snapshot(&data, &target)?;
        if before.stamp != target.initial {
            return Err(EditFailure::Conflict);
        }
        if !plain_text(&before.bytes) {
            return Err(EditFailure::Unsafe);
        }
        let replacement = PrivateBytes(plan(&before.bytes).map_err(EditFailure::Plan)?);
        if !plain_text(&replacement) || replacement.as_slice() == before.bytes.as_slice() {
            return Err(EditFailure::Unsafe);
        }
        if !authority.revalidate(&root) {
            return Err(EditFailure::Disabled);
        }
        let current = snapshot(&data, &target)?;
        if current.stamp != before.stamp || current.bytes.as_slice() != before.bytes.as_slice() {
            return Err(EditFailure::Conflict);
        }
        if !authority.still_enabled() {
            return Err(EditFailure::Disabled);
        }

        match writer(&data, &replacement) {
            Ok(()) => {
                let verified =
                    snapshot::<E>(&data, &target).map_err(|_| EditFailure::Unconfirmed)?;
                if verified.bytes.as_slice() != replacement.as_slice() || !authority.still_enabled()
                {
                    return Err(EditFailure::Unconfirmed);
                }
                Ok(VerifiedBytes(verified.bytes))
            }
            Err(failure) => {
                let current =
                    snapshot::<E>(&data, &target).map_err(|_| EditFailure::Unconfirmed)?;
                if current.bytes.as_slice() == before.bytes.as_slice() {
                    return Err(EditFailure::OriginalVerified);
                }
                if !failure.matches_known(&before.bytes, &replacement, &current.bytes)
                    || !authority.revalidate(&root)
                {
                    return Err(EditFailure::Unconfirmed);
                }
                let again = snapshot::<E>(&data, &target).map_err(|_| EditFailure::Unconfirmed)?;
                if again.stamp != current.stamp
                    || again.bytes.as_slice() != current.bytes.as_slice()
                    || !authority.still_enabled()
                {
                    return Err(EditFailure::Unconfirmed);
                }
                // Rollback touches only the same descriptor and exact bytes
                // positively attributable to our own completed write prefix.
                // If the grant or known write state is uncertain, stop.
                write_replacement(&data, &before.bytes).map_err(|_| EditFailure::Unconfirmed)?;
                let restored =
                    snapshot::<E>(&data, &target).map_err(|_| EditFailure::Unconfirmed)?;
                if restored.bytes.as_slice() != before.bytes.as_slice() {
                    return Err(EditFailure::Unconfirmed);
                }
                Err(EditFailure::OriginalVerified)
            }
        }
    }

    fn pin<E>(&self, relative: &str) -> Result<Target<'_>, EditFailure<E>> {
        let names = components(relative).ok_or(EditFailure::Unsafe)?;
        self.revalidate()?;
        let mut ancestry: Vec<Dir> = Vec::new();
        for component in &names[..names.len() - 1] {
            let parent = ancestry.last().unwrap_or(&self.directory);
            let file = open_metadata(&parent.file, component, true)?;
            let identity = directory_identity(&file)?;
            if !identity.is_distinct_child_of(parent.identity)
                || identity == self.directory.identity
                || ancestry.iter().any(|d| d.identity == identity)
            {
                return Err(EditFailure::Unsafe);
            }
            let name = join_name(&parent.name, component)?;
            require_normalized_name(&file, &name)?;
            ancestry.push(Dir {
                file,
                identity,
                name,
            });
        }
        let last = names.last().ok_or(EditFailure::Unsafe)?.clone();
        let parent = ancestry.last().unwrap_or(&self.directory);
        let name = join_name(&parent.name, &last)?;
        let metadata = open_metadata(&parent.file, &last, false)?;
        let initial = file_stamp(&metadata, &name, parent.identity)?;
        let target = Target {
            root: self,
            ancestry,
            metadata,
            leaf: last,
            name,
            initial,
        };
        target.revalidate()?;
        Ok(target)
    }
}

pub struct VerifiedBytes(PrivateBytes);
impl VerifiedBytes {
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}

fn join_name(parent: &[u16], child: &[u16]) -> Result<Vec<u16>, FirstRunRefusal> {
    let mut full = parent.to_vec();
    if full.last() != Some(&92) {
        full.push(92);
    }
    full.extend_from_slice(child);
    if full.len() >= 1024 {
        return Err(FirstRunRefusal::Unsafe);
    }
    Ok(full)
}

fn directory_identity(file: &File) -> Result<Identity, FirstRunRefusal> {
    verify_local_ntfs(file)?;
    let tag: FILE_ATTRIBUTE_TAG_INFO = queried(file)?;
    if tag.FileAttributes & BLOCKED != 0 {
        return Err(FirstRunRefusal::Unsafe);
    }
    observe(file, Role::Directory)
}
impl Dir {
    fn revalidate(&self) -> Result<(), FirstRunRefusal> {
        if directory_identity(&self.file)? != self.identity {
            return Err(FirstRunRefusal::Unsafe);
        }
        require_normalized_name(&self.file, &self.name)
    }
}

fn open_metadata(parent: &File, name: &[u16], directory: bool) -> Result<File, FirstRunRefusal> {
    let mut name = name.to_vec();
    let extent = size_of_val(name.as_slice()) as u16;
    let literal = UNICODE_STRING {
        Length: extent,
        MaximumLength: extent,
        Buffer: name.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &literal,
        Attributes: OBJ_DONT_REPARSE,
        SecurityDescriptor: null(),
        SecurityQualityOfService: null(),
    };
    let mut raw = null_mut();
    let mut receipt = empty_receipt();
    let (options, access) = if directory {
        (0, FILE_TRAVERSE)
    } else {
        (FILE_NON_DIRECTORY_FILE, 0)
    };
    // SAFETY: a single validated counted literal below a retained directory.
    // Fixed existing-only metadata access, no follow, no creation; deny
    // delete sharing. Allow write sharing ONLY to later acquire the checked
    // by-ID exclusive data handle (which denies all further data sharing).
    let status = unsafe {
        NtCreateFile(
            &mut raw,
            FILE_READ_ATTRIBUTES | SYNCHRONIZE | access,
            &attributes,
            &mut receipt,
            null(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_OPEN,
            options | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_NO_RECALL,
            null(),
            0,
        )
    };
    if status != STATUS_SUCCESS || raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(FirstRunRefusal::Unavailable);
    }
    // SAFETY: exact completed success transfers one owned handle.
    let file = File::from(unsafe { OwnedHandle::from_raw_handle(raw) });
    // SAFETY: inspect the synchronous receipt only after exact completed success.
    if unsafe { receipt.Anonymous.Status } != STATUS_SUCCESS || receipt.Information != FILE_OPENED {
        return Err(FirstRunRefusal::Unavailable);
    }
    Ok(file)
}

fn native_index(file: &File) -> Result<u64, FirstRunRefusal> {
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: live held file, fixed writable information structure.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
        return Err(FirstRunRefusal::Unavailable);
    }
    let index =
        (u64::from(information.nFileIndexHigh) << 32) | u64::from(information.nFileIndexLow);
    if index == 0 {
        return Err(FirstRunRefusal::Unsafe);
    }
    Ok(index)
}

fn open_by_id(metadata: &File, index: u64) -> Result<File, FirstRunRefusal> {
    let mut native = FILE_ID_DESCRIPTOR_0::default();
    native.FileId = i64::from_ne_bytes(index.to_ne_bytes());
    let descriptor = FILE_ID_DESCRIPTOR {
        dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: FileIdType,
        Anonymous: native,
    };
    // Generic write is needed by the standard-library truncation
    // operation. This descriptor never leaves the primitive and cannot
    // share data access, writes or deletion with another handle.
    // SAFETY: trusted local NTFS held hint, independently checked file index,
    // exact typed descriptor; no fallback/reparse, no inheritable handle.
    let raw = unsafe {
        OpenFileById(
            metadata.as_raw_handle(),
            &descriptor,
            GENERIC_READ | GENERIC_WRITE | SYNCHRONIZE,
            0,
            null(),
            FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_OPEN_REPARSE_POINT,
        )
    };
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(FirstRunRefusal::Unavailable);
    }
    // SAFETY: documented non-invalid returned handle transfers ownership.
    Ok(File::from(unsafe { OwnedHandle::from_raw_handle(raw) }))
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Stamp {
    identity: Identity,
    index: u64,
    size: usize,
    creation: i64,
    last_write: i64,
    change: i64,
}
fn file_stamp(file: &File, name: &[u16], parent: Identity) -> Result<Stamp, FirstRunRefusal> {
    verify_local_ntfs(file)?;
    let raw = file.as_raw_handle();
    let mut flags = 0;
    // SAFETY: live handle; writable local flag value.
    if unsafe { GetFileType(raw) } != FILE_TYPE_DISK
        || unsafe { GetHandleInformation(raw, &mut flags) } == 0
        || flags & HANDLE_FLAG_INHERIT != 0
    {
        return Err(FirstRunRefusal::Unsafe);
    }
    let tag: FILE_ATTRIBUTE_TAG_INFO = queried(file)?;
    let detail: FILE_STANDARD_INFO = queried(file)?;
    let id: FILE_ID_INFO = queried(file)?;
    let basic: FILE_BASIC_INFO = queried(file)?;
    let identity = Identity {
        volume: id.VolumeSerialNumber,
        id: id.FileId.Identifier,
    };
    let size = usize::try_from(detail.EndOfFile).map_err(|_| FirstRunRefusal::Unsafe)?;
    if tag.FileAttributes & (BLOCKED | FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0
        || tag.ReparseTag != 0
        || detail.Directory
        || detail.DeletePending
        || detail.NumberOfLinks != 1
        || !identity.is_distinct_child_of(parent)
        || !identity.is_known()
        || size > MAX_BYTES
    {
        return Err(FirstRunRefusal::Unsafe);
    }
    require_normalized_name(file, name)?;
    Ok(Stamp {
        identity,
        index: native_index(file)?,
        size,
        creation: basic.CreationTime,
        last_write: basic.LastWriteTime,
        change: basic.ChangeTime,
    })
}
struct Target<'a> {
    root: &'a HeldEditRoot,
    ancestry: Vec<Dir>,
    metadata: File,
    leaf: Vec<u16>,
    name: Vec<u16>,
    initial: Stamp,
}
impl Target<'_> {
    fn parent(&self) -> &Dir {
        self.ancestry.last().unwrap_or(&self.root.directory)
    }
    fn revalidate(&self) -> Result<(), FirstRunRefusal> {
        self.root.revalidate()?;
        for dir in &self.ancestry {
            dir.revalidate()?;
        }
        Ok(())
    }
    fn observe(&self, data: &File) -> Result<Stamp, FirstRunRefusal> {
        self.revalidate()?;
        let parent = self.parent();
        let actual = file_stamp(data, &self.name, parent.identity)?;
        let metadata = file_stamp(&self.metadata, &self.name, parent.identity)?;
        let fresh = open_metadata(&parent.file, &self.leaf, false)?;
        let named = file_stamp(&fresh, &self.name, parent.identity)?;
        if actual.identity != self.initial.identity
            || actual.index != self.initial.index
            || actual != metadata
            || actual != named
        {
            return Err(FirstRunRefusal::Unsafe);
        }
        Ok(actual)
    }
}
struct Snapshot {
    stamp: Stamp,
    bytes: PrivateBytes,
}
fn snapshot<E>(data: &File, target: &Target<'_>) -> Result<Snapshot, EditFailure<E>> {
    let first = target.observe(data)?;
    let mut bytes = PrivateBytes(vec![0; first.size + 1]);
    let mut pos = 0;
    while pos < bytes.len() {
        let count = data
            .seek_read(&mut bytes[pos..], pos as u64)
            .map_err(|_| EditFailure::Unavailable)?;
        if count == 0 {
            break;
        }
        pos += count;
    }
    if pos != first.size || target.observe(data)? != first {
        return Err(EditFailure::Conflict);
    }
    bytes.truncate(pos);
    Ok(Snapshot {
        stamp: first,
        bytes,
    })
}
fn write_replacement(file: &File, bytes: &[u8]) -> Result<(), WriteFailure> {
    let count = file
        .seek_write(bytes, 0)
        .map_err(|_| WriteFailure::Unknown)?;
    if count != bytes.len() {
        return Err(WriteFailure::Prefix(count));
    }
    file.set_len(bytes.len() as u64)
        .map_err(|_| WriteFailure::TruncateUnknown)?;
    file.sync_all().map_err(|_| WriteFailure::FullAfter)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::Cell,
        fs::{self, OpenOptions},
        os::windows::fs::OpenOptionsExt,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "cg-win-edit-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            fs::create_dir(path.join("root")).unwrap();
            fs::write(path.join("root/note.txt"), b"head old tail").unwrap();
            Self(path)
        }
        fn approved_path(&self) -> PathBuf {
            let full = self.0.join("root").canonicalize().unwrap();
            let raw = full.to_str().expect("synthetic path is Unicode");
            PathBuf::from(raw.strip_prefix(r"\\?\").unwrap_or(raw))
        }
        fn root(&self) -> HeldEditRoot {
            let path = self.approved_path();
            let expected: [u8; 24] = super::super::workspace_directory_identity(&path)
                .unwrap()
                .try_into()
                .unwrap();
            HeldEditRoot::from_trusted_path(&path, &expected).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    struct Grant {
        calls: Cell<u32>,
        limit: u32,
    }
    impl EditAuthority for Grant {
        fn revalidate(&self, _: &[u8; 24]) -> bool {
            let prior = self.calls.get();
            self.calls.set(prior + 1);
            prior < self.limit
        }
        fn still_enabled(&self) -> bool {
            self.calls.get() <= self.limit
        }
    }
    fn grant(limit: u32) -> Grant {
        Grant {
            calls: Cell::new(0),
            limit,
        }
    }
    fn replace(before: &[u8]) -> Result<Vec<u8>, ()> {
        if before != b"head old tail" {
            return Err(());
        }
        Ok(b"head NEW tail".to_vec())
    }
    #[test]
    fn approved_root_opener_refuses_wrong_identity_and_relative_path() {
        let fixture = Fixture::new();
        let path = fixture.approved_path();
        assert!(matches!(
            HeldEditRoot::from_trusted_path(&path, &[0; 24]),
            Err(FirstRunRefusal::Unsafe)
        ));
        let expected: [u8; 24] = super::super::workspace_directory_identity(&path)
            .unwrap()
            .try_into()
            .unwrap();
        assert!(HeldEditRoot::from_trusted_path(std::path::Path::new("root"), &expected).is_err());
        let root = HeldEditRoot::from_trusted_path(&path, &expected).unwrap();
        assert_eq!(root.identity(), expected);
    }

    #[test]
    fn conditional_edit_and_live_revoke_use_same_held_file() {
        let fixture = Fixture::new();
        let root = fixture.root();
        assert!(matches!(
            root.replace("note.txt", &grant(2), replace),
            Err(EditFailure::Disabled)
        ));
        assert_eq!(
            fs::read(fixture.0.join("root/note.txt")).unwrap(),
            b"head old tail"
        );
        let result = root.replace("note.txt", &grant(5), replace).unwrap();
        assert_eq!(result.bytes(), b"head NEW tail");
        assert_eq!(
            fs::read(fixture.0.join("root/note.txt")).unwrap(),
            b"head NEW tail"
        );
        assert!(matches!(
            root.replace("note.txt", &grant(5), replace),
            Err(EditFailure::Plan(()))
        ));
    }
    #[test]
    fn refuses_multilink_and_never_creates_a_target() {
        let fixture = Fixture::new();
        let root = fixture.root();
        fs::hard_link(fixture.0.join("root/note.txt"), fixture.0.join("alias.txt")).unwrap();
        assert!(matches!(
            root.replace("note.txt", &grant(5), replace),
            Err(EditFailure::Unsafe)
        ));
        assert!(root.replace("missing.txt", &grant(5), replace).is_err());
        assert!(!fixture.0.join("root/missing.txt").exists());
        assert_eq!(
            fs::read(fixture.0.join("alias.txt")).unwrap(),
            b"head old tail"
        );
    }
    #[test]
    fn existing_writer_blocks_exclusive_edit_before_mutation() {
        let fixture = Fixture::new();
        let root = fixture.root();
        let writer = OpenOptions::new()
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(fixture.0.join("root/note.txt"))
            .unwrap();
        assert!(root.replace("note.txt", &grant(5), replace).is_err());
        drop(writer);
        assert_eq!(
            fs::read(fixture.0.join("root/note.txt")).unwrap(),
            b"head old tail"
        );
    }

    #[test]
    fn only_known_write_prefix_is_rolled_back() {
        let fixture = Fixture::new();
        let root = fixture.root();
        let result = root.replace_with_writer("note.txt", &grant(6), replace, |file, after| {
            let count = file.seek_write(&after[..7], 0).unwrap();
            Err(WriteFailure::Prefix(count))
        });
        assert!(matches!(result, Err(EditFailure::OriginalVerified)));
        assert_eq!(
            fs::read(fixture.0.join("root/note.txt")).unwrap(),
            b"head old tail"
        );
        let result = root.replace_with_writer("note.txt", &grant(6), replace, |file, after| {
            let _ = file.seek_write(&after[..7], 0).unwrap();
            Err(WriteFailure::Unknown)
        });
        assert!(matches!(result, Err(EditFailure::Unconfirmed)));
        assert_ne!(
            fs::read(fixture.0.join("root/note.txt")).unwrap(),
            b"head old tail"
        );
    }
}
