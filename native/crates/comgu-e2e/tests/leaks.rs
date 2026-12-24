#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_exec::{ExecConfig, ExecStatus};
use comgu_files::ApprovedRoots;
use comgu_jobs::JobState;
use comgu_local_control::status_client::StatusReply;
use comgu_local_control::transport::{self, ActivityClientError};
use comgu_local_control::{Challenge, Method, Reply, Request};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use support::*;

struct TreeSession {
    session_id: i64,
    child_pid: u32,
    descendant_pid: u32,
    heartbeat: PathBuf,
}

fn start_tree_session(server: &TestServer, fixture_bin: &Path, heartbeat: &Path) -> TreeSession {
    let started = server.call(
        json!(1),
        "exec_command",
        json!({
            "cmd": command(fixture_bin, &format!("tree \"{}\"", heartbeat.display())),
            "workdir": "/project",
            "yield_time_ms": 250,
        }),
    );
    let rpc = started.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let structured = &rpc["result"]["structuredContent"];
    let session_id = structured["session_id"].as_u64().expect("running session") as i64;
    let initial = structured["output"].as_str().unwrap_or("").to_owned();
    let output = poll_output_until(
        server,
        session_id,
        &initial,
        Duration::from_secs(20),
        |text| parse_marker(text, "PID:").is_some() && parse_marker(text, "DESCENDANT:").is_some(),
    );
    let child_pid = parse_marker(&output, "PID:").expect("child pid");
    let descendant_pid = parse_marker(&output, "DESCENDANT:").expect("descendant pid");

    // The heartbeat file proves the descendant is alive and writing.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let size = fs::metadata(heartbeat).map(|meta| meta.len()).unwrap_or(0);
        if size >= 2 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "heartbeat descendant did not write to {}",
            heartbeat.display()
        );
        thread::sleep(Duration::from_millis(25));
    }
    TreeSession {
        session_id,
        child_pid,
        descendant_pid,
        heartbeat: heartbeat.to_path_buf(),
    }
}

fn assert_tree_dead(tree: &TreeSession) {
    assert!(
        wait_until_dead(tree.child_pid, Duration::from_secs(10)),
        "child {} still alive",
        tree.child_pid
    );
    assert!(
        wait_until_dead(tree.descendant_pid, Duration::from_secs(10)),
        "descendant {} still alive",
        tree.descendant_pid
    );
    // Once the tree is dead the heartbeat file must stop growing.
    let size = fs::metadata(&tree.heartbeat)
        .map(|meta| meta.len())
        .unwrap_or(0);
    let deadline = Instant::now() + Duration::from_millis(400);
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
        let now = fs::metadata(&tree.heartbeat)
            .map(|meta| meta.len())
            .unwrap_or(0);
        assert_eq!(
            now, size,
            "heartbeat file kept growing after the process tree was killed"
        );
    }
}

#[test]
fn no_orphan_processes_after_cancel_close_and_shutdown() {
    let fixture = E2eFixture::new("leaks-orphans");
    let server = TestServer::start(fixture.backend.clone(), all_on_live());
    let fixture_bin = fixture.fixture_bin.clone();

    // Cancel via Ctrl-C.
    let heartbeat = fixture.root.join("heartbeat-cancel.txt");
    let tree = start_tree_session(&server, &fixture_bin, &heartbeat);
    let cancelled = server.call(
        json!(2),
        "write_stdin",
        json!({
            "session_id": tree.session_id,
            "chars": "\u{3}",
            "yield_time_ms": 5000,
        }),
    );
    let rpc = cancelled.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert!(
        rpc["result"]["structuredContent"]
            .get("session_id")
            .is_none(),
        "{rpc}"
    );
    assert_tree_dead(&tree);
    let job = wait_for_exec_job(
        &fixture.backend,
        "heartbeat-cancel.txt",
        JobState::Cancelled,
    );
    assert_eq!(job.outcome_code.as_deref(), Some("cancelled"));

    // Close via the manager.
    let heartbeat = fixture.root.join("heartbeat-close.txt");
    let tree = start_tree_session(&server, &fixture_bin, &heartbeat);
    fixture.exec.close(tree.session_id as u32).expect("close");
    assert_tree_dead(&tree);
    let job = wait_for_exec_job(&fixture.backend, "heartbeat-close.txt", JobState::Cancelled);
    assert_eq!(job.outcome_code.as_deref(), Some("cancelled"));

    // Shutdown via the manager.
    let heartbeat = fixture.root.join("heartbeat-shutdown.txt");
    let tree = start_tree_session(&server, &fixture_bin, &heartbeat);
    fixture.exec.shutdown();
    assert_tree_dead(&tree);
    let job = wait_for_exec_job(
        &fixture.backend,
        "heartbeat-shutdown.txt",
        JobState::Cancelled,
    );
    assert_eq!(job.outcome_code.as_deref(), Some("cancelled"));

    drop(server);
    fixture.runtime.shutdown();
}

struct FloodResult {
    structured: serde_json::Value,
    total_original_tokens: u64,
    single_response: bool,
}

fn run_flood(
    server: &TestServer,
    fixture_bin: &Path,
    bytes: usize,
    max_output_tokens: Option<u64>,
    max_body: usize,
) -> FloodResult {
    let mut arguments = json!({
        "cmd": command(fixture_bin, &format!("flood {bytes}")),
        "workdir": "/project",
        "yield_time_ms": 30000,
    });
    if let Some(tokens) = max_output_tokens {
        arguments["max_output_tokens"] = json!(tokens);
    }
    let call = server.call(json!(1), "exec_command", arguments);
    assert_eq!(call.status, 200);
    assert!(
        call.body.len() <= max_body,
        "response body {} bytes",
        call.body.len()
    );
    let rpc = call.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let structured = rpc["result"]["structuredContent"].clone();
    let mut total = structured["original_token_count"].as_u64().unwrap_or(0);
    let Some(session_id) = structured
        .get("session_id")
        .and_then(serde_json::Value::as_u64)
    else {
        return FloodResult {
            structured,
            total_original_tokens: total,
            single_response: true,
        };
    };
    // The process outlived the maximum yield; poll until it exits.
    let session_id = session_id as i64;
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let poll = server.call(
            json!(0),
            "write_stdin",
            json!({ "session_id": session_id, "yield_time_ms": 30000 }),
        );
        assert!(
            poll.body.len() <= max_body,
            "poll body {} bytes",
            poll.body.len()
        );
        let rpc = poll.sse_json();
        assert!(rpc["result"].get("isError").is_none(), "{rpc}");
        let next = rpc["result"]["structuredContent"].clone();
        total += next["original_token_count"].as_u64().unwrap_or(0);
        if next.get("session_id").is_none() {
            return FloodResult {
                structured: next,
                total_original_tokens: total,
                single_response: false,
            };
        }
        assert!(Instant::now() < deadline, "flood session did not exit");
    }
}

#[test]
fn large_output_is_bounded_by_the_ring_and_token_truncation() {
    let fixture = E2eFixture::new("leaks-output");
    let server = TestServer::start(fixture.backend.clone(), all_on_live());
    let fixture_bin = fixture.fixture_bin.clone();

    // Default token budget: the 3 MiB flood is cut to roughly 10k tokens.
    let result = run_flood(&server, &fixture_bin, 3_145_728, None, 256 * 1024);
    let structured = &result.structured;
    assert_eq!(structured["exit_code"], 0);
    let output = structured["output"].as_str().expect("output");
    assert!(output.len() <= 48 * 1024, "output {} bytes", output.len());
    if result.single_response {
        assert!(output.len() >= 32 * 1024, "output {} bytes", output.len());
    }
    assert!(
        output.starts_with("Warning: truncated output (original token count:"),
        "{}",
        &output[..output.len().min(120)]
    );
    assert!(output.contains("tokens truncated"), "missing token marker");
    assert!(output.contains("bytes omitted"), "missing omission marker");
    assert!(
        (500_000..=1_200_000).contains(&result.total_original_tokens),
        "original tokens {}",
        result.total_original_tokens
    );
    let job = wait_for_exec_job(&fixture.backend, "flood 3145728", JobState::Succeeded);
    let detail = job.outcome_detail.as_deref().expect("detail");
    assert!(detail.len() <= 4096, "job detail {} bytes", detail.len());
    assert!(detail.contains("exit code: 0"), "{detail}");
    assert!(detail.contains("bytes omitted"), "{detail}");

    // Ceiling token budget: the 1 MiB ring bounds the retained output.
    let result = run_flood(
        &server,
        &fixture_bin,
        3_145_729,
        Some(262_144),
        2 * 1024 * 1024 + 256 * 1024,
    );
    let structured = &result.structured;
    assert_eq!(structured["exit_code"], 0);
    let output = structured["output"].as_str().expect("output");
    assert!(
        output.len() <= 1024 * 1024 + 4096,
        "output {} bytes",
        output.len()
    );
    if result.single_response {
        assert!(output.len() >= 60 * 1024, "output {} bytes", output.len());
    }
    assert!(output.contains("bytes omitted"), "missing omission marker");
    assert!(
        (500_000..=1_200_000).contains(&result.total_original_tokens),
        "original tokens {}",
        result.total_original_tokens
    );

    drop(server);
    fixture.shutdown();
}

#[test]
fn session_table_is_bounded_by_max_sessions() {
    let scratch = Scratch::new("leaks-sessions");
    let root = scratch.dir("project");
    let profile = TempProfile::new("leaks-sessions");
    let roots = Arc::new(ApprovedRoots::new());
    roots.add_root("project", &root).unwrap();
    let stack = build_stack(
        Arc::clone(&roots),
        &profile.0,
        ExecConfig {
            max_sessions: 2,
            ..ExecConfig::default()
        },
    );
    let server = TestServer::start(stack.backend.clone(), all_on_live());
    let fixture_bin = fixture_in(&root);
    for index in 0..3 {
        let call = server.call(
            json!(index + 1),
            "exec_command",
            json!({
                "cmd": command(&fixture_bin, &format!("args session-{index}")),
                "workdir": "/project",
            }),
        );
        let rpc = call.sse_json();
        assert!(rpc["result"].get("isError").is_none(), "{rpc}");
        assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 0);
    }
    // The oldest exited session was evicted to keep the table bounded.
    assert_eq!(stack.exec.status(1000), ExecStatus::Unknown);
    assert!(matches!(
        stack.exec.status(1001),
        ExecStatus::Exited(Some(0))
    ));
    assert!(matches!(
        stack.exec.status(1002),
        ExecStatus::Exited(Some(0))
    ));

    drop(server);
    stack.exec.shutdown();
    stack.runtime.shutdown();
}

fn activity_handler(profile: &Path) -> impl FnMut(Request) -> (Reply, bool) + '_ {
    move |request| match request.method {
        Method::Status => (Reply::Status(StatusReply::LeaseHeldStorageNotOpened), false),
        Method::Shutdown => (Reply::Status(StatusReply::LeaseHeldStorageNotOpened), true),
        _ => (comgu_activity::handle(profile, &request), false),
    }
}

#[test]
fn no_temp_files_leak_after_tools_jobs_and_activity() {
    let scratch = Scratch::new("leaks-temp");
    let root = scratch.dir("project");
    scratch.dir("project/sub");
    scratch.file("project/a.txt", b"alpha\nbeta\ngamma\n");
    scratch.file("project/sub/b.txt", b"nested\n");
    scratch.file("project/pic.png", &tiny_png());
    let outside = scratch.dir("outside");
    let profile = scratch.private_dir("profile");
    let roots = Arc::new(ApprovedRoots::new());
    roots.add_root("project", &root).unwrap();
    let stack = build_stack(Arc::clone(&roots), &profile, ExecConfig::default());
    let server = TestServer::start(stack.backend.clone(), all_on_live());
    let fixture_bin = fixture_in(&root);

    // Real file tools.
    let read = server.call(json!(1), "read", json!({ "paths": ["/project/a.txt"] }));
    assert!(read.sse_json()["result"].get("isError").is_none());
    let find = server.call(
        json!(2),
        "find",
        json!({ "query": "beta", "mode": "content" }),
    );
    assert!(find.sse_json()["result"].get("isError").is_none());
    let image = server.call(
        json!(3),
        "view_image",
        json!({ "path": "/project/pic.png" }),
    );
    assert!(image.sse_json()["result"].get("isError").is_none());
    let patch = server.call(
        json!(4),
        "apply_patch",
        json!({
            "patch": "*** Begin Patch\n*** Add File: /project/patched.txt\n+patched\n*** End Patch"
        }),
    );
    assert!(patch.sse_json()["result"].get("isError").is_none());

    // Real processes: one writes a file inside the approved root, one fails.
    let write = server.call(
        json!(5),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "write exec-created.txt hello"),
            "workdir": "/project",
        }),
    );
    let rpc = write.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 0);
    assert_eq!(
        fs::read_to_string(root.join("exec-created.txt")).unwrap(),
        "hello"
    );
    let failed = server.call(
        json!(6),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "exit 3"),
            "workdir": "/project",
        }),
    );
    assert_eq!(
        failed.sse_json()["result"]["structuredContent"]["exit_code"],
        3
    );
    wait_for_exec_job(
        &stack.backend,
        "write exec-created.txt",
        JobState::Succeeded,
    );
    wait_for_exec_job(&stack.backend, "exit 3", JobState::Failed);

    // Activity over the authenticated local control channel.
    let challenge = Challenge::from_verified_profile(FIXED_TOKEN).unwrap();
    #[cfg(unix)]
    let server_thread = {
        let listener = transport::unix::bind_private(&profile).expect("bind private socket");
        let server_profile = profile.clone();
        thread::spawn(move || {
            transport::unix::serve_requests(
                &listener,
                &challenge,
                activity_handler(&server_profile),
            )
        })
    };
    #[cfg(windows)]
    let server_thread = {
        let server_profile = profile.clone();
        thread::spawn(move || {
            transport::windows::serve_requests(
                &server_profile,
                &challenge,
                activity_handler(&server_profile),
            )
        })
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let list = loop {
        match transport::request_activity_list(&profile, FIXED_TOKEN) {
            Err(ActivityClientError::Connect) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            other => break other.expect("activity list"),
        }
    };
    assert_eq!(list.history.len(), 2, "{list:?}");
    let detail = transport::request_activity_detail(&profile, FIXED_TOKEN, &list.history[0].id)
        .expect("activity detail");
    assert!(detail.output.len() <= 4096);
    assert_eq!(
        transport::request(&profile, FIXED_TOKEN, Method::Shutdown),
        Ok(StatusReply::LeaseHeldStorageNotOpened)
    );
    #[cfg(unix)]
    {
        assert!(server_thread.join().unwrap());
        transport::unix::remove_own(&profile).unwrap();
    }
    #[cfg(windows)]
    {
        assert_eq!(server_thread.join().unwrap(), Ok(()));
    }

    drop(server);
    stack.exec.shutdown();
    stack.runtime.shutdown();
    fs::remove_file(&fixture_bin).unwrap();

    // No leaked temp files: the profile holds only the job database, the
    // approved root holds only the expected files, nothing appeared outside.
    assert_eq!(list_tree(&profile), ["v5-jobs.sqlite3"]);
    assert_eq!(
        list_tree(&root),
        [
            "a.txt",
            "exec-created.txt",
            "patched.txt",
            "pic.png",
            "sub",
            "sub/b.txt"
        ]
    );
    assert!(list_tree(&outside).is_empty());
    assert_eq!(
        list_tree(&scratch.path),
        [
            "outside",
            "profile",
            "profile/v5-jobs.sqlite3",
            "project",
            "project/a.txt",
            "project/exec-created.txt",
            "project/patched.txt",
            "project/pic.png",
            "project/sub",
            "project/sub/b.txt"
        ]
    );
    assert_no_job_sidecars(&profile);

    // Dropping the harness removes its temporary directories.
    let scratch_path = scratch.path.clone();
    let profile_path = profile.clone();
    drop(stack);
    drop(scratch);
    assert!(
        !scratch_path.exists(),
        "scratch dir leaked: {}",
        scratch_path.display()
    );
    assert!(
        !profile_path.exists(),
        "profile dir leaked: {}",
        profile_path.display()
    );
}
