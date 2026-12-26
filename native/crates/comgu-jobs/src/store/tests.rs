use std::collections::BTreeSet;
use std::fs;

use rusqlite::Connection;

use super::*;
use crate::model::*;
use crate::test_support::TempProfile;

fn kinds(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn request(key: &str, kind: &str, effect: EffectClass) -> SubmitRequest {
    SubmitRequest::new(key, kind, effect)
}

fn write_private(path: &std::path::Path, bytes: &[u8]) {
    use std::io::Write;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).unwrap();
    file.write_all(bytes).unwrap();
}

#[test]
fn lifecycle_queued_running_succeeded_and_failed() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let all = kinds(&["work"]);
    let first = store
        .submit(
            &request("key-1", "work", EffectClass::SideEffecting).with_payload(b"payload".to_vec()),
            100,
        )
        .unwrap();
    assert!(first.created);
    assert_eq!(first.job.id, "job-1");
    assert_eq!(first.job.seq, 1);
    assert_eq!(first.job.state, JobState::Queued);
    assert_eq!(first.job.attempt, 0);
    assert_eq!(first.job.created_at, 100);
    assert_eq!(first.job.updated_at, 100);
    assert_eq!(first.job.payload, b"payload");
    assert_eq!(first.job.outcome_code, None);

    let claimed = store.claim_next(200, 1_000, &all).unwrap().unwrap();
    assert_eq!(claimed.id, "job-1");
    assert_eq!(claimed.state, JobState::Running);
    assert_eq!(claimed.attempt, 1);
    assert_eq!(claimed.started_at, Some(200));
    assert_eq!(claimed.deadline_at, Some(200 + 60_000));
    assert_eq!(claimed.heartbeat_at, Some(200));
    assert_eq!(claimed.lease_expires_at, Some(1_200));
    assert_eq!(claimed.updated_at, 200);
    assert_eq!(store.claim_next(200, 1_000, &all).unwrap(), None);

    let settled = store
        .settle("job-1", 1, &JobCompletion::succeeded("done"), 300)
        .unwrap();
    assert_eq!(settled.state, JobState::Succeeded);
    assert_eq!(settled.finished_at, Some(300));
    assert_eq!(settled.updated_at, 300);
    assert_eq!(settled.outcome_code.as_deref(), Some(OUTCOME_SUCCEEDED));
    assert_eq!(settled.outcome_detail.as_deref(), Some("done"));
    assert_eq!(
        store.settle("job-1", 1, &JobCompletion::succeeded("again"), 301),
        Err(JobError::StaleAttempt)
    );
    assert_eq!(store.claim_next(300, 1_000, &all).unwrap(), None);

    let second = store
        .submit(&request("key-2", "work", EffectClass::ReadOnly), 400)
        .unwrap();
    assert_eq!(second.job.id, "job-2");
    let claimed = store.claim_next(400, 1_000, &all).unwrap().unwrap();
    assert_eq!(claimed.id, "job-2");
    let failed = store
        .settle(
            "job-2",
            1,
            &JobCompletion::failed("provider_down", "upstream refused"),
            500,
        )
        .unwrap();
    assert_eq!(failed.state, JobState::Failed);
    assert_eq!(failed.outcome_code.as_deref(), Some("provider_down"));
    assert_eq!(failed.outcome_detail.as_deref(), Some("upstream refused"));

    let third = store
        .submit(&request("key-3", "work", EffectClass::ReadOnly), 600)
        .unwrap();
    let claimed = store.claim_next(600, 1_000, &all).unwrap().unwrap();
    assert_eq!(claimed.id, third.job.id);
    let sanitized = store
        .settle(
            &third.job.id,
            1,
            &JobCompletion::failed("bad\ncode", "detail"),
            700,
        )
        .unwrap();
    assert_eq!(sanitized.outcome_code.as_deref(), Some(OUTCOME_FAILED));
}

#[test]
fn queued_cancel_is_immediate_and_terminal() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let job = store
        .submit(&request("key", "work", EffectClass::SideEffecting), 100)
        .unwrap()
        .job;
    let outcome = store.request_cancel(&job.id, 150).unwrap();
    let CancelOutcome::Cancelled(cancelled) = outcome else {
        panic!("expected cancelled");
    };
    assert_eq!(cancelled.state, JobState::Cancelled);
    assert_eq!(cancelled.finished_at, Some(150));
    assert_eq!(cancelled.outcome_code.as_deref(), Some(OUTCOME_CANCELLED));
    assert_eq!(
        cancelled.outcome_detail.as_deref(),
        Some("cancelled before start")
    );
    assert_eq!(
        store.claim_next(200, 1_000, &kinds(&["work"])).unwrap(),
        None
    );
    let again = store.request_cancel(&job.id, 250).unwrap();
    assert!(
        matches!(again, CancelOutcome::AlreadyTerminal(ref record) if record.state == JobState::Cancelled)
    );
    assert_eq!(
        store.settle(&job.id, 0, &JobCompletion::succeeded("late"), 300),
        Err(JobError::StaleAttempt)
    );
    assert_eq!(
        store.request_cancel("missing", 300),
        Err(JobError::NotFound)
    );
}

#[test]
fn running_cancel_requests_and_completion_wins_race() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let all = kinds(&["work"]);
    let job = store
        .submit(&request("key-1", "work", EffectClass::SideEffecting), 100)
        .unwrap()
        .job;
    store.claim_next(200, 1_000, &all).unwrap().unwrap();
    let outcome = store.request_cancel(&job.id, 250).unwrap();
    let CancelOutcome::Requested(requested) = outcome else {
        panic!("expected requested");
    };
    assert_eq!(requested.state, JobState::Running);
    assert!(requested.cancel_requested);
    assert_eq!(requested.updated_at, 250);
    let again = store.request_cancel(&job.id, 260).unwrap();
    let CancelOutcome::Requested(again) = again else {
        panic!("expected requested");
    };
    assert_eq!(again.updated_at, 250);
    let settled = store
        .settle(&job.id, 1, &JobCompletion::succeeded("finished first"), 300)
        .unwrap();
    assert_eq!(settled.state, JobState::Succeeded);
    let terminal = store.request_cancel(&job.id, 350).unwrap();
    assert!(
        matches!(terminal, CancelOutcome::AlreadyTerminal(ref record) if record.state == JobState::Succeeded)
    );

    let second = store
        .submit(&request("key-2", "work", EffectClass::SideEffecting), 400)
        .unwrap()
        .job;
    store.claim_next(400, 1_000, &all).unwrap().unwrap();
    store.request_cancel(&second.id, 450).unwrap();
    let cancelled = store
        .settle(&second.id, 1, &JobCompletion::cancelled("stopped"), 500)
        .unwrap();
    assert_eq!(cancelled.state, JobState::Cancelled);
    assert_eq!(cancelled.outcome_code.as_deref(), Some(OUTCOME_CANCELLED));
    assert_eq!(cancelled.outcome_detail.as_deref(), Some("stopped"));
}

#[test]
fn timeout_expires_running_jobs_at_deadline() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let all = kinds(&["work"]);
    let job = store
        .submit(
            &request("key", "work", EffectClass::SideEffecting).with_timeout_ms(100),
            1_000,
        )
        .unwrap()
        .job;
    let claimed = store.claim_next(1_000, 500, &all).unwrap().unwrap();
    assert_eq!(claimed.deadline_at, Some(1_100));
    assert_eq!(store.expire_timeouts(1_099).unwrap(), Vec::new());
    let expired = store.expire_timeouts(1_100).unwrap();
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0].id, job.id);
    assert_eq!(expired[0].state, JobState::TimedOut);
    assert_eq!(expired[0].finished_at, Some(1_100));
    assert_eq!(expired[0].outcome_code.as_deref(), Some(OUTCOME_TIMED_OUT));
    assert_eq!(store.expire_timeouts(1_200).unwrap(), Vec::new());
    assert_eq!(
        store.heartbeat(&job.id, 1, 1_200, 500).unwrap(),
        Heartbeat::Lost
    );
    assert_eq!(
        store.settle(&job.id, 1, &JobCompletion::succeeded("late"), 1_200),
        Err(JobError::StaleAttempt)
    );
}

#[test]
fn idempotency_dedupe_conflict_and_stable_ids_across_reopen() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let spec = request("key-1", "work", EffectClass::SideEffecting).with_payload(b"one".to_vec());
    let first = store.submit(&spec, 100).unwrap();
    assert_eq!(
        store.existing_receipt(&spec).unwrap(),
        Some(first.job.clone())
    );
    assert!(
        store
            .existing_receipt(&spec.clone().with_payload(b"different".to_vec()))
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .existing_receipt(&request("unseen", "work", EffectClass::SideEffecting))
            .unwrap()
            .is_none()
    );
    assert_eq!(store.list(10).unwrap().len(), 1);
    assert!(first.created);
    assert_eq!(first.job.id, "job-1");
    let duplicate = store.submit(&spec, 200).unwrap();
    assert!(!duplicate.created);
    assert_eq!(duplicate.job, first.job);
    for conflicting in [
        request("key-1", "other", EffectClass::SideEffecting).with_payload(b"one".to_vec()),
        request("key-1", "work", EffectClass::ReadOnly).with_payload(b"one".to_vec()),
        request("key-1", "work", EffectClass::SideEffecting).with_payload(b"two".to_vec()),
        request("key-1", "work", EffectClass::SideEffecting)
            .with_payload(b"one".to_vec())
            .with_timeout_ms(1_000),
        request("key-1", "work", EffectClass::SideEffecting)
            .with_payload(b"one".to_vec())
            .with_max_attempts(2),
    ] {
        assert_eq!(store.submit(&conflicting, 300), Err(JobError::Conflict));
    }
    let second = store
        .submit(&request("key-2", "work", EffectClass::ReadOnly), 400)
        .unwrap();
    assert_eq!(second.job.id, "job-2");
    assert_eq!(store.list(10).unwrap().len(), 2);
    drop(store);

    let mut reopened = JobStore::open(&profile.0, Mode::OpenExisting).unwrap();
    let duplicate = reopened.submit(&spec, 500).unwrap();
    assert!(!duplicate.created);
    assert_eq!(duplicate.job.id, "job-1");
    assert_eq!(duplicate.job.created_at, 100);
    let third = reopened
        .submit(&request("key-3", "work", EffectClass::ReadOnly), 600)
        .unwrap();
    assert_eq!(third.job.id, "job-3");
    assert_eq!(third.job.seq, 3);
    let all = kinds(&["work"]);
    reopened.claim_next(700, 1_000, &all).unwrap().unwrap();
    reopened
        .settle("job-1", 1, &JobCompletion::succeeded("done"), 800)
        .unwrap();
    let duplicate = reopened.submit(&spec, 900).unwrap();
    assert!(!duplicate.created);
    assert_eq!(duplicate.job.state, JobState::Succeeded);
}

#[test]
fn recovery_interrupts_side_effecting_and_requeues_read_only() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let all = kinds(&["work"]);
    let side = store
        .submit(
            &request("side", "work", EffectClass::SideEffecting).with_max_attempts(3),
            101,
        )
        .unwrap()
        .job;
    let read_retry = store
        .submit(
            &request("read-retry", "work", EffectClass::ReadOnly).with_max_attempts(3),
            102,
        )
        .unwrap()
        .job;
    let read_final = store
        .submit(
            &request("read-final", "work", EffectClass::ReadOnly).with_max_attempts(1),
            103,
        )
        .unwrap()
        .job;
    let read_cancel = store
        .submit(
            &request("read-cancel", "work", EffectClass::ReadOnly).with_max_attempts(3),
            104,
        )
        .unwrap()
        .job;
    let done = store
        .submit(&request("done", "work", EffectClass::SideEffecting), 105)
        .unwrap()
        .job;
    let timed = store
        .submit(
            &request("timed", "work", EffectClass::SideEffecting).with_timeout_ms(10),
            106,
        )
        .unwrap()
        .job;
    let queued = store
        .submit(&request("queued", "work", EffectClass::SideEffecting), 107)
        .unwrap()
        .job;

    for expected in [&side, &read_retry, &read_final, &read_cancel, &done, &timed] {
        let claimed = store.claim_next(200, 1_000, &all).unwrap().unwrap();
        assert_eq!(&claimed.id, &expected.id);
        assert_eq!(claimed.state, JobState::Running);
    }
    assert!(
        store
            .request_cancel(&read_cancel.id, 250)
            .unwrap()
            .record()
            .cancel_requested
    );
    assert_eq!(
        store
            .settle(&done.id, 1, &JobCompletion::succeeded("ok"), 260)
            .unwrap()
            .state,
        JobState::Succeeded
    );
    assert_eq!(store.expire_timeouts(210).unwrap().len(), 1);
    assert_eq!(
        store.get(&timed.id).unwrap().unwrap().state,
        JobState::TimedOut
    );
    drop(store);

    let reopened = JobStore::open(&profile.0, Mode::OpenExisting).unwrap();
    let (store, report) = reopened.recover(5_000).unwrap();
    let interrupted: Vec<&str> = report
        .interrupted
        .iter()
        .map(|job| job.id.as_str())
        .collect();
    assert_eq!(interrupted, vec![side.id.as_str(), read_final.id.as_str()]);
    let requeued: Vec<&str> = report.requeued.iter().map(|job| job.id.as_str()).collect();
    assert_eq!(requeued, vec![read_retry.id.as_str()]);
    let cancelled: Vec<&str> = report.cancelled.iter().map(|job| job.id.as_str()).collect();
    assert_eq!(cancelled, vec![read_cancel.id.as_str()]);

    let side_after = store.get(&side.id).unwrap().unwrap();
    assert_eq!(side_after.state, JobState::Interrupted);
    assert_eq!(side_after.finished_at, Some(5_000));
    assert_eq!(
        side_after.outcome_code.as_deref(),
        Some(OUTCOME_INTERRUPTED)
    );
    assert!(!side_after.reconciled);
    let retry_after = store.get(&read_retry.id).unwrap().unwrap();
    assert_eq!(retry_after.state, JobState::Queued);
    assert_eq!(retry_after.attempt, 1);
    assert_eq!(retry_after.started_at, None);
    assert_eq!(retry_after.deadline_at, None);
    assert_eq!(retry_after.heartbeat_at, None);
    assert_eq!(retry_after.lease_expires_at, None);
    assert!(!retry_after.cancel_requested);
    assert_eq!(
        store.get(&read_final.id).unwrap().unwrap().state,
        JobState::Interrupted
    );
    assert_eq!(
        store.get(&read_cancel.id).unwrap().unwrap().state,
        JobState::Cancelled
    );
    assert_eq!(
        store.get(&queued.id).unwrap().unwrap().state,
        JobState::Queued
    );
    assert_eq!(
        store.get(&done.id).unwrap().unwrap().state,
        JobState::Succeeded
    );
    assert_eq!(
        store.get(&timed.id).unwrap().unwrap().state,
        JobState::TimedOut
    );

    drop(store);

    // Recovery is idempotent: a second reopen with no running rows changes nothing.
    let reopened = JobStore::open(&profile.0, Mode::OpenExisting).unwrap();
    let (mut store, report) = reopened.recover(5_050).unwrap();
    assert!(report.is_empty());
    assert_eq!(
        store.get(&read_retry.id).unwrap().unwrap().state,
        JobState::Queued
    );
    // Requeued read-only work keeps its original creation order ahead of the
    // later queued job and resumes at attempt 2.
    let claimed = store.claim_next(5_100, 1_000, &all).unwrap().unwrap();
    assert_eq!(claimed.id, read_retry.id);
    assert_eq!(claimed.attempt, 2);
    assert_eq!(claimed.state, JobState::Running);
    let claimed = store.claim_next(5_100, 1_000, &all).unwrap().unwrap();
    assert_eq!(claimed.id, queued.id);
}

#[test]
fn side_effecting_jobs_never_replay_on_recovery_even_with_attempts() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let all = kinds(&["work"]);
    let job = store
        .submit(
            &request("side", "work", EffectClass::SideEffecting).with_max_attempts(8),
            100,
        )
        .unwrap()
        .job;
    store.claim_next(200, 1_000, &all).unwrap().unwrap();
    drop(store);
    let reopened = JobStore::open(&profile.0, Mode::OpenExisting).unwrap();
    let (mut store, report) = reopened.recover(300).unwrap();
    assert_eq!(report.interrupted.len(), 1);
    assert!(report.requeued.is_empty());
    assert_eq!(
        store.get(&job.id).unwrap().unwrap().state,
        JobState::Interrupted
    );
    assert_eq!(store.claim_next(400, 1_000, &all).unwrap(), None);
    assert_eq!(
        store.claim_next(400, 1_000, &kinds(&["other"])).unwrap(),
        None
    );
    assert_eq!(
        store.reconcile(&job.id, &ReconcileEvidence::unknown("no proof"), 500),
        Err(JobError::InconclusiveEvidence)
    );
    assert_eq!(
        store.get(&job.id).unwrap().unwrap().state,
        JobState::Interrupted
    );
    let cancelled = store.request_cancel(&job.id, 500).unwrap();
    assert!(matches!(cancelled, CancelOutcome::NeedsReconciliation(_)));
    assert_eq!(
        store.get(&job.id).unwrap().unwrap().state,
        JobState::Interrupted
    );
}

#[test]
fn reconcile_requires_evidence_and_refuses_replay() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let all = kinds(&["work"]);
    let applied = store
        .submit(&request("applied", "work", EffectClass::SideEffecting), 100)
        .unwrap()
        .job;
    let not_applied = store
        .submit(
            &request("not-applied", "work", EffectClass::SideEffecting),
            101,
        )
        .unwrap()
        .job;
    let queued = store
        .submit(&request("queued", "work", EffectClass::SideEffecting), 102)
        .unwrap()
        .job;
    store.claim_next(200, 1_000, &all).unwrap().unwrap();
    store.claim_next(200, 1_000, &all).unwrap().unwrap();
    drop(store);
    let reopened = JobStore::open(&profile.0, Mode::OpenExisting).unwrap();
    let (mut store, report) = reopened.recover(300).unwrap();
    assert_eq!(report.interrupted.len(), 2);

    assert_eq!(
        store.reconcile(
            &applied.id,
            &ReconcileEvidence::unknown("inconclusive"),
            400
        ),
        Err(JobError::InconclusiveEvidence)
    );
    assert_eq!(
        store.get(&applied.id).unwrap().unwrap().state,
        JobState::Interrupted
    );
    let resolved = store
        .reconcile(&applied.id, &ReconcileEvidence::applied("receipt 42"), 410)
        .unwrap();
    assert_eq!(resolved.state, JobState::Succeeded);
    assert!(resolved.reconciled);
    assert_eq!(resolved.finished_at, Some(410));
    assert_eq!(
        resolved.outcome_code.as_deref(),
        Some(OUTCOME_RECONCILED_APPLIED)
    );
    assert_eq!(resolved.outcome_detail.as_deref(), Some("receipt 42"));
    let duplicate = store
        .reconcile(&applied.id, &ReconcileEvidence::applied("receipt 42"), 420)
        .unwrap();
    assert_eq!(duplicate, resolved);
    assert_eq!(
        store.reconcile(
            &applied.id,
            &ReconcileEvidence::not_applied("contradiction"),
            430
        ),
        Err(JobError::InvalidState {
            current: JobState::Succeeded
        })
    );

    let failed = store
        .reconcile(
            &not_applied.id,
            &ReconcileEvidence::not_applied("no receipt"),
            440,
        )
        .unwrap();
    assert_eq!(failed.state, JobState::Failed);
    assert!(failed.reconciled);
    assert_eq!(
        failed.outcome_code.as_deref(),
        Some(OUTCOME_RECONCILED_NOT_APPLIED)
    );
    assert_eq!(
        store
            .reconcile(
                &not_applied.id,
                &ReconcileEvidence::not_applied("no receipt"),
                450
            )
            .unwrap(),
        failed
    );

    assert_eq!(
        store.reconcile(&queued.id, &ReconcileEvidence::applied("x"), 460),
        Err(JobError::InvalidState {
            current: JobState::Queued
        })
    );
    assert_eq!(
        store.reconcile("missing", &ReconcileEvidence::applied("x"), 460),
        Err(JobError::NotFound)
    );
    assert_eq!(
        store
            .claim_next(500, 1_000, &all)
            .unwrap()
            .map(|job| job.id),
        Some(queued.id.clone())
    );
    assert_eq!(
        store.reconcile(&queued.id, &ReconcileEvidence::applied("x"), 510),
        Err(JobError::InvalidState {
            current: JobState::Running
        })
    );
}

#[test]
fn atomic_publish_after_commit_proven_rollback() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let all = kinds(&["work"]);
    let job = store
        .submit(&request("key-1", "work", EffectClass::SideEffecting), 100)
        .unwrap()
        .job;
    store.claim_next(200, 1_000, &all).unwrap().unwrap();
    store
        .connection()
        .pragma_update(None, "query_only", true)
        .unwrap();
    assert_eq!(
        store.settle(&job.id, 1, &JobCompletion::succeeded("not durable"), 300),
        Err(JobError::NotWritten)
    );
    assert_eq!(
        store.get(&job.id).unwrap().unwrap().state,
        JobState::Running
    );
    assert!(store.is_available());
    assert_eq!(
        store.submit(&request("key-2", "work", EffectClass::ReadOnly), 310),
        Err(JobError::NotWritten)
    );
    assert_eq!(store.get("job-2").unwrap(), None);
    store
        .connection()
        .pragma_update(None, "query_only", false)
        .unwrap();
    let settled = store
        .settle(&job.id, 1, &JobCompletion::succeeded("durable"), 320)
        .unwrap();
    assert_eq!(settled.state, JobState::Succeeded);
    assert_eq!(settled.outcome_detail.as_deref(), Some("durable"));
    let second = store
        .submit(&request("key-2", "work", EffectClass::ReadOnly), 330)
        .unwrap();
    assert_eq!(second.job.id, "job-2");
    assert!(second.created);
}

#[test]
fn unknown_commit_poisons_store_until_reopen() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let all = kinds(&["work"]);
    let job = store
        .submit(&request("key-1", "work", EffectClass::SideEffecting), 100)
        .unwrap()
        .job;
    store.claim_next(200, 1_000, &all).unwrap().unwrap();
    // A proven rollback (query_only write refusal) leaves the store usable.
    store
        .connection()
        .pragma_update(None, "query_only", true)
        .unwrap();
    assert_eq!(
        store.settle(&job.id, 1, &JobCompletion::succeeded("lost"), 300),
        Err(JobError::NotWritten)
    );
    store
        .connection()
        .pragma_update(None, "query_only", false)
        .unwrap();
    assert!(store.is_available());
    assert_eq!(
        store.get(&job.id).unwrap().unwrap().state,
        JobState::Running
    );
    // A reader holding a shared lock makes COMMIT fail with SQLITE_BUSY after
    // the busy timeout. The commit outcome is ambiguous, so the store poisons.
    let reader = Connection::open(profile.0.join(DB_NAME)).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    let _: i64 = reader
        .query_row("SELECT COUNT(*) FROM jobs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(
        store.settle(&job.id, 1, &JobCompletion::succeeded("maybe"), 310),
        Err(JobError::UnknownCommit)
    );
    assert!(!store.is_available());
    assert_eq!(store.get(&job.id), Err(JobError::Unavailable));
    assert_eq!(
        store.submit(&request("key-2", "work", EffectClass::ReadOnly), 320),
        Err(JobError::Unavailable)
    );
    assert_eq!(
        store.claim_next(330, 1_000, &all),
        Err(JobError::Unavailable)
    );
    assert_eq!(
        store.request_cancel(&job.id, 340),
        Err(JobError::Unavailable)
    );
    assert_eq!(
        store.reconcile(&job.id, &ReconcileEvidence::applied("x"), 350),
        Err(JobError::Unavailable)
    );
    assert_eq!(store.expire_timeouts(360), Err(JobError::Unavailable));
    drop(store);
    reader.execute_batch("ROLLBACK").unwrap();
    drop(reader);
    let reopened = JobStore::open(&profile.0, Mode::OpenExisting).unwrap();
    assert_eq!(
        reopened.get(&job.id).unwrap().unwrap().state,
        JobState::Running
    );
    let (store, report) = reopened.recover(400).unwrap();
    assert_eq!(report.interrupted.len(), 1);
    assert_eq!(
        store.get(&job.id).unwrap().unwrap().state,
        JobState::Interrupted
    );
}

#[test]
fn schema_tampering_and_unknown_data_fail_closed() {
    let profile = TempProfile::new();
    let db_path = profile.0.join(DB_NAME);
    assert_eq!(
        JobStore::open(&profile.0, Mode::OpenExisting).err(),
        Some(JobError::Unavailable)
    );
    assert!(!db_path.exists());
    let original = b"unknown durable file; do not rewrite";
    write_private(&db_path, original);
    assert_eq!(
        JobStore::open(&profile.0, Mode::CreateNew).err(),
        Some(JobError::Unavailable)
    );
    assert_eq!(
        JobStore::open(&profile.0, Mode::OpenExisting).err(),
        Some(JobError::WrongFormat)
    );
    assert_eq!(fs::read(&db_path).unwrap(), original);
    fs::remove_file(&db_path).unwrap();

    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    store
        .submit(&request("key", "work", EffectClass::ReadOnly), 100)
        .unwrap();
    drop(store);
    let raw = Connection::open(&db_path).unwrap();
    raw.execute_batch("CREATE TRIGGER tamper AFTER INSERT ON jobs BEGIN SELECT 1; END;")
        .unwrap();
    drop(raw);
    assert_eq!(
        JobStore::open(&profile.0, Mode::OpenExisting).err(),
        Some(JobError::WrongFormat)
    );
    let raw = Connection::open(&db_path).unwrap();
    raw.execute_batch("DROP TRIGGER tamper; PRAGMA user_version = 2;")
        .unwrap();
    drop(raw);
    assert_eq!(
        JobStore::open(&profile.0, Mode::OpenExisting).err(),
        Some(JobError::WrongFormat)
    );
    let raw = Connection::open(&db_path).unwrap();
    raw.pragma_update(None, "user_version", FORMAT).unwrap();
    drop(raw);
    assert!(JobStore::open(&profile.0, Mode::OpenExisting).is_ok());
}

#[test]
fn row_decode_rejects_inconsistent_states() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let job = store
        .submit(&request("key", "work", EffectClass::ReadOnly), 100)
        .unwrap()
        .job;
    drop(store);
    let raw = Connection::open(profile.0.join(DB_NAME)).unwrap();
    raw.execute("UPDATE jobs SET state = 1 WHERE id = ?1", [&job.id])
        .unwrap();
    drop(raw);
    let store = JobStore::open(&profile.0, Mode::OpenExisting).unwrap();
    assert_eq!(store.get(&job.id), Err(JobError::WrongFormat));
    assert_eq!(store.list(10), Err(JobError::WrongFormat));
    assert_eq!(store.recover(200).err(), Some(JobError::WrongFormat));
}

#[test]
fn list_returns_recent_jobs_bounded() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    for index in 0..3 {
        store
            .submit(
                &request(&format!("key-{index}"), "work", EffectClass::ReadOnly),
                100 + index,
            )
            .unwrap();
    }
    let all = store.list(10).unwrap();
    assert_eq!(
        all.iter().map(|job| job.id.as_str()).collect::<Vec<_>>(),
        vec!["job-3", "job-2", "job-1"]
    );
    let limited = store.list(2).unwrap();
    assert_eq!(
        limited
            .iter()
            .map(|job| job.id.as_str())
            .collect::<Vec<_>>(),
        vec!["job-3", "job-2"]
    );
    assert_eq!(store.list(0).unwrap().len(), 1);
    assert_eq!(store.list(usize::MAX).unwrap().len(), 3);
}

#[test]
fn heartbeat_extends_lease_and_reports_cancel() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let all = kinds(&["work"]);
    let job = store
        .submit(&request("key", "work", EffectClass::SideEffecting), 100)
        .unwrap()
        .job;
    let claimed = store.claim_next(1_000, 500, &all).unwrap().unwrap();
    assert_eq!(claimed.heartbeat_at, Some(1_000));
    assert_eq!(claimed.lease_expires_at, Some(1_500));
    assert_eq!(
        store.heartbeat(&job.id, 1, 1_200, 500).unwrap(),
        Heartbeat::Extended
    );
    let extended = store.get(&job.id).unwrap().unwrap();
    assert_eq!(extended.heartbeat_at, Some(1_200));
    assert_eq!(extended.lease_expires_at, Some(1_700));
    assert_eq!(extended.updated_at, 1_000);
    assert_eq!(
        store.heartbeat(&job.id, 2, 1_300, 500).unwrap(),
        Heartbeat::Lost
    );
    store.request_cancel(&job.id, 1_400).unwrap();
    assert_eq!(
        store.heartbeat(&job.id, 1, 1_400, 500).unwrap(),
        Heartbeat::CancelRequested
    );
    store
        .settle(&job.id, 1, &JobCompletion::cancelled("stopped"), 1_500)
        .unwrap();
    assert_eq!(
        store.heartbeat(&job.id, 1, 1_600, 500).unwrap(),
        Heartbeat::Lost
    );
}

#[test]
fn invalid_clock_and_config_are_rejected() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let all = kinds(&["work"]);
    assert_eq!(
        store.submit(&request("key", "work", EffectClass::ReadOnly), u64::MAX),
        Err(JobError::InvalidClock)
    );
    let job = store
        .submit(&request("key", "work", EffectClass::ReadOnly), 100)
        .unwrap()
        .job;
    assert_eq!(
        store.claim_next(100, 0, &all),
        Err(JobError::InvalidRequest(InvalidRequest::Config))
    );
    assert_eq!(
        store.claim_next(100, MAX_LEASE_MS + 1, &all),
        Err(JobError::InvalidRequest(InvalidRequest::Config))
    );
    assert_eq!(
        store.claim_next(u64::MAX, 1_000, &all),
        Err(JobError::InvalidClock)
    );
    assert_eq!(
        store.heartbeat(&job.id, 1, 100, 0),
        Err(JobError::InvalidRequest(InvalidRequest::Config))
    );
    assert_eq!(
        store.claim_next(100, 1_000, &BTreeSet::new()).unwrap(),
        None
    );
    assert_eq!(store.get("").unwrap(), None);
    assert_eq!(store.get(&"x".repeat(MAX_ID_BYTES + 1)).unwrap(), None);
}

#[test]
fn stale_sidecars_block_new_database_creation() {
    let profile = TempProfile::new();
    let sidecar = profile.0.join(format!("{DB_NAME}-journal"));
    fs::write(&sidecar, b"inert").unwrap();
    assert_eq!(
        JobStore::open(&profile.0, Mode::CreateNew).err(),
        Some(JobError::Unavailable)
    );
    assert!(!profile.0.join(DB_NAME).exists());
    assert_eq!(fs::read(&sidecar).unwrap(), b"inert");
}

#[cfg(unix)]
#[test]
fn refuses_symlink_database_without_touching_its_target() {
    let profile = TempProfile::new();
    let other = TempProfile::new();
    let target = other.0.join("outside");
    fs::write(&target, b"unchanged").unwrap();
    std::os::unix::fs::symlink(&target, profile.0.join(DB_NAME)).unwrap();
    assert_eq!(
        JobStore::open(&profile.0, Mode::CreateNew).err(),
        Some(JobError::Unavailable)
    );
    assert_eq!(
        JobStore::open(&profile.0, Mode::OpenExisting).err(),
        Some(JobError::Unavailable)
    );
    assert_eq!(fs::read(&target).unwrap(), b"unchanged");
}

#[test]
fn reopen_preserves_committed_state_and_order() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let all = kinds(&["work"]);
    let first = store
        .submit(&request("a", "work", EffectClass::SideEffecting), 100)
        .unwrap()
        .job;
    let second = store
        .submit(&request("b", "work", EffectClass::SideEffecting), 200)
        .unwrap()
        .job;
    let third = store
        .submit(&request("c", "work", EffectClass::SideEffecting), 300)
        .unwrap()
        .job;
    let claimed = store.claim_next(400, 1_000, &all).unwrap().unwrap();
    assert_eq!(claimed.id, first.id);
    let settled = store
        .settle(&first.id, 1, &JobCompletion::succeeded("ok"), 500)
        .unwrap();
    drop(store);
    let mut reopened = JobStore::open(&profile.0, Mode::OpenExisting).unwrap();
    assert_eq!(reopened.get(&first.id).unwrap().unwrap(), settled);
    assert_eq!(
        reopened.get(&second.id).unwrap().unwrap().state,
        JobState::Queued
    );
    assert_eq!(
        reopened.get(&third.id).unwrap().unwrap().state,
        JobState::Queued
    );
    let claimed = reopened.claim_next(600, 1_000, &all).unwrap().unwrap();
    assert_eq!(claimed.id, second.id);
    assert_eq!(claimed.attempt, 1);
}

#[test]
fn store_capacity_is_bounded_by_max_jobs() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    store
        .submit(&request("first", "work", EffectClass::ReadOnly), 100)
        .unwrap();
    drop(store);
    let raw = Connection::open(profile.0.join(DB_NAME)).unwrap();
    raw.execute(
        "UPDATE job_meta SET value = ?1 WHERE key = 'next_seq'",
        [MAX_JOBS as i64],
    )
    .unwrap();
    drop(raw);
    let mut store = JobStore::open(&profile.0, Mode::OpenExisting).unwrap();
    let last = store
        .submit(&request("last", "work", EffectClass::ReadOnly), 200)
        .unwrap()
        .job;
    assert_eq!(last.seq, MAX_JOBS as u64);
    assert_eq!(last.id, format!("job-{MAX_JOBS}"));
    assert_eq!(
        store
            .submit(&request("overflow", "work", EffectClass::ReadOnly), 300)
            .err(),
        Some(JobError::CapacityExceeded)
    );
    assert!(
        store
            .get(&format!("job-{}", MAX_JOBS + 1))
            .unwrap()
            .is_none()
    );
    drop(store);

    let raw = Connection::open(profile.0.join(DB_NAME)).unwrap();
    raw.execute(
        "UPDATE job_meta SET value = ?1 WHERE key = 'next_seq'",
        [MAX_JOBS as i64 + 1],
    )
    .unwrap();
    drop(raw);
    let mut store = JobStore::open(&profile.0, Mode::OpenExisting).unwrap();
    assert_eq!(
        store
            .submit(&request("invalid", "work", EffectClass::ReadOnly), 400)
            .err(),
        Some(JobError::CapacityExceeded)
    );
    drop(store);

    let raw = Connection::open(profile.0.join(DB_NAME)).unwrap();
    raw.execute("UPDATE job_meta SET value = 0 WHERE key = 'next_seq'", [])
        .unwrap();
    drop(raw);
    assert_eq!(
        JobStore::open(&profile.0, Mode::OpenExisting).err(),
        Some(JobError::WrongFormat)
    );
}

#[test]
fn store_caps_the_sqlite_row_length() {
    use rusqlite::limits::Limit;
    let profile = TempProfile::new();
    let store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    assert_eq!(
        store.connection.limit(Limit::SQLITE_LIMIT_LENGTH).unwrap(),
        SQLITE_ROW_BYTES
    );
}

#[test]
fn timeout_expiry_processes_at_most_one_recovery_batch_per_call() {
    let profile = TempProfile::new();
    let store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    drop(store);
    let total = MAX_RECOVERY_BATCH + 1;
    let raw = Connection::open(profile.0.join(DB_NAME)).unwrap();
    raw.execute_batch("BEGIN IMMEDIATE;").unwrap();
    {
        let mut insert = raw
            .prepare(
                "INSERT INTO jobs(id, seq, idempotency_key, kind, payload, effect, state, \
                 attempt, max_attempts, timeout_ms, created_at, updated_at, started_at, \
                 finished_at, deadline_at, heartbeat_at, lease_expires_at, cancel_requested, \
                 outcome_code, outcome_detail, reconciled) \
                 VALUES (?1, ?2, ?3, 'work', x'', 0, 1, 1, 1, 1000, 100, 100, 100, NULL, 100, \
                 100, 100, 0, NULL, NULL, 0)",
            )
            .unwrap();
        for seq in 1..=total {
            insert
                .execute(rusqlite::params![
                    format!("job-{seq}"),
                    seq as i64,
                    format!("bulk-{seq}")
                ])
                .unwrap();
        }
    }
    raw.execute(
        "UPDATE job_meta SET value = ?1 WHERE key = 'next_seq'",
        [(total + 1) as i64],
    )
    .unwrap();
    raw.execute_batch("COMMIT;").unwrap();
    drop(raw);

    let mut store = JobStore::open(&profile.0, Mode::OpenExisting).unwrap();
    let first = store.expire_timeouts(200).unwrap();
    assert_eq!(first.len(), MAX_RECOVERY_BATCH);
    assert_eq!(first[0].id, "job-1");
    assert_eq!(first[0].state, JobState::TimedOut);
    let second = store.expire_timeouts(200).unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].id, format!("job-{total}"));
    assert!(store.expire_timeouts(200).unwrap().is_empty());
}
