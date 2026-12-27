//! Bounded worker runtime driving durable jobs through their lifecycle.
//!
//! The runtime owns a fixed pool of worker threads (bounded concurrency) and
//! one supervisor thread for heartbeats, deadlines and cancel requests. All
//! durable state lives in `JobStore`; the runtime never publishes a transition
//! before its commit succeeds and never replays an interrupted job.

use std::collections::{BTreeSet, HashMap};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::model::{
    CancelOutcome, EffectClass, Heartbeat, InvalidRequest, JobCompletion, JobError, JobRecord,
    JobState, MAX_CONCURRENT, MAX_LEASE_MS, MAX_POLL_MS, MAX_SHUTDOWN_GRACE_MS, OUTCOME_FAILED,
    OUTCOME_HANDLER_PANICKED, OUTCOME_INTERRUPTED, ReconcileEvidence, RecoveryReport,
    SubmitRequest, SubmitResult, valid_kind,
};
use crate::store::{JobStore, Mode};

pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0)
    })
}

#[derive(Clone)]
pub struct RuntimeConfig {
    pub max_concurrent: usize,
    pub lease_ms: u64,
    pub heartbeat_interval_ms: u64,
    pub poll_interval_ms: u64,
    pub shutdown_grace_ms: u64,
    pub clock: Clock,
}

impl RuntimeConfig {
    pub fn new(max_concurrent: usize) -> Self {
        Self {
            max_concurrent,
            lease_ms: 30_000,
            heartbeat_interval_ms: 5_000,
            poll_interval_ms: 250,
            shutdown_grace_ms: 2_000,
            clock: system_clock(),
        }
    }

    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    pub fn with_lease_ms(mut self, lease_ms: u64) -> Self {
        self.lease_ms = lease_ms;
        self
    }

    pub fn with_heartbeat_interval_ms(mut self, heartbeat_interval_ms: u64) -> Self {
        self.heartbeat_interval_ms = heartbeat_interval_ms;
        self
    }

    pub fn with_poll_interval_ms(mut self, poll_interval_ms: u64) -> Self {
        self.poll_interval_ms = poll_interval_ms;
        self
    }

    pub fn with_shutdown_grace_ms(mut self, shutdown_grace_ms: u64) -> Self {
        self.shutdown_grace_ms = shutdown_grace_ms;
        self
    }

    fn validate(&self) -> Result<(), JobError> {
        let valid = (1..=MAX_CONCURRENT).contains(&self.max_concurrent)
            && (1..=MAX_LEASE_MS).contains(&self.lease_ms)
            && (1..=self.lease_ms).contains(&self.heartbeat_interval_ms)
            && (1..=MAX_POLL_MS).contains(&self.poll_interval_ms)
            && self.shutdown_grace_ms <= MAX_SHUTDOWN_GRACE_MS;
        if valid {
            Ok(())
        } else {
            Err(JobError::InvalidRequest(InvalidRequest::Config))
        }
    }
}

#[derive(Clone, Default)]
pub struct CancelSignal {
    inner: Arc<(Mutex<bool>, Condvar)>,
}

impl CancelSignal {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        let (lock, cvar) = &*self.inner;
        let mut cancelled = lock.lock().unwrap_or_else(|error| error.into_inner());
        *cancelled = true;
        cvar.notify_all();
    }

    pub fn is_cancelled(&self) -> bool {
        let (lock, _) = &*self.inner;
        *lock.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub fn wait_timeout(&self, timeout: Duration) -> bool {
        let (lock, cvar) = &*self.inner;
        let cancelled = lock.lock().unwrap_or_else(|error| error.into_inner());
        if *cancelled {
            return true;
        }
        let (cancelled, _) = cvar
            .wait_timeout(cancelled, timeout)
            .unwrap_or_else(|error| error.into_inner());
        *cancelled
    }
}

pub struct JobContext {
    job_id: String,
    attempt: u32,
    deadline_at: u64,
    cancel: CancelSignal,
    clock: Clock,
    admission: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl JobContext {
    pub fn job_id(&self) -> &str {
        &self.job_id
    }

    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    pub fn deadline_at(&self) -> u64 {
        self.deadline_at
    }

    pub fn now(&self) -> u64 {
        (self.clock)()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Recheck the exact committed running attempt, cancel request and
    /// deadline immediately before an external side-effect admission. This
    /// does not authorize any other operation or reconstruct a launch.
    pub fn admission_authority(&self) -> Arc<dyn Fn() -> bool + Send + Sync> {
        Arc::clone(&self.admission)
    }

    pub fn cancellation(&self) -> CancelSignal {
        self.cancel.clone()
    }

    pub fn wait_for_cancel(&self, timeout: Duration) -> bool {
        self.cancel.wait_timeout(timeout)
    }
}

pub trait JobHandler: Send + Sync + 'static {
    fn execute(&self, ctx: &JobContext, payload: &[u8]) -> JobCompletion;
}

impl<F> JobHandler for F
where
    F: Fn(&JobContext, &[u8]) -> JobCompletion + Send + Sync + 'static,
{
    fn execute(&self, ctx: &JobContext, payload: &[u8]) -> JobCompletion {
        self(ctx, payload)
    }
}

#[derive(Default)]
pub struct HandlerRegistry {
    handlers: HashMap<String, Arc<dyn JobHandler>>,
}

impl HandlerRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &mut self,
        kind: impl Into<String>,
        handler: impl JobHandler,
    ) -> Result<&mut Self, InvalidRequest> {
        let kind = kind.into();
        if !valid_kind(&kind) {
            return Err(InvalidRequest::Kind);
        }
        self.handlers.insert(kind, Arc::new(handler));
        Ok(self)
    }

    pub fn get(&self, kind: &str) -> Option<Arc<dyn JobHandler>> {
        self.handlers.get(kind).cloned()
    }

    pub fn kinds(&self) -> BTreeSet<String> {
        self.handlers.keys().cloned().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.handlers.is_empty()
    }

    fn into_map(self) -> HashMap<String, Arc<dyn JobHandler>> {
        self.handlers
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TickReport {
    pub timed_out: Vec<String>,
    pub cancel_requested: Vec<String>,
    pub lost: Vec<String>,
}

struct RunningEntry {
    attempt: u32,
    cancel: CancelSignal,
    last_heartbeat_at: u64,
}

struct SignalState {
    stop: bool,
    work_epoch: u64,
}

struct RuntimeInner {
    store: Mutex<JobStore>,
    config: RuntimeConfig,
    handlers: HashMap<String, Arc<dyn JobHandler>>,
    kinds: BTreeSet<String>,
    running: Mutex<HashMap<String, RunningEntry>>,
    signal: Mutex<SignalState>,
    signal_cv: Condvar,
    closed: AtomicBool,
}

impl RuntimeInner {
    fn is_stopped(&self) -> bool {
        self.signal
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .stop
    }
}

enum Settlement {
    Completion(JobCompletion),
    Interrupt { code: String, detail: String },
}

pub struct JobRuntime {
    activity_outputs: crate::activity::OutputRegistry,
    inner: Arc<RuntimeInner>,
    workers: Mutex<Vec<JoinHandle<()>>>,
    supervisor: Mutex<Option<JoinHandle<()>>>,
    shutdown_done: AtomicBool,
}

impl JobRuntime {
    pub fn with_activity_filter(mut self, filter: crate::presentation::ActivityFilter) -> Self {
        self.activity_outputs.1 = filter;
        self
    }
    pub fn activity_outputs(&self) -> crate::activity::OutputRegistry {
        self.activity_outputs.clone()
    }

    /// Open the durable job store and start the bounded worker pool.
    ///
    /// `Mode::OpenExisting` performs startup recovery before any worker
    /// starts: running side-effecting jobs become `INTERRUPTED` and are never
    /// replayed; running read-only jobs with attempts left are re-queued.
    pub fn open(
        profile: &Path,
        mode: Mode,
        config: RuntimeConfig,
        handlers: HandlerRegistry,
    ) -> Result<(Self, RecoveryReport), JobError> {
        config.validate()?;
        let store = JobStore::open(profile, mode)?;
        let now = (config.clock)();
        let (store, report) = match mode {
            Mode::OpenExisting => store.recover(now)?,
            Mode::CreateNew => (store, RecoveryReport::default()),
        };
        let kinds = handlers.kinds();
        let inner = Arc::new(RuntimeInner {
            store: Mutex::new(store),
            config,
            handlers: handlers.into_map(),
            kinds,
            running: Mutex::new(HashMap::new()),
            signal: Mutex::new(SignalState {
                stop: false,
                work_epoch: 0,
            }),
            signal_cv: Condvar::new(),
            closed: AtomicBool::new(false),
        });
        let mut workers = Vec::with_capacity(inner.config.max_concurrent);
        for _ in 0..inner.config.max_concurrent {
            let worker_inner = Arc::clone(&inner);
            let spawned = thread::Builder::new()
                .name("comgu-job-worker".to_owned())
                .spawn(move || worker_loop(worker_inner));
            match spawned {
                Ok(handle) => workers.push(handle),
                Err(_) => {
                    stop_and_join(&inner, workers);
                    return Err(JobError::Unavailable);
                }
            }
        }
        let supervisor_inner = Arc::clone(&inner);
        let supervisor = match thread::Builder::new()
            .name("comgu-job-supervisor".to_owned())
            .spawn(move || supervisor_loop(supervisor_inner))
        {
            Ok(handle) => handle,
            Err(_) => {
                stop_and_join(&inner, workers);
                return Err(JobError::Unavailable);
            }
        };
        inner.signal_cv.notify_all();
        Ok((
            Self {
                inner,
                activity_outputs: Default::default(),
                workers: Mutex::new(workers),
                supervisor: Mutex::new(Some(supervisor)),
                shutdown_done: AtomicBool::new(false),
            },
            report,
        ))
    }

    pub fn submit(&self, request: SubmitRequest) -> Result<SubmitResult, JobError> {
        self.ensure_open()?;
        let now = (self.inner.config.clock)();
        let result = {
            let mut store = self
                .inner
                .store
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            store.submit(&request, now)?
        };
        if result.created {
            let mut state = self
                .inner
                .signal
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            state.work_epoch = state.work_epoch.wrapping_add(1);
            self.inner.signal_cv.notify_all();
        }
        Ok(result)
    }

    pub fn existing_receipt(&self, request: &SubmitRequest) -> Result<Option<JobRecord>, JobError> {
        self.ensure_open()?;
        self.inner
            .store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .existing_receipt(request)
    }

    pub fn get(&self, id: &str) -> Result<Option<JobRecord>, JobError> {
        self.ensure_open()?;
        let store = self
            .inner
            .store
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        store.get(id)
    }

    pub fn list(&self, limit: usize) -> Result<Vec<JobRecord>, JobError> {
        self.ensure_open()?;
        let store = self
            .inner
            .store
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        store.list(limit)
    }

    pub fn cancel(&self, id: &str) -> Result<CancelOutcome, JobError> {
        self.ensure_open()?;
        let now = (self.inner.config.clock)();
        let outcome = {
            let mut store = self
                .inner
                .store
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            store.request_cancel(id, now)?
        };
        if matches!(outcome, CancelOutcome::Requested(_)) {
            let running = self
                .inner
                .running
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(entry) = running.get(id) {
                entry.cancel.cancel();
            }
        }
        Ok(outcome)
    }

    pub fn reconcile(&self, id: &str, evidence: ReconcileEvidence) -> Result<JobRecord, JobError> {
        self.ensure_open()?;
        let now = (self.inner.config.clock)();
        let mut store = self
            .inner
            .store
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        store.reconcile(id, &evidence, now)
    }

    /// Run one maintenance pass synchronously: expire deadlines, heartbeat
    /// local jobs and surface cancel requests.
    pub fn tick(&self) -> Result<TickReport, JobError> {
        self.ensure_open()?;
        maintenance(&self.inner)
    }

    /// Stop accepting work and shut down using the configured grace period.
    pub fn shutdown(&self) {
        self.shutdown_with_grace(Duration::from_millis(self.inner.config.shutdown_grace_ms));
    }

    /// Stop accepting work, cancel running handlers and wait up to `grace`
    /// for them to settle. Jobs still running after the grace period are
    /// settled as `INTERRUPTED` (side-effecting) or re-queued (read-only with
    /// attempts left); their worker threads are detached.
    pub fn shutdown_with_grace(&self, grace: Duration) {
        if self.shutdown_done.swap(true, Ordering::SeqCst) {
            return;
        }
        {
            let mut state = self
                .inner
                .signal
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            state.stop = true;
            self.inner.signal_cv.notify_all();
        }
        let running: Vec<CancelSignal> = {
            let map = self
                .inner
                .running
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            map.values().map(|entry| entry.cancel.clone()).collect()
        };
        for cancel in &running {
            cancel.cancel();
        }
        if let Some(handle) = self
            .supervisor
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            let _ = handle.join();
        }
        let deadline = Instant::now() + grace;
        loop {
            let remaining = {
                let mut workers = self
                    .workers
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                let mut index = 0;
                while index < workers.len() {
                    if workers[index].is_finished() {
                        let handle = workers.swap_remove(index);
                        let _ = handle.join();
                    } else {
                        index += 1;
                    }
                }
                workers.len()
            };
            if remaining == 0 || Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
        let now = (self.inner.config.clock)();
        let still_running: Vec<(String, u32)> = {
            let map = self
                .inner
                .running
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            map.iter()
                .map(|(id, entry)| (id.clone(), entry.attempt))
                .collect()
        };
        if !still_running.is_empty() {
            let mut store = self
                .inner
                .store
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            for (id, attempt) in still_running {
                let Ok(Some(job)) = store.get(&id) else {
                    continue;
                };
                if job.state != JobState::Running || job.attempt != attempt {
                    continue;
                }
                match job.effect {
                    EffectClass::SideEffecting => {
                        let _ = store.interrupt(
                            &id,
                            attempt,
                            OUTCOME_INTERRUPTED,
                            "runtime shut down before the handler settled; outcome unknown; \
                             reconcile evidence before any retry",
                            now,
                        );
                    }
                    EffectClass::ReadOnly => {
                        if job.attempt < job.max_attempts {
                            let _ = store.requeue(&id, attempt, now);
                        } else {
                            let _ = store.interrupt(
                                &id,
                                attempt,
                                OUTCOME_INTERRUPTED,
                                "runtime shut down before the handler settled and no attempts \
                                 remain",
                                now,
                            );
                        }
                    }
                }
            }
        }
        let leftover = std::mem::take(
            &mut *self
                .workers
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
        );
        drop(leftover);
        self.inner.closed.store(true, Ordering::SeqCst);
    }

    fn ensure_open(&self) -> Result<(), JobError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(JobError::Unavailable);
        }
        if self.inner.is_stopped() {
            return Err(JobError::Unavailable);
        }
        Ok(())
    }
}

impl Drop for JobRuntime {
    fn drop(&mut self) {
        self.shutdown_with_grace(Duration::from_millis(0));
    }
}

fn stop_and_join(inner: &Arc<RuntimeInner>, workers: Vec<JoinHandle<()>>) {
    {
        let mut state = inner
            .signal
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.stop = true;
        inner.signal_cv.notify_all();
    }
    for handle in workers {
        let _ = handle.join();
    }
}

fn worker_loop(inner: Arc<RuntimeInner>) {
    loop {
        let claimed = {
            let state = inner
                .signal
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if state.stop {
                return;
            }
            let now = (inner.config.clock)();
            let mut store = inner
                .store
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            match store.claim_next(now, inner.config.lease_ms, &inner.kinds) {
                Ok(job) => job,
                // A proven rollback (for example a busy lock) is transient.
                Err(JobError::NotWritten) => None,
                Err(_) => return,
            }
        };
        match claimed {
            Some(job) => run_job(&inner, job),
            None => {
                let state = inner
                    .signal
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                if state.stop {
                    return;
                }
                let epoch = state.work_epoch;
                let (state, _) = inner
                    .signal_cv
                    .wait_timeout_while(
                        state,
                        Duration::from_millis(inner.config.poll_interval_ms),
                        |state| !state.stop && state.work_epoch == epoch,
                    )
                    .unwrap_or_else(|error| error.into_inner());
                if state.stop {
                    return;
                }
            }
        }
    }
}

fn run_job(inner: &Arc<RuntimeInner>, job: JobRecord) {
    let cancel = CancelSignal::new();
    let now = (inner.config.clock)();
    {
        let mut running = inner
            .running
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        running.insert(
            job.id.clone(),
            RunningEntry {
                attempt: job.attempt,
                cancel: cancel.clone(),
                last_heartbeat_at: now,
            },
        );
    }
    if inner.is_stopped() {
        {
            let mut running = inner
                .running
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            running.remove(&job.id);
        }
        let mut store = inner
            .store
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let _ = store.release_unstarted(&job.id, job.attempt, (inner.config.clock)());
        return;
    }
    // A cancellation can commit after claim_next but before RunningEntry
    // registration. Re-read durable state *after* registration so either the
    // already committed request or every subsequent request reaches this
    // attempt, without waiting for a maintenance heartbeat.
    let weak = Arc::downgrade(inner);
    let id = job.id.clone();
    let attempt = job.attempt;
    let admission: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
        let Some(inner) = weak.upgrade() else {
            return false;
        };
        if inner.is_stopped() {
            return false;
        }
        let now = (inner.config.clock)();
        inner.store.lock().is_ok_and(|store| {
            store.get(&id).is_ok_and(|record| {
                record.is_some_and(|record| {
                    record.state == JobState::Running
                        && record.attempt == attempt
                        && !record.cancel_requested
                        && record.deadline_at.is_some_and(|deadline| now < deadline)
                        && record.lease_expires_at.is_some_and(|lease| now < lease)
                })
            })
        })
    });
    if !admission() {
        cancel.cancel();
    }
    let ctx = JobContext {
        job_id: job.id.clone(),
        attempt: job.attempt,
        deadline_at: job.deadline_at.unwrap_or(u64::MAX),
        cancel: cancel.clone(),
        clock: inner.config.clock.clone(),
        admission,
    };
    let handler = inner.handlers.get(&job.kind).cloned();
    let settlement = match handler {
        Some(handler) => {
            match catch_unwind(AssertUnwindSafe(|| handler.execute(&ctx, &job.payload))) {
                Ok(completion) => Settlement::Completion(completion),
                Err(_) => {
                    if job.effect == EffectClass::SideEffecting {
                        Settlement::Interrupt {
                            code: OUTCOME_HANDLER_PANICKED.to_owned(),
                            detail: "handler panicked; outcome unknown; reconcile evidence before \
                                     any retry"
                                .to_owned(),
                        }
                    } else {
                        Settlement::Completion(JobCompletion::Failed {
                            code: OUTCOME_HANDLER_PANICKED.to_owned(),
                            detail: "handler panicked".to_owned(),
                        })
                    }
                }
            }
        }
        None => Settlement::Completion(JobCompletion::Failed {
            code: OUTCOME_FAILED.to_owned(),
            detail: "no handler registered for job kind".to_owned(),
        }),
    };
    let mut retries = 0;
    loop {
        let settle_now = (inner.config.clock)();
        let result = {
            let mut store = inner
                .store
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            match &settlement {
                Settlement::Completion(completion) => {
                    store.settle(&job.id, job.attempt, completion, settle_now)
                }
                Settlement::Interrupt { code, detail } => {
                    store.interrupt(&job.id, job.attempt, code, detail, settle_now)
                }
            }
        };
        // A proven rollback did not publish anything, so retrying the same
        // settlement is safe. An ambiguous commit poisons the store instead.
        if result == Err(JobError::NotWritten) && retries < 2 {
            retries += 1;
            thread::sleep(Duration::from_millis(5));
            continue;
        }
        break;
    }
    {
        let mut running = inner
            .running
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        running.remove(&job.id);
    }
}

fn supervisor_loop(inner: Arc<RuntimeInner>) {
    loop {
        {
            let state = inner
                .signal
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if state.stop {
                return;
            }
            let (state, _) = inner
                .signal_cv
                .wait_timeout(state, Duration::from_millis(inner.config.poll_interval_ms))
                .unwrap_or_else(|error| error.into_inner());
            if state.stop {
                return;
            }
        }
        match maintenance(&inner) {
            Ok(_) | Err(JobError::NotWritten) => {}
            Err(_) => return,
        }
    }
}

fn maintenance(inner: &RuntimeInner) -> Result<TickReport, JobError> {
    let now = (inner.config.clock)();
    let mut report = TickReport::default();
    let local: Vec<(String, u32, CancelSignal, u64)> = {
        let running = inner
            .running
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        running
            .iter()
            .map(|(id, entry)| {
                (
                    id.clone(),
                    entry.attempt,
                    entry.cancel.clone(),
                    entry.last_heartbeat_at,
                )
            })
            .collect()
    };
    if local.is_empty() {
        let store = inner
            .store
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !store.has_running()? {
            return Ok(report);
        }
    }
    let mut store = inner
        .store
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let expired = store.expire_timeouts(now)?;
    let mut finished_ids: Vec<String> = Vec::new();
    for job in &expired {
        report.timed_out.push(job.id.clone());
        finished_ids.push(job.id.clone());
        if let Some((_, _, cancel, _)) = local.iter().find(|(id, _, _, _)| id == &job.id) {
            cancel.cancel();
        }
    }
    let mut heartbeats: Vec<(String, u64)> = Vec::new();
    for (id, attempt, cancel, last) in &local {
        if finished_ids.iter().any(|done| done == id) {
            continue;
        }
        if now < last.saturating_add(inner.config.heartbeat_interval_ms) {
            continue;
        }
        match store.heartbeat(id, *attempt, now, inner.config.lease_ms)? {
            Heartbeat::Extended => heartbeats.push((id.clone(), now)),
            Heartbeat::CancelRequested => {
                cancel.cancel();
                report.cancel_requested.push(id.clone());
                heartbeats.push((id.clone(), now));
            }
            Heartbeat::Lost => {
                cancel.cancel();
                report.lost.push(id.clone());
                finished_ids.push(id.clone());
            }
        }
    }
    drop(store);
    if !heartbeats.is_empty() || !finished_ids.is_empty() {
        let mut running = inner
            .running
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        for (id, at) in heartbeats {
            if let Some(entry) = running.get_mut(&id) {
                entry.last_heartbeat_at = at;
            }
        }
        for id in finished_ids {
            running.remove(&id);
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests;
