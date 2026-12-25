mod support;

use comgu_gemini_gateway::{
    GatewayConfig, GatewayError, PinStyle, RestoreOptions, RouteSpec, RunningGateway, StateError,
};
use serde_json::Value;
use support::*;

fn restore_options(clock: &TestClock) -> RestoreOptions {
    RestoreOptions {
        port_override: Some(0),
        pin_style: PinStyle::Opaque,
        clock: Some(clock.clock()),
    }
}

#[test]
fn restore_refuses_v4_shaped_route_record() {
    let dir = TempDir::new("v4-route");
    let clock = TestClock::new(1_700_000_000_000);
    std::fs::write(
        dir.join("gemini-route.json"),
        br#"{"selectedRoot":"docs","issuer":"https://bridge.example.test","port":43829}"#,
    )
    .unwrap();
    assert_eq!(
        RunningGateway::restore(
            dir.path(),
            StubProxy::new().into_proxy(),
            restore_options(&clock)
        )
        .unwrap_err(),
        GatewayError::RouteMismatch,
        "v4-shaped route record without schema is refused"
    );
}

#[test]
fn restore_refuses_missing_route_and_old_or_foreign_state() {
    let dir = TempDir::new("restore-refusals");
    let clock = TestClock::new(1_700_000_000_000);
    assert_eq!(
        RunningGateway::restore(
            dir.path(),
            StubProxy::new().into_proxy(),
            restore_options(&clock)
        )
        .unwrap_err(),
        GatewayError::NoRoute
    );

    let config = GatewayConfig::new(
        RouteSpec::Manual {
            issuer: MANUAL_ISSUER.to_owned(),
        },
        0,
        dir.path(),
    )
    .with_clock(clock.clock());
    let gateway = RunningGateway::start(config, StubProxy::new().into_proxy()).unwrap();
    let armed = gateway.arm().unwrap();
    let client = TestClient::new(gateway.port());
    let registered = register_client(&client, &[], "client_secret_post").json();
    let client_id = registered["client_id"].as_str().unwrap().to_owned();
    let client_secret = registered["client_secret"].as_str().unwrap().to_owned();
    let _tokens = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        &client_id,
        &client_secret,
        &armed.pin,
        "client_secret_post",
        &[],
        &[],
    );
    gateway.save_route("docs").unwrap();
    drop(gateway);

    let mut state = state_json(dir.path());
    let original = state.clone();
    state.as_object_mut().unwrap().remove("routeKind");
    std::fs::write(
        dir.join("pairing.json"),
        serde_json::to_vec(&state).unwrap(),
    )
    .unwrap();
    assert_eq!(
        RunningGateway::restore(
            dir.path(),
            StubProxy::new().into_proxy(),
            restore_options(&clock)
        )
        .unwrap_err(),
        GatewayError::State(StateError::Malformed),
        "v4-shaped state without routeKind is refused"
    );

    let mut foreign = original.clone();
    foreign["issuer"] = serde_json::json!("https://other.example.test");
    std::fs::write(
        dir.join("pairing.json"),
        serde_json::to_vec(&foreign).unwrap(),
    )
    .unwrap();
    assert_eq!(
        RunningGateway::restore(
            dir.path(),
            StubProxy::new().into_proxy(),
            restore_options(&clock)
        )
        .unwrap_err(),
        GatewayError::State(StateError::IssuerMismatch),
        "state for another issuer is refused"
    );

    let mut wrong_route = original.clone();
    wrong_route["routeKind"] = serde_json::json!("tailscale");
    std::fs::write(
        dir.join("pairing.json"),
        serde_json::to_vec(&wrong_route).unwrap(),
    )
    .unwrap();
    assert_eq!(
        RunningGateway::restore(
            dir.path(),
            StubProxy::new().into_proxy(),
            restore_options(&clock)
        )
        .unwrap_err(),
        GatewayError::State(StateError::RouteMismatch),
        "state for another route kind is refused"
    );

    std::fs::write(
        dir.join("pairing.json"),
        serde_json::to_vec(&original).unwrap(),
    )
    .unwrap();
    let restored = RunningGateway::restore(
        dir.path(),
        StubProxy::new().into_proxy(),
        restore_options(&clock),
    )
    .expect("original state restores");
    assert!(restored.status().unwrap().resumable);
}

#[test]
fn zrok_restore_requires_matching_active_intent_and_route_file() {
    let dir = TempDir::new("zrok-intent");
    let clock = TestClock::new(1_700_000_000_000);
    let config = GatewayConfig::new(
        RouteSpec::Zrok2 {
            issuer: ZROK_ISSUER.to_owned(),
        },
        0,
        dir.path(),
    )
    .with_clock(clock.clock());
    let gateway = RunningGateway::start(config, StubProxy::new().into_proxy()).unwrap();
    gateway.connect_zrok("docs", "scope-material", 3).unwrap();
    drop(gateway);

    let route_path = dir.join("gemini-zrok-route.json");
    let resume_path = dir.join("gemini-zrok-resume.json");
    let original_route = std::fs::read(&route_path).unwrap();
    let original_resume = std::fs::read(&resume_path).unwrap();

    std::fs::remove_file(&resume_path).unwrap();
    assert_eq!(
        RunningGateway::restore(
            dir.path(),
            StubProxy::new().into_proxy(),
            restore_options(&clock)
        )
        .unwrap_err(),
        GatewayError::StaleIntent,
        "missing resume intent is not a start"
    );
    std::fs::write(&resume_path, &original_resume).unwrap();

    let mut changed_route: Value = serde_json::from_slice(&original_route).unwrap();
    changed_route["selectedRoot"] = serde_json::json!("other");
    std::fs::write(&route_path, serde_json::to_vec(&changed_route).unwrap()).unwrap();
    assert_eq!(
        RunningGateway::restore(
            dir.path(),
            StubProxy::new().into_proxy(),
            restore_options(&clock)
        )
        .unwrap_err(),
        GatewayError::StaleIntent,
        "changed route file invalidates the active intent"
    );
    std::fs::write(&route_path, &original_route).unwrap();

    let mut stopped: Value = serde_json::from_slice(&original_resume).unwrap();
    stopped["active"] = serde_json::json!(false);
    for field in [
        "issuer",
        "selectedRoot",
        "routeIdentity",
        "scope",
        "capabilities",
    ] {
        stopped.as_object_mut().unwrap().remove(field);
    }
    std::fs::write(&resume_path, serde_json::to_vec(&stopped).unwrap()).unwrap();
    assert_eq!(
        RunningGateway::restore(
            dir.path(),
            StubProxy::new().into_proxy(),
            restore_options(&clock)
        )
        .unwrap_err(),
        GatewayError::Stopped
    );
    std::fs::write(&resume_path, &original_resume).unwrap();

    std::fs::write(
        dir.join("gemini-route.json"),
        br#"{"selectedRoot":"docs","issuer":"https://bridge.example.test","port":43829}"#,
    )
    .unwrap();
    assert_eq!(
        RunningGateway::restore(
            dir.path(),
            StubProxy::new().into_proxy(),
            restore_options(&clock)
        )
        .unwrap_err(),
        GatewayError::RouteMismatch,
        "ambiguous route files are refused"
    );
    std::fs::remove_file(dir.join("gemini-route.json")).unwrap();

    let restored = RunningGateway::restore(
        dir.path(),
        StubProxy::new().into_proxy(),
        restore_options(&clock),
    )
    .expect("matching active intent restores");
    assert_eq!(
        restored.route().kind(),
        comgu_gemini_gateway::RouteKind::Zrok2
    );
    assert!(!restored.zrok_ready());
}

#[test]
fn zrok_connect_rejects_invalid_scope_and_non_zrok_routes() {
    let dir = TempDir::new("zrok-invalid");
    let clock = TestClock::new(1_700_000_000_000);
    let manual = GatewayConfig::new(
        RouteSpec::Manual {
            issuer: MANUAL_ISSUER.to_owned(),
        },
        0,
        dir.path(),
    )
    .with_clock(clock.clock());
    let gateway = RunningGateway::start(manual, StubProxy::new().into_proxy()).unwrap();
    assert_eq!(
        gateway.connect_zrok("docs", "scope", 3).unwrap_err(),
        GatewayError::NotZrok
    );
    assert_eq!(
        gateway.zrok_begin_proof().unwrap_err(),
        GatewayError::NotZrok
    );
    assert_eq!(
        gateway.zrok_complete_proof(true).unwrap_err(),
        GatewayError::NotZrok
    );
    assert!(!gateway.zrok_ready());
    drop(gateway);

    let dir2 = TempDir::new("zrok-invalid-2");
    let zrok = GatewayConfig::new(
        RouteSpec::Zrok2 {
            issuer: ZROK_ISSUER.to_owned(),
        },
        0,
        dir2.path(),
    )
    .with_clock(clock.clock());
    let gateway = RunningGateway::start(zrok, StubProxy::new().into_proxy()).unwrap();
    assert_eq!(
        gateway.connect_zrok("docs", "", 3).unwrap_err(),
        GatewayError::InvalidRoute
    );
    assert_eq!(
        gateway.connect_zrok("docs", "scope", 0).unwrap_err(),
        GatewayError::InvalidRoute
    );
    assert_eq!(
        gateway.connect_zrok("docs", "scope", 4).unwrap_err(),
        GatewayError::InvalidRoute
    );
    assert_eq!(
        gateway.connect_zrok("Bad Root", "scope", 3).unwrap_err(),
        GatewayError::InvalidRoute
    );
    assert_eq!(
        gateway.save_route("Bad Root").unwrap_err(),
        GatewayError::InvalidRoute
    );
    gateway.save_route("docs").unwrap();
    let route: Value =
        serde_json::from_slice(&std::fs::read(dir2.join("gemini-zrok-route.json")).unwrap())
            .unwrap();
    assert_eq!(route["issuer"], ZROK_ISSUER);
    assert_eq!(route["selectedRoot"], "docs");
}

#[test]
fn route_validation_rejects_wrong_ports_and_issuers() {
    let dir = TempDir::new("ports");
    let clock = TestClock::new(1_700_000_000_000);
    let zrok = GatewayConfig::new(
        RouteSpec::Zrok2 {
            issuer: ZROK_ISSUER.to_owned(),
        },
        43830,
        dir.path(),
    )
    .with_clock(clock.clock());
    assert_eq!(
        RunningGateway::start(zrok, StubProxy::new().into_proxy()).unwrap_err(),
        GatewayError::InvalidPort
    );
    let tailscale = GatewayConfig::new(
        RouteSpec::Tailscale {
            issuer: TAILSCALE_ISSUER.to_owned(),
        },
        80,
        dir.path(),
    )
    .with_clock(clock.clock());
    assert_eq!(
        RunningGateway::start(tailscale, StubProxy::new().into_proxy()).unwrap_err(),
        GatewayError::InvalidPort
    );
    let wrong = GatewayConfig::new(
        RouteSpec::Tailscale {
            issuer: ZROK_ISSUER.to_owned(),
        },
        0,
        dir.path(),
    )
    .with_clock(clock.clock());
    assert_eq!(
        RunningGateway::start(wrong, StubProxy::new().into_proxy()).unwrap_err(),
        GatewayError::InvalidRoute
    );
}

#[cfg(target_os = "linux")]
#[test]
fn retained_private_gateway_restores_exact_port_and_pair_without_rearming() {
    use std::os::fd::AsRawFd;
    let dir = TempDir::new("retained-owner-route");
    let clock = TestClock::new(1_700_000_000_000);
    let route = RouteSpec::Manual {
        issuer: MANUAL_ISSUER.to_owned(),
    };
    let gateway = RunningGateway::start(
        GatewayConfig::new(route.clone(), 0, dir.path()).with_clock(clock.clock()),
        StubProxy::new().into_proxy(),
    )
    .unwrap();
    let port = gateway.port();
    let armed = gateway.arm().unwrap();
    let client = TestClient::new(port);
    let registered = register_client(&client, &[], "client_secret_post").json();
    let tokens = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        registered["client_id"].as_str().unwrap(),
        registered["client_secret"].as_str().unwrap(),
        &armed.pin,
        "client_secret_post",
        &[],
        &[],
    );
    gateway.save_route("docs").unwrap();
    drop(gateway);
    let pair_before = std::fs::read(dir.join("pairing.json")).unwrap();
    let held = std::fs::File::open(dir.path()).unwrap();
    let held_path = std::path::PathBuf::from(format!("/proc/self/fd/{}", held.as_raw_fd()));
    let mut options = restore_options(&clock);
    options.port_override = None;
    let gateway = RunningGateway::restore_retained_owner_route(
        &held_path,
        "docs",
        StubProxy::new().into_proxy(),
        options,
    )
    .unwrap();
    assert_eq!(gateway.port(), port);
    assert!(gateway.can_resume().unwrap());
    assert_eq!(
        std::fs::read(dir.join("pairing.json")).unwrap(),
        pair_before
    );
    let client = TestClient::new(port);
    assert_eq!(
        client
            .mcp(Some(&tokens.access), &mcp_rpc(1, "tools/list"), &[])
            .status,
        200
    );
    drop(gateway);

    // The same old endpoint must not start after pairing state is missing.
    // Refusal must not create new OAuth credentials or silently change port.
    std::fs::remove_file(dir.join("pairing.json")).unwrap();
    let mut options = restore_options(&clock);
    options.port_override = None;
    assert!(
        RunningGateway::restore_retained_owner_route(
            &held_path,
            "docs",
            StubProxy::new().into_proxy(),
            options
        )
        .is_err()
    );
    assert!(!dir.join("pairing.json").exists());
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
}
