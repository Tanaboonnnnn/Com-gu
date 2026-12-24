//! Bounded glob expansion over approved roots.
//!
//! Mirrors the v4.1.7 `read` glob contract: `*` and `?` inside one segment,
//! `**/` across zero or more folders, case-insensitive matching, a bounded
//! walk (`GLOB_SCAN_LIMIT`) and a bounded result (`MAX_GLOB_MATCHES`). Every
//! candidate is produced by walking inside the resolved base folder, symlinks
//! are never followed, and the root authority is rechecked before delivery.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

use crate::authority::RootAuthority;
use crate::engine::{
    DEFAULT_EXCLUDES, EntryKind, FileEngine, is_excluded_lower, lowercase_patterns,
};
use crate::error::{ErrorKind, FileError, path_denied};
use crate::path::{MAX_COMPONENT_BYTES, MAX_PATH_BYTES, map_io_error, resolve};

/// Files one glob may expand to. A pattern is a convenience, not a way to bulk-read a repo.
pub const MAX_GLOB_MATCHES: usize = 20;
/// Entries a glob walk will look at before giving up on the pattern.
pub const GLOB_SCAN_LIMIT: usize = 5_000;
const MAX_WALK_DEPTH: usize = 64;
const MAX_WALK_DIRECTORIES: usize = 10_000;
const MAX_WALK_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const WALK_RESPONSE_ITEM_OVERHEAD_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlobTruncation {
    Matches,
    Scan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlobExpansion {
    pub matches: Vec<String>,
    pub truncated: Option<GlobTruncation>,
}

/// True when a requested path contains a glob metacharacter.
pub fn has_glob(path: &str) -> bool {
    path.contains('*') || path.contains('?')
}

impl<A: RootAuthority> FileEngine<A> {
    /// Expand one glob pattern to virtual paths inside its approved root.
    pub fn expand_glob(&self, pattern: &str) -> Result<GlobExpansion, FileError> {
        if pattern.len() > MAX_PATH_BYTES {
            return Err(path_denied("path is too long"));
        }
        if pattern.contains('\0') {
            return Err(path_denied("path contains a null byte"));
        }
        let normalised = if cfg!(windows) {
            pattern.replace('\\', "/")
        } else {
            pattern.to_owned()
        };
        let segments: Vec<&str> = normalised.split('/').collect();
        let mut base_segments: Vec<&str> = Vec::new();
        let mut rest_start = segments.len();
        for (index, segment) in segments.iter().enumerate() {
            if has_glob(segment) {
                rest_start = index;
                break;
            }
            base_segments.push(segment);
        }
        let rest_segments = &segments[rest_start..];
        let snapshot = self.authority().snapshot();
        if rest_segments.is_empty() {
            let resolved = resolve(&snapshot, pattern, false)?;
            self.recheck_root(&snapshot, &resolved.root_alias)?;
            return Ok(GlobExpansion {
                matches: vec![resolved.virtual_path],
                truncated: None,
            });
        }
        for segment in rest_segments {
            validate_glob_segment(segment)?;
        }
        let mut base = base_segments.join("/");
        if base.is_empty() && normalised.starts_with('/') {
            base.push('/');
        }
        let rest = rest_segments.join("/");
        let resolved = resolve(&snapshot, &base, false)?;
        let meta = fs::metadata(&resolved.physical)
            .map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
        if !meta.is_dir() {
            return Err(FileError::new(
                ErrorKind::InvalidArgument,
                format!(
                    "{} is not a folder, so it cannot be globbed",
                    resolved.virtual_path
                ),
            ));
        }
        let (candidates, scan_truncated) = if rest.contains("**") {
            walk_files_bounded(&resolved.physical, &resolved.virtual_path, GLOB_SCAN_LIMIT)?
        } else {
            list_files_bounded(&resolved.physical, &resolved.virtual_path, GLOB_SCAN_LIMIT)?
        };
        let tokens = parse_glob(&rest);
        let prefix = format!("{}/", resolved.virtual_path);
        let mut matches = Vec::new();
        for candidate in candidates {
            let relative = candidate.strip_prefix(&prefix).unwrap_or(&candidate);
            if !glob_match(&tokens, relative, false) {
                continue;
            }
            if matches.len() >= MAX_GLOB_MATCHES {
                self.recheck_root(&snapshot, &resolved.root_alias)?;
                return Ok(GlobExpansion {
                    matches,
                    truncated: Some(GlobTruncation::Matches),
                });
            }
            matches.push(candidate);
        }
        self.recheck_root(&snapshot, &resolved.root_alias)?;
        Ok(GlobExpansion {
            matches,
            truncated: if scan_truncated {
                Some(GlobTruncation::Scan)
            } else {
                None
            },
        })
    }
}

fn validate_glob_segment(segment: &str) -> Result<(), FileError> {
    if segment.is_empty() || segment == "." {
        return Err(path_denied("path contains an empty segment"));
    }
    if segment == ".." {
        return Err(path_denied("path traversal (\"..\") is not allowed"));
    }
    if segment.contains('\0') {
        return Err(path_denied("path contains a null byte"));
    }
    if segment.chars().any(char::is_control) {
        return Err(path_denied("path contains a control character"));
    }
    if segment.contains('\\') {
        return Err(path_denied("path contains a separator"));
    }
    if segment.len() > MAX_COMPONENT_BYTES {
        return Err(path_denied("path segment is too long"));
    }
    if cfg!(windows) {
        if segment.contains(':') {
            return Err(path_denied("path contains \":\", which is not allowed"));
        }
        if segment.chars().any(|c| matches!(c, '<' | '>' | '"' | '|')) {
            return Err(path_denied(
                "path contains a character Windows does not allow",
            ));
        }
    }
    Ok(())
}

fn list_files_bounded(
    base: &Path,
    base_virtual: &str,
    max_entries: usize,
) -> Result<(Vec<String>, bool), FileError> {
    let reader = fs::read_dir(base).map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
    let mut items: Vec<(String, EntryKind)> = Vec::new();
    for entry in reader {
        let Ok(entry) = entry else {
            continue;
        };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let kind = if file_type.is_dir() {
            EntryKind::Directory
        } else if file_type.is_file() {
            EntryKind::File
        } else {
            EntryKind::Other
        };
        items.push((name, kind));
    }
    items.sort_by(|left, right| {
        let left_dir = usize::from(left.1 != EntryKind::Directory);
        let right_dir = usize::from(right.1 != EntryKind::Directory);
        left_dir.cmp(&right_dir).then_with(|| left.0.cmp(&right.0))
    });
    let truncated = items.len() > max_entries;
    if truncated {
        items.truncate(max_entries);
    }
    let files = items
        .into_iter()
        .filter(|(_, kind)| *kind == EntryKind::File)
        .map(|(name, _)| format!("{base_virtual}/{name}"))
        .collect();
    Ok((files, truncated))
}

fn walk_files_bounded(
    base: &Path,
    base_virtual: &str,
    max_entries: usize,
) -> Result<(Vec<String>, bool), FileError> {
    let exclude_lower = lowercase_patterns(
        &DEFAULT_EXCLUDES
            .iter()
            .map(|pattern| (*pattern).to_owned())
            .collect::<Vec<_>>(),
    );
    let mut files = Vec::new();
    let mut truncated = false;
    let mut response_bytes = 0usize;
    let mut queue: VecDeque<(PathBuf, String, usize)> = VecDeque::new();
    queue.push_back((base.to_path_buf(), base_virtual.to_owned(), 0));
    let mut directories = 1usize;
    let mut entries_seen = 0usize;
    while let Some((dir, virtual_dir, depth)) = queue.pop_front() {
        let Ok(reader) = fs::read_dir(&dir) else {
            continue;
        };
        let mut items: Vec<(String, EntryKind)> = Vec::new();
        for entry in reader {
            let Ok(entry) = entry else {
                continue;
            };
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let kind = if file_type.is_dir() {
                EntryKind::Directory
            } else if file_type.is_file() {
                EntryKind::File
            } else {
                EntryKind::Other
            };
            items.push((name, kind));
        }
        items.sort_by(|left, right| left.0.cmp(&right.0));
        for (name, kind) in items {
            if entries_seen >= max_entries {
                truncated = true;
                return Ok((files, truncated));
            }
            entries_seen += 1;
            let child_virtual = format!("{virtual_dir}/{name}");
            match kind {
                EntryKind::Directory => {
                    let cost = child_virtual.len() + WALK_RESPONSE_ITEM_OVERHEAD_BYTES;
                    if response_bytes + cost > MAX_WALK_RESPONSE_BYTES {
                        truncated = true;
                        return Ok((files, truncated));
                    }
                    response_bytes += cost;
                    if is_excluded_lower(&name.to_lowercase(), &exclude_lower) {
                        continue;
                    }
                    if depth >= MAX_WALK_DEPTH {
                        truncated = true;
                        continue;
                    }
                    if directories >= MAX_WALK_DIRECTORIES {
                        truncated = true;
                        continue;
                    }
                    directories += 1;
                    queue.push_back((dir.join(&name), child_virtual, depth + 1));
                }
                EntryKind::File => {
                    let cost = child_virtual.len() + WALK_RESPONSE_ITEM_OVERHEAD_BYTES;
                    if response_bytes + cost > MAX_WALK_RESPONSE_BYTES {
                        truncated = true;
                        return Ok((files, truncated));
                    }
                    response_bytes += cost;
                    files.push(child_virtual);
                }
                EntryKind::Other => {}
            }
        }
    }
    Ok((files, truncated))
}

#[derive(Clone, Copy)]
pub(crate) enum GlobToken {
    Literal(char),
    Any,
    Star,
    DoubleStar,
    DoubleStarSlash,
}

pub(crate) fn parse_glob(pattern: &str) -> Vec<GlobToken> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '*' => {
                if index + 1 < chars.len() && chars[index + 1] == '*' {
                    if index + 2 < chars.len() && chars[index + 2] == '/' {
                        tokens.push(GlobToken::DoubleStarSlash);
                        index += 3;
                    } else {
                        tokens.push(GlobToken::DoubleStar);
                        index += 2;
                    }
                } else {
                    tokens.push(GlobToken::Star);
                    index += 1;
                }
            }
            '?' => {
                tokens.push(GlobToken::Any);
                index += 1;
            }
            ch => {
                tokens.push(GlobToken::Literal(ch));
                index += 1;
            }
        }
    }
    tokens
}

pub(crate) fn glob_match(tokens: &[GlobToken], text: &str, case_sensitive: bool) -> bool {
    let mut states = vec![false; tokens.len() + 1];
    states[0] = true;
    epsilon_closure(tokens, &mut states);
    for ch in text.chars() {
        let mut next = vec![false; tokens.len() + 1];
        for (index, active) in states.iter().enumerate() {
            if !active || index == tokens.len() {
                continue;
            }
            match tokens[index] {
                GlobToken::Literal(expected) => {
                    if char_eq(expected, ch, case_sensitive) {
                        next[index + 1] = true;
                    }
                }
                GlobToken::Any => {
                    if ch != '/' {
                        next[index + 1] = true;
                    }
                }
                GlobToken::Star => {
                    if ch != '/' {
                        next[index] = true;
                    }
                }
                GlobToken::DoubleStar => {
                    next[index] = true;
                }
                GlobToken::DoubleStarSlash => {
                    next[index] = true;
                    if ch == '/' {
                        next[index + 1] = true;
                    }
                }
            }
        }
        states = next;
        epsilon_closure(tokens, &mut states);
        if !states.iter().any(|active| *active) {
            return false;
        }
    }
    states[tokens.len()]
}

fn epsilon_closure(tokens: &[GlobToken], states: &mut [bool]) {
    let mut changed = true;
    while changed {
        changed = false;
        for index in 0..tokens.len() {
            if !states[index] {
                continue;
            }
            let target = match tokens[index] {
                GlobToken::Star | GlobToken::DoubleStar | GlobToken::DoubleStarSlash => index + 1,
                _ => continue,
            };
            if !states[target] {
                states[target] = true;
                changed = true;
            }
        }
    }
}

fn char_eq(left: char, right: char, case_sensitive: bool) -> bool {
    if case_sensitive {
        left == right
    } else {
        left.to_lowercase().eq(right.to_lowercase())
    }
}
