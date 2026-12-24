#![cfg(unix)]
#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, ROUTE_TOKENS_FILE, ShutdownStep};
use comgu_jobs::RuntimeConfig;
use comgu_local_control::Method;
use comgu_local_control::status_client::StatusReply;
use comgu_local_control::token::read_token;
use comgu_local_control::transport;
use comgu_profile::ProfileLease;
use serde_json::json;
use std::fs;
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};
use support::*;

fn runtime_config(profile: &Path, root: &Path) -> CoreRuntimeConfig {
    CoreRuntimeConfig::new(profile)
        .with_roots(vec![("project".to_owned(), root.to_path_buf())])
        .with_runtime_config(RuntimeConfig::new(2).with_poll_interval_ms(10))
}

fn wait_for_activity(
    profile: &Path,
    token: &str,
    predicate: impl Fn(&comgu_local_control::activity::ActivityListData) -> bool,
) -> comgu_local_control::activity::ActivityListData {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match transport::request_activity_list(profile, token) {
            Ok(list) if predicate(&list) => return list,
            Ok(_) => {}
            Err(comgu_local_control::transport::ActivityClientError::Connect) => {}
            Err(error) => panic!("activity.list failed: {error:?}"),
        }
        assert!(Instant::now() < deadline, "activity condition not reached");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn loopback_core_serves_tools_read_exec_and_activity_then_shuts_down_bounded() {
    let scratch = Scratch::new("loopback");
    let profile = scratch.profile();
    let root = scratch.dir("project");
    scratch.file("project/a.txt", b"alpha\nbeta\ngamma\n");
    let lease = ProfileLease::try_acquire(&profile).unwrap();
    let runtime =
        CoreRuntime::start(runtime_config(&profile, &root), lease).expect("runtime starts");
    assert!(runtime.health().healthy());
    let port = runtime.mcp_port().expect("mcp port");
    assert_ne!(port, 0);
    let core_url = runtime.core_url().expect("core url").to_owned();
    let gemini_url = runtime.gemini_url().expect("gemini url").to_owned();
    let core_path = url_path(&core_url, port).to_owned();
    let gemini_path = url_path(&gemini_url, port).to_owned();
    assert!(core_path.starts_with("/mcp/core/"));
    assert!(gemini_path.starts_with("/mcp/gemini/"));

    let token = read_token(&profile).unwrap();
    let listener = transport::unix::bind_private(&profile).unwrap();
    let served = thread::scope(|scope| {
        let server = scope.spawn(|| runtime.serve_control_unix(&listener));
        let initial = wait_for_activity(&profile, token.as_str(), |_| true);
        assert!(initial.running.is_empty());
        assert!(initial.history.is_empty());

        let list = post_json(port, &core_path, &list_body(false));
        assert_eq!(list.status, 200);
        assert_eq!(
            tool_names(&list),
            [
                "read",
                "view_image",
                "apply_patch",
                "exec_command",
                "write_stdin"
            ]
        );

        let read = post_json(
            port,
            &core_path,
            &call_body(json!(1), "read", json!({ "paths": ["/project/a.txt"] })),
        );
        assert_eq!(read.status, 200);
        let rpc = read.sse_json();
        assert!(rpc["result"].get("isError").is_none(), "{rpc}");
        let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.starts_with("--- /project/a.txt — lines 1-3 of 3, 17 B, modified "),
            "{text}"
        );
        assert!(text.contains("\n1\talpha\n2\tbeta\n3\tgamma"), "{text}");
        assert!(!text.contains(&root.to_string_lossy().to_string()));

        let exec = post_json(
            port,
            &core_path,
            &call_body(
                json!(2),
                "exec_command",
                json!({ "cmd": "\"/bin/echo\" hello world", "workdir": "/project" }),
            ),
        );
        assert_eq!(exec.status, 200);
        let rpc = exec.sse_json();
        assert!(rpc["result"].get("isError").is_none(), "{rpc}");
        assert_eq!(rpc["result"]["structuredContent"]["exit_code"], 0);
        assert!(
            rpc["result"]["structuredContent"]["output"]
                .as_str()
                .unwrap()
                .contains("hello world"),
            "{rpc}"
        );

        let gemini = post_json(port, &gemini_path, &list_body(false));
        assert_eq!(gemini.status, 200);
        let gemini_rpc = gemini.sse_json();
        assert_eq!(
            gemini_rpc["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|tool| tool["name"] == "read")
                .count(),
            1
        );
        let gemini_names = tool_names(&gemini);
        assert!(gemini_names.contains(&"read".to_owned()));
        assert!(!gemini_names.contains(&"observe".to_owned()));
        assert!(!gemini_names.contains(&"computer".to_owned()));

        let list = wait_for_activity(&profile, token.as_str(), |list| {
            list.history.iter().any(|job| job.kind == "exec_command")
        });
        let job = list
            .history
            .iter()
            .find(|job| job.kind == "exec_command")
            .unwrap();
        assert_eq!(job.state, "succeeded");
        let detail = transport::request_activity_detail(&profile, token.as_str(), &job.id).unwrap();
        assert_eq!(detail.kind, "exec_command");
        assert_eq!(detail.state, "succeeded");
        assert!(detail.command.contains("hello world"), "{}", detail.command);
        assert!(detail.output.contains("hello world"), "{}", detail.output);

        assert_eq!(
            transport::request(&profile, token.as_str(), Method::Shutdown),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        server.join().expect("control thread")
    });
    assert!(served, "control loop stopped by shutdown");
    drop(listener);
    transport::unix::remove_own(&profile).unwrap();

    let report = runtime.shutdown();
    assert_eq!(
        report.steps,
        [
            ShutdownStep::McpServerStopped,
            ShutdownStep::ExecStopped,
            ShutdownStep::JobsStopped,
            ShutdownStep::LeaseReleased
        ]
    );
    assert!(report.completed());
    assert!(
        report.elapsed < Duration::from_secs(10),
        "shutdown took {:?}",
        report.elapsed
    );
    assert!(
        TcpStream::connect_timeout(
            &format!("127.0.0.1:{port}").parse().unwrap(),
            Duration::from_millis(500)
        )
        .is_err()
    );
    assert!(ProfileLease::try_acquire(&profile).is_ok());

    let routes_meta = fs::symlink_metadata(profile.join(ROUTE_TOKENS_FILE)).unwrap();
    assert_eq!(routes_meta.permissions().mode() & 0o7777, 0o600);
    let routes: serde_json::Value =
        serde_json::from_slice(&fs::read(profile.join(ROUTE_TOKENS_FILE)).unwrap()).unwrap();
    let log = fs::read_to_string(profile.join("core.log")).unwrap();
    assert!(log.len() <= 64 * 1024, "log grew to {}", log.len());
    assert!(log.contains("core_started"), "{log}");
    assert!(log.contains("core_stopped"), "{log}");
    for secret in [
        token.as_str(),
        routes["core"].as_str().unwrap(),
        routes["desktop"].as_str().unwrap(),
        routes["gemini"].as_str().unwrap(),
    ] {
        assert!(!log.contains(secret), "log leaked a secret");
    }
    assert!(profile.join("v5-jobs.sqlite3").exists());

    let lease = ProfileLease::try_acquire(&profile).unwrap();
    let runtime =
        CoreRuntime::start(runtime_config(&profile, &root), lease).expect("runtime restarts");
    let restarted_port = runtime.mcp_port().unwrap();
    assert_eq!(
        url_path(runtime.core_url().unwrap(), restarted_port),
        core_path
    );
    let listener = transport::unix::bind_private(&profile).unwrap();
    let served = thread::scope(|scope| {
        let server = scope.spawn(|| runtime.serve_control_unix(&listener));
        let list = wait_for_activity(&profile, token.as_str(), |list| {
            list.history
                .iter()
                .any(|job| job.kind == "exec_command" && job.state == "succeeded")
        });
        assert!(list.history.iter().any(|job| job.kind == "exec_command"));
        assert_eq!(
            transport::request(&profile, token.as_str(), Method::Shutdown),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        server.join().expect("control thread")
    });
    assert!(served);
    drop(listener);
    transport::unix::remove_own(&profile).unwrap();
    let report = runtime.shutdown();
    assert!(report.completed());
    assert!(ProfileLease::try_acquire(&profile).is_ok());
}
