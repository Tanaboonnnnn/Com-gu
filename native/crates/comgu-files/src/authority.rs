//! Host-owned approved-root authority.
//!
//! The host registers canonical local folders under lowercase virtual aliases.
//! Requests only ever name virtual paths or native spellings; they never supply
//! a root. Disabling or removing a root removes it from the next snapshot, so an
//! OFF root disappears immediately from every operation.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use crate::error::{ErrorKind, FileError, invalid_root};
use crate::path::{is_contained, normalize_verbatim};

pub const RESERVED_ROOT_NAMES: [&str; 1] = ["skills"];
const MAX_ALIAS_BYTES: usize = 32;

/// True for a configured lowercase virtual root alias.
pub fn valid_alias(alias: &str) -> bool {
    if alias.is_empty() || alias.len() > MAX_ALIAS_BYTES || alias == "skills" {
        return false;
    }
    let bytes = alias.as_bytes();
    let alnum = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    alnum(bytes[0])
        && bytes
            .iter()
            .all(|byte| alnum(*byte) || matches!(byte, b'.' | b'_' | b'-'))
}

/// v4 `normaliseRootName`: lowercase slug, invalid runs to `-`, trim `-`/`.`, 32 chars.
pub fn normalise_root_name(input: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in input.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() || matches!(lower, '.' | '_' | '-')
        {
            out.push(lower);
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches(|ch| ch == '-' || ch == '.');
    let result: String = trimmed.chars().take(MAX_ALIAS_BYTES).collect();
    if result.is_empty() {
        "folder".to_owned()
    } else {
        result
    }
}

/// v4 `uniqueRootName`: derive a free alias from the folder name.
pub fn unique_root_name(folder: &Path, existing: &[String]) -> Result<String, FileError> {
    let base_name = folder
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("folder");
    let base = normalise_root_name(base_name);
    let mut taken: Vec<String> = RESERVED_ROOT_NAMES
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    taken.extend(existing.iter().map(|name| name.to_ascii_lowercase()));
    if !taken.iter().any(|name| name == &base) {
        return Ok(base);
    }
    for index in 2..1000 {
        let suffix = format!("-{index}");
        let max_base = MAX_ALIAS_BYTES.saturating_sub(suffix.len());
        let stem: String = base.chars().take(max_base).collect();
        let candidate = format!("{stem}{suffix}");
        if !taken.iter().any(|name| name == &candidate) {
            return Ok(candidate);
        }
    }
    Err(invalid_root("could not find a free root name"))
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct RootIdentity {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(windows)]
    created: std::time::SystemTime,
}

#[cfg(unix)]
pub(crate) fn root_identity(meta: &fs::Metadata) -> Option<RootIdentity> {
    use std::os::unix::fs::MetadataExt;
    Some(RootIdentity {
        dev: meta.dev(),
        ino: meta.ino(),
    })
}

#[cfg(windows)]
pub(crate) fn root_identity(meta: &fs::Metadata) -> Option<RootIdentity> {
    meta.created().ok().map(|created| RootIdentity { created })
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn root_identity(_meta: &fs::Metadata) -> Option<RootIdentity> {
    None
}

#[derive(Clone)]
pub(crate) struct RootView {
    pub(crate) alias: String,
    pub(crate) physical: PathBuf,
    pub(crate) identity: Option<RootIdentity>,
}

/// Immutable view of the enabled roots at one admission or recheck point.
#[derive(Clone)]
pub struct RootSnapshot {
    generation: u64,
    pub(crate) roots: Vec<RootView>,
}

impl RootSnapshot {
    /// Build a snapshot from local physical directories. Paths are canonicalized
    /// when available so symlinked or short-name spellings still compare equal
    /// to the live root; prefer [`ApprovedRoots`] for overlap checks.
    pub fn new(generation: u64, roots: impl IntoIterator<Item = (String, PathBuf)>) -> Self {
        Self {
            generation,
            roots: roots
                .into_iter()
                .map(|(alias, physical)| {
                    let physical = fs::canonicalize(&physical)
                        .map(normalize_verbatim)
                        .unwrap_or(physical);
                    let identity = fs::metadata(&physical)
                        .ok()
                        .and_then(|meta| root_identity(&meta));
                    RootView {
                        alias,
                        physical,
                        identity,
                    }
                })
                .collect(),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn aliases(&self) -> Vec<String> {
        self.roots.iter().map(|root| root.alias.clone()).collect()
    }

    /// Physical directory of one enabled root, for host-side adapters that
    /// need the native path (for example a terminal working directory).
    pub fn root_path(&self, alias: &str) -> Option<&Path> {
        self.roots
            .iter()
            .find(|root| root.alias.eq_ignore_ascii_case(alias))
            .map(|root| root.physical.as_path())
    }

    pub(crate) fn roots(&self) -> &[RootView] {
        &self.roots
    }

    pub(crate) fn find(&self, alias: &str) -> Option<&RootView> {
        self.roots
            .iter()
            .find(|root| root.alias.eq_ignore_ascii_case(alias))
    }

    pub(crate) fn root_names(&self) -> String {
        if self.roots.is_empty() {
            "(none approved)".to_owned()
        } else {
            self.roots
                .iter()
                .map(|root| format!("/{}", root.alias))
                .collect::<Vec<_>>()
                .join(", ")
        }
    }
}

impl fmt::Debug for RootSnapshot {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("RootSnapshot")
            .field("generation", &self.generation)
            .field("aliases", &self.aliases())
            .finish()
    }
}

/// Source of the current approved roots. Implementations must return only
/// enabled roots; the engine takes a fresh snapshot at admission, before
/// mutation and before delivery.
pub trait RootAuthority: Send + Sync {
    fn snapshot(&self) -> RootSnapshot;
}

impl<T: RootAuthority + ?Sized> RootAuthority for std::sync::Arc<T> {
    fn snapshot(&self) -> RootSnapshot {
        (**self).snapshot()
    }
}

impl RootAuthority for RootSnapshot {
    fn snapshot(&self) -> RootSnapshot {
        self.clone()
    }
}

struct RootEntry {
    alias: String,
    physical: PathBuf,
    identity: Option<RootIdentity>,
    enabled: bool,
}

struct RootsState {
    generation: u64,
    roots: Vec<RootEntry>,
}

/// Mutable host-side registry of approved roots.
pub struct ApprovedRoots {
    inner: RwLock<RootsState>,
}

impl Default for ApprovedRoots {
    fn default() -> Self {
        Self::new()
    }
}

impl ApprovedRoots {
    pub fn new() -> Self {
        Self {
            inner: RwLock::new(RootsState {
                generation: 0,
                roots: Vec::new(),
            }),
        }
    }

    /// Consume a validated registry and split its enabled grants without
    /// resolving any path or observing filesystem identity a second time.
    /// Each returned authority can see only its original, already-pinned root.
    pub fn into_individual(self) -> Result<Vec<(String, Self)>, FileError> {
        let state = self
            .inner
            .into_inner()
            .map_err(|_| FileError::new(ErrorKind::Unavailable, "root authority is unavailable"))?;
        let generation = state.generation;
        Ok(state
            .roots
            .into_iter()
            .filter(|root| root.enabled)
            .map(|root| {
                (
                    root.alias.clone(),
                    Self {
                        inner: RwLock::new(RootsState {
                            generation,
                            roots: vec![root],
                        }),
                    },
                )
            })
            .collect())
    }

    /// Register one canonical local folder under a validated lowercase alias.
    /// Rejects relative, UNC, non-directory, filesystem-root and overlapping
    /// folders, matching v4 `validateNewRoot`.
    pub fn add_root(&self, alias: &str, folder: &Path) -> Result<(), FileError> {
        if !valid_alias(alias) {
            return Err(invalid_root("invalid approved root alias"));
        }
        if !folder.is_absolute() {
            return Err(invalid_root("approved folder path must be absolute"));
        }
        #[cfg(windows)]
        {
            if folder.to_string_lossy().starts_with(r"\\") {
                return Err(invalid_root("network (UNC) paths are not supported"));
            }
        }
        let canonical = fs::canonicalize(folder)
            .map_err(|_| invalid_root("approved folder is not available"))?;
        let canonical = normalize_verbatim(canonical);
        let meta = fs::metadata(&canonical)
            .map_err(|_| invalid_root("approved folder is not available"))?;
        if !meta.is_dir() {
            return Err(invalid_root("approved folder is not a directory"));
        }
        if is_filesystem_root(&canonical) {
            return Err(invalid_root(
                "approving an entire filesystem root is not allowed",
            ));
        }
        let mut state = self
            .inner
            .write()
            .map_err(|_| FileError::new(ErrorKind::Unavailable, "root authority is unavailable"))?;
        if state
            .roots
            .iter()
            .any(|root| root.alias.eq_ignore_ascii_case(alias))
        {
            return Err(invalid_root("root alias already exists"));
        }
        for existing in &state.roots {
            if is_contained(&existing.physical, &canonical)
                || is_contained(&canonical, &existing.physical)
            {
                return Err(invalid_root("folder overlaps an existing approved root"));
            }
        }
        state.roots.push(RootEntry {
            alias: alias.to_owned(),
            physical: canonical,
            identity: root_identity(&meta),
            enabled: true,
        });
        state.generation = state.generation.wrapping_add(1);
        Ok(())
    }

    /// Remove a root entirely. Returns true when an entry was removed.
    pub fn remove_root(&self, alias: &str) -> bool {
        let Ok(mut state) = self.inner.write() else {
            return false;
        };
        let before = state.roots.len();
        state
            .roots
            .retain(|root| !root.alias.eq_ignore_ascii_case(alias));
        let removed = state.roots.len() != before;
        if removed {
            state.generation = state.generation.wrapping_add(1);
        }
        removed
    }

    /// Toggle a root. A disabled root is absent from every later snapshot.
    pub fn set_enabled(&self, alias: &str, enabled: bool) -> bool {
        let Ok(mut state) = self.inner.write() else {
            return false;
        };
        let Some(root) = state
            .roots
            .iter_mut()
            .find(|root| root.alias.eq_ignore_ascii_case(alias))
        else {
            return false;
        };
        if root.enabled != enabled {
            root.enabled = enabled;
            state.generation = state.generation.wrapping_add(1);
        }
        true
    }

    pub fn is_enabled(&self, alias: &str) -> bool {
        let Ok(state) = self.inner.read() else {
            return false;
        };
        state
            .roots
            .iter()
            .any(|root| root.enabled && root.alias.eq_ignore_ascii_case(alias))
    }

    /// Enabled aliases in registration order.
    pub fn aliases(&self) -> Vec<String> {
        let Ok(state) = self.inner.read() else {
            return Vec::new();
        };
        state
            .roots
            .iter()
            .filter(|root| root.enabled)
            .map(|root| root.alias.clone())
            .collect()
    }
}

impl fmt::Debug for ApprovedRoots {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ApprovedRoots")
            .field("aliases", &self.aliases())
            .finish()
    }
}

impl RootAuthority for ApprovedRoots {
    fn snapshot(&self) -> RootSnapshot {
        let Ok(state) = self.inner.read() else {
            return RootSnapshot {
                generation: 0,
                roots: Vec::new(),
            };
        };
        RootSnapshot {
            generation: state.generation,
            roots: state
                .roots
                .iter()
                .filter(|root| root.enabled)
                .map(|root| RootView {
                    alias: root.alias.clone(),
                    physical: root.physical.clone(),
                    identity: root.identity.clone(),
                })
                .collect(),
        }
    }
}

fn is_filesystem_root(path: &Path) -> bool {
    #[cfg(windows)]
    {
        path.parent().is_none()
    }
    #[cfg(not(windows))]
    {
        path == Path::new("/")
    }
}
