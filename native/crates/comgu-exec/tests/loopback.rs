#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_core_backend::NativeCoreBackend;
use comgu_exec::{ExecConfig, ExecJobRecorder, ExecManager, ExecStatus};
use comgu_files::ApprovedRoots;
use comgu_jobs::{HandlerRegistry, JobRecord, JobRuntime, JobState, Mode, RuntimeConfig};
use comgu_mcp_server::{EffectiveCapabilities, LiveContext};
use comgu_terminal::CancelOutcome;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use support::*;

struct Fixture {
    scratch: Scratch,
    root: PathBuf,
    fixture_bin: PathBuf,
    roots: Arc<ApprovedRoots>,
    exec: Arc<ExecManager>,
    backend: NativeCoreBackend,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let scratch = Scratch::new(label);
        let root = scratch.dir("project");
        scratch.dir("project/sub");
        let roots = Arc::new(ApprovedRoots::new());
        roots.add_root("project", &root).unwrap();
        let fixture_bin = fixture_in(&root);
        let exec = Arc::new(
            ExecManager::from_owner_proof(
                Arc::clone(&roots),
                FixtureLease::new().proof(),
                ExecConfig::default(),
            )
            .expect("exec manager"),
        );
        let backend = NativeCoreBackend::new(Arc::clone(&roots)).with_exec(Arc::clone(&exec));
        Self {
            scratch,
            root,
            fixture_bin,
            roots,
            exec,
            backend,
        }
    }
}

fn line(text: &str) -> String {
    if cfg!(windows) {
        format!("{text}\r")
    } else {
        format!("{text}\n")
    }
}

fn command(program: &Path, args: &str) -> String {
    let quoted = format!("\"{}\"", program.display());
    let invocation = if cfg!(windows) {
        format!("& {quoted}")
    } else {
        quoted
    };
    if args.is_empty() {
        invocation
    } else {
        format!("{invocation} {args}")
    }
}

fn exit_with(program: &Path, code: u8) -> String {
    let base = command(program, &format!("exit {code}"));
    if cfg!(windows) {
        format!("{base}; exit $LASTEXITCODE")
    } else {
        base
    }
}

fn result_text(rpc: &Value) -> &str {
    rpc["result"]["content"][0]["text"]
        .as_str()
        .expect("text content")
}

fn wait_for_job(backend: &NativeCoreBackend, predicate: impl Fn(&JobRecord) -> bool) -> JobRecord {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(jobs) = backend.list_jobs(50)
            && let Some(job) = jobs.into_iter().find(|job| predicate(job))
        {
            return job;
        }
        assert!(
            Instant::now() < deadline,
            "job did not reach the expected state"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn initialize_list_and_exec_command_echo_returns_output_and_exit_code() {
    let fixture = Fixture::new("echo");
    let server = TestServer::start(fixture.backend.clone(), all_on_live());
    let init = server.initialize();
    assert_eq!(init.status, 200);
    assert_eq!(init.media(), Some("text/event-stream"));
    let rpc = init.sse_json();
    assert_eq!(rpc["result"]["serverInfo"]["name"], "chat-on-steroids-core");
    assert_eq!(rpc["result"]["serverInfo"]["version"], SERVER_VERSION);

    let list = server.list(false);
    let names = tool_names(&list);
    assert!(names.contains(&"exec_command".to_owned()), "{names:?}");
    assert!(names.contains(&"write_stdin".to_owned()), "{names:?}");

    let fixture_bin = fixture.fixture_bin.clone();
    let call = server.call(
        json!(1),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "args hello world"),
            "workdir": "/project",
        }),
    );
    assert_eq!(call.status, 200);
    assert_eq!(call.media(), Some("text/event-stream"));
    let rpc = call.sse_json();
    assert_eq!(rpc["id"], 1);
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = result_text(&rpc);
    assert!(text.contains("Process exited with code 0"), "{text}");
    assert!(text.contains("Output:"), "{text}");
    assert!(text.contains("ARGS:hello|world"), "{text}");
    assert!(!text.contains("Process running"), "{text}");
    assert!(!text.contains("Status handle"), "{text}");
    let structured = &rpc["result"]["structuredContent"];
    assert_eq!(structured["exit_code"], 0);
    assert!(structured.get("session_id").is_none());
    assert!(structured.get("status_handle").is_none());
    assert!(structured["wall_time_seconds"].is_number());
    assert!(
        structured["output"]
            .as_str()
            .unwrap()
            .contains("ARGS:hello|world"),
        "{structured}"
    );

    // Quoted arguments are grouped without shell expansion.
    let quoted = server.call(
        json!(2),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "args \"hello world\" plain"),
            "workdir": "/project",
        }),
    );
    let rpc = quoted.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert!(
        rpc["result"]["structuredContent"]["output"]
            .as_str()
            .unwrap()
            .contains("ARGS:hello world|plain"),
        "{rpc}"
    );

    // Nonzero exits are reported as the exit code, not as a tool error.
    let failed = server.call(
        json!(3),
        "exec_command",
        json!({
            "cmd": exit_with(&fixture_bin, 7),
            "workdir": "/project",
        }),
    );
    let rpc = failed.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 7);
    let text = result_text(&rpc);
    assert!(text.contains("Process exited with code 7"), "{text}");
    assert!(text.contains("FIXTURE-EXIT 7"), "{text}");

    // A virtual subdirectory resolves to the physical directory inside the root.
    let cwd = server.call(
        json!(4),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "cwd"),
            "workdir": "/project/sub",
        }),
    );
    let rpc = cwd.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let output = rpc["result"]["structuredContent"]["output"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(output.contains("CWD:"), "{output}");
    assert!(output.to_lowercase().contains("sub"), "{output}");

    // The modern envelope returns the same structured result.
    let modern = server.modern_call(
        json!("m1"),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "args modern"),
            "workdir": "/project",
        }),
    );
    assert_eq!(modern.status, 200);
    assert_eq!(modern.media(), Some("application/json"));
    let rpc = modern.json();
    assert_eq!(rpc["result"]["resultType"], "complete");
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 0);
    assert!(
        rpc["result"]["structuredContent"]["output"]
            .as_str()
            .unwrap()
            .contains("ARGS:modern")
    );
}

fn poll_output(server: &TestServer, session_id: i64, initial: &str, needle: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut collected = initial.to_owned();
    while !collected.contains(needle) {
        let poll = server.call(json!(0), "write_stdin", json!({ "session_id": session_id }));
        let rpc = poll.sse_json();
        assert!(rpc["result"].get("isError").is_none(), "{rpc}");
        collected.push_str(
            rpc["result"]["structuredContent"]["output"]
                .as_str()
                .unwrap_or(""),
        );
        assert!(
            Instant::now() < deadline,
            "missing {needle:?} in output: {collected:?}"
        );
    }
    collected
}

fn wait_for_exit(server: &TestServer, session_id: i64) -> Value {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let poll = server.call(json!(0), "write_stdin", json!({ "session_id": session_id }));
        let rpc = poll.sse_json();
        assert!(rpc["result"].get("isError").is_none(), "{rpc}");
        if rpc["result"]["structuredContent"]
            .get("exit_code")
            .and_then(Value::as_i64)
            .is_some()
        {
            return rpc;
        }
        assert!(Instant::now() < deadline, "session did not exit: {rpc}");
    }
}

#[test]
fn long_running_session_write_stdin_round_trip_and_status() {
    let fixture = Fixture::new("session");
    let server = TestServer::start(fixture.backend.clone(), all_on_live());
    let fixture_bin = fixture.fixture_bin.clone();
    let started = server.call(
        json!(1),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "echo"),
            "workdir": "/project",
            "yield_time_ms": 250,
        }),
    );
    let rpc = started.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let structured = &rpc["result"]["structuredContent"];
    let session_id = structured["session_id"].as_u64().expect("session id") as i64;
    assert!(session_id >= 1000, "{session_id}");
    let status_handle = structured["status_handle"]
        .as_str()
        .expect("status handle")
        .to_owned();
    let terminal_handle = structured["terminal_handle"]
        .as_str()
        .expect("terminal handle")
        .to_owned();
    assert!(structured.get("exit_code").is_none(), "{structured}");
    let text = result_text(&rpc);
    assert!(
        text.contains(&format!("Process running with session ID {session_id}")),
        "{text}"
    );
    assert!(
        text.contains(&format!("Status handle: {status_handle}")),
        "{text}"
    );

    // The long-running process prints READY once it is up. Empty polls return on
    // first output and tolerate a slow machine; the short initial yield does not
    // assume the process has already started.
    let initial = structured["output"].as_str().unwrap_or("").to_owned();
    let ready = poll_output(&server, session_id, &initial, "READY");
    assert!(ready.contains("READY"), "{ready:?}");

    let status = server.call(
        json!(2),
        "write_stdin",
        json!({
            "session_id": session_id,
            "mode": "status",
            "status_handle": status_handle,
        }),
    );
    let rpc = status.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(
        rpc["result"]["structuredContent"]["command_status"],
        "running"
    );
    assert_eq!(result_text(&rpc), "Command status: running");

    let wrote = server.call(
        json!(3),
        "write_stdin",
        json!({
            "session_id": session_id,
            "chars": line("hello"),
            "yield_time_ms": 500,
            "terminal_handle": terminal_handle,
        }),
    );
    let rpc = wrote.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let structured = &rpc["result"]["structuredContent"];
    assert_eq!(structured["session_id"], session_id);
    let initial = structured["output"].as_str().unwrap_or("");
    let echoed = poll_output(&server, session_id, initial, "GOT:hello");
    assert!(echoed.contains("GOT:hello"), "{echoed:?}");

    let quit = server.call(
        json!(4),
        "write_stdin",
        json!({
            "session_id": session_id,
            "chars": line("quit"),
            "yield_time_ms": 5000,
        }),
    );
    let rpc = quit.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let exited = if rpc["result"]["structuredContent"]
        .get("exit_code")
        .and_then(Value::as_i64)
        .is_some()
    {
        rpc
    } else {
        wait_for_exit(&server, session_id)
    };
    let structured = &exited["result"]["structuredContent"];
    assert_eq!(structured["exit_code"], 0);
    assert!(structured.get("session_id").is_none(), "{structured}");
    assert!(
        result_text(&exited).contains("Process exited with code 0"),
        "{exited}"
    );

    let status = server.call(
        json!(5),
        "write_stdin",
        json!({
            "session_id": session_id,
            "mode": "status",
            "status_handle": status_handle,
        }),
    );
    let rpc = status.sse_json();
    assert_eq!(
        rpc["result"]["structuredContent"]["command_status"],
        "exited"
    );
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 0);
    assert_eq!(result_text(&rpc), "Command status: exited (exit code 0)");

    let poll = server.call(json!(6), "write_stdin", json!({ "session_id": session_id }));
    let rpc = poll.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 0);
    assert!(
        rpc["result"]["structuredContent"]
            .get("session_id")
            .is_none()
    );
}

#[test]
fn mode_status_reports_running_exited_and_unknown() {
    let fixture = Fixture::new("status");
    let server = TestServer::start(fixture.backend.clone(), all_on_live());
    let fixture_bin = fixture.fixture_bin.clone();
    let started = server.call(
        json!(1),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "echo"),
            "workdir": "/project",
            "yield_time_ms": 250,
        }),
    );
    let rpc = started.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let structured = &rpc["result"]["structuredContent"];
    let session_id = structured["session_id"].as_u64().expect("session id") as i64;
    let status_handle = structured["status_handle"].as_str().unwrap().to_owned();
    let initial = structured["output"].as_str().unwrap_or("").to_owned();

    // A wrong handle is unknown, never exited.
    let wrong = server.call(
        json!(2),
        "write_stdin",
        json!({
            "session_id": session_id,
            "mode": "status",
            "status_handle": "123e4567-e89b-12d3-a456-426614174000",
        }),
    );
    let rpc = wrong.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(
        rpc["result"]["structuredContent"]["command_status"],
        "unknown"
    );
    assert!(
        rpc["result"]["structuredContent"]
            .get("exit_code")
            .is_none()
    );
    assert_eq!(result_text(&rpc), "Command status: unknown");

    // An unknown session id is unknown, not exited.
    let missing = server.call(
        json!(3),
        "write_stdin",
        json!({
            "session_id": 999_999,
            "mode": "status",
            "status_handle": status_handle,
        }),
    );
    let rpc = missing.sse_json();
    assert_eq!(
        rpc["result"]["structuredContent"]["command_status"],
        "unknown"
    );
    assert!(
        rpc["result"]["structuredContent"]
            .get("exit_code")
            .is_none()
    );

    // Status does not drain output: the polls still receive the startup output.
    let collected = poll_output(&server, session_id, &initial, "READY");
    assert!(collected.contains("READY"), "{collected:?}");

    let quit = server.call(
        json!(4),
        "write_stdin",
        json!({
            "session_id": session_id,
            "chars": line("quit"),
            "yield_time_ms": 5000,
        }),
    );
    let rpc = quit.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let exited = if rpc["result"]["structuredContent"]
        .get("exit_code")
        .and_then(Value::as_i64)
        .is_some()
    {
        rpc
    } else {
        wait_for_exit(&server, session_id)
    };
    assert_eq!(exited["result"]["structuredContent"]["exit_code"], 0);

    let exited = server.call(
        json!(6),
        "write_stdin",
        json!({
            "session_id": session_id,
            "mode": "status",
            "status_handle": status_handle,
        }),
    );
    let rpc = exited.sse_json();
    assert_eq!(
        rpc["result"]["structuredContent"]["command_status"],
        "exited"
    );
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 0);
    assert_eq!(result_text(&rpc), "Command status: exited (exit code 0)");

    let poll = server.call(json!(7), "write_stdin", json!({ "session_id": session_id }));
    let rpc = poll.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 0);
    assert!(
        rpc["result"]["structuredContent"]
            .get("session_id")
            .is_none()
    );
}

#[test]
fn cancel_terminates_running_session() {
    let fixture = Fixture::new("cancel");
    let server = TestServer::start(fixture.backend.clone(), all_on_live());
    let fixture_bin = fixture.fixture_bin.clone();
    let started = server.call(
        json!(1),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "sleep 30000"),
            "workdir": "/project",
            "yield_time_ms": 250,
        }),
    );
    let rpc = started.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let structured = &rpc["result"]["structuredContent"];
    let session_id = structured["session_id"].as_u64().expect("running session") as i64;
    let status_handle = structured["status_handle"].as_str().unwrap().to_owned();

    // Ctrl-C (U+0003) cancels the session's process tree.
    let cancelled = server.call(
        json!(2),
        "write_stdin",
        json!({
            "session_id": session_id,
            "chars": "\u{3}",
            "yield_time_ms": 5000,
        }),
    );
    let rpc = cancelled.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let structured = &rpc["result"]["structuredContent"];
    assert!(structured.get("session_id").is_none(), "{rpc}");
    if cfg!(windows) {
        assert_eq!(structured["exit_code"], 1);
    } else {
        assert!(structured.get("exit_code").is_none(), "{rpc}");
    }

    let status = server.call(
        json!(3),
        "write_stdin",
        json!({
            "session_id": session_id,
            "mode": "status",
            "status_handle": status_handle,
        }),
    );
    let rpc = status.sse_json();
    assert_eq!(
        rpc["result"]["structuredContent"]["command_status"],
        "exited"
    );
    if cfg!(windows) {
        assert_eq!(result_text(&rpc), "Command status: exited (exit code 1)");
    } else {
        assert_eq!(result_text(&rpc), "Command status: exited");
    }

    let outcome = fixture.exec.cancel(session_id as u32).expect("cancel");
    assert!(
        matches!(outcome, CancelOutcome::AlreadyExited(_)),
        "{outcome:?}"
    );
}

#[test]
fn cmds_run_sequentially_with_labels_and_first_nonzero_exit() {
    let fixture = Fixture::new("cmds");
    let server = TestServer::start(fixture.backend.clone(), all_on_live());
    let fixture_bin = fixture.fixture_bin.clone();
    let call = server.call(
        json!(1),
        "exec_command",
        json!({
            "cmds": [
                command(&fixture_bin, "args one"),
                command(&fixture_bin, "exit 3"),
                command(&fixture_bin, "args two"),
            ],
            "workdir": "/project",
            "yield_time_ms": 10000,
        }),
    );
    let rpc = call.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let structured = &rpc["result"]["structuredContent"];
    assert_eq!(structured["exit_code"], 3, "{rpc}");
    assert!(structured.get("session_id").is_none(), "{structured}");
    let output = structured["output"].as_str().unwrap().to_owned();
    let needles = [
        "--- command 1/3 ---",
        "ARGS:one",
        "--- exit code 0 ---",
        "--- command 2/3 ---",
        "FIXTURE-EXIT 3",
        "--- exit code 3 ---",
        "--- command 3/3 ---",
        "ARGS:two",
        "--- exit code 0 ---",
    ];
    let mut cursor = 0usize;
    for needle in needles {
        let found = output[cursor..]
            .find(needle)
            .unwrap_or_else(|| panic!("missing {needle:?} after offset {cursor} in {output:?}"));
        cursor += found + needle.len();
    }

    // A batch that yields keeps running in the background and runs the next command.
    let long = server.call(
        json!(2),
        "exec_command",
        json!({
            "cmds": [
                command(&fixture_bin, "sleep 1500"),
                command(&fixture_bin, "args after"),
            ],
            "workdir": "/project",
            "yield_time_ms": 250,
        }),
    );
    let rpc = long.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let structured = &rpc["result"]["structuredContent"];
    let session_id = structured["session_id"].as_u64().expect("yielded batch") as i64;
    let mut collected = structured["output"].as_str().unwrap().to_owned();
    let deadline = Instant::now() + Duration::from_secs(15);
    let final_code = loop {
        let poll = server.call(
            json!(3),
            "write_stdin",
            json!({ "session_id": session_id, "yield_time_ms": 5000 }),
        );
        let rpc = poll.sse_json();
        assert!(rpc["result"].get("isError").is_none(), "{rpc}");
        let structured = &rpc["result"]["structuredContent"];
        collected.push_str(structured["output"].as_str().unwrap());
        if let Some(code) = structured.get("exit_code").and_then(Value::as_i64) {
            break code;
        }
        assert!(
            Instant::now() < deadline,
            "batch did not finish: {collected:?}"
        );
    };
    assert_eq!(final_code, 0);
    assert!(collected.contains("--- command 1/2 ---"), "{collected}");
    assert!(collected.contains("--- command 2/2 ---"), "{collected}");
    assert!(collected.contains("ARGS:after"), "{collected}");
}

#[test]
fn cwd_outside_root_and_non_absolute_program_are_refused() {
    let fixture = Fixture::new("refuse");
    let server = TestServer::start(fixture.backend.clone(), all_on_live());
    let fixture_bin = fixture.fixture_bin.clone();
    let outside = fixture.scratch.dir("outside");

    // On Windows every `/...` path is virtual, so an unknown alias is outside
    // the approved folders. On Unix `/...` is a native path unless its first
    // segment names an alias, so a missing path is unavailable instead.
    let missing_virtual = if cfg!(windows) {
        "workdir is outside the approved folders"
    } else {
        "workdir is not available"
    };
    let cases = [
        (
            json!({ "cmd": command(&fixture_bin, "args x"), "workdir": "/comgu-exec-no-such-folder" }),
            missing_virtual,
        ),
        (
            json!({ "cmd": command(&fixture_bin, "args x"), "workdir": "/project/../project" }),
            "workdir must not contain `.` or `..` components",
        ),
        (
            json!({ "cmd": command(&fixture_bin, "args x"), "workdir": "/project/missing" }),
            "workdir is not available",
        ),
        (
            json!({
                "cmd": command(&fixture_bin, "args x"),
                "workdir": outside.to_string_lossy(),
            }),
            "workdir is outside the approved folders",
        ),
        (
            json!({ "cmd": command(&fixture_bin, "args x"), "cmds": [command(&fixture_bin, "args y")] }),
            "exactly one of cmd or cmds",
        ),
        (
            json!({ "cmd": "echo hi", "shell": "fish", "workdir": "/project" }),
            "SHELL_NOT_FOUND",
        ),
        (
            json!({ "cmd": command(&fixture_bin, "args x"), "extra": true }),
            "unexpected property extra",
        ),
    ];
    for (index, (arguments, expected)) in cases.iter().enumerate() {
        let response = server.call(json!(index + 1), "exec_command", arguments.clone());
        let rpc = response.sse_json();
        assert_eq!(rpc["result"]["isError"], true, "{arguments}: {rpc}");
        let text = result_text(&rpc);
        assert!(text.contains(expected), "{arguments}: {text}");
        assert_no_physical_leak(text, &fixture.root);
    }

    // write_stdin refusals.
    let unknown = server.call(json!(20), "write_stdin", json!({ "session_id": 999_999 }));
    let rpc = unknown.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        result_text(&rpc).contains("write_stdin failed: unknown session id 999999"),
        "{rpc}"
    );
    let bad_status = server.call(
        json!(21),
        "write_stdin",
        json!({ "session_id": 1000, "mode": "status" }),
    );
    let rpc = bad_status.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        result_text(&rpc).contains("status mode requires status_handle"),
        "{rpc}"
    );
    let bad_handle = server.call(
        json!(22),
        "write_stdin",
        json!({ "session_id": 1000, "status_handle": "123e4567-e89b-12d3-a456-426614174000" }),
    );
    let rpc = bad_handle.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        result_text(&rpc).contains("status_handle requires status mode"),
        "{rpc}"
    );
    let status_chars = server.call(
        json!(23),
        "write_stdin",
        json!({
            "session_id": 1000,
            "mode": "status",
            "status_handle": "123e4567-e89b-12d3-a456-426614174000",
            "chars": "x",
        }),
    );
    let rpc = status_chars.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        result_text(&rpc).contains("chars is not used in status mode"),
        "{rpc}"
    );

    // A mismatched terminal_handle is refused on a live session.
    let started = server.call(
        json!(24),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "sleep 30000"),
            "workdir": "/project",
            "yield_time_ms": 250,
        }),
    );
    let rpc = started.sse_json();
    let session_id = rpc["result"]["structuredContent"]["session_id"]
        .as_u64()
        .expect("running session") as i64;
    let wrong_handle = server.call(
        json!(25),
        "write_stdin",
        json!({
            "session_id": session_id,
            "chars": "x",
            "terminal_handle": "123e4567-e89b-12d3-a456-426614174000",
        }),
    );
    let rpc = wrong_handle.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        result_text(&rpc).contains("terminal_handle does not match"),
        "{rpc}"
    );
    fixture.exec.close(session_id as u32).expect("close");
}

#[test]
fn exec_command_sessions_are_recorded_as_jobs_when_runtime_is_wired() {
    let fixture = Fixture::new("jobs");
    let profile = TempProfile::new("jobs");
    let recorder = Arc::new(ExecJobRecorder::new());
    let mut handlers = HandlerRegistry::new();
    recorder.register(&mut handlers).unwrap();
    let (runtime, report) = JobRuntime::open(
        &profile.0,
        Mode::CreateNew,
        RuntimeConfig::new(2).with_poll_interval_ms(10),
        handlers,
    )
    .expect("job runtime opens");
    assert!(report.is_empty());
    let runtime = Arc::new(runtime);
    let exec = Arc::new(
        ExecManager::from_owner_proof(
            Arc::clone(&fixture.roots),
            FixtureLease::new().proof(),
            ExecConfig::default(),
        )
        .expect("exec manager")
        .with_jobs(Arc::clone(&runtime), Arc::clone(&recorder)),
    );
    let backend = NativeCoreBackend::new(Arc::clone(&fixture.roots))
        .with_jobs(Arc::clone(&runtime))
        .with_exec(Arc::clone(&exec));
    let server = TestServer::start(backend.clone(), all_on_live());
    let fixture_bin = fixture.fixture_bin.clone();

    let call = server.call(
        json!(1),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "args jobtest"),
            "workdir": "/project",
        }),
    );
    let rpc = call.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 0);
    let job = wait_for_job(&backend, |job| {
        job.kind == "exec_command" && job.state == JobState::Succeeded
    });
    let payload: Value = serde_json::from_slice(&job.payload).expect("payload json");
    assert!(
        payload["command"]
            .as_str()
            .unwrap()
            .contains("args jobtest"),
        "{payload}"
    );
    assert_eq!(payload["cwd"], "/project");
    assert_eq!(job.outcome_code.as_deref(), Some("succeeded"));
    let detail = job.outcome_detail.as_deref().unwrap();
    assert!(detail.contains("exit code: 0"), "{detail}");
    // Report only fixed control-class indicators from this synthetic fixture
    // on failure. Do not print the raw terminal stream (including title data).
    let direct = rpc["result"]["structuredContent"]["output"]
        .as_str()
        .unwrap_or_default();
    assert!(
        detail.contains("ARGS:jobtest"),
        "missing persisted fixture marker; direct_marker={} DA={} focus={} cursor_report={} w32im={} visibility={} title={} other_osc={} nul={}",
        direct.contains("ARGS:jobtest"),
        direct.contains("\x1b[c"),
        direct.contains("\x1b[?1004"),
        direct.contains("\x1b[6n"),
        direct.contains("\x1b[?9001"),
        direct.contains("\x1b[1t") || direct.contains("\x1b[2t"),
        direct.contains("\x1b]0;") || direct.contains("\x1b]2;"),
        direct
            .split("\x1b]")
            .skip(1)
            .any(|s| !s.starts_with("0;") && !s.starts_with("2;")),
        direct.contains('\0'),
    );

    let failed = server.call(
        json!(2),
        "exec_command",
        json!({
            "cmd": exit_with(&fixture_bin, 5),
            "workdir": "/project",
        }),
    );
    let rpc = failed.sse_json();
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 5);
    let job = wait_for_job(&backend, |job| {
        job.kind == "exec_command" && job.state == JobState::Failed
    });
    assert_eq!(job.outcome_code.as_deref(), Some("exit:5"));
    assert!(
        job.outcome_detail
            .as_deref()
            .unwrap()
            .contains("exit code: 5"),
        "{job:?}"
    );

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
    let running = wait_for_job(&backend, |job| {
        job.kind == "exec_command" && job.state == JobState::Running
    });
    assert!(running.finished_at.is_none());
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
    let job = wait_for_job(&backend, |job| {
        job.kind == "exec_command" && job.state == JobState::Cancelled
    });
    assert!(
        job.outcome_detail
            .as_deref()
            .unwrap()
            .contains("exit code:"),
        "{job:?}"
    );

    runtime.shutdown();
}

#[test]
fn live_guard_and_unavailable_without_exec() {
    let fixture = Fixture::new("guard");
    let server = TestServer::start(fixture.backend.clone(), all_on_live());
    let fixture_bin = fixture.fixture_bin.clone();
    let listed = server.list(false);
    assert!(tool_names(&listed).contains(&"exec_command".to_owned()));
    server.set_live(LiveContext {
        capabilities: EffectiveCapabilities {
            read: true,
            command: false,
            ..Default::default()
        },
    });
    let refused = server.call(
        json!(1),
        "exec_command",
        json!({ "cmd": command(&fixture_bin, "args x"), "workdir": "/project" }),
    );
    let rpc = refused.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        result_text(&rpc).starts_with("TOOL_DISABLED: exec_command is disabled"),
        "{rpc}"
    );

    let no_exec = NativeCoreBackend::new(Arc::clone(&fixture.roots));
    let server = TestServer::start(no_exec, all_on_live());
    let unavailable = server.call(
        json!(2),
        "exec_command",
        json!({ "cmd": command(&fixture_bin, "args x"), "workdir": "/project" }),
    );
    let rpc = unavailable.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        result_text(&rpc).starts_with(
            "TOOL_UNAVAILABLE: exec_command is not available in this native Core build"
        ),
        "{rpc}"
    );
    let unavailable = server.call(json!(3), "write_stdin", json!({ "session_id": 1000 }));
    let rpc = unavailable.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        result_text(&rpc).starts_with(
            "TOOL_UNAVAILABLE: write_stdin is not available in this native Core build"
        ),
        "{rpc}"
    );
}

#[test]
fn manager_status_cancel_close_and_echo_latency() {
    let fixture = Fixture::new("manager");
    let fixture_bin = fixture.fixture_bin.clone();
    let mut samples = Vec::new();
    for _ in 0..5 {
        let start = Instant::now();
        let response = fixture
            .exec
            .exec_command(&json!({
                "cmd": command(&fixture_bin, "args latency"),
                "workdir": "/project",
            }))
            .expect("exec_command");
        let elapsed = start.elapsed();
        assert_eq!(response.structured["exit_code"], 0);
        assert!(
            response.structured["output"]
                .as_str()
                .unwrap()
                .contains("ARGS:latency"),
            "{}",
            response.text
        );
        samples.push(elapsed.as_secs_f64() * 1000.0);
    }
    samples.sort_by(|left, right| left.partial_cmp(right).unwrap());
    println!(
        "exec_command echo latency ms: min={:.1} median={:.1} max={:.1}",
        samples[0],
        samples[samples.len() / 2],
        samples[samples.len() - 1]
    );
    assert!(
        samples[samples.len() / 2] < 5000.0,
        "echo latency too high: {samples:?}"
    );

    let started = fixture
        .exec
        .exec_command(&json!({
            "cmd": command(&fixture_bin, "sleep 30000"),
            "workdir": "/project",
            "yield_time_ms": 250,
        }))
        .expect("exec_command");
    let session_id = started.structured["session_id"].as_u64().unwrap() as u32;
    assert_eq!(fixture.exec.status(session_id), ExecStatus::Running);
    let outcome = fixture.exec.cancel(session_id).expect("cancel");
    assert!(
        matches!(
            outcome,
            CancelOutcome::Requested | CancelOutcome::Unconfirmed
        ),
        "{outcome:?}"
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let poll = fixture
            .exec
            .write_stdin(&json!({ "session_id": session_id, "yield_time_ms": 5000 }))
            .expect("poll");
        // A signalled exit on Unix has no exit code, so the absence of a
        // session id is the portable "no longer running" signal.
        if poll.structured.get("session_id").is_none() {
            break;
        }
        assert!(Instant::now() < deadline, "cancelled session did not exit");
    }
    assert!(matches!(
        fixture.exec.status(session_id),
        ExecStatus::Exited(_)
    ));
    fixture.exec.close(session_id).expect("close");
    assert_eq!(fixture.exec.status(session_id), ExecStatus::Unknown);
    fixture.exec.shutdown();
}

#[test]
fn shell_syntax_and_cmds_share_one_shell_session() {
    let fixture = Fixture::new("shell");
    let server = TestServer::start(fixture.backend.clone(), all_on_live());

    let chained = server.call(
        json!(1),
        "exec_command",
        json!({
            "cmd": "echo one; echo two",
            "workdir": "/project",
        }),
    );
    let rpc = chained.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 0);
    let output = rpc["result"]["structuredContent"]["output"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(output.contains("one"), "{output}");
    assert!(output.contains("two"), "{output}");

    let (set_var, read_var, print_cwd) = if cfg!(windows) {
        (
            "$x = 'carried'",
            "Write-Output $x",
            "Write-Output (Get-Location).Path",
        )
    } else {
        ("x=carried", "echo $x", "pwd")
    };
    let batch = server.call(
        json!(2),
        "exec_command",
        json!({
            "cmds": [set_var, read_var, "cd sub", print_cwd],
            "workdir": "/project",
        }),
    );
    let rpc = batch.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 0, "{rpc}");
    let output = rpc["result"]["structuredContent"]["output"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(output.contains("carried"), "{output}");
    assert!(output.contains("sub"), "{output}");
    assert!(output.contains("--- command 1/4 ---"), "{output}");
    assert!(output.contains("--- command 4/4 ---"), "{output}");

    let explicit_shell = if cfg!(windows) { "cmd" } else { "sh" };
    let explicit = server.call(
        json!(3),
        "exec_command",
        json!({
            "cmd": "echo explicit",
            "shell": explicit_shell,
            "login": false,
            "workdir": "/project",
        }),
    );
    let rpc = explicit.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 0);
    assert!(
        rpc["result"]["structuredContent"]["output"]
            .as_str()
            .unwrap()
            .contains("explicit"),
        "{rpc}"
    );
}

#[test]
fn apply_patch_shell_invocation_is_intercepted() {
    let fixture = Fixture::new("patch");
    let server = TestServer::start(fixture.backend.clone(), all_on_live());

    let patch = "*** Begin Patch\n*** Add File: hello.txt\n+hi\n*** End Patch";
    let call = server.call(
        json!(1),
        "exec_command",
        json!({
            "cmd": format!("apply_patch <<'EOF'\n{patch}\nEOF"),
            "workdir": "/project",
        }),
    );
    let rpc = call.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let structured = &rpc["result"]["structuredContent"];
    assert!(structured.get("exit_code").is_none(), "{structured}");
    assert!(structured.get("session_id").is_none(), "{structured}");
    assert_eq!(structured["wall_time_seconds"], 0.0);
    let output = structured["output"].as_str().unwrap();
    assert!(
        output.contains("Success. Updated the following files:"),
        "{output}"
    );
    assert!(output.contains("A /project/hello.txt"), "{output}");
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("hello.txt")).unwrap(),
        "hi\n"
    );

    let nested = "*** Begin Patch\n*** Add File: nested.txt\n+deep\n*** End Patch";
    let call = server.call(
        json!(2),
        "exec_command",
        json!({
            "cmd": format!("cd sub && apply_patch <<'EOF'\n{nested}\nEOF"),
            "workdir": "/project",
        }),
    );
    let rpc = call.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("sub").join("nested.txt")).unwrap(),
        "deep\n"
    );

    let implicit = server.call(
        json!(3),
        "exec_command",
        json!({
            "cmd": patch,
            "workdir": "/project",
        }),
    );
    let rpc = implicit.sse_json();
    assert_eq!(rpc["result"]["isError"], true, "{rpc}");
    assert!(
        result_text(&rpc).contains(
            "apply_patch verification failed: patch detected without explicit call to apply_patch"
        ),
        "{rpc}"
    );
}

#[test]
fn benign_search_exit_is_classified_and_explained() {
    let fixture = Fixture::new("benign");
    std::fs::write(fixture.root.join("data.txt"), "hello\n").unwrap();
    let server = TestServer::start(fixture.backend.clone(), all_on_live());
    let (search, program) = if cfg!(windows) {
        (
            r"C:\Windows\System32\findstr.exe zzz data.txt".to_owned(),
            "findstr",
        )
    } else {
        let grep = if Path::new("/bin/grep").exists() {
            "/bin/grep"
        } else {
            "/usr/bin/grep"
        };
        (format!("{grep} zzz data.txt"), "grep")
    };
    let call = server.call(
        json!(1),
        "exec_command",
        json!({
            "cmd": search,
            "workdir": "/project",
        }),
    );
    let rpc = call.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 1);
    let text = result_text(&rpc);
    assert!(
        text.contains(&format!(
            "Exit code 1 from `{program}` is a result, not a failure"
        )),
        "{text}"
    );
    assert!(text.contains("Note: "), "{text}");
}

#[test]
fn native_command_and_stdin_errors_withheld_after_mid_call_owner_loss() {
    exercise_native_command_and_stdin_withholding(false);
}

#[test]
fn native_command_and_stdin_success_withheld_after_mid_call_owner_loss() {
    exercise_native_command_and_stdin_withholding(true);
}

fn exercise_native_command_and_stdin_withholding(success: bool) {
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    };

    // The real native backend pauses at its post-execution guard, not in
    // place of the native handler. This tests success (an actual live
    // child or accepted terminal input) as well as native errors.
    for tool in ["exec_command", "write_stdin"] {
        let fixture = Fixture::new("owner-result");
        let mut stdin_session = None;
        let args = if tool == "exec_command" {
            json!({
                "cmd": command(&fixture.fixture_bin, "echo"),
                "workdir": if success { "/project" } else { "/not-approved" },
                "yield_time_ms": 250,
            })
        } else if success {
            let started = fixture
                .exec
                .exec_command(&json!({
                    "cmd": command(&fixture.fixture_bin, "echo"),
                    "workdir": "/project",
                    "yield_time_ms": 250,
                }))
                .unwrap();
            let id = started.structured["session_id"].as_u64().unwrap();
            stdin_session = Some(id as u32);
            let mut output = started.structured["output"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            let deadline = Instant::now() + Duration::from_secs(10);
            while !output.contains("READY") {
                assert!(Instant::now() < deadline, "fixture did not become ready");
                let result = fixture
                    .exec
                    .write_stdin(&json!({ "session_id": id, "yield_time_ms": 250 }))
                    .unwrap();
                output.push_str(result.structured["output"].as_str().unwrap_or(""));
            }
            json!({"session_id":id, "chars":line("quit"), "yield_time_ms":5000})
        } else {
            json!({"session_id":999999, "chars":line("ordinary"), "yield_time_ms":250})
        };

        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (resume_tx, resume_rx) = mpsc::sync_channel(1);
        let resume_rx = Mutex::new(resume_rx);
        let checks = AtomicUsize::new(0);
        let current = Arc::new(AtomicBool::new(true));
        let guard = Arc::clone(&current);
        let backend = fixture
            .backend
            .clone()
            .with_owner_authority(Arc::new(move || {
                if checks.fetch_add(1, Ordering::AcqRel) == 1 {
                    ready_tx.send(()).unwrap();
                    resume_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(10))
                        .unwrap();
                }
                guard.load(Ordering::Acquire)
            }));
        let server = TestServer::start(backend, all_on_live());
        let response = std::thread::scope(|scope| {
            let worker = scope.spawn(|| server.call(json!(47), tool, args));
            ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            current.store(false, Ordering::Release);
            resume_tx.send(()).unwrap();
            worker.join().unwrap().sse_json()
        });
        let result = &response["result"];
        assert_eq!(
            result["isError"].as_bool().unwrap_or(false),
            !success,
            "{response}"
        );
        assert!(result.get("structuredContent").is_none(), "{response}");
        assert!(!response.to_string().contains("READY"), "{response}");
        assert!(!response.to_string().contains("session ID"), "{response}");
        assert!(
            !response.to_string().contains("terminal_handle"),
            "{response}"
        );
        if success {
            assert!(result_text(&response).contains("do not replay automatically"));
            if tool == "exec_command" {
                assert_eq!(fixture.exec.status(1000), ExecStatus::Running);
            } else {
                // Already-admitted input really reached the ordinary
                // fixture; the local owner can still inspect its exit.
                let id = stdin_session.unwrap();
                let deadline = Instant::now() + Duration::from_secs(10);
                loop {
                    if fixture.exec.status(id) == ExecStatus::Exited(Some(0)) {
                        break;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "fixture did not exit after accepted input"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        } else {
            assert!(result_text(&response).contains("Effects may already have occurred"));
            assert_eq!(fixture.exec.status(1000), ExecStatus::Unknown);
        }
        fixture.exec.shutdown();
    }
}

#[test]
fn scoped_native_command_has_durable_receipt_and_isolated_owned_terminal() {
    use comgu_exec::{ScopedExecOwner, ScopedExecRecorder};
    use comgu_files::OwnerAuthority;
    let fixture = Fixture::new("scoped-native");
    let profile = TempProfile::new("scoped-native");
    let recorder = ScopedExecRecorder::default();
    let mut handlers = HandlerRegistry::new();
    recorder.register(&mut handlers).unwrap();
    let (runtime, _) = JobRuntime::open(
        &profile.0,
        Mode::CreateNew,
        RuntimeConfig::new(2).with_poll_interval_ms(10),
        handlers,
    )
    .unwrap();
    let jobs = Arc::new(runtime);
    let auth: OwnerAuthority = Arc::new(|| true);
    let make_owner = |scope| {
        ScopedExecOwner::from_owner_proof(
            [scope; 32],
            Arc::clone(&fixture.roots),
            FixtureLease::new().proof(),
            Arc::clone(&jobs),
            recorder.clone(),
            Arc::clone(&auth),
        )
        .unwrap()
    };
    let owner = make_owner(1);
    let other = make_owner(2);
    let args = json!({
        "cmd": command(&fixture.fixture_bin, "echo"),
        "workdir": "/project", "yield_time_ms":250, "tty":true
    });
    let first = owner
        .exec_command(&args, [3; 32], [4; 32], Arc::clone(&auth))
        .unwrap();
    assert!(!first.is_error, "{:?}", first.response);
    let job_id = first.response.structured["job_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let until = Instant::now() + Duration::from_secs(12);
    let session = loop {
        let receipt = owner.receipt(&job_id, Arc::clone(&auth)).unwrap();
        if let Some(id) = receipt.response.structured["session_id"].as_u64() {
            break id;
        }
        assert!(Instant::now() < until, "{:?}", receipt.response);
        assert_ne!(
            receipt.response.structured["job_state"], "failed",
            "{:?}",
            receipt.response
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(other.receipt(&job_id, Arc::clone(&auth)).is_err());
    assert!(
        other
            .write_stdin(
                Some(&job_id),
                &json!({"mode":"status"}),
                None,
                Arc::clone(&auth)
            )
            .is_err()
    );
    let duplicate = owner
        .exec_command(&args, [3; 32], [4; 32], Arc::clone(&auth))
        .unwrap();
    assert_eq!(duplicate.response.structured["job_id"], job_id);
    assert_eq!(jobs.list(20).unwrap().len(), 1);
    assert!(
        owner
            .exec_command(&args, [3; 32], [5; 32], Arc::clone(&auth))
            .is_err()
    );
    let message = json!({"session_id":session, "chars":line("scoped-message"),"yield_time_ms":250});
    let sent = owner
        .write_stdin(
            Some(&job_id),
            &message,
            Some(([6; 32], [7; 32])),
            Arc::clone(&auth),
        )
        .unwrap();
    assert!(!sent.is_error);
    let repeated = owner
        .write_stdin(
            Some(&job_id),
            &message,
            Some(([6; 32], [7; 32])),
            Arc::clone(&auth),
        )
        .unwrap();
    assert_eq!(repeated.response.structured["input_repeated"], true);
    assert!(
        owner
            .write_stdin(
                Some(&job_id),
                &message,
                Some(([6; 32], [8; 32])),
                Arc::clone(&auth)
            )
            .is_err()
    );
    let _ = owner
        .write_stdin(
            Some(&job_id),
            &json!({"chars":line("quit"),"yield_time_ms":250}),
            Some(([8; 32], [9; 32])),
            Arc::clone(&auth),
        )
        .unwrap();
    let until = Instant::now() + Duration::from_secs(12);
    loop {
        let receipt = owner
            .write_stdin(
                Some(&job_id),
                &json!({"mode":"status"}),
                None,
                Arc::clone(&auth),
            )
            .unwrap();
        if receipt.response.structured["job_state"] == "succeeded" {
            assert_eq!(receipt.response.structured["exit_code"], 0);
            assert!(
                receipt.response.structured["detail"]
                    .as_str()
                    .unwrap()
                    .contains("scoped-message")
            );
            break;
        }
        assert_ne!(
            receipt.response.structured["job_state"], "failed",
            "{:?}",
            receipt.response
        );
        assert!(Instant::now() < until, "{:?}", receipt.response);
        std::thread::sleep(Duration::from_millis(20));
    }
    // Echo may be polled by this exact live caller, but must not enter
    // durable Activity or be visible to another scope.
    let stored = jobs.get(&job_id).unwrap().unwrap();
    let stored_detail = stored.outcome_detail.as_deref().unwrap();
    assert!(stored_detail.contains("[redacted]"));
    assert!(!stored_detail.contains("scoped-message"));
    assert!(other.receipt(&job_id, Arc::clone(&auth)).is_err());
    let denied: OwnerAuthority = Arc::new(|| false);
    assert!(owner.receipt(&job_id, denied).is_err());
    owner.shutdown();
    // A replacement manager may recover the durable receipt for this scope,
    // but its empty session table cannot recover private echo from SQLite.
    let reopened = make_owner(1);
    let recovered = reopened.receipt(&job_id, Arc::clone(&auth)).unwrap();
    assert_eq!(recovered.response.structured["detail"], stored_detail);
    reopened.shutdown();
    other.shutdown();
    jobs.shutdown();
}
