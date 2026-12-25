#![cfg(unix)]
#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_core_runtime::{
    CoreRuntime, CoreRuntimeConfig, ROUTE_TOKENS_FILE, SERVER_VERSION, ShutdownStep,
};
use comgu_jobs::RuntimeConfig;
use comgu_local_control::Method;
use comgu_local_control::activity::ActivityError;
use comgu_local_control::state::{
    CHANNELS, StateError, encode_connections_state_reply, encode_settings_summary_reply,
    encode_tools_state_reply,
};
use comgu_local_control::status_client::StatusReply;
use comgu_local_control::token::read_token;
use comgu_local_control::transport::{self, ActivityClientError, StateClientError};
use comgu_profile::ProfileLease;
use serde_json::json;
use std::fs;
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};
use support::*;

fn raw_control_reply(profile: &Path, frame: &[u8]) -> Vec<u8> {
    use std::io::{Read, Write};
    let mut stream = transport::unix::connect(profile).unwrap();
    // The server refuses a frame without a newline only after its own
    // IO_TIMEOUT, so the client deadline must be strictly longer to avoid
    // racing the refusal on blocking Unix sockets (Linux).
    let deadline = Some(transport::IO_TIMEOUT * 4);
    stream.set_read_timeout(deadline).unwrap();
    stream.set_write_timeout(deadline).unwrap();
    if frame.len() > comgu_local_control::FRAME_LIMIT {
        // The server refuses and closes after reading FRAME_LIMIT + 1 bytes;
        // on macOS the smaller socket send buffer can surface that close as
        // EPIPE while the client is still writing.
        let _ = stream.write_all(frame);
        let _ = stream.flush();
    } else {
        stream.write_all(frame).unwrap();
        stream.flush().unwrap();
    }
    let mut reply = Vec::new();
    let mut chunk = [0_u8; 256];
    loop {
        let read = stream.read(&mut chunk).unwrap();
        if read == 0 {
            break;
        }
        reply.extend_from_slice(&chunk[..read]);
        if reply.contains(&b'\n') {
            break;
        }
    }
    reply
}

/// Stops the control server thread if the test body panics before sending
/// `shutdown`; otherwise `thread::scope` would wait forever for a server that
/// is still serving.
struct ShutdownGuard<'a> {
    profile: &'a Path,
    token: &'a str,
    armed: bool,
}

impl<'a> ShutdownGuard<'a> {
    fn new(profile: &'a Path, token: &'a str) -> Self {
        Self {
            profile,
            token,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ShutdownGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        for _ in 0..10 {
            if transport::request(self.profile, self.token, Method::Shutdown).is_ok() {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}

fn assert_no_secrets(bytes: &[u8], secrets: &[&str]) {
    let text = String::from_utf8_lossy(bytes);
    for forbidden in [
        "127.0.0.1",
        "http://",
        "https://",
        "control.sock",
        "control.token",
        "mcp-routes.json",
        "token",
        "secret",
        "password",
    ] {
        assert!(
            !text.contains(forbidden),
            "reply leaked {forbidden}: {text}"
        );
    }
    for secret in secrets {
        assert!(!text.contains(secret), "reply leaked a secret: {text}");
    }
}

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
            Err(ActivityClientError::Connect)
            | Err(ActivityClientError::Refused(ActivityError::Unavailable)) => {}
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
    let routes: serde_json::Value =
        serde_json::from_slice(&fs::read(profile.join(ROUTE_TOKENS_FILE)).unwrap()).unwrap();
    let secrets = [
        token.as_str(),
        routes["core"].as_str().unwrap(),
        routes["desktop"].as_str().unwrap(),
        routes["gemini"].as_str().unwrap(),
    ];
    let listener = transport::unix::bind_private(&profile).unwrap();
    let served = thread::scope(|scope| {
        let server = scope.spawn(|| runtime.serve_control_unix(&listener));
        let mut shutdown = ShutdownGuard::new(&profile, token.as_str());
        let initial = wait_for_activity(&profile, token.as_str(), |_| true);
        assert!(initial.running.is_empty());
        assert!(initial.history.is_empty());

        let report = transport::request_status_report(&profile, token.as_str()).unwrap();
        assert_eq!(report.reply, StatusReply::LeaseHeldStorageNotOpened);
        assert_eq!(report.version.as_deref(), Some(SERVER_VERSION));

        let tools = transport::request_tools_state(&profile, token.as_str()).unwrap();
        assert_eq!(tools.surfaces.len(), 3);
        assert_eq!(tools.surfaces[0].surface, "core");
        assert_eq!(tools.surfaces[0].server_name, "chat-on-steroids-core");
        assert_eq!(tools.surfaces[1].surface, "desktop");
        assert_eq!(tools.surfaces[1].server_name, "chat-on-steroids-desktop");
        assert_eq!(tools.surfaces[2].surface, "gemini");
        assert_eq!(tools.surfaces[2].server_name, "chat-on-steroids-gemini");
        assert!(
            tools
                .surfaces
                .iter()
                .all(|surface| surface.tools.is_empty())
        );
        assert!(
            tools
                .surfaces
                .iter()
                .all(|surface| surface.capabilities.command)
        );
        assert!(
            tools
                .surfaces
                .iter()
                .all(|surface| !surface.capabilities.screen)
        );
        assert_no_secrets(&encode_tools_state_reply(&tools), &secrets);

        let connections = transport::request_connections_state(&profile, token.as_str()).unwrap();
        assert_eq!(connections.channels.len(), CHANNELS.len());
        assert!(
            connections
                .channels
                .iter()
                .all(|channel| !channel.request_seen)
        );
        assert_eq!(connections.channels[0].channel, "chatgpt_core");
        assert_eq!(connections.channels[0].state, "listening");
        assert_eq!(connections.channels[1].channel, "chatgpt_desktop");
        assert_eq!(connections.channels[1].state, "listening");
        assert_eq!(connections.channels[2].channel, "dotmai");
        assert_eq!(connections.channels[2].state, "not_configured");
        assert_eq!(connections.channels[3].channel, "gemini_gateway");
        assert_eq!(connections.channels[3].state, "not_configured");
        assert_eq!(connections.channels[4].channel, "oai_tunnel");
        assert_eq!(connections.channels[4].state, "not_configured");
        assert_eq!(connections.channels[5].channel, "tailscale");
        assert_eq!(connections.channels[5].state, "not_configured");
        assert_eq!(connections.channels[6].channel, "zrok2");
        assert_eq!(connections.channels[6].state, "not_configured");
        assert_no_secrets(&encode_connections_state_reply(&connections), &secrets);

        let summary = transport::request_settings_summary(&profile, token.as_str()).unwrap();
        assert_eq!(summary.profile, profile.to_string_lossy().into_owned());
        assert_eq!(summary.admission, "admitted");
        assert_eq!(summary.lease, "held");
        assert_eq!(summary.approved_roots.len(), 1);
        assert_eq!(summary.approved_roots[0].alias, "project");
        assert_eq!(summary.approved_roots[0].path, root.to_string_lossy());
        assert!(!summary.desktop_backend);
        assert_eq!(summary.max_concurrent_jobs, 2);
        assert_eq!(summary.exec_max_sessions, 64);
        assert_eq!(summary.exec_output_limit, 1024 * 1024);
        assert_eq!(summary.log_limit_bytes, 64 * 1024);
        assert_no_secrets(&encode_settings_summary_reply(&summary), &secrets);

        assert_eq!(
            transport::request_tools_state(&profile, &"f".repeat(64)),
            Err(StateClientError::Refused(StateError::Denied))
        );
        let refused = b"{\"ok\":false,\"error\":\"Control request denied\"}\n";
        for frame in [
            format!(
                "{{\"token\":\"{}\",\"method\":\"tools.state\",\"id\":\"job-1\"}}\n",
                token.as_str()
            )
            .into_bytes(),
            format!(
                "{{\"token\":\"{}\",\"method\":\"connections.state\"}}",
                token.as_str()
            )
            .into_bytes(),
            vec![b' '; comgu_local_control::FRAME_LIMIT + 1],
        ] {
            assert_eq!(raw_control_reply(&profile, &frame), refused);
        }
        assert_eq!(
            transport::request_tools_state(&profile, token.as_str()),
            Ok(tools.clone())
        );

        let list = post_json(port, &core_path, &list_body(false));
        assert_eq!(list.status, 200);
        let traffic = transport::request_connections_state(&profile, token.as_str()).unwrap();
        assert!(traffic.channels[0].request_seen);
        assert!(!traffic.channels[1].request_seen);
        assert!(!traffic.channels[3].request_seen);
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
        let tools = transport::request_tools_state(&profile, token.as_str()).unwrap();
        let core_tools: Vec<(&str, bool)> = tools.surfaces[0]
            .tools
            .iter()
            .map(|tool| (tool.name.as_str(), tool.live))
            .collect();
        assert_eq!(
            core_tools,
            [
                ("read", true),
                ("view_image", true),
                ("apply_patch", true),
                ("exec_command", true),
                ("write_stdin", true),
            ]
        );
        assert!(tools.surfaces[1].tools.is_empty());
        assert!(tools.surfaces[2].tools.is_empty());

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
        let tools = transport::request_tools_state(&profile, token.as_str()).unwrap();
        let gemini_tools: Vec<&str> = tools.surfaces[2]
            .tools
            .iter()
            .map(|tool| tool.name.as_str())
            .collect();
        assert_eq!(
            gemini_tools,
            [
                "read",
                "view_image",
                "apply_patch",
                "exec_command",
                "write_stdin"
            ]
        );
        assert!(tools.surfaces[2].tools.iter().all(|tool| tool.live));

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
        shutdown.disarm();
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
        let mut shutdown = ShutdownGuard::new(&profile, token.as_str());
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
        shutdown.disarm();
        server.join().expect("control thread")
    });
    assert!(served);
    drop(listener);
    transport::unix::remove_own(&profile).unwrap();
    let report = runtime.shutdown();
    assert!(report.completed());
    assert!(ProfileLease::try_acquire(&profile).is_ok());
}
