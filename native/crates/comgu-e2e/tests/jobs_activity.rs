#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_jobs::JobState;
use comgu_local_control::activity::{
    ACTIVITY_COMMAND_LIMIT, ACTIVITY_OUTPUT_LIMIT, ACTIVITY_PAGE_LIMIT, ActivityError,
};
use comgu_local_control::status_client::StatusReply;
use comgu_local_control::transport::{self, ActivityClientError};
use comgu_local_control::{Method, Reply, Request};
use serde_json::json;
use std::fs;
use std::thread;
use std::time::{Duration, Instant};
use support::*;

fn handler(profile: &std::path::Path) -> impl FnMut(Request) -> (Reply, bool) + '_ {
    move |request| match request.method {
        Method::Status => (Reply::Status(StatusReply::LeaseHeldStorageNotOpened), false),
        Method::Shutdown => (Reply::Status(StatusReply::LeaseHeldStorageNotOpened), true),
        _ => (comgu_activity::handle(profile, &request), false),
    }
}

#[test]
fn exec_sessions_are_recorded_and_served_over_the_authenticated_control_channel() {
    let fixture = E2eFixture::new("jobs-activity");
    let server = TestServer::start(fixture.backend.clone(), all_on_live());
    let fixture_bin = fixture.fixture_bin.clone();

    // 1. Successful exec session.
    let ok = server.call(
        json!(1),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "args activity-one"),
            "workdir": "/project",
        }),
    );
    let rpc = ok.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 0);
    let ok_job = wait_for_exec_job(&fixture.backend, "args activity-one", JobState::Succeeded);

    // 2. Failed exec session with a nonzero exit code.
    let failed = server.call(
        json!(2),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "exit 5"),
            "workdir": "/project",
        }),
    );
    let rpc = failed.sse_json();
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 5);
    let failed_job = wait_for_exec_job(&fixture.backend, "exit 5", JobState::Failed);
    assert_eq!(failed_job.outcome_code.as_deref(), Some("exit:5"));

    // 3. Cancelled exec session.
    let started = server.call(
        json!(3),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "sleep 30000"),
            "workdir": "/project",
            "yield_time_ms": 250,
        }),
    );
    let rpc = started.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let session_id = rpc["result"]["structuredContent"]["session_id"]
        .as_u64()
        .expect("running session") as i64;
    let running_job = wait_for_exec_job(&fixture.backend, "sleep 30000", JobState::Running);
    assert!(running_job.finished_at.is_none());
    let cancelled = server.call(
        json!(4),
        "write_stdin",
        json!({
            "session_id": session_id,
            "chars": "\u{3}",
            "yield_time_ms": 5000,
        }),
    );
    assert!(cancelled.sse_json()["result"].get("isError").is_none());
    let cancelled_job = wait_for_exec_job(&fixture.backend, "sleep 30000", JobState::Cancelled);
    assert_eq!(cancelled_job.outcome_code.as_deref(), Some("cancelled"));

    // 4. Large output session: the recorded detail stays bounded.
    let flood = server.call(
        json!(5),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "flood 2097152"),
            "workdir": "/project",
        }),
    );
    let rpc = flood.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 0);
    let flood_job = wait_for_exec_job(&fixture.backend, "flood 2097152", JobState::Succeeded);
    assert!(
        flood_job.outcome_detail.as_deref().unwrap().len() <= 4096,
        "{flood_job:?}"
    );

    // The authenticated local control channel serves the activity feed read-only.
    let profile = &fixture.profile.0;
    let db = profile.join("v5-jobs.sqlite3");
    let before = fs::read(&db).unwrap();
    let token = control_token(profile);
    let secret = token.as_str().to_owned();
    let challenge = token.challenge().expect("challenge");

    #[cfg(unix)]
    let server_thread = {
        let listener = transport::unix::bind_private(profile).expect("bind private socket");
        let server_profile = profile.clone();
        thread::spawn(move || {
            transport::unix::serve_requests(&listener, &challenge, handler(&server_profile))
        })
    };
    #[cfg(windows)]
    let server_thread = {
        let server_profile = profile.clone();
        thread::spawn(move || {
            transport::windows::serve_requests(
                &server_profile,
                &challenge,
                handler(&server_profile),
            )
        })
    };

    let deadline = Instant::now() + Duration::from_secs(10);
    let list = loop {
        match transport::request_activity_list(profile, &secret) {
            Err(ActivityClientError::Connect) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(ActivityClientError::Refused(ActivityError::Unavailable))
                if Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(10));
            }
            other => break other.expect("activity list"),
        }
    };
    assert!(list.running.is_empty(), "{list:?}");
    assert_eq!(list.history.len(), 4, "{list:?}");
    assert_eq!(list.limit, ACTIVITY_PAGE_LIMIT);
    assert!(!list.truncated);

    let summary = |id: &str| {
        list.history
            .iter()
            .find(|job| job.id == id)
            .unwrap_or_else(|| panic!("missing {id} in {:?}", list.history))
    };
    let ok_summary = summary(&ok_job.id);
    assert_eq!(ok_summary.kind, "exec_command");
    assert_eq!(ok_summary.state, "succeeded");
    assert_eq!(ok_summary.outcome_code.as_deref(), Some("succeeded"));
    assert!(
        ok_summary.preview.contains("args activity-one"),
        "{}",
        ok_summary.preview
    );
    let failed_summary = summary(&failed_job.id);
    assert_eq!(failed_summary.state, "failed");
    assert_eq!(failed_summary.outcome_code.as_deref(), Some("exit:5"));
    let cancelled_summary = summary(&cancelled_job.id);
    assert_eq!(cancelled_summary.state, "cancelled");
    assert_eq!(cancelled_summary.outcome_code.as_deref(), Some("cancelled"));
    let flood_summary = summary(&flood_job.id);
    assert_eq!(flood_summary.state, "succeeded");
    assert!(
        flood_summary.preview.contains("flood 2097152"),
        "{}",
        flood_summary.preview
    );

    // Detail: command + bounded output for the successful session.
    let detail = transport::request_activity_detail(profile, &secret, &ok_job.id).expect("detail");
    assert_eq!(detail.id, ok_job.id);
    assert_eq!(detail.kind, "exec_command");
    assert_eq!(detail.state, "succeeded");
    assert_eq!(detail.outcome_code.as_deref(), Some("succeeded"));
    assert!(
        detail.command.contains("args activity-one"),
        "{}",
        detail.command
    );
    let receipt = detail.execution.as_ref().expect("real terminal receipt");
    assert_eq!(receipt.exit_code, Some(0));
    assert!(
        receipt
            .combined_output
            .as_deref()
            .unwrap()
            .contains("ARGS:activity-one")
    );
    assert_eq!(
        receipt.output_source,
        comgu_local_control::activity::ActivityOutputSource::RecordedSummary
    );
    assert!(!detail.command_truncated);
    assert!(detail.command.len() <= ACTIVITY_COMMAND_LIMIT);
    assert!(detail.output.contains("exit code: 0"), "{}", detail.output);
    assert!(
        detail.output.contains("ARGS:activity-one"),
        "{}",
        detail.output
    );
    assert!(detail.output.len() <= ACTIVITY_OUTPUT_LIMIT);
    assert!(detail.created_at <= detail.started_at.unwrap());
    assert!(detail.started_at.unwrap() <= detail.finished_at.unwrap());

    // Detail for the cancelled session.
    let cancelled_detail =
        transport::request_activity_detail(profile, &secret, &cancelled_job.id).expect("detail");
    assert_eq!(cancelled_detail.state, "cancelled");
    assert!(cancelled_detail.command.contains("sleep 30000"));
    assert!(
        cancelled_detail.output.contains("exit code:"),
        "{}",
        cancelled_detail.output
    );

    // Detail for the large output session stays bounded.
    let flood_detail =
        transport::request_activity_detail(profile, &secret, &flood_job.id).expect("detail");
    assert_eq!(flood_detail.state, "succeeded");
    assert!(
        flood_detail.output.len() <= ACTIVITY_OUTPUT_LIMIT,
        "{}",
        flood_detail.output.len()
    );
    assert!(
        flood_detail.output.contains("exit code: 0"),
        "{}",
        flood_detail.output
    );
    assert!(
        flood_detail.output.contains("bytes omitted"),
        "{}",
        flood_detail.output
    );

    // Authentication and bounded id checks.
    let wrong = "f".repeat(64);
    assert_eq!(
        transport::request_activity_list(profile, &wrong),
        Err(ActivityClientError::Refused(ActivityError::Denied))
    );
    assert_eq!(
        transport::request_activity_detail(profile, &secret, "job-999"),
        Err(ActivityClientError::Refused(ActivityError::NotFound))
    );
    assert_eq!(
        transport::request_activity_detail(profile, &secret, "bad id"),
        Err(ActivityClientError::Invalid)
    );

    // Stop the host loop and clean up the socket.
    assert_eq!(
        transport::request(profile, &secret, Method::Shutdown),
        Ok(StatusReply::LeaseHeldStorageNotOpened)
    );
    #[cfg(unix)]
    {
        assert!(server_thread.join().unwrap());
        transport::unix::remove_own(profile).unwrap();
    }
    #[cfg(windows)]
    {
        assert_eq!(server_thread.join().unwrap(), Ok(()));
    }

    // Activity reads never mutate the store.
    assert_eq!(fs::read(&db).unwrap(), before);
    assert_no_job_sidecars(profile);

    drop(server);
    fixture.shutdown();
}
