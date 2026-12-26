use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use comgu_jobs::{EffectClass, JobCompletion, JobRecord, JobStore, Mode, SubmitRequest};
use comgu_local_control::activity::{ACTIVITY_PAGE_LIMIT, ActivityError, ActivityJobDetail};
use comgu_local_control::status_client::StatusReply;
use comgu_local_control::{Challenge, Method, Reply, Request};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const WRONG: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir();
        #[cfg(unix)]
        let base = base.canonicalize().unwrap();
        let path = base.join(format!(
            "comgu5-activity-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        }
        #[cfg(not(unix))]
        {
            fs::create_dir_all(&path).unwrap();
        }
        let path = fs::canonicalize(&path).unwrap_or(path);
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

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

fn seed(profile: &Scratch) {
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
fn list_and_detail_map_the_fixture_store() {
    let profile = Scratch::new();
    seed(&profile);
    let list = comgu_activity::list(&profile.0, ACTIVITY_PAGE_LIMIT).unwrap();
    assert_eq!(list.limit, ACTIVITY_PAGE_LIMIT);
    assert!(!list.truncated);
    let running: Vec<&str> = list.running.iter().map(|job| job.id.as_str()).collect();
    assert_eq!(running, ["job-2", "job-3"]);
    assert_eq!(list.running[0].state, "running");
    assert_eq!(list.running[0].preview, "sleep 5");
    assert_eq!(list.running[1].state, "queued");
    let history: Vec<&str> = list.history.iter().map(|job| job.id.as_str()).collect();
    assert_eq!(history, ["job-5", "job-4", "job-1"]);
    assert_eq!(list.history[0].outcome_code.as_deref(), Some("cancelled"));
    assert_eq!(list.history[1].outcome_code.as_deref(), Some("exit_1"));
    assert_eq!(list.history[2].outcome_code.as_deref(), Some("succeeded"));

    let detail = comgu_activity::detail(&profile.0, "job-1").unwrap();
    assert_eq!(
        detail,
        ActivityJobDetail {
            capture_withheld_reason: None,
            execution: None,
            id: "job-1".to_owned(),
            kind: "exec".to_owned(),
            state: "succeeded".to_owned(),
            command: "echo first".to_owned(),
            command_truncated: false,
            outcome_code: Some("succeeded".to_owned()),
            output: "first output".to_owned(),
            created_at: 1_000,
            started_at: Some(1_100),
            finished_at: Some(1_200),
        }
    );
    let running = comgu_activity::detail(&profile.0, "job-2").unwrap();
    assert_eq!(running.state, "running");
    assert_eq!(running.command, "sleep 5");
    assert_eq!(running.output, "");
    assert_eq!(running.outcome_code, None);
    assert_eq!(running.started_at, Some(2_100));
    assert_eq!(running.finished_at, None);
    assert_eq!(
        comgu_activity::detail(&profile.0, "job-999"),
        Err(ActivityError::NotFound)
    );
}

#[test]
fn missing_store_is_empty_and_malformed_store_is_unavailable() {
    let profile = Scratch::new();
    let list = comgu_activity::list(&profile.0, ACTIVITY_PAGE_LIMIT).unwrap();
    assert!(list.running.is_empty());
    assert!(list.history.is_empty());
    assert!(!list.truncated);
    assert_eq!(
        comgu_activity::detail(&profile.0, "job-1"),
        Err(ActivityError::NotFound)
    );

    fs::write(profile.0.join("v5-jobs.sqlite3"), b"not a job store").unwrap();
    assert_eq!(
        comgu_activity::list(&profile.0, ACTIVITY_PAGE_LIMIT),
        Err(ActivityError::Unavailable)
    );
    assert_eq!(
        comgu_activity::detail(&profile.0, "job-1"),
        Err(ActivityError::Unavailable)
    );
}

#[test]
fn handle_refuses_non_activity_methods_and_missing_ids() {
    let profile = Scratch::new();
    assert_eq!(
        comgu_activity::handle(&profile.0, &Request::new(Method::Status)),
        Reply::ActivityError(ActivityError::Denied)
    );
    assert_eq!(
        comgu_activity::handle(&profile.0, &Request::new(Method::ActivityDetail)),
        Reply::ActivityError(ActivityError::Invalid)
    );
    assert_eq!(
        comgu_activity::handle(&profile.0, &Request::activity_detail("job-1")),
        Reply::ActivityError(ActivityError::NotFound)
    );
}

#[test]
fn command_text_is_bounded_on_a_character_boundary() {
    let profile = Scratch::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let long = "é".repeat(20_000);
    submit(&mut store, "key-long", "exec", long.as_bytes(), 1_000);
    let detail = comgu_activity::detail(&profile.0, "job-1").unwrap();
    assert!(detail.command_truncated);
    assert!(detail.command.len() <= comgu_local_control::activity::ACTIVITY_COMMAND_LIMIT);
    assert!(detail.command.chars().all(|character| character == 'é'));
}

fn handler(profile: &std::path::Path) -> impl FnMut(Request) -> (Reply, bool) + '_ {
    move |request| match request.method {
        Method::Status => (Reply::Status(StatusReply::LeaseHeldStorageNotOpened), false),
        Method::Shutdown => (Reply::Status(StatusReply::LeaseHeldStorageNotOpened), true),
        _ => (comgu_activity::handle(profile, &request), false),
    }
}

#[cfg(unix)]
#[test]
fn unix_socket_round_trip_serves_activity_read_only() {
    use comgu_local_control::transport::{self, ActivityClientError};
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::thread;
    use std::time::{Duration, Instant};

    let profile = Scratch::new();
    seed(&profile);
    let db = profile.0.join("v5-jobs.sqlite3");
    let before = fs::read(&db).unwrap();
    let challenge = Challenge::from_verified_profile(TOKEN).unwrap();
    let listener = transport::unix::bind_private(&profile.0).unwrap();
    let server_profile = profile.0.clone();
    let server = thread::spawn(move || {
        transport::unix::serve_requests(&listener, &challenge, handler(&server_profile))
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    let list = loop {
        match transport::request_activity_list(&profile.0, TOKEN) {
            Err(ActivityClientError::Connect) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            other => break other.unwrap(),
        }
    };
    assert_eq!(list.running.len(), 2);
    assert_eq!(list.history.len(), 3);
    let detail = transport::request_activity_detail(&profile.0, TOKEN, "job-1").unwrap();
    assert_eq!(detail.command, "echo first");
    assert_eq!(detail.output, "first output");
    assert_eq!(
        transport::request_activity_list(&profile.0, WRONG),
        Err(ActivityClientError::Refused(ActivityError::Denied))
    );
    assert_eq!(
        transport::request_activity_detail(&profile.0, TOKEN, "job-999"),
        Err(ActivityClientError::Refused(ActivityError::NotFound))
    );
    assert_eq!(
        transport::request_activity_detail(&profile.0, TOKEN, "bad id"),
        Err(ActivityClientError::Invalid)
    );

    let mut raw = UnixStream::connect(profile.0.join("control.sock")).unwrap();
    raw.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    writeln!(
        raw,
        "{{\"token\":\"{TOKEN}\",\"method\":\"activity.detail\"}}"
    )
    .unwrap();
    let mut reply = Vec::new();
    raw.read_to_end(&mut reply).unwrap();
    assert_eq!(
        comgu_local_control::activity::decode_list_reply(&reply),
        Err(comgu_local_control::activity::ActivityDecodeError::Refused(
            ActivityError::Denied
        ))
    );

    assert_eq!(
        transport::request(&profile.0, TOKEN, Method::Shutdown),
        Ok(StatusReply::LeaseHeldStorageNotOpened)
    );
    assert!(server.join().unwrap());
    transport::unix::remove_own(&profile.0).unwrap();
    assert_eq!(fs::read(&db).unwrap(), before);
    for suffix in ["-journal", "-wal", "-shm"] {
        assert!(!profile.0.join(format!("v5-jobs.sqlite3{suffix}")).exists());
    }
}

#[cfg(windows)]
#[test]
fn windows_pipe_round_trip_serves_activity_read_only() {
    use comgu_local_control::transport::{self, ActivityClientError};
    use std::thread;
    use std::time::{Duration, Instant};

    let profile = Scratch::new();
    seed(&profile);
    let db = profile.0.join("v5-jobs.sqlite3");
    let before = fs::read(&db).unwrap();
    let challenge = Challenge::from_verified_profile(TOKEN).unwrap();
    let server_profile = profile.0.clone();
    let server = thread::spawn(move || {
        transport::windows::serve_requests(&server_profile, &challenge, handler(&server_profile))
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    let list = loop {
        match transport::request_activity_list(&profile.0, TOKEN) {
            Err(ActivityClientError::Connect) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            other => break other.unwrap(),
        }
    };
    assert_eq!(list.running.len(), 2);
    assert_eq!(list.history.len(), 3);
    let detail = transport::request_activity_detail(&profile.0, TOKEN, "job-1").unwrap();
    assert_eq!(detail.command, "echo first");
    assert_eq!(detail.output, "first output");
    assert_eq!(
        transport::request_activity_list(&profile.0, WRONG),
        Err(ActivityClientError::Refused(ActivityError::Denied))
    );
    assert_eq!(
        transport::request_activity_detail(&profile.0, TOKEN, "job-999"),
        Err(ActivityClientError::Refused(ActivityError::NotFound))
    );
    assert_eq!(
        transport::request(&profile.0, TOKEN, Method::Shutdown),
        Ok(StatusReply::LeaseHeldStorageNotOpened)
    );
    assert_eq!(server.join().unwrap(), Ok(()));
    assert_eq!(fs::read(&db).unwrap(), before);
    for suffix in ["-journal", "-wal", "-shm"] {
        assert!(!profile.0.join(format!("v5-jobs.sqlite3{suffix}")).exists());
    }
}

#[test]
fn list_clamps_the_page_limit() {
    let profile = Scratch::new();
    let capped = comgu_activity::list(&profile.0, 1000).unwrap();
    assert_eq!(capped.limit, ACTIVITY_PAGE_LIMIT);
    let floor = comgu_activity::list(&profile.0, 0).unwrap();
    assert_eq!(floor.limit, 1);
}

#[test]
fn real_job_projection_hides_internal_fields_and_missing_output_is_not_success() {
    use comgu_local_control::activity::ActivityOutputSource;
    let profile = Scratch::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let kind = "scoped_exec_command";
    let first = submit(
        &mut store,
        "a",
        kind,
        br#"{"scope":"private-scope","fingerprint":"sensitive-id","command":"pwd","cwd":"/work"}"#,
        10,
    );
    let page = comgu_activity::list(&profile.0, 5).unwrap();
    assert_eq!(page.running[0].preview, "pwd");
    let detail = comgu_activity::detail(&profile.0, &first.id).unwrap();
    let entry = detail.execution.unwrap();
    assert_eq!(
        (
            entry.cwd.as_deref(),
            entry.command.as_str(),
            entry.exit_code
        ),
        (Some("/work"), "pwd", None)
    );
    assert_eq!(
        (entry.output_source, entry.combined_output),
        (ActivityOutputSource::Unavailable, None)
    );
    store.claim_next(11, 500, &kinds(&[kind])).unwrap().unwrap();
    store
        .settle(
            &first.id,
            1,
            &JobCompletion::failed("exit:12", "exit code: 12; output: actual line"),
            12,
        )
        .unwrap();
    let detail = comgu_activity::detail(&profile.0, &first.id).unwrap();
    let json =
        String::from_utf8(comgu_local_control::activity::encode_detail_reply(&detail)).unwrap();
    for hidden in ["private-scope", "sensitive-id", "fingerprint"] {
        assert!(!json.contains(hidden));
    }
    let entry = detail.execution.unwrap();
    assert_eq!(
        (
            entry.exit_code,
            entry.combined_output.as_deref(),
            entry.output_source
        ),
        (
            Some(12),
            Some("actual line"),
            ActivityOutputSource::RecordedSummary
        )
    );

    let second = submit(
        &mut store,
        "b",
        kind,
        br#"{"command":"env API_KEY=test-example cli","fingerprint":"xyz","cwd":"/work"}"#,
        13,
    );
    store.claim_next(14, 500, &kinds(&[kind])).unwrap().unwrap();
    store
        .settle(
            &second.id,
            1,
            &JobCompletion::succeeded("exit code: 0; output: test-example"),
            15,
        )
        .unwrap();
    let detail = comgu_activity::detail(&profile.0, &second.id).unwrap();
    let json =
        String::from_utf8(comgu_local_control::activity::encode_detail_reply(&detail)).unwrap();
    assert!(!json.contains("test-example"));
    assert_eq!(
        comgu_activity::list(&profile.0, 3).unwrap().history[0].preview,
        "[redacted]"
    );
    let broken = submit(&mut store, "c", kind, b"invalid internal payload", 16);
    let detail = comgu_activity::detail(&profile.0, &broken.id).unwrap();
    assert!(detail.execution.is_none() && detail.command.is_empty());
}

#[test]
fn observers_are_weak_runtime_scoped_and_never_invent_rows_or_read_again_after_settlement() {
    use comgu_jobs::activity::{OutputObserver, OutputRegistry};
    use comgu_local_control::activity::ActivityOutputSource;
    use std::sync::Arc;
    struct Source;
    impl OutputObserver for Source {
        fn snapshot(&self) -> Option<(String, bool)> {
            Some(("first line\n".into(), false))
        }
    }
    let profile = Scratch::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let kind = "exec_command";
    let job = submit(
        &mut store,
        "one",
        kind,
        br#"{"command":"pwd","cwd":"work"}"#,
        10,
    );
    let registry = OutputRegistry::default();
    let other = OutputRegistry::default();
    let source: Arc<dyn OutputObserver> = Arc::new(Source);
    registry.attach(&job.id, &source);
    registry.attach("nonexistent", &source);
    assert!(other.snapshot(&job.id).is_none());
    assert_eq!(
        comgu_activity::handle_with_outputs(
            &profile.0,
            &Request::activity_detail("nonexistent"),
            Some(&registry)
        ),
        Reply::ActivityError(ActivityError::NotFound)
    );
    for _ in 0..2 {
        let Reply::ActivityDetail(row) = comgu_activity::handle_with_outputs(
            &profile.0,
            &Request::activity_detail(&job.id),
            Some(&registry),
        ) else {
            panic!()
        };
        let data = row.execution.unwrap();
        assert_eq!(
            (data.combined_output.as_deref(), data.output_source),
            (Some("first line\n"), ActivityOutputSource::LivePty)
        );
    }
    store.claim_next(11, 500, &kinds(&[kind])).unwrap().unwrap();
    store
        .settle(
            &job.id,
            1,
            &JobCompletion::succeeded("exit code: 0; output:"),
            12,
        )
        .unwrap();
    let Reply::ActivityDetail(row) = comgu_activity::handle_with_outputs(
        &profile.0,
        &Request::activity_detail(&job.id),
        Some(&registry),
    ) else {
        panic!()
    };
    let data = row.execution.unwrap();
    assert_eq!(
        (data.output_source, data.combined_output.as_deref()),
        (ActivityOutputSource::RecordedSummary, Some(""))
    );
    drop(source);
    assert!(registry.snapshot(&job.id).is_none());
}

#[test]
fn capped_historical_command_and_unlabelled_profile_secret_are_not_displayed() {
    let profile = Scratch::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let kind = "scoped_exec_command";
    let capped = "p".repeat(1024);
    let payload =
        serde_json::to_vec(&serde_json::json!({"command":capped,"cwd":"public"})).unwrap();
    let job = submit(&mut store, "old", kind, &payload, 100);
    let detail = comgu_activity::detail(&profile.0, &job.id).unwrap();
    assert!(detail.command_truncated);
    assert_eq!(detail.command, "[redacted]");
    assert_eq!(detail.execution.unwrap().command, "[redacted]");
    let job = submit(
        &mut store,
        "current",
        kind,
        br#"{"command":"echo plain-value","cwd":"here"}"#,
        101,
    );
    let cfg = comgu_jobs::presentation::ActivityFilter::new(|s| s.contains("plain-value"));
    let reg = comgu_jobs::activity::OutputRegistry::default().with_filter(cfg);
    let Reply::ActivityDetail(detail) = comgu_activity::handle_with_outputs(
        &profile.0,
        &Request::activity_detail(&job.id),
        Some(&reg),
    ) else {
        panic!()
    };
    assert_eq!(detail.command, "[redacted]");
    let Reply::ActivityList(rows) = comgu_activity::handle_with_outputs(
        &profile.0,
        &Request::new(Method::ActivityList),
        Some(&reg),
    ) else {
        panic!()
    };
    assert!(
        rows.running
            .iter()
            .all(|r| !r.preview.contains("plain-value") && !r.preview.contains("pppppp"))
    );
}

#[test]
fn locked_capture_reason_survives_reopen_but_is_not_attached_to_ordinary_jobs() {
    use comgu_local_control::activity::ActivityCaptureReason;
    let profile = Scratch::new();
    let mut store = JobStore::open(&profile.0, Mode::CreateNew).unwrap();
    let locked = submit(
        &mut store,
        "withheld",
        "exec_command",
        br#"{"command":"[redacted]","cwd":"[redacted]","capture_withheld":true}"#,
        101,
    );
    let normal = submit(
        &mut store,
        "ordinary",
        "exec_command",
        br#"{"command":"cargo fmt","cwd":"public"}"#,
        102,
    );
    let old = comgu_activity::detail(&profile.0, &locked.id).unwrap();
    assert_eq!(
        old.capture_withheld_reason,
        Some(ActivityCaptureReason::CredentialUnavailable)
    );
    assert_eq!(old.command, "[redacted]");
    let regained = comgu_activity::detail(&profile.0, &normal.id).unwrap();
    assert!(regained.capture_withheld_reason.is_none());
    assert_eq!(regained.command, "cargo fmt");
}
