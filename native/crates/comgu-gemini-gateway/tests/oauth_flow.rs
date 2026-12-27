mod support;

use comgu_gemini_gateway::{
    ACCESS_TTL_MS, GatewayConfig, GatewayError, MAX_ACCOUNTS, McpProxy, PAIR_TTL_MS, PinStyle,
    REFRESH_TTL_MS, RestoreOptions, RouteSpec, RunningGateway,
};
use serde_json::Value;
use support::*;

fn manual_gateway(dir: &TempDir, clock: &TestClock, proxy: &StubProxy) -> RunningGateway {
    let config = GatewayConfig::new(
        RouteSpec::Manual {
            issuer: MANUAL_ISSUER.to_owned(),
        },
        0,
        dir.path(),
    )
    .with_clock(clock.clock());
    RunningGateway::start(config, proxy.clone().into_proxy()).expect("start manual gateway")
}

#[test]
fn manual_route_full_oauth_flow_refresh_and_restart() {
    let dir = TempDir::new("manual-flow");
    let clock = TestClock::new(1_700_000_000_000);
    let proxy = StubProxy::new();
    let gateway = manual_gateway(&dir, &clock, &proxy);
    let client = TestClient::new(gateway.port());

    let resource_metadata = client.get("/.well-known/oauth-protected-resource/mcp");
    assert_eq!(resource_metadata.status, 200);
    let metadata = resource_metadata.json();
    assert_eq!(metadata["resource"], format!("{MANUAL_ISSUER}/mcp"));
    assert_eq!(
        metadata["authorization_servers"],
        serde_json::json!([MANUAL_ISSUER])
    );
    assert_eq!(metadata["scopes_supported"], serde_json::json!(["mcp"]));
    assert_eq!(
        metadata["bearer_methods_supported"],
        serde_json::json!(["header"])
    );
    assert_eq!(
        client.get("/.well-known/oauth-protected-resource").status,
        200
    );

    let server_metadata = client.get("/.well-known/oauth-authorization-server");
    assert_eq!(server_metadata.status, 200);
    let server = server_metadata.json();
    assert_eq!(server["issuer"], MANUAL_ISSUER);
    assert_eq!(
        server["authorization_endpoint"],
        format!("{MANUAL_ISSUER}/authorize")
    );
    assert_eq!(server["token_endpoint"], format!("{MANUAL_ISSUER}/token"));
    assert_eq!(
        server["registration_endpoint"],
        format!("{MANUAL_ISSUER}/register")
    );
    assert_eq!(
        server["grant_types_supported"],
        serde_json::json!(["authorization_code", "refresh_token"])
    );
    assert_eq!(
        server["code_challenge_methods_supported"],
        serde_json::json!(["S256"])
    );
    assert_eq!(server["scopes_supported"], serde_json::json!(["mcp"]));
    assert!(
        server["token_endpoint_auth_methods_supported"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "none")
    );

    let challenge = client.mcp(None, &mcp_rpc(1, "tools/list"), &[]);
    assert_eq!(challenge.status, 401);
    let www = challenge
        .header("www-authenticate")
        .expect("WWW-Authenticate");
    assert!(www.contains(&format!(
        "resource_metadata=\"{MANUAL_ISSUER}/.well-known/oauth-protected-resource/mcp\""
    )));
    assert!(www.contains("error=\"invalid_token\""));
    assert_eq!(
        client
            .mcp(Some(&"z".repeat(43)), &mcp_rpc(1, "tools/list"), &[])
            .status,
        401
    );

    let armed = gateway.arm().expect("arm pairing");
    assert_eq!(armed.pin.len(), 43);
    assert!(armed.client.is_none());

    let registered = register_client(&client, &[], "client_secret_post");
    assert_eq!(registered.status, 201, "register: {}", registered.text());
    let registration = registered.json();
    let client_id = registration["client_id"].as_str().unwrap().to_owned();
    let client_secret = registration["client_secret"].as_str().unwrap().to_owned();
    assert_eq!(
        registration["token_endpoint_auth_method"],
        "client_secret_post"
    );
    assert_eq!(
        registration["grant_types"],
        serde_json::json!(["authorization_code", "refresh_token"])
    );
    assert_eq!(registration["response_types"], serde_json::json!(["code"]));
    assert_eq!(registration["redirect_uris"], serde_json::json!([REDIRECT]));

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
    assert_eq!(tokens.access.len(), 43);
    assert_eq!(tokens.refresh.len(), 43);

    let state = state_json(dir.path());
    assert_eq!(state["version"], 2);
    assert!(state.get("paired").is_none());
    assert_eq!(state["clients"][0]["id"], client_id);
    let stored = state["tokens"][0]
        .as_object()
        .expect("token record persisted");
    assert_eq!(stored["clientId"], client_id);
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
    assert_eq!(stored["pairedAt"].as_u64().unwrap(), clock.now());
    assert_eq!(stored["lastUsed"].as_u64().unwrap(), clock.now());
    let raw_state = std::fs::read_to_string(dir.join("pairing.json")).unwrap();
    assert!(!raw_state.contains(&tokens.access));
    assert!(!raw_state.contains(&tokens.refresh));
    assert!(!raw_state.contains(&client_secret));
    assert!(!raw_state.contains(&armed.pin));

    let ok = client.mcp(Some(&tokens.access), &mcp_rpc(7, "tools/list"), &[]);
    assert_eq!(ok.status, 200, "mcp: {}", ok.text());
    let body = ok.json();
    assert_eq!(body["result"]["content"][0]["text"], "stub:tools/list");
    let principal = body["result"]["principal"].as_str().unwrap().to_owned();
    assert_eq!(principal.len(), 43);
    let forwarded = proxy.requests();
    assert_eq!(forwarded.len(), 1);
    assert_eq!(forwarded[0].principal, principal);
    let initial_proof = proxy.authorities().pop().expect("gateway-issued proof");
    assert_eq!(initial_proof.principal(), principal);
    assert!(initial_proof.is_current());
    assert!(!format!("{initial_proof:?}").contains(&tokens.access));
    assert!(!format!("{initial_proof:?}").contains(&principal));
    // A client header or body cannot replace the authenticated principal.
    let spoof = client.mcp(
        Some(&tokens.access),
        &serde_json::json!({
            "jsonrpc":"2.0", "id":78, "method":"tools/list", "principal":"spoofed"
        }),
        &[("x-principal", "spoofed")],
    );
    assert_eq!(spoof.status, 200);
    let same_proof = proxy.authorities().pop().unwrap();
    assert_eq!(same_proof.principal(), principal);
    assert!(same_proof.same_session(&initial_proof));
    assert_eq!(forwarded[0].path, "/mcp");
    assert!(
        forwarded[0]
            .headers
            .iter()
            .all(|(name, _)| name != "authorization" && name != "cookie")
    );

    clock.advance(ACCESS_TTL_MS + 1);
    let expired = client.mcp(Some(&tokens.access), &mcp_rpc(8, "tools/list"), &[]);
    assert_eq!(expired.status, 401);
    assert!(!initial_proof.is_current());
    assert_eq!(proxy.authorities().len(), 2);
    assert!(
        log_lines(dir.path()).iter().any(|line| {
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
    assert_eq!(renewed["expires_in"], 900);
    assert!(log_lines(dir.path()).iter().any(|line| {
        line["phase"] == "POST /token" && line["refreshGrant"] == true && line["accepted"] == true
    }));

    assert_eq!(
        client
            .mcp(Some(&new_access), &mcp_rpc(9, "tools/list"), &[])
            .status,
        200
    );
    assert_eq!(
        client
            .mcp(Some(&tokens.access), &mcp_rpc(10, "tools/list"), &[])
            .status,
        401
    );
    let rotated_proof = proxy.authorities().pop().unwrap();
    assert_eq!(rotated_proof.principal(), principal);
    assert!(!rotated_proof.same_session(&initial_proof));
    assert!(rotated_proof.is_current());
    assert!(!initial_proof.is_current());
    let stale_refresh = refresh(
        &client,
        &client_id,
        &client_secret,
        &tokens.refresh,
        "client_secret_post",
        None,
        &[],
    );
    assert_eq!(stale_refresh.status, 400);
    assert_eq!(stale_refresh.json()["error"], "invalid_grant");
    assert!(log_lines(dir.path()).iter().any(|line| {
        line["phase"] == "POST /token"
            && line["refreshGrant"] == true
            && line["accepted"] == false
            && line["reason"] == "refreshInvalid"
    }));

    gateway.save_route("docs").expect("save route");
    let route_file: Value =
        serde_json::from_slice(&std::fs::read(dir.join("gemini-route.json")).unwrap()).unwrap();
    assert_eq!(route_file["selectedRoot"], "docs");
    assert_eq!(route_file["issuer"], MANUAL_ISSUER);
    assert_eq!(route_file["port"], gateway.port());
    drop(gateway);
    assert!(!rotated_proof.is_current());

    let proxy2 = StubProxy::new();
    let restored = RunningGateway::restore(
        dir.path(),
        proxy2.clone().into_proxy(),
        RestoreOptions {
            port_override: Some(0),
            pin_style: PinStyle::Opaque,
            clock: Some(clock.clock()),
        },
    )
    .expect("restore gateway");
    let status = restored.status().unwrap();
    assert!(status.listening);
    assert!(status.paired);
    assert!(status.has_tokens);
    assert!(status.resumable);
    assert!(status.access_active);
    assert!(status.refresh_active);
    assert!(restored.can_resume().unwrap());
    let client2 = TestClient::new(restored.port());
    assert_eq!(
        client2
            .mcp(Some(&new_access), &mcp_rpc(11, "tools/list"), &[])
            .status,
        200,
        "restored access token works without re-pairing"
    );
    let restored_proof = proxy2.authorities().pop().unwrap();
    assert_eq!(restored_proof.principal(), principal);
    assert!(restored_proof.is_current());
    assert!(!restored_proof.same_session(&rotated_proof));
    clock.advance(ACCESS_TTL_MS + 1);
    let refreshed_after_restart = refresh(
        &client2,
        &client_id,
        &client_secret,
        &new_refresh,
        "client_secret_post",
        None,
        &[],
    );
    assert_eq!(
        refreshed_after_restart.status,
        200,
        "restored refresh token works: {}",
        refreshed_after_restart.text()
    );
    let third_access = refreshed_after_restart.json()["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        client2
            .mcp(Some(&third_access), &mcp_rpc(12, "tools/list"), &[])
            .status,
        200
    );
    assert!(log_lines(dir.path()).iter().any(|line| {
        line["phase"] == "startup"
            && line["restored"] == true
            && line["hasTokens"] == true
            && line["resumable"] == true
    }));
    let latest_proof = proxy2.authorities().pop().unwrap();
    assert!(latest_proof.is_current());
    let old_private_state = std::fs::read(dir.join("pairing.json")).unwrap();
    restored.revoke().expect("owner revocation");
    assert_eq!(
        client2
            .mcp(Some(&third_access), &mcp_rpc(13, "tools/list"), &[])
            .status,
        401
    );
    // Deliberately restore old synthetic owner state without rechecking the
    // retained proof between revoke and restore. Its explicit retirement
    // epoch must still prevent reusing old GUI authorization.
    std::fs::write(dir.join("pairing.json"), old_private_state).unwrap();
    assert!(!latest_proof.is_current());
    assert_eq!(
        client2
            .mcp(Some(&third_access), &mcp_rpc(14, "tools/list"), &[])
            .status,
        200
    );
    let new_proof = proxy2.authorities().pop().unwrap();
    assert!(new_proof.is_current() && !new_proof.same_session(&latest_proof));
}

#[test]
fn tailscale_shared_comgu_route_flow_and_host_guard() {
    let dir = TempDir::new("tailscale-flow");
    let clock = TestClock::new(1_700_000_000_000);
    let proxy = StubProxy::new();
    let config = GatewayConfig::new(
        RouteSpec::Tailscale {
            issuer: TAILSCALE_ISSUER.to_owned(),
        },
        0,
        dir.path(),
    )
    .with_clock(clock.clock());
    let gateway =
        RunningGateway::start(config, proxy.clone().into_proxy()).expect("start tailscale");
    let client = TestClient::new(gateway.port());
    let host_headers = [("Host", TAILSCALE_HOST)];

    assert_eq!(
        client
            .get_with(
                "/.well-known/oauth-protected-resource/mcp",
                &[("Host", "evil.example")]
            )
            .status,
        403
    );
    let metadata = client
        .get_with("/.well-known/oauth-protected-resource/mcp", &host_headers)
        .json();
    assert_eq!(metadata["resource"], format!("{TAILSCALE_ISSUER}/mcp"));
    assert_eq!(
        metadata["authorization_servers"],
        serde_json::json!([TAILSCALE_ISSUER])
    );
    assert_eq!(
        client
            .get_with("/.well-known/oauth-protected-resource/mcp/", &host_headers)
            .status,
        200
    );
    let server = client
        .get_with("/.well-known/oauth-authorization-server", &host_headers)
        .json();
    assert_eq!(server["issuer"], TAILSCALE_ISSUER);
    assert!(server.get("registration_endpoint").is_none());
    assert_eq!(
        server["token_endpoint_auth_methods_supported"],
        serde_json::json!(["client_secret_basic", "client_secret_post"])
    );

    let challenge = client.mcp(None, &mcp_rpc(1, "tools/list"), &host_headers);
    assert_eq!(challenge.status, 401);
    assert!(challenge.header("www-authenticate").unwrap().contains(
        "resource_metadata=\"https://tan.tailnet.ts.net/.well-known/oauth-protected-resource/comgu/mcp\""
    ));

    let register = register_client(&client, &host_headers, "client_secret_post");
    assert_eq!(register.status, 404);

    let armed = gateway.arm_manual().expect("arm manual pairing");
    let credentials = armed.client.expect("manual client credentials");
    let tailscale_resource = format!("{TAILSCALE_ISSUER}/mcp");
    let consent = client.get_with(
        &format!(
            "/authorize?{}",
            encode_form(&[
                ("response_type", "code"),
                ("client_id", credentials.client_id.as_str()),
                ("redirect_uri", REDIRECT),
                ("code_challenge", &"A".repeat(43)),
                ("code_challenge_method", "S256"),
                ("state", "state-1"),
                ("resource", tailscale_resource.as_str()),
            ])
        ),
        &host_headers,
    );
    assert_eq!(consent.status, 200, "consent: {}", consent.text());
    assert!(consent.text().contains("action=\"/comgu/authorize\""));

    let tokens = authorize_and_exchange(
        &client,
        TAILSCALE_ISSUER,
        &credentials.client_id,
        &credentials.client_secret,
        &armed.pin,
        "client_secret_basic",
        &host_headers,
        &[("Origin", "https://tan.tailnet.ts.net")],
    );
    assert_eq!(
        client
            .mcp(
                Some(&tokens.access),
                &mcp_rpc(2, "tools/list"),
                &host_headers
            )
            .status,
        200
    );
    assert_eq!(
        client
            .mcp(
                Some(&tokens.access),
                &mcp_rpc(2, "tools/list"),
                &[("Host", "evil.example")]
            )
            .status,
        403
    );
    let browser_origin = client.post_form(
        "/token",
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &tokens.refresh),
        ],
        &[
            ("Host", TAILSCALE_HOST),
            ("Origin", "https://tan.tailnet.ts.net"),
        ],
    );
    assert_eq!(browser_origin.status, 403);
    assert_eq!(browser_origin.json()["error"], "browser_origin");

    let refreshed = refresh(
        &client,
        &credentials.client_id,
        &credentials.client_secret,
        &tokens.refresh,
        "client_secret_basic",
        None,
        &host_headers,
    );
    assert_eq!(refreshed.status, 200, "refresh: {}", refreshed.text());
    let new_access = refreshed.json()["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        client
            .mcp(Some(&new_access), &mcp_rpc(3, "tools/list"), &host_headers)
            .status,
        200
    );
    gateway.save_route("docs").expect("save tailscale route");
    let route_file: Value =
        serde_json::from_slice(&std::fs::read(dir.join("gemini-route.json")).unwrap()).unwrap();
    assert_eq!(route_file["issuer"], TAILSCALE_ISSUER);
    drop(gateway);

    let restored = RunningGateway::restore(
        dir.path(),
        StubProxy::new().into_proxy(),
        RestoreOptions {
            port_override: Some(0),
            pin_style: PinStyle::Opaque,
            clock: Some(clock.clock()),
        },
    )
    .expect("restore tailscale");
    let client2 = TestClient::new(restored.port());
    assert_eq!(
        client2
            .mcp(Some(&new_access), &mcp_rpc(4, "tools/list"), &host_headers)
            .status,
        200
    );
}

#[test]
fn zrok2_route_proof_flow_stop_intent_and_restart() {
    let dir = TempDir::new("zrok-flow");
    let clock = TestClock::new(1_700_000_000_000);
    let proxy = StubProxy::new();
    let config = GatewayConfig::new(
        RouteSpec::Zrok2 {
            issuer: ZROK_ISSUER.to_owned(),
        },
        0,
        dir.path(),
    )
    .with_clock(clock.clock());
    let gateway = RunningGateway::start(config, proxy.clone().into_proxy()).expect("start zrok");
    let client = TestClient::new(gateway.port());

    assert_eq!(
        client
            .get_with("/.well-known/oauth-protected-resource/mcp", ZROK_HEADERS)
            .status,
        404,
        "no OAuth authority before route proof"
    );
    assert_eq!(
        client
            .get_with("/.well-known/oauth-protected-resource/mcp", &[])
            .status,
        403,
        "zrok requires the reserved Host"
    );
    prove_zrok(&gateway, &client);

    let metadata = client
        .get_with("/.well-known/oauth-protected-resource/mcp", ZROK_HEADERS)
        .json();
    assert_eq!(metadata["resource"], format!("{ZROK_ISSUER}/mcp"));
    assert_eq!(
        metadata["authorization_servers"],
        serde_json::json!([ZROK_ISSUER])
    );
    let server = client
        .get_with("/.well-known/oauth-authorization-server", ZROK_HEADERS)
        .json();
    assert_eq!(server["issuer"], ZROK_ISSUER);
    assert!(server.get("registration_endpoint").is_none());
    assert_eq!(
        register_client(&client, ZROK_HEADERS, "client_secret_post").status,
        404
    );

    let armed = gateway.arm_manual().expect("arm zrok pairing");
    let credentials = armed.client.expect("manual client credentials");
    let zrok_resource = format!("{ZROK_ISSUER}/mcp");
    let consent = client.get_with(
        &format!(
            "/authorize?{}",
            encode_form(&[
                ("response_type", "code"),
                ("client_id", credentials.client_id.as_str()),
                ("redirect_uri", REDIRECT),
                ("code_challenge", &"B".repeat(43)),
                ("code_challenge_method", "S256"),
                ("state", "state-zrok"),
                ("resource", zrok_resource.as_str()),
            ])
        ),
        ZROK_HEADERS,
    );
    assert_eq!(consent.status, 200, "consent: {}", consent.text());
    let confirmation = extract_confirmation(&consent.text());
    let form = [
        ("response_type", "code"),
        ("client_id", credentials.client_id.as_str()),
        ("redirect_uri", REDIRECT),
        (
            "code_challenge",
            "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
        ),
        ("code_challenge_method", "S256"),
        ("state", "state-zrok"),
        ("resource", zrok_resource.as_str()),
        ("pin", armed.pin.as_str()),
        ("confirmation", confirmation.as_str()),
    ];
    let missing_origin = client.post_form("/authorize", &form, ZROK_HEADERS);
    assert_eq!(missing_origin.status, 400);
    assert!(
        log_lines(dir.path()).iter().any(|line| {
            line["phase"] == "POST /authorize" && line["reason"] == "originInvalid"
        })
    );

    let tokens = authorize_and_exchange(
        &client,
        ZROK_ISSUER,
        &credentials.client_id,
        &credentials.client_secret,
        &armed.pin,
        "client_secret_basic",
        ZROK_HEADERS,
        ZROK_ORIGIN,
    );
    assert_eq!(
        client
            .mcp(
                Some(&tokens.access),
                &mcp_rpc(1, "tools/list"),
                ZROK_HEADERS
            )
            .status,
        200
    );
    let refreshed = refresh(
        &client,
        &credentials.client_id,
        &credentials.client_secret,
        &tokens.refresh,
        "client_secret_basic",
        Some(&format!("{ZROK_ISSUER}/mcp")),
        ZROK_HEADERS,
    );
    assert_eq!(refreshed.status, 200, "refresh: {}", refreshed.text());
    let new_access = refreshed.json()["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let new_refresh = refreshed.json()["refresh_token"]
        .as_str()
        .unwrap()
        .to_owned();

    gateway
        .connect_zrok("docs", "workspace-material", 3)
        .expect("connect zrok route");
    let route_file: Value =
        serde_json::from_slice(&std::fs::read(dir.join("gemini-zrok-route.json")).unwrap())
            .unwrap();
    assert_eq!(route_file["issuer"], ZROK_ISSUER);
    assert_eq!(route_file["selectedRoot"], "docs");
    let resume_file: Value =
        serde_json::from_slice(&std::fs::read(dir.join("gemini-zrok-resume.json")).unwrap())
            .unwrap();
    assert_eq!(resume_file["schema"], 1);
    assert_eq!(resume_file["active"], true);
    assert_eq!(resume_file["capabilities"], 3);
    assert_eq!(resume_file["routeIdentity"].as_str().unwrap().len(), 64);
    assert_eq!(resume_file["scope"].as_str().unwrap().len(), 64);
    drop(gateway);

    let restored = RunningGateway::restore(
        dir.path(),
        StubProxy::new().into_proxy(),
        RestoreOptions {
            port_override: Some(0),
            pin_style: PinStyle::Opaque,
            clock: Some(clock.clock()),
        },
    )
    .expect("restore zrok");
    assert!(!restored.zrok_ready());
    let client2 = TestClient::new(restored.port());
    assert_eq!(
        client2
            .mcp(Some(&new_access), &mcp_rpc(2, "tools/list"), ZROK_HEADERS)
            .status,
        404,
        "restored zrok listener requires a fresh proof"
    );
    prove_zrok(&restored, &client2);
    assert_eq!(
        client2
            .mcp(Some(&new_access), &mcp_rpc(3, "tools/list"), ZROK_HEADERS)
            .status,
        200,
        "restored tokens work without re-pairing"
    );
    clock.advance(ACCESS_TTL_MS + 1);
    let refreshed_after_restart = refresh(
        &client2,
        &credentials.client_id,
        &credentials.client_secret,
        &new_refresh,
        "client_secret_basic",
        None,
        ZROK_HEADERS,
    );
    assert_eq!(
        refreshed_after_restart.status,
        200,
        "restored refresh works: {}",
        refreshed_after_restart.text()
    );
    let third_access = refreshed_after_restart.json()["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        client2
            .mcp(Some(&third_access), &mcp_rpc(4, "tools/list"), ZROK_HEADERS)
            .status,
        200
    );

    let mut restored = restored;
    restored.stop_zrok().expect("stop zrok");
    let stopped: Value =
        serde_json::from_slice(&std::fs::read(dir.join("gemini-zrok-resume.json")).unwrap())
            .unwrap();
    assert_eq!(stopped, serde_json::json!({"schema": 1, "active": false}));
    assert_eq!(
        RunningGateway::restore(
            dir.path(),
            StubProxy::new().into_proxy(),
            RestoreOptions {
                port_override: Some(0),
                pin_style: PinStyle::Opaque,
                clock: Some(clock.clock()),
            },
        )
        .unwrap_err(),
        GatewayError::Stopped
    );
}

#[test]
fn expired_refresh_and_missing_tokens_log_clear_reasons() {
    let dir = TempDir::new("expired-refresh");
    let clock = TestClock::new(1_700_000_000_000);
    let proxy = StubProxy::new();
    let gateway = manual_gateway(&dir, &clock, &proxy);
    let client = TestClient::new(gateway.port());
    let armed = gateway.arm().unwrap();
    let registered = register_client(&client, &[], "client_secret_post").json();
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

    clock.advance(REFRESH_TTL_MS + 1);
    let expired = refresh(
        &client,
        &client_id,
        &client_secret,
        &tokens.refresh,
        "client_secret_post",
        None,
        &[],
    );
    assert_eq!(expired.status, 400);
    assert_eq!(expired.json()["error"], "invalid_grant");
    assert!(
        log_lines(dir.path()).iter().any(|line| {
            line["phase"] == "POST /token"
                && line["refreshGrant"] == true
                && line["accepted"] == false
                && line["reason"] == "refreshExpired"
        }),
        "expired refresh reason logged"
    );
    assert_eq!(
        client
            .mcp(Some(&tokens.access), &mcp_rpc(1, "tools/list"), &[])
            .status,
        401
    );

    let mut state = state_json(dir.path());
    state.as_object_mut().unwrap().remove("tokens");
    std::fs::write(
        dir.join("pairing.json"),
        serde_json::to_vec(&state).unwrap(),
    )
    .unwrap();
    let missing = refresh(
        &client,
        &client_id,
        &client_secret,
        &tokens.refresh,
        "client_secret_post",
        None,
        &[],
    );
    assert_eq!(missing.status, 400);
    assert!(
        log_lines(dir.path()).iter().any(|line| {
            line["phase"] == "POST /token"
                && line["refreshGrant"] == true
                && line["accepted"] == false
                && line["reason"] == "notPaired"
        }),
        "missing token collection is reported as notPaired"
    );
}

#[test]
fn wrong_client_resource_pin_and_confirmation_are_refused() {
    let dir = TempDir::new("refusals");
    let clock = TestClock::new(1_700_000_000_000);
    let proxy = StubProxy::new();
    let gateway = manual_gateway(&dir, &clock, &proxy);
    let client = TestClient::new(gateway.port());
    let armed = gateway.arm().unwrap();
    let registered = register_client(&client, &[], "client_secret_post").json();
    let client_id = registered["client_id"].as_str().unwrap().to_owned();

    let (_, challenge) = pkce();
    let resource = format!("{MANUAL_ISSUER}/mcp");
    let base_query = [
        ("response_type", "code"),
        ("client_id", client_id.as_str()),
        ("redirect_uri", REDIRECT),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("state", "state-refusal"),
        ("resource", resource.as_str()),
    ];
    let wrong_resource = client.get_with(
        &format!(
            "/authorize?{}",
            encode_form(&[
                ("response_type", "code"),
                ("client_id", client_id.as_str()),
                ("redirect_uri", REDIRECT),
                ("code_challenge", challenge.as_str()),
                ("code_challenge_method", "S256"),
                ("state", "state-refusal"),
                ("resource", "https://other.example.test/mcp"),
            ])
        ),
        &[],
    );
    assert_eq!(wrong_resource.status, 400);
    assert!(
        log_lines(dir.path()).iter().any(|line| {
            line["phase"] == "GET /authorize" && line["reason"] == "resourceMismatch"
        })
    );
    let wrong_client = client.get_with(
        &format!(
            "/authorize?{}",
            encode_form(&[
                ("response_type", "code"),
                ("client_id", &"C".repeat(43)),
                ("redirect_uri", REDIRECT),
                ("code_challenge", challenge.as_str()),
                ("code_challenge_method", "S256"),
                ("state", "state-refusal"),
                ("resource", resource.as_str()),
            ])
        ),
        &[],
    );
    assert_eq!(wrong_client.status, 400);
    assert!(
        log_lines(dir.path()).iter().any(|line| {
            line["phase"] == "GET /authorize" && line["reason"] == "clientMismatch"
        })
    );

    let consent = client.get_with(&format!("/authorize?{}", encode_form(&base_query)), &[]);
    assert_eq!(consent.status, 200);
    let confirmation = extract_confirmation(&consent.text());
    let form = [
        ("response_type", "code"),
        ("client_id", client_id.as_str()),
        ("redirect_uri", REDIRECT),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("state", "state-refusal"),
        ("resource", resource.as_str()),
        ("pin", armed.pin.as_str()),
        ("confirmation", confirmation.as_str()),
    ];
    let no_confirmation = client.post_form("/authorize", &form[..8], &[]);
    assert_eq!(no_confirmation.status, 400);
    assert!(log_lines(dir.path()).iter().any(|line| {
        line["phase"] == "POST /authorize" && line["reason"] == "confirmationInvalid"
    }));
    for attempt in 1..=4 {
        let wrong_pin = client.post_form(
            "/authorize",
            &[
                ("response_type", "code"),
                ("client_id", client_id.as_str()),
                ("redirect_uri", REDIRECT),
                ("code_challenge", challenge.as_str()),
                ("code_challenge_method", "S256"),
                ("state", "state-refusal"),
                ("resource", resource.as_str()),
                ("pin", "wrong-pin"),
                ("confirmation", confirmation.as_str()),
            ],
            &[],
        );
        assert_eq!(wrong_pin.status, 400, "attempt {attempt}");
    }
    assert!(
        log_lines(dir.path())
            .iter()
            .any(|line| { line["phase"] == "POST /authorize" && line["reason"] == "pinInvalid" })
    );
    let locked = client.post_form(
        "/authorize",
        &[
            ("response_type", "code"),
            ("client_id", client_id.as_str()),
            ("redirect_uri", REDIRECT),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", "state-refusal"),
            ("resource", resource.as_str()),
            ("pin", "wrong-pin"),
            ("confirmation", confirmation.as_str()),
        ],
        &[],
    );
    assert_eq!(locked.status, 400);
    assert!(
        log_lines(dir.path())
            .iter()
            .any(|line| { line["phase"] == "POST /authorize" && line["reason"] == "pinLocked" })
    );

    let rearmed = gateway.arm().expect("re-arm after locked window");
    let reregistered = register_client(&client, &[], "client_secret_post").json();
    let client_id = reregistered["client_id"].as_str().unwrap().to_owned();
    let client_secret = reregistered["client_secret"].as_str().unwrap().to_owned();
    let tokens = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        &client_id,
        &client_secret,
        &rearmed.pin,
        "client_secret_post",
        &[],
        &[],
    );
    let wrong_client_refresh = refresh(
        &client,
        &"D".repeat(43),
        &client_secret,
        &tokens.refresh,
        "client_secret_post",
        None,
        &[],
    );
    assert_eq!(wrong_client_refresh.status, 400);
    assert!(
        log_lines(dir.path())
            .iter()
            .any(|line| { line["phase"] == "POST /token" && line["reason"] == "clientMismatch" })
    );
    let wrong_secret_refresh = refresh(
        &client,
        &client_id,
        &"E".repeat(43),
        &tokens.refresh,
        "client_secret_post",
        None,
        &[],
    );
    assert_eq!(wrong_secret_refresh.status, 400);
    let wrong_resource_refresh = refresh(
        &client,
        &client_id,
        &client_secret,
        &tokens.refresh,
        "client_secret_post",
        Some("https://other.example.test/mcp"),
        &[],
    );
    assert_eq!(wrong_resource_refresh.status, 400);
    assert!(
        log_lines(dir.path())
            .iter()
            .any(|line| { line["phase"] == "POST /token" && line["reason"] == "resourceMismatch" })
    );
    let wrong_token_refresh = refresh(
        &client,
        &client_id,
        &client_secret,
        &"F".repeat(43),
        "client_secret_post",
        None,
        &[],
    );
    assert_eq!(wrong_token_refresh.status, 400);
    assert!(
        log_lines(dir.path())
            .iter()
            .any(|line| { line["phase"] == "POST /token" && line["reason"] == "refreshInvalid" })
    );

    let basic_and_body = client.post_form(
        "/token",
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &tokens.refresh),
            ("client_id", &client_id),
            ("client_secret", &client_secret),
        ],
        &[(
            "Authorization",
            &format!(
                "Basic {}",
                comgu_gemini_gateway::crypto::base64_standard_encode(
                    format!("{client_id}:{client_secret}").as_bytes()
                )
            ),
        )],
    );
    assert_eq!(basic_and_body.status, 401);
    assert_eq!(basic_and_body.json()["error"], "invalid_client");
    let unsupported_grant = client.post_form("/token", &[("grant_type", "password")], &[]);
    assert_eq!(unsupported_grant.status, 400);
    assert_eq!(unsupported_grant.json()["error"], "unsupported_grant_type");
}

#[test]
fn tokens_never_appear_in_logs_or_state_and_files_are_private() {
    let dir = TempDir::new("secrecy");
    let clock = TestClock::new(1_700_000_000_000);
    let proxy = StubProxy::new();
    let gateway = manual_gateway(&dir, &clock, &proxy);
    let client = TestClient::new(gateway.port());
    let armed = gateway.arm().unwrap();
    let registered = register_client(&client, &[], "client_secret_post").json();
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
    let refreshed = refresh(
        &client,
        &client_id,
        &client_secret,
        &tokens.refresh,
        "client_secret_post",
        None,
        &[],
    );
    assert_eq!(refreshed.status, 200);
    let renewed = refreshed.json();
    let new_access = renewed["access_token"].as_str().unwrap().to_owned();
    let new_refresh = renewed["refresh_token"].as_str().unwrap().to_owned();

    let state_raw = std::fs::read_to_string(dir.join("pairing.json")).unwrap();
    let log_raw = std::fs::read_to_string(dir.join("handshake-status.ndjson")).unwrap();
    for secret in [
        tokens.access.as_str(),
        tokens.refresh.as_str(),
        new_access.as_str(),
        new_refresh.as_str(),
        client_secret.as_str(),
        armed.pin.as_str(),
    ] {
        assert!(!state_raw.contains(secret), "state leaked a secret");
        assert!(!log_raw.contains(secret), "log leaked a secret");
    }
    assert!(!log_raw.contains("access_token"));
    assert!(!log_raw.contains("refresh_token"));
    let state = state_json(dir.path());
    assert_eq!(state["version"], 2);
    assert_eq!(state["tokens"][0]["access"].as_str().unwrap().len(), 43);
    assert_eq!(state["tokens"][0]["refresh"].as_str().unwrap().len(), 43);
    assert_eq!(state["clients"][0]["secret"].as_str().unwrap().len(), 43);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.join("pairing.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
    #[cfg(windows)]
    {
        let output = std::process::Command::new("icacls")
            .arg(dir.join("pairing.json"))
            .output()
            .expect("icacls");
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let user = std::env::var("USERNAME").unwrap();
        assert!(text.contains(&user), "current user ACE present: {text}");
        assert!(!text.contains("Everyone"), "no Everyone ACE: {text}");
        assert!(!text.contains("BUILTIN\\Users"), "no Users ACE: {text}");
        assert!(
            !text.contains("Authenticated Users"),
            "no Authenticated Users ACE: {text}"
        );
    }
}

#[test]
fn grouped_pin_retry_form_and_http_limits() {
    let dir = TempDir::new("grouped");
    let clock = TestClock::new(1_700_000_000_000);
    let proxy = StubProxy::new();
    let config = GatewayConfig::new(
        RouteSpec::Manual {
            issuer: MANUAL_ISSUER.to_owned(),
        },
        0,
        dir.path(),
    )
    .with_clock(clock.clock())
    .with_pin_style(PinStyle::Grouped);
    let gateway = RunningGateway::start(config, proxy.clone().into_proxy()).unwrap();
    let client = TestClient::new(gateway.port());
    let armed = gateway.arm().unwrap();
    assert_eq!(armed.pin.len(), 14);
    let registered = register_client(&client, &[], "client_secret_post").json();
    let client_id = registered["client_id"].as_str().unwrap().to_owned();
    let client_secret = registered["client_secret"].as_str().unwrap().to_owned();
    let (_, challenge) = pkce();
    let resource = format!("{MANUAL_ISSUER}/mcp");
    let query = encode_form(&[
        ("response_type", "code"),
        ("client_id", client_id.as_str()),
        ("redirect_uri", REDIRECT),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("state", "state-grouped"),
        ("resource", resource.as_str()),
    ]);
    let consent = client.get(&format!("/authorize?{query}"));
    assert_eq!(consent.status, 200);
    let confirmation = extract_confirmation(&consent.text());
    let wrong = client.post_form(
        "/authorize",
        &[
            ("response_type", "code"),
            ("client_id", client_id.as_str()),
            ("redirect_uri", REDIRECT),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", "state-grouped"),
            ("resource", resource.as_str()),
            ("pin", "0000-0000-0000"),
            ("confirmation", confirmation.as_str()),
        ],
        &[],
    );
    assert_eq!(wrong.status, 400);
    assert!(wrong.text().contains("role=\"alert\""));
    let retry_confirmation = extract_confirmation(&wrong.text());
    let normalized = armed.pin.replace('-', "").to_lowercase();
    let approved = client.post_form(
        "/authorize",
        &[
            ("response_type", "code"),
            ("client_id", client_id.as_str()),
            ("redirect_uri", REDIRECT),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", "state-grouped"),
            ("resource", resource.as_str()),
            ("pin", normalized.as_str()),
            ("confirmation", retry_confirmation.as_str()),
        ],
        &[],
    );
    assert_eq!(
        approved.status,
        200,
        "grouped pin approval: {}",
        approved.text()
    );
    let href = extract_continue_href(&approved.text());
    let url = url::Url::parse(&href).unwrap();
    let code = url
        .query_pairs()
        .find(|(key, _)| key == "code")
        .map(|(_, value)| value.into_owned())
        .unwrap();
    let wrong_verifier = "A".repeat(43);
    let token = client.post_form(
        "/token",
        &[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", REDIRECT),
            ("code_verifier", wrong_verifier.as_str()),
            ("client_id", client_id.as_str()),
            ("client_secret", client_secret.as_str()),
        ],
        &[],
    );
    assert_eq!(token.status, 400, "wrong verifier refused");

    assert_eq!(client.get("/unknown").status, 404);
    assert_eq!(client.get("/mcp").status, 401);
    assert_eq!(
        client
            .post_raw("/register", "text/plain", b"{}", &[])
            .status,
        400
    );
    assert_eq!(
        client
            .post_raw(
                "/token",
                "application/x-www-form-urlencoded",
                b"grant_type=refresh_token&grant_type=refresh_token",
                &[]
            )
            .status,
        400
    );
    let oversized = vec![b'a'; 9000];
    assert_eq!(
        client
            .post_raw(
                "/token",
                "application/x-www-form-urlencoded",
                &oversized,
                &[]
            )
            .status,
        400
    );
}

#[test]
fn http_head_and_mcp_body_limits_are_enforced() {
    use std::io::{Read, Write};
    use std::net::TcpStream;

    let dir = TempDir::new("http-limits");
    let clock = TestClock::new(1_700_000_000_000);
    let proxy = StubProxy::new();
    let gateway = manual_gateway(&dir, &clock, &proxy);
    let client = TestClient::new(gateway.port());
    let raw_head = |request: &str| -> (u16, Value) {
        let mut stream = TcpStream::connect(("127.0.0.1", gateway.port())).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(15)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        stream.flush().unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).unwrap();
        let split = raw
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("response head separator");
        let head_text = String::from_utf8_lossy(&raw[..split]).into_owned();
        let status = head_text
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|value| value.parse::<u16>().ok())
            .unwrap_or(0);
        let body: Value = serde_json::from_slice(&raw[split + 4..]).unwrap();
        (status, body)
    };

    let pad = "a".repeat(17 * 1024);
    let oversized_head = client.get_with("/", &[("X-Pad", pad.as_str())]);
    assert_eq!(oversized_head.status, 431);
    assert_eq!(oversized_head.json()["error"], "headers_too_large");

    let oversized_mcp = raw_head(&format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        gateway.port(),
        64 * 1024 + 1
    ));
    assert_eq!(oversized_mcp.0, 413);
    assert_eq!(oversized_mcp.1["error"], "payload_too_large");

    let chunked_over = raw_head(&format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n10001\r\n",
        gateway.port()
    ));
    assert_eq!(chunked_over.0, 413);
    assert_eq!(chunked_over.1["error"], "payload_too_large");

    let malformed_chunk = raw_head(&format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\nzz\r\n",
        gateway.port()
    ));
    assert_eq!(malformed_chunk.0, 400);
    assert_eq!(malformed_chunk.1["error"], "invalid_request");

    let long_target = client.get(&format!("/{}", "a".repeat(5000)));
    assert_eq!(long_target.status, 404);

    let normal = client.get("/.well-known/oauth-authorization-server");
    assert_eq!(normal.status, 200);
}

#[test]
fn adding_account_after_window_expiry_keeps_existing_account_authority() {
    let dir = TempDir::new("add-account-authority");
    let clock = TestClock::new(1_700_000_000_000);
    let proxy = StubProxy::new();
    let gateway = manual_gateway(&dir, &clock, &proxy);
    let client = TestClient::new(gateway.port());
    let armed = gateway.arm_manual().expect("arm manual pairing");
    let manual = armed.client.clone().expect("manual client");
    let tokens = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        &manual.client_id,
        &manual.client_secret,
        &armed.pin,
        "client_secret_basic",
        &[],
        &[],
    );
    assert_eq!(
        client
            .mcp(Some(&tokens.access), &mcp_rpc(1, "tools/list"), &[])
            .status,
        200
    );
    let admitted = proxy.authorities().pop().expect("admitted authority");
    let grant = proxy.pairing_grant();
    assert!(admitted.lifetime_current_for(&grant));
    assert!(admitted.is_current_for(&grant));
    clock.advance(PAIR_TTL_MS + 1);
    let added = gateway.arm_manual().expect("add another account");
    assert!(added.client.is_some());
    assert!(
        admitted.lifetime_current_for(&grant),
        "adding an account must not retire an existing account's running command"
    );
    assert!(admitted.is_current_for(&grant));
    let registered = register_client(&client, &[], "client_secret_post");
    assert_eq!(registered.status, 201, "register: {}", registered.text());
    clock.advance(ACCESS_TTL_MS);
    assert!(!admitted.is_current_for(&grant));
    assert!(
        admitted.lifetime_current_for(&grant),
        "existing account keeps its monitored lifetime after access expiry"
    );
    assert_eq!(
        client
            .mcp(Some(&tokens.access), &mcp_rpc(2, "tools/list"), &[])
            .status,
        401
    );
    assert_eq!(gateway.accounts().unwrap().len(), 1);
}

#[test]
fn registering_second_client_keeps_first_authorizable() {
    let dir = TempDir::new("pending-dcr-order");
    let clock = TestClock::new(1_700_000_000_000);
    let proxy = StubProxy::new();
    let gateway = manual_gateway(&dir, &clock, &proxy);
    let client = TestClient::new(gateway.port());
    let armed = gateway.arm().expect("arm pairing");
    let first = register_client(&client, &[], "client_secret_post").json();
    let second = register_client(&client, &[], "client_secret_post").json();
    let first_id = first["client_id"].as_str().unwrap().to_owned();
    let first_secret = first["client_secret"].as_str().unwrap().to_owned();
    let second_id = second["client_id"].as_str().unwrap().to_owned();
    let second_secret = second["client_secret"].as_str().unwrap().to_owned();
    let first_tokens = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        &first_id,
        &first_secret,
        &armed.pin,
        "client_secret_post",
        &[],
        &[],
    );
    let second_tokens = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        &second_id,
        &second_secret,
        &armed.pin,
        "client_secret_post",
        &[],
        &[],
    );
    assert_eq!(
        client
            .mcp(Some(&first_tokens.access), &mcp_rpc(1, "tools/list"), &[])
            .status,
        200
    );
    assert_eq!(
        client
            .mcp(Some(&second_tokens.access), &mcp_rpc(2, "tools/list"), &[])
            .status,
        200
    );
    assert_eq!(gateway.accounts().unwrap().len(), 2);
}

#[test]
fn multi_account_http_flow_isolates_tokens_and_revokes_one_account() {
    let dir = TempDir::new("multi-account");
    let clock = TestClock::new(1_700_000_000_000);
    let proxy = StubProxy::new();
    let gateway = manual_gateway(&dir, &clock, &proxy);
    let client = TestClient::new(gateway.port());
    let armed = gateway.arm_manual().expect("arm manual pairing");
    let manual = armed.client.clone().expect("manual client");
    let registered = register_client(&client, &[], "client_secret_post").json();
    let dcr_id = registered["client_id"].as_str().unwrap().to_owned();
    let dcr_secret = registered["client_secret"].as_str().unwrap().to_owned();
    let manual_tokens = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        &manual.client_id,
        &manual.client_secret,
        &armed.pin,
        "client_secret_basic",
        &[],
        &[],
    );
    let dcr_tokens = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        &dcr_id,
        &dcr_secret,
        &armed.pin,
        "client_secret_post",
        &[],
        &[],
    );
    assert_eq!(gateway.accounts().unwrap().len(), 2);
    assert!(gateway.status().unwrap().paired);
    let manual_principal = client
        .mcp(Some(&manual_tokens.access), &mcp_rpc(1, "tools/list"), &[])
        .json()["result"]["principal"]
        .as_str()
        .unwrap()
        .to_owned();
    let dcr_principal = client
        .mcp(Some(&dcr_tokens.access), &mcp_rpc(2, "tools/list"), &[])
        .json()["result"]["principal"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(manual_principal, dcr_principal);
    let refreshed = refresh(
        &client,
        &manual.client_id,
        &manual.client_secret,
        &manual_tokens.refresh,
        "client_secret_basic",
        None,
        &[],
    );
    assert_eq!(refreshed.status, 200);
    let renewed = refreshed.json();
    let renewed_access = renewed["access_token"].as_str().unwrap().to_owned();
    assert_eq!(
        client
            .mcp(Some(&renewed_access), &mcp_rpc(3, "tools/list"), &[])
            .status,
        200
    );
    assert_eq!(
        client
            .mcp(Some(&dcr_tokens.access), &mcp_rpc(4, "tools/list"), &[])
            .status,
        200
    );
    assert!(gateway.revoke_client(&dcr_id).unwrap());
    assert_eq!(
        client
            .mcp(Some(&dcr_tokens.access), &mcp_rpc(5, "tools/list"), &[])
            .status,
        401
    );
    assert_eq!(
        client
            .mcp(Some(&renewed_access), &mcp_rpc(6, "tools/list"), &[])
            .status,
        200
    );
    let accounts = gateway.accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(
        accounts[0].client_id_prefix,
        manual.client_id.chars().take(8).collect::<String>()
    );
    assert!(gateway.revoke_account(&accounts[0].account_id).unwrap());
    assert_eq!(
        client
            .mcp(Some(&renewed_access), &mcp_rpc(7, "tools/list"), &[])
            .status,
        401
    );
    assert!(!gateway.status().unwrap().paired);
    assert!(gateway.accounts().unwrap().is_empty());
    assert_eq!(
        gateway.revoke_account("not-a-digest").unwrap_err(),
        GatewayError::Rejected(comgu_gemini_gateway::Rejection::InvalidRequest)
    );
    let state = state_json(dir.path());
    assert_eq!(state["version"], 2);
    assert!(state.get("paired").is_none());
    assert!(
        state
            .get("tokens")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
    );
}

#[test]
fn multi_account_cap_refuses_ninth_exchange_and_owner_arm() {
    let dir = TempDir::new("multi-cap");
    let clock = TestClock::new(1_700_000_000_000);
    let proxy = StubProxy::new();
    let gateway = manual_gateway(&dir, &clock, &proxy);
    let client = TestClient::new(gateway.port());
    let armed = gateway.arm().expect("arm DCR window");
    let mut clients = Vec::new();
    for _ in 0..=MAX_ACCOUNTS {
        let registered = register_client(&client, &[], "client_secret_post").json();
        let id = registered["client_id"].as_str().unwrap().to_owned();
        let secret = registered["client_secret"].as_str().unwrap().to_owned();
        let (code, verifier) = authorize_code(&client, MANUAL_ISSUER, &id, &armed.pin, &[], &[]);
        clients.push((id, secret, code, verifier));
    }
    let mut tokens = Vec::new();
    for (id, secret, code, verifier) in clients.iter().take(MAX_ACCOUNTS) {
        let response = exchange_code(
            &client,
            id,
            secret,
            code,
            verifier,
            "client_secret_post",
            &[],
        );
        assert_eq!(response.status, 200, "exchange: {}", response.text());
        let json = response.json();
        tokens.push((
            json["access_token"].as_str().unwrap().to_owned(),
            json["refresh_token"].as_str().unwrap().to_owned(),
        ));
    }
    assert_eq!(gateway.accounts().unwrap().len(), MAX_ACCOUNTS);
    let (ninth_id, ninth_secret, ninth_code, ninth_verifier) = &clients[MAX_ACCOUNTS];
    let ninth = exchange_code(
        &client,
        ninth_id,
        ninth_secret,
        ninth_code,
        ninth_verifier,
        "client_secret_post",
        &[],
    );
    assert_eq!(ninth.status, 400);
    assert_eq!(ninth.json()["error"], "invalid_grant");
    assert_eq!(
        gateway.arm_manual().unwrap_err(),
        GatewayError::Rejected(comgu_gemini_gateway::Rejection::AccountLimit)
    );
    assert_eq!(
        gateway.arm().unwrap_err(),
        GatewayError::Rejected(comgu_gemini_gateway::Rejection::AccountLimit)
    );
    assert_eq!(
        register_client(&client, &[], "client_secret_post").status,
        400
    );
    let accounts = gateway.accounts().unwrap();
    let first = accounts[0].clone();
    let first_index = clients
        .iter()
        .position(|(id, ..)| id.chars().take(8).collect::<String>() == first.client_id_prefix)
        .expect("first account client");
    assert!(gateway.revoke_account(&first.account_id).unwrap());
    let ninth = exchange_code(
        &client,
        ninth_id,
        ninth_secret,
        ninth_code,
        ninth_verifier,
        "client_secret_post",
        &[],
    );
    assert_eq!(ninth.status, 200, "ninth after revoke: {}", ninth.text());
    let ninth_json = ninth.json();
    let ninth_access = ninth_json["access_token"].as_str().unwrap();
    assert_eq!(
        client
            .mcp(Some(ninth_access), &mcp_rpc(1, "tools/list"), &[])
            .status,
        200
    );
    assert_eq!(gateway.accounts().unwrap().len(), MAX_ACCOUNTS);
    assert_eq!(
        client
            .mcp(Some(&tokens[first_index].0), &mcp_rpc(2, "tools/list"), &[])
            .status,
        401
    );
}

#[test]
fn per_client_missing_token_is_no_tokens_while_other_account_refreshes() {
    let dir = TempDir::new("per-client-no-tokens");
    let clock = TestClock::new(1_700_000_000_000);
    let proxy = StubProxy::new();
    let gateway = manual_gateway(&dir, &clock, &proxy);
    let client = TestClient::new(gateway.port());
    let armed = gateway.arm_manual().expect("arm manual pairing");
    let manual = armed.client.clone().expect("manual client");
    let registered = register_client(&client, &[], "client_secret_post").json();
    let dcr_id = registered["client_id"].as_str().unwrap().to_owned();
    let dcr_secret = registered["client_secret"].as_str().unwrap().to_owned();
    let manual_tokens = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        &manual.client_id,
        &manual.client_secret,
        &armed.pin,
        "client_secret_basic",
        &[],
        &[],
    );
    let dcr_tokens = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        &dcr_id,
        &dcr_secret,
        &armed.pin,
        "client_secret_post",
        &[],
        &[],
    );
    let mut state = state_json(dir.path());
    state["tokens"]
        .as_array_mut()
        .unwrap()
        .retain(|token| token["clientId"].as_str() != Some(dcr_id.as_str()));
    std::fs::write(
        dir.join("pairing.json"),
        serde_json::to_vec(&state).unwrap(),
    )
    .unwrap();
    let missing = refresh(
        &client,
        &dcr_id,
        &dcr_secret,
        &dcr_tokens.refresh,
        "client_secret_post",
        None,
        &[],
    );
    assert_eq!(missing.status, 400);
    assert_eq!(missing.json()["error"], "invalid_grant");
    assert!(log_lines(dir.path()).iter().any(|line| {
        line["phase"] == "POST /token"
            && line["refreshGrant"] == true
            && line["accepted"] == false
            && line["reason"] == "noTokens"
    }));
    let refreshed = refresh(
        &client,
        &manual.client_id,
        &manual.client_secret,
        &manual_tokens.refresh,
        "client_secret_basic",
        None,
        &[],
    );
    assert_eq!(refreshed.status, 200);
    let renewed = refreshed.json();
    assert_eq!(
        client
            .mcp(
                Some(renewed["access_token"].as_str().unwrap()),
                &mcp_rpc(1, "tools/list"),
                &[]
            )
            .status,
        200
    );
}

#[test]
fn v1_state_migrates_through_http_flow() {
    let dir = TempDir::new("v1-http");
    let clock = TestClock::new(1_700_000_000_000);
    let proxy = StubProxy::new();
    let gateway = manual_gateway(&dir, &clock, &proxy);
    let client = TestClient::new(gateway.port());
    let armed = gateway.arm().expect("arm DCR window");
    let registered = register_client(&client, &[], "client_secret_post").json();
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
    let state = state_json(dir.path());
    let legacy = serde_json::json!({
        "version": 1,
        "issuer": state["issuer"],
        "routeKind": state["routeKind"],
        "grantScope": state["grantScope"],
        "redirect": state["redirect"],
        "pair": null,
        "client": {
            "id": state["clients"][0]["id"],
            "secret": state["clients"][0]["secret"],
            "authMethod": state["clients"][0]["authMethod"],
            "manual": state["clients"][0]["manual"],
            "redirects": state["clients"][0]["redirects"],
        },
        "code": null,
        "paired": true,
        "tokens": {
            "access": state["tokens"][0]["access"],
            "accessUntil": state["tokens"][0]["accessUntil"],
            "refresh": state["tokens"][0]["refresh"],
            "refreshUntil": state["tokens"][0]["refreshUntil"],
        },
    });
    std::fs::write(
        dir.join("pairing.json"),
        serde_json::to_vec(&legacy).unwrap(),
    )
    .unwrap();
    drop(gateway);
    let gateway = manual_gateway(&dir, &clock, &proxy);
    let client = TestClient::new(gateway.port());
    let status = gateway.status().unwrap();
    assert!(status.paired && status.has_tokens && status.resumable);
    assert_eq!(gateway.accounts().unwrap().len(), 1);
    assert_eq!(
        client
            .mcp(Some(&tokens.access), &mcp_rpc(1, "tools/list"), &[])
            .status,
        200
    );
    let refreshed = refresh(
        &client,
        &client_id,
        &client_secret,
        &tokens.refresh,
        "client_secret_post",
        None,
        &[],
    );
    assert_eq!(refreshed.status, 200);
    let state = state_json(dir.path());
    assert_eq!(state["version"], 2);
    assert_eq!(state["tokens"][0]["clientId"], client_id);
    assert!(state.get("paired").is_none());
}
