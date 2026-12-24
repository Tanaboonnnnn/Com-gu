#![forbid(unsafe_code)]

//! Native process manager for the Core MCP `exec_command` and `write_stdin`
//! tools over `comgu-terminal` sessions.
//!
//! The manager binds to a live owner proof (a `ProfileLease` in production,
//! a fixture lease in tests) and fails closed without one: there is no
//! constructor that skips the owner proof, and `NativeCoreBackend` reports
//! `TOOL_UNAVAILABLE` until an [`ExecManager`] is wired.
//!
//! Commands follow the scoped-command contract: an absolute program plus
//! bounded argv tokens (no shell parsing, no expansion), a working directory
//! contained in the host-approved roots, and the terminal engine's allowlisted
//! environment. Output is drained into a bounded head/tail buffer with the
//! v4.1.7 token truncation policy. A yield deadline returns the numeric
//! session id while the process is still running; `write_stdin` sends input,
//! polls output, cancels on the Ctrl-C character, and answers `mode=status`
//! with `running` / `exited` / `unknown` (unknown is never evidence of exit).
//!
//! When a durable job runtime is wired, each `exec_command` session is
//! recorded as a job entry of kind `exec_command` with the command and cwd as
//! JSON payload and the exit code plus a bounded output summary as outcome.

mod args;
mod command;
mod jobs;
mod manager;
mod text;

pub use args::{
    ExecCommandArgs, MAX_CHARS_BYTES, MAX_COMMAND_BYTES, MAX_COMMANDS, MAX_WORKDIR_BYTES,
    WriteMode, WriteStdinArgs, is_uuid, parse_exec_command_args, parse_write_stdin_args,
};
pub use command::{
    MAX_COMMAND_LINE_BYTES, ParsedCommand, ResolvedWorkdir, build_spec, parse_command_line,
    resolve_workdir,
};
pub use jobs::{EXEC_COMMAND_KIND, ExecJobHandler, ExecJobRecorder};
pub use manager::{
    ConfinementMode, DEFAULT_MAX_SESSIONS, DEFAULT_WRITE_YIELD_TIME_MS, DEFAULT_YIELD_TIME_MS,
    EventLog, ExecConfig, ExecManager, INTERRUPT, MAX_EMPTY_YIELD_TIME_MS, MAX_YIELD_TIME_MS,
    MIN_EMPTY_YIELD_TIME_MS, MIN_YIELD_TIME_MS, POST_EXIT_GRACE_MS, SESSION_ID_START,
};
pub use text::{
    DEFAULT_MAX_OUTPUT_TOKENS, ExecStatus, MAX_OUTPUT_TOKENS_CEILING, OUTPUT_LIMIT_BYTES,
};

/// One model-facing tool result: the text block and its structured content.
#[derive(Clone, Debug, PartialEq)]
pub struct ExecResponse {
    pub text: String,
    pub structured: serde_json::Value,
}
