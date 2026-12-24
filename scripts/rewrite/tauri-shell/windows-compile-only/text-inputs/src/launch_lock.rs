use std::process::ExitCode;

/// This engineering build has no runnable Home window.
pub(crate) fn refuse_launch() -> ExitCode {
    eprintln!("COMGU_WINDOWS_HOME_RUNTIME_LOCKED");
    ExitCode::from(78)
}
