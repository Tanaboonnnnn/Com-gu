#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_jobs::JobState;
use serde_json::{Value, json};
use support::*;

#[test]
fn all_six_core_tools_over_loopback_with_real_files_and_processes() {
    let fixture = E2eFixture::new("core-tools");
    let server = TestServer::start(fixture.backend.clone(), search_without_command_live());

    // initialize and the first list latch `find` while command is off.
    let init = server.initialize();
    assert_eq!(init.status, 200);
    assert_eq!(init.media(), Some("text/event-stream"));
    let rpc = init.sse_json();
    assert_eq!(rpc["result"]["serverInfo"]["name"], "chat-on-steroids-core");
    assert_eq!(rpc["result"]["serverInfo"]["version"], SERVER_VERSION);

    let first = server.list(false);
    assert_eq!(
        tool_names(&first),
        ["read", "view_image", "find", "apply_patch"]
    );

    // Turning command on widens exposure monotonically to all six Core tools.
    server.set_live(all_on_live());
    let listed = server.list(false);
    assert_eq!(
        tool_names(&listed),
        [
            "read",
            "view_image",
            "find",
            "apply_patch",
            "exec_command",
            "write_stdin"
        ]
    );

    // 1. read: real file, numbered lines, no physical root leak.
    let read = server.call(json!(1), "read", json!({ "paths": ["/project/a.txt"] }));
    assert_eq!(read.status, 200);
    assert_eq!(read.media(), Some("text/event-stream"));
    let rpc = read.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = result_text(&rpc);
    assert!(
        text.starts_with("--- /project/a.txt — lines 1-3 of 3, 17 B, modified "),
        "{text}"
    );
    assert!(text.contains("\n1\talpha\n2\tbeta\n3\tgamma"), "{text}");
    assert_no_physical_leak(text, &fixture.root);

    // 2. find: content search over the approved root.
    let find = server.call(
        json!(2),
        "find",
        json!({ "query": "beta", "mode": "content" }),
    );
    let rpc = find.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = result_text(&rpc);
    assert!(
        text.starts_with("1 matches\n/project/a.txt:2: beta\n\nfiles_scanned: "),
        "{text}"
    );
    assert_no_physical_leak(text, &fixture.root);

    // 3. view_image: real PNG returned as an image block.
    let image = server.call(
        json!(3),
        "view_image",
        json!({ "path": "/project/pic.png" }),
    );
    let rpc = image.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let content = rpc["result"]["content"].as_array().unwrap();
    assert_eq!(content.len(), 1);
    assert_eq!(content[0]["type"], "image");
    assert_eq!(content[0]["mimeType"], "image/png");
    assert_eq!(content[0]["data"], tiny_png_base64());
    assert_no_physical_leak(&image.text(), &fixture.root);

    // 4. apply_patch: V4A add, update, move and delete on real files.
    let add = server.call(
        json!(4),
        "apply_patch",
        json!({
            "patch": "*** Begin Patch\n*** Add File: /project/created.txt\n+hello\n+world\n*** End Patch"
        }),
    );
    let rpc = add.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert!(
        result_text(&rpc).contains("A /project/created.txt"),
        "{rpc}"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("created.txt")).unwrap(),
        "hello\nworld\n"
    );

    let update = server.call(
        json!(5),
        "apply_patch",
        json!({
            "patch": "*** Begin Patch\n*** Update File: /project/a.txt\n@@\n alpha\n-beta\n+BETA\n gamma\n*** End Patch"
        }),
    );
    let rpc = update.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert!(result_text(&rpc).contains("M /project/a.txt"), "{rpc}");
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("a.txt")).unwrap(),
        "alpha\nBETA\ngamma\n"
    );

    let rename = server.call(
        json!(6),
        "apply_patch",
        json!({
            "patch": "*** Begin Patch\n*** Update File: /project/old.txt\n*** Move to: /project/new.txt\n@@\n-old\n+new\n*** End Patch"
        }),
    );
    let rpc = rename.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert!(result_text(&rpc).contains("M /project/new.txt"), "{rpc}");
    assert!(!fixture.root.join("old.txt").exists());
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("new.txt")).unwrap(),
        "new\n"
    );

    let delete = server.call(
        json!(7),
        "apply_patch",
        json!({
            "patch": "*** Begin Patch\n*** Delete File: /project/created.txt\n*** End Patch"
        }),
    );
    let rpc = delete.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert!(
        result_text(&rpc).contains("D /project/created.txt"),
        "{rpc}"
    );
    assert!(!fixture.root.join("created.txt").exists());

    // read sees the patched file through the same engine.
    let reread = server.call(json!(8), "read", json!({ "paths": ["/project/a.txt"] }));
    let text = result_text(&reread.sse_json()).to_owned();
    assert!(text.contains("\n1\talpha\n2\tBETA\n3\tgamma"), "{text}");

    // 5. exec_command: real process, exit code, PTY session with stdin.
    let fixture_bin = fixture.fixture_bin.clone();
    let args_call = server.call(
        json!(9),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "args hello world"),
            "workdir": "/project",
        }),
    );
    let rpc = args_call.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 0);
    assert!(result_text(&rpc).contains("ARGS:hello|world"), "{rpc}");

    let failed = server.call(
        json!(10),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "exit 7"),
            "workdir": "/project",
        }),
    );
    let rpc = failed.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 7);
    assert!(result_text(&rpc).contains("FIXTURE-EXIT 7"), "{rpc}");

    // 6. write_stdin: interactive PTY session, stdin round trip, exit code, status.
    let started = server.call(
        json!(11),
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
    let status_handle = structured["status_handle"]
        .as_str()
        .expect("status handle")
        .to_owned();
    let terminal_handle = structured["terminal_handle"]
        .as_str()
        .expect("terminal handle")
        .to_owned();
    let initial = structured["output"].as_str().unwrap_or("").to_owned();
    let ready = poll_output(&server, session_id, &initial, "READY");
    assert!(ready.contains("READY"), "{ready:?}");

    let status = server.call(
        json!(12),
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
        "running"
    );
    assert_eq!(result_text(&rpc), "Command status: running");

    let wrote = server.call(
        json!(13),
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
    let initial = rpc["result"]["structuredContent"]["output"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let echoed = poll_output(&server, session_id, &initial, "GOT:hello");
    assert!(echoed.contains("GOT:hello"), "{echoed:?}");

    let quit = server.call(
        json!(14),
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
        .get("session_id")
        .is_none()
    {
        rpc
    } else {
        wait_for_session_exit(&server, session_id)
    };
    assert_eq!(exited["result"]["structuredContent"]["exit_code"], 0);
    assert!(
        result_text(&exited).contains("Process exited with code 0"),
        "{exited}"
    );

    let status = server.call(
        json!(15),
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

    // Cancel a running PTY session with Ctrl-C.
    let long = server.call(
        json!(16),
        "exec_command",
        json!({
            "cmd": command(&fixture_bin, "sleep 30000"),
            "workdir": "/project",
            "yield_time_ms": 250,
        }),
    );
    let rpc = long.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let structured = &rpc["result"]["structuredContent"];
    let cancel_id = structured["session_id"].as_u64().expect("running session") as i64;
    let cancel_handle = structured["status_handle"].as_str().unwrap().to_owned();
    let cancelled = server.call(
        json!(17),
        "write_stdin",
        json!({
            "session_id": cancel_id,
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
        json!(18),
        "write_stdin",
        json!({
            "session_id": cancel_id,
            "mode": "status",
            "status_handle": cancel_handle,
        }),
    );
    let rpc = status.sse_json();
    assert_eq!(
        rpc["result"]["structuredContent"]["command_status"],
        "exited"
    );

    // Every exec session was recorded as a durable job.
    let ok_job = wait_for_exec_job(&fixture.backend, "args hello world", JobState::Succeeded);
    assert_eq!(ok_job.outcome_code.as_deref(), Some("succeeded"));
    let payload: Value = serde_json::from_slice(&ok_job.payload).unwrap();
    assert!(
        payload["command"]
            .as_str()
            .unwrap()
            .contains("args hello world"),
        "{payload}"
    );
    assert_eq!(payload["cwd"], "/project");
    assert!(
        ok_job
            .outcome_detail
            .as_deref()
            .unwrap()
            .contains("ARGS:hello|world")
    );

    let failed_job = wait_for_exec_job(&fixture.backend, "exit 7", JobState::Failed);
    assert_eq!(failed_job.outcome_code.as_deref(), Some("exit:7"));

    let echo_job = wait_for_exec_job(&fixture.backend, " echo", JobState::Succeeded);
    assert!(
        echo_job
            .outcome_detail
            .as_deref()
            .unwrap()
            .contains("exit code: 0")
    );

    let cancelled_job = wait_for_exec_job(&fixture.backend, "sleep 30000", JobState::Cancelled);
    assert_eq!(cancelled_job.outcome_code.as_deref(), Some("cancelled"));

    drop(server);
    fixture.shutdown();
}
