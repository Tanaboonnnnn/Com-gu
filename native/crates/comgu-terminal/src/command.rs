use crate::session::TerminalError;
use comgu_confinement::ConfinementPolicy;
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};

pub const MAX_ROOTS: usize = 16;
pub const MAX_ARGS: usize = 256;
pub const MAX_ARG_BYTES: usize = 4096;
pub const MAX_TOTAL_ARG_BYTES: usize = 32 * 1024;
pub const MAX_PATH_BYTES: usize = 1024;
pub const MAX_ENV_OVERRIDES: usize = 64;
pub const MAX_ENV_KEY_BYTES: usize = 128;
/// Per-value bound for environment overrides. Windows PATH values routinely
/// exceed 4 KiB (2048 UTF-16 units) once the system, toolchain and bundled
/// tool directories are on it, so the bound leaves room for a full PATH while
/// still capping a single override.
pub const MAX_ENV_VALUE_BYTES: usize = 32 * 1024;
pub const MAX_TERMINAL_COLS: u16 = 1000;
pub const MAX_TERMINAL_ROWS: u16 = 1000;
pub const DEFAULT_TERMINAL_COLS: u16 = 80;
pub const DEFAULT_TERMINAL_ROWS: u16 = 24;

const COMMON_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "TMPDIR",
    "TEMP",
    "TMP",
    "LANG",
    "LANGUAGE",
    "TERM",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
];

const WINDOWS_ENV: &[&str] = &[
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMW6432",
];

const POSIX_ENV_PREFIXES: &[&str] = &["LC_", "XDG_"];

/// Bounded pseudo-terminal dimensions. Defaults match the v4 80x24 contract.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
}

impl Default for TerminalSize {
    fn default() -> Self {
        Self {
            cols: DEFAULT_TERMINAL_COLS,
            rows: DEFAULT_TERMINAL_ROWS,
        }
    }
}

impl TerminalSize {
    pub fn new(cols: u16, rows: u16) -> Result<Self, TerminalError> {
        if (1..=MAX_TERMINAL_COLS).contains(&cols) && (1..=MAX_TERMINAL_ROWS).contains(&rows) {
            Ok(Self { cols, rows })
        } else {
            Err(TerminalError::InvalidSize)
        }
    }
}

/// Approved roots plus the working directory inside one of them.
///
/// This is the scoped-command contract's path boundary: the engine refuses a
/// working directory outside every approved root. It is not OS filesystem
/// confinement; see the crate documentation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandScope {
    roots: Vec<PathBuf>,
    cwd: PathBuf,
}

impl CommandScope {
    pub fn new(roots: Vec<PathBuf>, cwd: PathBuf) -> Result<Self, TerminalError> {
        if roots.is_empty() || roots.len() > MAX_ROOTS {
            return Err(TerminalError::InvalidCommand);
        }
        for root in &roots {
            if !validate_absolute_path(root) {
                return Err(TerminalError::InvalidCommand);
            }
        }
        if !validate_absolute_path(&cwd) {
            return Err(TerminalError::InvalidCommand);
        }
        if !roots.iter().any(|root| path_within(root, &cwd)) {
            return Err(TerminalError::InvalidCommand);
        }
        Ok(Self { roots, cwd })
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }
}

/// Structured command: an absolute program path plus argv, a scoped working
/// directory, bounded environment overrides and a bounded PTY size.
///
/// The engine never parses a command string and never synthesizes a shell.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandSpec {
    program: PathBuf,
    args: Vec<OsString>,
    scope: CommandScope,
    env: Vec<(OsString, OsString)>,
    size: TerminalSize,
    confinement: Option<ConfinementPolicy>,
    confinement_scope: Option<PathBuf>,
}

impl CommandSpec {
    pub fn new(
        program: PathBuf,
        args: Vec<OsString>,
        scope: CommandScope,
    ) -> Result<Self, TerminalError> {
        if !validate_absolute_path(&program) || args.len() > MAX_ARGS {
            return Err(TerminalError::InvalidCommand);
        }
        let mut total = 0usize;
        for arg in &args {
            if has_nul(arg) {
                return Err(TerminalError::InvalidCommand);
            }
            let len = os_bytes_len(arg);
            if len > MAX_ARG_BYTES {
                return Err(TerminalError::InvalidCommand);
            }
            total = total.saturating_add(len);
        }
        if total > MAX_TOTAL_ARG_BYTES {
            return Err(TerminalError::InvalidCommand);
        }
        Ok(Self {
            program,
            args,
            scope,
            env: Vec::new(),
            size: TerminalSize::default(),
            confinement: None,
            confinement_scope: None,
        })
    }

    pub fn with_env(
        mut self,
        key: impl Into<OsString>,
        value: impl Into<OsString>,
    ) -> Result<Self, TerminalError> {
        if self.env.len() >= MAX_ENV_OVERRIDES {
            return Err(TerminalError::InvalidCommand);
        }
        let key = key.into();
        let value = value.into();
        validate_env_entry(&key, &value)?;
        self.env.push((key, value));
        Ok(self)
    }

    pub fn with_size(mut self, size: TerminalSize) -> Self {
        self.size = size;
        self
    }

    /// Opts this command into OS-enforced confinement. Without a policy the
    /// engine keeps its existing lifecycle-only behavior.
    pub fn with_confinement(mut self, policy: ConfinementPolicy) -> Self {
        self.confinement = Some(policy);
        self
    }

    /// Associates the confinement policy with a profile-scoped capability
    /// identity. On Windows the engine reuses the profile's stable capability
    /// SID instead of granting and revoking a fresh SID per session. Callers
    /// that pass an explicit narrower policy should leave the scope unset so
    /// its grants stay per-session.
    pub fn with_confinement_scope(mut self, scope: impl Into<PathBuf>) -> Self {
        self.confinement_scope = Some(scope.into());
        self
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    pub fn args(&self) -> &[OsString] {
        &self.args
    }

    pub fn scope(&self) -> &CommandScope {
        &self.scope
    }

    pub fn env(&self) -> &[(OsString, OsString)] {
        &self.env
    }

    pub fn size(&self) -> TerminalSize {
        self.size
    }

    pub fn confinement(&self) -> Option<&ConfinementPolicy> {
        self.confinement.as_ref()
    }

    pub fn confinement_scope(&self) -> Option<&Path> {
        self.confinement_scope.as_deref()
    }
}

/// Parent environment allowlist and deterministic child defaults.
///
/// The default is an allowlist, not a denylist: a terminal can hold arbitrary
/// provider, cloud, CI and package-manager credentials whose names the app
/// cannot predict. Callers that deliberately need a value add it through
/// [`CommandSpec::with_env`].
pub struct EnvPolicy;

impl EnvPolicy {
    pub fn inherited_from<I>(source: I, windows: bool) -> Vec<(OsString, OsString)>
    where
        I: IntoIterator<Item = (OsString, OsString)>,
    {
        let mut out = Vec::new();
        for (key, value) in source {
            let upper = key.to_string_lossy().to_ascii_uppercase();
            let allowed = COMMON_ENV.contains(&upper.as_str())
                || (windows && WINDOWS_ENV.contains(&upper.as_str()))
                || (!windows
                    && POSIX_ENV_PREFIXES
                        .iter()
                        .any(|prefix| upper.starts_with(prefix)));
            if allowed {
                out.push((key, value));
            }
        }
        out
    }

    pub fn child_environment<I>(
        parent: I,
        windows: bool,
        overrides: &[(OsString, OsString)],
    ) -> Vec<(OsString, OsString)>
    where
        I: IntoIterator<Item = (OsString, OsString)>,
    {
        let mut env = Self::inherited_from(parent, windows);
        let utf8_locale = if cfg!(target_os = "macos") {
            "en_US.UTF-8"
        } else {
            "C.UTF-8"
        };
        let defaults = [
            ("NO_COLOR", "1"),
            ("TERM", "dumb"),
            ("LANG", utf8_locale),
            ("LC_CTYPE", utf8_locale),
            ("LC_ALL", utf8_locale),
            ("COLORTERM", ""),
            ("PAGER", "cat"),
            ("GIT_PAGER", "cat"),
            ("GH_PAGER", "cat"),
        ];
        for (key, value) in defaults {
            set_env(
                &mut env,
                OsString::from(key),
                OsString::from(value),
                windows,
            );
        }
        for (key, value) in overrides {
            set_env(&mut env, key.clone(), value.clone(), windows);
        }
        env
    }
}

fn set_env(env: &mut Vec<(OsString, OsString)>, key: OsString, value: OsString, windows: bool) {
    let key_text = key.to_string_lossy().into_owned();
    let position = env.iter().position(|(existing, _)| {
        if windows {
            existing.to_string_lossy().eq_ignore_ascii_case(&key_text)
        } else {
            existing == &key
        }
    });
    match position {
        Some(index) => env[index].1 = value,
        None => env.push((key, value)),
    }
}

fn validate_env_entry(key: &OsStr, value: &OsStr) -> Result<(), TerminalError> {
    let key_text = key.to_str().ok_or(TerminalError::InvalidCommand)?;
    let bytes = key_text.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_ENV_KEY_BYTES {
        return Err(TerminalError::InvalidCommand);
    }
    if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return Err(TerminalError::InvalidCommand);
    }
    if !bytes[1..]
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
    {
        return Err(TerminalError::InvalidCommand);
    }
    if has_nul(value) || os_bytes_len(value) > MAX_ENV_VALUE_BYTES {
        return Err(TerminalError::InvalidCommand);
    }
    Ok(())
}

fn validate_absolute_path(path: &Path) -> bool {
    if path.as_os_str().is_empty()
        || has_nul(path.as_os_str())
        || os_bytes_len(path.as_os_str()) > MAX_PATH_BYTES
        || !path.is_absolute()
    {
        return false;
    }
    !path
        .components()
        .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
}

#[cfg(windows)]
fn path_within(root: &Path, cwd: &Path) -> bool {
    let root = windows_key(root);
    let cwd = windows_key(cwd);
    if cwd.len() < root.len() || !cwd[..root.len()].eq_ignore_ascii_case(&root) {
        return false;
    }
    if cwd.len() == root.len() {
        return true;
    }
    root.last() == Some(&b'\\') || cwd[root.len()] == b'\\'
}

#[cfg(windows)]
fn windows_key(path: &Path) -> Vec<u8> {
    let mut text = path.to_string_lossy().replace('/', "\\");
    while text.len() > 3 && text.ends_with('\\') {
        text.pop();
    }
    text.to_ascii_lowercase().into_bytes()
}

#[cfg(unix)]
fn path_within(root: &Path, cwd: &Path) -> bool {
    let root = unix_key(root);
    let cwd = unix_key(cwd);
    if cwd.len() < root.len() || cwd[..root.len()] != root[..] {
        return false;
    }
    if cwd.len() == root.len() {
        return true;
    }
    root.last() == Some(&b'/') || cwd[root.len()] == b'/'
}

#[cfg(unix)]
fn unix_key(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    while bytes.len() > 1 && bytes.ends_with(b"/") {
        bytes.pop();
    }
    bytes
}

#[cfg(not(any(unix, windows)))]
fn path_within(root: &Path, cwd: &Path) -> bool {
    cwd.starts_with(root)
}

#[cfg(unix)]
fn os_bytes_len(value: &OsStr) -> usize {
    use std::os::unix::ffi::OsStrExt;
    value.as_bytes().len()
}

#[cfg(windows)]
fn os_bytes_len(value: &OsStr) -> usize {
    use std::os::windows::ffi::OsStrExt;
    value.encode_wide().count() * 2
}

#[cfg(not(any(unix, windows)))]
fn os_bytes_len(value: &OsStr) -> usize {
    value.to_string_lossy().len()
}

#[cfg(unix)]
fn has_nul(value: &OsStr) -> bool {
    use std::os::unix::ffi::OsStrExt;
    value.as_bytes().contains(&0)
}

#[cfg(windows)]
fn has_nul(value: &OsStr) -> bool {
    use std::os::windows::ffi::OsStrExt;
    value.encode_wide().any(|unit| unit == 0)
}

#[cfg(not(any(unix, windows)))]
fn has_nul(value: &OsStr) -> bool {
    value.to_string_lossy().contains('\0')
}
