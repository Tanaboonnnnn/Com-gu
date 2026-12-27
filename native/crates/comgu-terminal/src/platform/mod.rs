use crate::command::TerminalSize;
use crate::session::TerminalError;
use comgu_confinement::{ConfinementError, ConfinementPolicy};
use std::ffi::OsString;
use std::path::PathBuf;

pub(crate) struct SpawnRequest {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub size: TerminalSize,
    pub confinement: Option<ConfinementPolicy>,
    pub confinement_scope: Option<PathBuf>,
}

pub(crate) fn confinement_error(error: ConfinementError) -> TerminalError {
    match error {
        ConfinementError::UnsupportedKernel | ConfinementError::UnsupportedPlatform => {
            TerminalError::ConfinementUnsupported
        }
        _ => TerminalError::ConfinementUnavailable,
    }
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::PlatformSession;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::PlatformSession;

#[cfg(not(any(windows, unix)))]
mod unsupported;
#[cfg(not(any(windows, unix)))]
pub(crate) use unsupported::PlatformSession;
