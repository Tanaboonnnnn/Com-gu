use comgu_cua_driver_lifecycle::{
    Cause, ClockRegression, Completion, Config, DriverLifecycle, Effect, Event, Generation, JobId,
    JobOutcome, Phase, Rejected,
};

fn run(s: &mut DriverLifecycle, t: u64, event: Event) -> Vec<Effect> {
    s.step(t, event).expect("monotonic virtual clock")
}

fn accepted(e: &[Effect]) -> JobId {
    e.iter()
        .find_map(|n| match n {
            Effect::Accepted(j) => Some(*j),
            _ => None,
        })
        .expect("accepted work")
}

fn started(e: &[Effect]) -> Generation {
    e.iter()
        .find_map(|n| match n {
            Effect::Start { generation } => Some(*generation),
            _ => None,
        })
        .expect("a start effect")
}

fn one(s: &mut DriverLifecycle, at: u64) -> (Generation, JobId) {
    let e = run(s, at, Event::Submit);
    let (g, j) = (started(&e), accepted(&e));
    let e = run(s, at + 1, Event::Ready(g));
    assert!(e.contains(&Effect::Dispatch {
        generation: g,
        job: j
    }));
    (g, j)
}

fn done(generation: Generation, job: JobId, completion: Completion) -> Event {
    Event::Completed {
        generation,
        job,
        completion,
    }
}

fn count_dispatch(e: &[Effect]) -> usize {
    e.iter()
        .filter(|x| matches!(x, Effect::Dispatch { .. }))
        .count()
}

fn assert_no_start(e: &[Effect]) {
    assert!(!e.iter().any(|n| matches!(n, Effect::Start { .. })));
}

#[test]
fn lazy_coalescing_single_active_and_bounded_fifo() {
    let mut s = DriverLifecycle::new(Config {
        max_pending: 2,
        ..Config::default()
    })
    .unwrap();
    assert_eq!(s.phase(), Phase::Stopped);
    assert_eq!(s.next_deadline(), None);
    assert!(run(&mut s, 500_000, Event::Tick).is_empty());
    let first = run(&mut s, 500_001, Event::Submit);
    let g = started(&first);
    let a = accepted(&first);
    let second = run(&mut s, 500_001, Event::Submit);
    assert_no_start(&second);
    let b = accepted(&second);
    assert_eq!(s.pending(), 2);
    assert_eq!(
        run(&mut s, 500_001, Event::Submit),
        vec![Effect::Rejected(Rejected::QueueFull)]
    );
    let ready = run(&mut s, 500_002, Event::Ready(g));
    assert!(ready.contains(&Effect::PhaseChanged(Phase::Ready)));
    assert_eq!(count_dispatch(&ready), 1);
    assert_eq!(s.active_job(), Some(a));
    assert!(run(&mut s, 500_002, Event::Ready(g)).is_empty());
    let c = accepted(&run(&mut s, 500_003, Event::Submit));
    assert_eq!(s.pending(), 2);
    let next = run(&mut s, 500_004, done(g, a, Completion::Succeeded));
    assert!(next.contains(&Effect::Dispatch {
        generation: g,
        job: b
    }));
    assert_eq!(count_dispatch(&next), 1);
    assert!(run(&mut s, 500_004, done(g, a, Completion::Succeeded)).is_empty());
    assert_eq!(s.active_job(), Some(b));
    let next = run(&mut s, 500_005, done(g, b, Completion::Succeeded));
    assert!(next.contains(&Effect::Dispatch {
        generation: g,
        job: c
    }));
    assert_eq!(count_dispatch(&next), 1);
}

#[test]
fn idle_starts_only_after_drained_and_cancels_when_work_arrives_before_stop() {
    let mut s = DriverLifecycle::new(Config::default()).unwrap();
    let (g, a) = one(&mut s, 0);
    let b = accepted(&run(&mut s, 2, Event::Submit));
    let effects = run(&mut s, 3, done(g, a, Completion::Succeeded));
    assert!(effects.contains(&Effect::Dispatch {
        generation: g,
        job: b
    }));
    assert_eq!(s.phase(), Phase::Busy);
    run(&mut s, 4, done(g, b, Completion::Succeeded));
    assert_eq!(s.next_deadline(), Some(120_004));
    assert!(run(&mut s, 120_003, Event::Tick).is_empty());
    let e = run(&mut s, 120_004, Event::Submit);
    let c = accepted(&e);
    assert!(e.contains(&Effect::Dispatch {
        generation: g,
        job: c
    }));
    assert_no_start(&e);
    assert!(run(&mut s, 120_004, Event::Tick).is_empty());
    run(&mut s, 120_006, done(g, c, Completion::Succeeded));
    let stop = run(&mut s, 240_006, Event::Tick);
    assert!(stop.contains(&Effect::RequestStop { generation: g }));
    assert_eq!(s.phase(), Phase::Stopping);
    let queued = run(&mut s, 240_007, Event::Submit);
    let d = accepted(&queued);
    assert_no_start(&queued);
    let g2 = started(&run(&mut s, 240_008, Event::ExitConfirmed(g)));
    assert_ne!(g, g2);
    assert!(run(&mut s, 240_008, Event::Ready(g)).is_empty());
    assert!(run(&mut s, 240_008, Event::ExitConfirmed(g)).is_empty());
    assert!(
        run(&mut s, 240_009, Event::Ready(g2)).contains(&Effect::Dispatch {
            generation: g2,
            job: d
        })
    );
}

#[test]
fn idle_retirement_stays_stopped_without_a_gui_request() {
    let mut s = DriverLifecycle::new(Config::default()).unwrap();
    let (g, j) = one(&mut s, 10);
    run(&mut s, 12, done(g, j, Completion::Succeeded));
    run(&mut s, 120_012, Event::Tick);
    assert_no_start(&run(&mut s, 120_013, Event::ExitConfirmed(g)));
    assert_eq!(s.phase(), Phase::Stopped);
    assert_eq!(s.next_deadline(), None);
    assert!(run(&mut s, 500_000, Event::Tick).is_empty());
}

#[test]
fn pending_cancel_and_running_cancel_are_distinct() {
    let mut s = DriverLifecycle::new(Config::default()).unwrap();
    let (g, a) = one(&mut s, 0);
    let b = accepted(&run(&mut s, 2, Event::Submit));
    assert_eq!(
        run(&mut s, 3, Event::Cancel(b)),
        vec![Effect::Report(b, JobOutcome::CancelledBeforeDispatch)]
    );
    assert_eq!(
        run(&mut s, 4, Event::Cancel(a)),
        vec![Effect::RequestCancel {
            generation: g,
            job: a
        }]
    );
    assert!(run(&mut s, 4, Event::Cancel(a)).is_empty());
    assert_eq!(s.active_job(), Some(a));
    let confirmed = run(&mut s, 5, done(g, a, Completion::CancelledBeforeEffect));
    assert!(confirmed.contains(&Effect::Report(a, JobOutcome::CancelledBeforeEffect)));
    assert_eq!(s.phase(), Phase::Idle);
}

#[test]
fn success_confirmed_during_cancel_is_not_relabelled_cancelled() {
    let mut s = DriverLifecycle::new(Config::default()).unwrap();
    let (g, a) = one(&mut s, 0);
    run(&mut s, 2, Event::Cancel(a));
    let finish = run(&mut s, 3, done(g, a, Completion::Succeeded));
    assert!(finish.contains(&Effect::Report(a, JobOutcome::Succeeded)));
}

#[test]
fn timeout_and_unconfirmed_cancellation_never_claim_no_side_effect() {
    let mut s = DriverLifecycle::new(Config {
        job_ms: 10,
        cancel_grace_ms: 4,
        ..Config::default()
    })
    .unwrap();
    let (g, a) = one(&mut s, 0);
    let b = accepted(&run(&mut s, 2, Event::Submit));
    assert!(
        run(&mut s, 11, Event::Tick).contains(&Effect::RequestCancel {
            generation: g,
            job: a
        })
    );
    assert_eq!(s.next_deadline(), Some(15));
    let failure = run(&mut s, 15, Event::Tick);
    assert!(failure.contains(&Effect::Report(
        a,
        JobOutcome::Interrupted(Cause::JobTimeout)
    )));
    assert!(failure.contains(&Effect::Report(
        b,
        JobOutcome::NotStarted(Cause::JobTimeout)
    )));
    assert!(failure.contains(&Effect::RequestStop { generation: g }));
    assert!(run(&mut s, 16, done(g, a, Completion::Succeeded)).is_empty());
    let exit = run(&mut s, 16, Event::ExitConfirmed(g));
    assert_no_start(&exit);
    assert_eq!(s.phase(), Phase::Recovering);
    assert_no_start(&run(&mut s, 30_000, Event::Tick));
}

#[test]
fn crash_reports_active_interrupted_and_queue_not_started_no_replay() {
    let mut s = DriverLifecycle::new(Config::default()).unwrap();
    let (g, a) = one(&mut s, 0);
    let b = accepted(&run(&mut s, 2, Event::Submit));
    let crash = run(&mut s, 3, Event::ExitConfirmed(g));
    assert!(crash.contains(&Effect::Report(
        a,
        JobOutcome::Interrupted(Cause::DriverExited)
    )));
    assert!(crash.contains(&Effect::Report(
        b,
        JobOutcome::NotStarted(Cause::DriverExited)
    )));
    assert_no_start(&crash);
    assert_eq!(s.pending(), 0);
    let future = run(&mut s, 4, Event::Submit);
    let c = accepted(&future);
    assert_no_start(&future);
    assert_no_start(&run(&mut s, 2_002, Event::Tick));
    let new = started(&run(&mut s, 2_003, Event::Tick));
    assert_ne!(g, new);
    assert!(run(&mut s, 2_004, Event::Ready(g)).is_empty());
    assert!(run(&mut s, 2_004, done(g, a, Completion::Succeeded)).is_empty());
    let next = run(&mut s, 2_004, Event::Ready(new));
    assert!(next.contains(&Effect::Dispatch {
        generation: new,
        job: c
    }));
    assert_eq!(count_dispatch(&next), 1);
}

#[test]
fn unsafe_to_reopen_after_unconfirmed_stop_even_with_new_demand() {
    let mut s = DriverLifecycle::new(Config {
        startup_ms: 10,
        stop_ms: 5,
        ..Config::default()
    })
    .unwrap();
    let e = run(&mut s, 0, Event::Submit);
    let g = started(&e);
    let a = accepted(&e);
    let timeout = run(&mut s, 10, Event::Tick);
    assert!(timeout.contains(&Effect::Report(
        a,
        JobOutcome::NotStarted(Cause::StartupTimeout)
    )));
    assert!(timeout.contains(&Effect::RequestStop { generation: g }));
    let b = accepted(&run(&mut s, 11, Event::Submit));
    assert!(run(&mut s, 12, Event::Ready(g)).is_empty());
    let not_gone = run(&mut s, 15, Event::Tick);
    assert!(not_gone.contains(&Effect::Report(
        b,
        JobOutcome::NotStarted(Cause::StopUnconfirmed)
    )));
    assert_eq!(s.phase(), Phase::Failed);
    assert_eq!(
        run(&mut s, 1_000, Event::Submit),
        vec![Effect::Rejected(Rejected::UnconfirmedOwnerExit)]
    );
    assert_no_start(&run(&mut s, 1_001, Event::ExitConfirmed(g)));
    assert_eq!(s.phase(), Phase::Recovering);
}

#[test]
fn cancelling_all_startup_work_retires_and_ignores_late_ready() {
    let mut s = DriverLifecycle::new(Config::default()).unwrap();
    let e = run(&mut s, 0, Event::Submit);
    let g = started(&e);
    let a = accepted(&e);
    let stop = run(&mut s, 1, Event::Cancel(a));
    assert!(stop.contains(&Effect::Report(a, JobOutcome::CancelledBeforeDispatch)));
    assert!(stop.contains(&Effect::RequestStop { generation: g }));
    assert!(run(&mut s, 2, Event::Ready(g)).is_empty());
    assert_no_start(&run(&mut s, 3, Event::ExitConfirmed(g)));
    assert_eq!(s.phase(), Phase::Stopped);
}

#[test]
fn shutdown_is_idempotent_and_does_not_restart() {
    let mut s = DriverLifecycle::new(Config::default()).unwrap();
    let (g, a) = one(&mut s, 0);
    let b = accepted(&run(&mut s, 2, Event::Submit));
    let halt = run(&mut s, 3, Event::Shutdown);
    assert!(halt.contains(&Effect::Report(a, JobOutcome::Interrupted(Cause::Shutdown))));
    assert!(halt.contains(&Effect::Report(b, JobOutcome::NotStarted(Cause::Shutdown))));
    assert!(halt.contains(&Effect::RequestStop { generation: g }));
    assert!(run(&mut s, 4, Event::Shutdown).is_empty());
    assert!(run(&mut s, 4, done(g, a, Completion::Unknown)).is_empty());
    assert_no_start(&run(&mut s, 5, Event::ExitConfirmed(g)));
    assert_eq!(s.phase(), Phase::Stopped);
    assert_eq!(
        run(&mut s, 6, Event::Submit),
        vec![Effect::Rejected(Rejected::Closed)]
    );
}

#[test]
fn clock_regression_cannot_change_job_or_queue() {
    let mut s = DriverLifecycle::new(Config::default()).unwrap();
    let (_, a) = one(&mut s, 10);
    assert_eq!(s.step(0, Event::Cancel(a)), Err(ClockRegression));
    assert_eq!(s.active_job(), Some(a));
    assert_eq!(s.pending(), 0);
}

#[test]
fn accepts_only_nonzero_timeouts_and_bounded_queue_configuration() {
    assert!(
        DriverLifecycle::new(Config {
            idle_ms: 0,
            ..Config::default()
        })
        .is_err()
    );
    assert!(
        DriverLifecycle::new(Config {
            max_pending: 0,
            ..Config::default()
        })
        .is_err()
    );
    assert!(
        DriverLifecycle::new(Config {
            max_pending: 1025,
            ..Config::default()
        })
        .is_err()
    );
}

#[test]
fn matching_readiness_at_deadline_does_not_dispatch_even_with_delayed_timer() {
    let mut s = DriverLifecycle::new(Config {
        startup_ms: 10,
        ..Config::default()
    })
    .unwrap();
    let start = run(&mut s, 20, Event::Submit);
    let g = started(&start);
    let j = accepted(&start);
    let late = run(&mut s, 30, Event::Ready(g));
    assert_eq!(count_dispatch(&late), 0);
    assert!(late.contains(&Effect::Report(
        j,
        JobOutcome::NotStarted(Cause::StartupTimeout)
    )));
    assert!(late.contains(&Effect::RequestStop { generation: g }));
    assert_eq!(s.phase(), Phase::Stopping);
}

#[test]
fn startup_failure_and_unknown_completion_require_confirmed_exit() {
    let mut s = DriverLifecycle::new(Config::default()).unwrap();
    let request = run(&mut s, 0, Event::Submit);
    let g = started(&request);
    let j = accepted(&request);
    let failure = run(&mut s, 1, Event::StartupFailed(g));
    assert!(failure.contains(&Effect::Report(
        j,
        JobOutcome::NotStarted(Cause::StartupFailed)
    )));
    assert!(failure.contains(&Effect::RequestStop { generation: g }));
    let new = run(&mut s, 2, Event::Submit);
    let fresh_job = accepted(&new);
    assert_no_start(&new);
    assert_no_start(&run(&mut s, 3, Event::ExitConfirmed(g)));
    let new_generation = started(&run(&mut s, 2_003, Event::Tick));
    assert_ne!(g, new_generation);
    run(&mut s, 2_004, Event::Ready(new_generation));
    assert!(run(&mut s, 2_005, done(g, fresh_job, Completion::Succeeded)).is_empty());
    let outcome = run(
        &mut s,
        2_006,
        done(new_generation, fresh_job, Completion::Unknown),
    );
    assert!(outcome.contains(&Effect::Report(
        fresh_job,
        JobOutcome::Interrupted(Cause::UnknownCompletion)
    )));
    assert!(outcome.contains(&Effect::RequestStop {
        generation: new_generation
    }));
    assert_eq!(s.phase(), Phase::Stopping);
}

#[test]
fn unconfirmed_cancel_reports_interrupted_and_does_not_dispatch_a_next_action() {
    let mut s = DriverLifecycle::new(Config {
        cancel_grace_ms: 20,
        ..Config::default()
    })
    .unwrap();
    let (g, a) = one(&mut s, 0);
    let b = accepted(&run(&mut s, 2, Event::Submit));
    run(&mut s, 3, Event::Cancel(a));
    let timeout = run(&mut s, 23, Event::Tick);
    assert!(timeout.contains(&Effect::Report(
        a,
        JobOutcome::Interrupted(Cause::CancelUnconfirmed)
    )));
    assert!(timeout.contains(&Effect::Report(
        b,
        JobOutcome::NotStarted(Cause::CancelUnconfirmed)
    )));
    assert!(timeout.contains(&Effect::RequestStop { generation: g }));
    assert_eq!(count_dispatch(&timeout), 0);
}

#[test]
fn live_runtime_fault_quarantines_busy_generation_until_confirmed_exit() {
    let mut s = DriverLifecycle::new(Config::default()).unwrap();
    let (g, first) = one(&mut s, 0);
    let old_pending = accepted(&run(&mut s, 2, Event::Submit));

    let fault = run(&mut s, 3, Event::RuntimeFault(g));
    assert_eq!(s.phase(), Phase::Stopping);
    assert!(fault.contains(&Effect::Report(
        first,
        JobOutcome::Interrupted(Cause::RuntimeFault)
    )));
    assert!(fault.contains(&Effect::Report(
        old_pending,
        JobOutcome::NotStarted(Cause::RuntimeFault)
    )));
    assert!(fault.contains(&Effect::DriverIssue {
        generation: g,
        cause: Cause::RuntimeFault
    }));
    assert!(fault.contains(&Effect::RequestStop { generation: g }));
    assert_no_start(&fault);
    assert_eq!(count_dispatch(&fault), 0);

    let demand = run(&mut s, 4, Event::Submit);
    let fresh = accepted(&demand);
    assert_no_start(&demand);
    assert_eq!(count_dispatch(&demand), 0);
    assert!(run(&mut s, 5, Event::RuntimeFault(g)).is_empty());
    assert!(run(&mut s, 6, done(g, first, Completion::Succeeded)).is_empty());
    assert_no_start(&run(&mut s, 100, Event::ExitConfirmed(g)));
    let now = 2_100;
    let next = started(&run(&mut s, now, Event::Tick));
    assert_ne!(g, next);
    let ready = run(&mut s, now + 1, Event::Ready(next));
    assert_eq!(count_dispatch(&ready), 1);
    assert!(ready.contains(&Effect::Dispatch {
        generation: next,
        job: fresh
    }));
    assert!(run(&mut s, now + 2, Event::RuntimeFault(g)).is_empty());
    assert_eq!(s.active_job(), Some(fresh));
}

#[test]
fn idle_runtime_fault_blocks_reusing_the_idle_driver() {
    let mut s = DriverLifecycle::new(Config::default()).unwrap();
    let (g, first) = one(&mut s, 0);
    run(&mut s, 2, done(g, first, Completion::Succeeded));
    assert_eq!(s.phase(), Phase::Idle);
    let fault = run(&mut s, 3, Event::RuntimeFault(g));
    assert!(fault.contains(&Effect::DriverIssue {
        generation: g,
        cause: Cause::RuntimeFault
    }));
    assert!(fault.contains(&Effect::RequestStop { generation: g }));
    assert_eq!(s.phase(), Phase::Stopping);
    let e = run(&mut s, 4, Event::Submit);
    assert_eq!(count_dispatch(&e), 0);
    assert_no_start(&e);
}

#[test]
fn grace_deadline_quarantines_even_if_matching_completion_beats_delayed_tick() {
    for sent_at in [23, 24] {
        for completion in [Completion::Succeeded, Completion::CancelledBeforeEffect] {
            let mut s = DriverLifecycle::new(Config {
                cancel_grace_ms: 20,
                ..Config::default()
            })
            .unwrap();
            let (g, a) = one(&mut s, 0);
            let b = accepted(&run(&mut s, 2, Event::Submit));
            run(&mut s, 3, Event::Cancel(a));
            assert_eq!(s.next_deadline(), Some(23));
            let late = run(&mut s, sent_at, done(g, a, completion));
            assert!(late.contains(&Effect::Report(
                a,
                JobOutcome::Interrupted(Cause::CancelUnconfirmed)
            )));
            assert!(late.contains(&Effect::Report(
                b,
                JobOutcome::NotStarted(Cause::CancelUnconfirmed)
            )));
            assert!(!late.contains(&Effect::Report(a, JobOutcome::Succeeded)));
            assert!(!late.contains(&Effect::Report(a, JobOutcome::CancelledBeforeEffect)));
            assert!(late.contains(&Effect::RequestStop { generation: g }));
            assert_no_start(&late);
            assert_eq!(count_dispatch(&late), 0);
            assert!(run(&mut s, sent_at + 1, Event::Tick).is_empty());
            assert_eq!(s.phase(), Phase::Stopping);
        }
    }
}
