use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use super::*;
use crate::model::*;
use crate::store::JobStore;
use crate::test_support::{ManualClock, TempProfile, wait_for, wait_for_state};

#[derive(Clone, Default)]
struct Gate {
    inner: Arc<(Mutex<bool>, Condvar)>,
}

impl Gate {
    fn new() -> Self {
        Self::default()
    }

    fn release(&self) {
        let (lock, cvar) = &*self.inner;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }

    fn wait(&self) {
        let (lock, cvar) = &*self.inner;
        let mut released = lock.lock().unwrap();
        while !*released {
            released = cvar.wait(released).unwrap();
        }
    }
}

#[test]
fn runtime_runs_jobs_to_success_and_failure() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let mut handlers = HandlerRegistry::new();
    handlers
        .register("ok", |_ctx: &JobContext, payload: &[u8]| {
            JobCompletion::succeeded(format!("handled {}", String::from_utf8_lossy(payload)))
        })
        .unwrap();
    handlers
        .register("fail", |_ctx: &JobContext, _payload: &[u8]| {
            JobCompletion::failed("provider_down", "upstream refused")
        })
        .unwrap();
    let config = RuntimeConfig::new(2)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    let (runtime, report) =
        JobRuntime::open(&profile.0, Mode::CreateNew, config, handlers).unwrap();
    assert!(report.is_empty());
    let ok = runtime
        .submit(
            SubmitRequest::new("key-ok", "ok", EffectClass::ReadOnly)
                .with_payload(b"data".to_vec()),
        )
        .unwrap();
    let fail = runtime
        .submit(SubmitRequest::new(
            "key-fail",
            "fail",
            EffectClass::SideEffecting,
        ))
        .unwrap();
    let ok_done = wait_for_state(&runtime, &ok.job.id, JobState::Succeeded);
    assert_eq!(ok_done.attempt, 1);
    assert_eq!(ok_done.outcome_code.as_deref(), Some(OUTCOME_SUCCEEDED));
    assert_eq!(ok_done.outcome_detail.as_deref(), Some("handled data"));
    assert_eq!(ok_done.started_at, Some(1_000));
    assert_eq!(ok_done.finished_at, Some(1_000));
    let fail_done = wait_for_state(&runtime, &fail.job.id, JobState::Failed);
    assert_eq!(fail_done.outcome_code.as_deref(), Some("provider_down"));
    assert_eq!(
        fail_done.outcome_detail.as_deref(),
        Some("upstream refused")
    );
    runtime.shutdown();
    drop(runtime);
    let store = JobStore::open(&profile.0, Mode::OpenExisting).unwrap();
    assert_eq!(
        store.get(&ok.job.id).unwrap().unwrap().state,
        JobState::Succeeded
    );
    assert_eq!(
        store.get(&fail.job.id).unwrap().unwrap().state,
        JobState::Failed
    );
}

#[test]
fn runtime_bounded_concurrency_and_fifo() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let gate = Gate::new();
    let active = Arc::new(AtomicUsize::new(0));
    let max_active = Arc::new(AtomicUsize::new(0));
    let started = Arc::new(AtomicUsize::new(0));
    let mut handlers = HandlerRegistry::new();
    {
        let gate = gate.clone();
        let active = Arc::clone(&active);
        let max_active = Arc::clone(&max_active);
        let started = Arc::clone(&started);
        handlers
            .register("gate", move |_ctx: &JobContext, _payload: &[u8]| {
                let now_active = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_active.fetch_max(now_active, Ordering::SeqCst);
                started.fetch_add(1, Ordering::SeqCst);
                gate.wait();
                active.fetch_sub(1, Ordering::SeqCst);
                JobCompletion::succeeded("released")
            })
            .unwrap();
    }
    let config = RuntimeConfig::new(2)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    let (runtime, _) = JobRuntime::open(&profile.0, Mode::CreateNew, config, handlers).unwrap();
    let mut ids = Vec::new();
    for index in 0..5 {
        ids.push(
            runtime
                .submit(SubmitRequest::new(
                    format!("key-{index}"),
                    "gate",
                    EffectClass::ReadOnly,
                ))
                .unwrap()
                .job
                .id,
        );
    }
    assert!(wait_for(
        || started.load(Ordering::SeqCst) == 2,
        Duration::from_secs(5)
    ));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(max_active.load(Ordering::SeqCst), 2);
    assert_eq!(
        runtime.get(&ids[0]).unwrap().unwrap().state,
        JobState::Running
    );
    assert_eq!(
        runtime.get(&ids[1]).unwrap().unwrap().state,
        JobState::Running
    );
    for id in &ids[2..] {
        assert_eq!(runtime.get(id).unwrap().unwrap().state, JobState::Queued);
    }
    gate.release();
    for id in &ids {
        wait_for_state(&runtime, id, JobState::Succeeded);
    }
    assert_eq!(max_active.load(Ordering::SeqCst), 2);
    runtime.shutdown();
}

#[test]
fn runtime_cancel_queued_and_running() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let started = Arc::new(AtomicBool::new(false));
    let quick_runs = Arc::new(AtomicUsize::new(0));
    let mut handlers = HandlerRegistry::new();
    {
        let started = Arc::clone(&started);
        handlers
            .register("block", move |ctx: &JobContext, _payload: &[u8]| {
                started.store(true, Ordering::SeqCst);
                ctx.wait_for_cancel(Duration::from_secs(5));
                JobCompletion::cancelled("stopped by request")
            })
            .unwrap();
    }
    {
        let quick_runs = Arc::clone(&quick_runs);
        handlers
            .register("quick", move |_ctx: &JobContext, _payload: &[u8]| {
                quick_runs.fetch_add(1, Ordering::SeqCst);
                JobCompletion::succeeded("ran")
            })
            .unwrap();
    }
    let config = RuntimeConfig::new(1)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    let (runtime, _) = JobRuntime::open(&profile.0, Mode::CreateNew, config, handlers).unwrap();
    let block = runtime
        .submit(SubmitRequest::new(
            "key-block",
            "block",
            EffectClass::SideEffecting,
        ))
        .unwrap()
        .job;
    let quick = runtime
        .submit(SubmitRequest::new(
            "key-quick",
            "quick",
            EffectClass::ReadOnly,
        ))
        .unwrap()
        .job;
    assert!(wait_for(
        || started.load(Ordering::SeqCst),
        Duration::from_secs(5)
    ));
    assert_eq!(
        runtime.get(&block.id).unwrap().unwrap().state,
        JobState::Running
    );
    let queued_cancel = runtime.cancel(&quick.id).unwrap();
    assert!(
        matches!(queued_cancel, CancelOutcome::Cancelled(ref job) if job.state == JobState::Cancelled)
    );
    let running_cancel = runtime.cancel(&block.id).unwrap();
    assert!(matches!(running_cancel, CancelOutcome::Requested(ref job) if job.cancel_requested));
    let done = wait_for_state(&runtime, &block.id, JobState::Cancelled);
    assert_eq!(done.outcome_code.as_deref(), Some(OUTCOME_CANCELLED));
    assert_eq!(done.outcome_detail.as_deref(), Some("stopped by request"));
    assert_eq!(quick_runs.load(Ordering::SeqCst), 0);
    assert_eq!(
        runtime.get(&quick.id).unwrap().unwrap().state,
        JobState::Cancelled
    );
    runtime.shutdown();
}

#[test]
fn runtime_completion_wins_cancel_race() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let started = Arc::new(AtomicBool::new(false));
    let release = Gate::new();
    let mut handlers = HandlerRegistry::new();
    {
        let started = Arc::clone(&started);
        let release = release.clone();
        handlers
            .register("finish", move |_ctx: &JobContext, _payload: &[u8]| {
                started.store(true, Ordering::SeqCst);
                release.wait();
                JobCompletion::succeeded("finished anyway")
            })
            .unwrap();
    }
    let config = RuntimeConfig::new(1)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    let (runtime, _) = JobRuntime::open(&profile.0, Mode::CreateNew, config, handlers).unwrap();
    let job = runtime
        .submit(SubmitRequest::new(
            "key",
            "finish",
            EffectClass::SideEffecting,
        ))
        .unwrap()
        .job;
    assert!(wait_for(
        || started.load(Ordering::SeqCst),
        Duration::from_secs(5)
    ));
    let cancel = runtime.cancel(&job.id).unwrap();
    assert!(matches!(cancel, CancelOutcome::Requested(_)));
    release.release();
    let done = wait_for_state(&runtime, &job.id, JobState::Succeeded);
    assert_eq!(done.outcome_detail.as_deref(), Some("finished anyway"));
    runtime.shutdown();
}

#[test]
fn runtime_timeout_marks_timed_out_and_signals_handler() {
    const WAIT: Duration = Duration::from_secs(30);
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let started = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut handlers = HandlerRegistry::new();
    {
        let started = Arc::clone(&started);
        let cancelled = Arc::clone(&cancelled);
        handlers
            .register("slow", move |ctx: &JobContext, _payload: &[u8]| {
                started.store(true, Ordering::SeqCst);
                let observed = ctx.wait_for_cancel(WAIT);
                cancelled.store(observed, Ordering::SeqCst);
                JobCompletion::cancelled("late cancel")
            })
            .unwrap();
    }
    handlers
        .register("fast", |_ctx: &JobContext, _payload: &[u8]| {
            JobCompletion::succeeded("fast")
        })
        .unwrap();
    let config = RuntimeConfig::new(1)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    let (runtime, _) = JobRuntime::open(&profile.0, Mode::CreateNew, config, handlers).unwrap();
    let slow = runtime
        .submit(
            SubmitRequest::new("key-slow", "slow", EffectClass::SideEffecting).with_timeout_ms(100),
        )
        .unwrap()
        .job;
    assert!(wait_for(|| started.load(Ordering::SeqCst), WAIT));
    clock.advance(99);
    let report = runtime.tick().unwrap();
    assert!(report.timed_out.is_empty());
    assert_eq!(
        runtime.get(&slow.id).unwrap().unwrap().state,
        JobState::Running
    );
    clock.advance(1);
    let report = runtime.tick().unwrap();
    assert_eq!(report.timed_out, vec![slow.id.clone()]);
    let timed_out = wait_for_state(&runtime, &slow.id, JobState::TimedOut);
    assert_eq!(timed_out.finished_at, Some(1_100));
    assert_eq!(timed_out.outcome_code.as_deref(), Some(OUTCOME_TIMED_OUT));
    assert!(wait_for(|| cancelled.load(Ordering::SeqCst), WAIT));
    let fast = runtime
        .submit(SubmitRequest::new(
            "key-fast",
            "fast",
            EffectClass::ReadOnly,
        ))
        .unwrap()
        .job;
    let done = wait_for_state(&runtime, &fast.id, JobState::Succeeded);
    assert_eq!(done.outcome_detail.as_deref(), Some("fast"));
    assert_eq!(
        runtime.get(&slow.id).unwrap().unwrap().state,
        JobState::TimedOut
    );
    runtime.shutdown();
}

#[test]
fn runtime_heartbeat_extends_lease_and_detects_external_cancel() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let started = Arc::new(AtomicBool::new(false));
    let mut handlers = HandlerRegistry::new();
    {
        let started = Arc::clone(&started);
        handlers
            .register("wait", move |ctx: &JobContext, _payload: &[u8]| {
                started.store(true, Ordering::SeqCst);
                ctx.wait_for_cancel(Duration::from_secs(5));
                JobCompletion::cancelled("external cancel")
            })
            .unwrap();
    }
    let config = RuntimeConfig::new(1)
        .with_clock(clock.clock())
        .with_lease_ms(1_000)
        .with_heartbeat_interval_ms(200)
        .with_poll_interval_ms(60_000);
    let (runtime, _) = JobRuntime::open(&profile.0, Mode::CreateNew, config, handlers).unwrap();
    let job = runtime
        .submit(SubmitRequest::new(
            "key",
            "wait",
            EffectClass::SideEffecting,
        ))
        .unwrap()
        .job;
    assert!(wait_for(
        || started.load(Ordering::SeqCst),
        Duration::from_secs(5)
    ));
    let running = runtime.get(&job.id).unwrap().unwrap();
    assert_eq!(running.heartbeat_at, Some(1_000));
    assert_eq!(running.lease_expires_at, Some(2_000));
    clock.advance(200);
    let report = runtime.tick().unwrap();
    assert!(report.timed_out.is_empty());
    assert!(report.cancel_requested.is_empty());
    let extended = runtime.get(&job.id).unwrap().unwrap();
    assert_eq!(extended.heartbeat_at, Some(1_200));
    assert_eq!(extended.lease_expires_at, Some(2_200));
    let mut external = JobStore::open(&profile.0, Mode::OpenExisting).unwrap();
    let outcome = external.request_cancel(&job.id, 1_250).unwrap();
    assert!(matches!(outcome, CancelOutcome::Requested(_)));
    drop(external);
    clock.advance(200);
    let report = runtime.tick().unwrap();
    assert_eq!(report.cancel_requested, vec![job.id.clone()]);
    let done = wait_for_state(&runtime, &job.id, JobState::Cancelled);
    assert_eq!(done.outcome_detail.as_deref(), Some("external cancel"));
    runtime.shutdown();
}

#[test]
fn runtime_recovery_does_not_replay_interrupted_side_effecting_job() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let all: BTreeSet<String> = ["side".to_owned()].into_iter().collect();
    let side = store
        .submit(
            &SubmitRequest::new("key-side", "side", EffectClass::SideEffecting)
                .with_max_attempts(3),
            100,
        )
        .unwrap()
        .job;
    let queued = store
        .submit(
            &SubmitRequest::new("key-queued", "queued", EffectClass::ReadOnly),
            101,
        )
        .unwrap()
        .job;
    let claimed = store.claim_next(200, 1_000, &all).unwrap().unwrap();
    assert_eq!(claimed.id, side.id);
    drop(store);

    let runs = Arc::new(AtomicUsize::new(0));
    let mut handlers = HandlerRegistry::new();
    {
        let runs = Arc::clone(&runs);
        handlers
            .register("side", move |_ctx: &JobContext, _payload: &[u8]| {
                runs.fetch_add(1, Ordering::SeqCst);
                JobCompletion::succeeded("replayed!")
            })
            .unwrap();
    }
    handlers
        .register("queued", |_ctx: &JobContext, _payload: &[u8]| {
            JobCompletion::succeeded("queued ran")
        })
        .unwrap();
    let clock = ManualClock::new(5_000);
    let config = RuntimeConfig::new(2)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    let (runtime, report) =
        JobRuntime::open(&profile.0, Mode::OpenExisting, config, handlers).unwrap();
    assert_eq!(report.interrupted.len(), 1);
    assert_eq!(report.interrupted[0].id, side.id);
    let queued_done = wait_for_state(&runtime, &queued.id, JobState::Succeeded);
    assert_eq!(queued_done.outcome_detail.as_deref(), Some("queued ran"));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(runs.load(Ordering::SeqCst), 0);
    assert_eq!(
        runtime.get(&side.id).unwrap().unwrap().state,
        JobState::Interrupted
    );
    assert_eq!(
        runtime.reconcile(&side.id, ReconcileEvidence::unknown("no proof")),
        Err(JobError::InconclusiveEvidence)
    );
    assert_eq!(
        runtime.get(&side.id).unwrap().unwrap().state,
        JobState::Interrupted
    );
    let resolved = runtime
        .reconcile(&side.id, ReconcileEvidence::applied("external receipt"))
        .unwrap();
    assert_eq!(resolved.state, JobState::Succeeded);
    assert!(resolved.reconciled);
    assert_eq!(runs.load(Ordering::SeqCst), 0);
    runtime.shutdown();
}

#[test]
fn runtime_recovery_requeues_read_only_job_and_runs_it() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let all: BTreeSet<String> = ["read".to_owned()].into_iter().collect();
    let read = store
        .submit(
            &SubmitRequest::new("key-read", "read", EffectClass::ReadOnly).with_max_attempts(3),
            100,
        )
        .unwrap()
        .job;
    store.claim_next(200, 1_000, &all).unwrap().unwrap();
    drop(store);
    let runs = Arc::new(AtomicUsize::new(0));
    let mut handlers = HandlerRegistry::new();
    {
        let runs = Arc::clone(&runs);
        handlers
            .register("read", move |ctx: &JobContext, _payload: &[u8]| {
                runs.fetch_add(1, Ordering::SeqCst);
                JobCompletion::succeeded(format!("attempt {}", ctx.attempt()))
            })
            .unwrap();
    }
    let clock = ManualClock::new(5_000);
    let config = RuntimeConfig::new(1)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    let (runtime, report) =
        JobRuntime::open(&profile.0, Mode::OpenExisting, config, handlers).unwrap();
    assert_eq!(report.requeued.len(), 1);
    assert_eq!(report.requeued[0].id, read.id);
    let done = wait_for_state(&runtime, &read.id, JobState::Succeeded);
    assert_eq!(done.attempt, 2);
    assert_eq!(done.outcome_detail.as_deref(), Some("attempt 2"));
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    runtime.shutdown();
}

#[test]
fn runtime_handler_panic_interrupts_side_effecting_and_fails_read_only() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let mut handlers = HandlerRegistry::new();
    handlers
        .register(
            "panic",
            |_ctx: &JobContext, _payload: &[u8]| -> JobCompletion {
                panic!("handler exploded");
            },
        )
        .unwrap();
    let config = RuntimeConfig::new(2)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    let (runtime, _) = JobRuntime::open(&profile.0, Mode::CreateNew, config, handlers).unwrap();
    let side = runtime
        .submit(SubmitRequest::new(
            "key-side",
            "panic",
            EffectClass::SideEffecting,
        ))
        .unwrap()
        .job;
    let read = runtime
        .submit(SubmitRequest::new(
            "key-read",
            "panic",
            EffectClass::ReadOnly,
        ))
        .unwrap()
        .job;
    let side_done = wait_for_state(&runtime, &side.id, JobState::Interrupted);
    assert_eq!(
        side_done.outcome_code.as_deref(),
        Some(OUTCOME_HANDLER_PANICKED)
    );
    assert!(!side_done.reconciled);
    let read_done = wait_for_state(&runtime, &read.id, JobState::Failed);
    assert_eq!(
        read_done.outcome_code.as_deref(),
        Some(OUTCOME_HANDLER_PANICKED)
    );
    runtime.shutdown();
}

#[test]
fn runtime_shutdown_cancels_and_settles_stuck_jobs() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let started = Arc::new(AtomicBool::new(false));
    let release = Gate::new();
    let mut handlers = HandlerRegistry::new();
    {
        let started = Arc::clone(&started);
        let release = release.clone();
        handlers
            .register("stuck", move |_ctx: &JobContext, _payload: &[u8]| {
                started.store(true, Ordering::SeqCst);
                release.wait();
                JobCompletion::succeeded("too late")
            })
            .unwrap();
    }
    let config = RuntimeConfig::new(1)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000)
        .with_shutdown_grace_ms(50);
    let (runtime, _) = JobRuntime::open(&profile.0, Mode::CreateNew, config, handlers).unwrap();
    let job = runtime
        .submit(SubmitRequest::new(
            "key",
            "stuck",
            EffectClass::SideEffecting,
        ))
        .unwrap()
        .job;
    assert!(wait_for(
        || started.load(Ordering::SeqCst),
        Duration::from_secs(5)
    ));
    runtime.shutdown();
    assert_eq!(runtime.get(&job.id), Err(JobError::Unavailable));
    assert_eq!(
        runtime.submit(SubmitRequest::new(
            "key-2",
            "stuck",
            EffectClass::SideEffecting
        )),
        Err(JobError::Unavailable)
    );
    let store = JobStore::open(&profile.0, Mode::OpenExisting).unwrap();
    let interrupted = store.get(&job.id).unwrap().unwrap();
    assert_eq!(interrupted.state, JobState::Interrupted);
    assert_eq!(
        interrupted.outcome_code.as_deref(),
        Some(OUTCOME_INTERRUPTED)
    );
    drop(store);
    release.release();
    drop(runtime);
}

#[test]
fn runtime_unknown_kind_stays_queued() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let mut handlers = HandlerRegistry::new();
    handlers
        .register("known", |_ctx: &JobContext, _payload: &[u8]| {
            JobCompletion::succeeded("ok")
        })
        .unwrap();
    let config = RuntimeConfig::new(1)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    let (runtime, _) = JobRuntime::open(&profile.0, Mode::CreateNew, config, handlers).unwrap();
    let unknown = runtime
        .submit(SubmitRequest::new(
            "key-unknown",
            "unknown",
            EffectClass::SideEffecting,
        ))
        .unwrap()
        .job;
    let known = runtime
        .submit(SubmitRequest::new(
            "key-known",
            "known",
            EffectClass::ReadOnly,
        ))
        .unwrap()
        .job;
    wait_for_state(&runtime, &known.id, JobState::Succeeded);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        runtime.get(&unknown.id).unwrap().unwrap().state,
        JobState::Queued
    );
    runtime.shutdown();
}

#[test]
fn runtime_submit_dedupe_and_conflict() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let mut handlers = HandlerRegistry::new();
    handlers
        .register("work", |_ctx: &JobContext, _payload: &[u8]| {
            JobCompletion::succeeded("ok")
        })
        .unwrap();
    let config = RuntimeConfig::new(1)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    let (runtime, _) = JobRuntime::open(&profile.0, Mode::CreateNew, config, handlers).unwrap();
    let spec = SubmitRequest::new("key", "work", EffectClass::ReadOnly);
    let first = runtime.submit(spec.clone()).unwrap();
    assert!(first.created);
    let duplicate = runtime.submit(spec).unwrap();
    assert!(!duplicate.created);
    assert_eq!(duplicate.job.id, first.job.id);
    assert_eq!(
        runtime.submit(SubmitRequest::new(
            "key",
            "work",
            EffectClass::SideEffecting
        )),
        Err(JobError::Conflict)
    );
    wait_for_state(&runtime, &first.job.id, JobState::Succeeded);
    runtime.shutdown();
}

#[test]
fn runtime_concurrent_duplicate_submits_return_one_job() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let mut handlers = HandlerRegistry::new();
    handlers
        .register("work", |_ctx: &JobContext, _payload: &[u8]| {
            JobCompletion::succeeded("ok")
        })
        .unwrap();
    let config = RuntimeConfig::new(2)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    let (runtime, _) = JobRuntime::open(&profile.0, Mode::CreateNew, config, handlers).unwrap();
    let runtime = Arc::new(runtime);
    let mut threads = Vec::new();
    for _ in 0..4 {
        let runtime = Arc::clone(&runtime);
        threads.push(std::thread::spawn(move || {
            runtime
                .submit(SubmitRequest::new(
                    "same-key",
                    "work",
                    EffectClass::ReadOnly,
                ))
                .unwrap()
        }));
    }
    let results: Vec<SubmitResult> = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    let ids: BTreeSet<String> = results.iter().map(|result| result.job.id.clone()).collect();
    assert_eq!(ids.len(), 1);
    assert_eq!(results.iter().filter(|result| result.created).count(), 1);
    assert_eq!(runtime.list(10).unwrap().len(), 1);
    runtime.shutdown();
}

#[test]
fn runtime_invalid_config_and_handlers() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let mut handlers = HandlerRegistry::new();
    assert_eq!(
        handlers
            .register("", |_ctx: &JobContext, _payload: &[u8]| {
                JobCompletion::succeeded("x")
            })
            .err(),
        Some(InvalidRequest::Kind)
    );
    assert!(handlers.is_empty());
    handlers
        .register("work", |_ctx: &JobContext, _payload: &[u8]| {
            JobCompletion::succeeded("x")
        })
        .unwrap();
    assert!(handlers.get("work").is_some());
    assert_eq!(handlers.kinds(), ["work".to_owned()].into_iter().collect());
    let bad = RuntimeConfig::new(0).with_clock(clock.clock());
    assert_eq!(
        JobRuntime::open(&profile.0, Mode::CreateNew, bad, HandlerRegistry::new()).err(),
        Some(JobError::InvalidRequest(InvalidRequest::Config))
    );
    let bad = RuntimeConfig::new(1)
        .with_clock(clock.clock())
        .with_lease_ms(100)
        .with_heartbeat_interval_ms(200);
    assert_eq!(
        JobRuntime::open(&profile.0, Mode::CreateNew, bad, HandlerRegistry::new()).err(),
        Some(JobError::InvalidRequest(InvalidRequest::Config))
    );
    let bad = RuntimeConfig::new(MAX_CONCURRENT + 1).with_clock(clock.clock());
    assert_eq!(
        JobRuntime::open(&profile.0, Mode::CreateNew, bad, HandlerRegistry::new()).err(),
        Some(JobError::InvalidRequest(InvalidRequest::Config))
    );
    assert!(!profile.0.join("v5-jobs.sqlite3").exists());
}

#[test]
fn runtime_shutdown_is_idempotent() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let config = RuntimeConfig::new(2)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    let (runtime, report) =
        JobRuntime::open(&profile.0, Mode::CreateNew, config, HandlerRegistry::new()).unwrap();
    assert!(report.is_empty());
    runtime.shutdown();
    runtime.shutdown();
    assert_eq!(runtime.list(10), Err(JobError::Unavailable));
    assert_eq!(runtime.cancel("job-1"), Err(JobError::Unavailable));
    assert_eq!(
        runtime.reconcile("job-1", ReconcileEvidence::applied("x")),
        Err(JobError::Unavailable)
    );
    assert_eq!(runtime.tick(), Err(JobError::Unavailable));
}

#[test]
fn runtime_clean_shutdown_reopens_without_recovery() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let mut handlers = HandlerRegistry::new();
    handlers
        .register("work", |_ctx: &JobContext, _payload: &[u8]| {
            JobCompletion::succeeded("ok")
        })
        .unwrap();
    let config = RuntimeConfig::new(1)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    let (runtime, _) =
        JobRuntime::open(&profile.0, Mode::CreateNew, config.clone(), handlers).unwrap();
    let job = runtime
        .submit(SubmitRequest::new(
            "key",
            "work",
            EffectClass::SideEffecting,
        ))
        .unwrap()
        .job;
    wait_for_state(&runtime, &job.id, JobState::Succeeded);
    runtime.shutdown();
    drop(runtime);
    let mut handlers = HandlerRegistry::new();
    handlers
        .register("work", |_ctx: &JobContext, _payload: &[u8]| {
            JobCompletion::succeeded("ok")
        })
        .unwrap();
    let (runtime, report) =
        JobRuntime::open(&profile.0, Mode::OpenExisting, config, handlers).unwrap();
    assert!(report.is_empty());
    assert_eq!(
        runtime.get(&job.id).unwrap().unwrap().state,
        JobState::Succeeded
    );
    runtime.shutdown();
}

#[test]
fn runtime_unknown_commit_poisons_and_recovers_as_interrupted() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let started = Arc::new(AtomicBool::new(false));
    let release = Gate::new();
    let mut handlers = HandlerRegistry::new();
    {
        let started = Arc::clone(&started);
        let release = release.clone();
        handlers
            .register("work", move |_ctx: &JobContext, _payload: &[u8]| {
                started.store(true, Ordering::SeqCst);
                release.wait();
                JobCompletion::succeeded("not durable")
            })
            .unwrap();
    }
    let config = RuntimeConfig::new(1)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    let (runtime, _) = JobRuntime::open(&profile.0, Mode::CreateNew, config, handlers).unwrap();
    let job = runtime
        .submit(SubmitRequest::new(
            "key",
            "work",
            EffectClass::SideEffecting,
        ))
        .unwrap()
        .job;
    assert!(wait_for(
        || started.load(Ordering::SeqCst),
        Duration::from_secs(5)
    ));
    let reader = rusqlite::Connection::open(profile.0.join("v5-jobs.sqlite3")).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    let _: i64 = reader
        .query_row("SELECT COUNT(*) FROM jobs", [], |row| row.get(0))
        .unwrap();
    release.release();
    assert!(wait_for(
        || runtime.get(&job.id).is_err(),
        Duration::from_secs(5)
    ));
    assert_eq!(runtime.get(&job.id), Err(JobError::Unavailable));
    runtime.shutdown();
    drop(runtime);
    reader.execute_batch("ROLLBACK").unwrap();
    drop(reader);
    let reopened = JobStore::open(&profile.0, Mode::OpenExisting).unwrap();
    assert_eq!(
        reopened.get(&job.id).unwrap().unwrap().state,
        JobState::Running
    );
    let (store, report) = reopened.recover(2_000).unwrap();
    assert_eq!(report.interrupted.len(), 1);
    assert_eq!(
        store.get(&job.id).unwrap().unwrap().state,
        JobState::Interrupted
    );
}

#[test]
fn runtime_open_modes_never_create_or_overwrite_unknown_state() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let config = RuntimeConfig::new(1)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    assert_eq!(
        JobRuntime::open(
            &profile.0,
            Mode::OpenExisting,
            config.clone(),
            HandlerRegistry::new()
        )
        .err(),
        Some(JobError::Unavailable)
    );
    assert!(!profile.0.join("v5-jobs.sqlite3").exists());
    let (runtime, _) = JobRuntime::open(
        &profile.0,
        Mode::CreateNew,
        config.clone(),
        HandlerRegistry::new(),
    )
    .unwrap();
    runtime.shutdown();
    drop(runtime);
    assert_eq!(
        JobRuntime::open(&profile.0, Mode::CreateNew, config, HandlerRegistry::new()).err(),
        Some(JobError::Unavailable)
    );
}

#[test]
fn durable_cancel_before_running_registration_denies_effect_admission_without_heartbeat() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1000);
    let config = RuntimeConfig::new(1)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let job = store
        .submit(
            &SubmitRequest::new("race", "effect", EffectClass::SideEffecting),
            1000,
        )
        .unwrap()
        .job;
    let kinds = BTreeSet::from(["effect".to_owned()]);
    let claimed = store
        .claim_next(1000, config.lease_ms, &kinds)
        .unwrap()
        .unwrap();
    assert_eq!(claimed.id, job.id);
    // Deterministically place the *committed* cancel in the former gap.
    assert!(matches!(
        store.request_cancel(&job.id, 1001).unwrap(),
        CancelOutcome::Requested(_)
    ));
    let effects = Arc::new(AtomicUsize::new(0));
    let observed_cancel = Arc::new(AtomicBool::new(false));
    let mut handlers = HandlerRegistry::new();
    let count = Arc::clone(&effects);
    let observed = Arc::clone(&observed_cancel);
    handlers
        .register("effect", move |ctx: &JobContext, _: &[u8]| {
            observed.store(ctx.is_cancelled(), Ordering::SeqCst);
            if (ctx.admission_authority())() {
                count.fetch_add(1, Ordering::SeqCst);
            }
            JobCompletion::cancelled("not started")
        })
        .unwrap();
    let inner = Arc::new(RuntimeInner {
        store: Mutex::new(store),
        config,
        kinds,
        handlers: handlers.into_map(),
        running: Mutex::new(HashMap::new()),
        signal: Mutex::new(SignalState {
            stop: false,
            work_epoch: 0,
        }),
        signal_cv: Condvar::new(),
        closed: AtomicBool::new(false),
    });
    assert!(inner.running.lock().unwrap().is_empty());
    run_job(&inner, claimed);
    assert!(observed_cancel.load(Ordering::SeqCst));
    assert_eq!(effects.load(Ordering::SeqCst), 0);
    assert_eq!(
        inner
            .store
            .lock()
            .unwrap()
            .get(&job.id)
            .unwrap()
            .unwrap()
            .state,
        JobState::Cancelled
    );
}

#[test]
fn default_poll_interval_keeps_idle_wakeups_lean() {
    assert_eq!(RuntimeConfig::new(2).poll_interval_ms, 250);
}

#[test]
fn idle_maintenance_still_expires_a_stranded_running_row() {
    let profile = TempProfile::new();
    let clock = ManualClock::new(1_000);
    let started = Arc::new(AtomicBool::new(false));
    let release = Gate::new();
    let mut handlers = HandlerRegistry::new();
    {
        let started = Arc::clone(&started);
        let release = release.clone();
        handlers
            .register("stranded", move |_ctx: &JobContext, _payload: &[u8]| {
                started.store(true, Ordering::SeqCst);
                release.wait();
                JobCompletion::succeeded("late")
            })
            .unwrap();
    }
    let config = RuntimeConfig::new(1)
        .with_clock(clock.clock())
        .with_poll_interval_ms(60_000);
    let (runtime, _) = JobRuntime::open(&profile.0, Mode::CreateNew, config, handlers).unwrap();
    let job = runtime
        .submit(
            SubmitRequest::new("key-stranded", "stranded", EffectClass::SideEffecting)
                .with_timeout_ms(100),
        )
        .unwrap()
        .job;
    assert!(wait_for(
        || started.load(Ordering::SeqCst),
        Duration::from_secs(5)
    ));
    runtime
        .inner
        .running
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&job.id);
    clock.advance(100);
    let report = runtime.tick().unwrap();
    assert_eq!(report.timed_out, vec![job.id.clone()]);
    assert_eq!(
        runtime.get(&job.id).unwrap().unwrap().state,
        JobState::TimedOut
    );
    release.release();
    runtime.shutdown();
}
