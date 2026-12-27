#![forbid(unsafe_code)]
#[path = "support/gateway.rs"]
mod gateway;
#[path = "support/mod.rs"]
mod support;

use comgu_core_runtime::{
    BoundedLog, ConnectionConfig, ConnectionManager, DEFAULT_LOG_LIMIT_BYTES, GeminiGatewayConfig,
    RouteSpec,
};
use comgu_gemini_gateway::{ACCESS_TTL_MS, PairingGrant};
use comgu_mcp_server::{
    BoxFuture, CoreBackend, DesktopBackend, DesktopToolCall, EffectiveCapabilities, LiveContext,
    McpServer, McpServerConfig, ToolCall, ToolContent, ToolOutcome,
};
use gateway::*;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;
use support::Scratch;

struct PausedCore {
    pause: Arc<AtomicBool>,
    entered: mpsc::Sender<()>,
    release: Arc<(Mutex<bool>, Condvar)>,
}
impl CoreBackend for PausedCore {
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
        let pause = self.pause.load(Ordering::Acquire);
        let entered = self.entered.clone();
        let release = self.release.clone();
        let name = call.tool.name();
        Box::pin(async move {
            if pause {
                let _ = entered.send(());
                let guard = release.0.lock().unwrap();
                let _ = release
                    .1
                    .wait_timeout_while(guard, Duration::from_secs(8), |done| !*done)
                    .unwrap();
            }
            ToolOutcome {
                content: vec![ToolContent::Text(format!("private-{name}-output"))],
                is_error: false,
                structured_content: Some(json!({
                    "session_id": 7,
                    "output": "private-command-output"
                })),
            }
        })
    }
}

struct Desktop;
impl DesktopBackend for Desktop {
    fn call<'a>(&'a self, _: DesktopToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
        Box::pin(async { ToolOutcome::text("desktop") })
    }
}

fn tools(response: &Value) -> Vec<&str> {
    response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect()
}

#[test]
fn oauth_gateway_exposes_shared_core_tools_and_withholds_after_revoke() {
    let scratch = Scratch::new("gateway-parity");
    let profile = scratch.profile();
    let paused = Arc::new(AtomicBool::new(false));
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let (entered_tx, entered_rx) = mpsc::channel();
    let caps = EffectiveCapabilities {
        read: true,
        edit: true,
        command: true,
        screen: true,
        control: true,
        ..Default::default()
    };
    let owner_current = Arc::new(AtomicBool::new(true));
    let observed_owner = owner_current.clone();
    let grant = PairingGrant::new([19; 32], move || observed_owner.load(Ordering::Acquire));
    let guard = grant.clone();
    let mcp = McpServer::new(
        McpServerConfig::new(
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
            "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC",
            "5.0.1-test",
        )
        .unwrap(),
        move || LiveContext { capabilities: caps },
        PausedCore {
            pause: paused.clone(),
            entered: entered_tx,
            release: release.clone(),
        },
    )
    .with_core_guard(Arc::new(move || guard.is_current()))
    .with_desktop_backend(Desktop);
    let server = mcp.start().unwrap();
    let port = server.port();
    let raw = support::url_path(server.gemini_url(), port);
    let raw_list = support::post_json(port, raw, &support::list_body(false)).rpc();
    let raw_names = tools(&raw_list);
    assert_eq!(
        raw_names,
        [
            "read",
            "view_image",
            "apply_patch",
            "exec_command",
            "write_stdin",
            "observe",
            "computer"
        ]
    );
    for name in ["run_project_task", "job_status", "job_logs", "cancel_job"] {
        assert!(!raw_names.contains(&name), "{name}");
        let denied =
            support::post_json(port, raw, &support::call_body(json!(1), name, json!({}))).rpc();
        assert_eq!(denied["error"]["code"], -32602, "{denied}");
    }

    let now = Arc::new(AtomicU64::new(1_700_000_000_000));
    let clock = now.clone();
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_gateway(
            GeminiGatewayConfig::start(
                RouteSpec::Manual {
                    issuer: MANUAL_ISSUER.into(),
                },
                0,
            )
            .with_clock(Arc::new(move || clock.load(Ordering::Acquire))),
        ),
        Some(grant),
        &profile,
        &server,
        &log,
    );
    let gateway = manager.gateway().unwrap();
    let gateway_port = gateway.port();
    let client = TestClient::new(gateway_port);
    let pair = || {
        let pin = gateway.arm().unwrap().pin;
        let registration = register_client(&client, &[], "client_secret_post").json();
        let id = registration["client_id"].as_str().unwrap().to_owned();
        let secret = registration["client_secret"].as_str().unwrap().to_owned();
        let tokens = authorize_and_exchange(
            &client,
            MANUAL_ISSUER,
            &id,
            &secret,
            &pin,
            "client_secret_post",
            &[],
            &[],
        );
        (id, secret, tokens)
    };
    let (id, secret, tokens) = pair();
    let denied = client.mcp(
        None,
        &call_body(json!(2), "exec_command", json!({"cmd":"fixture"})),
        &[],
    );
    assert_eq!(denied.status, 401);
    let listing = client.mcp(Some(&tokens.access), &list_body(), &[]).rpc();
    assert_eq!(tools(&listing), raw_names);
    for name in ["run_project_task", "job_status", "job_logs", "cancel_job"] {
        let response = client.mcp(
            Some(&tokens.access),
            &call_body(json!(11), name, json!({})),
            &[],
        );
        assert_eq!(response.status, 200);
        assert_eq!(response.rpc()["error"]["code"], -32602, "{name}");
    }
    let first = client
        .mcp(
            Some(&tokens.access),
            &call_body(json!(3), "exec_command", json!({"cmd":"fixture"})),
            &[],
        )
        .rpc();
    assert_ne!(first["result"]["isError"], true, "{first}");
    assert!(first.to_string().contains("private-exec_command-output"));

    now.fetch_add(ACCESS_TTL_MS + 1, Ordering::AcqRel);
    assert_eq!(
        client.mcp(Some(&tokens.access), &list_body(), &[]).status,
        401
    );
    let refreshed = refresh(
        &client,
        &id,
        &secret,
        &tokens.refresh,
        "client_secret_post",
        None,
        &[],
    );
    assert_eq!(refreshed.status, 200);
    let access = refreshed.json()["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let second = client
        .mcp(
            Some(&access),
            &call_body(json!(4), "exec_command", json!({"cmd":"fixture"})),
            &[],
        )
        .rpc();
    assert_ne!(second["result"]["isError"], true, "{second}");

    paused.store(true, Ordering::Release);
    let worker = std::thread::spawn(move || {
        TestClient::new(gateway_port).mcp(
            Some(&access),
            &call_body(json!(5), "exec_command", json!({"cmd":"fixture"})),
            &[],
        )
    });
    entered_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    gateway.revoke().unwrap();
    *release.0.lock().unwrap() = true;
    release.1.notify_all();
    let revoked = worker.join().unwrap();
    assert_eq!(revoked.status, 200);
    assert_eq!(
        revoked.rpc()["result"]["isError"],
        true,
        "{}",
        revoked.text()
    );
    assert!(!revoked.text().contains("private-"));
    assert!(revoked.text().contains("Do not replay"));
    paused.store(false, Ordering::Release);

    let projection = || {
        server
            .surface_projections(caps)
            .into_iter()
            .find(|surface| surface.surface == "gemini")
            .unwrap()
    };
    assert!(projection().capabilities.command);
    owner_current.store(false, Ordering::Release);
    assert!(!projection().capabilities.command);
    assert!(
        projection()
            .tools
            .iter()
            .filter(|tool| matches!(tool.name, "exec_command" | "write_stdin"))
            .all(|tool| !tool.live)
    );
    manager.shutdown();
    server.stop();
}
