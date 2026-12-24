//! Virtual/native path resolution with approved-root containment.
//!
//! Virtual paths (`/alias/...`) and native absolute paths inside an approved
//! root converge on the same canonical target and the same authorization
//! checks. Every error message is path-free with respect to physical roots.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::authority::{RootSnapshot, RootView, root_identity};
use crate::error::{ErrorKind, FileError, path_denied, root_unavailable};

pub(crate) const MAX_PATH_BYTES: usize = 4096;
pub(crate) const MAX_COMPONENT_BYTES: usize = 255;
pub(crate) const MAX_COMPONENTS: usize = 32;

const RESERVED_NAMES: &[&str] = &[
    "con", "prn", "aux", "nul", "conin$", "conout$", "com0", "com1", "com2", "com3", "com4",
    "com5", "com6", "com7", "com8", "com9", "lpt0", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6",
    "lpt7", "lpt8", "lpt9",
];

pub(crate) struct Resolved {
    pub(crate) root_alias: String,
    pub(crate) root_physical: PathBuf,
    pub(crate) relative: String,
    pub(crate) virtual_path: String,
    pub(crate) physical: PathBuf,
    pub(crate) existing_ancestor: PathBuf,
    pub(crate) missing: Vec<String>,
    pub(crate) exists: bool,
}

pub(crate) fn resolve(
    snapshot: &RootSnapshot,
    input: &str,
    allow_missing: bool,
) -> Result<Resolved, FileError> {
    if input.len() > MAX_PATH_BYTES {
        return Err(path_denied("path is too long"));
    }
    if input.contains('\0') {
        return Err(path_denied("path contains a null byte"));
    }
    let mapped = if is_native_windows_path(input) || is_native_posix_path(snapshot, input) {
        Some(map_native(snapshot, input)?)
    } else {
        None
    };
    let requested = mapped.as_deref().unwrap_or(input);
    resolve_virtual(snapshot, requested, allow_missing)
}

fn is_native_windows_path(input: &str) -> bool {
    if !cfg!(windows) {
        return false;
    }
    let trimmed = input.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        return true;
    }
    trimmed.starts_with(r"\\")
}

fn is_native_posix_path(snapshot: &RootSnapshot, input: &str) -> bool {
    if cfg!(windows) {
        return false;
    }
    let trimmed = input.trim();
    if !trimmed.starts_with('/') {
        return false;
    }
    match trimmed.split('/').find(|part| !part.is_empty()) {
        Some(first) => !snapshot
            .roots
            .iter()
            .any(|root| root.alias.eq_ignore_ascii_case(first)),
        None => false,
    }
}

fn map_native(snapshot: &RootSnapshot, input: &str) -> Result<String, FileError> {
    let trimmed = input.trim();
    let windows = is_native_windows_path(input);
    let native: PathBuf = if windows {
        if trimmed.starts_with(r"\\") {
            let rest = strip_unc_prefix(trimmed);
            validate_native_segments(rest, true)?;
            return Err(path_denied(format!(
                "native UNC paths are not supported. Approved roots: {}",
                snapshot.root_names()
            )));
        }
        let prefix = &trimmed[..3];
        let rest = trimmed[3..].trim_start_matches(['\\', '/']);
        validate_native_segments(rest, true)?;
        let mut path = PathBuf::from(prefix);
        for segment in rest.split(['\\', '/']).filter(|part| !part.is_empty()) {
            path.push(segment);
        }
        path
    } else {
        let rest = trimmed.trim_start_matches('/');
        validate_native_segments(rest, false)?;
        let mut path = PathBuf::from("/");
        for segment in rest.split('/').filter(|part| !part.is_empty()) {
            path.push(segment);
        }
        path
    };

    let (real, missing) = realpath_deepest(&native)?;
    let canonical_native = join_missing(&real, &missing);
    let mut escaped_via_link = false;
    for root in &snapshot.roots {
        let Ok(root_real) = live_root(root) else {
            continue;
        };
        if is_contained(&root_real, &canonical_native) {
            return Ok(to_virtual_path(root, &root_real, &canonical_native));
        }
        if is_contained(&root_real, &native) {
            escaped_via_link = true;
        }
    }
    if escaped_via_link {
        return Err(path_denied("path escapes its approved folder via a link"));
    }
    Err(path_denied(format!(
        "native path is not inside an approved folder. Approved roots: {}",
        snapshot.root_names()
    )))
}

fn strip_unc_prefix(trimmed: &str) -> &str {
    let rest = trimmed.trim_start_matches('\\');
    let mut parts = rest.splitn(3, ['\\', '/']);
    let _server = parts.next();
    let _share = parts.next();
    parts.next().unwrap_or("")
}

fn validate_native_segments(rest: &str, windows: bool) -> Result<(), FileError> {
    let mut count = 0usize;
    for segment in rest.split(|c| c == '/' || (windows && c == '\\')) {
        if segment.is_empty() {
            continue;
        }
        count += 1;
        if count > MAX_COMPONENTS {
            return Err(path_denied("path has too many components"));
        }
        check_segment(segment, windows)?;
    }
    Ok(())
}

fn resolve_virtual(
    snapshot: &RootSnapshot,
    requested: &str,
    allow_missing: bool,
) -> Result<Resolved, FileError> {
    let absolute = if cfg!(windows) {
        requested.starts_with('/') || requested.starts_with('\\')
    } else {
        requested.starts_with('/')
    };
    if !absolute {
        return Err(path_denied("path is not absolute"));
    }
    let segments = split_virtual(requested)?;
    let Some((first, rest)) = segments.split_first() else {
        return Err(path_denied("path is empty"));
    };
    let root = snapshot.find(first).ok_or_else(|| {
        FileError::new(
            ErrorKind::UnknownRoot,
            format!(
                "unknown root \"/{first}\". Approved roots: {}",
                snapshot.root_names()
            ),
        )
    })?;
    let root_real = live_root(root)?;
    let candidate = join_segments(&root_real, rest);
    if !is_contained(&root_real, &candidate) {
        return Err(path_denied("path escapes its approved folder"));
    }
    let (real, missing) = realpath_deepest(&candidate)?;
    if !is_contained(&root_real, &real) {
        return Err(path_denied("path escapes its approved folder via a link"));
    }
    if !missing.is_empty() && !allow_missing {
        return Err(FileError::new(ErrorKind::NotFound, "file not found"));
    }
    let final_real = join_missing(&real, &missing);
    if !is_contained(&root_real, &final_real) {
        return Err(path_denied("path escapes its approved folder"));
    }
    let relative_parts = relative_components(&root_real, &final_real)
        .ok_or_else(|| path_denied("path escapes its approved folder"))?;
    let relative = relative_parts.join("/");
    let virtual_path = if relative.is_empty() {
        format!("/{}", root.alias)
    } else {
        format!("/{}/{}", root.alias, relative)
    };
    let exists = missing.is_empty();
    Ok(Resolved {
        root_alias: root.alias.clone(),
        root_physical: root_real,
        relative,
        virtual_path,
        physical: final_real,
        existing_ancestor: real,
        missing,
        exists,
    })
}

fn split_virtual(requested: &str) -> Result<Vec<String>, FileError> {
    let windows = cfg!(windows);
    let body = if windows {
        requested.strip_prefix(['/', '\\']).unwrap_or(requested)
    } else {
        requested.strip_prefix('/').unwrap_or(requested)
    };
    let mut segments = Vec::new();
    for segment in body.split(|c| c == '/' || (windows && c == '\\')) {
        if segments.len() >= MAX_COMPONENTS {
            return Err(path_denied("path has too many components"));
        }
        check_segment(segment, windows)?;
        segments.push(segment.to_owned());
    }
    Ok(segments)
}

pub(crate) fn check_segment(segment: &str, windows: bool) -> Result<(), FileError> {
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
    if segment.contains('/') || segment.contains('\\') {
        return Err(path_denied("path contains a separator"));
    }
    if segment.contains('*') || segment.contains('?') {
        return Err(path_denied("path contains a glob character"));
    }
    if segment.len() > MAX_COMPONENT_BYTES {
        return Err(path_denied("path segment is too long"));
    }
    if windows {
        if segment.contains(':') {
            return Err(path_denied("path contains \":\", which is not allowed"));
        }
        if segment.chars().any(|c| matches!(c, '<' | '>' | '"' | '|')) {
            return Err(path_denied(
                "path contains a character Windows does not allow",
            ));
        }
        if segment.ends_with('.') || segment.ends_with(' ') {
            return Err(path_denied("path segment ends with a dot or space"));
        }
        let stem = segment.split('.').next().unwrap_or("").to_ascii_lowercase();
        if RESERVED_NAMES.contains(&stem.as_str()) {
            return Err(path_denied("path contains a reserved Windows device name"));
        }
    }
    Ok(())
}

pub(crate) fn live_root(root: &RootView) -> Result<PathBuf, FileError> {
    let canonical = fs::canonicalize(&root.physical).map_err(|_| root_unavailable(&root.alias))?;
    let canonical = normalize_verbatim(canonical);
    if !path_eq(&canonical, &root.physical) {
        return Err(root_unavailable(&root.alias));
    }
    let meta = fs::metadata(&canonical).map_err(|_| root_unavailable(&root.alias))?;
    if !meta.is_dir() {
        return Err(root_unavailable(&root.alias));
    }
    if let Some(expected) = &root.identity {
        if root_identity(&meta).as_ref() != Some(expected) {
            return Err(root_unavailable(&root.alias));
        }
    }
    Ok(canonical)
}

pub(crate) fn realpath_deepest(path: &Path) -> Result<(PathBuf, Vec<String>), FileError> {
    let mut current = path.to_path_buf();
    let mut missing: Vec<String> = Vec::new();
    loop {
        match fs::canonicalize(&current) {
            Ok(real) => return Ok((normalize_verbatim(real), missing)),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                let Some(parent) = current.parent() else {
                    return Err(path_denied("path has no existing parent directory"));
                };
                if parent == current {
                    return Err(path_denied("path has no existing parent directory"));
                }
                let Some(name) = current.file_name().and_then(|name| name.to_str()) else {
                    return Err(path_denied("path contains an invalid segment"));
                };
                missing.insert(0, name.to_owned());
                current = parent.to_path_buf();
            }
            Err(error) => return Err(map_io_error(error, ErrorKind::Unavailable)),
        }
    }
}

pub(crate) fn map_io_error(error: io::Error, fallback: ErrorKind) -> FileError {
    if is_cross_device(&error) {
        return FileError::new(ErrorKind::Unavailable, "cross-device move is not supported");
    }
    match error.kind() {
        io::ErrorKind::NotFound => FileError::new(ErrorKind::NotFound, "file not found"),
        io::ErrorKind::PermissionDenied => {
            FileError::new(ErrorKind::AccessDenied, "file access denied")
        }
        io::ErrorKind::AlreadyExists => {
            FileError::new(ErrorKind::AlreadyExists, "path already exists")
        }
        io::ErrorKind::InvalidInput => FileError::new(ErrorKind::PathDenied, "path is not valid"),
        io::ErrorKind::NotADirectory => FileError::new(ErrorKind::NotDirectory, "not a directory"),
        io::ErrorKind::IsADirectory => FileError::new(
            ErrorKind::NotRegular,
            "only single-link regular files are supported",
        ),
        _ => FileError::new(
            fallback,
            match fallback {
                ErrorKind::ReadFailed => "file read failed",
                ErrorKind::WriteFailed => "file write failed",
                _ => "file operation is unavailable",
            },
        ),
    }
}

fn is_cross_device(error: &io::Error) -> bool {
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(18)
    }
    #[cfg(windows)]
    {
        error.raw_os_error() == Some(17)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = error;
        false
    }
}

pub(crate) fn join_missing(real: &Path, missing: &[String]) -> PathBuf {
    let mut path = real.to_path_buf();
    for segment in missing {
        path.push(segment);
    }
    path
}

fn join_segments(root: &Path, segments: &[String]) -> PathBuf {
    let mut path = root.to_path_buf();
    for segment in segments {
        path.push(segment);
    }
    path
}

pub(crate) fn is_contained(parent: &Path, child: &Path) -> bool {
    let mut parent_components = parent.components();
    let mut child_components = child.components();
    loop {
        match (parent_components.next(), child_components.next()) {
            (Some(left), Some(right)) => {
                if !component_eq(&left, &right) {
                    return false;
                }
            }
            (Some(_), None) => return false,
            (None, _) => return true,
        }
    }
}

pub(crate) fn path_eq(left: &Path, right: &Path) -> bool {
    let mut left_components = left.components();
    let mut right_components = right.components();
    loop {
        match (left_components.next(), right_components.next()) {
            (Some(a), Some(b)) => {
                if !component_eq(&a, &b) {
                    return false;
                }
            }
            (None, None) => return true,
            _ => return false,
        }
    }
}

fn component_eq(left: &Component<'_>, right: &Component<'_>) -> bool {
    #[cfg(windows)]
    {
        left.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

fn relative_components(root: &Path, target: &Path) -> Option<Vec<String>> {
    let root_components: Vec<Component<'_>> = root.components().collect();
    let target_components: Vec<Component<'_>> = target.components().collect();
    if target_components.len() < root_components.len()
        || !root_components
            .iter()
            .zip(target_components.iter())
            .all(|(left, right)| component_eq(left, right))
    {
        return None;
    }
    let mut out = Vec::new();
    for component in &target_components[root_components.len()..] {
        match component {
            Component::Normal(name) => out.push(name.to_str()?.to_owned()),
            _ => return None,
        }
    }
    Some(out)
}

fn to_virtual_path(root: &RootView, root_real: &Path, target: &Path) -> String {
    let parts = relative_components(root_real, target).unwrap_or_default();
    if parts.is_empty() {
        format!("/{}", root.alias)
    } else {
        format!("/{}/{}", root.alias, parts.join("/"))
    }
}

#[cfg(windows)]
pub(crate) fn normalize_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

#[cfg(not(windows))]
pub(crate) fn normalize_verbatim(path: PathBuf) -> PathBuf {
    path
}
