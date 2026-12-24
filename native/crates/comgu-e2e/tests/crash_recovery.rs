#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_exec::ExecJobRecorder;
use comgu_jobs::{HandlerRegistry, JobRuntime, JobState, JobStore, Mode, RuntimeConfig};
use serde_json::json;
use std::fs;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use support::*;

#[test]
fn killed_exec_child_settles_job_failed_and_reopen_keeps_state() {
    let fixture = E2eFixture::new("crash-child");
    let server = TestServer::start(fixture.backend.clone(), all_on_live());
    let fixture_bin = fixture.fixture_bin.clone();

    let started = server.call(
        json!(1),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "hold crash-child"),
            "workdir": "/project",
            "yield_time_ms": 250,
        }),
    );
    let rpc = started.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let structured = &rpc["result"]["structuredContent"];
    let session_id = structured["session_id"].as_u64().expect("running session") as i64;
    let status_handle = structured["status_handle"].as_str().unwrap().to_owned();
    let initial = structured["output"].as_str().unwrap_or("").to_owned();
    let output = poll_output(&server, session_id, &initial, "PID:");
    let child_pid = parse_marker(&output, "PID:").expect("child pid");
    assert!(
        process_alive(child_pid),
        "fixture child {child_pid} should be running"
    );

    let running = wait_for_exec_job(&fixture.backend, "hold crash-child", JobState::Running);
    assert!(running.finished_at.is_none());

    // Kill the child process mid-exec.
    assert!(kill_process(child_pid), "kill child {child_pid}");
    let exited = wait_for_session_exit(&server, session_id);
    let structured = &exited["result"]["structuredContent"];
    if cfg!(windows) {
        assert_eq!(structured["exit_code"], 1, "{exited}");
    } else {
        assert!(structured.get("exit_code").is_none(), "{exited}");
    }
    let status = wait_for_status(&server, session_id, &status_handle, "exited");
    assert_eq!(
        status["result"]["structuredContent"]["command_status"],
        "exited"
    );

    let job = wait_for_exec_job(&fixture.backend, "hold crash-child", JobState::Failed);
    let expected_code = if cfg!(windows) {
        "exit:1"
    } else {
        "exit:unknown"
    };
    assert_eq!(job.outcome_code.as_deref(), Some(expected_code), "{job:?}");
    let detail = job.outcome_detail.as_deref().unwrap();
    if cfg!(windows) {
        assert!(detail.contains("exit code: 1"), "{detail}");
    } else {
        assert!(detail.contains("exit code: unknown"), "{detail}");
    }
    assert!(job.finished_at.is_some());
    let job_id = job.id.clone();
    let finished_at = job.finished_at;
    let outcome_detail = job.outcome_detail.clone();

    drop(server);
    fixture.shutdown();

    // Reopen the durable store: the settled state is persisted and recovery is a no-op.
    let store = JobStore::open(&fixture.profile.0, Mode::OpenExisting).expect("reopen store");
    let (store, report) = store.recover(now_ms()).expect("recover");
    assert!(report.is_empty(), "{report:?}");
    let reopened = store.get(&job_id).expect("get").expect("job");
    assert_eq!(reopened.state, JobState::Failed);
    assert_eq!(reopened.outcome_code.as_deref(), Some(expected_code));
    assert_eq!(reopened.outcome_detail, outcome_detail);
    assert_eq!(reopened.finished_at, finished_at);
    drop(store);

    // A second reopen through the runtime does not replay or alter the terminal job.
    let recorder = Arc::new(ExecJobRecorder::new());
    let mut handlers = HandlerRegistry::new();
    recorder.register(&mut handlers).unwrap();
    let (runtime, report) = JobRuntime::open(
        &fixture.profile.0,
        Mode::OpenExisting,
        RuntimeConfig::new(1).with_poll_interval_ms(10),
        handlers,
    )
    .expect("reopen runtime");
    assert!(report.is_empty(), "{report:?}");
    let after = runtime.get(&job_id).expect("get").expect("job");
    assert_eq!(after.state, JobState::Failed);
    assert_eq!(after.outcome_code.as_deref(), Some(expected_code));
    assert_eq!(after.finished_at, finished_at);
    runtime.shutdown();
    assert_no_job_sidecars(&fixture.profile.0);
}

#[test]
fn killed_core_process_mid_exec_recovers_job_interrupted_on_reopen() {
    let scratch = Scratch::new("crash-core");
    let root = scratch.dir("project");
    let profile = TempProfile::new("crash-core");
    let info = scratch.path("core-info.txt");
    let fixture_bin = fixture_in(&root);
    let command_line = command(&fixture_bin, "hold crash-core");

    let mut helper = Command::new(core_helper_binary())
        .arg(&profile.0)
        .arg(&root)
        .arg(&info)
        .arg(&command_line)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn core helper");

    // Wait for the helper to start the real exec session and report its ids.
    let deadline = Instant::now() + Duration::from_secs(30);
    let (job_id, child_pid) = loop {
        if let Ok(text) = fs::read_to_string(&info) {
            let parts: Vec<&str> = text.split_whitespace().collect();
            if parts.len() == 3
                && let (Ok(_session), Ok(pid)) = (parts[1].parse::<i64>(), parts[2].parse::<u32>())
            {
                break (parts[0].to_owned(), pid);
            }
        }
        if let Ok(Some(status)) = helper.try_wait() {
            panic!("core helper exited early: {status}");
        }
        assert!(
            Instant::now() < deadline,
            "core helper did not report its session"
        );
        thread::sleep(Duration::from_millis(20));
    };
    assert!(
        process_alive(child_pid),
        "fixture child {child_pid} should be running"
    );

    // Kill the Core process mid-exec: the job is left RUNNING in the durable store.
    helper.kill().expect("kill core helper");
    let _ = helper.wait();
    if process_alive(child_pid) {
        // On Unix the PTY child is in its own session and survives the Core crash;
        // clean it up so the test leaves no orphan behind.
        let _ = kill_process(child_pid);
    }
    assert!(
        wait_until_dead(child_pid, Duration::from_secs(10)),
        "fixture child {child_pid} survived cleanup"
    );

    // Reopen the store: startup recovery interrupts the side-effecting job, never replays it.
    let store = JobStore::open(&profile.0, Mode::OpenExisting).expect("reopen store");
    let (store, report) = store.recover(now_ms()).expect("recover");
    let interrupted: Vec<&str> = report
        .interrupted
        .iter()
        .map(|job| job.id.as_str())
        .collect();
    assert_eq!(interrupted, [job_id.as_str()], "{report:?}");
    assert!(
        report.requeued.is_empty() && report.cancelled.is_empty(),
        "{report:?}"
    );
    let job = store.get(&job_id).expect("get").expect("job");
    assert_eq!(job.state, JobState::Interrupted);
    assert_eq!(job.outcome_code.as_deref(), Some("interrupted"));
    assert!(
        job.outcome_detail
            .as_deref()
            .unwrap()
            .contains("reconcile evidence"),
        "{job:?}"
    );
    assert!(!job.reconciled);
    assert!(job.finished_at.is_some());
    let finished_at = job.finished_at;
    assert!(
        String::from_utf8_lossy(&job.payload).contains("hold crash-core"),
        "{job:?}"
    );
    drop(store);

    // Reopening again is stable: interrupted is not replayed or re-queued.
    let store = JobStore::open(&profile.0, Mode::OpenExisting).expect("reopen store again");
    let (store, report) = store.recover(now_ms()).expect("recover again");
    assert!(report.is_empty(), "{report:?}");
    let again = store.get(&job_id).expect("get").expect("job");
    assert_eq!(again.state, JobState::Interrupted);
    assert_eq!(again.finished_at, finished_at);
    drop(store);

    // A runtime opened on the recovered store does not claim the interrupted job.
    let recorder = Arc::new(ExecJobRecorder::new());
    let mut handlers = HandlerRegistry::new();
    recorder.register(&mut handlers).unwrap();
    let (runtime, report) = JobRuntime::open(
        &profile.0,
        Mode::OpenExisting,
        RuntimeConfig::new(1).with_poll_interval_ms(10),
        handlers,
    )
    .expect("reopen runtime");
    assert!(report.is_empty(), "{report:?}");
    for _ in 0..10 {
        let after = runtime.get(&job_id).expect("get").expect("job");
        assert_eq!(after.state, JobState::Interrupted);
        assert_eq!(after.attempt, 1);
        assert_eq!(after.finished_at, finished_at);
        assert_eq!(runtime.list(10).expect("list").len(), 1);
        thread::sleep(Duration::from_millis(20));
    }
    runtime.shutdown();
    assert_no_job_sidecars(&profile.0);
}
