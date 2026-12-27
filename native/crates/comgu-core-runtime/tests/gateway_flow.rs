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
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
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
    assert_eq!(rpc["result"]["serverInfo"]["name"], "ComGu Gemini");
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
    assert!(names.contains(&"write_stdin".to_owned()), "{names:?}");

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

    // A genuine OAuth bearer still does not establish local native window
    // consent: without a wired desktop backend the desktop tools stay
    // unregistered, while the shared Core command tools are dispatched.
    for tool in ["observe", "computer"] {
        let refused = client.mcp(
            Some(&tokens.access),
            &call_body(json!(12), tool, json!({})),
            &[],
        );
        assert_eq!(refused.status, 200);
        assert_eq!(
            refused.rpc()["error"]["message"],
            format!("Tool {tool} not found")
        );
        let no_bearer = client.mcp(None, &call_body(json!(13), tool, json!({})), &[]);
        assert_eq!(no_bearer.status, 401);
    }
    for tool in ["exec_command", "write_stdin"] {
        let dispatched = client.mcp(
            Some(&tokens.access),
            &call_body(json!(12), tool, json!({})),
            &[],
        );
        assert_eq!(dispatched.status, 200);
        assert_ne!(
            dispatched.rpc()["error"]["message"],
            format!("Tool {tool} not found"),
            "{}",
            dispatched.text()
        );
        let no_bearer = client.mcp(None, &call_body(json!(13), tool, json!({})), &[]);
        assert_eq!(no_bearer.status, 401);
    }

    let unauth = client.mcp(None, &list_body(), &[]);
    assert_eq!(unauth.status, 401);
    assert!(unauth.header("www-authenticate").is_some());

    let state_dir = profile.join(GATEWAY_STATE_DIR);
    let state = state_json(&state_dir);
    assert_eq!(state["version"], 2);
    let stored = state["tokens"][0].as_object().expect("token record");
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
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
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
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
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

/// Exercise the actual Core composition: pairing, stable restart, scope
/// edits while stopped, safe re-pair, and replacement at the same pathname.
/// No Google account, public tunnel or user directory is involved.
#[cfg(unix)]
#[test]
fn real_core_pairing_tracks_exact_grant_and_revoke_regrant_epoch() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, Settings, SettingsEdit};
    use comgu_profile::ProfileLease;
    use std::fs;

    let scratch = Scratch::new("scope");
    let profile = scratch.profile();
    let root = scratch.dir("project");
    let configure = |shared: bool| {
        let _lease = ProfileLease::try_acquire(&profile).unwrap();
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: "project".into(),
                chatgpt: shared,
            },
        )
        .unwrap();
    };
    {
        let _lease = ProfileLease::try_acquire(&profile).unwrap();
        Settings::edit(&profile, SettingsEdit::Add(root.clone())).unwrap();
    }
    configure(true);
    let start = |restore: bool| {
        let lease = ProfileLease::try_acquire(&profile).unwrap();
        let route = if restore {
            GeminiGatewayConfig::restore(0)
        } else {
            GeminiGatewayConfig::start(
                RouteSpec::Manual {
                    issuer: MANUAL_ISSUER.into(),
                },
                0,
            )
        };
        CoreRuntime::start(
            CoreRuntimeConfig::new(&profile)
                .with_connections(ConnectionConfig::new().with_gateway(route)),
            lease,
        )
        .unwrap()
    };
    let pair = |runtime: &CoreRuntime| {
        let client = TestClient::new(runtime.gateway_port().unwrap());
        let pin = runtime.gateway().unwrap().arm().unwrap().pin;
        let registered = register_client(&client, &[], "client_secret_post").json();
        let id = registered["client_id"].as_str().unwrap().to_owned();
        let secret = registered["client_secret"].as_str().unwrap().to_owned();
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
        (id, secret, tokens.access, tokens.refresh)
    };
    let runtime = start(false);
    let (id, secret, access, refresh_token) = pair(&runtime);
    runtime.gateway().unwrap().save_route("project").unwrap();
    runtime.shutdown();
    configure(true); // No-op: a genuine unchanged approval survives.
    let runtime = start(true);
    let client = TestClient::new(runtime.gateway_port().unwrap());
    assert_eq!(client.mcp(Some(&access), &list_body(), &[]).status, 200);
    let next = refresh(
        &client,
        &id,
        &secret,
        &refresh_token,
        "client_secret_post",
        None,
        &[],
    );
    assert_eq!(next.status, 200);
    let renewed = next.json();
    // Same ordering used by the desktop controller: edit under the active
    // owner lease, then drain. The old listener must already refuse access.
    Settings::edit(
        &profile,
        SettingsEdit::Share {
            alias: "project".into(),
            chatgpt: false,
        },
    )
    .unwrap();
    assert_eq!(
        client
            .mcp(renewed["access_token"].as_str(), &list_body(), &[])
            .status,
        401
    );
    assert_eq!(
        refresh(
            &client,
            &id,
            &secret,
            renewed["refresh_token"].as_str().unwrap(),
            "client_secret_post",
            None,
            &[]
        )
        .status,
        400
    );
    assert!(runtime.gateway().unwrap().arm().is_err());
    assert!(!runtime.gateway().unwrap().status().unwrap().paired);
    assert!(!runtime.gateway().unwrap().can_resume().unwrap());
    runtime.shutdown();

    configure(true); // Same final state, different authorization generation.
    let runtime = start(true);
    let client = TestClient::new(runtime.gateway_port().unwrap());
    assert_eq!(
        client
            .mcp(renewed["access_token"].as_str(), &list_body(), &[])
            .status,
        401
    );
    let denied = refresh(
        &client,
        &id,
        &secret,
        renewed["refresh_token"].as_str().unwrap(),
        "client_secret_post",
        None,
        &[],
    );
    assert_eq!(denied.status, 400);
    let (_, _, second_access, _) = pair(&runtime);
    runtime.shutdown();

    // Different underlying directory, same canonical path, alias, mode and generation.
    fs::rename(&root, scratch.path.join("previous-project")).unwrap();
    fs::create_dir(&root).unwrap();
    let runtime = start(true);
    let client = TestClient::new(runtime.gateway_port().unwrap());
    assert_eq!(
        client.mcp(Some(&second_access), &list_body(), &[]).status,
        401
    );
    runtime.shutdown();
}

/// Private synthetic loopback checks. The raw Gemini route credential is
/// derived from the shared Core+Desktop grant, so any change to that grant
/// retires the old token while ChatGPT's Core/Desktop credentials stay.
#[cfg(unix)]
#[test]
fn raw_gemini_credential_tracks_scope_and_live_revocation() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, RouteTokens, Settings, SettingsEdit};
    use comgu_profile::ProfileLease;
    let scratch = Scratch::new("raw-scope");
    let profile = scratch.profile();
    {
        let _lease = ProfileLease::try_acquire(&profile).unwrap();
        let alpha = scratch.dir("alpha");
        let beta = scratch.dir("beta");
        scratch.file("alpha/data.txt", b"alpha fixture\n");
        scratch.file("beta/data.txt", b"beta fixture\n");
        Settings::edit(&profile, SettingsEdit::Add(alpha)).unwrap();
        Settings::edit(&profile, SettingsEdit::Add(beta)).unwrap();
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: "alpha".into(),
                chatgpt: true,
            },
        )
        .unwrap();
        RouteTokens::load_or_create(&profile).unwrap();
    }
    let legacy = RouteTokens::load(&profile).unwrap();
    let start = || {
        let lease = ProfileLease::try_acquire(&profile).unwrap();
        CoreRuntime::start(CoreRuntimeConfig::new(&profile), lease).unwrap()
    };
    let path = |token: &str| format!("/mcp/gemini/{token}");
    let read = |runtime: &CoreRuntime, token: &str, alias: &str| {
        support::post_json(
            runtime.mcp_port().unwrap(),
            &path(token),
            &call_body(
                json!(1),
                "read",
                json!({"paths":[format!("/{alias}/data.txt")]}),
            ),
        )
    };

    let runtime = start();
    let initial = runtime.route_tokens().clone();
    assert_eq!(read(&runtime, legacy.gemini(), "alpha").status, 404);
    assert_eq!(legacy.core(), initial.core());
    assert_eq!(legacy.desktop(), initial.desktop());
    assert!(
        read(&runtime, initial.gemini(), "alpha")
            .rpc()
            .to_string()
            .contains("alpha fixture")
    );
    Settings::edit(
        &profile,
        SettingsEdit::Permission {
            name: "programs".into(),
            enabled: false,
        },
    )
    .unwrap();
    // Disabling the shared command permission changes the shared grant, so
    // the running listener refuses the old authority and the next start
    // rotates the Gemini route token derived from it.
    let refused = read(&runtime, initial.gemini(), "alpha");
    assert_eq!(refused.status, 200);
    let rpc = refused.rpc();
    assert_eq!(rpc["result"]["isError"], true, "{rpc}");
    assert_eq!(
        rpc["result"]["content"][0]["text"],
        comgu_files::OWNER_AUTHORITY_REVOKED
    );
    assert_eq!(
        support::tool_names(&support::post_json(
            runtime.mcp_port().unwrap(),
            &path(initial.gemini()),
            &support::list_body(false)
        )),
        [
            "read",
            "view_image",
            "apply_patch",
            "exec_command",
            "write_stdin"
        ]
    );
    runtime.shutdown();

    let runtime = start();
    let after_permission = runtime.route_tokens().clone();
    assert_ne!(after_permission.gemini(), initial.gemini());
    assert_eq!(after_permission.core(), initial.core());
    assert_eq!(after_permission.desktop(), initial.desktop());
    assert_eq!(read(&runtime, initial.gemini(), "alpha").status, 404);
    assert!(
        read(&runtime, after_permission.gemini(), "alpha")
            .rpc()
            .to_string()
            .contains("alpha fixture")
    );
    Settings::edit(
        &profile,
        SettingsEdit::Share {
            alias: "alpha".into(),
            chatgpt: false,
        },
    )
    .unwrap();
    let refused = read(&runtime, after_permission.gemini(), "alpha");
    assert_eq!(refused.status, 200);
    assert_eq!(
        refused.rpc()["result"]["content"][0]["text"],
        comgu_files::OWNER_AUTHORITY_REVOKED
    );
    Settings::edit(
        &profile,
        SettingsEdit::Share {
            alias: "beta".into(),
            chatgpt: true,
        },
    )
    .unwrap();
    assert_eq!(
        read(&runtime, after_permission.gemini(), "alpha").rpc()["result"]["content"][0]["text"],
        comgu_files::OWNER_AUTHORITY_REVOKED
    );
    runtime.shutdown();

    let runtime = start();
    let replacement = runtime.route_tokens().clone();
    assert_ne!(replacement.gemini(), after_permission.gemini());
    assert_eq!(replacement.core(), initial.core());
    assert_eq!(replacement.desktop(), initial.desktop());
    assert_eq!(
        read(&runtime, after_permission.gemini(), "beta").status,
        404
    );
    assert!(
        read(&runtime, replacement.gemini(), "beta")
            .rpc()
            .to_string()
            .contains("beta fixture")
    );
    runtime.shutdown();
}

/// Actual OAuth -> shared Core backend over local loopback. A legacy v2
/// pairing scope is refused after upgrade; a fresh owner PIN grants the
/// shared Core+Desktop tools and the same approved roots as ChatGPT.
#[cfg(unix)]
#[test]
fn gemini_oauth_gateway_exposes_shared_core_tools_and_invalidates_old_pairing() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, RouteTokens, Settings, SettingsEdit};
    use comgu_gemini_gateway::crypto::{
        base64_standard_encode, digest_b64, hex, opaque_token, sha256,
    };
    use comgu_gemini_gateway::{
        AuthRequest, ExchangeRequest, PairingGrant, PairingStore, PinStyle, RouteKind,
    };
    use comgu_profile::ProfileLease;
    use std::os::unix::fs::DirBuilderExt;

    const MODERN: &str = "2026-07-28";
    const PNG: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4,
        0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15, 0, 1, 5,
        1, 1, 39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    let scratch = Scratch::new("image-pairing-upgrade");
    let profile = scratch.profile();
    let clock = TestClock::new(1_700_000_000_000);
    let lease = ProfileLease::try_acquire(&profile).unwrap();
    let alpha = scratch.dir("alpha");
    let beta = scratch.dir("beta");
    let private = scratch.file("private/pixel.png", PNG);
    scratch.file("alpha/pixel.png", PNG);
    scratch.file("beta/pixel.png", PNG);
    for root in [&alpha, &beta] {
        Settings::edit(&profile, SettingsEdit::Add(root.clone())).unwrap();
    }

    // Seed a legacy v2 pairing scope. The new shared grant digest differs,
    // so the old access/refresh and raw Gemini token must be refused.
    let old_scope = sha256(b"comgu:gemini-workspace-grant:read-find:v2");
    let old_routes = RouteTokens::load_or_create(&profile).unwrap();
    comgu_gemini_gateway::state::write_private_atomic(
        &profile.join("mcp-routes.json"),
        &serde_json::to_vec(&json!({
            "version":1, "core":old_routes.core(), "desktop":old_routes.desktop(),
            "gemini":old_routes.gemini(), "geminiGrantScope":hex(&old_scope),
        }))
        .unwrap(),
    )
    .unwrap();
    let state_dir = profile.join(GATEWAY_STATE_DIR);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&state_dir)
        .unwrap();
    let old_store = PairingStore::new(
        state_dir.join("pairing.json"),
        MANUAL_ISSUER,
        RouteKind::Manual,
        PairingGrant::new(old_scope, || true),
        PinStyle::Opaque,
        clock.clock(),
    );
    let armed = old_store.arm(true).unwrap();
    let old_client = armed.client.unwrap();
    let verifier = opaque_token().unwrap();
    let auth = AuthRequest {
        response_type: "code".into(),
        client_id: old_client.client_id.clone(),
        redirect_uri: REDIRECT.into(),
        code_challenge: digest_b64(verifier.as_bytes()),
        code_challenge_method: "S256".into(),
        state: "fixture-old-text-scope".into(),
        resource: Some(format!("{MANUAL_ISSUER}/mcp")),
    };
    let code = old_store.authorize(&auth, &armed.pin).unwrap();
    let old = old_store
        .exchange(&ExchangeRequest {
            client_id: old_client.client_id.clone(),
            client_secret: old_client.client_secret.clone(),
            auth_method: "client_secret_basic".into(),
            code,
            verifier,
            redirect_uri: auth.redirect_uri,
            resource: auth.resource,
        })
        .unwrap();
    assert!(old_store.verify(&old.access_token).unwrap());
    drop(old_store);

    let runtime = CoreRuntime::start(
        CoreRuntimeConfig::new(&profile)
            .with_connections(ConnectionConfig::new().with_gateway(manual_gateway(&clock))),
        lease,
    )
    .unwrap();
    assert_eq!(
        runtime.connections().gateway,
        ConnectionStatus::running(
            "Gemini connector pairing was revoked because the Gemini grant changed — re-pair"
        )
    );
    let log_text = std::fs::read_to_string(profile.join("core.log")).unwrap();
    assert!(
        log_text.contains("gemini_pairing_revoked reason=grant_changed"),
        "{log_text}"
    );
    let gateway = runtime.gateway().unwrap();
    let client = TestClient::new(gateway.port());
    assert_eq!(
        client
            .mcp(Some(&old.access_token), &list_body(), &[])
            .status,
        401
    );
    assert_eq!(
        refresh(
            &client,
            &old_client.client_id,
            &old_client.client_secret,
            &old.refresh_token,
            "client_secret_basic",
            None,
            &[],
        )
        .status,
        400
    );
    let routes = runtime.route_tokens();
    assert_ne!(routes.gemini(), old_routes.gemini());
    assert_eq!(routes.core(), old_routes.core());
    assert_eq!(routes.desktop(), old_routes.desktop());
    let raw_port = runtime.mcp_port().unwrap();
    assert_eq!(
        support::post_json(
            raw_port,
            &format!("/mcp/gemini/{}", old_routes.gemini()),
            &call_body(json!(1), "view_image", json!({"path":"/alpha/pixel.png"}))
        )
        .status,
        404
    );

    let pin = gateway.arm().unwrap().pin;
    let registration = register_client(&client, &[], "client_secret_post").json();
    let tokens = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        registration["client_id"].as_str().unwrap(),
        registration["client_secret"].as_str().unwrap(),
        &pin,
        "client_secret_post",
        &[],
        &[],
    );
    let expected = base64_standard_encode(PNG);
    let list = client.mcp(Some(&tokens.access), &list_body(), &[]).rpc();
    let names: Vec<_> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "read",
            "view_image",
            "apply_patch",
            "exec_command",
            "write_stdin"
        ]
    );
    for modern in [false, true] {
        let call = |args| {
            let mut request = call_body(json!(52), "view_image", args);
            let headers = if modern {
                request["params"]["_meta"] = json!({
                    "io.modelcontextprotocol/protocolVersion": MODERN,
                    "io.modelcontextprotocol/clientCapabilities": {}
                });
                vec![
                    ("Mcp-Protocol-Version", MODERN),
                    ("Mcp-Method", "tools/call"),
                    ("Mcp-Name", "view_image"),
                ]
            } else {
                Vec::new()
            };
            let response = client.mcp(Some(&tokens.access), &request, &headers);
            assert_eq!(response.status, 200);
            assert_eq!(
                response.header("content-type"),
                Some(if modern {
                    "application/json"
                } else {
                    "text/event-stream"
                })
            );
            let rpc = response.rpc();
            assert_eq!(rpc["jsonrpc"], "2.0");
            assert_eq!(rpc["id"], 52);
            rpc
        };
        for path in ["/alpha/pixel.png", "/beta/pixel.png"] {
            let good = call(json!({"path": path}));
            assert_eq!(good["result"]["content"][0]["type"], "image");
            assert_eq!(good["result"]["content"][0]["mimeType"], "image/png");
            assert_eq!(good["result"]["content"][0]["data"], expected);
            assert_ne!(good["result"]["isError"], true);
        }
        let denied = call(json!({"path": private.to_string_lossy()}));
        assert_eq!(denied["result"]["isError"], true);
        assert!(!denied.to_string().contains(&expected));
    }
    let read = client
        .mcp(
            Some(&tokens.access),
            &call_body(json!(53), "read", json!({"paths":["/alpha/pixel.png"]})),
            &[],
        )
        .rpc();
    assert_ne!(read["result"]["isError"], true, "{read}");
    assert!(
        read["result"]["content"]
            .as_array()
            .unwrap()
            .iter()
            .any(|part| part["type"] == "image" && part["data"] == expected),
        "{read}"
    );
    let patch = client
        .mcp(
            Some(&tokens.access),
            &call_body(
                json!(54),
                "apply_patch",
                json!({"patch":"*** Begin Patch\n*** Add File: /alpha/gateway.txt\n+gateway\n*** End Patch"}),
            ),
            &[],
        )
        .rpc();
    assert_ne!(patch["result"]["isError"], true, "{patch}");
    assert_eq!(
        std::fs::read(alpha.join("gateway.txt")).unwrap(),
        b"gateway\n"
    );

    Settings::edit(
        &profile,
        SettingsEdit::Permission {
            name: "read".into(),
            enabled: false,
        },
    )
    .unwrap();
    let body = call_body(json!(3), "view_image", json!({"path":"/alpha/pixel.png"}));
    assert_eq!(client.mcp(Some(&tokens.access), &body, &[]).status, 401);
    let raw_refused = support::post_json(
        raw_port,
        support::url_path(runtime.gemini_url().unwrap(), raw_port),
        &body,
    );
    assert_eq!(raw_refused.status, 200);
    assert_eq!(
        raw_refused.rpc()["result"]["content"][0]["text"],
        comgu_files::OWNER_AUTHORITY_REVOKED
    );
    assert!(runtime.shutdown().completed());
}

/// Linux exposes the actual Core V4A update engine through the shared
/// Core grant; Gemini uses the same edit authority as ChatGPT.
#[cfg(target_os = "linux")]
#[test]
fn linux_generic_patch_uses_shared_core_edit_grant() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, Settings, SettingsEdit};
    use comgu_profile::ProfileLease;
    let scratch = Scratch::new("gemini-generic-edit");
    let profile = scratch.profile();
    let project = scratch.dir("project");
    let docs = scratch.dir("docs");
    let a = scratch.file("project/a.txt", b"before-a\n");
    let b = scratch.file("project/b.txt", b"before-b\n");
    let other = scratch.file("docs/read.txt", b"shared-docs\n");
    let secret = scratch.file("outside.txt", b"outside\n");
    let lease = ProfileLease::try_acquire(&profile).unwrap();
    for root in [project, docs] {
        Settings::edit(&profile, SettingsEdit::Add(root)).unwrap();
    }
    let clock = TestClock::new(1_700_000_000_000);
    let runtime = CoreRuntime::start(
        CoreRuntimeConfig::new(&profile)
            .with_connections(ConnectionConfig::new().with_gateway(manual_gateway(&clock))),
        lease,
    )
    .unwrap();
    let gateway = runtime.gateway().unwrap();
    let client = TestClient::new(gateway.port());
    let pin = gateway.arm().unwrap().pin;
    let registration = register_client(&client, &[], "client_secret_post").json();
    let tokens = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        registration["client_id"].as_str().unwrap(),
        registration["client_secret"].as_str().unwrap(),
        &pin,
        "client_secret_post",
        &[],
        &[],
    );
    let list = client.mcp(Some(&tokens.access), &list_body(), &[]).rpc();
    let tools = list["result"]["tools"].as_array().unwrap();
    let generic = tools
        .iter()
        .find(|tool| tool["name"] == "apply_patch")
        .expect("shared Core V4A editor");
    assert!(
        generic["inputSchema"]["properties"]
            .get("workspace")
            .is_none()
    );
    assert!(tools.iter().all(|tool| tool["name"] != "files_patch_v1"));
    let call = |patch: &str| {
        client
            .mcp(
                Some(&tokens.access),
                &call_body(json!(17), "apply_patch", json!({"patch":patch})),
                &[],
            )
            .rpc()
    };
    let result = call(
        "*** Begin Patch\n*** Update File: /project/a.txt\n@@\n-before-a\n+after-a\n*** Update File: /project/b.txt\n@@\n-before-b\n+after-b\n*** End Patch",
    );
    assert_ne!(result["result"]["isError"], true, "{result}");
    assert!(
        result
            .to_string()
            .contains("Success. Updated the following files"),
        "{result}"
    );
    assert_eq!(std::fs::read(&a).unwrap(), b"after-a\n");
    assert_eq!(std::fs::read(&b).unwrap(), b"after-b\n");
    // Both approved roots are shared with the same Core capabilities.
    let shared = call(
        "*** Begin Patch\n*** Update File: /docs/read.txt\n@@\n-shared-docs\n+updated-docs\n*** End Patch",
    );
    assert_ne!(shared["result"]["isError"], true, "{shared}");
    assert_eq!(std::fs::read(&other).unwrap(), b"updated-docs\n");
    for patch in [
        "*** Begin Patch\n*** Update File: /outside.txt\n@@\n-outside\n+bad\n*** End Patch",
        "*** Begin Patch\n*** Update File: /project/../outside.txt\n@@\n-outside\n+bad\n*** End Patch",
        "*** Begin Patch\n*** Update File: /project/missing.txt\n@@\n-missing\n+bad\n*** End Patch",
    ] {
        let denied = call(patch);
        assert_eq!(denied["result"]["isError"], true, "{denied}");
    }
    assert_eq!(std::fs::read(&secret).unwrap(), b"outside\n");
    Settings::edit(
        &profile,
        SettingsEdit::Permission {
            name: "change".into(),
            enabled: false,
        },
    )
    .unwrap();
    assert_eq!(
        client
            .mcp(
                Some(&tokens.access),
                &call_body(
                    json!(18),
                    "apply_patch",
                    json!({"patch":"*** Begin Patch\n*** Update File: /project/a.txt\n@@\n-after-a\n+bad\n*** End Patch"})
                ),
                &[]
            )
            .status,
        401
    );
    assert_eq!(std::fs::read(&a).unwrap(), b"after-a\n");
    runtime.shutdown();
    let runtime = CoreRuntime::start(
        CoreRuntimeConfig::new(&profile)
            .with_connections(ConnectionConfig::new().with_gateway(manual_gateway(&clock))),
        ProfileLease::try_acquire(&profile).unwrap(),
    )
    .unwrap();
    let gateway = runtime.gateway().unwrap();
    let client = TestClient::new(gateway.port());
    let pin = gateway.arm().unwrap().pin;
    let registration = register_client(&client, &[], "client_secret_post").json();
    let tokens = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        registration["client_id"].as_str().unwrap(),
        registration["client_secret"].as_str().unwrap(),
        &pin,
        "client_secret_post",
        &[],
        &[],
    );
    let list = client.mcp(Some(&tokens.access), &list_body(), &[]).rpc();
    assert!(
        list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|tool| tool["name"] != "apply_patch"),
        "{list}"
    );
    let denied = client
        .mcp(
            Some(&tokens.access),
            &call_body(
                json!(19),
                "apply_patch",
                json!({"patch":"*** Begin Patch\n*** Update File: /project/a.txt\n@@\n-after-a\n+bad\n*** End Patch"}),
            ),
            &[],
        )
        .rpc();
    assert_eq!(denied["error"]["code"], -32602, "{denied}");
    assert_eq!(std::fs::read(&a).unwrap(), b"after-a\n");
    runtime.shutdown();
}

/// Unsupported Unix production builds still use the shared Core backend;
/// Gemini lists the same tools as ChatGPT and edits only shared roots.
#[cfg(all(unix, not(target_os = "linux")))]
#[test]
fn unsupported_platform_gemini_uses_shared_core_edit_grant() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, Settings, SettingsEdit};
    use comgu_profile::ProfileLease;
    let scratch = Scratch::new("edit-hold");
    let profile = scratch.profile();
    let root = scratch.dir("project");
    let file = scratch.file("project/a.txt", b"unchanged\n");
    let lease = ProfileLease::try_acquire(&profile).unwrap();
    Settings::edit(&profile, SettingsEdit::Add(root)).unwrap();
    let runtime = CoreRuntime::start(CoreRuntimeConfig::new(&profile), lease).unwrap();
    let port = runtime.mcp_port().unwrap();
    let core = support::url_path(runtime.core_url().unwrap(), port);
    let gemini = support::url_path(runtime.gemini_url().unwrap(), port);
    let core_tools =
        support::tool_names(&support::post_json(port, core, &support::list_body(false)));
    let gemini_tools = support::tool_names(&support::post_json(
        port,
        gemini,
        &support::list_body(false),
    ));
    assert_eq!(gemini_tools, core_tools);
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
    let patched = support::post_json(
        port,
        gemini,
        &support::call_body(
            json!(1),
            "apply_patch",
            json!({"patch":"*** Begin Patch\n*** Update File: /project/a.txt\n@@\n-unchanged\n+changed\n*** End Patch"}),
        ),
    )
    .rpc();
    assert_ne!(patched["result"]["isError"], true, "{patched}");
    assert_eq!(std::fs::read(file).unwrap(), b"changed\n");
    let denied = support::post_json(
        port,
        gemini,
        &support::call_body(
            json!(2),
            "files_patch_v1",
            json!({"path":"a.txt","expected_sha256":comgu_gemini_gateway::crypto::digest_hex(b"changed\n"),"patch":{"old_text":"changed","new_text":"bad"}}),
        ),
    )
    .rpc();
    assert_eq!(denied["error"]["code"], -32602);
    runtime.shutdown();
}

#[cfg(unix)]
#[test]
fn gemini_desktop_uses_shared_desktop_authority_and_backend() {
    use comgu_core_runtime::{
        CoreRuntime, CoreRuntimeConfig, Settings, SettingsEdit, desktop_capabilities,
    };
    use comgu_mcp_server::{BoxFuture, DesktopBackend, DesktopToolCall, ToolOutcome};
    use comgu_profile::ProfileLease;
    use std::sync::atomic::AtomicUsize;
    fn projection(runtime: &CoreRuntime) -> comgu_local_control::state::SurfaceState {
        use comgu_local_control::{Method, Request, host::Dispatch};
        let reply = runtime.dispatch().handle(Request::new(Method::ToolsState));
        comgu_local_control::state::decode_tools_state_reply(reply.body())
            .unwrap()
            .surfaces
            .into_iter()
            .find(|surface| surface.surface == "gemini")
            .unwrap()
    }
    struct ScreenOnly(Arc<AtomicUsize>);
    impl DesktopBackend for ScreenOnly {
        fn call<'a>(&'a self, request: DesktopToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
            let caps = request.owner_authority.as_ref().expect("scoped authority")();
            assert!(caps.screen && !caps.control && !caps.clipboard_read && !caps.clipboard_write);
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { ToolOutcome::text("screen-only synthetic response") })
        }
    }
    let scratch = Scratch::new("gemini-desktop-parity");
    let profile = scratch.profile();
    let root = scratch.dir("project");
    {
        let _lease = ProfileLease::try_acquire(&profile).unwrap();
        Settings::edit(&profile, SettingsEdit::Add(root)).unwrap();
    }
    let pair = |runtime: &CoreRuntime| {
        let client = TestClient::new(runtime.gateway_port().unwrap());
        let pin = runtime.gateway().unwrap().arm().unwrap().pin;
        let registered = register_client(&client, &[], "client_secret_post").json();
        authorize_and_exchange(
            &client,
            MANUAL_ISSUER,
            registered["client_id"].as_str().unwrap(),
            registered["client_secret"].as_str().unwrap(),
            &pin,
            "client_secret_post",
            &[],
            &[],
        )
        .access
    };
    let names = |response: TestResponse| -> Vec<String> {
        assert_eq!(response.status, 200);
        response.rpc()["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    };
    // Without a wired desktop backend the shared desktop authority grants
    // nothing, even when the host advertises desktop capabilities.
    let runtime = CoreRuntime::start(
        CoreRuntimeConfig::new(&profile)
            .with_capabilities(desktop_capabilities())
            .with_connections(
                ConnectionConfig::new().with_gateway(GeminiGatewayConfig::start(
                    RouteSpec::Manual {
                        issuer: MANUAL_ISSUER.into(),
                    },
                    0,
                )),
            ),
        ProfileLease::try_acquire(&profile).unwrap(),
    )
    .unwrap();
    let old_access = pair(&runtime);
    let client = TestClient::new(runtime.gateway_port().unwrap());
    assert_eq!(
        names(client.mcp(Some(&old_access), &list_body(), &[])),
        [
            "read",
            "view_image",
            "apply_patch",
            "exec_command",
            "write_stdin"
        ]
    );
    let unavailable = projection(&runtime);
    assert!(
        unavailable
            .tools
            .iter()
            .all(|tool| tool.name != "observe" && tool.name != "computer")
    );
    runtime.gateway().unwrap().save_route("project").unwrap();
    runtime.shutdown();
    let mut caps = desktop_capabilities();
    caps.control = false;
    caps.clipboard_read = false;
    caps.clipboard_write = false;
    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = CoreRuntime::start(
        CoreRuntimeConfig::new(&profile)
            .with_capabilities(caps)
            .with_desktop_backend(Arc::new(ScreenOnly(calls.clone())))
            .with_connections(
                ConnectionConfig::new().with_gateway(GeminiGatewayConfig::restore(0)),
            ),
        ProfileLease::try_acquire(&profile).unwrap(),
    )
    .unwrap();
    let client = TestClient::new(runtime.gateway_port().unwrap());
    assert_eq!(client.mcp(Some(&old_access), &list_body(), &[]).status, 401);
    let access = pair(&runtime);
    assert_eq!(
        names(client.mcp(Some(&access), &list_body(), &[])),
        [
            "read",
            "view_image",
            "apply_patch",
            "exec_command",
            "write_stdin",
            "observe"
        ]
    );
    let projected = projection(&runtime);
    assert!(
        projected.capabilities.screen
            && !projected.capabilities.control
            && !projected.capabilities.clipboard_read
            && !projected.capabilities.clipboard_write
    );
    assert!(
        projected
            .tools
            .iter()
            .any(|tool| tool.name == "observe" && tool.live)
    );
    assert!(projected.tools.iter().all(|tool| tool.name != "computer"));
    let refused = client
        .mcp(
            Some(&access),
            &call_body(
                json!(17),
                "computer",
                json!({"actions":[{"type":"type","text":"x"}]}),
            ),
            &[],
        )
        .rpc();
    assert!(refused["error"].is_object(), "{refused}");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let result = client
        .mcp(
            Some(&access),
            &call_body(json!(18), "observe", json!({})),
            &[],
        )
        .rpc();
    assert_eq!(
        result["result"]["content"][0]["text"],
        "screen-only synthetic response"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    Settings::edit(
        &profile,
        SettingsEdit::Permission {
            name: "screen".into(),
            enabled: false,
        },
    )
    .unwrap();
    assert_eq!(client.mcp(Some(&access), &list_body(), &[]).status, 401);
    // The running desktop authority is revoked immediately: a raw Gemini
    // observe call is refused without reaching the native backend.
    let raw_port = runtime.mcp_port().unwrap();
    let raw_path = support::url_path(runtime.gemini_url().unwrap(), raw_port);
    let refused = support::post_json(
        raw_port,
        raw_path,
        &call_body(json!(19), "observe", json!({})),
    )
    .sse_json();
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(refused.to_string().contains("TOOL_DISABLED"), "{refused}");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    runtime.shutdown();
}

#[test]
fn oauth_revoke_mid_forward_withholds_core_tool_results() {
    use comgu_mcp_server::{
        BoxFuture, CoreBackend, CoreTool, EffectiveCapabilities, ToolCall, ToolContent, ToolOutcome,
    };
    use std::sync::{Mutex, mpsc};
    struct PausedCore {
        entered: mpsc::SyncSender<()>,
        proceed: Arc<Mutex<mpsc::Receiver<()>>>,
    }
    impl PausedCore {
        fn delayed(&self, patch: bool, image: bool) -> BoxFuture<'static, ToolOutcome> {
            let entered = self.entered.clone();
            let proceed = self.proceed.clone();
            Box::pin(async move {
                tokio::task::spawn_blocking(move || {
                    entered.send(()).unwrap();
                    proceed
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                })
                .await
                .unwrap();
                if patch {
                    ToolOutcome {
                        content: vec![ToolContent::Text("secret-patch-response".into())],
                        is_error: false,
                        structured_content: Some(
                            json!({"status":"updated","path":"secret-path","sha256":"secret-digest"}),
                        ),
                    }
                } else if image {
                    ToolOutcome {
                        content: vec![ToolContent::Image {
                            data: "c2VjcmV0LWltYWdl".into(),
                            mime_type: "image/png".into(),
                        }],
                        is_error: false,
                        structured_content: None,
                    }
                } else {
                    ToolOutcome::text("secret-workspace-result")
                }
            })
        }
    }
    impl CoreBackend for PausedCore {
        fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
            self.delayed(
                call.tool == CoreTool::ApplyPatch,
                call.tool == CoreTool::ViewImage,
            )
        }
    }
    const MODERN: &str = "2026-07-28";
    for (tool, modern) in ["read", "find", "view_image", "apply_patch"]
        .into_iter()
        .flat_map(|tool| [(tool, false), (tool, true)])
    {
        let scratch = Scratch::new("oauth-workspace-revoke");
        let profile = scratch.profile();
        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (proceed_tx, proceed_rx) = mpsc::sync_channel(1);
        let caps = EffectiveCapabilities {
            read: true,
            search: true,
            edit: true,
            ..Default::default()
        };
        let server = McpServer::new(
            McpServerConfig::new(
                "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
                "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC",
                "5.0.1-test",
            )
            .unwrap(),
            move || LiveContext { capabilities: caps },
            PausedCore {
                entered: entered_tx,
                proceed: Arc::new(Mutex::new(proceed_rx)),
            },
        )
        .with_core_guard(Arc::new(|| true))
        .start()
        .unwrap();
        let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
        let clock = TestClock::new(1_700_000_000_000);
        let mut manager = ConnectionManager::start(
            ConnectionConfig::new().with_gateway(manual_gateway(&clock)),
            Some(comgu_gemini_gateway::PairingGrant::new([7; 32], || true)),
            &profile,
            &server,
            &log,
        );
        let gateway = manager.gateway().unwrap();
        let port = gateway.port();
        let client = TestClient::new(port);
        let pin = gateway.arm().unwrap().pin;
        let registration = register_client(&client, &[], "client_secret_post").json();
        let tokens = authorize_and_exchange(
            &client,
            MANUAL_ISSUER,
            registration["client_id"].as_str().unwrap(),
            registration["client_secret"].as_str().unwrap(),
            &pin,
            "client_secret_post",
            &[],
            &[],
        );
        let worker = std::thread::spawn(move || {
            let mut request = call_body(json!(91), tool, json!({}));
            let headers = if modern {
                request["params"]["_meta"] = json!({
                    "io.modelcontextprotocol/protocolVersion": MODERN,
                    "io.modelcontextprotocol/clientCapabilities": {}
                });
                vec![
                    ("Mcp-Protocol-Version", MODERN),
                    ("Mcp-Method", "tools/call"),
                    ("Mcp-Name", tool),
                ]
            } else {
                Vec::new()
            };
            TestClient::new(port).mcp(Some(&tokens.access), &request, &headers)
        });
        entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("raw backend call admitted");
        gateway.revoke().expect("explicit owner OAuth disconnect");
        proceed_tx.send(()).unwrap();
        let response = worker.join().unwrap();
        assert!(!response.text().contains("secret-"), "{}", response.text());
        assert!(
            !response.text().contains("c2VjcmV0LWltYWdl"),
            "{}",
            response.text()
        );
        assert_eq!(response.status, 200);
        assert_eq!(
            response.header("content-type"),
            Some(if modern {
                "application/json"
            } else {
                "text/event-stream"
            })
        );
        let rpc = response.rpc();
        assert_eq!(rpc["jsonrpc"], "2.0");
        assert_eq!(rpc["id"], 91);
        assert_eq!(rpc["result"]["isError"], true);
        if tool == "apply_patch" {
            assert_eq!(
                rpc["result"]["structuredContent"],
                json!({"status":"updated","result_withheld":true})
            );
            assert!(rpc.to_string().contains("Do not replay"));
        } else {
            assert!(
                rpc["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains(
                        "TOOL_DISABLED: Gemini authorization revoked before result delivery."
                    ),
                "{rpc}"
            );
        }
        assert_eq!(manager.shutdown(), vec![ShutdownStep::GatewayStopped]);
        server.stop();
    }
}

#[cfg(target_os = "linux")]
#[test]
fn settings_restore_retains_exact_owned_port_and_revokes_stale_route() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, Settings, SettingsEdit};
    use comgu_profile::ProfileLease;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new("retained-settings-route");
    let profile = scratch.profile();
    let root = scratch.dir("project");
    {
        let _lease = ProfileLease::try_acquire(&profile).unwrap();
        Settings::edit(&profile, SettingsEdit::Add(root)).unwrap();
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: "project".into(),
                chatgpt: true,
            },
        )
        .unwrap();
        // Existing profile owner enabled this saved route. Fixture-only
        // explicit configuration creates the original authorized pairing.
        let path = profile.join(comgu_core_runtime::SETTINGS_FILE);
        let mut doc: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        doc["connections"]["gemini_gateway"] = json!(true);
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
    }
    let first = CoreRuntime::start(
        CoreRuntimeConfig::new(&profile).with_connections(ConnectionConfig::new().with_gateway(
            GeminiGatewayConfig::start(
                RouteSpec::Manual {
                    issuer: MANUAL_ISSUER.into(),
                },
                0,
            ),
        )),
        ProfileLease::try_acquire(&profile).unwrap(),
    )
    .unwrap();
    let port = first.gateway_port().unwrap();
    let gateway = first.gateway().unwrap();
    let client = TestClient::new(port);
    let pin = gateway.arm().unwrap().pin;
    let registered = register_client(&client, &[], "client_secret_post").json();
    let access = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        registered["client_id"].as_str().unwrap(),
        registered["client_secret"].as_str().unwrap(),
        &pin,
        "client_secret_post",
        &[],
        &[],
    )
    .access;
    gateway.save_route("project").unwrap();
    assert_eq!(client.mcp(Some(&access), &list_body(), &[]).status, 200);
    first.shutdown();

    let route_file = profile.join(GATEWAY_STATE_DIR).join("gemini-route.json");
    let saved_bytes = fs::read(&route_file).unwrap();
    let pair_file = profile.join(GATEWAY_STATE_DIR).join("pairing.json");
    let saved_pair = fs::read(&pair_file).unwrap();
    let restore = || {
        CoreRuntime::start(
            CoreRuntimeConfig::new(&profile),
            ProfileLease::try_acquire(&profile).unwrap(),
        )
        .unwrap()
    };
    let runtime = restore();
    assert_eq!(runtime.gateway_port(), Some(port));
    assert!(runtime.gateway().unwrap().can_resume().unwrap());
    assert_eq!(
        fs::read(&pair_file).unwrap(),
        saved_pair,
        "no silent pairing replacement"
    );
    let client = TestClient::new(port);
    assert_eq!(client.mcp(Some(&access), &list_body(), &[]).status, 200);

    // Once the exact owner route bytes change, even restoring the original
    // file cannot revive this live gateway's withdrawn authority.
    let mut changed = saved_bytes.clone();
    changed.push(b'\n');
    fs::write(&route_file, &changed).unwrap();
    assert_eq!(client.mcp(Some(&access), &list_body(), &[]).status, 401);
    fs::write(&route_file, &saved_bytes).unwrap();
    assert_eq!(client.mcp(Some(&access), &list_body(), &[]).status, 401);
    runtime.shutdown();

    // Existing non-private route state is not repaired or rebound.
    fs::set_permissions(&route_file, fs::Permissions::from_mode(0o644)).unwrap();
    let runtime = restore();
    assert!(runtime.gateway_port().is_none());
    assert_eq!(
        fs::metadata(&route_file).unwrap().permissions().mode() & 0o777,
        0o644
    );
    assert_eq!(fs::read(&pair_file).unwrap(), saved_pair);
    runtime.shutdown();
}

#[cfg(target_os = "linux")]
#[test]
fn retained_tailscale_gateway_requires_current_exact_public_mapping() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, Settings, SettingsEdit};
    use comgu_profile::ProfileLease;
    use comgu_provider_mocks::{TailscaleMock, private_shared_serve_config, shared_serve_config};
    use std::fs;
    const HOST: &str = "node.fixture.ts.net";
    const ISSUER: &str = "https://node.fixture.ts.net/comgu";
    let scratch = Scratch::new("retained-ts-route");
    let profile = scratch.profile();
    let root = scratch.dir("project");
    {
        let _lease = ProfileLease::try_acquire(&profile).unwrap();
        Settings::edit(&profile, SettingsEdit::Add(root)).unwrap();
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: "project".into(),
                chatgpt: true,
            },
        )
        .unwrap();
    }
    let first = CoreRuntime::start(
        CoreRuntimeConfig::new(&profile).with_connections(ConnectionConfig::new().with_gateway(
            GeminiGatewayConfig::start(
                RouteSpec::Tailscale {
                    issuer: ISSUER.into(),
                },
                0,
            ),
        )),
        ProfileLease::try_acquire(&profile).unwrap(),
    )
    .unwrap();
    let port = first.gateway_port().unwrap();
    let client = TestClient::new(port);
    let headers = [("Host", HOST)];
    let armed = first.gateway().unwrap().arm_manual().unwrap();
    let credentials = armed.client.unwrap();
    let token = authorize_and_exchange(
        &client,
        ISSUER,
        &credentials.client_id,
        &credentials.client_secret,
        &armed.pin,
        "client_secret_basic",
        &headers,
        &[("Origin", "https://node.fixture.ts.net")],
    )
    .access;
    first.gateway().unwrap().save_route("project").unwrap();
    first.shutdown();

    let mock = TailscaleMock::start_tcp().unwrap();
    {
        let _lease = ProfileLease::try_acquire(&profile).unwrap();
        let settings = profile.join(comgu_core_runtime::SETTINGS_FILE);
        let mut doc: serde_json::Value =
            serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        doc["connections"]["gemini_gateway"] = json!(true);
        doc["connections"]["tailscale"] = json!({
            "enabled": true, "issuer": ISSUER, "selected_root": "project",
            "local_port": port, "endpoint": format!("http://{}", mock.addr())
        });
        fs::write(&settings, serde_json::to_vec(&doc).unwrap()).unwrap();
    }
    let restore = || {
        CoreRuntime::start(
            CoreRuntimeConfig::new(&profile),
            ProfileLease::try_acquire(&profile).unwrap(),
        )
        .unwrap()
    };

    mock.set_serve_config(private_shared_serve_config(HOST, port));
    let refused = restore();
    assert!(refused.gateway_port().is_none());
    refused.shutdown();

    mock.set_serve_config(shared_serve_config(HOST, port));
    let runtime = restore();
    assert_eq!(runtime.gateway_port(), Some(port));
    assert!(runtime.gateway().unwrap().can_resume().unwrap());
    let client = TestClient::new(port);
    assert_eq!(client.mcp(Some(&token), &list_body(), &headers).status, 200);

    mock.set_serve_config(private_shared_serve_config(HOST, port));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while runtime.connections().tailscale
        == ConnectionStatus::running("tailscale serve mapping matches")
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        runtime.connections().tailscale.state,
        comgu_core_runtime::ConnectionState::Refused
    );
    // Let the actual observer recover before sending any MCP request. An
    // observed mapping withdrawal still retires the original route proof.
    mock.set_serve_config(shared_serve_config(HOST, port));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while runtime.connections().tailscale
        != ConnectionStatus::running("tailscale serve mapping matches")
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        runtime.connections().tailscale,
        ConnectionStatus::running("tailscale serve mapping matches")
    );
    assert_eq!(client.mcp(Some(&token), &list_body(), &headers).status, 401);
    runtime.shutdown();
    assert!(mock.requests().iter().all(|(method, path)| method == "GET"
        && matches!(
            path.as_str(),
            "/localapi/v0/status" | "/localapi/v0/serve-config"
        )));
}

/// The Gemini command tools follow the shared Core grant on both the OAuth
/// gateway and the raw route; there is no separate Gemini command consent.
#[cfg(target_os = "linux")]
#[test]
fn gemini_command_tools_follow_shared_core_grant_on_oauth_and_raw_routes() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, Settings, SettingsEdit};
    use comgu_profile::ProfileLease;
    let scratch = Scratch::new("gemini-command-gate");
    let profile = scratch.profile();
    let clock = TestClock::new(1_700_000_000_000);
    let mut lease = Some(ProfileLease::try_acquire(&profile).unwrap());
    for alias in ["alpha", "beta"] {
        Settings::edit(&profile, SettingsEdit::Add(scratch.dir(alias))).unwrap();
    }
    let start = |lease| {
        CoreRuntime::start(
            CoreRuntimeConfig::new(&profile)
                .with_connections(ConnectionConfig::new().with_gateway(manual_gateway(&clock))),
            lease,
        )
        .unwrap()
    };
    let runtime = start(lease.take().unwrap());
    let gateway = runtime.gateway().unwrap();
    let client = TestClient::new(gateway.port());
    let pin = gateway.arm().unwrap().pin;
    let registration = register_client(&client, &[], "client_secret_post").json();
    let id = registration["client_id"].as_str().unwrap();
    let secret = registration["client_secret"].as_str().unwrap();
    let old = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        id,
        secret,
        &pin,
        "client_secret_post",
        &[],
        &[],
    );
    let old_raw = runtime.route_tokens().clone();
    let port = runtime.mcp_port().unwrap();
    let raw_path = support::url_path(runtime.gemini_url().unwrap(), port);
    let expected = [
        "read",
        "view_image",
        "apply_patch",
        "exec_command",
        "write_stdin",
    ];
    let oauth_list = client.mcp(Some(&old.access), &list_body(), &[]).rpc();
    let oauth_names: Vec<_> = oauth_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(oauth_names, expected);
    let raw_names = support::tool_names(&support::post_json(
        port,
        raw_path,
        &support::list_body(false),
    ));
    assert_eq!(raw_names, expected);
    for name in ["run_project_task", "job_status", "job_logs", "cancel_job"] {
        assert!(!oauth_names.contains(&name));
        let denied = client
            .mcp(
                Some(&old.access),
                &call_body(json!(30), name, json!({})),
                &[],
            )
            .rpc();
        assert_eq!(denied["error"]["code"], -32602, "{name}: {denied}");
    }
    let call = |workdir: &str| {
        call_body(
            json!(31),
            "exec_command",
            json!({"workdir":workdir,"cmd":"printf fixture"}),
        )
    };
    let denied = client.mcp(Some(&old.access), &call("/outside"), &[]).rpc();
    assert_eq!(denied["result"]["isError"], true, "{denied}");
    let patch = |alias: &str| {
        call_body(
            json!(32),
            "apply_patch",
            json!({"patch": format!("*** Begin Patch\n*** Add File: /{alias}/gateway.txt\n+gateway\n*** End Patch")}),
        )
    };
    let allowed = client.mcp(Some(&old.access), &patch("alpha"), &[]).rpc();
    assert_ne!(allowed["result"]["isError"], true, "{allowed}");
    let raw_allowed = support::post_json(port, raw_path, &patch("beta")).rpc();
    assert_ne!(raw_allowed["result"]["isError"], true, "{raw_allowed}");
    assert_eq!(
        std::fs::read(scratch.path.join("alpha/gateway.txt")).unwrap(),
        b"gateway\n"
    );
    assert_eq!(
        std::fs::read(scratch.path.join("beta/gateway.txt")).unwrap(),
        b"gateway\n"
    );
    assert_eq!(client.mcp(None, &call("/alpha"), &[]).status, 401);

    Settings::edit(
        &profile,
        SettingsEdit::Permission {
            name: "programs".into(),
            enabled: false,
        },
    )
    .unwrap();
    assert_eq!(client.mcp(Some(&old.access), &list_body(), &[]).status, 401);
    assert!(runtime.shutdown().completed());
    let runtime = start(ProfileLease::try_acquire(&profile).unwrap());
    let gateway = runtime.gateway().unwrap();
    let client = TestClient::new(gateway.port());
    assert_eq!(
        refresh(
            &client,
            id,
            secret,
            &old.refresh,
            "client_secret_post",
            None,
            &[]
        )
        .status,
        400
    );
    assert_eq!(client.mcp(Some(&old.access), &list_body(), &[]).status, 401);
    let raw = runtime.route_tokens();
    assert_ne!(raw.gemini(), old_raw.gemini());
    assert_eq!(raw.core(), old_raw.core());
    let pin = gateway.arm().unwrap().pin;
    let reg = register_client(&client, &[], "client_secret_post").json();
    let tokens = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        reg["client_id"].as_str().unwrap(),
        reg["client_secret"].as_str().unwrap(),
        &pin,
        "client_secret_post",
        &[],
        &[],
    );
    let list = client.mcp(Some(&tokens.access), &list_body(), &[]).rpc();
    let names: Vec<_> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["read", "view_image", "find", "apply_patch"]);
    let port = runtime.mcp_port().unwrap();
    let raw_path = support::url_path(runtime.gemini_url().unwrap(), port);
    assert_eq!(
        support::tool_names(&support::post_json(
            port,
            raw_path,
            &support::list_body(false)
        )),
        ["read", "view_image", "find", "apply_patch"]
    );
    let denied = client.mcp(Some(&tokens.access), &call("/alpha"), &[]).rpc();
    assert_eq!(denied["error"]["code"], -32602, "{denied}");
    let denied_raw = support::post_json(port, raw_path, &call("/alpha")).rpc();
    assert_eq!(denied_raw["error"]["code"], -32602, "{denied_raw}");
    assert!(runtime.shutdown().completed());
}

/// Real native Core terminal over the authenticated Gemini endpoint,
/// including a live OAuth expiry/refresh and durable status query. This is
/// run by the existing hosted Ubuntu workspace test job; no personal PC or
/// external OAuth provider/credentials are involved.
#[cfg(target_os = "linux")]
#[test]
fn gemini_native_terminal_survives_oauth_refresh_without_replaying_job() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, Settings, SettingsEdit};
    use comgu_profile::ProfileLease;
    let scratch = Scratch::new("gemini-command-native");
    let profile = scratch.profile();
    let clock = TestClock::new(1_700_000_000_000);
    let lease = ProfileLease::try_acquire(&profile).unwrap();
    Settings::edit(&profile, SettingsEdit::Add(scratch.dir("alpha"))).unwrap();
    let runtime = CoreRuntime::start(
        CoreRuntimeConfig::new(&profile)
            .with_connections(ConnectionConfig::new().with_gateway(manual_gateway(&clock))),
        lease,
    )
    .unwrap();
    let gateway = runtime.gateway().unwrap();
    let client = TestClient::new(gateway.port());
    let pin = gateway.arm().unwrap().pin;
    let reg = register_client(&client, &[], "client_secret_post").json();
    let id = reg["client_id"].as_str().unwrap();
    let secret = reg["client_secret"].as_str().unwrap();
    let token = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        id,
        secret,
        &pin,
        "client_secret_post",
        &[],
        &[],
    );
    let args = json!({"workdir":"/alpha","cmd":"printf 'READY\\n'; read -r value; printf 'RECEIVED:%s\\n' \"$value\"",
        "tty":true,"yield_time_ms":250});
    let first = client
        .mcp(
            Some(&token.access),
            &call_body(json!(1), "exec_command", args.clone()),
            &[],
        )
        .rpc();
    assert_ne!(first["result"]["isError"], true, "{first}");
    let structured = &first["result"]["structuredContent"];
    let session_id = structured["session_id"].as_u64().expect("session id") as i64;
    let status_handle = structured["status_handle"]
        .as_str()
        .expect("status handle")
        .to_owned();
    let terminal_handle = structured["terminal_handle"]
        .as_str()
        .expect("terminal handle")
        .to_owned();
    let mut output = structured["output"].as_str().unwrap_or("").to_owned();
    let poll = |access: &str, chars: Option<&str>, yield_ms: u64| {
        let mut args = json!({"session_id": session_id, "yield_time_ms": yield_ms});
        if let Some(chars) = chars {
            args["chars"] = json!(chars);
        }
        client
            .mcp(Some(access), &call_body(json!(2), "write_stdin", args), &[])
            .rpc()
    };
    let until = std::time::Instant::now() + Duration::from_secs(12);
    while !output.contains("READY") {
        let response = poll(&token.access, None, 250);
        assert_ne!(response["result"]["isError"], true, "{response}");
        output.push_str(
            response["result"]["structuredContent"]["output"]
                .as_str()
                .unwrap_or(""),
        );
        assert!(std::time::Instant::now() < until, "{output}");
        std::thread::sleep(Duration::from_millis(30));
    }
    let status = client
        .mcp(
            Some(&token.access),
            &call_body(
                json!(3),
                "write_stdin",
                json!({"session_id": session_id, "mode":"status", "status_handle": status_handle}),
            ),
            &[],
        )
        .rpc();
    assert_ne!(status["result"]["isError"], true, "{status}");
    assert_eq!(
        status["result"]["structuredContent"]["command_status"],
        "running"
    );
    // Actual access expiry/refresh must not cancel the owned running process.
    clock.advance(ACCESS_TTL_MS + 1);
    assert_eq!(
        client
            .mcp(
                Some(&token.access),
                &call_body(
                    json!(4),
                    "write_stdin",
                    json!({"session_id": session_id, "mode":"status", "status_handle": status_handle}),
                ),
                &[],
            )
            .status,
        401
    );
    let renewed = refresh(
        &client,
        id,
        secret,
        &token.refresh,
        "client_secret_post",
        None,
        &[],
    );
    assert_eq!(renewed.status, 200, "{}", renewed.text());
    let new = renewed.json();
    let access = new["access_token"].as_str().unwrap();
    let input = client
        .mcp(
            Some(access),
            &call_body(
                json!(5),
                "write_stdin",
                json!({"session_id": session_id, "chars":"ordinary fixture input\n", "yield_time_ms":250, "terminal_handle": terminal_handle}),
            ),
            &[],
        )
        .rpc();
    assert_ne!(input["result"]["isError"], true, "{input}");
    let mut output = input["result"]["structuredContent"]["output"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let until = std::time::Instant::now() + Duration::from_secs(12);
    loop {
        let response = poll(access, None, 250);
        assert_ne!(response["result"]["isError"], true, "{response}");
        output.push_str(
            response["result"]["structuredContent"]["output"]
                .as_str()
                .unwrap_or(""),
        );
        if output.contains("RECEIVED:ordinary fixture input") {
            break;
        }
        assert!(std::time::Instant::now() < until, "{output}");
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(runtime.shutdown().completed());
}

/// Real OAuth and raw Gemini routes share the same Core backend and shared
/// roots; revoking the shared grant retires both.
#[cfg(target_os = "linux")]
#[test]
fn oauth_and_raw_routes_expose_the_same_shared_core_operations() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, Settings, SettingsEdit};
    use comgu_profile::ProfileLease;
    const PNG: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4,
        0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15, 0, 1, 5,
        1, 1, 39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    let scratch = Scratch::new("equivalent-oauth");
    let profile = scratch.profile();
    let lease = ProfileLease::try_acquire(&profile).unwrap();
    let alpha = scratch.dir("alpha");
    let beta = scratch.dir("beta");
    let legacy = scratch.file("alpha/legacy.txt", b"legacy unchanged\n");
    let full = scratch.file("beta/full.txt", b"full original\n");
    scratch.file("beta/pixel.png", PNG);
    for root in [&alpha, &beta] {
        Settings::edit(&profile, SettingsEdit::Add(root.clone())).unwrap();
    }
    let clock = TestClock::new(1_700_000_000_000);
    let runtime = CoreRuntime::start(
        CoreRuntimeConfig::new(&profile)
            .with_connections(ConnectionConfig::new().with_gateway(manual_gateway(&clock))),
        lease,
    )
    .unwrap();
    let gateway = runtime.gateway().unwrap();
    let client = TestClient::new(gateway.port());
    let pin = gateway.arm().unwrap().pin;
    let registration = register_client(&client, &[], "client_secret_post").json();
    let tokens = authorize_and_exchange(
        &client,
        MANUAL_ISSUER,
        registration["client_id"].as_str().unwrap(),
        registration["client_secret"].as_str().unwrap(),
        &pin,
        "client_secret_post",
        &[],
        &[],
    );
    let listed = client.mcp(Some(&tokens.access), &list_body(), &[]).rpc();
    let tools = listed["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "read",
            "view_image",
            "apply_patch",
            "exec_command",
            "write_stdin"
        ]
    );
    assert!(
        tools
            .iter()
            .all(|tool| tool["inputSchema"]["properties"].get("workspace").is_none())
    );
    let call = |name: &str, args| {
        client
            .mcp(Some(&tokens.access), &call_body(json!(21), name, args), &[])
            .rpc()
    };
    let read = call(
        "read",
        json!({"paths":["/beta/full.txt","/alpha/legacy.txt"]}),
    );
    assert_ne!(read["result"]["isError"], true, "{read}");
    assert!(read.to_string().contains("full original"));
    assert!(read.to_string().contains("legacy unchanged"));
    let image = call("view_image", json!({"path":"/beta/pixel.png"}));
    assert_eq!(image["result"]["content"][0]["mimeType"], "image/png");
    let created = call(
        "apply_patch",
        json!({"patch":"*** Begin Patch\n*** Add File: /beta/new.txt\n+new content\n*** End Patch"}),
    );
    assert_ne!(created["result"]["isError"], true, "{created}");
    assert_eq!(
        std::fs::read(beta.join("new.txt")).unwrap(),
        b"new content\n"
    );
    let moved = call(
        "apply_patch",
        json!({"patch":"*** Begin Patch\n*** Update File: /beta/new.txt\n*** Move to: /beta/moved.txt\n@@\n-new content\n+moved content\n*** End Patch"}),
    );
    assert_ne!(moved["result"]["isError"], true, "{moved}");
    assert!(!beta.join("new.txt").exists());
    assert_eq!(
        std::fs::read(beta.join("moved.txt")).unwrap(),
        b"moved content\n"
    );
    let deleted = call(
        "apply_patch",
        json!({"patch":"*** Begin Patch\n*** Delete File: /beta/moved.txt\n*** End Patch"}),
    );
    assert_ne!(deleted["result"]["isError"], true, "{deleted}");
    assert!(!beta.join("moved.txt").exists());
    let denied = call(
        "apply_patch",
        json!({"patch":"*** Begin Patch\n*** Delete File: /outside.txt\n*** End Patch"}),
    );
    assert_eq!(denied["result"]["isError"], true, "{denied}");
    // The raw Gemini route has the same shared authority as the OAuth route.
    let raw_port = runtime.mcp_port().unwrap();
    let raw_path = support::url_path(runtime.gemini_url().unwrap(), raw_port);
    assert_eq!(
        support::tool_names(&support::post_json(
            raw_port,
            raw_path,
            &support::list_body(false)
        )),
        names
    );
    let raw_read = support::post_json(
        raw_port,
        raw_path,
        &call_body(json!(22), "read", json!({"paths":["/beta/full.txt"]})),
    )
    .rpc();
    assert_ne!(raw_read["result"]["isError"], true, "{raw_read}");
    assert!(raw_read.to_string().contains("full original"));
    let raw_patch = support::post_json(
        raw_port,
        raw_path,
        &call_body(
            json!(23),
            "apply_patch",
            json!({"patch":"*** Begin Patch\n*** Update File: /beta/full.txt\n@@\n-full original\n+raw updated\n*** End Patch"}),
        ),
    )
    .rpc();
    assert_ne!(raw_patch["result"]["isError"], true, "{raw_patch}");
    assert_eq!(std::fs::read(&full).unwrap(), b"raw updated\n");
    Settings::edit(
        &profile,
        SettingsEdit::Share {
            alias: "beta".into(),
            chatgpt: false,
        },
    )
    .unwrap();
    assert_eq!(
        client
            .mcp(
                Some(&tokens.access),
                &call_body(json!(24), "read", json!({"paths":["/beta/full.txt"]})),
                &[]
            )
            .status,
        401
    );
    let raw_refused = support::post_json(
        raw_port,
        raw_path,
        &call_body(json!(25), "read", json!({"paths":["/beta/full.txt"]})),
    );
    assert_eq!(raw_refused.status, 200);
    assert_eq!(
        raw_refused.rpc()["result"]["content"][0]["text"],
        comgu_files::OWNER_AUTHORITY_REVOKED
    );
    assert_eq!(std::fs::read(&full).unwrap(), b"raw updated\n");
    assert_eq!(std::fs::read(&legacy).unwrap(), b"legacy unchanged\n");
    runtime.shutdown();
}
