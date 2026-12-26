#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_core_backend::NativeCoreBackend;
use comgu_core_runtime::{
    BoundedLog, ConnectionConfig, ConnectionManager, ConnectionState, ConnectionStatus,
    ConnectionsState, DEFAULT_LOG_LIMIT_BYTES, GATEWAY_STATE_DIR, GeminiGatewayConfig, McpSurface,
    OPENAI_DESKTOP_HEALTH_FILE, OPENAI_HEALTH_FILE, OpenAiConfig, RouteSpec, ShutdownStep,
    TailscaleConfig, ZrokConfig,
};
use comgu_files::ApprovedRoots;
use comgu_mcp_server::{
    BoxFuture, DesktopBackend, DesktopToolCall, LiveContext, McpServer, McpServerConfig,
    RunningServer, ToolOutcome,
};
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

struct SyntheticDesktop;
impl DesktopBackend for SyntheticDesktop {
    fn call<'a>(&'a self, _call: DesktopToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
        Box::pin(async { ToolOutcome::text("synthetic desktop") })
    }
}

fn start_server(scratch: &Scratch) -> (RunningServer, PathBuf) {
    start_server_with_desktop(scratch, false)
}

fn start_server_with_desktop(scratch: &Scratch, desktop: bool) -> (RunningServer, PathBuf) {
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
    let capabilities = if desktop {
        comgu_core_runtime::desktop_capabilities()
    } else {
        comgu_core_runtime::core_capabilities()
    };
    let server = McpServer::new(config, move || LiveContext { capabilities }, backend);
    let server = if desktop {
        server.with_desktop_backend(SyntheticDesktop)
    } else {
        server
    };
    (server.start().unwrap(), root)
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
    openai_surface_config(control, DUMMY_TUNNEL_ID, McpSurface::Core)
}

fn openai_surface_config(
    control: &OpenAiControlMock,
    id: &str,
    surface: McpSurface,
) -> OpenAiConfig {
    OpenAiConfig::new(
        mock_tunnel_client(),
        TunnelId::parse(id).unwrap(),
        OpenAiApiKey::new(DUMMY_OPENAI_API_KEY).unwrap(),
        surface,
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
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new(),
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
        &profile,
        &server,
        &log,
    );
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
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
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
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
        &profile,
        &server,
        &log,
    );
    assert_eq!(
        manager.state().zrok,
        ConnectionStatus::running("zrok loopback proof matched; public route unverified")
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
fn zrok_provider_reports_unconfirmed_cleanup_without_releasing_active_share() {
    for (refuse_stop, refuse_release, reason) in [
        (true, false, "zrok share stop unconfirmed"),
        (false, true, "zrok reservation release unconfirmed"),
    ] {
        let scratch = Scratch::new("conn-zrok-cleanup-failure");
        let profile = scratch.profile();
        let (server, _root) = start_server(&scratch);
        let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
        let mock = ZrokMock::start().unwrap();
        mock.set_proof(PROOF_PATH, PROOF_RESPONSE);
        let mut manager = ConnectionManager::start(
            ConnectionConfig::new().with_zrok(zrok_config(&mock)),
            None,
            &profile,
            &server,
            &log,
        );
        assert_eq!(
            manager.state().zrok,
            ConnectionStatus::running("zrok loopback proof matched; public route unverified")
        );
        mock.refuse_cleanup(refuse_stop, refuse_release);
        assert_eq!(
            manager.shutdown(),
            vec![ShutdownStep::ZrokCleanupUnconfirmed]
        );
        assert_eq!(manager.state().zrok, ConnectionStatus::refused(reason));
        assert!(manager.shutdown().is_empty());
        let requests = mock.requests();
        assert_eq!(
            requests
                .iter()
                .filter(|line| line.starts_with("DELETE /v2/share/"))
                .count(),
            1
        );
        assert_eq!(
            requests
                .iter()
                .filter(|line| line.starts_with("DELETE /v2/reserve/"))
                .count(),
            usize::from(!refuse_stop)
        );
        assert_eq!(mock.reservations().len(), 1);
        let text = std::fs::read_to_string(profile.join("core.log")).unwrap();
        assert!(text.contains(reason));
        assert!(text.contains("connection_cleanup_unconfirmed"));
        assert!(!text.contains("connection_stopped"));
        assert!(!text.contains(DUMMY_ZROK_TOKEN));
    }
}

#[test]
fn zrok_startup_rollback_is_not_claimed_complete_when_cleanup_fails() {
    let scratch = Scratch::new("conn-zrok-startup-cleanup");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let mock = ZrokMock::start().unwrap();
    mock.set_proof(PROOF_PATH, &"B".repeat(43));
    mock.refuse_cleanup(true, false);
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_zrok(zrok_config(&mock)),
        None,
        &profile,
        &server,
        &log,
    );
    assert_eq!(
        manager.state().zrok,
        ConnectionStatus::refused("zrok share stop unconfirmed")
    );
    assert_eq!(
        manager.shutdown(),
        vec![ShutdownStep::ZrokCleanupUnconfirmed]
    );
    assert!(manager.shutdown().is_empty());
    assert_eq!(mock.reservations().len(), 1);
    assert!(
        !mock
            .requests()
            .iter()
            .any(|line| line.starts_with("DELETE /v2/reserve/"))
    );
}

#[cfg(unix)]
#[test]
fn zrok_cleanup_failure_does_not_skip_core_shutdown_or_claim_completion() {
    let scratch = Scratch::new("conn-zrok-runtime-cleanup");
    let profile = scratch.profile();
    let mock = ZrokMock::start().unwrap();
    mock.set_proof(PROOF_PATH, PROOF_RESPONSE);
    let lease = comgu_profile::ProfileLease::try_acquire(&profile).unwrap();
    let config = comgu_core_runtime::CoreRuntimeConfig::new(&profile)
        .with_connections(ConnectionConfig::new().with_zrok(zrok_config(&mock)));
    let runtime = comgu_core_runtime::CoreRuntime::start(config, lease).unwrap();
    assert_eq!(
        runtime.connections().zrok,
        ConnectionStatus::running("zrok loopback proof matched; public route unverified")
    );
    mock.refuse_cleanup(true, false);
    let report = runtime.shutdown();
    assert_eq!(
        report.steps,
        [
            ShutdownStep::ZrokCleanupUnconfirmed,
            ShutdownStep::McpServerStopped,
            ShutdownStep::ExecStopped,
            ShutdownStep::JobsStopped,
            ShutdownStep::LeaseReleased,
        ]
    );
    assert!(!report.completed());
    assert!(comgu_profile::ProfileLease::try_acquire(&profile).is_ok());
}

/// The production Windows Core requires an admitted held Windows owner, not
/// the generic Unix lease constructor. Use the actual loopback provider and
/// listener on a private disposable profile, plus the separate report
/// contract. This does not attest full Windows owner-Core lease shutdown.
#[cfg(windows)]
#[test]
fn zrok_cleanup_failure_reports_unconfirmed_and_listener_can_stop_on_windows() {
    let scratch = Scratch::new("conn-zrok-windows-cleanup");
    let profile = scratch.profile();
    assert!(matches!(
        comgu_profile::ProfileLease::try_acquire(&profile),
        Err(comgu_profile::LeaseError::Unsupported)
    ));
    let (server, _root) = start_server(&scratch);
    let port = server.port();
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let mock = ZrokMock::start().unwrap();
    mock.set_proof(PROOF_PATH, PROOF_RESPONSE);
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_zrok(zrok_config(&mock)),
        None,
        &profile,
        &server,
        &log,
    );
    assert_eq!(
        manager.state().zrok,
        ConnectionStatus::running("zrok loopback proof matched; public route unverified")
    );
    mock.refuse_cleanup(true, false);
    let steps = manager.shutdown();
    assert_eq!(steps, vec![ShutdownStep::ZrokCleanupUnconfirmed]);
    assert_eq!(mock.reservations(), vec![RESERVED_NAME.to_owned()]);
    assert!(
        !mock
            .requests()
            .iter()
            .any(|line| line.starts_with("DELETE /v2/reserve/"))
    );
    // Actual listener stop is independent of the external cleanup verdict.
    server.stop();
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    // This is explicitly a pure report predicate, not evidence that a
    // Windows Core with an actual admitted owner performed these steps.
    let mut hypothetical_steps = steps;
    hypothetical_steps.extend([
        ShutdownStep::McpServerStopped,
        ShutdownStep::ExecStopped,
        ShutdownStep::JobsStopped,
        ShutdownStep::LeaseReleased,
    ]);
    let hypothetical = comgu_core_runtime::ShutdownReport {
        steps: hypothetical_steps,
        elapsed: Duration::ZERO,
    };
    assert!(!hypothetical.completed());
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
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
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
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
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
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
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
fn local_readyz_without_a_control_plane_poll_does_not_publish_connected() {
    let scratch = Scratch::new("conn-openai-no-poll");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    // The local child is ready and registered, but no poll has succeeded.
    let control = OpenAiControlMock::start_default().unwrap();
    control.set_poll_ok(false);
    let config = openai_config(&control);
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_openai(config),
        None,
        &profile,
        &server,
        &log,
    );
    let client =
        OpenAiHealthClient::from_url_file(profile.join(OPENAI_HEALTH_FILE).to_str().unwrap())
            .unwrap();
    assert!(client.readyz());
    assert_eq!(client.poll_health().unwrap().last_success_ms, None);
    assert_eq!(
        manager.state().openai,
        ConnectionStatus::refused("awaiting verified openai control-plane poll")
    );
    assert!(control.registered());
    assert!(control.poll_errors() > 0);
    let events = std::fs::read_to_string(profile.join("core.log")).unwrap();
    assert!(!events.contains("openai tunnel connected"));
    // Retain the child; it can recover without another start or registration.
    control.set_poll_ok(true);
    wait_for_state(&manager, |s| {
        s.openai == ConnectionStatus::running("openai tunnel connected")
    });
    assert!(control.last_success_ms() > 0);
    assert_eq!(manager.shutdown(), vec![ShutdownStep::OpenAiTunnelStopped]);
}

#[test]
fn openai_tunnel_confirms_connected_with_large_metrics_body() {
    let scratch = Scratch::new("conn-openai-large-metrics");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    // The real tunnel-client serves a /metrics body past 128 KiB; the core
    // must still read the poll timestamp and publish the connected state.
    let control = OpenAiControlMock::start_default().unwrap();
    control.set_metrics_padding_bytes(140 * 1024);
    let config = openai_config(&control);
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_openai(config),
        None,
        &profile,
        &server,
        &log,
    );
    let state = wait_for_state(&manager, |s| {
        s.openai == ConnectionStatus::running("openai tunnel connected")
    });
    assert_eq!(state.openai.reason, "openai tunnel connected");
    assert_eq!(manager.shutdown(), vec![ShutdownStep::OpenAiTunnelStopped]);
}

fn register_count(control: &OpenAiControlMock) -> usize {
    control
        .requests()
        .iter()
        .filter(|request| request.as_str() == "POST /v1/register")
        .count()
}

fn mock_exit(client: &OpenAiHealthClient, path: &str) {
    let reply =
        comgu_provider_mocks::http::request(&client.base_url(), "POST", path, &[], None).unwrap();
    assert_eq!(reply.status, 200);
}

#[test]
fn openai_provider_reconnects_once_after_clean_exit() {
    let scratch = Scratch::new("conn-openai-clean-restart");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let control = OpenAiControlMock::start_default().unwrap();
    // Hold only the replacement *mock* before it binds or writes its health
    // URL. WSAECONNREFUSED can take the entire real two-second backoff to
    // observe; the test must not confuse a new generation's file with a
    // stale old file, nor delay the production reconnect.
    let gate = scratch.file("health-start", b"open");
    let waiting = gate.with_extension("waiting");
    let config = openai_config(&control)
        .with_extra_env(vec![
            ("COMGU_MOCK_CONTROL_URL".into(), control.base_url()),
            (
                "COMGU_MOCK_HEALTH_START_GATE".into(),
                gate.to_str().unwrap().into(),
            ),
        ])
        .with_startup_timeout_ms(15_000);
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_openai(config),
        None,
        &profile,
        &server,
        &log,
    );
    wait_for_state(&manager, |state| {
        state.openai == ConnectionStatus::running("openai tunnel connected")
    });
    let path = profile.join(OPENAI_HEALTH_FILE);
    let original = OpenAiHealthClient::from_url_file(path.to_str().unwrap()).unwrap();
    assert_eq!(register_count(&control), 1);
    std::fs::remove_file(&gate).unwrap();
    assert!(!waiting.try_exists().unwrap());
    mock_exit(&original, "/__mock/exit");
    wait_for_state(&manager, |state| {
        state.openai == ConnectionStatus::refused("openai tunnel reconnect pending")
    });
    assert!(!path.try_exists().unwrap());
    assert_eq!(register_count(&control), 1);
    // Wait for actual replacement startup, not a guessed sleep. Its
    // mock-only gate guarantees both old health file absence and old
    // socket closure remain observable even after the real backoff expires.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !waiting.try_exists().unwrap() {
        assert!(
            Instant::now() < deadline,
            "replacement never reached health gate"
        );
        thread::sleep(Duration::from_millis(20));
    }
    assert!(original.endpoint_closed());
    assert!(!original.readyz());
    assert!(!path.try_exists().unwrap());
    assert_eq!(register_count(&control), 1);
    std::fs::write(&gate, b"open").unwrap();
    wait_for_state(&manager, |state| {
        state.openai == ConnectionStatus::running("openai tunnel connected")
    });
    assert_eq!(register_count(&control), 2);
    let replacement = OpenAiHealthClient::from_url_file(path.to_str().unwrap()).unwrap();
    assert!(replacement.readyz());

    // A second clean exit is not retried again.
    mock_exit(&replacement, "/__mock/exit");
    wait_for_state(&manager, |state| {
        state.openai == ConnectionStatus::refused("openai tunnel client exited")
    });
    assert_eq!(register_count(&control), 2);
    assert_eq!(manager.shutdown(), vec![ShutdownStep::OpenAiTunnelStopped]);
    assert!(!path.try_exists().unwrap());
}

#[test]
fn openai_provider_shutdown_interrupts_reconnect_backoff() {
    let scratch = Scratch::new("conn-openai-cancel-restart");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let control = OpenAiControlMock::start_default().unwrap();
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new().with_openai(openai_config(&control)),
        None,
        &profile,
        &server,
        &log,
    );
    wait_for_state(&manager, |state| {
        state.openai == ConnectionStatus::running("openai tunnel connected")
    });
    let path = profile.join(OPENAI_HEALTH_FILE);
    let original = OpenAiHealthClient::from_url_file(path.to_str().unwrap()).unwrap();
    mock_exit(&original, "/__mock/exit");
    wait_for_state(&manager, |state| {
        state.openai == ConnectionStatus::refused("openai tunnel reconnect pending")
    });
    let before = Instant::now();
    assert_eq!(manager.shutdown(), vec![ShutdownStep::OpenAiTunnelStopped]);
    assert!(before.elapsed() < Duration::from_millis(1_500));
    assert_eq!(register_count(&control), 1);
    assert!(!path.exists());
}

#[test]
fn openai_provider_does_not_retry_unproven_crash_or_failed_health() {
    for (event, reason) in [
        ("/__mock/crash", "openai tunnel client exited"),
        ("/__mock/unready", "openai tunnel stopped responding"),
    ] {
        let scratch = Scratch::new("conn-openai-uncertain");
        let profile = scratch.profile();
        let (server, _root) = start_server(&scratch);
        let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
        let control = OpenAiControlMock::start_default().unwrap();
        let mut manager = ConnectionManager::start(
            ConnectionConfig::new().with_openai(openai_config(&control)),
            None,
            &profile,
            &server,
            &log,
        );
        wait_for_state(&manager, |state| {
            state.openai == ConnectionStatus::running("openai tunnel connected")
        });
        let path = profile.join(OPENAI_HEALTH_FILE);
        let original = OpenAiHealthClient::from_url_file(path.to_str().unwrap()).unwrap();
        mock_exit(&original, event);
        wait_for_state(&manager, |state| {
            state.openai == ConnectionStatus::refused(reason)
                // If it stopped mid-tick, failed health may be observed before
                // the OS reports exit. Either diagnosis must stay refused.
                || (event == "/__mock/crash"
                    && state.openai == ConnectionStatus::refused("openai tunnel stopped responding"))
        });
        assert_eq!(manager.shutdown(), vec![ShutdownStep::OpenAiTunnelStopped]);
        assert!(!path.exists());
        assert_eq!(register_count(&control), 1);
    }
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
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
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
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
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
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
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
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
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
    let mut manager = ConnectionManager::start(
        config,
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
        &profile,
        &server,
        &log,
    );
    let state = wait_for_state(&manager, |state| {
        state.openai == ConnectionStatus::running("openai tunnel connected")
    });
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

#[test]
fn direct_gemini_tunnel_publication_refuses_before_provider_side_effects() {
    let scratch = Scratch::new("raw-gemini-publication");
    let profile = scratch.profile();
    let (server, _) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let control = OpenAiControlMock::start_default().unwrap();
    let mut openai = openai_config(&control);
    openai.surface = McpSurface::Gemini;
    let zrok = ZrokMock::start().unwrap();
    zrok.set_proof(PROOF_PATH, PROOF_RESPONSE);
    let config = ConnectionConfig::new().with_openai(openai).with_zrok(
        ZrokConfig::new(
            zrok.base_url(),
            DUMMY_ZROK_TOKEN,
            RESERVED_NAME,
            McpSurface::Gemini,
        )
        .with_proof(zrok.base_url(), PROOF_PATH, PROOF_RESPONSE),
    );
    let mut manager = ConnectionManager::start(config, None, &profile, &server, &log);
    assert_eq!(
        manager.state().openai,
        ConnectionStatus::refused("openai raw gemini requires oauth gateway")
    );
    assert_eq!(
        manager.state().zrok,
        ConnectionStatus::refused("zrok raw gemini requires oauth gateway")
    );
    assert!(control.requests().is_empty());
    assert!(zrok.requests().is_empty());
    assert!(zrok.reservations().is_empty());
    assert!(!profile.join(OPENAI_HEALTH_FILE).exists());
    assert!(manager.shutdown().is_empty());
}

const DESKTOP_TUNNEL_ID: &str = "tunnel_abcdef0123456789abcdef0123456789";

#[test]
fn openai_desktop_worker_has_distinct_health_status_and_failure_isolation() {
    let scratch = Scratch::new("conn-openai-desktop-pair");
    let profile = scratch.profile();
    let (server, _root) = start_server_with_desktop(&scratch, true);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let core = OpenAiControlMock::start_default().unwrap();
    let desktop = OpenAiControlMock::start(DUMMY_OPENAI_API_KEY, DESKTOP_TUNNEL_ID).unwrap();
    let mut manager = ConnectionManager::start(
        ConnectionConfig::new()
            .with_openai(openai_config(&core))
            .with_openai_desktop(openai_surface_config(
                &desktop,
                DESKTOP_TUNNEL_ID,
                McpSurface::Desktop,
            )),
        None,
        &profile,
        &server,
        &log,
    );
    wait_for_state(&manager, |s| {
        s.openai.state == ConnectionState::Running
            && s.openai_desktop.state == ConnectionState::Running
    });
    assert!(core.registered() && desktop.registered());
    assert_eq!(register_count(&core), 1);
    assert_eq!(register_count(&desktop), 1);
    let core_file = profile.join(OPENAI_HEALTH_FILE);
    let desktop_file = profile.join(OPENAI_DESKTOP_HEALTH_FILE);
    assert_ne!(
        std::fs::read_to_string(&core_file).unwrap(),
        std::fs::read_to_string(&desktop_file).unwrap()
    );
    let core_health = OpenAiHealthClient::from_url_file(core_file.to_str().unwrap()).unwrap();
    assert!(core_health.readyz());
    desktop
        .push_log_line(r#"{"level":"ERROR","msg":"invalid_api_key","error":"401 Unauthorized"}"#);
    wait_for_state(&manager, |s| {
        s.openai_desktop == ConnectionStatus::refused("openai tunnel auth failed")
    });
    assert_eq!(manager.state().openai.state, ConnectionState::Running);
    assert!(core_health.readyz());
    assert_eq!(register_count(&core), 1);
    assert_eq!(
        manager.shutdown(),
        vec![
            ShutdownStep::OpenAiDesktopTunnelStopped,
            ShutdownStep::OpenAiTunnelStopped
        ]
    );
    assert!(!core_file.exists());
    assert!(!desktop_file.exists());
}

#[test]
fn openai_desktop_worker_refuses_shared_id_and_missing_desktop_grants() {
    for (duplicate, desktop_enabled) in [(true, true), (false, false)] {
        let scratch = Scratch::new("conn-openai-desktop-refused");
        let profile = scratch.profile();
        let (server, _root) = start_server_with_desktop(&scratch, desktop_enabled);
        let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
        let core = OpenAiControlMock::start_default().unwrap();
        let id = if duplicate {
            DUMMY_TUNNEL_ID
        } else {
            DESKTOP_TUNNEL_ID
        };
        let desktop = OpenAiControlMock::start(DUMMY_OPENAI_API_KEY, id).unwrap();
        let mut manager = ConnectionManager::start(
            ConnectionConfig::new()
                .with_openai(openai_config(&core))
                .with_openai_desktop(openai_surface_config(&desktop, id, McpSurface::Desktop)),
            None,
            &profile,
            &server,
            &log,
        );
        wait_for_state(&manager, |s| s.openai.state == ConnectionState::Running);
        assert_eq!(
            manager.state().openai_desktop,
            ConnectionStatus::refused(if duplicate {
                "openai desktop requires a distinct tunnel id"
            } else {
                "openai desktop backend or owner grants unavailable"
            })
        );
        assert!(!desktop.registered());
        assert!(!profile.join(OPENAI_DESKTOP_HEALTH_FILE).exists());
        assert_eq!(register_count(&core), 1);
        assert_eq!(manager.shutdown(), vec![ShutdownStep::OpenAiTunnelStopped]);
    }
}
