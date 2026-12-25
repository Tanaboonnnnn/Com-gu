#![cfg(unix)]
#![forbid(unsafe_code)]
#[path = "support/gateway.rs"]
mod gateway_support;
#[path = "support/mod.rs"]
mod support;

use comgu_core_runtime::{
    ConnectionConfig, ConnectionStatus, CoreRuntime, CoreRuntimeConfig, GATEWAY_STATE_DIR,
    GeminiGatewayConfig, McpSurface, OPENAI_HEALTH_FILE, OpenAiConfig, RouteSpec, ShutdownStep,
    TailscaleConfig, ZrokConfig,
};
use comgu_jobs::RuntimeConfig;
use comgu_profile::ProfileLease;
use comgu_provider_mocks::{
    DUMMY_OPENAI_API_KEY, DUMMY_TUNNEL_ID, DUMMY_ZROK_TOKEN, OpenAiControlMock, RESERVED_NAME,
    TailscaleMock, ZrokMock, shared_serve_config,
};
use comgu_tunnel::{
    LocalApiEndpoint, LocalListener, LocatedBinary, OpenAiApiKey, TailscaleRoute, TunnelId,
};
use gateway_support::*;
use serde_json::json;
use std::thread;
use std::time::{Duration, Instant};
use support::Scratch;

const TAILSCALE_HOST: &str = "node.fixture.ts.net";
const TAILSCALE_SHARED: &str = "https://node.fixture.ts.net/comgu";
const LOCAL_PORT: u16 = 43_827;
const PROOF_PATH: &str = "/.well-known/comgu-route-check/abcdefghijklmnopqrstuvwxyz012345";
const PROOF_RESPONSE: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopq";

fn mock_tunnel_client() -> LocatedBinary {
    let path = support::mock_tunnel_client_binary();
    LocatedBinary::new(path.to_string_lossy().into_owned()).unwrap()
}

#[test]
fn runtime_owns_connections_and_shuts_them_down_before_mcp() {
    let scratch = Scratch::new("runtime-connections");
    let profile = scratch.profile();
    let root = scratch.dir("project");
    scratch.file("project/a.txt", b"alpha\nbeta\n");

    let tailscale = TailscaleMock::start_tcp().unwrap();
    tailscale.set_serve_config(shared_serve_config(TAILSCALE_HOST, LOCAL_PORT));
    let zrok = ZrokMock::start().unwrap();
    zrok.set_proof(PROOF_PATH, PROOF_RESPONSE);
    let control = OpenAiControlMock::start_default().unwrap();

    let connections = ConnectionConfig::new()
        .with_tailscale(
            TailscaleConfig::new(
                LocalApiEndpoint::loopback_tcp(tailscale.addr()).unwrap(),
                TailscaleRoute::parse("comgu-root", TAILSCALE_SHARED, LOCAL_PORT).unwrap(),
                LocalListener::NoOwnerPortFree,
            )
            .with_watch_interval_ms(20),
        )
        .with_zrok(
            ZrokConfig::new(
                zrok.base_url(),
                DUMMY_ZROK_TOKEN,
                RESERVED_NAME,
                McpSurface::Core,
            )
            .with_proof(zrok.base_url(), PROOF_PATH, PROOF_RESPONSE),
        )
        .with_openai(
            OpenAiConfig::new(
                mock_tunnel_client(),
                TunnelId::parse(DUMMY_TUNNEL_ID).unwrap(),
                OpenAiApiKey::new(DUMMY_OPENAI_API_KEY).unwrap(),
                McpSurface::Core,
            )
            .with_extra_env(vec![(
                "COMGU_MOCK_CONTROL_URL".to_owned(),
                control.base_url(),
            )])
            .with_startup_timeout_ms(5_000)
            .with_watch_interval_ms(20),
        )
        .with_gateway(GeminiGatewayConfig::start(
            RouteSpec::Manual {
                issuer: MANUAL_ISSUER.to_owned(),
            },
            0,
        ));

    let lease = ProfileLease::try_acquire(&profile).unwrap();
    let mut settings = comgu_core_runtime::Settings::default();
    settings
        .approved_roots
        .push(comgu_core_runtime::ApprovedRoot {
            alias: "project".into(),
            path: root,
            chatgpt: false,
            gemini: "read".into(),
            gemini_command: false,
            gemini_command_identity: None,
            gemini_full_grant: None,
        });
    let config = CoreRuntimeConfig::new(&profile)
        .with_settings(settings)
        .with_runtime_config(
            RuntimeConfig::new(2)
                .with_poll_interval_ms(10)
                .with_shutdown_grace_ms(1_000),
        )
        .with_connections(connections);
    let runtime = CoreRuntime::start(config, lease).expect("runtime starts");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let state = runtime.connections();
        if state.openai == ConnectionStatus::running("openai tunnel connected") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "openai tunnel did not connect: {state:?}"
        );
        thread::sleep(Duration::from_millis(20));
    }
    let state = runtime.connections();
    assert_eq!(
        state.tailscale,
        ConnectionStatus::running("tailscale serve mapping matches")
    );
    assert_eq!(
        state.zrok,
        ConnectionStatus::running("zrok loopback proof matched; public route unverified")
    );
    assert_eq!(
        state.gateway,
        ConnectionStatus::running("gemini gateway listening")
    );
    assert_eq!(runtime.dispatch().connections(), state);
    assert_eq!(runtime.connections_handle().state(), state);
    assert!(runtime.gateway().is_some());
    let gateway_port = runtime.gateway_port().expect("gateway port");
    assert_ne!(gateway_port, 0);
    assert!(profile.join(OPENAI_HEALTH_FILE).is_file());
    assert!(
        profile
            .join(GATEWAY_STATE_DIR)
            .join("handshake-status.ndjson")
            .is_file()
    );

    let client = TestClient::new(gateway_port);
    let armed = runtime.gateway().unwrap().arm().unwrap();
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
    let init = client.mcp(Some(&tokens.access), &initialize_body(), &[]);
    assert_eq!(init.status, 200, "initialize: {}", init.text());
    assert_eq!(
        init.rpc()["result"]["serverInfo"]["name"],
        "chat-on-steroids-gemini"
    );
    let call = client.mcp(
        Some(&tokens.access),
        &call_body(json!(11), "read", json!({ "paths": ["/project/a.txt"] })),
        &[],
    );
    assert_eq!(call.status, 200, "read: {}", call.text());
    let rpc = call.rpc();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert!(
        rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("alpha")
    );

    let report = runtime.shutdown();
    assert_eq!(
        report.steps,
        [
            ShutdownStep::OpenAiTunnelStopped,
            ShutdownStep::ZrokStopped,
            ShutdownStep::TailscaleStopped,
            ShutdownStep::GatewayStopped,
            ShutdownStep::McpServerStopped,
            ShutdownStep::ExecStopped,
            ShutdownStep::JobsStopped,
            ShutdownStep::LeaseReleased,
        ]
    );
    assert!(report.completed());
    assert!(
        report.elapsed < Duration::from_secs(15),
        "{:?}",
        report.elapsed
    );
    assert!(zrok.reservations().is_empty());
    assert!(!profile.join(OPENAI_HEALTH_FILE).exists());
    assert!(ProfileLease::try_acquire(&profile).is_ok());
    let log_text = std::fs::read_to_string(profile.join("core.log")).unwrap();
    for event in [
        "core_started",
        "gateway_started",
        "tailscale_observed",
        "zrok_state",
        "openai_state",
        "connection_stopped",
        "core_stopped",
    ] {
        assert!(log_text.contains(event), "missing {event} in {log_text}");
    }
    for secret in [
        DUMMY_OPENAI_API_KEY,
        DUMMY_TUNNEL_ID,
        DUMMY_ZROK_TOKEN,
        PROOF_PATH,
        PROOF_RESPONSE,
        tokens.access.as_str(),
        tokens.refresh.as_str(),
        client_secret.as_str(),
        armed.pin.as_str(),
    ] {
        assert!(!log_text.contains(secret), "core.log leaked a secret");
    }
}
