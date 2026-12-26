use std::collections::BTreeSet;
use std::fs;

use super::*;
use crate::model::{EffectClass, JobCompletion, JobRecord, JobState, SubmitRequest};
use crate::store::{JobStore, Mode};
use crate::test_support::TempProfile;

fn kinds(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn submit(store: &mut JobStore, key: &str, kind: &str, payload: &[u8], now: u64) -> JobRecord {
    store
        .submit(
            &SubmitRequest::new(key, kind, EffectClass::SideEffecting)
                .with_payload(payload.to_vec()),
            now,
        )
        .unwrap()
        .job
}

fn seed(profile: &TempProfile) {
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let exec = kinds(&["exec"]);
    submit(&mut store, "key-1", "exec", b"echo first", 1_000);
    submit(&mut store, "key-2", "exec", b"sleep 5", 2_000);
    submit(&mut store, "key-3", "later", b"echo queued", 3_000);
    submit(&mut store, "key-4", "exec", b"false", 4_000);
    submit(&mut store, "key-5", "exec", b"echo cancelled", 5_000);

    assert_eq!(
        store.claim_next(1_100, 1_000, &exec).unwrap().unwrap().id,
        "job-1"
    );
    store
        .settle("job-1", 1, &JobCompletion::succeeded("first output"), 1_200)
        .unwrap();
    assert_eq!(
        store.claim_next(2_100, 1_000, &exec).unwrap().unwrap().id,
        "job-2"
    );
    assert_eq!(
        store.claim_next(4_100, 1_000, &exec).unwrap().unwrap().id,
        "job-4"
    );
    store
        .settle("job-4", 1, &JobCompletion::failed("exit_1", "boom"), 4_200)
        .unwrap();
    store.request_cancel("job-5", 5_100).unwrap();
}

#[test]
fn list_orders_running_first_then_history_newest_finished() {
    let profile = TempProfile::new();
    seed(&profile);
    let reader = ActivityReader::open(&profile.0).unwrap().unwrap();
    let list = reader.list(ACTIVITY_PAGE_LIMIT).unwrap();
    assert_eq!(list.limit, ACTIVITY_PAGE_LIMIT);
    assert!(!list.truncated);
    let running: Vec<&str> = list.running.iter().map(|job| job.id.as_str()).collect();
    assert_eq!(running, ["job-2", "job-3"]);
    assert_eq!(list.running[0].state, JobState::Running);
    assert_eq!(list.running[0].preview, "sleep 5");
    assert_eq!(list.running[1].state, JobState::Queued);
    // An unrecognized job kind may store non-display internal metadata.
    assert_eq!(list.running[1].preview, "");
    let history: Vec<&str> = list.history.iter().map(|job| job.id.as_str()).collect();
    assert_eq!(history, ["job-5", "job-4", "job-1"]);
    assert_eq!(list.history[0].state, JobState::Cancelled);
    assert_eq!(list.history[0].outcome_code.as_deref(), Some("cancelled"));
    assert_eq!(list.history[1].state, JobState::Failed);
    assert_eq!(list.history[1].outcome_code.as_deref(), Some("exit_1"));
    assert_eq!(list.history[2].state, JobState::Succeeded);
    assert_eq!(list.history[2].outcome_code.as_deref(), Some("succeeded"));
    assert_eq!(list.history[2].finished_at, Some(1_200));
}

#[test]
fn detail_returns_payload_and_outcome_without_mutating_the_store() {
    let profile = TempProfile::new();
    seed(&profile);
    let db = profile.0.join("v5-jobs.sqlite3");
    let before = fs::read(&db).unwrap();
    let reader = ActivityReader::open(&profile.0).unwrap().unwrap();
    let list = reader.list(ACTIVITY_PAGE_LIMIT).unwrap();
    assert_eq!(list.running.len(), 2);

    let first = reader.detail("job-1").unwrap().unwrap();
    assert_eq!(first.id, "job-1");
    assert_eq!(first.kind, "exec");
    assert_eq!(first.state, JobState::Succeeded);
    assert_eq!(first.payload, b"echo first");
    assert_eq!(first.outcome_code.as_deref(), Some("succeeded"));
    assert_eq!(first.outcome_detail.as_deref(), Some("first output"));
    assert_eq!(first.created_at, 1_000);
    assert_eq!(first.started_at, Some(1_100));
    assert_eq!(first.finished_at, Some(1_200));

    let running = reader.detail("job-2").unwrap().unwrap();
    assert_eq!(running.state, JobState::Running);
    assert_eq!(running.payload, b"sleep 5");
    assert_eq!(running.outcome_code, None);
    assert_eq!(running.outcome_detail, None);
    assert_eq!(running.started_at, Some(2_100));
    assert_eq!(running.finished_at, None);

    let failed = reader.detail("job-4").unwrap().unwrap();
    assert_eq!(failed.state, JobState::Failed);
    assert_eq!(failed.outcome_code.as_deref(), Some("exit_1"));
    assert_eq!(failed.outcome_detail.as_deref(), Some("boom"));

    assert_eq!(reader.detail("job-999").unwrap(), None);
    assert_eq!(reader.detail("not a job id").unwrap(), None);
    drop(reader);

    let after = fs::read(&db).unwrap();
    assert_eq!(before, after);
    for suffix in ["-journal", "-wal", "-shm"] {
        assert!(!profile.0.join(format!("v5-jobs.sqlite3{suffix}")).exists());
    }
}

#[test]
fn page_is_bounded_and_reports_truncation() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let bulk = kinds(&["bulk"]);
    for index in 1..=105_u64 {
        let key = format!("bulk-{index}");
        submit(&mut store, &key, "bulk", b"echo bulk", 10_000 + index);
        let claimed = store
            .claim_next(10_000 + index, 1_000, &bulk)
            .unwrap()
            .unwrap();
        assert_eq!(claimed.id, format!("job-{index}"));
        store
            .settle(
                &claimed.id,
                1,
                &JobCompletion::succeeded("ok"),
                10_000 + index,
            )
            .unwrap();
    }
    let reader = ActivityReader::open(&profile.0).unwrap().unwrap();
    let list = reader.list(ACTIVITY_PAGE_LIMIT).unwrap();
    assert!(list.running.is_empty());
    assert_eq!(list.history.len(), ACTIVITY_PAGE_LIMIT);
    assert!(list.truncated);
    assert_eq!(list.history.first().unwrap().id, "job-105");
    assert_eq!(list.history.last().unwrap().id, "job-6");

    let small = reader.list(5).unwrap();
    assert_eq!(small.limit, 5);
    assert_eq!(small.history.len(), 5);
    assert!(small.truncated);
    assert_eq!(small.history.first().unwrap().id, "job-105");
}

#[test]
fn running_jobs_take_the_page_before_history() {
    let profile = TempProfile::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let exec = kinds(&["exec"]);
    for index in 1..=3_u64 {
        submit(
            &mut store,
            &format!("run-{index}"),
            "exec",
            b"sleep",
            1_000 + index,
        );
        store
            .claim_next(1_000 + index, 1_000, &exec)
            .unwrap()
            .unwrap();
    }
    for index in 1..=100_u64 {
        submit(
            &mut store,
            &format!("done-{index}"),
            "exec",
            b"echo done",
            2_000 + index,
        );
        let claimed = store
            .claim_next(2_000 + index, 1_000, &exec)
            .unwrap()
            .unwrap();
        store
            .settle(
                &claimed.id,
                1,
                &JobCompletion::succeeded("ok"),
                2_000 + index,
            )
            .unwrap();
    }
    let reader = ActivityReader::open(&profile.0).unwrap().unwrap();
    let list = reader.list(ACTIVITY_PAGE_LIMIT).unwrap();
    assert_eq!(list.running.len(), 3);
    assert_eq!(list.history.len(), ACTIVITY_PAGE_LIMIT - 3);
    assert!(list.truncated);
    assert_eq!(list.running[0].id, "job-3");
    assert_eq!(list.history[0].id, "job-103");
}

#[test]
fn missing_store_is_empty_and_malformed_store_fails_closed() {
    let profile = TempProfile::new();
    assert!(ActivityReader::open(&profile.0).unwrap().is_none());

    fs::write(profile.0.join("v5-jobs.sqlite3"), b"not a job store").unwrap();
    assert!(ActivityReader::open(&profile.0).is_err());
}

#[cfg(unix)]
#[test]
fn symlinked_store_is_refused() {
    use std::os::unix::fs::symlink;
    let profile = TempProfile::new();
    let other = TempProfile::new();
    seed(&other);
    symlink(
        other.0.join("v5-jobs.sqlite3"),
        profile.0.join("v5-jobs.sqlite3"),
    )
    .unwrap();
    assert!(ActivityReader::open(&profile.0).is_err());
}

#[test]
fn page_limit_is_clamped_to_the_activity_bound() {
    use rusqlite::limits::Limit;
    let profile = TempProfile::new();
    seed(&profile);
    let reader = ActivityReader::open(&profile.0).unwrap().unwrap();
    assert_eq!(
        reader.connection.limit(Limit::SQLITE_LIMIT_LENGTH).unwrap(),
        SQLITE_ROW_BYTES
    );
    assert_eq!(reader.list(usize::MAX).unwrap().limit, ACTIVITY_PAGE_LIMIT);
    assert_eq!(reader.list(0).unwrap().limit, 1);
}

#[test]
fn reader_waits_through_a_slow_writer_lock() {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    let profile = TempProfile::new();
    seed(&profile);
    let reader = ActivityReader::open(&profile.0).unwrap().unwrap();
    let timeout: i64 = reader
        .connection
        .pragma_query_value(None, "busy_timeout", |row| row.get(0))
        .unwrap();
    assert_eq!(timeout, 500);
    let blocker = Connection::open(profile.0.join(DB_NAME)).unwrap();
    blocker.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        started_tx.send(()).unwrap();
        reader.list(ACTIVITY_PAGE_LIMIT)
    });
    started_rx.recv().unwrap();
    thread::sleep(Duration::from_millis(200));
    blocker.execute_batch("COMMIT").unwrap();
    let list = handle.join().unwrap().unwrap();
    assert_eq!(list.history.len(), 3);
}
