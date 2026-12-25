//! V4A patch runtime over the approved-root File engine.
//!
//! Ports the model-facing flow from v4.1.7 `src/main/codex/apply-patch/index.ts`
//! and the tool-layer gates in `src/main/mcp/tools-core.ts`: parse, capability
//! checks, sandbox path resolution, dry-run verification, sequential execution
//! and the exec-style result text. Every path is resolved through
//! [`comgu_files::FileEngine`]; errors name only virtual paths or static reasons.

use std::collections::HashMap;
use std::time::Instant;

use comgu_files::{
    CreateRequest, DeleteRequest, EntryKind, ErrorKind, FileEngine, FileError, MoveRequest,
    ReadBytesRequest, RootAuthority, WriteRequest,
};

use crate::error::{PatchError, PatchErrorKind};
use crate::hunk::Hunk;
use crate::parser::parse_patch;
use crate::seek::UpdateMode;
use crate::update::derive_new_contents;

/// Matching holds old and reconstructed text together, so it has its own budget.
pub const MAX_PATCH_SOURCE_BYTES: usize = 16 * 1024 * 1024;
/// Bound on the patch text itself (the MCP server body limit is 8 MiB).
pub const MAX_PATCH_BYTES: usize = 8 * 1024 * 1024;
/// Approximate output budget matching v4 `DEFAULT_MAX_OUTPUT_TOKENS`.
const DEFAULT_MAX_OUTPUT_TOKENS: usize = 10_000;
const APPROX_BYTES_PER_TOKEN: usize = 4;

/// Operation-time file permissions supplied by the Core host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub create: bool,
    pub edit: bool,
    pub move_file: bool,
    pub delete_file: bool,
}

impl Capabilities {
    #[must_use]
    pub fn any(self) -> bool {
        self.create || self.edit || self.move_file || self.delete_file
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Add,
    Delete,
    Update { move_path: Option<String> },
}

/// One committed file change, with virtual paths only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppliedChange {
    pub path: String,
    pub kind: ChangeKind,
}

/// Model-facing result of one `apply_patch` call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchResult {
    pub text: String,
    pub is_error: bool,
    pub changes: Vec<AppliedChange>,
}

/// Apply one V4A patch through the approved-root File engine.
#[must_use]
pub fn apply_patch<A: RootAuthority>(
    engine: &FileEngine<A>,
    patch: &str,
    caps: Capabilities,
) -> PatchResult {
    apply_patch_authorized(engine, patch, caps, &|| true)
}

/// Host-bound variant: parse/preflight may wait, so revalidate inside the
/// complete transaction claim before reading a target or applying a hunk.
#[must_use]
pub fn apply_patch_authorized<A: RootAuthority>(
    engine: &FileEngine<A>,
    patch: &str,
    caps: Capabilities,
    authority: &dyn Fn() -> bool,
) -> PatchResult {
    let started = Instant::now();
    if !caps.any() {
        return fail_text(
            "TOOL_DISABLED: apply_patch is disabled by the current ComGu permissions. Ask the user to enable changing files in the app."
                .to_owned(),
        );
    }
    if patch.len() > MAX_PATCH_BYTES {
        return fail_text(format!(
            "apply_patch verification failed: patch is too large (limit is {MAX_PATCH_BYTES} bytes)"
        ));
    }
    let parsed = match parse_patch(patch) {
        Ok(parsed) => parsed,
        Err(error) => {
            return fail_text(format!(
                "apply_patch verification failed: {}",
                error.message()
            ));
        }
    };
    if parsed.environment_id.is_some() {
        return fail_text(
            "apply_patch environment selection is unavailable for this turn".to_owned(),
        );
    }

    if !authority() {
        return fail_text(comgu_files::OWNER_AUTHORITY_REVOKED.to_owned());
    }
    // Hold the complete transaction (including verification and recovery)
    // against Gemini workspace edits and trusted settings changes.
    let Some(_mutation) = comgu_files::claim_mutation() else {
        return fail_text(
            "apply_patch verification failed: file mutation claim is unavailable".to_owned(),
        );
    };

    if !authority() {
        return fail_text(comgu_files::OWNER_AUTHORITY_REVOKED.to_owned());
    }
    let aliases = engine.authority().snapshot().aliases();
    if aliases.is_empty() {
        return fail_text(
            "No folder is approved, so there is nowhere to apply the patch.".to_owned(),
        );
    }
    let needs_base = parsed.hunks.iter().any(|hunk| {
        is_relative_path(hunk.source_path())
            || matches!(
                hunk,
                Hunk::UpdateFile {
                    move_path: Some(move_path),
                    ..
                } if is_relative_path(move_path)
            )
    });
    let base = if needs_base {
        if aliases.len() > 1 {
            return fail_text(
                "WORKSPACE_SCOPE_REQUIRED: multiple folders are enabled. Supply an absolute workdir or absolute patch paths."
                    .to_owned(),
            );
        }
        Some(format!("/{}", aliases[0]))
    } else {
        None
    };

    if let Some(denial) = patch_capability_denial(&parsed.hunks, caps) {
        return fail_text(denial);
    }

    let resolution = match resolve_patch_paths(engine, base.as_deref(), &parsed.hunks) {
        Ok(resolution) => resolution,
        Err(error) => return fail_text(error.message().to_owned()),
    };

    match patch_effect_capability_denial(engine, &parsed.hunks, caps, &resolution) {
        Ok(Some(denial)) => return fail_text(denial),
        Ok(None) => {}
        Err(error) => return fail_text(error.message().to_owned()),
    }

    let mode = if caps.edit {
        UpdateMode::NormalizeToLf
    } else {
        UpdateMode::PreserveLineEndings
    };
    if let Err(error) = verify_patch(engine, &parsed.hunks, mode, &resolution) {
        return fail_text(format!(
            "apply_patch verification failed: {}",
            error.message()
        ));
    }

    match execute_hunks(engine, &parsed.hunks, mode, &resolution) {
        Ok((affected, changes)) => {
            let stdout = print_summary(&affected);
            let duration_ms = started.elapsed().as_secs_f64() * 1000.0;
            PatchResult {
                text: format_exec_output(0, duration_ms, &stdout, ""),
                is_error: false,
                changes,
            }
        }
        Err(error) => {
            let stderr = format!("{}\n", error.message());
            let duration_ms = started.elapsed().as_secs_f64() * 1000.0;
            PatchResult {
                text: format_exec_output(1, duration_ms, "", &stderr),
                is_error: true,
                changes: Vec::new(),
            }
        }
    }
}

fn fail_text(text: String) -> PatchResult {
    PatchResult {
        text,
        is_error: true,
        changes: Vec::new(),
    }
}

fn patch_capability_denial(hunks: &[Hunk], caps: Capabilities) -> Option<String> {
    for hunk in hunks {
        match hunk {
            Hunk::AddFile { .. } => {
                if !caps.create {
                    return Some(
                        "TOOL_DISABLED: this patch adds a file but Create files and folders is disabled."
                            .to_owned(),
                    );
                }
            }
            Hunk::DeleteFile { .. } => {
                if !caps.delete_file {
                    return Some(
                        "TOOL_DISABLED: this patch deletes a file but Delete files is disabled."
                            .to_owned(),
                    );
                }
            }
            Hunk::UpdateFile {
                move_path, chunks, ..
            } => {
                let content_change = move_path.is_none()
                    || chunks.iter().any(|chunk| {
                        chunk.old_lines.len() != chunk.new_lines.len()
                            || chunk
                                .old_lines
                                .iter()
                                .zip(&chunk.new_lines)
                                .any(|(old, new)| old != new)
                    });
                if content_change && !caps.edit {
                    return Some(
                        "TOOL_DISABLED: this patch updates a file but Edit files is disabled."
                            .to_owned(),
                    );
                }
                if move_path.is_some() && !caps.move_file {
                    return Some(
                        "TOOL_DISABLED: this patch moves a file but Move / rename is disabled."
                            .to_owned(),
                    );
                }
            }
        }
    }
    None
}

fn patch_effect_capability_denial<A: RootAuthority>(
    engine: &FileEngine<A>,
    hunks: &[Hunk],
    caps: Capabilities,
    resolution: &ResolvedPatch,
) -> Result<Option<String>, PatchError> {
    for hunk in hunks {
        match hunk {
            Hunk::AddFile { .. } => {
                if !caps.edit {
                    let path = resolution.resolve(hunk.source_path())?;
                    if target_exists(engine, path)? {
                        return Ok(Some(
                            "TOOL_DISABLED: this patch replaces an existing file but Edit files is disabled."
                                .to_owned(),
                        ));
                    }
                }
            }
            Hunk::UpdateFile {
                move_path: Some(move_path),
                ..
            } if !caps.edit => {
                let source = resolution.resolve(hunk.source_path())?;
                let destination = resolution.resolve(move_path)?;
                if path_key(source) != path_key(destination) && target_exists(engine, destination)?
                {
                    return Ok(Some(
                        "TOOL_DISABLED: this patch replaces an existing move destination but Edit files is disabled."
                            .to_owned(),
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(None)
}

fn target_exists<A: RootAuthority>(
    engine: &FileEngine<A>,
    virtual_path: &str,
) -> Result<bool, PatchError> {
    match engine.resolve_path(virtual_path, true) {
        Ok(resolved) => Ok(resolved.exists),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(PatchError::new(
            PatchErrorKind::Path,
            friendly_error(&error),
        )),
    }
}

struct ResolvedPatch {
    by_spelling: HashMap<String, String>,
}

impl ResolvedPatch {
    fn resolve(&self, spelled: &str) -> Result<&str, PatchError> {
        self.by_spelling
            .get(spelled)
            .map(String::as_str)
            .ok_or_else(|| {
                PatchError::invalid_input(format!(
                    "Patch path was not validated before use: {spelled}"
                ))
            })
    }
}

fn resolve_patch_paths<A: RootAuthority>(
    engine: &FileEngine<A>,
    base: Option<&str>,
    hunks: &[Hunk],
) -> Result<ResolvedPatch, PatchError> {
    let mut by_spelling: HashMap<String, String> = HashMap::new();
    let mut pending_presence: HashMap<String, bool> = HashMap::new();

    for hunk in hunks {
        match hunk {
            Hunk::AddFile { path, .. } => {
                let target = resolve_one(
                    engine,
                    base,
                    path,
                    false,
                    &pending_presence,
                    &mut by_spelling,
                )?;
                pending_presence.insert(path_key(&target), true);
            }
            Hunk::DeleteFile { path } => {
                let target = resolve_one(
                    engine,
                    base,
                    path,
                    true,
                    &pending_presence,
                    &mut by_spelling,
                )?;
                pending_presence.insert(path_key(&target), false);
            }
            Hunk::UpdateFile {
                path, move_path, ..
            } => {
                let source = resolve_one(
                    engine,
                    base,
                    path,
                    true,
                    &pending_presence,
                    &mut by_spelling,
                )?;
                if let Some(move_path) = move_path {
                    let destination = resolve_one(
                        engine,
                        base,
                        move_path,
                        false,
                        &pending_presence,
                        &mut by_spelling,
                    )?;
                    pending_presence.insert(path_key(&source), false);
                    pending_presence.insert(path_key(&destination), true);
                } else {
                    pending_presence.insert(path_key(&source), true);
                }
            }
        }
    }
    Ok(ResolvedPatch { by_spelling })
}

fn resolve_one<A: RootAuthority>(
    engine: &FileEngine<A>,
    base: Option<&str>,
    spelled: &str,
    require_existing: bool,
    pending_presence: &HashMap<String, bool>,
    by_spelling: &mut HashMap<String, String>,
) -> Result<String, PatchError> {
    let joined = join_with_base(spelled, base);
    let probe = engine
        .resolve_path(&joined, true)
        .map_err(|error| PatchError::new(PatchErrorKind::Path, friendly_error(&error)))?;
    let key = path_key(&probe.virtual_path);
    let virtual_path = if require_existing && !pending_presence.contains_key(&key) {
        engine
            .resolve_path(&joined, false)
            .map_err(|error| {
                if error.kind() == ErrorKind::NotFound {
                    PatchError::invalid_input(format!("Not found: {}", probe.virtual_path))
                } else {
                    PatchError::new(PatchErrorKind::Path, friendly_error(&error))
                }
            })?
            .virtual_path
    } else {
        probe.virtual_path
    };
    by_spelling.insert(spelled.to_owned(), virtual_path.clone());
    Ok(virtual_path)
}

fn join_with_base(spelled: &str, base: Option<&str>) -> String {
    if !is_relative_path(spelled) {
        return spelled.to_owned();
    }
    match base {
        Some(base) => format!("{base}/{}", spelled.trim_start_matches(['/', '\\'])),
        None => spelled.to_owned(),
    }
}

fn is_relative_path(spelled: &str) -> bool {
    let trimmed = spelled.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return false;
    }
    #[cfg(windows)]
    {
        let bytes = trimmed.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/')
        {
            return false;
        }
        if trimmed.starts_with(r"\\") {
            return false;
        }
    }
    true
}

fn path_key(path: &str) -> String {
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_owned()
    }
}

fn friendly_error(error: &FileError) -> String {
    match error.kind() {
        ErrorKind::NotFound => "Not found".to_owned(),
        ErrorKind::AccessDenied => "Access denied by the operating system".to_owned(),
        ErrorKind::AlreadyExists => "Already exists".to_owned(),
        ErrorKind::DirectoryNotEmpty => "Directory is not empty".to_owned(),
        _ => error.message().to_owned(),
    }
}

#[derive(Clone, Debug)]
enum Pending {
    Present(String),
    Absent,
}

fn verify_patch_file_target<A: RootAuthority>(
    engine: &FileEngine<A>,
    virtual_path: &str,
    allow_missing: bool,
) -> Result<(), PatchError> {
    let resolved = engine
        .resolve_path(virtual_path, true)
        .map_err(|error| PatchError::new(PatchErrorKind::Path, friendly_error(&error)))?;
    if !resolved.exists {
        return if allow_missing {
            Ok(())
        } else {
            Err(PatchError::invalid_input("Not found"))
        };
    }
    if resolved.kind != Some(EntryKind::File) {
        return Err(PatchError::invalid_input(
            "patch target is not a regular file",
        ));
    }
    let meta = engine
        .metadata(virtual_path)
        .map_err(|error| PatchError::new(PatchErrorKind::Path, friendly_error(&error)))?;
    if meta.bytes > MAX_PATCH_SOURCE_BYTES as u64 {
        return Err(PatchError::invalid_input(format!(
            "file is too large to patch safely: limit is {MAX_PATCH_SOURCE_BYTES} bytes"
        )));
    }
    Ok(())
}

fn read_file_text<A: RootAuthority>(
    engine: &FileEngine<A>,
    virtual_path: &str,
) -> Result<String, String> {
    let read = engine
        .read_bytes(ReadBytesRequest::new(virtual_path, MAX_PATCH_SOURCE_BYTES))
        .map_err(|error| {
            if error.kind() == ErrorKind::TooLarge {
                format!(
                    "file is too large to patch safely: limit is {MAX_PATCH_SOURCE_BYTES} bytes"
                )
            } else {
                friendly_error(&error)
            }
        })?;
    let text = std::str::from_utf8(&read.bytes)
        .map_err(|_| "stream did not contain valid UTF-8".to_owned())?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(text).to_owned())
}

fn verify_patch<A: RootAuthority>(
    engine: &FileEngine<A>,
    hunks: &[Hunk],
    mode: UpdateMode,
    resolution: &ResolvedPatch,
) -> Result<(), PatchError> {
    let mut pending: HashMap<String, Pending> = HashMap::new();
    for hunk in hunks {
        let path = resolution.resolve(hunk.source_path())?.to_owned();
        let before = pending.get(&path_key(&path)).cloned();
        if before.is_none() {
            verify_patch_file_target(engine, &path, matches!(hunk, Hunk::AddFile { .. }))?;
        }
        match hunk {
            Hunk::AddFile { contents, .. } => {
                pending.insert(path_key(&path), Pending::Present(contents.clone()));
            }
            Hunk::DeleteFile { .. } => {
                match &before {
                    None => {
                        read_file_text(engine, &path).map_err(|message| {
                            PatchError::io(format!("Failed to read {path}"), message)
                        })?;
                    }
                    Some(Pending::Present(_)) => {}
                    Some(Pending::Absent) => {
                        return Err(PatchError::io(
                            format!("Failed to read {path}"),
                            "an earlier hunk in this patch removed it",
                        ));
                    }
                }
                pending.insert(path_key(&path), Pending::Absent);
            }
            Hunk::UpdateFile {
                chunks, move_path, ..
            } => {
                if matches!(before, Some(Pending::Absent)) {
                    return Err(PatchError::io(
                        format!("Failed to read file to update {path}"),
                        "an earlier hunk in this patch removed it",
                    ));
                }
                let original = match &before {
                    Some(Pending::Present(content)) => content.clone(),
                    _ => read_file_text(engine, &path).map_err(|message| {
                        PatchError::io(format!("Failed to read file to update {path}"), message)
                    })?,
                };
                let new_contents = derive_new_contents(&original, &path, chunks, mode)?;
                let destination = match move_path {
                    Some(spelled) => Some(resolution.resolve(spelled)?.to_owned()),
                    None => None,
                };
                if let Some(destination) = &destination {
                    if path_key(destination) == path_key(&path) {
                        return Err(PatchError::invalid_input(
                            "move source and destination resolve to the same file",
                        ));
                    }
                    if !pending.contains_key(&path_key(destination)) {
                        verify_patch_file_target(engine, destination, true)?;
                    }
                }
                match destination {
                    None => {
                        pending.insert(path_key(&path), Pending::Present(new_contents));
                    }
                    Some(destination) => {
                        pending.insert(path_key(&path), Pending::Absent);
                        pending.insert(path_key(&destination), Pending::Present(new_contents));
                    }
                }
            }
        }
    }
    Ok(())
}

struct AffectedPaths {
    added: Vec<String>,
    modified: Vec<String>,
    deleted: Vec<String>,
}

fn execute_hunks<A: RootAuthority>(
    engine: &FileEngine<A>,
    hunks: &[Hunk],
    mode: UpdateMode,
    resolution: &ResolvedPatch,
) -> Result<(AffectedPaths, Vec<AppliedChange>), PatchError> {
    if hunks.is_empty() {
        return Err(PatchError::new(
            PatchErrorKind::Io,
            "No files were modified.",
        ));
    }
    let mut affected = AffectedPaths {
        added: Vec::new(),
        modified: Vec::new(),
        deleted: Vec::new(),
    };
    let mut changes = Vec::new();

    for hunk in hunks {
        let path = resolution.resolve(hunk.source_path())?.to_owned();
        match hunk {
            Hunk::AddFile { contents, .. } => {
                ensure_source_within_budget(engine, &path, true)?;
                let exists = target_exists(engine, &path)?;
                let written = if exists {
                    engine
                        .write(WriteRequest::new(path.clone(), contents.clone()))
                        .map(|_| ())
                } else {
                    engine
                        .create(CreateRequest::new(path.clone(), contents.clone()))
                        .map(|_| ())
                };
                if written.is_err() {
                    return Err(PatchError::new(
                        PatchErrorKind::Io,
                        format!("Failed to write file {path}"),
                    ));
                }
                changes.push(AppliedChange {
                    path: path.clone(),
                    kind: ChangeKind::Add,
                });
                affected.added.push(path);
            }
            Hunk::DeleteFile { .. } => {
                ensure_source_within_budget(engine, &path, false)?;
                let _ = read_file_text(engine, &path);
                if engine.delete(DeleteRequest::new(path.clone())).is_err() {
                    return Err(PatchError::new(
                        PatchErrorKind::Io,
                        format!("Failed to delete file {path}"),
                    ));
                }
                changes.push(AppliedChange {
                    path: path.clone(),
                    kind: ChangeKind::Delete,
                });
                affected.deleted.push(path);
            }
            Hunk::UpdateFile {
                chunks, move_path, ..
            } => {
                ensure_source_within_budget(engine, &path, false)?;
                let original = read_file_text(engine, &path).map_err(|message| {
                    PatchError::io(format!("Failed to read file to update {path}"), message)
                })?;
                let new_contents = derive_new_contents(&original, &path, chunks, mode)?;
                match move_path {
                    None => {
                        if engine
                            .write(WriteRequest::new(path.clone(), new_contents))
                            .is_err()
                        {
                            return Err(PatchError::new(
                                PatchErrorKind::Io,
                                format!("Failed to write file {path}"),
                            ));
                        }
                        changes.push(AppliedChange {
                            path: path.clone(),
                            kind: ChangeKind::Update { move_path: None },
                        });
                        affected.modified.push(path);
                    }
                    Some(spelled) => {
                        let destination = resolution.resolve(spelled)?.to_owned();
                        let destination_probe =
                            engine.resolve_path(&destination, true).map_err(|error| {
                                PatchError::new(PatchErrorKind::Path, friendly_error(&error))
                            })?;
                        if !destination_probe.exists && new_contents == original {
                            if let Err(error) = engine
                                .move_path(MoveRequest::new(path.clone(), destination.clone()))
                            {
                                return Err(PatchError::new(
                                    PatchErrorKind::Io,
                                    format!(
                                        "Failed to move file {path} to {destination}: {}",
                                        friendly_error(&error)
                                    ),
                                ));
                            }
                        } else {
                            let overwritten = if destination_probe.exists {
                                let old =
                                    read_file_text(engine, &destination).map_err(|message| {
                                        PatchError::io(
                                            format!("Failed to write file {destination}"),
                                            message,
                                        )
                                    })?;
                                if engine
                                    .write(WriteRequest::new(
                                        destination.clone(),
                                        new_contents.clone(),
                                    ))
                                    .is_err()
                                {
                                    return Err(PatchError::new(
                                        PatchErrorKind::Io,
                                        format!("Failed to write file {destination}"),
                                    ));
                                }
                                Some(old)
                            } else {
                                if engine
                                    .create(CreateRequest::new(
                                        destination.clone(),
                                        new_contents.clone(),
                                    ))
                                    .is_err()
                                {
                                    return Err(PatchError::new(
                                        PatchErrorKind::Io,
                                        format!("Failed to write file {destination}"),
                                    ));
                                }
                                None
                            };
                            if engine.delete(DeleteRequest::new(path.clone())).is_err() {
                                match &overwritten {
                                    Some(old) => {
                                        let _ = engine.write(WriteRequest::new(
                                            destination.clone(),
                                            old.clone(),
                                        ));
                                    }
                                    None => {
                                        let _ =
                                            engine.delete(DeleteRequest::new(destination.clone()));
                                    }
                                }
                                return Err(PatchError::new(
                                    PatchErrorKind::Io,
                                    format!("Failed to remove original {path}"),
                                ));
                            }
                        }
                        changes.push(AppliedChange {
                            path: path.clone(),
                            kind: ChangeKind::Update {
                                move_path: Some(destination.clone()),
                            },
                        });
                        affected.modified.push(destination);
                    }
                }
            }
        }
    }
    Ok((affected, changes))
}

fn ensure_source_within_budget<A: RootAuthority>(
    engine: &FileEngine<A>,
    virtual_path: &str,
    allow_missing: bool,
) -> Result<(), PatchError> {
    match engine.metadata(virtual_path) {
        Ok(meta) => {
            if meta.kind == EntryKind::File && meta.bytes > MAX_PATCH_SOURCE_BYTES as u64 {
                return Err(PatchError::invalid_input(format!(
                    "file is too large to patch safely: limit is {MAX_PATCH_SOURCE_BYTES} bytes"
                )));
            }
            Ok(())
        }
        Err(error) if allow_missing && error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(PatchError::new(PatchErrorKind::Io, friendly_error(&error))),
    }
}

fn print_summary(affected: &AffectedPaths) -> String {
    let mut out = String::new();
    out.push_str("Success. Updated the following files:\n");
    for path in &affected.added {
        out.push_str(&format!("A {path}\n"));
    }
    for path in &affected.modified {
        out.push_str(&format!("M {path}\n"));
    }
    for path in &affected.deleted {
        out.push_str(&format!("D {path}\n"));
    }
    out
}

fn format_exec_output(exit_code: i32, duration_ms: f64, stdout: &str, stderr: &str) -> String {
    let duration_seconds = (duration_ms / 1000.0 * 10.0).round() / 10.0;
    let content = format!("{stdout}{stderr}");
    let total_lines = count_lines(&content);
    let formatted = truncate_middle_with_token_budget(&content, DEFAULT_MAX_OUTPUT_TOKENS);
    let mut sections = vec![
        format!("Exit code: {exit_code}"),
        format!("Wall time: {} seconds", format_duration(duration_seconds)),
    ];
    if total_lines != count_lines(&formatted) {
        sections.push(format!("Total output lines: {total_lines}"));
    }
    sections.push("Output:".to_owned());
    sections.push(formatted);
    sections.join("\n")
}

fn format_duration(seconds: f64) -> String {
    if seconds == 0.0 {
        "0".to_owned()
    } else {
        format!("{seconds}")
    }
}

fn count_lines(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.lines().count()
    }
}

fn approx_tokens_from_byte_count(bytes: usize) -> usize {
    bytes.div_ceil(APPROX_BYTES_PER_TOKEN)
}

fn truncate_middle_with_token_budget(text: &str, max_tokens: usize) -> String {
    if text.is_empty() {
        return String::new();
    }
    let max_bytes = max_tokens * APPROX_BYTES_PER_TOKEN;
    if max_tokens > 0 && text.len() <= max_bytes {
        return text.to_owned();
    }
    let left_budget = max_bytes / 2;
    let right_budget = max_bytes - left_budget;
    let total_bytes = text.len();
    let tail_start_target = total_bytes.saturating_sub(right_budget);
    let mut prefix_end = 0usize;
    let mut suffix_start: Option<usize> = None;
    for (index, ch) in text.char_indices() {
        let char_end = index + ch.len_utf8();
        if char_end <= left_budget {
            prefix_end = char_end;
        } else if index >= tail_start_target && suffix_start.is_none() {
            suffix_start = Some(index);
        }
    }
    let suffix_start = suffix_start.unwrap_or(prefix_end).max(prefix_end);
    let removed_bytes = total_bytes.saturating_sub(max_bytes);
    let marker = format!(
        "…{} tokens truncated…",
        approx_tokens_from_byte_count(removed_bytes)
    );
    format!("{}{}{}", &text[..prefix_end], marker, &text[suffix_start..])
}
