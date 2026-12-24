//! Recording `exec_command` sessions in the durable job runtime.
//!
//! The job runtime settles a job from its handler's return value, so the
//! `exec_command` handler waits for the session outcome through this
//! recorder. The host registers [`ExecJobRecorder::handler`] under
//! [`EXEC_COMMAND_KIND`] before opening the runtime and passes the same
//! recorder to [`crate::ExecManager::with_jobs`]. Without a wired runtime no
//! job is submitted.

use comgu_jobs::{HandlerRegistry, InvalidRequest, JobCompletion, JobContext, JobHandler};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub const EXEC_COMMAND_KIND: &str = "exec_command";
const WAIT_SLICE: Duration = Duration::from_millis(25);

type CancelHook = Box<dyn Fn() + Send + Sync>;

struct PendingJob {
    outcome: Mutex<Option<JobCompletion>>,
    changed: Condvar,
    cancel: CancelHook,
}

struct RecorderState {
    pending: HashMap<String, Arc<PendingJob>>,
    closed: bool,
}

struct RecorderInner {
    state: Mutex<RecorderState>,
    changed: Condvar,
}

impl RecorderInner {
    fn remove(&self, job_id: &str) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.pending.remove(job_id);
    }
}

/// Connects exec sessions to the durable job runtime.
#[derive(Clone)]
pub struct ExecJobRecorder {
    inner: Arc<RecorderInner>,
}

impl Default for ExecJobRecorder {
    fn default() -> Self {
        Self::new()
    }
}

impl ExecJobRecorder {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RecorderInner {
                state: Mutex::new(RecorderState {
                    pending: HashMap::new(),
                    closed: false,
                }),
                changed: Condvar::new(),
            }),
        }
    }

    /// Registers the `exec_command` handler in a runtime's handler registry.
    pub fn register(&self, handlers: &mut HandlerRegistry) -> Result<(), InvalidRequest> {
        handlers.register(EXEC_COMMAND_KIND, self.handler())?;
        Ok(())
    }

    /// The handler to register under [`EXEC_COMMAND_KIND`].
    pub fn handler(&self) -> ExecJobHandler {
        ExecJobHandler {
            inner: Arc::clone(&self.inner),
        }
    }

    pub(crate) fn attach(&self, job_id: &str, cancel: CancelHook) {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.pending.insert(
            job_id.to_owned(),
            Arc::new(PendingJob {
                outcome: Mutex::new(None),
                changed: Condvar::new(),
                cancel,
            }),
        );
        self.inner.changed.notify_all();
    }

    pub(crate) fn complete(&self, job_id: &str, completion: JobCompletion) {
        let pending = {
            let state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            state.pending.get(job_id).cloned()
        };
        if let Some(pending) = pending {
            let mut outcome = pending
                .outcome
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if outcome.is_none() {
                *outcome = Some(completion);
            }
            pending.changed.notify_all();
        }
    }

    /// Releases any handler still waiting for a session outcome.
    pub fn shutdown(&self) {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.closed = true;
        self.inner.changed.notify_all();
        let pending: Vec<Arc<PendingJob>> = state.pending.drain().map(|(_, job)| job).collect();
        drop(state);
        for job in pending {
            let mut outcome = job
                .outcome
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if outcome.is_none() {
                *outcome = Some(JobCompletion::cancelled("exec session closed"));
            }
            job.changed.notify_all();
        }
    }
}

/// Job handler that waits for one exec session's outcome.
pub struct ExecJobHandler {
    inner: Arc<RecorderInner>,
}

impl JobHandler for ExecJobHandler {
    fn execute(&self, ctx: &JobContext, _payload: &[u8]) -> JobCompletion {
        let job_id = ctx.job_id();
        let pending = {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            loop {
                if let Some(pending) = state.pending.get(job_id) {
                    break Some(Arc::clone(pending));
                }
                if state.closed || ctx.is_cancelled() {
                    break None;
                }
                let (next, _) = self
                    .inner
                    .changed
                    .wait_timeout(state, WAIT_SLICE)
                    .unwrap_or_else(|error| error.into_inner());
                state = next;
            }
        };
        let Some(pending) = pending else {
            return JobCompletion::failed(
                "exec_unrecorded",
                "exec session was not attached to this job",
            );
        };
        let mut outcome = pending
            .outcome
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        loop {
            if let Some(completion) = outcome.take() {
                drop(outcome);
                self.inner.remove(job_id);
                return completion;
            }
            if ctx.is_cancelled() {
                drop(outcome);
                (pending.cancel)();
                self.inner.remove(job_id);
                return JobCompletion::cancelled("cancelled");
            }
            let (next, _) = pending
                .changed
                .wait_timeout(outcome, WAIT_SLICE)
                .unwrap_or_else(|error| error.into_inner());
            outcome = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use comgu_jobs::{EffectClass, JobRuntime, Mode, RuntimeConfig, SubmitRequest};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;

    fn temp_profile(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = match std::env::var_os("COMGU_TEST_TMP") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => std::env::temp_dir(),
        };
        std::fs::create_dir_all(&base).unwrap();
        // The job store refuses paths with symlink components (macOS /var and
        // /tmp are symlinks), so resolve the base before creating the profile.
        #[cfg(unix)]
        let base = base.canonicalize().unwrap();
        let path = base.join(format!(
            "comgu-exec-jobs-{label}-{}-{}",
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
        path
    }

    #[test]
    fn handler_settles_with_the_attached_outcome() {
        let profile = temp_profile("settle");
        let recorder = ExecJobRecorder::new();
        let mut handlers = HandlerRegistry::new();
        recorder.register(&mut handlers).unwrap();
        let (runtime, _) = JobRuntime::open(
            &profile,
            Mode::CreateNew,
            RuntimeConfig::new(1).with_poll_interval_ms(5),
            handlers,
        )
        .unwrap();
        let runtime = Arc::new(runtime);
        let submitted = runtime
            .submit(
                SubmitRequest::new("exec-test-1", EXEC_COMMAND_KIND, EffectClass::SideEffecting)
                    .with_payload(b"{\"command\":\"x\",\"cwd\":\"/project\"}".to_vec()),
            )
            .unwrap();
        let job_id = submitted.job.id.clone();
        recorder.attach(&job_id, Box::new(|| {}));
        recorder.complete(
            &job_id,
            JobCompletion::succeeded("exit code: 0; output: ok"),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let job = runtime.get(&job_id).unwrap().unwrap();
            if job.state == comgu_jobs::JobState::Succeeded {
                assert_eq!(job.outcome_code.as_deref(), Some("succeeded"));
                assert_eq!(
                    job.outcome_detail.as_deref(),
                    Some("exit code: 0; output: ok")
                );
                break;
            }
            assert!(Instant::now() < deadline, "job did not settle: {job:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
        runtime.shutdown();
        let _ = std::fs::remove_dir_all(&profile);
    }
}
