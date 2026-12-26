//! Scoped remote commands use the existing native ExecManager and the same
//! durable JobRuntime. A newly committed job is the only way to attach a
//! launch. Recovered/duplicated requests never reconstruct a shell invocation.
use crate::{
    ExecConfig, ExecManager, ExecResponse, ExecStatus, INTERRUPT, parse_exec_command_args,
    parse_write_stdin_args, resolve_workdir,
};
use comgu_files::{ApprovedRoots, OwnerAuthority};
use comgu_jobs::{
    EffectClass, HandlerRegistry, InvalidRequest, JobCompletion, JobContext, JobError, JobRecord,
    JobRuntime, JobState, SubmitRequest,
};
use comgu_profile::ProfileLease;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const SCOPED_EXEC_KIND: &str = "scoped_exec_command";
const MAX_PENDING: usize = 64;
const ATTACH_WAIT: Duration = Duration::from_secs(3);
type Launch = Box<dyn FnOnce(&JobContext) -> JobCompletion + Send>;

struct Pending {
    launch: Launch,
}
struct Inner {
    pending: Mutex<HashMap<String, Pending>>,
    changed: Condvar,
}
#[derive(Clone)]
pub struct ScopedExecRecorder(Arc<Inner>);

impl Default for ScopedExecRecorder {
    fn default() -> Self {
        Self(Arc::new(Inner {
            pending: Mutex::new(HashMap::new()),
            changed: Condvar::new(),
        }))
    }
}

impl ScopedExecRecorder {
    pub fn register(&self, handlers: &mut HandlerRegistry) -> Result<(), InvalidRequest> {
        let shared = self.clone();
        handlers.register(SCOPED_EXEC_KIND, move |ctx: &JobContext, _: &[u8]| {
            shared.execute(ctx)
        })?;
        Ok(())
    }

    fn execute(&self, ctx: &JobContext) -> JobCompletion {
        let deadline = Instant::now() + ATTACH_WAIT;
        let mut pending = self.0.pending.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(pending_job) = pending.remove(ctx.job_id()) {
                drop(pending);
                if ctx.is_cancelled() {
                    return JobCompletion::cancelled("cancelled before native launch");
                }
                return (pending_job.launch)(ctx);
            }
            if ctx.is_cancelled() {
                return JobCompletion::cancelled("cancelled before native launch");
            }
            if Instant::now() >= deadline {
                // A queued job may have survived a crash; its in-memory
                // approved invocation did not. Never recover it by launching.
                return JobCompletion::failed(
                    "exec_not_started",
                    "no live approved invocation; no replay",
                );
            }
            let (next, _) = self
                .0
                .changed
                .wait_timeout(pending, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner());
            pending = next;
        }
    }

    fn submit(
        &self,
        jobs: &JobRuntime,
        request: SubmitRequest,
        launch: Launch,
    ) -> Result<(JobRecord, bool), JobError> {
        // The durable idempotency transaction occurs before any launch is
        // attached. Serialize this small admission with the waiting handler.
        let mut pending = self.0.pending.lock().map_err(|_| JobError::Unavailable)?;
        // Explicit cancels can retire queued work without invoking a handler.
        // Reclaim those slots without replaying the cancelled command.
        pending.retain(|job_id, _| {
            jobs.get(job_id)
                .is_ok_and(|job| job.is_some_and(|job| job.state.is_active()))
        });
        if pending.len() >= MAX_PENDING {
            return Err(JobError::CapacityExceeded);
        }
        let result = jobs.submit(request)?;
        if result.created {
            pending.insert(result.job.id.clone(), Pending { launch });
            self.0.changed.notify_all();
        }
        Ok((result.job, result.created))
    }
}

/// The host constructs this for one already authorized principal, grant
/// epoch and one approved workspace. It must not be reused for another owner.
pub struct ScopedExecOwner {
    scope: [u8; 32],
    manager: Arc<ExecManager>,
    roots: Arc<ApprovedRoots>,
    jobs: Arc<JobRuntime>,
    recorder: ScopedExecRecorder,
    owner_current: OwnerAuthority,
}

#[derive(Clone, Debug)]
pub struct ScopedExecReply {
    pub response: ExecResponse,
    pub is_error: bool,
}

impl ScopedExecOwner {
    pub fn new(
        scope: [u8; 32],
        roots: Arc<ApprovedRoots>,
        lease: Arc<ProfileLease>,
        jobs: Arc<JobRuntime>,
        recorder: ScopedExecRecorder,
        owner_current: OwnerAuthority,
    ) -> Result<Self, String> {
        if roots.aliases().len() != 1 || !owner_current() {
            return Err("TOOL_DISABLED: scoped workspace command grant unavailable.".into());
        }
        Self::from_owner_proof(
            scope,
            roots,
            comgu_terminal::OwnerProof::from_shared_profile_lease(lease),
            jobs,
            recorder,
            owner_current,
        )
    }

    /// Native owner proof seam, including the existing ordinary hosted-test
    /// fixture proof. No construction without an explicit owner proof.
    pub fn from_owner_proof(
        scope: [u8; 32],
        roots: Arc<ApprovedRoots>,
        proof: comgu_terminal::OwnerProof<'static>,
        jobs: Arc<JobRuntime>,
        recorder: ScopedExecRecorder,
        owner_current: OwnerAuthority,
    ) -> Result<Self, String> {
        if roots.aliases().len() != 1 || !owner_current() {
            return Err("TOOL_DISABLED: scoped workspace command grant unavailable.".into());
        }
        // Exactly the existing native default policy for one approved root,
        // never a broad explicit policy or the unconfined mode.
        let manager =
            ExecManager::from_owner_proof(Arc::clone(&roots), proof, ExecConfig::default())?
                .with_owner_authority(Arc::clone(&owner_current))
                .with_activity_outputs(jobs.activity_outputs());
        Ok(Self {
            scope,
            manager: Arc::new(manager),
            roots,
            jobs,
            recorder,
            owner_current,
        })
    }

    /// request_key and fingerprint are opaque trusted host digests of the
    /// client idempotency key and exact validated command arguments.
    pub fn exec_command(
        &self,
        arguments: &Value,
        request_key: [u8; 32],
        fingerprint: [u8; 32],
        request_current: OwnerAuthority,
    ) -> Result<ScopedExecReply, String> {
        self.check(&request_current)?;
        let args = parse_exec_command_args(arguments)?;
        let workdir = resolve_workdir(&self.roots, args.workdir.as_deref())?;
        let command = args.commands.join("\n");
        let make_payload = |cmd: &str, cwd: &str, withheld: bool| {
            let mut value = json!({
                "scope": hex(&self.scope), "fingerprint": hex(&fingerprint),
                "command": cmd.chars().take(1024).collect::<String>(), "cwd": cwd,
            });
            if withheld {
                value["capture_withheld"] = true.into();
            }
            serde_json::to_vec(&value).map_err(|_| "job request unavailable".to_owned())
        };
        let filter = self.jobs.activity_outputs().filter();
        let safe_cmd = filter.display(&command);
        let safe_cwd = filter.display(&workdir.display);
        let payload = make_payload(&safe_cmd, &safe_cwd, filter.capture_unavailable())?;
        let request = SubmitRequest::new(
            format!("scoped-exec-{}-{}", hex(&self.scope), hex(&request_key)),
            SCOPED_EXEC_KIND,
            EffectClass::SideEffecting,
        )
        .with_payload(payload)
        .with_timeout_ms(comgu_jobs::model::MAX_TIMEOUT_MS);
        let reply = Arc::new((Mutex::new(None::<ScopedExecReply>), Condvar::new()));
        let result_slot = Arc::clone(&reply);
        let manager = Arc::clone(&self.manager);
        let owner = Arc::clone(&self.owner_current);
        let command_authority = Arc::clone(&request_current);
        let arguments = arguments.clone();
        let launch: Launch = Box::new(move |ctx| {
            let cancel = ctx.cancellation();
            let admission = ctx.admission_authority();
            // ExecManager evaluates this again under the common mutation
            // claim immediately before native process admission. A durable
            // cancellation committed before that point cannot be missed.
            let authority: OwnerAuthority =
                Arc::new(move || command_authority() && !cancel.is_cancelled() && admission());
            let response = manager.exec_command_scoped(&arguments, ctx.job_id(), authority);
            let (initial, exit, session) = match response {
                Ok(response) => {
                    let session = response.structured["session_id"]
                        .as_u64()
                        .and_then(|id| u32::try_from(id).ok());
                    let exit = response.structured["exit_code"]
                        .as_i64()
                        .and_then(|code| i32::try_from(code).ok());
                    (
                        ScopedExecReply {
                            response,
                            is_error: false,
                        },
                        exit,
                        session,
                    )
                }
                Err(message) => {
                    let initial = ScopedExecReply {
                        response: ExecResponse {
                            text: format!(
                                "Job ID: {}\n{message}\nDo not replay an unconfirmed launch.",
                                ctx.job_id()
                            ),
                            structured: json!({"job_id": ctx.job_id(), "command_status":"unconfirmed"}),
                        },
                        is_error: true,
                    };
                    publish_reply(&result_slot, initial);
                    return JobCompletion::failed(
                        "exec_unconfirmed",
                        "native launch did not confirm a result; no automatic retry",
                    );
                }
            };
            publish_reply(&result_slot, initial);
            if let Some(session) = session {
                let mut stopping = None;
                let mut checked = Instant::now();
                loop {
                    match manager.status(session) {
                        ExecStatus::Exited(code) => {
                            return manager.scoped_completion(
                                ctx.job_id(),
                                ExecStatus::Exited(code),
                                stopping.is_some(),
                            );
                        }
                        ExecStatus::Unknown => {
                            return JobCompletion::failed(
                                "exit:unknown",
                                "native process outcome unknown; no automatic retry",
                            );
                        }
                        ExecStatus::Running => {}
                    }
                    let owner_expired = checked.elapsed() >= Duration::from_millis(500) && {
                        checked = Instant::now();
                        !owner()
                    };
                    if stopping.is_none() && (ctx.is_cancelled() || owner_expired) {
                        stopping = Some(Instant::now());
                        let _ = manager.cancel(session);
                    }
                    if stopping.is_some_and(|start| start.elapsed() >= Duration::from_secs(5)) {
                        let _ = manager.close(session);
                        return JobCompletion::failed(
                            "exit:unknown",
                            "native termination not confirmed; no automatic retry",
                        );
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            manager.scoped_completion(ctx.job_id(), ExecStatus::Exited(exit), false)
        });
        let result = self.recorder.submit(&self.jobs, request.clone(), launch);
        let result = if matches!(result, Err(JobError::Conflict)) {
            // Per-job idempotency and exact trusted scope/fingerprint are
            // unchanged by presentation policy. Only query existing receipts;
            // never resubmit the alternate representations. Covers old raw,
            // partial/whole redactions and an offline/then-unlocked vault.
            let marker = comgu_jobs::presentation::REDACTED;
            let mut matched = None;
            for (cmd, cwd, unavailable) in [
                (command.as_str(), workdir.display.as_str(), false),
                (marker, workdir.display.as_str(), false),
                (command.as_str(), marker, false),
                (marker, marker, false),
                (marker, marker, true),
            ] {
                let old = request
                    .clone()
                    .with_payload(make_payload(cmd, cwd, unavailable)?);
                match self.jobs.existing_receipt(&old) {
                    Ok(Some(job)) => {
                        matched = Some(job);
                        break;
                    }
                    Ok(None) | Err(JobError::Conflict) => (),
                    Err(error) => return Err(format!("command job receipt unavailable: {error}")),
                }
            }
            matched.map(|job| (job, false)).ok_or(JobError::Conflict)
        } else {
            result
        };
        let (job, fresh) = result.map_err(|error| {
            format!(
                "command job not admitted: {error}; reuse the request_id when checking its outcome"
            )
        })?;
        // In particular, an identical duplicate is only a receipt. It never
        // attaches another native invocation or drains the existing terminal.
        if fresh {
            let timeout =
                Duration::from_millis(args.yield_time_ms.unwrap_or(1000).clamp(250, 10_000));
            let ready = reply
                .0
                .lock()
                .map_err(|_| "command receipt unavailable".to_owned())?;
            let (mut ready, _) = reply
                .1
                .wait_timeout_while(ready, timeout, |r| r.is_none())
                .map_err(|_| "command receipt unavailable".to_owned())?;
            if let Some(result) = ready.take() {
                if self.check(&request_current).is_err() {
                    return Err("Scoped command authorization changed after admission; effects may have occurred. Do not replay; inspect local Activity.".into());
                }
                return Ok(result);
            }
        }
        self.receipt(&job.id, request_current).map_err(|_| "Scoped command authorization or receipt changed after admission; effects may have occurred. Do not replay; inspect local Activity.".into())
    }

    /// Read a durable receipt even after the native session no longer exists.
    /// Never return a foreign job or terminal id to a different scope.
    pub fn receipt(
        &self,
        job_id: &str,
        request_current: OwnerAuthority,
    ) -> Result<ScopedExecReply, String> {
        let job = self.job(job_id, &request_current)?;
        let mut data = json!({"job_id": job.id, "job_state": job.state.as_str()});
        if job.state.is_active()
            && let Some(session) = self.manager.scoped_session_id(job_id)
            && self.manager.status(session) == ExecStatus::Running
        {
            data["session_id"] = json!(session);
        }
        if let Some(code) = job
            .outcome_code
            .as_deref()
            .and_then(|c| c.strip_prefix("exit:"))
            .and_then(|c| c.parse::<i32>().ok())
        {
            data["exit_code"] = json!(code);
        } else if job.state == JobState::Succeeded {
            data["exit_code"] = json!(0);
        } else if let Some(code) = job
            .outcome_detail
            .as_deref()
            .and_then(|d| d.strip_prefix("exit code: "))
            .and_then(|d| d.split(';').next())
            .and_then(|d| d.parse::<i32>().ok())
        {
            data["exit_code"] = json!(code);
        }
        if let Some(detail) = job.outcome_detail {
            // Durable/Activity receipts must never retain echoed stdin. The
            // same authorized caller can still poll its existing in-memory
            // terminal for its own bounded, screened result. No observer or
            // profile-file path can access this view; recheck below.
            let caller_detail =
                if !job.state.is_active() && detail.ends_with("; output: [redacted]") {
                    self.manager.scoped_caller_detail(job_id)
                } else {
                    None
                };
            data["detail"] = json!(caller_detail.unwrap_or(detail));
        }
        self.check(&request_current)?;
        Ok(ScopedExecReply {
            response: ExecResponse {
                text: format!(
                    "Job ID: {job_id}\nJob state: {}\nDo not replay this request.",
                    job.state.as_str()
                ),
                structured: data,
            },
            is_error: false,
        })
    }

    pub fn write_stdin(
        &self,
        job_id: Option<&str>,
        arguments: &Value,
        input_receipt: Option<([u8; 32], [u8; 32])>,
        request: OwnerAuthority,
    ) -> Result<ScopedExecReply, String> {
        self.check(&request)?;
        let mut args = arguments.clone();
        let numeric = args
            .get("session_id")
            .and_then(Value::as_u64)
            .and_then(|id| u32::try_from(id).ok());
        if args.get("session_id").is_some() && numeric.is_none() {
            return Err("write_stdin invalid session_id".into());
        }
        let uses_durable_job = job_id.is_some();
        let job_id = match job_id {
            Some(job_id) => job_id.to_owned(),
            None => self
                .manager
                .scoped_job_id(numeric.ok_or("write_stdin requires job_id or session_id")?)
                .ok_or("scoped job unavailable")?,
        };
        let job = self.job(&job_id, &request)?;
        let session = self.manager.scoped_session_id(&job_id);
        if numeric.is_some_and(|id| session != Some(id)) {
            return Err("scoped terminal unavailable".into());
        }
        let Some(map) = args.as_object_mut() else {
            return Err("write_stdin requires arguments object".into());
        };
        // Without a live session a durable status query still validates the
        // exact ordinary stdin schema; the synthetic id is never dispatched.
        map.insert("session_id".into(), json!(session.unwrap_or(1)));
        // Durable job identity + this exact OAuth scope authorize status after
        // reconnect. Numeric-only status still requires the native status
        // handle, and a supplied handle is never silently ignored.
        let supplied_status_handle = map.get("status_handle").cloned();
        if uses_durable_job
            && map.get("mode") == Some(&json!("status"))
            && supplied_status_handle.is_none()
        {
            map.insert(
                "status_handle".into(),
                json!("00000000-0000-0000-0000-000000000000"),
            );
        }
        let parsed = parse_write_stdin_args(&args)?;
        let chars = parsed.chars.as_deref().unwrap_or("");
        if let Some(handle) = supplied_status_handle.as_ref().and_then(Value::as_str)
            && !session.is_some_and(|id| self.manager.scoped_handle_matches(id, true, handle))
        {
            return Err("scoped terminal unavailable".into());
        }
        if let Some(handle) = parsed.terminal_handle.as_deref()
            && !session.is_some_and(|id| self.manager.scoped_handle_matches(id, false, handle))
        {
            return Err("scoped terminal unavailable".into());
        }
        if parsed.mode == crate::WriteMode::Status {
            return self.receipt(&job_id, request);
        }
        if chars == INTERRUPT {
            let claim =
                comgu_files::claim_mutation().ok_or("scoped cancel authority unavailable")?;
            self.check(&request)?;
            let _ = self
                .jobs
                .cancel(&job_id)
                .map_err(|_| "cancel outcome unavailable")?;
            drop(claim);
            return self.receipt(&job_id, request);
        }
        let Some(_session) = session else {
            if chars.is_empty() {
                return self.receipt(&job_id, request);
            }
            return Err("no live terminal is attached to this scoped job".into());
        };
        if !job.state.is_active() && !chars.is_empty() {
            return Err("scoped terminal unavailable".into());
        }
        let response =
            self.manager
                .write_stdin_scoped(&args, &job_id, Arc::clone(&request), input_receipt)?;
        if self.check(&request).is_err() {
            return Err("Scoped input authorization changed after admission; effects may have occurred. Do not replay; inspect local Activity.".into());
        }
        Ok(ScopedExecReply {
            response,
            is_error: false,
        })
    }

    pub fn shutdown(&self) {
        self.manager.shutdown();
    }

    fn check(&self, request: &OwnerAuthority) -> Result<(), String> {
        if !(self.owner_current)() || !request() {
            Err("TOOL_DISABLED: scoped command authorization unavailable or revoked.".into())
        } else {
            Ok(())
        }
    }

    fn job(&self, id: &str, request: &OwnerAuthority) -> Result<JobRecord, String> {
        self.check(request)?;
        let job = self
            .jobs
            .get(id)
            .map_err(|_| "scoped job unavailable")?
            .ok_or("scoped job unavailable")?;
        let payload: Value =
            serde_json::from_slice(&job.payload).map_err(|_| "scoped job unavailable")?;
        if job.kind != SCOPED_EXEC_KIND || payload["scope"].as_str() != Some(&hex(&self.scope)) {
            return Err("scoped job unavailable".into());
        }
        self.check(request)?;
        Ok(job)
    }
}

fn hex(bytes: &[u8; 32]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(64);
    for byte in bytes {
        let _ = write!(&mut result, "{byte:02x}");
    }
    result
}

fn publish_reply(slot: &(Mutex<Option<ScopedExecReply>>, Condvar), reply: ScopedExecReply) {
    if let Ok(mut guard) = slot.0.lock() {
        *guard = Some(reply);
        slot.1.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use comgu_jobs::{JobStore, Mode, RuntimeConfig};
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let base = std::env::temp_dir().canonicalize().unwrap();
            let path = base.join(format!(
                "comgu-scoped-job-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };
            builder.create(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn request(key: &str, payload: &[u8]) -> SubmitRequest {
        SubmitRequest::new(key, SCOPED_EXEC_KIND, EffectClass::SideEffecting)
            .with_payload(payload.to_vec())
    }
    fn wait_final(jobs: &JobRuntime, id: &str) -> JobRecord {
        let until = Instant::now() + Duration::from_secs(12);
        loop {
            let job = jobs.get(id).unwrap().unwrap();
            if !job.state.is_active() {
                return job;
            }
            assert!(
                Instant::now() < until,
                "job did not settle: {:?}",
                job.state
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn durable_scoped_launch_consumed_once_and_conflicting_retry_refused() {
        let scratch = Scratch::new();
        let recorder = ScopedExecRecorder::default();
        let mut handlers = HandlerRegistry::new();
        recorder.register(&mut handlers).unwrap();
        let (jobs, _) = JobRuntime::open(
            &scratch.0,
            Mode::CreateNew,
            RuntimeConfig::new(1).with_poll_interval_ms(10),
            handlers,
        )
        .unwrap();
        let launches = Arc::new(AtomicUsize::new(0));
        let launch = || -> Launch {
            let count = Arc::clone(&launches);
            Box::new(move |_| {
                count.fetch_add(1, Ordering::SeqCst);
                JobCompletion::succeeded("fixture receipt")
            })
        };
        let (first, created) = recorder
            .submit(&jobs, request("one", b"same"), launch())
            .unwrap();
        assert!(created);
        let (duplicate, created) = recorder
            .submit(&jobs, request("one", b"same"), launch())
            .unwrap();
        assert!(!created);
        assert_eq!(first.id, duplicate.id);
        assert!(matches!(
            recorder.submit(&jobs, request("one", b"different"), launch()),
            Err(JobError::Conflict)
        ));
        assert_eq!(wait_final(&jobs, &first.id).state, JobState::Succeeded);
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        jobs.shutdown();
    }

    #[test]
    fn durable_scoped_recovery_never_recreates_queued_or_interrupted_invocation() {
        let scratch = Scratch::new();
        let mut store = JobStore::open(&scratch.0, Mode::CreateNew).unwrap();
        let interrupted = store
            .submit(&request("started", b"approved at old runtime"), 1000)
            .unwrap()
            .job;
        let kinds = BTreeSet::from([SCOPED_EXEC_KIND.to_owned()]);
        let started = store.claim_next(1001, 1000, &kinds).unwrap().unwrap();
        assert_eq!(started.id, interrupted.id);
        let queued = store
            .submit(&request("queued", b"old approved invocation"), 1002)
            .unwrap()
            .job;
        drop(store);
        let recorder = ScopedExecRecorder::default();
        let mut handlers = HandlerRegistry::new();
        recorder.register(&mut handlers).unwrap();
        let (jobs, _) = JobRuntime::open(
            &scratch.0,
            Mode::OpenExisting,
            RuntimeConfig::new(1).with_poll_interval_ms(10),
            handlers,
        )
        .unwrap();
        let launches = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&launches);
        let (same, created) = recorder
            .submit(
                &jobs,
                request("queued", b"old approved invocation"),
                Box::new(move |_| {
                    count.fetch_add(1, Ordering::SeqCst);
                    JobCompletion::succeeded("unexpected replay")
                }),
            )
            .unwrap();
        assert!(!created);
        assert_eq!(same.id, queued.id);
        assert_eq!(
            wait_final(&jobs, &interrupted.id).state,
            JobState::Interrupted
        );
        let failed = wait_final(&jobs, &queued.id);
        assert_eq!(failed.state, JobState::Failed);
        assert_eq!(failed.outcome_code.as_deref(), Some("exec_not_started"));
        assert_eq!(launches.load(Ordering::SeqCst), 0);
        jobs.shutdown();
    }
}
