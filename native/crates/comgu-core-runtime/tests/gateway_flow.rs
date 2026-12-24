#![forbid(unsafe_code)]
#[path = "support/gateway.rs"]
mod gateway_support;
#[path = "support/mod.rs"]
mod support;

use comgu_core_backend::NativeCoreBackend;
use comgu_core_runtime::{
    BoundedLog, Clock, ConnectionConfig, ConnectionManager, ConnectionStatus,
    DEFAULT_LOG_LIMIT_BYTES, GATEWAY_STATE_DIR, GeminiGatewayConfig, RouteSpec, ShutdownStep,
};
use comgu_files::ApprovedRoots;
use comgu_gemini_gateway::{ACCESS_TTL_MS, REFRESH_TTL_MS};
use comgu_mcp_server::{LiveContext, McpServer, McpServerConfig, RunningServer};
use gateway_support::*;
use serde_json::json;
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use support::Scratch;

struct TestClock {
    now: Arc<AtomicU64>,
}

impl TestClock {
    fn new(start: u64) -> Self {
        Self {
            now: Arc::new(AtomicU64::new(start)),
        }
    }

    fn clock(&self) -> Clock {
        let now = Arc::clone(&self.now);
        Arc::new(move || now.load(Ordering::SeqCst))
    }

    fn advance(&self, millis: u64) {
        self.now.fetch_add(millis, Ordering::SeqCst);
    }

    fn now(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
}

fn start_server(scratch: &Scratch) -> (RunningServer, PathBuf) {
    let root = scratch.dir("project");
    scratch.file("project/a.txt", b"alpha\nbeta\ngamma\n");
    let roots = Arc::new(ApprovedRoots::new());
    roots.add_root("project", &root).unwrap();
    let backend = NativeCoreBackend::new(roots);
    let config = McpServerConfig::new(
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
        "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC",
        "5.0.0-test",
    )
    .unwrap();
    let capabilities = comgu_core_runtime::core_capabilities();
    let server = McpServer::new(config, move || LiveContext { capabilities }, backend)
        .start()
        .unwrap();
    (server, root)
}

fn manual_gateway(clock: &TestClock) -> GeminiGatewayConfig {
    GeminiGatewayConfig::start(
        RouteSpec::Manual {
            issuer: MANUAL_ISSUER.to_owned(),
        },
        0,
    )
    .with_clock(clock.clock())
}

#[test]
fn gateway_pairs_proxies_to_core_mcp_and_refreshes_without_repairing() {
    let scratch = Scratch::new("gateway-flow");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let clock = TestClock::new(1_700_000_000_000);
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_gateway(manual_gateway(&clock)),
        &profile,
        &server,
        &log,
    );
    assert_eq!(
        manager.state().gateway,
        ConnectionStatus::running("gemini gateway listening")
    );
    let port = manager.gateway_port().expect("gateway port");
    let client = TestClient::new(port);

    let metadata = client.get("/.well-known/oauth-authorization-server");
    assert_eq!(metadata.status, 200);
    assert_eq!(metadata.json()["issuer"], MANUAL_ISSUER);
    assert_eq!(
        metadata.json()["grant_types_supported"],
        json!(["authorization_code", "refresh_token"])
    );

    let armed = manager.gateway().unwrap().arm().unwrap();
    let registered = register_client(&client, &[], "client_secret_post");
    assert_eq!(registered.status, 201, "register: {}", registered.text());
    let registered = registered.json();
    let client_id = registered["client_id"].as_str().unwrap().to_owned();
    let client_secret = registered["client_secret"].as_str().unwrap().to_owned();
    let tokens = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        &client_id,
        &client_secret,
        &armed.pin,
        "client_secret_post",
        &[],
        &[],
    );
    assert_eq!(tokens.response["token_type"], "Bearer");
    assert_eq!(tokens.response["expires_in"], 900);
    assert_eq!(tokens.response["scope"], "mcp");

    let init = client.mcp(Some(&tokens.access), &initialize_body(), &[]);
    assert_eq!(init.status, 200, "initialize: {}", init.text());
    let rpc = init.rpc();
    assert_eq!(
        rpc["result"]["serverInfo"]["name"],
        "chat-on-steroids-gemini"
    );
    assert_eq!(rpc["result"]["protocolVersion"], "2025-06-18");

    let list = client.mcp(Some(&tokens.access), &list_body(), &[]);
    assert_eq!(list.status, 200, "tools/list: {}", list.text());
    let names: Vec<String> = list.rpc()["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect();
    assert!(names.contains(&"read".to_owned()), "{names:?}");
    assert!(names.contains(&"exec_command".to_owned()), "{names:?}");

    let call = client.mcp(
        Some(&tokens.access),
        &call_body(json!(11), "read", json!({ "paths": ["/project/a.txt"] })),
        &[],
    );
    assert_eq!(call.status, 200, "read: {}", call.text());
    let rpc = call.rpc();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("alpha"), "{text}");
    assert!(!text.contains(&scratch.path.to_string_lossy().to_string()));

    let unauth = client.mcp(None, &list_body(), &[]);
    assert_eq!(unauth.status, 401);
    assert!(unauth.header("www-authenticate").is_some());

    let state_dir = profile.join(GATEWAY_STATE_DIR);
    let state = state_json(&state_dir);
    let stored = state["tokens"].as_object().expect("tokens object");
    assert_eq!(stored["access"].as_str().unwrap().len(), 43);
    assert_eq!(stored["refresh"].as_str().unwrap().len(), 43);
    assert_eq!(
        stored["accessUntil"].as_u64().unwrap(),
        clock.now() + ACCESS_TTL_MS
    );
    assert_eq!(
        stored["refreshUntil"].as_u64().unwrap(),
        clock.now() + REFRESH_TTL_MS
    );
    let raw_state = std::fs::read_to_string(state_dir.join("pairing.json")).unwrap();
    for secret in [&tokens.access, &tokens.refresh, &client_secret, &armed.pin] {
        assert!(
            !raw_state.contains(secret.as_str()),
            "pairing.json leaked a secret"
        );
    }

    clock.advance(ACCESS_TTL_MS + 1);
    let expired = client.mcp(Some(&tokens.access), &list_body(), &[]);
    assert_eq!(expired.status, 401);
    assert!(
        log_lines(&state_dir).iter().any(|line| {
            line["phase"] == "POST /mcp"
                && line["accepted"] == false
                && line["reason"] == "accessExpired"
        }),
        "access expiry reason logged"
    );

    let refreshed = refresh(
        &client,
        &client_id,
        &client_secret,
        &tokens.refresh,
        "client_secret_post",
        Some(&format!("{MANUAL_ISSUER}/mcp")),
        &[],
    );
    assert_eq!(refreshed.status, 200, "refresh: {}", refreshed.text());
    let renewed = refreshed.json();
    let new_access = renewed["access_token"].as_str().unwrap().to_owned();
    let new_refresh = renewed["refresh_token"].as_str().unwrap().to_owned();
    assert_ne!(new_access, tokens.access);
    assert_ne!(new_refresh, tokens.refresh);
    assert_eq!(
        client.mcp(Some(&tokens.access), &list_body(), &[]).status,
        401
    );
    assert_eq!(client.mcp(Some(&new_access), &list_body(), &[]).status, 200);
    let stale = refresh(
        &client,
        &client_id,
        &client_secret,
        &tokens.refresh,
        "client_secret_post",
        Some(&format!("{MANUAL_ISSUER}/mcp")),
        &[],
    );
    assert_eq!(stale.status, 400);
    assert!(
        log_lines(&state_dir)
            .iter()
            .any(|line| line["reason"] == "refreshInvalid"),
        "stale refresh reason logged"
    );

    manager.gateway().unwrap().save_route("project").unwrap();
    let steps = manager.shutdown();
    assert_eq!(steps, vec![ShutdownStep::GatewayStopped]);
    assert_eq!(
        manager.state().gateway,
        ConnectionStatus::stopped("gemini gateway stopped")
    );
    assert!(
        TcpStream::connect_timeout(
            &format!("127.0.0.1:{port}").parse().unwrap(),
            Duration::from_millis(500)
        )
        .is_err()
    );

    let mut manager = ConnectionManager::start(
        ConnectionConfig::new()
            .with_gateway(GeminiGatewayConfig::restore(0).with_clock(clock.clock())),
        &profile,
        &server,
        &log,
    );
    assert_eq!(
        manager.state().gateway,
        ConnectionStatus::running("gemini gateway listening")
    );
    let restored_port = manager.gateway_port().expect("restored gateway port");
    let client2 = TestClient::new(restored_port);
    let list = client2.mcp(Some(&new_access), &list_body(), &[]);
    assert_eq!(list.status, 200, "restored /mcp: {}", list.text());
    assert!(list.rpc()["result"]["tools"].as_array().is_some());
    let refreshed2 = refresh(
        &client2,
        &client_id,
        &client_secret,
        &new_refresh,
        "client_secret_post",
        Some(&format!("{MANUAL_ISSUER}/mcp")),
        &[],
    );
    assert_eq!(
        refreshed2.status,
        200,
        "restored refresh: {}",
        refreshed2.text()
    );
    let newest_access = refreshed2.json()["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        client2.mcp(Some(&newest_access), &list_body(), &[]).status,
        200
    );

    let handshake = std::fs::read_to_string(state_dir.join("handshake-status.ndjson")).unwrap();
    assert!(
        handshake.len() <= 16 * 1024,
        "handshake log grew to {}",
        handshake.len()
    );
    for secret in [
        &tokens.access,
        &tokens.refresh,
        &new_access,
        &new_refresh,
        &newest_access,
        &client_secret,
        &armed.pin,
    ] {
        assert!(
            !handshake.contains(secret.as_str()),
            "handshake log leaked a secret"
        );
    }
    let log_text = std::fs::read_to_string(profile.join("core.log")).unwrap();
    assert!(log_text.contains("gateway_started"), "{log_text}");
    assert!(log_text.contains("connection_stopped"), "{log_text}");
    for secret in [
        &tokens.access,
        &tokens.refresh,
        &new_access,
        &new_refresh,
        &newest_access,
        &client_secret,
        &armed.pin,
    ] {
        assert!(
            !log_text.contains(secret.as_str()),
            "core.log leaked a secret"
        );
    }
    let steps = manager.shutdown();
    assert_eq!(steps, vec![ShutdownStep::GatewayStopped]);
}

#[test]
fn gateway_logs_pin_rejection_reason_without_secrets() {
    let scratch = Scratch::new("gateway-pin");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let clock = TestClock::new(1_700_000_000_000);
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_gateway(manual_gateway(&clock)),
        &profile,
        &server,
        &log,
    );
    let port = manager.gateway_port().unwrap();
    let client = TestClient::new(port);
    let armed = manager.gateway().unwrap().arm().unwrap();
    let registered = register_client(&client, &[], "client_secret_post");
    assert_eq!(registered.status, 201, "register: {}", registered.text());
    let client_id = registered.json()["client_id"].as_str().unwrap().to_owned();
    let (_verifier, challenge) = pkce();
    let resource = format!("{MANUAL_ISSUER}/mcp");
    let query = encode_form(&[
        ("response_type", "code"),
        ("client_id", client_id.as_str()),
        ("redirect_uri", REDIRECT),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("state", "state-pin"),
        ("resource", resource.as_str()),
    ]);
    let consent = client.get(&format!("/authorize?{query}"));
    assert_eq!(consent.status, 200);
    let confirmation = extract_confirmation(&consent.text());
    let form = [
        ("response_type", "code"),
        ("client_id", client_id.as_str()),
        ("redirect_uri", REDIRECT),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("state", "state-pin"),
        ("resource", resource.as_str()),
        ("pin", "wrong-pin"),
        ("confirmation", confirmation.as_str()),
    ];
    let approval = client.post_form("/authorize", &form, &[]);
    assert_eq!(approval.status, 400);
    let state_dir = profile.join(GATEWAY_STATE_DIR);
    let lines = log_lines(&state_dir);
    assert!(
        lines
            .iter()
            .any(|line| { line["phase"] == "POST /authorize" && line["reason"] == "pinInvalid" }),
        "{lines:?}"
    );
    let handshake = std::fs::read_to_string(state_dir.join("handshake-status.ndjson")).unwrap();
    assert!(handshake.len() <= 16 * 1024);
    assert!(!handshake.contains(&armed.pin));
    assert!(!handshake.contains(&client_id));
    let steps = manager.shutdown();
    assert_eq!(steps, vec![ShutdownStep::GatewayStopped]);
}
