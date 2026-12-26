#![forbid(unsafe_code)]
#[path = "support/gateway.rs"]
mod gateway;
#[path = "support/mod.rs"]
mod support;

use comgu_core_backend::NativeCoreBackend;
use comgu_core_runtime::{
    BoundedLog, ConnectionConfig, ConnectionManager, DEFAULT_LOG_LIMIT_BYTES, GeminiGatewayConfig,
    RouteSpec,
};
use comgu_files::ApprovedRoots;
use comgu_gemini_gateway::{ACCESS_TTL_MS, PairingGrant};
use comgu_mcp_server::server::{GeminiCommandAuthority, GeminiCommandBackend};
use comgu_mcp_server::{
    BoxFuture, CoreBackend, CoreTool, DesktopBackend, DesktopToolCall, EffectiveCapabilities,
    LiveContext, McpServer, McpServerConfig, ToolCall, ToolContent, ToolOutcome,
};
use gateway::*;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;
use support::Scratch;

struct Workspace;
impl CoreBackend for Workspace {
    fn gemini_read_workspaces(&self) -> Option<&[String]> {
        static ROOTS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
        Some(ROOTS.get_or_init(|| vec!["project".into(), "docs".into()]))
    }
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
        assert!(
            !matches!(call.tool, CoreTool::ExecCommand | CoreTool::WriteStdin),
            "raw terminal must never reach this backend"
        );
        Box::pin(async { ToolOutcome::text("workspace") })
    }
}

struct Desktop;
impl DesktopBackend for Desktop {
    fn call<'a>(&'a self, _: DesktopToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
        Box::pin(async { ToolOutcome::text("desktop") })
    }
}

struct NativeCommandFixture {
    authorities: Arc<Mutex<Vec<GeminiCommandAuthority>>>,
    pause: Arc<AtomicBool>,
    entered: mpsc::Sender<()>,
    release: Arc<(Mutex<bool>, Condvar)>,
}
impl GeminiCommandBackend for NativeCommandFixture {
    fn command_workspaces(&self) -> Vec<String> {
        vec!["project".into()]
    }
    fn call(&self, _: CoreTool, _: &Value, authority: GeminiCommandAuthority) -> ToolOutcome {
        assert!((authority.request_current())());
        assert!((authority.lifetime_current())());
        self.authorities.lock().unwrap().push(authority);
        if self.pause.load(Ordering::Acquire) {
            let _ = self.entered.send(());
            let guard = self.release.0.lock().unwrap();
            let _ = self
                .release
                .1
                .wait_timeout_while(guard, Duration::from_secs(8), |done| !*done)
                .unwrap();
        }
        ToolOutcome {
            content: vec![ToolContent::Text("private-command-output".into())],
            is_error: false,
            structured_content: Some(
                json!({"job_id":"private-job","job_state":"running","session_id":7,"wall_time_seconds":0.1,"output":"private-command-output"}),
            ),
        }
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
fn authenticated_command_scope_preserves_job_lifetime_across_refresh_but_never_raw_or_revoked_input()
 {
    for desktop_enabled in [false, true] {
        let scratch = Scratch::new("terminal-oauth-boundary");
        let profile = scratch.profile();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let paused = Arc::new(AtomicBool::new(false));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let (entered_tx, entered_rx) = mpsc::channel();
        let caps = EffectiveCapabilities {
            read: true,
            command: true,
            screen: desktop_enabled,
            ..Default::default()
        };
        let owner_current = Arc::new(AtomicBool::new(true));
        let observed_owner = owner_current.clone();
        let grant = PairingGrant::new([19; 32], move || observed_owner.load(Ordering::Acquire));
        let guard = grant.clone();
        let mut mcp = McpServer::new(
            McpServerConfig::new(
                "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
                "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC",
                "5.0.1-test",
            )
            .unwrap(),
            move || LiveContext { capabilities: caps },
            NativeCoreBackend::new(Arc::new(ApprovedRoots::new())),
        )
        .with_gemini_backend(caps, Workspace)
        .with_gemini_guard(move || guard.is_current())
        .with_gemini_command_backend(Arc::new(NativeCommandFixture {
            authorities: recorded.clone(),
            pause: paused.clone(),
            entered: entered_tx,
            release: release.clone(),
        }));
        if desktop_enabled {
            mcp = mcp
                .with_desktop_backend(Desktop)
                .with_gemini_desktop_authority(
                    EffectiveCapabilities {
                        screen: true,
                        ..Default::default()
                    },
                    Arc::new(move || caps),
                );
        }
        let server = mcp.start().unwrap();
        let port = server.port();
        let raw = support::url_path(server.gemini_url(), port);
        let raw_list = support::post_json(port, raw, &support::list_body(false)).rpc();
        assert!(
            !tools(&raw_list)
                .iter()
                .any(|name| matches!(*name, "exec_command" | "write_stdin"))
        );
        for tool in ["exec_command", "write_stdin"] {
            let reply =
                support::post_json(port, raw, &support::call_body(json!(1), tool, json!({}))).rpc();
            assert_eq!(reply["error"]["code"], -32602, "{reply}");
        }
        assert!(recorded.lock().unwrap().is_empty());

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
            &call_body(
                json!(2),
                "exec_command",
                json!({"cmd":"fixture","request_id":"req-0"}),
            ),
            &[],
        );
        assert_eq!(denied.status, 401);
        let listing = client.mcp(Some(&tokens.access), &list_body(), &[]).rpc();
        let names = tools(&listing);
        assert!(
            names.contains(&"exec_command") && names.contains(&"write_stdin"),
            "{names:?}"
        );
        assert_eq!(names.contains(&"observe"), desktop_enabled);
        // Unlike the raw route above, this OAuth fixture has an actual
        // in-process Gemini command scope. A generic command grant must
        // still not expose or emulate fixed project receipts/tasks.
        let job_id = "00000000-0000-4000-8000-000000000001";
        let legacy = [
            (
                "run_project_task",
                json!({"task":"test","workspace":"project","request_id":"fixed-qa-01"}),
            ),
            ("job_status", json!({"job_id": job_id})),
            ("job_logs", json!({"job_id": job_id, "cursor": 0})),
            ("cancel_job", json!({"job_id": job_id})),
        ];
        for (name, args) in legacy {
            assert!(!names.contains(&name), "{name}");
            let denied = client.mcp(None, &call_body(json!(10), name, args.clone()), &[]);
            assert_eq!(denied.status, 401);
            let response = client.mcp(
                Some(&tokens.access),
                &call_body(json!(11), name, args),
                &[],
            );
            assert_eq!(response.status, 200);
            let rpc = response.rpc();
            assert_eq!(rpc["error"]["code"], -32602, "{name}: {rpc}");
            assert!(
                recorded.lock().unwrap().is_empty(),
                "{name} reached native command backend"
            );
        }
        let exec = listing["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "exec_command")
            .unwrap();
        assert_eq!(
            exec["inputSchema"]["properties"]["workspace"]["enum"],
            json!(["project"])
        );
        assert!(
            exec["inputSchema"]["required"]
                .as_array()
                .unwrap()
                .contains(&json!("request_id"))
        );
        let stdin = listing["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "write_stdin")
            .unwrap();
        assert_eq!(
            stdin["inputSchema"]["anyOf"],
            json!([{"required":["session_id"]},{"required":["job_id"]}])
        );

        let first = client
            .mcp(
                Some(&tokens.access),
                &call_body(
                    json!(3),
                    "exec_command",
                    json!({"cmd":"fixture","workspace":"project","request_id":"req-1"}),
                ),
                &[],
            )
            .rpc();
        assert_eq!(
            first["result"]["structuredContent"]["job_id"],
            "private-job"
        );
        let old = recorded.lock().unwrap()[0].clone();
        now.fetch_add(ACCESS_TTL_MS + 1, Ordering::AcqRel);
        assert!(
            !(old.request_current())(),
            "expired access cannot admit new input"
        );
        assert!(
            (old.lifetime_current())(),
            "monitor stays valid under resumable pairing"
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
        const MODERN: &str = "2026-07-28";
        let mut modern_status = call_body(
            json!(4),
            "write_stdin",
            json!({"job_id":"private-job","mode":"status"}),
        );
        modern_status["params"]["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion":MODERN,
            "io.modelcontextprotocol/clientCapabilities":{}
        });
        let status_response = client.mcp(
            Some(&access),
            &modern_status,
            &[
                ("Mcp-Protocol-Version", MODERN),
                ("Mcp-Method", "tools/call"),
                ("Mcp-Name", "write_stdin"),
            ],
        );
        assert_eq!(
            status_response.header("content-type"),
            Some("application/json")
        );
        let status = status_response.rpc();
        assert_eq!(
            status["result"]["structuredContent"]["job_id"],
            "private-job"
        );
        let new = recorded.lock().unwrap()[1].clone();
        assert_eq!(new.principal(), old.principal());
        assert!((old.lifetime_current())());

        // Backend admitted an operation, then the owner revoked before the
        // response completed. Actual result must be withheld, not replayed.
        paused.store(true, Ordering::Release);
        let worker = std::thread::spawn(move || {
            TestClient::new(gateway_port).mcp(
                Some(&access),
                &call_body(
                    json!(5),
                    "exec_command",
                    json!({"cmd":"fixture","request_id":"req-2"}),
                ),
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
        assert!(revoked.text().contains("do not replay"));
        assert!(!(new.request_current())() && !(new.lifetime_current())());
        assert!(!(old.lifetime_current())());
        paused.store(false, Ordering::Release);
        let (_, _, fresh) = pair();
        assert_eq!(
            client
                .mcp(
                    Some(&fresh.access),
                    &call_body(
                        json!(6),
                        "exec_command",
                        json!({"cmd":"fixture","request_id":"req-3"})
                    ),
                    &[]
                )
                .status,
            200
        );
        assert_ne!(
            recorded.lock().unwrap().last().unwrap().principal(),
            old.principal()
        );
        assert!(
            !(old.lifetime_current())(),
            "revoked lifetime cannot resurrect"
        );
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
}
