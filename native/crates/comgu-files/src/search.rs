//! Bounded literal name/content search over approved roots.

use std::collections::VecDeque;
use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::authority::RootAuthority;
use crate::engine::{DEFAULT_EXCLUDES, EntryKind, FileEngine, is_excluded_folder_name};
use crate::error::{ErrorKind, FileError};
use crate::path::{live_root, map_io_error, resolve};

pub const MAX_CONTENT_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_FILES_SCANNED: usize = 40_000;
const MAX_DIRECTORIES_SCANNED: usize = 10_000;
const MAX_DIRECTORY_ENTRIES: usize = 10_000;
const TIME_BUDGET: Duration = Duration::from_secs(10);
const MAX_LINE_CHARS: usize = 300;
const MAX_QUERY_BYTES: usize = 1000;
const MAX_INCLUDE_BYTES: usize = 200;
const MAX_EXCLUDES: usize = 50;
const MAX_RESULTS: usize = 500;
const DEFAULT_RESULTS: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchMode {
    Name,
    Content,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchStop {
    Limit,
    Time,
    Files,
    Size,
}

#[derive(Clone, Debug)]
pub struct SearchRequest {
    pub query: String,
    pub path: Option<String>,
    pub mode: SearchMode,
    pub include: Option<String>,
    pub exclude: Option<Vec<String>>,
    pub case_sensitive: bool,
    pub regex: bool,
    pub max_results: Option<usize>,
}

impl SearchRequest {
    pub fn name(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            path: None,
            mode: SearchMode::Name,
            include: None,
            exclude: None,
            case_sensitive: false,
            regex: false,
            max_results: None,
        }
    }

    pub fn content(query: impl Into<String>) -> Self {
        Self {
            mode: SearchMode::Content,
            ..Self::name(query)
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub path: String,
    pub line: Option<usize>,
    pub text: Option<String>,
}

impl fmt::Debug for SearchHit {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("SearchHit")
            .field("line", &self.line)
            .finish_non_exhaustive()
    }
}

pub struct SearchResult {
    pub hits: Vec<SearchHit>,
    pub files_scanned: usize,
    pub elapsed_ms: u64,
    pub truncated: bool,
    pub stopped_because: Option<SearchStop>,
}

impl fmt::Debug for SearchResult {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("SearchResult")
            .field("hit_count", &self.hits.len())
            .field("files_scanned", &self.files_scanned)
            .field("elapsed_ms", &self.elapsed_ms)
            .field("truncated", &self.truncated)
            .field("stopped_because", &self.stopped_because)
            .finish()
    }
}

struct SearchScope {
    physical: PathBuf,
    virtual_path: String,
    root_alias: String,
}

impl<A: RootAuthority> FileEngine<A> {
    pub fn search(&self, request: SearchRequest) -> Result<SearchResult, FileError> {
        let query = request.query.as_str();
        if query.trim().is_empty() || query.len() > MAX_QUERY_BYTES {
            return Err(FileError::new(
                ErrorKind::InvalidArgument,
                "query must contain 1 to 1000 bytes of non-whitespace text",
            ));
        }
        if request.regex {
            return Err(FileError::new(
                ErrorKind::InvalidArgument,
                "regex content search is not supported",
            ));
        }
        if let Some(include) = &request.include {
            if include.len() > MAX_INCLUDE_BYTES {
                return Err(FileError::new(
                    ErrorKind::InvalidArgument,
                    "include pattern is too long",
                ));
            }
        }
        let exclude: Vec<String> = match &request.exclude {
            Some(list) => {
                if list.len() > MAX_EXCLUDES {
                    return Err(FileError::new(
                        ErrorKind::InvalidArgument,
                        "too many exclude patterns",
                    ));
                }
                list.clone()
            }
            None => DEFAULT_EXCLUDES
                .iter()
                .map(|pattern| (*pattern).to_owned())
                .collect(),
        };
        let max_results = request
            .max_results
            .unwrap_or(DEFAULT_RESULTS)
            .clamp(1, MAX_RESULTS);
        let started = Instant::now();
        let deadline = started + TIME_BUDGET;
        let snapshot = self.authority().snapshot();
        let include_matcher = request
            .include
            .as_deref()
            .map(|pattern| IncludeMatcher::new(pattern, request.case_sensitive));

        let mut scopes: Vec<SearchScope> = Vec::new();
        let mut explicit_file: Option<(PathBuf, String, String)> = None;
        if let Some(path) = &request.path {
            let resolved = resolve(&snapshot, path, false)?;
            let meta = fs::metadata(&resolved.physical)
                .map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
            if meta.is_file() {
                explicit_file = Some((
                    resolved.physical.clone(),
                    resolved.virtual_path.clone(),
                    resolved.root_alias.clone(),
                ));
            } else if meta.is_dir() {
                scopes.push(SearchScope {
                    physical: resolved.physical.clone(),
                    virtual_path: resolved.virtual_path.clone(),
                    root_alias: resolved.root_alias.clone(),
                });
            } else {
                return Err(FileError::new(
                    ErrorKind::NotRegular,
                    "path is not a regular file or directory",
                ));
            }
        } else {
            for root in snapshot.roots() {
                let root_real = live_root(root)?;
                scopes.push(SearchScope {
                    physical: root_real,
                    virtual_path: format!("/{}", root.alias),
                    root_alias: root.alias.clone(),
                });
            }
            if scopes.is_empty() {
                return Err(FileError::new(
                    ErrorKind::InvalidArgument,
                    "no folders are approved",
                ));
            }
        }

        let mut used_roots: Vec<String> = Vec::new();
        let mut hits: Vec<SearchHit> = Vec::new();
        let mut files_scanned = 0usize;
        let mut stopped: Option<SearchStop> = None;

        if let Some((physical, virtual_path, root_alias)) = explicit_file {
            used_roots.push(root_alias);
            let basename = virtual_path.rsplit('/').next().unwrap_or(&virtual_path);
            if let Some(matcher) = &include_matcher {
                if !matcher.matches(basename) {
                    self.recheck_roots(&snapshot, &used_roots)?;
                    return Ok(SearchResult {
                        hits,
                        files_scanned: 1,
                        elapsed_ms: elapsed_ms(started),
                        truncated: false,
                        stopped_because: None,
                    });
                }
            }
            match request.mode {
                SearchMode::Name => {
                    files_scanned = 1;
                    if name_matches(basename, query, request.case_sensitive) {
                        hits.push(SearchHit {
                            path: virtual_path,
                            line: None,
                            text: None,
                        });
                    }
                }
                SearchMode::Content => {
                    let meta = fs::metadata(&physical)
                        .map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
                    if meta.len() > MAX_CONTENT_FILE_BYTES as u64 {
                        stopped = Some(SearchStop::Size);
                    } else {
                        files_scanned = 1;
                        let found = scan_content_file(
                            &physical,
                            query,
                            request.case_sensitive,
                            max_results,
                        )?;
                        for (line, text) in found {
                            hits.push(SearchHit {
                                path: virtual_path.clone(),
                                line: Some(line),
                                text: Some(text),
                            });
                            if hits.len() >= max_results {
                                stopped = Some(SearchStop::Limit);
                                break;
                            }
                        }
                    }
                }
            }
        } else {
            let mut directories_scanned = 0usize;
            for scope in &scopes {
                if stopped.is_some() {
                    break;
                }
                used_roots.push(scope.root_alias.clone());
                let mut queue: VecDeque<(PathBuf, String, String)> = VecDeque::new();
                queue.push_back((
                    scope.physical.clone(),
                    scope.virtual_path.clone(),
                    String::new(),
                ));
                while let Some((dir, virtual_dir, rel_dir)) = queue.pop_front() {
                    if stopped.is_some() {
                        break;
                    }
                    if Instant::now() > deadline {
                        stopped = Some(SearchStop::Time);
                        break;
                    }
                    if directories_scanned >= MAX_DIRECTORIES_SCANNED {
                        stopped = Some(SearchStop::Files);
                        break;
                    }
                    directories_scanned += 1;
                    let Ok(reader) = fs::read_dir(&dir) else {
                        continue;
                    };
                    let mut items: Vec<(String, EntryKind)> = Vec::new();
                    for entry in reader {
                        if items.len() >= MAX_DIRECTORY_ENTRIES {
                            stopped = Some(SearchStop::Files);
                            break;
                        }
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
                        if stopped.is_some() {
                            break;
                        }
                        if Instant::now() > deadline {
                            stopped = Some(SearchStop::Time);
                            break;
                        }
                        let child_rel = if rel_dir.is_empty() {
                            name.clone()
                        } else {
                            format!("{rel_dir}/{name}")
                        };
                        let child_virtual = format!("{virtual_dir}/{name}");
                        if kind == EntryKind::Directory {
                            if !is_excluded_folder_name(&name, &exclude) {
                                queue.push_back((dir.join(&name), child_virtual, child_rel));
                            }
                            continue;
                        }
                        if kind != EntryKind::File {
                            continue;
                        }
                        if files_scanned >= MAX_FILES_SCANNED {
                            stopped = Some(SearchStop::Files);
                            break;
                        }
                        files_scanned += 1;
                        if let Some(matcher) = &include_matcher {
                            if !matcher.matches(&child_rel) {
                                continue;
                            }
                        }
                        match request.mode {
                            SearchMode::Name => {
                                if name_matches(&name, query, request.case_sensitive) {
                                    hits.push(SearchHit {
                                        path: child_virtual,
                                        line: None,
                                        text: None,
                                    });
                                    if hits.len() >= max_results {
                                        stopped = Some(SearchStop::Limit);
                                        break;
                                    }
                                }
                            }
                            SearchMode::Content => {
                                let physical = dir.join(&name);
                                let Ok(meta) = fs::metadata(&physical) else {
                                    continue;
                                };
                                if meta.len() == 0 || meta.len() > MAX_CONTENT_FILE_BYTES as u64 {
                                    continue;
                                }
                                let Ok(found) = scan_content_file(
                                    &physical,
                                    query,
                                    request.case_sensitive,
                                    max_results - hits.len(),
                                ) else {
                                    continue;
                                };
                                for (line, text) in found {
                                    hits.push(SearchHit {
                                        path: child_virtual.clone(),
                                        line: Some(line),
                                        text: Some(text),
                                    });
                                    if hits.len() >= max_results {
                                        stopped = Some(SearchStop::Limit);
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        self.recheck_roots(&snapshot, &used_roots)?;
        Ok(SearchResult {
            hits,
            files_scanned,
            elapsed_ms: elapsed_ms(started),
            truncated: stopped.is_some(),
            stopped_because: stopped,
        })
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn name_matches(name: &str, query: &str, case_sensitive: bool) -> bool {
    if case_sensitive {
        name.contains(query)
    } else {
        name.to_lowercase().contains(&query.to_lowercase())
    }
}

fn scan_content_file(
    path: &Path,
    query: &str,
    case_sensitive: bool,
    limit: usize,
) -> Result<Vec<(usize, String)>, FileError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let file = fs::File::open(path).map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
    let mut bytes = Vec::new();
    file.take(MAX_CONTENT_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| map_io_error(error, ErrorKind::ReadFailed))?;
    if bytes.len() > MAX_CONTENT_FILE_BYTES || sniff_binary(&bytes) {
        return Ok(Vec::new());
    }
    let text = decode_search_text(&bytes);
    let needle = if case_sensitive {
        query.to_owned()
    } else {
        query.to_lowercase()
    };
    let mut results = Vec::new();
    for (index, line) in text.split_terminator('\n').enumerate() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let haystack = if case_sensitive {
            line.to_owned()
        } else {
            line.to_lowercase()
        };
        if !haystack.contains(&needle) {
            continue;
        }
        let trimmed = line.trim();
        let shown = if trimmed.chars().count() > MAX_LINE_CHARS {
            let mut text: String = trimmed.chars().take(MAX_LINE_CHARS).collect();
            text.push('…');
            text
        } else {
            trimmed.to_owned()
        };
        results.push((index + 1, shown));
        if results.len() >= limit {
            break;
        }
    }
    Ok(results)
}

fn decode_search_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xff, 0xfe]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|chunk| u16::from_be_bytes([chunk[0], chunk[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        let text = String::from_utf8_lossy(bytes);
        text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned()
    }
}

fn sniff_binary(bytes: &[u8]) -> bool {
    let slice = &bytes[..bytes.len().min(8192)];
    if slice.is_empty() {
        return false;
    }
    if slice.starts_with(&[0xff, 0xfe])
        || slice.starts_with(&[0xfe, 0xff])
        || slice.starts_with(&[0xef, 0xbb, 0xbf])
    {
        return false;
    }
    if slice.contains(&0) {
        return true;
    }
    let suspicious = slice
        .iter()
        .filter(|byte| !matches!(**byte, 9 | 10 | 13) && (**byte < 32 || **byte == 127))
        .count();
    suspicious * 10 > slice.len() * 3
}

struct IncludeMatcher {
    tokens: Vec<GlobToken>,
    case_sensitive: bool,
    match_basename: bool,
}

impl IncludeMatcher {
    fn new(pattern: &str, case_sensitive: bool) -> Self {
        Self {
            tokens: parse_glob(pattern),
            case_sensitive,
            match_basename: !pattern.contains('/'),
        }
    }

    fn matches(&self, rel: &str) -> bool {
        if glob_match(&self.tokens, rel, self.case_sensitive) {
            return true;
        }
        if self.match_basename {
            let base = rel.rsplit('/').next().unwrap_or(rel);
            return glob_match(&self.tokens, base, self.case_sensitive);
        }
        false
    }
}

#[derive(Clone, Copy)]
enum GlobToken {
    Literal(char),
    Any,
    Star,
    DoubleStar,
    DoubleStarSlash,
}

fn parse_glob(pattern: &str) -> Vec<GlobToken> {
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

fn glob_match(tokens: &[GlobToken], text: &str, case_sensitive: bool) -> bool {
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
