//! Public File engine adapter over host-approved roots.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::authority::{RootAuthority, RootSnapshot};
use crate::error::{ErrorKind, FileError, path_denied, unsupported_text};
use crate::path::{check_segment, is_contained, live_root, map_io_error, path_eq, resolve};
use crate::text;

pub const MAX_WRITE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_READ_BYTES: usize = 16 * 1024 * 1024;
pub const DEFAULT_LIST_ENTRIES: usize = 200;
pub const MAX_LIST_ENTRIES: usize = 1000;
const MAX_LIST_SCAN: usize = 10_000;
const MAX_LIST_DEPTH: usize = 64;
const MAX_EXACT_JS_INTEGER: u64 = 9_007_199_254_740_991;

/// Folder names skipped by recursive listing and search unless overridden.
pub const DEFAULT_EXCLUDES: &[&str] = &[
    "node_modules",
    ".git",
    ".svn",
    ".hg",
    "dist",
    "build",
    "out",
    "target",
    ".next",
    ".nuxt",
    ".gradle",
    ".gradle-user",
    ".idea",
    ".vs",
    ".vscode",
    "__pycache__",
    ".venv",
    "venv",
    "coverage",
    ".cache",
    ".turbo",
    ".go-build-cache",
    ".go-module-cache",
    ".go-tools",
    ".gopath",
    ".tmp",
    ".tmp-go-cache",
    ".tmp-go-path",
    ".android",
    ".bun",
    ".claude",
    ".claude-*",
    ".codex",
    ".cursor",
    ".gemini",
    ".npm",
    ".pnpm-store",
    ".yarn",
    "release",
    "release-*",
    "appdata",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
    Other,
}

#[derive(Clone, PartialEq, Eq)]
pub struct FileMetadata {
    pub virtual_path: String,
    pub kind: EntryKind,
    pub bytes: u64,
    pub modified_ms: u64,
    pub created_ms: Option<u64>,
}

impl fmt::Debug for FileMetadata {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("FileMetadata")
            .field("kind", &self.kind)
            .field("bytes", &self.bytes)
            .field("modified_ms", &self.modified_ms)
            .field("created_ms", &self.created_ms)
            .finish()
    }
}

#[derive(Clone, Debug)]
pub struct ReadRequest {
    pub path: String,
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
    pub max_bytes: Option<usize>,
}

impl ReadRequest {
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            start_line: None,
            end_line: None,
            max_bytes: None,
        }
    }
}

pub struct ReadResult {
    pub virtual_path: String,
    pub numbered_text: String,
    pub file_bytes: usize,
    pub charged_text_bytes: usize,
    pub first_line: usize,
    pub last_line: usize,
    pub total_lines: usize,
    pub has_more: bool,
    pub metadata: FileMetadata,
}

impl fmt::Debug for ReadResult {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("ReadResult([redacted])")
    }
}

#[derive(Clone, Debug)]
pub struct ReadBytesRequest {
    pub path: String,
    pub max_bytes: usize,
}

impl ReadBytesRequest {
    pub fn new(path: impl Into<String>, max_bytes: usize) -> Self {
        Self {
            path: path.into(),
            max_bytes,
        }
    }
}

pub struct ReadBytesResult {
    pub virtual_path: String,
    pub bytes: Vec<u8>,
    pub metadata: FileMetadata,
}

impl fmt::Debug for ReadBytesResult {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("ReadBytesResult([redacted])")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPath {
    pub virtual_path: String,
    pub exists: bool,
    pub kind: Option<EntryKind>,
}

#[derive(Clone, Debug)]
pub struct WriteRequest {
    pub path: String,
    pub content: String,
}

impl WriteRequest {
    pub fn new(path: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            content: content.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteResult {
    pub virtual_path: String,
    pub bytes: usize,
}

#[derive(Clone, Debug)]
pub struct CreateRequest {
    pub path: String,
    pub content: String,
}

impl CreateRequest {
    pub fn new(path: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            content: content.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateResult {
    pub virtual_path: String,
    pub bytes: usize,
}

#[derive(Clone, Debug)]
pub struct RenameRequest {
    pub path: String,
    pub new_name: String,
}

impl RenameRequest {
    pub fn new(path: impl Into<String>, new_name: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            new_name: new_name.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameResult {
    pub from_virtual_path: String,
    pub to_virtual_path: String,
}

#[derive(Clone, Debug)]
pub struct MoveRequest {
    pub from: String,
    pub to: String,
}

impl MoveRequest {
    pub fn new(from: impl Into<String>, to: impl Into<String>) -> Self {
        Self {
            from: from.into(),
            to: to.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveResult {
    pub from_virtual_path: String,
    pub to_virtual_path: String,
}

#[derive(Clone, Debug)]
pub struct DeleteRequest {
    pub path: String,
}

impl DeleteRequest {
    pub fn new(path: impl Into<String>) -> Self {
        Self { path: path.into() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeleteResult {
    pub virtual_path: String,
    pub kind: EntryKind,
}

#[derive(Clone, Debug)]
pub struct ListRequest {
    pub path: String,
    pub recursive: bool,
    pub max_entries: Option<usize>,
    pub exclude: Vec<String>,
}

impl ListRequest {
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            recursive: false,
            max_entries: None,
            exclude: Vec::new(),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ListEntry {
    pub name: String,
    pub virtual_path: String,
    pub kind: EntryKind,
    pub bytes: Option<u64>,
}

impl fmt::Debug for ListEntry {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ListEntry")
            .field("kind", &self.kind)
            .field("bytes", &self.bytes)
            .finish_non_exhaustive()
    }
}

pub struct ListResult {
    pub virtual_path: String,
    pub entries: Vec<ListEntry>,
    pub truncated: bool,
}

impl fmt::Debug for ListResult {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ListResult")
            .field("entry_count", &self.entries.len())
            .field("truncated", &self.truncated)
            .finish_non_exhaustive()
    }
}

pub struct FileEngine<A: RootAuthority> {
    authority: A,
}

impl<A: RootAuthority> FileEngine<A> {
    pub fn new(authority: A) -> Self {
        Self { authority }
    }

    pub fn authority(&self) -> &A {
        &self.authority
    }

    pub fn read(&self, request: ReadRequest) -> Result<ReadResult, FileError> {
        let (start, end) = text::validate_range(request.start_line, request.end_line)?;
        let max = text::validate_limit(request.max_bytes)?;
        let snapshot = self.authority.snapshot();
        let resolved = resolve(&snapshot, &request.path, false)?;
        if text::is_image_extension(&resolved.relative) {
            return Err(unsupported_text());
        }
        let (bytes, meta) =
            read_bounded_file(&resolved.physical, max, "full text exceeds read budget")?;
        let projection = text::project_text(&bytes, start, end, max)?;
        let metadata = metadata_from(&resolved.virtual_path, &meta, bytes.len() as u64)?;
        self.recheck_root(&snapshot, &resolved.root_alias)?;
        Ok(ReadResult {
            virtual_path: resolved.virtual_path,
            numbered_text: projection.numbered_text,
            file_bytes: bytes.len(),
            charged_text_bytes: projection.charged_text_bytes,
            first_line: projection.first_line,
            last_line: projection.last_line,
            total_lines: projection.total_lines,
            has_more: projection.has_more,
            metadata,
        })
    }

    pub fn read_bytes(&self, request: ReadBytesRequest) -> Result<ReadBytesResult, FileError> {
        if !(1..=MAX_READ_BYTES).contains(&request.max_bytes) {
            return Err(FileError::new(
                ErrorKind::InvalidLimit,
                "invalid read budget",
            ));
        }
        let snapshot = self.authority.snapshot();
        let resolved = resolve(&snapshot, &request.path, false)?;
        let meta = fs::metadata(&resolved.physical)
            .map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
        if !meta.is_file() || !is_single_link(&meta) {
            return Err(FileError::new(
                ErrorKind::NotRegular,
                "only single-link regular files are supported",
            ));
        }
        if meta.len() > request.max_bytes as u64 {
            return Err(FileError::new(
                ErrorKind::TooLarge,
                "file exceeds read budget",
            ));
        }
        let (bytes, meta) = read_bounded_file(
            &resolved.physical,
            request.max_bytes,
            "file exceeds read budget",
        )?;
        let metadata = metadata_from(&resolved.virtual_path, &meta, bytes.len() as u64)?;
        self.recheck_root(&snapshot, &resolved.root_alias)?;
        Ok(ReadBytesResult {
            virtual_path: resolved.virtual_path,
            bytes,
            metadata,
        })
    }

    pub fn resolve_path(&self, path: &str, allow_missing: bool) -> Result<ResolvedPath, FileError> {
        let snapshot = self.authority.snapshot();
        let resolved = resolve(&snapshot, path, allow_missing)?;
        let kind = if resolved.exists {
            let meta = fs::symlink_metadata(&resolved.physical)
                .map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
            Some(if meta.is_file() {
                EntryKind::File
            } else if meta.is_dir() {
                EntryKind::Directory
            } else {
                EntryKind::Other
            })
        } else {
            None
        };
        self.recheck_root(&snapshot, &resolved.root_alias)?;
        Ok(ResolvedPath {
            virtual_path: resolved.virtual_path,
            exists: resolved.exists,
            kind,
        })
    }

    pub fn metadata(&self, path: &str) -> Result<FileMetadata, FileError> {
        let snapshot = self.authority.snapshot();
        let resolved = resolve(&snapshot, path, false)?;
        let meta = fs::metadata(&resolved.physical)
            .map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
        let result = metadata_from(&resolved.virtual_path, &meta, meta.len())?;
        self.recheck_root(&snapshot, &resolved.root_alias)?;
        Ok(result)
    }

    pub fn list(&self, request: ListRequest) -> Result<ListResult, FileError> {
        let max_entries = request.max_entries.unwrap_or(DEFAULT_LIST_ENTRIES);
        if max_entries > MAX_LIST_ENTRIES {
            return Err(FileError::new(
                ErrorKind::InvalidArgument,
                "max_entries exceeds limit",
            ));
        }
        let snapshot = self.authority.snapshot();
        let resolved = resolve(&snapshot, &request.path, false)?;
        let meta = fs::metadata(&resolved.physical)
            .map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
        if !meta.is_dir() {
            return Err(FileError::new(ErrorKind::NotDirectory, "not a directory"));
        }
        let (items, skipped) = read_dir_sorted(&resolved.physical)?;
        let mut state = ListState {
            entries: Vec::new(),
            truncated: skipped,
            scanned: 0,
            max_entries,
            recursive: request.recursive,
            exclude: &request.exclude,
        };
        state.walk(&resolved.physical, &resolved.virtual_path, items, 0)?;
        self.recheck_root(&snapshot, &resolved.root_alias)?;
        Ok(ListResult {
            virtual_path: resolved.virtual_path,
            entries: state.entries,
            truncated: state.truncated,
        })
    }

    pub fn write(&self, request: WriteRequest) -> Result<WriteResult, FileError> {
        let content = validate_text_content(&request.content)?;
        let snapshot = self.authority.snapshot();
        let resolved = resolve(&snapshot, &request.path, false)?;
        let meta = fs::metadata(&resolved.physical)
            .map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
        if !meta.is_file() || !is_single_link(&meta) {
            return Err(FileError::new(
                ErrorKind::NotRegular,
                "only single-link regular files are supported",
            ));
        }
        if meta.len() > MAX_WRITE_BYTES as u64 {
            return Err(FileError::new(
                ErrorKind::TooLarge,
                "file exceeds write budget",
            ));
        }
        let original = fs::read(&resolved.physical)
            .map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
        if original.len() > MAX_WRITE_BYTES {
            return Err(FileError::new(
                ErrorKind::TooLarge,
                "file exceeds write budget",
            ));
        }
        let bom = if original.starts_with(&[0xef, 0xbb, 0xbf]) {
            true
        } else if original.starts_with(&[0xff, 0xfe]) || original.starts_with(&[0xfe, 0xff]) {
            return Err(unsupported_text());
        } else {
            false
        };
        let mut next = Vec::with_capacity(content.len() + usize::from(bom) * 3);
        if bom {
            next.extend_from_slice(&[0xef, 0xbb, 0xbf]);
        }
        next.extend_from_slice(content.as_bytes());
        if next.len() > MAX_WRITE_BYTES {
            return Err(FileError::new(
                ErrorKind::TooLarge,
                "content is too large to write",
            ));
        }
        let stamp = file_stamp(&meta);

        let current = self.fresh_snapshot_for(&snapshot, &resolved.root_alias)?;
        let target = resolve(&current, &request.path, false)?;
        if !path_eq(&target.physical, &resolved.physical)
            || target.root_alias != resolved.root_alias
        {
            return Err(path_denied("path changed before write"));
        }
        let current_meta = fs::metadata(&target.physical)
            .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
        if !current_meta.is_file()
            || !is_single_link(&current_meta)
            || file_stamp(&current_meta) != stamp
        {
            return Err(FileError::new(
                ErrorKind::WriteFailed,
                "file changed before write",
            ));
        }

        let write_result = (|| -> Result<(), FileError> {
            let mut file = OpenOptions::new()
                .write(true)
                .open(&target.physical)
                .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
            file.write_all(&next)
                .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
            file.set_len(next.len() as u64)
                .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
            file.sync_all()
                .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
            Ok(())
        })();
        if write_result.is_err() {
            let restored = (|| -> Result<(), FileError> {
                let mut file = OpenOptions::new()
                    .write(true)
                    .open(&target.physical)
                    .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
                file.write_all(&original)
                    .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
                file.set_len(original.len() as u64)
                    .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
                file.sync_all()
                    .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
                Ok(())
            })();
            return Err(if restored.is_ok() {
                FileError::new(
                    ErrorKind::WriteFailed,
                    "write failed; original content restored",
                )
            } else {
                FileError::new(
                    ErrorKind::WriteFailed,
                    "write failed; inspect the file before retrying",
                )
            });
        }
        let verified = fs::read(&target.physical)
            .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
        if verified != next {
            return Err(FileError::new(
                ErrorKind::WriteFailed,
                "write could not be confirmed",
            ));
        }
        Ok(WriteResult {
            virtual_path: resolved.virtual_path,
            bytes: next.len(),
        })
    }

    pub fn create(&self, request: CreateRequest) -> Result<CreateResult, FileError> {
        let content = validate_text_content(&request.content)?;
        let snapshot = self.authority.snapshot();
        let resolved = resolve(&snapshot, &request.path, true)?;
        if resolved.relative.is_empty() {
            return Err(path_denied("cannot create an approved root"));
        }
        if resolved.exists {
            return Err(FileError::new(
                ErrorKind::AlreadyExists,
                "path already exists",
            ));
        }
        let current = self.fresh_snapshot_for(&snapshot, &resolved.root_alias)?;
        let target = resolve(&current, &request.path, true)?;
        if !path_eq(&target.physical, &resolved.physical)
            || target.root_alias != resolved.root_alias
        {
            return Err(path_denied("path changed before create"));
        }
        if target.exists {
            return Err(FileError::new(
                ErrorKind::AlreadyExists,
                "path already exists",
            ));
        }
        ensure_parent_dirs(&target.existing_ancestor, &target.missing)?;
        let file_path = target.physical.clone();
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file_path)
            .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
        let result = (|| -> Result<(), FileError> {
            file.write_all(content.as_bytes())
                .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
            file.sync_all()
                .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
            Ok(())
        })();
        if let Err(error) = result {
            drop(file);
            let _ = fs::remove_file(&file_path);
            return Err(error);
        }
        Ok(CreateResult {
            virtual_path: target.virtual_path,
            bytes: content.len(),
        })
    }

    pub fn rename(&self, request: RenameRequest) -> Result<RenameResult, FileError> {
        check_segment(&request.new_name, cfg!(windows))?;
        let snapshot = self.authority.snapshot();
        let source = resolve(&snapshot, &request.path, false)?;
        if source.relative.is_empty() {
            return Err(path_denied("cannot rename an approved root"));
        }
        let parent_virtual = match source.relative.rsplit_once('/') {
            Some((parent, _)) => format!("/{}/{parent}", source.root_alias),
            None => format!("/{}", source.root_alias),
        };
        let dest_virtual = format!("{parent_virtual}/{}", request.new_name);
        let dest = resolve(&snapshot, &dest_virtual, true)?;
        if dest.exists {
            return Err(FileError::new(
                ErrorKind::AlreadyExists,
                "path already exists",
            ));
        }
        if !path_eq(&dest.root_physical, &source.root_physical)
            || dest.root_alias != source.root_alias
        {
            return Err(path_denied("destination is outside the approved root"));
        }
        let current = self.fresh_snapshot_for(&snapshot, &source.root_alias)?;
        let source_now = resolve(&current, &request.path, false)?;
        let dest_now = resolve(&current, &dest_virtual, true)?;
        if !path_eq(&source_now.physical, &source.physical)
            || !path_eq(&dest_now.physical, &dest.physical)
            || dest_now.exists
        {
            return Err(path_denied("path changed before rename"));
        }
        if fs::symlink_metadata(&dest_now.physical).is_ok() {
            return Err(FileError::new(
                ErrorKind::AlreadyExists,
                "path already exists",
            ));
        }
        fs::rename(&source_now.physical, &dest_now.physical)
            .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
        Ok(RenameResult {
            from_virtual_path: source.virtual_path,
            to_virtual_path: dest.virtual_path,
        })
    }

    pub fn move_path(&self, request: MoveRequest) -> Result<MoveResult, FileError> {
        let snapshot = self.authority.snapshot();
        let source = resolve(&snapshot, &request.from, false)?;
        if source.relative.is_empty() {
            return Err(path_denied("cannot move an approved root"));
        }
        let dest = resolve(&snapshot, &request.to, true)?;
        if dest.exists {
            return Err(FileError::new(
                ErrorKind::AlreadyExists,
                "path already exists",
            ));
        }
        if dest.relative.is_empty() {
            return Err(path_denied("cannot move onto an approved root"));
        }
        let source_meta = fs::symlink_metadata(&source.physical)
            .map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
        if source_meta.is_dir() && is_contained(&source.physical, &dest.physical) {
            return Err(path_denied("cannot move a directory into itself"));
        }
        let current = self.fresh_snapshot_for(&snapshot, &source.root_alias)?;
        if dest.root_alias != source.root_alias {
            let _ = self.fresh_snapshot_for(&snapshot, &dest.root_alias)?;
        }
        let source_now = resolve(&current, &request.from, false)?;
        let dest_now = resolve(&current, &request.to, true)?;
        if !path_eq(&source_now.physical, &source.physical)
            || !path_eq(&dest_now.physical, &dest.physical)
            || dest_now.exists
        {
            return Err(path_denied("path changed before move"));
        }
        if fs::symlink_metadata(&dest_now.physical).is_ok() {
            return Err(FileError::new(
                ErrorKind::AlreadyExists,
                "path already exists",
            ));
        }
        ensure_parent_dirs(&dest_now.existing_ancestor, &dest_now.missing)?;
        fs::rename(&source_now.physical, &dest_now.physical)
            .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
        Ok(MoveResult {
            from_virtual_path: source.virtual_path,
            to_virtual_path: dest.virtual_path,
        })
    }

    pub fn delete(&self, request: DeleteRequest) -> Result<DeleteResult, FileError> {
        let snapshot = self.authority.snapshot();
        let resolved = resolve(&snapshot, &request.path, false)?;
        if resolved.relative.is_empty() {
            return Err(path_denied("cannot delete an approved root"));
        }
        let meta = fs::symlink_metadata(&resolved.physical)
            .map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
        let kind = if meta.is_dir() {
            EntryKind::Directory
        } else if meta.is_file() {
            EntryKind::File
        } else {
            EntryKind::Other
        };
        if kind == EntryKind::File && !is_single_link(&meta) {
            return Err(FileError::new(
                ErrorKind::NotRegular,
                "only single-link regular files are supported",
            ));
        }
        if kind == EntryKind::Directory {
            let mut reader = fs::read_dir(&resolved.physical)
                .map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
            if reader.next().is_some() {
                return Err(FileError::new(
                    ErrorKind::DirectoryNotEmpty,
                    "directory is not empty",
                ));
            }
        }
        let stamp = file_stamp(&meta);
        let current = self.fresh_snapshot_for(&snapshot, &resolved.root_alias)?;
        let target = resolve(&current, &request.path, false)?;
        if !path_eq(&target.physical, &resolved.physical) {
            return Err(path_denied("path changed before delete"));
        }
        let current_meta = fs::symlink_metadata(&target.physical)
            .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
        if file_stamp(&current_meta) != stamp {
            return Err(FileError::new(
                ErrorKind::WriteFailed,
                "path changed before delete",
            ));
        }
        if kind == EntryKind::Directory {
            fs::remove_dir(&target.physical)
                .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
        } else {
            fs::remove_file(&target.physical)
                .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
        }
        Ok(DeleteResult {
            virtual_path: resolved.virtual_path,
            kind,
        })
    }

    pub(crate) fn fresh_snapshot_for(
        &self,
        expected: &RootSnapshot,
        root_alias: &str,
    ) -> Result<RootSnapshot, FileError> {
        let current = self.authority.snapshot();
        let Some(expected_root) = expected.find(root_alias) else {
            return Err(FileError::new(
                ErrorKind::UnknownRoot,
                format!("unknown root \"/{root_alias}\""),
            ));
        };
        let Some(current_root) = current.find(root_alias) else {
            return Err(FileError::new(
                ErrorKind::UnknownRoot,
                format!("root \"/{root_alias}\" is no longer approved"),
            ));
        };
        if !path_eq(&expected_root.physical, &current_root.physical) {
            return Err(FileError::new(
                ErrorKind::RootUnavailable,
                format!("root \"/{root_alias}\" changed on disk"),
            ));
        }
        live_root(current_root)?;
        Ok(current)
    }

    pub(crate) fn recheck_root(
        &self,
        expected: &RootSnapshot,
        root_alias: &str,
    ) -> Result<(), FileError> {
        self.fresh_snapshot_for(expected, root_alias).map(|_| ())
    }

    pub(crate) fn recheck_roots(
        &self,
        expected: &RootSnapshot,
        aliases: &[String],
    ) -> Result<(), FileError> {
        let current = self.authority.snapshot();
        for alias in aliases {
            let Some(expected_root) = expected.find(alias) else {
                return Err(FileError::new(
                    ErrorKind::UnknownRoot,
                    format!("unknown root \"/{alias}\""),
                ));
            };
            let Some(current_root) = current.find(alias) else {
                return Err(FileError::new(
                    ErrorKind::UnknownRoot,
                    format!("root \"/{alias}\" is no longer approved"),
                ));
            };
            if !path_eq(&expected_root.physical, &current_root.physical) {
                return Err(FileError::new(
                    ErrorKind::RootUnavailable,
                    format!("root \"/{alias}\" changed on disk"),
                ));
            }
            live_root(current_root)?;
        }
        Ok(())
    }
}

struct DirItem {
    name: String,
    kind: EntryKind,
    bytes: Option<u64>,
}

struct ListState<'a> {
    entries: Vec<ListEntry>,
    truncated: bool,
    scanned: usize,
    max_entries: usize,
    recursive: bool,
    exclude: &'a [String],
}

impl ListState<'_> {
    fn walk(
        &mut self,
        dir: &Path,
        virtual_dir: &str,
        items: Vec<DirItem>,
        depth: usize,
    ) -> Result<(), FileError> {
        for item in items {
            if self.entries.len() >= self.max_entries || self.scanned >= MAX_LIST_SCAN {
                self.truncated = true;
                return Ok(());
            }
            self.scanned += 1;
            let child_virtual = format!("{virtual_dir}/{}", item.name);
            let is_dir = item.kind == EntryKind::Directory;
            let child_path = dir.join(&item.name);
            self.entries.push(ListEntry {
                name: item.name.clone(),
                virtual_path: child_virtual.clone(),
                kind: item.kind,
                bytes: item.bytes,
            });
            if is_dir && self.recursive {
                if is_excluded_folder_name(&item.name, self.exclude) {
                    continue;
                }
                if depth >= MAX_LIST_DEPTH {
                    self.truncated = true;
                    continue;
                }
                if let Ok((children, skipped)) = read_dir_sorted(&child_path) {
                    if skipped {
                        self.truncated = true;
                    }
                    self.walk(&child_path, &child_virtual, children, depth + 1)?;
                }
            }
        }
        Ok(())
    }
}

fn read_dir_sorted(dir: &Path) -> Result<(Vec<DirItem>, bool), FileError> {
    let mut items = Vec::new();
    let mut skipped = false;
    let reader = fs::read_dir(dir).map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
    for entry in reader {
        if items.len() >= MAX_LIST_SCAN {
            skipped = true;
            break;
        }
        let entry = entry.map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
        let Ok(name) = entry.file_name().into_string() else {
            skipped = true;
            continue;
        };
        let file_type = entry
            .file_type()
            .map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
        let kind = if file_type.is_dir() {
            EntryKind::Directory
        } else if file_type.is_file() {
            EntryKind::File
        } else {
            EntryKind::Other
        };
        let bytes = if kind == EntryKind::File {
            entry.metadata().ok().map(|meta| meta.len())
        } else {
            None
        };
        items.push(DirItem { name, kind, bytes });
    }
    items.sort_by(|left, right| {
        let left_dir = usize::from(left.kind != EntryKind::Directory);
        let right_dir = usize::from(right.kind != EntryKind::Directory);
        left_dir
            .cmp(&right_dir)
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok((items, skipped))
}

pub(crate) fn is_excluded_folder_name(name: &str, patterns: &[String]) -> bool {
    is_excluded_lower(&name.to_lowercase(), &lowercase_patterns(patterns))
}

pub(crate) fn lowercase_patterns(patterns: &[String]) -> Vec<String> {
    patterns
        .iter()
        .map(|pattern| pattern.to_lowercase())
        .collect()
}

pub(crate) fn is_excluded_lower(name_lower: &str, patterns_lower: &[String]) -> bool {
    patterns_lower
        .iter()
        .any(|pattern| match pattern.strip_suffix('*') {
            Some(prefix) => name_lower.starts_with(prefix),
            None => name_lower == pattern,
        })
}

fn ensure_parent_dirs(existing_ancestor: &Path, missing: &[String]) -> Result<(), FileError> {
    let ancestor_meta = fs::symlink_metadata(existing_ancestor)
        .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
    if !ancestor_meta.is_dir() {
        return Err(FileError::new(ErrorKind::NotDirectory, "not a directory"));
    }
    let mut parent = existing_ancestor.to_path_buf();
    for segment in &missing[..missing.len().saturating_sub(1)] {
        parent.push(segment);
        match fs::create_dir(&parent) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let meta = fs::symlink_metadata(&parent)
                    .map_err(|error| map_io_error(error, ErrorKind::WriteFailed))?;
                if !meta.is_dir() {
                    return Err(FileError::new(ErrorKind::NotDirectory, "not a directory"));
                }
            }
            Err(error) => return Err(map_io_error(error, ErrorKind::WriteFailed)),
        }
    }
    Ok(())
}

fn validate_text_content(content: &str) -> Result<&str, FileError> {
    if content.len() > MAX_WRITE_BYTES {
        return Err(FileError::new(
            ErrorKind::TooLarge,
            "content is too large to write",
        ));
    }
    if content.contains('\u{feff}')
        || content
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return Err(unsupported_text());
    }
    Ok(content)
}

fn read_bounded_file(
    path: &Path,
    limit: usize,
    too_large: &'static str,
) -> Result<(Vec<u8>, fs::Metadata), FileError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) => {
            if matches!(
                error.kind(),
                io::ErrorKind::PermissionDenied | io::ErrorKind::IsADirectory
            ) {
                if let Ok(meta) = fs::metadata(path) {
                    if meta.is_dir() {
                        return Err(FileError::new(
                            ErrorKind::NotRegular,
                            "only single-link regular files are supported",
                        ));
                    }
                }
            }
            return Err(map_io_error(error, ErrorKind::ReadFailed));
        }
    };
    let meta = file
        .metadata()
        .map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
    if !meta.is_file() || !is_single_link(&meta) {
        return Err(FileError::new(
            ErrorKind::NotRegular,
            "only single-link regular files are supported",
        ));
    }
    if meta.len() > limit as u64 {
        return Err(FileError::new(ErrorKind::TooLarge, too_large));
    }
    let mut bytes = Vec::new();
    let initial = usize::try_from(meta.len()).unwrap_or(limit).min(limit);
    bytes
        .try_reserve_exact(initial)
        .map_err(|_| FileError::new(ErrorKind::Unavailable, "file operation is unavailable"))?;
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
    if bytes.len() > limit {
        return Err(FileError::new(ErrorKind::TooLarge, too_large));
    }
    Ok((bytes, meta))
}

fn metadata_from(
    virtual_path: &str,
    meta: &fs::Metadata,
    bytes: u64,
) -> Result<FileMetadata, FileError> {
    let kind = if meta.is_file() {
        EntryKind::File
    } else if meta.is_dir() {
        EntryKind::Directory
    } else {
        EntryKind::Other
    };
    let modified = meta
        .modified()
        .map_err(|_| FileError::new(ErrorKind::Unavailable, "file operation is unavailable"))?;
    let modified_ms = unix_ms(modified)
        .ok_or_else(|| FileError::new(ErrorKind::Unavailable, "file operation is unavailable"))?;
    let created_ms = meta.created().ok().and_then(unix_ms);
    Ok(FileMetadata {
        virtual_path: virtual_path.to_owned(),
        kind,
        bytes,
        modified_ms,
        created_ms,
    })
}

fn unix_ms(time: SystemTime) -> Option<u64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => {
            let millis = u64::try_from(duration.as_millis()).ok()?;
            (millis <= MAX_EXACT_JS_INTEGER).then_some(millis)
        }
        Err(_) => Some(0),
    }
}

#[cfg(unix)]
fn is_single_link(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.nlink() == 1
}

#[cfg(not(unix))]
fn is_single_link(_meta: &fs::Metadata) -> bool {
    true
}

#[derive(Clone, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

fn file_stamp(meta: &fs::Metadata) -> FileStamp {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        FileStamp {
            len: meta.len(),
            modified: meta.modified().ok(),
            created: meta.created().ok(),
            dev: meta.dev(),
            ino: meta.ino(),
        }
    }
    #[cfg(not(unix))]
    {
        FileStamp {
            len: meta.len(),
            modified: meta.modified().ok(),
            created: meta.created().ok(),
        }
    }
}
