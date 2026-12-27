//! Process manager over `comgu-terminal` sessions.
//!
//! Each `exec_command` call allocates one numeric session id, starts a
//! terminal session (or a sequential batch of them for `cmds`) and a drainer
//! thread that moves output into a bounded head/tail buffer and records the
//! final exit status. The call waits until the process exits or the yield
//! deadline passes; a still-running session is returned by numeric id and
//! continued through `write_stdin`.
//!
//! By default every session is OS-confined with a policy derived from the
//! resolved working directory's approved roots and the command's program
//! ([`ConfinementPolicy::for_exec_session`]). When the platform mechanism is
//! unavailable both default and explicit policies refuse the spawn.

use crate::ExecResponse;
use crate::apply_patch::{
    InterceptParse, intercept_exec_patch_authorized, maybe_parse_apply_patch_for_exec,
};
use crate::args::{WriteMode, parse_exec_command_args, parse_write_stdin_args};
use crate::batch::parse_command_batch_sections;
use crate::command::{
    build_child_env, build_shell_spec, prepare_exec, resolve_workdir, select_shell,
};
use crate::hints::{
    benign_exit_note, exec_recovery_hints, non_zero_exit_is_benign, with_exec_notes,
};
use crate::jobs::{EXEC_COMMAND_KIND, ExecJobRecorder};
use crate::text::{
    ExecOutput, ExecStatus, HeadTailBuffer, OUTPUT_LIMIT_BYTES, approx_tokens_from_byte_count,
    status_response,
};
use comgu_confinement::ConfinementPolicy;
use comgu_files::{ApprovedRoots, OWNER_AUTHORITY_REVOKED, OwnerAuthority, RootAuthority};
use comgu_jobs::model::MAX_TIMEOUT_MS;
use comgu_jobs::{EffectClass, JobCompletion, JobRuntime, SubmitRequest};
use comgu_profile::ProfileLease;
use comgu_terminal::{
    CancelOutcome, CommandSpec, ExitStatus, Limits, OutputCursor, OwnerProof, SessionId,
    SessionOwner, SessionStatus, TerminalEngine, TerminalError,
};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const DEFAULT_YIELD_TIME_MS: u64 = 10_000;
pub const MIN_YIELD_TIME_MS: u64 = 250;
pub const MAX_YIELD_TIME_MS: u64 = 30_000;
pub const DEFAULT_WRITE_YIELD_TIME_MS: u64 = 250;
pub const MIN_EMPTY_YIELD_TIME_MS: u64 = 5_000;
pub const MAX_EMPTY_YIELD_TIME_MS: u64 = 300_000;
pub const DEFAULT_MAX_SESSIONS: usize = 64;
pub const POST_EXIT_GRACE_MS: u64 = 50;
pub const SESSION_ID_START: u32 = 1000;
pub const INTERRUPT: &str = "\u{3}";
const JOB_SUMMARY_BYTES: usize = 2048;
const JOB_DETAIL_BYTES: usize = 4096;
const DRAIN_CHUNK_BYTES: usize = 64 * 1024;

/// How `exec_command` sessions are confined.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConfinementMode {
    /// Default: confine each session with a policy derived from the resolved
    /// working directory's approved roots and the command's program. When the
    /// OS mechanism is unavailable the command is refused.
    Default,
    /// Confine every session with this explicit policy. A preparation failure
    /// refuses the spawn (fail closed, no unconfined fallback).
    Policy(ConfinementPolicy),
    /// Explicitly disable OS confinement; responses report
    /// `confinement: "disabled"` with a warning.
    Disabled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecConfig {
    pub max_sessions: usize,
    pub output_limit: usize,
    pub post_exit_grace_ms: u64,
    pub confinement: ConfinementMode,
    pub confinement_scope: Option<PathBuf>,
}

impl Default for ExecConfig {
    fn default() -> Self {
        Self {
            max_sessions: DEFAULT_MAX_SESSIONS,
            output_limit: OUTPUT_LIMIT_BYTES,
            post_exit_grace_ms: POST_EXIT_GRACE_MS,
            confinement: ConfinementMode::Default,
            confinement_scope: None,
        }
    }
}

impl ExecConfig {
    /// Confines every `exec_command` session with an explicit policy. The
    /// policy must be enforceable: a preparation failure refuses the spawn.
    pub fn with_confinement(mut self, policy: ConfinementPolicy) -> Self {
        self.confinement = ConfinementMode::Policy(policy);
        self
    }

    /// Associates the default confinement policy with a profile-scoped
    /// capability identity. On Windows the profile's stable capability SID is
    /// granted once per write root and reused across sessions instead of being
    /// granted and revoked per session. Explicit `with_confinement` policies
    /// keep the per-session capability SID so a narrower policy is not widened
    /// by grants shared across sessions.
    pub fn with_confinement_scope(mut self, scope: impl Into<PathBuf>) -> Self {
        self.confinement_scope = Some(scope.into());
        self
    }

    /// Explicitly disables OS confinement for `exec_command` sessions.
    pub fn without_confinement(mut self) -> Self {
        self.confinement = ConfinementMode::Disabled;
        self
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ConfinementStatus {
    Enforced,
    Disabled,
}

impl ConfinementStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Enforced => "enforced",
            Self::Disabled => "disabled",
        }
    }

    fn warning(self) -> Option<&'static str> {
        match self {
            Self::Enforced => None,
            Self::Disabled => Some("Confinement: disabled; the command ran unconfined."),
        }
    }
}

struct CommandPlan {
    spec: CommandSpec,
    status: ConfinementStatus,
}

struct JobRuntimeHandle {
    runtime: Arc<JobRuntime>,
    recorder: Arc<ExecJobRecorder>,
}

struct SessionTable {
    entries: HashMap<u32, Arc<SessionEntry>>,
    next_id: u32,
}

struct SessionEntry {
    id: u32,
    status_handle: String,
    terminal_handle: String,
    scoped_job_id: Option<String>,
    input_receipts: Mutex<HashMap<[u8; 32], [u8; 32]>>,
    shared: Arc<SessionShared>,
}

struct SessionShared {
    activity_filter: comgu_jobs::presentation::ActivityFilter,
    suppress_activity: AtomicBool,
    state: Mutex<SessionState>,
    changed: Condvar,
    output_limit: usize,
}

struct SessionState {
    output: HeadTailBuffer,
    status: ExecStatus,
    current: Option<SessionId>,
    cancel_requested: bool,
    last_used: Instant,
    job: Option<JobSlot>,
    scoped_summary: Option<HeadTailBuffer>,
    scoped_recorded: bool,
    confinement: ConfinementStatus,
}

struct JobSlot {
    job_id: String,
    summary: HeadTailBuffer,
}

// Head/tail reservoirs are bounded by the caller. ConPTY emits a small
// vocabulary of presentation controls around completely ordinary text. Drop
// those controls rather than persisting/emitting them or suppressing a whole
// harmless receipt. Unknown/incomplete sequences, OSC links and clipboard
// operations are never interpreted or returned.
fn terminal_text<'a>(
    raw: &'a str,
    filter: &comgu_jobs::presentation::ActivityFilter,
) -> Option<std::borrow::Cow<'a, str>> {
    use std::borrow::Cow;
    if !raw.contains('\x1b') {
        return Some(Cow::Borrowed(raw));
    }
    if filter.matches_configured(raw) {
        return None;
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((before, tail)) = rest.split_once('\x1b') {
        out.push_str(before);
        if let Some(csi) = tail.strip_prefix('[') {
            let bytes = csi.as_bytes();
            let end = bytes
                .iter()
                .take(65)
                .position(|b| (0x40..=0x7e).contains(b))?;
            let args = &bytes[..end];
            let allowed = match bytes[end] {
                b'm' | b'H' | b'f' | b'J' | b'K' | b'A' | b'B' | b'C' | b'D' | b'G' | b'X'
                | b'd' => args
                    .iter()
                    .all(|b| b.is_ascii_digit() || *b == b';' || *b == b':'),
                // ConPTY's VtIo::StartIfNeeded emits DA, DECFocus and W32IM;
                // inherit-cursor and visibility can also emit DSR/XTWINOPS.
                // Drop only these exact forms; never answer a terminal query
                // or treat it as a request to operate on an actual window.
                b'c' => args.is_empty(),
                b'n' => args == b"6",
                b't' => args == b"1" || args == b"2",
                b'h' | b'l' => [
                    b"?25".as_slice(),
                    b"?1004",
                    b"?12",
                    b"?7",
                    b"?1",
                    b"?1049",
                    b"?2004",
                    b"?9001",
                ]
                .contains(&args),
                _ => false,
            };
            if !allowed {
                return None;
            }
            rest = csi.get(end + 1..)?;
        } else {
            let title = tail
                .strip_prefix("]0;")
                .or_else(|| tail.strip_prefix("]2;"))?;
            let end = title
                .as_bytes()
                .iter()
                .take(1025)
                .position(|b| *b == 7 || *b == 27)?;
            let label = title.get(..end)?;
            if label.chars().any(char::is_control)
                || filter.display(label) == comgu_jobs::presentation::REDACTED
            {
                return None;
            }
            let stop = title.get(end..)?;
            rest = stop
                .strip_prefix('\x07')
                .or_else(|| stop.strip_prefix("\x1b\\"))?;
        }
    }
    out.push_str(rest);
    Some(Cow::Owned(out))
}

fn safe_summary(
    filter: &comgu_jobs::presentation::ActivityFilter,
    buffer: &HeadTailBuffer,
    suppressed: bool,
    live: bool,
) -> String {
    if suppressed {
        return comgu_jobs::presentation::REDACTED.into();
    }
    if buffer.omitted_bytes() != 0 {
        // Never expose the fragments on either side of a missing secret
        // marker; the number omitted is real, not reconstructed output.
        return format!(
            "[{} bytes omitted; retained fragments withheld]",
            buffer.omitted_bytes()
        );
    }
    let bytes = buffer.to_bytes_with_omission_marker();
    let raw = String::from_utf8_lossy(&bytes);
    let Some(text) = terminal_text(&raw, filter) else {
        return comgu_jobs::presentation::REDACTED.into();
    };
    // Recheck after normalization: a sensitive value split by color changes
    // must be recognized as the same value.
    if filter.display(&text) == comgu_jobs::presentation::REDACTED {
        return comgu_jobs::presentation::REDACTED.into();
    }
    let visible = if live {
        text.rfind('\n').map_or("", |end| &text[..=end])
    } else {
        &text
    };
    comgu_jobs::presentation::display(visible).into_owned()
}

impl comgu_jobs::activity::OutputObserver for SessionShared {
    fn snapshot(&self) -> Option<(String, bool)> {
        let state = self.state.try_lock().ok()?;
        let summary = state
            .job
            .as_ref()
            .map(|j| &j.summary)
            .or(state.scoped_summary.as_ref())?;
        Some((
            safe_summary(
                &self.activity_filter,
                summary,
                self.suppress_activity.load(Ordering::Acquire),
                matches!(state.status, ExecStatus::Running),
            ),
            summary.omitted_bytes() != 0,
        ))
    }
}

impl SessionShared {
    fn push_output(&self, omitted: u64, data: &[u8]) {
        if omitted == 0 && data.is_empty() {
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if omitted > 0 {
            state.output.push_omitted(omitted);
        }
        state.output.push(data);
        if let Some(job) = state.job.as_mut() {
            if omitted > 0 {
                job.summary.push_omitted(omitted);
            }
            job.summary.push(data);
        }
        if let Some(summary) = state.scoped_summary.as_mut() {
            if omitted > 0 {
                summary.push_omitted(omitted);
            }
            summary.push(data);
        }
        self.changed.notify_all();
    }

    fn push_exit_marker(&self, code: Option<i32>) {
        let marker = match code {
            Some(code) => format!("\n--- exit code {code} ---\n"),
            None => "\n--- exit code unknown ---\n".to_owned(),
        };
        self.push_output(0, marker.as_bytes());
    }
}

/// Owns native terminal sessions for one live owner proof.
pub struct ExecManager {
    activity_outputs: Option<comgu_jobs::activity::OutputRegistry>,
    engine: Arc<TerminalEngine<'static>>,
    owner: SessionOwner,
    roots: Arc<ApprovedRoots>,
    config: ExecConfig,
    sessions: Mutex<SessionTable>,
    jobs: Option<JobRuntimeHandle>,
    event_log: Option<EventLog>,
    authority: Option<OwnerAuthority>,
    nonce: String,
}

pub type EventLog = Arc<dyn Fn(&str, &str) + Send + Sync>;

struct WorkerOptions {
    grace: Duration,
    recorder: Option<Arc<ExecJobRecorder>>,
    event_log: Option<EventLog>,
    authority: Option<OwnerAuthority>,
}

// The same in-process claim serializes current owner edits and admitting a
// new process or terminal input. Never hold this across yield/output wait or
// call into the patch interceptor while already holding it.
fn claim_owner_effect(
    authority: Option<&OwnerAuthority>,
) -> Result<Option<std::sync::MutexGuard<'static, ()>>, String> {
    let Some(authority) = authority else {
        return Ok(None);
    };
    if !authority() {
        return Err(OWNER_AUTHORITY_REVOKED.to_owned());
    }
    let claim = comgu_files::claim_mutation().ok_or_else(|| OWNER_AUTHORITY_REVOKED.to_owned())?;
    if !authority() {
        return Err(OWNER_AUTHORITY_REVOKED.to_owned());
    }
    Ok(Some(claim))
}

impl ExecManager {
    /// Production constructor: binds the manager to a live profile lease.
    ///
    /// The lease is retained for the process lifetime because the terminal
    /// engine borrows it for `'static`; the operating system releases the
    /// profile lock when the process exits.
    pub fn from_profile_lease(
        roots: Arc<ApprovedRoots>,
        lease: ProfileLease,
        config: ExecConfig,
    ) -> Result<Self, String> {
        let lease: &'static ProfileLease = Box::leak(Box::new(lease));
        Self::from_owner_proof(roots, OwnerProof::from_profile_lease(lease), config)
    }

    /// Production constructor for an owner that shares one profile lease
    /// between several pieces and releases it on bounded shutdown.
    pub fn from_shared_profile_lease(
        roots: Arc<ApprovedRoots>,
        lease: Arc<ProfileLease>,
        config: ExecConfig,
    ) -> Result<Self, String> {
        Self::from_owner_proof(roots, OwnerProof::from_shared_profile_lease(lease), config)
    }

    /// Owner-proof seam: binds the manager to an explicit owner proof.
    ///
    /// Production code reaches this through [`ExecManager::from_profile_lease`];
    /// tests pass a fixture lease proof. There is no constructor without an
    /// owner proof.
    pub fn from_owner_proof(
        roots: Arc<ApprovedRoots>,
        proof: OwnerProof<'static>,
        config: ExecConfig,
    ) -> Result<Self, String> {
        if config.max_sessions == 0 || config.max_sessions > DEFAULT_MAX_SESSIONS {
            return Err("invalid exec configuration: max_sessions".to_owned());
        }
        if config.output_limit < 4 * 1024 || config.output_limit > 4 * 1024 * 1024 {
            return Err("invalid exec configuration: output_limit".to_owned());
        }
        if let ConfinementMode::Policy(policy) = &config.confinement
            && policy.validate().is_err()
        {
            return Err("invalid exec configuration: confinement".to_owned());
        }
        let engine = TerminalEngine::new(proof, Limits::default()).map_err(|error| {
            format!(
                "terminal engine unavailable: {}",
                describe_terminal_error(error)
            )
        })?;
        let owner = engine.register_owner("core-mcp").map_err(|error| {
            format!(
                "terminal owner registration failed: {}",
                describe_terminal_error(error)
            )
        })?;
        Ok(Self {
            engine: Arc::new(engine),
            owner,
            roots,
            config,
            sessions: Mutex::new(SessionTable {
                entries: HashMap::new(),
                next_id: SESSION_ID_START,
            }),
            jobs: None,
            activity_outputs: None,
            event_log: None,
            authority: None,
            nonce: random_hex(8),
        })
    }

    /// Records each `exec_command` session in the wired job runtime.
    pub fn with_jobs(mut self, runtime: Arc<JobRuntime>, recorder: Arc<ExecJobRecorder>) -> Self {
        self.activity_outputs = Some(runtime.activity_outputs());
        self.jobs = Some(JobRuntimeHandle { runtime, recorder });
        self
    }

    pub(crate) fn with_activity_outputs(
        mut self,
        outputs: comgu_jobs::activity::OutputRegistry,
    ) -> Self {
        self.activity_outputs = Some(outputs);
        self
    }

    /// Records lifecycle events (for example `confinement_unavailable`) in the
    /// supplied sink, such as the Core's bounded lifecycle log.
    pub fn with_event_log(mut self, log: EventLog) -> Self {
        self.event_log = Some(log);
        self
    }

    /// The Core host owns this immutable grant. Fresh authority is required
    /// for every native process admission and terminal input, including calls
    /// already waiting in a worker. Local status/cancel/close stay available
    /// for safe owner cleanup independently of the old MCP grant.
    pub fn with_owner_authority(mut self, authority: OwnerAuthority) -> Self {
        self.authority = Some(authority);
        self
    }

    fn owner_current(&self) -> bool {
        self.authority.as_ref().is_none_or(|authority| authority())
    }

    fn authority_for_call(&self, request: Option<OwnerAuthority>) -> Option<OwnerAuthority> {
        match (self.authority.clone(), request) {
            (Some(owner), Some(request)) => Some(Arc::new(move || owner() && request())),
            (owner, None) => owner,
            (None, Some(request)) => Some(request),
        }
    }

    pub fn exec_command(&self, arguments: &Value) -> Result<ExecResponse, String> {
        self.exec_command_inner(arguments, None, None)
    }

    /// Host-only scoped launcher. The job has already been durably claimed by
    /// the shared scheduler; the exact request authority is rechecked inside
    /// the native process admission claim. A manager belongs to one scope.
    pub(crate) fn exec_command_scoped(
        &self,
        arguments: &Value,
        job_id: &str,
        request: OwnerAuthority,
    ) -> Result<ExecResponse, String> {
        if self.authority.is_none()
            || self.jobs.is_some()
            || self.roots.aliases().len() != 1
            || self.config.confinement != ConfinementMode::Default
        {
            return Err("TOOL_DISABLED: scoped native command authority unavailable.".into());
        }
        self.exec_command_inner(arguments, Some(job_id), Some(request))
    }

    fn exec_command_inner(
        &self,
        arguments: &Value,
        scoped_job_id: Option<&str>,
        request: Option<OwnerAuthority>,
    ) -> Result<ExecResponse, String> {
        let args = parse_exec_command_args(arguments)?;
        let authority = self.authority_for_call(request);
        if !authority.as_ref().is_none_or(|current| current()) {
            return Err(OWNER_AUTHORITY_REVOKED.to_owned());
        }
        let workdir = resolve_workdir(&self.roots, args.workdir.as_deref())
            .map_err(|error| format!("exec_command failed: {error}"))?;
        let shell = select_shell(&args, &workdir)?;
        let prepared = prepare_exec(&args, &workdir, &shell);
        if !prepared.is_batch {
            if scoped_job_id.is_some() {
                // Scoped remote commands use the native confined process.
                // The host-side apply_patch interception is a separate,
                // differently granted file mutation, not a terminal spawn.
                if !matches!(
                    maybe_parse_apply_patch_for_exec(&prepared.argv, &workdir.physical),
                    InterceptParse::NotApplyPatch
                ) {
                    return Err(
                        "TOOL_DISABLED: use the approved file patch tool for this invocation."
                            .into(),
                    );
                }
            } else if let Some(result) = intercept_exec_patch_authorized(
                &self.roots,
                &workdir,
                &prepared.argv,
                args.max_output_tokens,
                &|| self.owner_current(),
            ) {
                return result;
            }
        }
        let env = build_child_env();
        let confinement_scope = if self.config.confinement == ConfinementMode::Default {
            self.config.confinement_scope.as_ref()
        } else {
            None
        };
        let mut spec = build_shell_spec(&prepared.spawn_argv, &workdir, &env)
            .map_err(|error| format!("exec_command failed: {error}"))?;
        if let Some(scope) = confinement_scope {
            spec = spec.with_confinement_scope(scope.clone());
        }
        let program = spec.program().to_path_buf();
        let plan = plan_command(spec, &self.config.confinement, &workdir.roots, &program)
            .map_err(|error| format!("exec_command failed: {error}"))?;
        if let Some(scope) = confinement_scope
            && let Some(policy) = plan.spec.confinement()
        {
            if !authority.as_ref().is_none_or(|current| current()) {
                return Err(OWNER_AUTHORITY_REVOKED.to_owned());
            }
            let snapshot = self.roots.snapshot();
            let approved: Vec<PathBuf> = snapshot
                .aliases()
                .iter()
                .filter_map(|alias| snapshot.root_path(alias).map(Path::to_path_buf))
                .collect();
            if comgu_confinement::reconcile_write_roots(scope, &approved, policy.write_roots())
                .is_err()
            {
                log_confinement_unavailable(self.event_log.as_ref());
                return Err(
                    "exec_command failed: the confinement policy could not be enforced".to_owned(),
                );
            }
        }
        let yield_ms = clamp_exec_yield(args.yield_time_ms);
        let start = Instant::now();
        let entry = self.start_session(
            vec![plan],
            prepared.display_command.clone(),
            workdir.display,
            authority.as_ref(),
            scoped_job_id,
        )?;
        let deadline = start + Duration::from_millis(yield_ms);
        wait_until(entry.shared.as_ref(), deadline, false);
        let (status, collected, confinement) = drain_session(entry.shared.as_ref());
        let wall_ms = start.elapsed().as_millis() as u64;
        let running = matches!(status, ExecStatus::Running);
        let exit_code = match status {
            ExecStatus::Exited(code) => code,
            _ => None,
        };
        let output = ExecOutput {
            chunk_id: generate_chunk_id(),
            wall_time_ms: wall_ms,
            raw_output: collected.to_bytes_with_omission_marker(),
            max_output_tokens: args.max_output_tokens,
            process_id: if running { Some(entry.id) } else { None },
            status_handle: if running {
                Some(entry.status_handle.clone())
            } else {
                None
            },
            terminal_handle: if running {
                Some(entry.terminal_handle.clone())
            } else {
                None
            },
            exit_code,
            original_token_count: approx_tokens_from_byte_count(collected.total_bytes() as usize),
            output_omitted_bytes: collected.omitted_bytes(),
        };
        let response_text = output.response_text();
        let batch_sections = if prepared.is_batch && !running {
            parse_command_batch_sections(&response_text)
        } else {
            Vec::new()
        };
        let benign = if running {
            false
        } else if prepared.is_batch {
            let non_zero: Vec<_> = batch_sections
                .iter()
                .filter(|section| section.exit_code != 0)
                .collect();
            batch_sections.len() == prepared.raw_commands.len()
                && !non_zero.is_empty()
                && non_zero.iter().all(|section| {
                    let command = prepared
                        .bound_commands
                        .get(section.index.saturating_sub(1))
                        .map(String::as_str)
                        .unwrap_or("");
                    non_zero_exit_is_benign(command, Some(section.exit_code), &section.text)
                })
        } else {
            non_zero_exit_is_benign(&prepared.bound_command, exit_code, &response_text)
        };
        let mut notes = prepared.notes.clone();
        if benign {
            if prepared.is_batch {
                for section in batch_sections
                    .iter()
                    .filter(|section| section.exit_code != 0)
                {
                    let command = prepared
                        .bound_commands
                        .get(section.index.saturating_sub(1))
                        .map(String::as_str)
                        .unwrap_or("");
                    notes.push(format!(
                        "Command {}: {}",
                        section.index,
                        benign_exit_note(command, shell.shell_type)
                    ));
                }
            } else {
                notes.push(benign_exit_note(&prepared.bound_command, shell.shell_type));
            }
        }
        notes.extend(exec_recovery_hints(
            &prepared.raw_commands.join("\n"),
            &response_text,
            shell.shell_type,
        ));
        let text = with_exec_notes(&response_text, &notes);
        let result = attach_confinement(
            ExecResponse {
                text,
                structured: output.structured(),
            },
            confinement,
        );
        Ok(with_scoped_job(result, scoped_job_id))
    }

    pub fn write_stdin(&self, arguments: &Value) -> Result<ExecResponse, String> {
        self.write_stdin_inner(arguments, None, None, None)
    }

    pub(crate) fn write_stdin_scoped(
        &self,
        arguments: &Value,
        job_id: &str,
        request: OwnerAuthority,
        input: Option<([u8; 32], [u8; 32])>,
    ) -> Result<ExecResponse, String> {
        self.write_stdin_inner(arguments, Some(job_id), Some(request), input)
    }

    fn write_stdin_inner(
        &self,
        arguments: &Value,
        scoped_job_id: Option<&str>,
        request: Option<OwnerAuthority>,
        input: Option<([u8; 32], [u8; 32])>,
    ) -> Result<ExecResponse, String> {
        let args = parse_write_stdin_args(arguments)?;
        let authority = self.authority_for_call(request);
        if !authority.as_ref().is_none_or(|current| current()) {
            return Err(OWNER_AUTHORITY_REVOKED.to_owned());
        }
        if let Some(job_id) = scoped_job_id
            && !self
                .lookup(args.session_id)
                .is_some_and(|entry| entry.scoped_job_id.as_deref() == Some(job_id))
        {
            return Err("write_stdin failed: session is not available for this scoped job".into());
        }
        if args.mode == WriteMode::Status {
            let (status, confinement) =
                self.status_for(args.session_id, args.status_handle.as_deref());
            let (text, mut structured) = status_response(status);
            if let Some(confinement) = confinement
                && let Some(map) = structured.as_object_mut()
            {
                map.insert(
                    "confinement".to_owned(),
                    Value::String(confinement.as_str().to_owned()),
                );
            }
            return Ok(with_scoped_job(
                ExecResponse { text, structured },
                scoped_job_id,
            ));
        }
        let entry = self
            .lookup(args.session_id)
            .ok_or_else(|| format!("write_stdin failed: unknown session id {}", args.session_id))?;
        if let Some(handle) = &args.terminal_handle
            && handle != &entry.terminal_handle
        {
            return Err(format!(
                "write_stdin failed: terminal_handle does not match session {}",
                args.session_id
            ));
        }
        let chars = args.chars.as_deref().unwrap_or("");
        let poll = chars.is_empty();
        let start = Instant::now();
        if !poll {
            let _claim = claim_owner_effect(authority.as_ref())?;
            if scoped_job_id.is_some() {
                let Some((key, digest)) = input else {
                    return Err(
                        "write_stdin failed: request_id is required for scoped terminal input"
                            .into(),
                    );
                };
                let mut receipts = entry
                    .input_receipts
                    .lock()
                    .map_err(|_| "terminal input receipt unavailable".to_owned())?;
                if let Some(previous) = receipts.get(&key) {
                    if previous != &digest {
                        return Err(
                            "write_stdin failed: request_id conflicts with a prior input".into(),
                        );
                    }
                    let status = self.status(entry.id);
                    let (_text, mut structured) = status_response(status);
                    structured["input_repeated"] = serde_json::json!(true);
                    return Ok(with_scoped_job(ExecResponse {
                        text: "This input was already attempted. Do not resend it; poll for output.".into(),
                        structured,
                    }, scoped_job_id));
                }
                if receipts.len() >= 1024 {
                    return Err("write_stdin failed: scoped input receipt capacity reached".into());
                }
                // Reserve before touching the terminal. Ambiguous sends are
                // never replayed, and live terminal handles do not survive a
                // Core restart, so the receipt is only needed for this session.
                receipts.insert(key, digest);
            }
            let interrupt = chars == INTERRUPT;
            let action = {
                let mut state = entry
                    .shared
                    .state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                state.last_used = start;
                match state.status {
                    ExecStatus::Running => {
                        if interrupt {
                            state.cancel_requested = true;
                        }
                        Some((state.current, interrupt))
                    }
                    _ => None,
                }
            };
            match action {
                Some((Some(session), true)) => {
                    let _ = self.engine.cancel(self.owner, session);
                }
                Some((Some(session), false)) => {
                    // The PTY may echo input even when a user expects no echo.
                    // Withhold this session's Activity capture before delivering
                    // any input; the genuine exec/write_stdin response is unchanged.
                    entry
                        .shared
                        .suppress_activity
                        .store(true, Ordering::Release);
                    match self
                        .engine
                        .send_input(self.owner, session, chars.as_bytes())
                    {
                        Ok(_) => {}
                        Err(TerminalError::InputClosed) => {}
                        Err(error) => {
                            return Err(format!(
                                "write_stdin failed: {}",
                                describe_terminal_error(error)
                            ));
                        }
                    }
                }
                Some((None, _)) => {
                    return Err(format!(
                        "write_stdin failed: session {} is between commands and cannot accept input",
                        args.session_id
                    ));
                }
                None => {}
            }
        }
        let yield_ms = if poll {
            clamp_empty_yield(args.yield_time_ms)
        } else {
            clamp_write_yield(args.yield_time_ms)
        };
        let deadline = start + Duration::from_millis(yield_ms);
        wait_until(entry.shared.as_ref(), deadline, poll);
        let (status, collected, confinement) = drain_session(entry.shared.as_ref());
        let wall_ms = start.elapsed().as_millis() as u64;
        let running = matches!(status, ExecStatus::Running);
        let output = ExecOutput {
            chunk_id: generate_chunk_id(),
            wall_time_ms: wall_ms,
            raw_output: collected.to_bytes_with_omission_marker(),
            max_output_tokens: args.max_output_tokens,
            process_id: if running { Some(entry.id) } else { None },
            status_handle: None,
            terminal_handle: None,
            exit_code: match status {
                ExecStatus::Exited(code) => code,
                _ => None,
            },
            original_token_count: approx_tokens_from_byte_count(collected.total_bytes() as usize),
            output_omitted_bytes: collected.omitted_bytes(),
        };
        Ok(with_scoped_job(
            attach_confinement(
                ExecResponse {
                    text: output.response_text(),
                    structured: output.structured(),
                },
                confinement,
            ),
            scoped_job_id,
        ))
    }

    pub(crate) fn scoped_session_id(&self, job_id: &str) -> Option<u32> {
        let table = self.sessions.lock().ok()?;
        table
            .entries
            .values()
            .find(|entry| entry.scoped_job_id.as_deref() == Some(job_id))
            .map(|entry| entry.id)
    }

    pub(crate) fn scoped_job_id(&self, session_id: u32) -> Option<String> {
        self.lookup(i64::from(session_id))?.scoped_job_id.clone()
    }

    /// Only for an already-authorized caller's live scoped job receipt. This
    /// view never leaves the existing in-memory session, is never used for
    /// Activity/persistence, and is unavailable after eviction, restart or
    /// loss of the owner. Retains the same bounds and credential screening.
    pub(crate) fn scoped_caller_detail(&self, job_id: &str) -> Option<String> {
        let session = self.scoped_session_id(job_id)?;
        let entry = self.lookup(i64::from(session))?;
        if entry.scoped_job_id.as_deref() != Some(job_id) {
            return None;
        }
        let state = entry.shared.state.lock().ok()?;
        if !state.scoped_recorded || !matches!(state.status, ExecStatus::Exited(_)) {
            return None;
        }
        let summary = safe_summary(
            &entry.shared.activity_filter,
            state.scoped_summary.as_ref()?,
            false,
            false,
        );
        Some(completion_detail(state.status, &summary))
    }

    pub(crate) fn scoped_completion(
        &self,
        job_id: &str,
        status: ExecStatus,
        cancelled: bool,
    ) -> JobCompletion {
        let Some(entry) = self
            .scoped_session_id(job_id)
            .and_then(|id| self.lookup(i64::from(id)))
        else {
            return JobCompletion::failed(
                "exit:unknown",
                "native terminal receipt unavailable; no automatic retry",
            );
        };
        let mut state = entry.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let summary = state
            .scoped_summary
            .as_ref()
            .map(|buffer| {
                safe_summary(
                    &entry.shared.activity_filter,
                    buffer,
                    entry.shared.suppress_activity.load(Ordering::Acquire),
                    false,
                )
            })
            .unwrap_or_default();
        state.scoped_recorded = true;
        job_completion(status, cancelled || state.cancel_requested, &summary)
    }

    pub(crate) fn scoped_handle_matches(&self, session: u32, status: bool, handle: &str) -> bool {
        self.lookup(i64::from(session)).is_some_and(|entry| {
            handle
                == if status {
                    &entry.status_handle
                } else {
                    &entry.terminal_handle
                }
        })
    }

    /// Non-draining status snapshot for one numeric session id.
    pub fn status(&self, session_id: u32) -> ExecStatus {
        match self.lookup(i64::from(session_id)) {
            Some(entry) => {
                entry
                    .shared
                    .state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .status
            }
            None => ExecStatus::Unknown,
        }
    }

    /// Requests termination of the session's owned process tree.
    pub fn cancel(&self, session_id: u32) -> Result<CancelOutcome, String> {
        let entry = self
            .lookup(i64::from(session_id))
            .ok_or_else(|| format!("unknown session id {session_id}"))?;
        let (current, status) = {
            let mut state = entry
                .shared
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            state.cancel_requested = true;
            (state.current, state.status)
        };
        match status {
            ExecStatus::Running => {
                let Some(session) = current else {
                    return Ok(CancelOutcome::Unconfirmed);
                };
                self.engine
                    .cancel(self.owner, session)
                    .map_err(|error| describe_terminal_error(error).to_owned())
            }
            ExecStatus::Exited(Some(code)) => {
                Ok(CancelOutcome::AlreadyExited(ExitStatus::Exited(code)))
            }
            ExecStatus::Exited(None) => Ok(CancelOutcome::AlreadyExited(ExitStatus::Unknown)),
            ExecStatus::Unknown => Ok(CancelOutcome::Unconfirmed),
        }
    }

    /// Terminates and retires one session. Later status queries are unknown.
    pub fn close(&self, session_id: u32) -> Result<(), String> {
        let entry = {
            let mut table = self
                .sessions
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            table.entries.remove(&session_id)
        };
        let Some(entry) = entry else {
            return Err(format!("unknown session id {session_id}"));
        };
        let current = {
            let mut state = entry
                .shared
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            state.cancel_requested = true;
            state.current.take()
        };
        if let Some(session) = current {
            let _ = self.engine.close_session(self.owner, session);
        }
        Ok(())
    }

    /// Terminates every session and retires every numeric id.
    pub fn shutdown(&self) {
        let entries: Vec<Arc<SessionEntry>> = {
            let mut table = self
                .sessions
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            table.entries.drain().map(|(_, entry)| entry).collect()
        };
        for entry in entries {
            let current = {
                let mut state = entry
                    .shared
                    .state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                state.cancel_requested = true;
                state.current.take()
            };
            if let Some(session) = current {
                let _ = self.engine.cancel(self.owner, session);
            }
        }
        self.engine.shutdown();
    }

    fn lookup(&self, session_id: i64) -> Option<Arc<SessionEntry>> {
        let id = u32::try_from(session_id).ok()?;
        let table = self
            .sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        table.entries.get(&id).cloned()
    }

    fn status_for(
        &self,
        session_id: i64,
        status_handle: Option<&str>,
    ) -> (ExecStatus, Option<ConfinementStatus>) {
        let Some(entry) = self.lookup(session_id) else {
            return (ExecStatus::Unknown, None);
        };
        let Some(handle) = status_handle else {
            return (ExecStatus::Unknown, None);
        };
        if handle != entry.status_handle {
            return (ExecStatus::Unknown, None);
        }
        let state = entry
            .shared
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        (state.status, Some(state.confinement))
    }

    fn start_session(
        &self,
        plans: Vec<CommandPlan>,
        display_command: String,
        display_cwd: String,
        authority: Option<&OwnerAuthority>,
        scoped_job_id: Option<&str>,
    ) -> Result<Arc<SessionEntry>, String> {
        let id = {
            let mut table = self
                .sessions
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            self.evict_if_needed(&mut table)?;
            let id = table.next_id;
            table.next_id = table.next_id.wrapping_add(1).max(SESSION_ID_START);
            id
        };
        let first_plan = &plans[0];
        let claim = claim_owner_effect(authority)?;
        let (first_session, first_status) = create_planned(first_plan, |spec| {
            self.engine.create_session(self.owner, spec)
        })
        .map_err(|error| {
            if error == TerminalError::ConfinementUnsupported {
                log_confinement_unavailable(self.event_log.as_ref());
            }
            format!(
                "exec_command failed: could not start process: {}",
                describe_terminal_error(error)
            )
        })?;
        drop(claim);
        let activity_filter = self
            .activity_outputs
            .as_ref()
            .map(|o| o.filter())
            .unwrap_or_default();
        let command = activity_filter.display(&display_command);
        let cwd = activity_filter.display(&display_cwd);
        let shared = Arc::new(SessionShared {
            suppress_activity: AtomicBool::new(
                command == comgu_jobs::presentation::REDACTED
                    || cwd == comgu_jobs::presentation::REDACTED,
            ),
            activity_filter: activity_filter.clone(),
            state: Mutex::new(SessionState {
                output: HeadTailBuffer::new(self.config.output_limit),
                status: ExecStatus::Running,
                current: Some(first_session),
                cancel_requested: false,
                last_used: Instant::now(),
                job: None,
                scoped_summary: scoped_job_id.map(|_| HeadTailBuffer::new(JOB_SUMMARY_BYTES)),
                scoped_recorded: scoped_job_id.is_none(),
                confinement: first_status,
            }),
            changed: Condvar::new(),
            output_limit: self.config.output_limit,
        });
        if let (Some(job_id), Some(outputs)) = (scoped_job_id, &self.activity_outputs) {
            let observer: Arc<dyn comgu_jobs::activity::OutputObserver> = shared.clone();
            outputs.attach(job_id, &observer);
        }
        let entry = Arc::new(SessionEntry {
            id,
            status_handle: generate_uuid(),
            terminal_handle: generate_uuid(),
            scoped_job_id: scoped_job_id.map(str::to_owned),
            input_receipts: Mutex::new(HashMap::new()),
            shared: Arc::clone(&shared),
        });
        if let Some(jobs) = &self.jobs {
            let key = format!("exec-{}-{}", self.nonce, id);
            let mut payload = serde_json::json!({
                "command": command,
                "cwd": cwd,
            });
            if activity_filter.capture_unavailable() {
                payload["capture_withheld"] = true.into();
            }
            let payload = payload.to_string();
            let request = SubmitRequest::new(key, EXEC_COMMAND_KIND, EffectClass::SideEffecting)
                .with_payload(payload.into_bytes())
                .with_timeout_ms(MAX_TIMEOUT_MS);
            if let Ok(result) = jobs.runtime.submit(request) {
                let job_id = result.job.id.clone();
                {
                    let mut state = shared
                        .state
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    state.job = Some(JobSlot {
                        job_id: job_id.clone(),
                        summary: HeadTailBuffer::new(JOB_SUMMARY_BYTES),
                    });
                }
                if let Some(outputs) = &self.activity_outputs {
                    let observer: Arc<dyn comgu_jobs::activity::OutputObserver> = shared.clone();
                    outputs.attach(&job_id, &observer);
                }
                let engine = Arc::clone(&self.engine);
                let owner = self.owner;
                let cancel_shared = Arc::clone(&shared);
                jobs.recorder.attach(
                    &job_id,
                    Box::new(move || {
                        let current = cancel_shared
                            .state
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .current;
                        if let Some(session) = current {
                            let _ = engine.cancel(owner, session);
                        }
                    }),
                );
            }
        }
        {
            let mut table = self
                .sessions
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            table.entries.insert(id, Arc::clone(&entry));
        }
        let engine = Arc::clone(&self.engine);
        let owner = self.owner;
        let thread_shared = Arc::clone(&shared);
        let options = WorkerOptions {
            grace: Duration::from_millis(self.config.post_exit_grace_ms),
            recorder: self.jobs.as_ref().map(|jobs| Arc::clone(&jobs.recorder)),
            event_log: self.event_log.clone(),
            authority: self.authority.clone(),
        };
        let spawned = thread::Builder::new()
            .name(format!("comgu-exec-{id}"))
            .spawn(move || {
                run_session(engine, owner, thread_shared, plans, first_session, options);
            });
        if spawned.is_err() {
            let _ = self.engine.close_session(self.owner, first_session);
            let mut table = self
                .sessions
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            table.entries.remove(&id);
            return Err("exec_command failed: could not start the session worker".to_owned());
        }
        Ok(entry)
    }

    fn evict_if_needed(&self, table: &mut SessionTable) -> Result<(), String> {
        while table.entries.len() >= self.config.max_sessions {
            let candidate = table
                .entries
                .values()
                .filter_map(|entry| {
                    let state = entry
                        .shared
                        .state
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    match state.status {
                        ExecStatus::Running => None,
                        _ if !state.scoped_recorded => None,
                        _ => Some((entry.id, state.last_used)),
                    }
                })
                .min_by_key(|(_, last_used)| *last_used)
                .map(|(id, _)| id);
            match candidate {
                Some(id) => {
                    table.entries.remove(&id);
                }
                None => {
                    return Err(format!(
                        "exec_command failed: too many active terminal sessions (limit {}); close or cancel one before starting another",
                        self.config.max_sessions
                    ));
                }
            }
        }
        Ok(())
    }
}

impl Drop for ExecManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_session(
    engine: Arc<TerminalEngine<'static>>,
    owner: SessionOwner,
    shared: Arc<SessionShared>,
    plans: Vec<CommandPlan>,
    first_session: SessionId,
    options: WorkerOptions,
) {
    let total = plans.len();
    let mut overall: Option<i32> = Some(0);
    let mut session = Some(first_session);
    for (index, plan) in plans.into_iter().enumerate() {
        let current = match session.take() {
            Some(session) => session,
            None => {
                let claim = match claim_owner_effect(options.authority.as_ref()) {
                    Ok(claim) => claim,
                    Err(message) => {
                        shared.push_output(0, format!("{message}\n").as_bytes());
                        // Earlier effects may already have completed; no later
                        // planned process starts under a retired grant.
                        if overall == Some(0) {
                            overall = None;
                        }
                        break;
                    }
                };
                let created = create_planned(&plan, |spec| engine.create_session(owner, spec));
                drop(claim);
                match created {
                    Ok((session, _)) => session,
                    Err(error) => {
                        if error == TerminalError::ConfinementUnsupported {
                            log_confinement_unavailable(options.event_log.as_ref());
                        }
                        let message = format!(
                            "exec_command failed: could not start command {}: {}\n",
                            index + 1,
                            describe_terminal_error(error)
                        );
                        shared.push_output(0, message.as_bytes());
                        if total > 1 {
                            shared.push_exit_marker(None);
                        }
                        if overall == Some(0) {
                            overall = Some(127);
                        }
                        continue;
                    }
                }
            }
        };
        if total > 1 {
            shared.push_output(
                0,
                format!("--- command {}/{} ---\n", index + 1, total).as_bytes(),
            );
        }
        {
            let mut state = shared
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            state.current = Some(current);
        }
        let exit = drain_terminal(&engine, owner, current, &shared, options.grace);
        let _ = engine.close_session(owner, current);
        {
            let mut state = shared
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            state.current = None;
        }
        let code = match exit {
            ExitStatus::Exited(code) => Some(code),
            _ => None,
        };
        if total > 1 {
            shared.push_exit_marker(code);
        }
        match code {
            Some(0) => {}
            Some(code) => {
                if overall == Some(0) {
                    overall = Some(code);
                }
            }
            None => {
                if overall == Some(0) {
                    overall = None;
                }
            }
        }
    }
    let status = ExecStatus::Exited(overall);
    let (job, cancel_requested) = {
        let mut state = shared
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.status = status;
        state.current = None;
        state.last_used = Instant::now();
        (state.job.take(), state.cancel_requested)
    };
    shared.changed.notify_all();
    if let (Some(recorder), Some(job)) = (options.recorder, job) {
        let summary = safe_summary(
            &shared.activity_filter,
            &job.summary,
            shared.suppress_activity.load(Ordering::Acquire),
            false,
        );
        let completion = job_completion(status, cancel_requested, &summary);
        recorder.complete(&job.job_id, completion);
    }
}

fn drain_terminal(
    engine: &TerminalEngine<'static>,
    owner: SessionOwner,
    session: SessionId,
    shared: &SessionShared,
    grace: Duration,
) -> ExitStatus {
    let mut cursor = OutputCursor::start();
    let mut post_exit: Option<Instant> = None;
    loop {
        let wait = match post_exit {
            Some(deadline) => deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(10)),
            None => Duration::from_millis(25),
        };
        let chunk = match engine.wait_output(owner, session, cursor, DRAIN_CHUNK_BYTES, wait) {
            Ok(chunk) => chunk,
            Err(_) => return ExitStatus::Unknown,
        };
        cursor = chunk.next;
        if !chunk.data.is_empty() || chunk.omitted > 0 {
            shared.push_output(chunk.omitted, &chunk.data);
        }
        if chunk.closed {
            loop {
                match engine.wait_exit(owner, session, Duration::from_millis(100)) {
                    Ok(Some(status)) => return status,
                    Ok(None) => continue,
                    Err(_) => return ExitStatus::Unknown,
                }
            }
        }
        if let SessionStatus::Exited(status) = engine.status(owner, session) {
            let deadline = *post_exit.get_or_insert_with(|| Instant::now() + grace);
            if Instant::now() >= deadline {
                return status;
            }
        }
    }
}

fn wait_until(shared: &SessionShared, deadline: Instant, return_on_output: bool) {
    let mut state = shared
        .state
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    loop {
        if !matches!(state.status, ExecStatus::Running) {
            break;
        }
        if return_on_output && state.output.total_bytes() > 0 {
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let (next, _) = shared
            .changed
            .wait_timeout(state, deadline - now)
            .unwrap_or_else(|error| error.into_inner());
        state = next;
    }
}

fn drain_session(shared: &SessionShared) -> (ExecStatus, HeadTailBuffer, ConfinementStatus) {
    let mut state = shared
        .state
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    state.last_used = Instant::now();
    let status = state.status;
    let confinement = state.confinement;
    let output = std::mem::replace(&mut state.output, HeadTailBuffer::new(shared.output_limit));
    (status, output, confinement)
}

fn plan_command(
    base: CommandSpec,
    mode: &ConfinementMode,
    roots: &[PathBuf],
    program: &Path,
) -> Result<CommandPlan, String> {
    match mode {
        ConfinementMode::Disabled => Ok(CommandPlan {
            spec: base,
            status: ConfinementStatus::Disabled,
        }),
        ConfinementMode::Policy(policy) => Ok(CommandPlan {
            spec: base.with_confinement(policy.clone()),
            status: ConfinementStatus::Enforced,
        }),
        ConfinementMode::Default => {
            let policy = ConfinementPolicy::for_exec_session(roots, program)
                .map_err(|_| "the confinement policy could not be prepared".to_owned())?;
            Ok(CommandPlan {
                spec: base.with_confinement(policy),
                status: ConfinementStatus::Enforced,
            })
        }
    }
}

fn create_planned<T>(
    plan: &CommandPlan,
    create: impl FnOnce(CommandSpec) -> Result<T, TerminalError>,
) -> Result<(T, ConfinementStatus), TerminalError> {
    // Never retry with a weaker policy, including later commands in a batch.
    create(plan.spec.clone()).map(|session| (session, plan.status))
}

fn log_confinement_unavailable(log: Option<&EventLog>) {
    if let Some(log) = log {
        log(
            "confinement_unavailable",
            &format!("platform={} action=refused", std::env::consts::OS),
        );
    }
}

fn with_scoped_job(mut response: ExecResponse, job_id: Option<&str>) -> ExecResponse {
    if let Some(job_id) = job_id {
        response.structured["job_id"] = serde_json::json!(job_id);
        response.text = format!("Job ID: {job_id}\n{}", response.text);
    }
    response
}

fn attach_confinement(mut response: ExecResponse, status: ConfinementStatus) -> ExecResponse {
    if let Some(map) = response.structured.as_object_mut() {
        map.insert(
            "confinement".to_owned(),
            Value::String(status.as_str().to_owned()),
        );
    }
    if let Some(warning) = status.warning() {
        response.text = format!("{warning}\n{}", response.text);
    }
    response
}

fn clamp_exec_yield(yield_time_ms: Option<u64>) -> u64 {
    yield_time_ms
        .unwrap_or(DEFAULT_YIELD_TIME_MS)
        .clamp(MIN_YIELD_TIME_MS, MAX_YIELD_TIME_MS)
}

fn clamp_write_yield(yield_time_ms: Option<u64>) -> u64 {
    yield_time_ms
        .unwrap_or(DEFAULT_WRITE_YIELD_TIME_MS)
        .clamp(MIN_YIELD_TIME_MS, MAX_YIELD_TIME_MS)
}

fn clamp_empty_yield(yield_time_ms: Option<u64>) -> u64 {
    let base = yield_time_ms
        .unwrap_or(DEFAULT_WRITE_YIELD_TIME_MS)
        .max(MIN_YIELD_TIME_MS);
    base.clamp(MIN_EMPTY_YIELD_TIME_MS, MAX_EMPTY_YIELD_TIME_MS)
}

pub(crate) fn job_completion(
    status: ExecStatus,
    cancel_requested: bool,
    summary: &str,
) -> JobCompletion {
    let detail = completion_detail(status, summary);
    if cancel_requested {
        return JobCompletion::cancelled(detail);
    }
    match status {
        ExecStatus::Exited(Some(0)) => JobCompletion::succeeded(detail),
        ExecStatus::Exited(Some(code)) => JobCompletion::failed(format!("exit:{code}"), detail),
        _ => JobCompletion::failed("exit:unknown", detail),
    }
}

fn completion_detail(status: ExecStatus, summary: &str) -> String {
    let code_text = match status {
        ExecStatus::Exited(Some(code)) => format!("exit code: {code}"),
        ExecStatus::Exited(None) | ExecStatus::Unknown => "exit code: unknown".to_owned(),
        ExecStatus::Running => "exit code: running".to_owned(),
    };
    let summary = sanitize_detail(summary);
    let mut detail = format!("{code_text}; output: {summary}");
    detail = detail.trim_end().to_owned();
    if detail.len() > JOB_DETAIL_BYTES {
        let mut end = JOB_DETAIL_BYTES;
        while !detail.is_char_boundary(end) {
            end -= 1;
        }
        detail.truncate(end);
    }
    detail
}

/// The job store rejects control characters in outcome text, so terminal
/// output is flattened to single-line text before it becomes a job detail.
fn sanitize_detail(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = false;
    for ch in text.chars() {
        if ch.is_control() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    out.trim().to_owned()
}

fn describe_terminal_error(error: TerminalError) -> &'static str {
    match error {
        TerminalError::InvalidLimits => "invalid terminal limits",
        TerminalError::InvalidPrincipal => "invalid terminal principal",
        TerminalError::InvalidCommand => "invalid command",
        TerminalError::InvalidSize => "invalid terminal size",
        TerminalError::InvalidReadSize => "invalid read size",
        TerminalError::InputTooLarge => "input is too large",
        TerminalError::UnknownOwner => "terminal owner is not registered",
        TerminalError::UnknownSession => "unknown terminal session",
        TerminalError::CapacityExhausted => "too many active terminal sessions",
        TerminalError::SpawnFailed => "the process could not be started",
        TerminalError::InputClosed => "stdin is closed for this session",
        TerminalError::Unsupported => "the terminal is not supported on this platform",
        TerminalError::Unavailable => "the terminal is unavailable",
        TerminalError::ConfinementUnavailable => "the confinement policy could not be enforced",
        TerminalError::ConfinementUnsupported => {
            "the OS confinement mechanism is not supported on this platform"
        }
    }
}

fn generate_chunk_id() -> String {
    let mut bytes = [0u8; 3];
    random_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn generate_uuid() -> String {
    let mut bytes = [0u8; 16];
    random_bytes(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

fn random_hex(len: usize) -> String {
    let mut bytes = vec![0u8; len];
    random_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn random_bytes(out: &mut [u8]) {
    static COUNTER: AtomicU64 = AtomicU64::new(0x9e37_79b9_7f4a_7c15);
    let mut state = COUNTER.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    state ^= nanos ^ ((std::process::id() as u64) << 32);
    for chunk in out.chunks_mut(8) {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        let bytes = z.to_le_bytes();
        chunk.copy_from_slice(&bytes[..chunk.len()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_snapshot_does_not_drain_or_publish_partial_sensitive_lines() {
        let filter =
            comgu_jobs::presentation::ActivityFilter::new(|text| text.contains("example-value"));
        let mut secret = HeadTailBuffer::new(4096);
        secret.push(b"example-value\n");
        assert_eq!(safe_summary(&filter, &secret, false, false), "[redacted]");
        let mut buf = HeadTailBuffer::new(4096);
        buf.push(b"line one\nsecond incomplete");
        assert_eq!(safe_summary(&filter, &buf, false, true), "line one\n");
        assert_eq!(safe_summary(&filter, &buf, false, true), "line one\n");
        buf.push(b" Authorization: Bearer clipped\n");
        assert_eq!(safe_summary(&filter, &buf, false, false), "[redacted]");
        let mut bounded = HeadTailBuffer::new(16);
        bounded.push(b"one-secret-echo-may-span-the-middle");
        let txt = safe_summary(&filter, &bounded, false, false);
        assert!(txt.contains("bytes omitted"));
        assert!(!txt.contains("one-secret"));
        assert_eq!(safe_summary(&filter, &bounded, true, false), "[redacted]");
    }

    #[test]
    fn terminal_decorations_never_emit_controls_or_disclose_split_credentials() {
        let filter = comgu_jobs::presentation::ActivityFilter::new(|t| t.contains("example-value"));
        for (raw, want) in [
            (
                "\x1b[?25l\x1b[2J\x1b[m\x1b[Hordinary\r\n\x1b[?25h",
                "ordinary \n",
            ),
            (
                "\x1b[1t\x1b[6n\x1b[c\x1b[?1004h\x1b[?9001hARGS:jobtest\r\n\x1b[?1004l\x1b[?9001l\x1b[2t",
                "ARGS:jobtest \n",
            ),
            ("\x1b[>cnot a primary DA", "[redacted]"),
            ("\x1b[?6nunrecognized query", "[redacted]"),
            (
                "\x1b[8;50;80tresize is not a visibility notification",
                "[redacted]",
            ),
            ("example-\x1b[cvalue", "[redacted]"),
            ("\x1b]0;Console\x07text", "text"),
            ("\x1b]2;Console\x1b\\text", "text"),
            ("example-\x1b[32mvalue", "[redacted]"),
            ("\x1b]0;password=synthetic\x07text", "[redacted]"),
            ("\x1b]52;c;data\x07text", "[redacted]"),
            ("partial\x1b[", "[redacted]"),
        ] {
            let mut b = HeadTailBuffer::new(4096);
            b.push(raw.as_bytes());
            assert_eq!(safe_summary(&filter, &b, false, false), want);
        }
    }

    #[test]
    fn yield_clamps_match_the_v4_windows() {
        assert_eq!(clamp_exec_yield(None), 10_000);
        assert_eq!(clamp_exec_yield(Some(0)), 250);
        assert_eq!(clamp_exec_yield(Some(500)), 500);
        assert_eq!(clamp_exec_yield(Some(60_000)), 30_000);
        assert_eq!(clamp_write_yield(None), 250);
        assert_eq!(clamp_write_yield(Some(0)), 250);
        assert_eq!(clamp_write_yield(Some(500)), 500);
        assert_eq!(clamp_write_yield(Some(60_000)), 30_000);
        assert_eq!(clamp_empty_yield(None), 5_000);
        assert_eq!(clamp_empty_yield(Some(1_000)), 5_000);
        assert_eq!(clamp_empty_yield(Some(60_000)), 60_000);
        assert_eq!(clamp_empty_yield(Some(600_000)), 300_000);
    }

    #[test]
    fn job_completion_maps_exit_codes_and_cancellation() {
        let ok = job_completion(ExecStatus::Exited(Some(0)), false, "done");
        assert_eq!(ok, JobCompletion::succeeded("exit code: 0; output: done"));
        let failed = job_completion(ExecStatus::Exited(Some(3)), false, "bad");
        assert_eq!(
            failed,
            JobCompletion::failed("exit:3", "exit code: 3; output: bad")
        );
        let unknown = job_completion(ExecStatus::Exited(None), false, "");
        assert_eq!(
            unknown,
            JobCompletion::failed("exit:unknown", "exit code: unknown; output:")
        );
        let cancelled = job_completion(ExecStatus::Exited(Some(1)), true, "stopped");
        assert_eq!(
            cancelled,
            JobCompletion::cancelled("exit code: 1; output: stopped")
        );
        let flattened = job_completion(ExecStatus::Exited(Some(0)), false, "line one\r\nline two");
        assert_eq!(
            flattened,
            JobCompletion::succeeded("exit code: 0; output: line one line two")
        );
    }

    #[test]
    fn generated_handles_have_the_declared_shapes() {
        let uuid = generate_uuid();
        assert!(crate::args::is_uuid(&uuid), "{uuid}");
        assert_eq!(uuid.as_bytes()[14], b'4');
        let chunk = generate_chunk_id();
        assert_eq!(chunk.len(), 6);
        assert!(chunk.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(generate_uuid(), generate_uuid());
    }

    fn test_spec(confined: bool) -> CommandSpec {
        let root = std::env::temp_dir();
        let program = std::env::current_exe().expect("current exe");
        let scope = comgu_terminal::CommandScope::new(vec![root.clone()], root).expect("scope");
        let spec = CommandSpec::new(program, Vec::new(), scope).expect("spec");
        if confined {
            let policy = ConfinementPolicy::new()
                .write_root(std::env::temp_dir())
                .expect("policy");
            spec.with_confinement(policy)
        } else {
            spec
        }
    }

    fn test_plan(status: ConfinementStatus) -> CommandPlan {
        CommandPlan {
            spec: test_spec(true),
            status,
        }
    }

    #[test]
    fn default_config_enables_confinement() {
        assert_eq!(ExecConfig::default().confinement, ConfinementMode::Default);
        assert_eq!(
            ExecConfig::default().without_confinement().confinement,
            ConfinementMode::Disabled
        );
        let policy = ConfinementPolicy::new()
            .write_root(std::env::temp_dir())
            .unwrap();
        assert_eq!(
            ExecConfig::default()
                .with_confinement(policy.clone())
                .confinement,
            ConfinementMode::Policy(policy)
        );
    }

    #[test]
    fn default_confinement_refuses_without_retry_when_unsupported() {
        let plan = test_plan(ConfinementStatus::Enforced);
        let mut calls = 0;
        let result = create_planned(&plan, |spec| {
            calls += 1;
            if spec.confinement().is_some() {
                Err(TerminalError::ConfinementUnsupported)
            } else {
                Ok(7u32)
            }
        });
        assert_eq!(result, Err(TerminalError::ConfinementUnsupported));
        assert_eq!(calls, 1);
    }

    #[test]
    fn default_confinement_fails_closed_on_other_prepare_errors() {
        let plan = test_plan(ConfinementStatus::Enforced);
        let mut calls = 0;
        let result = create_planned(&plan, |_| {
            calls += 1;
            Err::<u32, _>(TerminalError::ConfinementUnavailable)
        });
        assert_eq!(result, Err(TerminalError::ConfinementUnavailable));
        assert_eq!(calls, 1);
    }

    #[test]
    fn explicit_policy_fails_closed_when_unavailable() {
        let plan = test_plan(ConfinementStatus::Enforced);
        let mut calls = 0;
        let result = create_planned(&plan, |_| {
            calls += 1;
            Err::<u32, _>(TerminalError::ConfinementUnsupported)
        });
        assert_eq!(result, Err(TerminalError::ConfinementUnsupported));
        assert_eq!(calls, 1);
    }

    #[test]
    fn plan_command_refuses_when_the_default_policy_cannot_be_prepared() {
        let result = plan_command(
            test_spec(false),
            &ConfinementMode::Default,
            &[PathBuf::from("relative-root")],
            Path::new("relative-program"),
        );
        assert_eq!(
            result.err().as_deref(),
            Some("the confinement policy could not be prepared")
        );
    }

    #[test]
    fn confinement_unavailable_event_is_logged() {
        let events: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&events);
        let log: EventLog = Arc::new(move |event, detail| {
            sink.lock()
                .unwrap_or_else(|error| error.into_inner())
                .push((event.to_owned(), detail.to_owned()));
        });
        log_confinement_unavailable(Some(&log));
        log_confinement_unavailable(None);
        let events = events.lock().unwrap_or_else(|error| error.into_inner());
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "confinement_unavailable");
        assert!(events[0].1.contains("action=refused"), "{events:?}");
    }

    #[test]
    fn confinement_status_reports_unconfined_warnings() {
        assert_eq!(ConfinementStatus::Enforced.as_str(), "enforced");
        assert_eq!(ConfinementStatus::Enforced.warning(), None);
        assert_eq!(ConfinementStatus::Disabled.as_str(), "disabled");
        assert!(
            ConfinementStatus::Disabled
                .warning()
                .unwrap()
                .contains("unconfined")
        );
    }

    #[test]
    fn attach_confinement_adds_the_field_and_warns_only_when_unconfined() {
        let response = || ExecResponse {
            text: "Chunk ID: abc\nOutput:\nhi".to_owned(),
            structured: serde_json::json!({ "exit_code": 0 }),
        };
        let enforced = attach_confinement(response(), ConfinementStatus::Enforced);
        assert_eq!(enforced.structured["confinement"], "enforced");
        assert_eq!(enforced.text, "Chunk ID: abc\nOutput:\nhi");
        let disabled = attach_confinement(response(), ConfinementStatus::Disabled);
        assert_eq!(disabled.structured["confinement"], "disabled");
        assert!(disabled.text.starts_with("Confinement: disabled"));
    }
}
