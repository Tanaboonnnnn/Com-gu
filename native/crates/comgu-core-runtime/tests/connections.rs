#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_core_backend::NativeCoreBackend;
use comgu_core_runtime::{
    BoundedLog, ConnectionConfig, ConnectionManager, ConnectionState, ConnectionStatus,
    ConnectionsState, DEFAULT_LOG_LIMIT_BYTES, GATEWAY_STATE_DIR, GeminiGatewayConfig, McpSurface,
    OPENAI_HEALTH_FILE, OpenAiConfig, RouteSpec, ShutdownStep, TailscaleConfig, ZrokConfig,
};
use comgu_files::ApprovedRoots;
use comgu_mcp_server::{LiveContext, McpServer, McpServerConfig, RunningServer};
use comgu_provider_mocks::{
    DUMMY_OPENAI_API_KEY, DUMMY_TUNNEL_ID, DUMMY_ZROK_TOKEN, OpenAiControlMock, RESERVED_NAME,
    TailscaleMock, ZrokMock, private_shared_serve_config, shared_serve_config,
};
use comgu_tunnel::{
    LocalApiEndpoint, LocalListener, LocatedBinary, OpenAiApiKey, OpenAiHealthClient,
    TailscaleRoute, TunnelId,
};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use support::Scratch;

const TAILSCALE_HOST: &str = "node.fixture.ts.net";
const TAILSCALE_SHARED: &str = "https://node.fixture.ts.net/comgu";
const LOCAL_PORT: u16 = 43_827;
const PROOF_PATH: &str = "/.well-known/comgu-route-check/abcdefghijklmnopqrstuvwxyz012345";
const PROOF_RESPONSE: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopq";

fn start_server(scratch: &Scratch) -> (RunningServer, PathBuf) {
    let root = scratch.dir("project");
    scratch.file("project/a.txt", b"alpha\nbeta\n");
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

fn wait_for_state(
    manager: &ConnectionManager,
    predicate: impl Fn(ConnectionsState) -> bool,
) -> ConnectionsState {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let state = manager.state();
        if predicate(state) {
            return state;
        }
        assert!(
            Instant::now() < deadline,
            "connection state condition not reached: {state:?}"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn mock_tunnel_client() -> LocatedBinary {
    let path = support::mock_tunnel_client_binary();
    LocatedBinary::new(path.to_string_lossy().into_owned()).unwrap()
}

#[test]
fn mock_tunnel_client_locator_finds_both_cargo_layouts() {
    let name = support::mock_tunnel_client_name();

    let deps = Scratch::new("locator-deps");
    let exe = deps.path.join("debug/deps/connections-hash");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"").unwrap();
    let direct = deps.path.join("debug").join(name);
    std::fs::write(&direct, b"").unwrap();
    assert_eq!(support::find_mock_tunnel_client(&exe).unwrap(), direct);

    let out = Scratch::new("locator-out");
    let exe = out
        .path
        .join("debug/build/comgu-core-runtime/hash/deps/connections-hash");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"").unwrap();
    let binary = out
        .path
        .join("debug/build/comgu-provider-mocks/hash2/out")
        .join(name);
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(&binary, b"").unwrap();
    assert_eq!(support::find_mock_tunnel_client(&exe).unwrap(), binary);

    let build = Scratch::new("locator-build");
    let exe = build
        .path
        .join("debug/build/comgu-core-runtime/hash3/connections-hash");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"").unwrap();
    let binary = build
        .path
        .join("debug/build/comgu-provider-mocks/hash4")
        .join(name);
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(&binary, b"").unwrap();
    assert_eq!(support::find_mock_tunnel_client(&exe).unwrap(), binary);

    let missing = Scratch::new("locator-missing");
    let exe = missing.path.join("debug/deps/connections-hash");
    let searched = support::find_mock_tunnel_client(&exe).unwrap_err();
    assert!(!searched.is_empty());
}

fn openai_config(control: &OpenAiControlMock) -> OpenAiConfig {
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
    .with_watch_interval_ms(20)
}

fn tailscale_config(mock: &TailscaleMock) -> TailscaleConfig {
    let route = TailscaleRoute::parse("comgu-root", TAILSCALE_SHARED, LOCAL_PORT).unwrap();
    let endpoint = LocalApiEndpoint::loopback_tcp(mock.addr()).unwrap();
    TailscaleConfig::new(endpoint, route, LocalListener::NoOwnerPortFree).with_watch_interval_ms(20)
}

fn zrok_config(mock: &ZrokMock) -> ZrokConfig {
    ZrokConfig::new(
        mock.base_url(),
        DUMMY_ZROK_TOKEN,
        RESERVED_NAME,
        McpSurface::Core,
    )
    .with_proof(mock.base_url(), PROOF_PATH, PROOF_RESPONSE)
}

#[test]
fn unconfigured_connections_report_not_configured_and_stop_nothing() {
    let scratch = Scratch::new("conn-unconfigured");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let mut manager = ConnectionManager::start(ConnectionConfig::new(), &profile, &server, &log);
    assert_eq!(manager.state(), ConnectionsState::all_not_configured());
    assert!(manager.gateway().is_none());
    assert!(manager.gateway_port().is_none());
    assert!(manager.shutdown().is_empty());
    assert_eq!(manager.state(), ConnectionsState::all_not_configured());
    assert!(manager.shutdown().is_empty());
}

#[test]
fn tailscale_provider_tracks_serve_mapping_and_stops() {
    let scratch = Scratch::new("conn-tailscale");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let mock = TailscaleMock::start_tcp().unwrap();
    mock.set_serve_config(shared_serve_config(TAILSCALE_HOST, LOCAL_PORT));
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_tailscale(tailscale_config(&mock)),
        &profile,
        &server,
        &log,
    );
    let state = manager.state();
    assert_eq!(
        state.tailscale,
        ConnectionStatus::running("tailscale serve mapping matches")
    );
    assert_eq!(state.zrok.state, ConnectionState::NotConfigured);
    assert_eq!(state.openai.state, ConnectionState::NotConfigured);
    assert_eq!(state.gateway.state, ConnectionState::NotConfigured);

    mock.set_serve_config(private_shared_serve_config(TAILSCALE_HOST, LOCAL_PORT));
    let state = wait_for_state(&manager, |state| {
        state.tailscale.state == ConnectionState::Refused
    });
    assert_eq!(
        state.tailscale.reason,
        "tailscale serve conflict: private mapping"
    );

    mock.set_serve_config(shared_serve_config(TAILSCALE_HOST, LOCAL_PORT));
    let state = wait_for_state(&manager, |state| {
        state.tailscale.state == ConnectionState::Running
    });
    assert_eq!(state.tailscale.reason, "tailscale serve mapping matches");

    let steps = manager.shutdown();
    assert_eq!(steps, vec![ShutdownStep::TailscaleStopped]);
    assert_eq!(
        manager.state().tailscale,
        ConnectionStatus::stopped("tailscale provider stopped")
    );
    let log_text = std::fs::read_to_string(profile.join("core.log")).unwrap();
    assert!(log_text.contains("tailscale_observed"), "{log_text}");
    assert!(log_text.contains("connection_stopped"), "{log_text}");
}

#[test]
fn zrok_provider_reserves_shares_proves_and_releases() {
    let scratch = Scratch::new("conn-zrok");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let mock = ZrokMock::start().unwrap();
    mock.set_proof(PROOF_PATH, PROOF_RESPONSE);
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_zrok(zrok_config(&mock)),
        &profile,
        &server,
        &log,
    );
    assert_eq!(
        manager.state().zrok,
        ConnectionStatus::running("zrok route proven")
    );
    assert_eq!(mock.reservations(), vec![RESERVED_NAME.to_owned()]);
    let requests = mock.requests();
    assert!(requests.iter().any(|line| line == "POST /v2/reserve"));
    assert!(requests.iter().any(|line| line == "POST /v2/share"));
    assert!(
        requests
            .iter()
            .any(|line| line == &format!("GET {PROOF_PATH}"))
    );
    assert!(
        !requests
            .iter()
            .any(|line| line.contains("secret-route-token") || line.contains(DUMMY_ZROK_TOKEN))
    );

    let steps = manager.shutdown();
    assert_eq!(steps, vec![ShutdownStep::ZrokStopped]);
    assert_eq!(
        manager.state().zrok,
        ConnectionStatus::stopped("zrok route stopped")
    );
    assert!(mock.reservations().is_empty());
    let requests = mock.requests();
    assert!(
        requests
            .iter()
            .any(|line| line.starts_with("DELETE /v2/share/"))
    );
    assert!(
        requests
            .iter()
            .any(|line| line == &format!("DELETE /v2/reserve/{RESERVED_NAME}"))
    );
}

#[test]
fn zrok_provider_refuses_unproven_routes_and_leaves_nothing() {
    let scratch = Scratch::new("conn-zrok-refused");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);

    let mock = ZrokMock::start().unwrap();
    mock.set_proof(PROOF_PATH, &"B".repeat(43));
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_zrok(zrok_config(&mock)),
        &profile,
        &server,
        &log,
    );
    assert_eq!(
        manager.state().zrok,
        ConnectionStatus::refused("zrok proof wrong target")
    );
    assert!(mock.reservations().is_empty());
    assert!(manager.shutdown().is_empty());

    let mock = ZrokMock::start().unwrap();
    mock.set_proof_interstitial(PROOF_PATH);
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_zrok(zrok_config(&mock)),
        &profile,
        &server,
        &log,
    );
    assert_eq!(
        manager.state().zrok,
        ConnectionStatus::refused("zrok proof interstitial")
    );
    assert!(mock.reservations().is_empty());
    assert!(manager.shutdown().is_empty());

    let mock = ZrokMock::start().unwrap();
    let config = ZrokConfig::new(
        mock.base_url(),
        DUMMY_ZROK_TOKEN,
        RESERVED_NAME,
        McpSurface::Core,
    );
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_zrok(config),
        &profile,
        &server,
        &log,
    );
    assert_eq!(
        manager.state().zrok,
        ConnectionStatus::refused("zrok proof refused")
    );
    assert!(mock.reservations().is_empty());
    assert!(manager.shutdown().is_empty());
}

#[test]
fn openai_provider_supervises_child_and_stops_without_orphans() {
    let scratch = Scratch::new("conn-openai");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let control = OpenAiControlMock::start_default().unwrap();
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_openai(openai_config(&control)),
        &profile,
        &server,
        &log,
    );
    let state = wait_for_state(&manager, |state| {
        state.openai == ConnectionStatus::running("openai tunnel connected")
    });
    assert_eq!(state.openai.reason, "openai tunnel connected");
    assert!(control.registered());
    let health_file = profile.join(OPENAI_HEALTH_FILE);
    assert!(health_file.is_file());
    let client = OpenAiHealthClient::from_url_file(health_file.to_str().unwrap()).unwrap();
    assert!(client.readyz());
    let health_text = std::fs::read_to_string(&health_file).unwrap();
    assert!(health_text.trim().starts_with("http://127.0.0.1:"));
    assert!(!health_text.contains(DUMMY_OPENAI_API_KEY));
    assert!(!health_text.contains(DUMMY_TUNNEL_ID));

    control
        .push_log_line(r#"{"level":"ERROR","msg":"invalid_api_key","error":"401 Unauthorized"}"#);
    let state = wait_for_state(&manager, |state| {
        state.openai == ConnectionStatus::refused("openai tunnel auth failed")
    });
    assert_eq!(state.openai.reason, "openai tunnel auth failed");
    let deadline = Instant::now() + Duration::from_secs(5);
    while health_file.exists() || client.readyz() {
        assert!(Instant::now() < deadline, "tunnel child still running");
        thread::sleep(Duration::from_millis(20));
    }

    let steps = manager.shutdown();
    assert_eq!(steps, vec![ShutdownStep::OpenAiTunnelStopped]);
    assert_eq!(
        manager.state().openai,
        ConnectionStatus::stopped("openai tunnel stopped")
    );
    let log_text = std::fs::read_to_string(profile.join("core.log")).unwrap();
    assert!(log_text.contains("openai_state"), "{log_text}");
    for secret in [DUMMY_OPENAI_API_KEY, DUMMY_TUNNEL_ID] {
        assert!(!log_text.contains(secret), "core.log leaked {secret}");
    }
}

#[test]
fn openai_provider_refuses_auth_failure_at_startup() {
    let scratch = Scratch::new("conn-openai-auth-start");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let control = OpenAiControlMock::start_default().unwrap();
    control.set_auth_ok(false);
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_openai(openai_config(&control)),
        &profile,
        &server,
        &log,
    );
    let state = wait_for_state(&manager, |state| {
        state.openai == ConnectionStatus::refused("openai tunnel auth failed")
    });
    assert_eq!(state.openai.reason, "openai tunnel auth failed");
    assert!(!control.registered());
    let deadline = Instant::now() + Duration::from_secs(5);
    while profile.join(OPENAI_HEALTH_FILE).exists() {
        assert!(Instant::now() < deadline, "health file not removed");
        thread::sleep(Duration::from_millis(20));
    }
    assert!(manager.shutdown().is_empty());
}

#[test]
fn openai_provider_refuses_missing_binary() {
    let scratch = Scratch::new("conn-openai-missing");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let config = OpenAiConfig::new(
        LocatedBinary::new("Z:\\definitely-missing\\tunnel-client.exe").unwrap(),
        TunnelId::parse(DUMMY_TUNNEL_ID).unwrap(),
        OpenAiApiKey::new(DUMMY_OPENAI_API_KEY).unwrap(),
        McpSurface::Core,
    )
    .with_startup_timeout_ms(500);
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_openai(config),
        &profile,
        &server,
        &log,
    );
    assert_eq!(
        manager.state().openai,
        ConnectionStatus::refused("openai tunnel client could not start")
    );
    assert!(!profile.join(OPENAI_HEALTH_FILE).exists());
    assert!(manager.shutdown().is_empty());
}

#[test]
fn gateway_refuses_restore_without_saved_route() {
    let scratch = Scratch::new("conn-gateway-restore");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_gateway(GeminiGatewayConfig::restore(0)),
        &profile,
        &server,
        &log,
    );
    assert_eq!(
        manager.state().gateway,
        ConnectionStatus::refused("gemini route is not configured")
    );
    assert!(manager.gateway().is_none());
    assert!(manager.gateway_port().is_none());
    assert!(manager.shutdown().is_empty());
    let log_text = std::fs::read_to_string(profile.join("core.log")).unwrap();
    assert!(log_text.contains("gateway_refused"), "{log_text}");
}

#[test]
fn all_components_stop_in_reverse_order_and_leave_nothing() {
    let scratch = Scratch::new("conn-reverse");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let tailscale = TailscaleMock::start_tcp().unwrap();
    tailscale.set_serve_config(shared_serve_config(TAILSCALE_HOST, LOCAL_PORT));
    let zrok = ZrokMock::start().unwrap();
    zrok.set_proof(PROOF_PATH, PROOF_RESPONSE);
    let control = OpenAiControlMock::start_default().unwrap();
    let gateway = GeminiGatewayConfig::start(
        RouteSpec::Manual {
            issuer: "https://bridge.example.test".to_owned(),
        },
        0,
    );
    let config = ConnectionConfig::new()
        .with_tailscale(tailscale_config(&tailscale))
        .with_zrok(zrok_config(&zrok))
        .with_openai(openai_config(&control))
        .with_gateway(gateway);
    let mut manager = ConnectionManager::start(config, &profile, &server, &log);
    let state = wait_for_state(&manager, |state| {
        state.openai == ConnectionStatus::running("openai tunnel connected")
    });
    assert_eq!(
        state.tailscale,
        ConnectionStatus::running("tailscale serve mapping matches")
    );
    assert_eq!(state.zrok, ConnectionStatus::running("zrok route proven"));
    assert_eq!(
        state.gateway,
        ConnectionStatus::running("gemini gateway listening")
    );
    let gateway_port = manager.gateway_port().expect("gateway port");
    assert_ne!(gateway_port, 0);
    assert!(manager.gateway().is_some());
    assert!(
        profile
            .join(GATEWAY_STATE_DIR)
            .join("handshake-status.ndjson")
            .is_file()
    );

    let steps = manager.shutdown();
    assert_eq!(
        steps,
        vec![
            ShutdownStep::OpenAiTunnelStopped,
            ShutdownStep::ZrokStopped,
            ShutdownStep::TailscaleStopped,
            ShutdownStep::GatewayStopped,
        ]
    );
    let state = manager.state();
    assert_eq!(state.openai.state, ConnectionState::Stopped);
    assert_eq!(state.zrok.state, ConnectionState::Stopped);
    assert_eq!(state.tailscale.state, ConnectionState::Stopped);
    assert_eq!(state.gateway.state, ConnectionState::Stopped);
    assert!(zrok.reservations().is_empty());
    assert!(!profile.join(OPENAI_HEALTH_FILE).exists());
    assert!(
        TcpStream::connect_timeout(
            &format!("127.0.0.1:{gateway_port}").parse().unwrap(),
            Duration::from_millis(500)
        )
        .is_err()
    );
    let log_text = std::fs::read_to_string(profile.join("core.log")).unwrap();
    for event in [
        "gateway_started",
        "tailscale_observed",
        "zrok_state",
        "openai_state",
        "connection_stopped",
    ] {
        assert!(log_text.contains(event), "missing {event} in {log_text}");
    }
    for secret in [
        DUMMY_OPENAI_API_KEY,
        DUMMY_TUNNEL_ID,
        DUMMY_ZROK_TOKEN,
        PROOF_PATH,
        PROOF_RESPONSE,
    ] {
        assert!(!log_text.contains(secret), "core.log leaked {secret}");
    }
    let handshake = std::fs::read_to_string(
        profile
            .join(GATEWAY_STATE_DIR)
            .join("handshake-status.ndjson"),
    )
    .unwrap();
    assert!(handshake.len() <= 16 * 1024);
    assert!(handshake.contains("startup"), "{handshake}");
}
