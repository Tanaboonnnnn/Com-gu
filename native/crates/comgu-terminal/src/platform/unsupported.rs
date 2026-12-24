use crate::command::TerminalSize;
use crate::platform::SpawnRequest;
use crate::session::{ExitStatus, TerminalError};
use std::io::Read;

pub(crate) struct PlatformSession;

impl PlatformSession {
    pub(crate) fn spawn(
        _request: SpawnRequest,
    ) -> Result<(Self, Box<dyn Read + Send>), TerminalError> {
        Err(TerminalError::Unsupported)
    }

    pub(crate) fn write_input(&self, _data: &[u8]) -> Result<usize, TerminalError> {
        Err(TerminalError::Unsupported)
    }

    pub(crate) fn close_input(&self) {}

    pub(crate) fn resize(&self, _size: TerminalSize) -> Result<(), TerminalError> {
        Err(TerminalError::Unsupported)
    }

    pub(crate) fn terminate_tree(&self) -> bool {
        false
    }

    pub(crate) fn wait_for_exit(&self) -> ExitStatus {
        ExitStatus::Unknown
    }

    pub(crate) fn reap(&self) {}

    pub(crate) fn close(&self) {}

    pub(crate) fn stop_reader(&self) {}
}
