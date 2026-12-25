#![forbid(unsafe_code)]

//! Native process manager for the Core MCP `exec_command` and `write_stdin`
//! tools over `comgu-terminal` sessions.
//!
//! The manager binds to a live owner proof (a `ProfileLease` in production,
//! a fixture lease in tests) and fails closed without one: there is no
//! constructor that skips the owner proof, and `NativeCoreBackend` reports
//! `TOOL_UNAVAILABLE` until an [`ExecManager`] is wired.
//!
//! `exec_command` runs model-issued shell command strings through the host
//! shell (v4 parity): the default shell is PowerShell on Windows and the
//! configured POSIX shell elsewhere, an explicit `shell` is resolved or
//! refused, `cmds` are composed into one shell session, PowerShell quoting is
//! repaired and its globs/braces normalized, bare `rg` is bound to the bundled
//! ripgrep, and an explicit `apply_patch` heredoc invocation is intercepted and
//! applied through the approved-root patch engine. The working directory must
//! resolve inside one of the host-approved roots, and the terminal engine
//! receives the allowlisted environment plus the bundled-ripgrep PATH binding
//! and discovered JAVA_HOME/GOROOT. Output is drained into a bounded head/tail
//! buffer with the v4.1.7 token truncation policy, and benign non-zero exits
//! (a search that found nothing) are classified and explained in the result.
//! A yield deadline returns the numeric session id while the process is still
//! running; `write_stdin` sends input, polls output, cancels on the Ctrl-C
//! character, and answers `mode=status` with `running` / `exited` / `unknown`
//! (unknown is never evidence of exit).
//!
//! When a durable job runtime is wired, each `exec_command` session is
//! recorded as a job entry of kind `exec_command` with the command and cwd as
//! JSON payload and the exit code plus a bounded output summary as outcome.

mod apply_patch;
mod args;
mod batch;
mod command;
mod env;
mod hints;
mod jobs;
mod manager;
mod ripgrep;
mod scoped;
mod shell;
mod text;
mod toolchain;

pub use apply_patch::{InterceptParse, intercept_exec_patch, maybe_parse_apply_patch_for_exec};
pub use args::{
    ExecCommandArgs, MAX_CHARS_BYTES, MAX_COMMAND_BYTES, MAX_COMMANDS, MAX_WORKDIR_BYTES,
    WriteMode, WriteStdinArgs, is_uuid, parse_exec_command_args, parse_write_stdin_args,
};
pub use batch::{CommandBatchSection, compose_command_batch, parse_command_batch_sections};
pub use command::{
    PreparedExec, ResolvedWorkdir, build_child_env, build_shell_spec, prepare_exec,
    resolve_workdir, select_shell,
};
pub use hints::{
    NormalizedCommand, benign_exit_note, bind_bundled_ripgrep, exec_recovery_hints,
    non_zero_exit_is_benign, normalize_shell_command, repair_powershell_quoting,
    status_determining_program, with_exec_notes,
};
pub use jobs::{EXEC_COMMAND_KIND, ExecJobHandler, ExecJobRecorder};
pub use manager::{
    ConfinementMode, DEFAULT_MAX_SESSIONS, DEFAULT_WRITE_YIELD_TIME_MS, DEFAULT_YIELD_TIME_MS,
    EventLog, ExecConfig, ExecManager, INTERRUPT, MAX_EMPTY_YIELD_TIME_MS, MAX_YIELD_TIME_MS,
    MIN_EMPTY_YIELD_TIME_MS, MIN_YIELD_TIME_MS, POST_EXIT_GRACE_MS, SESSION_ID_START,
};
pub use ripgrep::{locate_bundled_ripgrep, locate_ripgrep};
pub use scoped::{SCOPED_EXEC_KIND, ScopedExecOwner, ScopedExecRecorder, ScopedExecReply};
pub use shell::{
    DetectedShell, ShellType, default_user_shell, derive_exec_args, detect_shell_type, get_shell,
    get_shell_by_model_provided_path, shlex_join, shlex_quote,
};
pub use text::{
    DEFAULT_MAX_OUTPUT_TOKENS, ExecStatus, MAX_OUTPUT_TOKENS_CEILING, OUTPUT_LIMIT_BYTES,
};
pub use toolchain::{RealProbe, ToolchainProbe, ensure_dev_toolchain};

/// One model-facing tool result: the text block and its structured content.
#[derive(Clone, Debug, PartialEq)]
pub struct ExecResponse {
    pub text: String,
    pub structured: serde_json::Value,
}
