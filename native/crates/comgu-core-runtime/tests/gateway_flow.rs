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
    assert!(!names.contains(&"exec_command".to_owned()), "{names:?}");
    assert!(!names.contains(&"write_stdin".to_owned()), "{names:?}");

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
    // consent. The in-process desktop boundary refuses both legacy calls.
    for tool in ["observe", "computer", "exec_command", "write_stdin"] {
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
    let configure = |mode: &str| {
        let _lease = ProfileLease::try_acquire(&profile).unwrap();
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: "project".into(),
                chatgpt: true,
                gemini: mode.into(),
            },
        )
        .unwrap();
    };
    {
        let _lease = ProfileLease::try_acquire(&profile).unwrap();
        Settings::edit(&profile, SettingsEdit::Add(root.clone())).unwrap();
    }
    configure("read");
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
    configure("read"); // No-op: a genuine unchanged approval survives.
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
            chatgpt: true,
            gemini: "off".into(),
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

    configure("read"); // Same final mode, different authorization generation.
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

/// Private synthetic loopback checks. A route credential never follows
/// broadened/replaced authorization, and neither revocation nor migration
/// changes ChatGPT's Core/Desktop credentials.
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
        scratch.file(
            "alpha/data.txt",
            b"alpha fixture
",
        );
        scratch.file(
            "beta/data.txt",
            b"beta fixture
",
        );
        Settings::edit(&profile, SettingsEdit::Add(alpha)).unwrap();
        Settings::edit(&profile, SettingsEdit::Add(beta)).unwrap();
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: "alpha".into(),
                chatgpt: true,
                gemini: "read".into(),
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
    let read = |runtime: &CoreRuntime, token: &str, workspace: &str| {
        support::post_json(
            runtime.mcp_port().unwrap(),
            &path(token),
            &call_body(
                json!(1),
                "read",
                json!({"workspace":workspace,"paths":["data.txt"]}),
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
    assert_eq!(read(&runtime, initial.gemini(), "alpha").status, 200);
    runtime.shutdown();

    let runtime = start(); // Same Gemini ceiling, unrelated ChatGPT change.
    assert_eq!(runtime.route_tokens(), &initial);
    assert_eq!(read(&runtime, initial.gemini(), "alpha").status, 200);
    Settings::edit(
        &profile,
        SettingsEdit::Share {
            alias: "alpha".into(),
            chatgpt: true,
            gemini: "off".into(),
        },
    )
    .unwrap();
    assert_eq!(read(&runtime, initial.gemini(), "alpha").status, 404);
    Settings::edit(
        &profile,
        SettingsEdit::Share {
            alias: "beta".into(),
            chatgpt: true,
            gemini: "read".into(),
        },
    )
    .unwrap();
    assert_eq!(read(&runtime, initial.gemini(), "alpha").status, 404);
    runtime.shutdown();

    let runtime = start();
    let replacement = runtime.route_tokens().clone();
    assert_ne!(replacement.gemini(), initial.gemini());
    assert_eq!(replacement.core(), initial.core());
    assert_eq!(replacement.desktop(), initial.desktop());
    assert_eq!(read(&runtime, initial.gemini(), "beta").status, 404);
    assert!(
        read(&runtime, replacement.gemini(), "beta")
            .rpc()
            .to_string()
            .contains("beta fixture")
    );
    runtime.shutdown();
}

/// Actual OAuth -> production workspace backend over local loopback.
#[cfg(unix)]
#[test]
fn gemini_image_requires_fresh_pairing_and_stays_in_selected_read_workspace() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, RouteTokens, Settings, SettingsEdit};
    use comgu_gemini_gateway::crypto::{
        base64_standard_encode, digest_b64, hex, opaque_token, sha256,
    };
    use comgu_gemini_gateway::{
        AuthRequest, ExchangeRequest, PairingGrant, PairingStore, PinStyle, RouteKind,
    };
    use comgu_profile::ProfileLease;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};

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
    for alias in ["alpha", "beta"] {
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: alias.into(),
                chatgpt: true,
                gemini: "read".into(),
            },
        )
        .unwrap();
    }
    let settings = Settings::load(&profile).unwrap();

    // Seed the exact dbbdb39 text-only authorization, using the prior v2
    // digest format and ordinary OAuth transaction primitives. This is an
    // upgrade fixture, not an alternate route or old-grant fallback.
    let identity = |path: &std::path::Path| {
        let meta = std::fs::symlink_metadata(path).unwrap();
        [meta.dev().to_be_bytes(), meta.ino().to_be_bytes()].concat()
    };
    let roots: Vec<_> = [("alpha", &alpha), ("beta", &beta)]
        .into_iter()
        .map(|(alias, path)| (alias, path.to_str().unwrap(), "read", identity(path)))
        .collect();
    let old_scope = sha256(
        &serde_json::to_vec(&(
            "comgu:gemini-workspace-grant:read-find:v2",
            profile.to_str().unwrap(),
            identity(&profile),
            &settings.gemini_grant_generation,
            [true, true],
            roots,
        ))
        .unwrap(),
    );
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
            &call_body(
                json!(1),
                "view_image",
                json!({"workspace":"alpha","path":"pixel.png"})
            )
        )
        .status,
        404
    );

    // A fresh local owner PIN grants the newly explained approved image
    // scope, not another workspace or any ChatGPT command authority.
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
    assert_eq!(names, ["read", "view_image", "find"]);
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
        let good = call(json!({"workspace":"alpha","path":"pixel.png"}));
        assert_eq!(good["result"]["content"][0]["type"], "image");
        assert_eq!(good["result"]["content"][0]["mimeType"], "image/png");
        assert_eq!(good["result"]["content"][0]["data"], expected);
        assert_ne!(good["result"]["isError"], true);
        for path in [
            "/beta/pixel.png".to_owned(),
            private.to_string_lossy().into_owned(),
        ] {
            let denied = call(json!({"workspace":"alpha","path":path}));
            assert_eq!(denied["result"]["isError"], true);
            assert!(!denied.to_string().contains(&expected));
        }
    }

    Settings::edit(
        &profile,
        SettingsEdit::Permission {
            name: "read".into(),
            enabled: false,
        },
    )
    .unwrap();
    let body = call_body(
        json!(3),
        "view_image",
        json!({"workspace":"alpha","path":"pixel.png"}),
    );
    assert_eq!(client.mcp(Some(&tokens.access), &body, &[]).status, 401);
    assert_eq!(
        support::post_json(
            raw_port,
            support::url_path(runtime.gemini_url().unwrap(), raw_port),
            &body
        )
        .status,
        404
    );
    assert!(runtime.shutdown().completed());
}

/// Linux exposes the actual Core V4A update engine only after explicit
/// owner Edit; it does not imitate the stricter held snippet CAS tool.
#[cfg(target_os = "linux")]
#[test]
fn linux_generic_patch_requires_explicit_edit_scope_and_preserves_strict_cas_hold() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, Settings, SettingsEdit};
    use comgu_profile::ProfileLease;
    let scratch = Scratch::new("gemini-generic-edit");
    let profile = scratch.profile();
    let project = scratch.dir("project");
    let docs = scratch.dir("docs");
    let a = scratch.file("project/a.txt", b"before-a\n");
    let b = scratch.file("project/b.txt", b"before-b\n");
    let other = scratch.file("docs/read.txt", b"read-only\n");
    let secret = scratch.file("outside.txt", b"outside\n");
    let lease = ProfileLease::try_acquire(&profile).unwrap();
    for root in [project, docs] {
        Settings::edit(&profile, SettingsEdit::Add(root)).unwrap();
    }
    for alias in ["project", "docs"] {
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: alias.into(),
                chatgpt: true,
                gemini: "read".into(),
            },
        )
        .unwrap();
    }
    let host = comgu_core_runtime::core_capabilities();
    let promote = |host_ceiling| SettingsEdit::ShareQualified {
        alias: "project".into(),
        chatgpt: true,
        gemini: "edit".into(),
        host_ceiling,
    };
    assert_eq!(
        Settings::edit(
            &profile,
            promote(comgu_core_runtime::read_only_capabilities(host))
        ),
        Err(comgu_core_runtime::SettingsError::GeminiEditUnavailable)
    );
    assert_eq!(
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: "project".into(),
                chatgpt: true,
                gemini: "edit".into(),
            }
        ),
        Err(comgu_core_runtime::SettingsError::GeminiEditUnavailable)
    );
    assert!(
        Settings::load(&profile)
            .unwrap()
            .gemini_edit_available("project", host)
    );
    Settings::edit(&profile, promote(host)).unwrap();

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
        .expect("authorized generic V4A editor");
    assert_eq!(
        generic["inputSchema"]["properties"]["workspace"]["enum"],
        json!(["project"])
    );
    assert!(tools.iter().all(|tool| tool["name"] != "files_patch_v1"));
    let call = |workspace: &str, patch: &str| {
        client
            .mcp(
                Some(&tokens.access),
                &call_body(
                    json!(17),
                    "apply_patch",
                    json!({"workspace":workspace, "patch":patch}),
                ),
                &[],
            )
            .rpc()
    };
    let result = call(
        "project",
        "*** Begin Patch\n*** Update File: a.txt\n@@\n-before-a\n+after-a\n*** Update File: b.txt\n@@\n-before-b\n+after-b\n*** End Patch",
    );
    assert_ne!(result["result"]["isError"], true, "{result}");
    assert_eq!(result["result"]["structuredContent"]["status"], "updated");
    assert_eq!(std::fs::read(&a).unwrap(), b"after-a\n");
    assert_eq!(std::fs::read(&b).unwrap(), b"after-b\n");
    for (workspace, patch) in [
        (
            "docs",
            "*** Begin Patch\n*** Update File: read.txt\n@@\n-read-only\n+bad\n*** End Patch",
        ),
        (
            "project",
            "*** Begin Patch\n*** Update File: /docs/read.txt\n@@\n-read-only\n+bad\n*** End Patch",
        ),
        (
            "project",
            "*** Begin Patch\n*** Update File: ../outside.txt\n@@\n-outside\n+bad\n*** End Patch",
        ),
        (
            "project",
            "*** Begin Patch\n*** Add File: new.txt\n+bad\n*** End Patch",
        ),
        (
            "project",
            "*** Begin Patch\n*** Delete File: a.txt\n*** End Patch",
        ),
        (
            "project",
            "*** Begin Patch\n*** Update File: a.txt\n*** Move to: renamed.txt\n@@\n-after-a\n+bad\n*** End Patch",
        ),
    ] {
        let denied = call(workspace, patch);
        assert_eq!(denied["result"]["isError"], true, "{denied}");
    }
    assert_eq!(std::fs::read(&a).unwrap(), b"after-a\n");
    assert_eq!(std::fs::read(&other).unwrap(), b"read-only\n");
    assert_eq!(std::fs::read(&secret).unwrap(), b"outside\n");
    assert!(!a.with_file_name("new.txt").exists());
    assert!(!a.with_file_name("renamed.txt").exists());
    Settings::edit(
        &profile,
        SettingsEdit::Share {
            alias: "project".into(),
            chatgpt: true,
            gemini: "read".into(),
        },
    )
    .unwrap();
    assert_eq!(client.mcp(Some(&tokens.access), &call_body(json!(18), "apply_patch",
        json!({"workspace":"project","patch":"*** Begin Patch\n*** Update File: a.txt\n@@\n-after-a\n+bad\n*** End Patch"})), &[]).status, 401);
    assert_eq!(std::fs::read(&a).unwrap(), b"after-a\n");
    runtime.shutdown();
}

/// Unsupported Unix production builds have no qualified native mutation backend.
/// Even a folder explicitly configured as edit must fail closed.
#[cfg(all(unix, not(target_os = "linux")))]
#[test]
fn unsupported_platform_production_edit_grant_keeps_read_image_find_only() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, Settings, SettingsEdit};
    use comgu_profile::ProfileLease;
    let scratch = Scratch::new("edit-hold");
    let profile = scratch.profile();
    let root = scratch.dir("project");
    let file = scratch.file("project/a.txt", b"unchanged");
    let lease = ProfileLease::try_acquire(&profile).unwrap();
    Settings::edit(&profile, SettingsEdit::Add(root)).unwrap();
    let original = Settings::load(&profile).unwrap();
    let owner_share = || SettingsEdit::ShareQualified {
        alias: "project".into(),
        chatgpt: true,
        gemini: "edit".into(),
        host_ceiling: comgu_core_runtime::core_capabilities(),
    };
    assert_eq!(
        Settings::edit(&profile, owner_share()),
        Err(comgu_core_runtime::SettingsError::GeminiEditUnavailable)
    );
    assert_eq!(Settings::load(&profile).unwrap(), original);
    let legacy_share = |mode: &str| SettingsEdit::Share {
        alias: "project".into(),
        chatgpt: true,
        gemini: mode.into(),
    };
    let settings_path = profile.join(comgu_core_runtime::SETTINGS_FILE);
    let before = std::fs::read(&settings_path).unwrap();
    assert_eq!(
        Settings::edit(&profile, legacy_share("edit")),
        Err(comgu_core_runtime::SettingsError::GeminiEditUnavailable)
    );
    assert_eq!(std::fs::read(&settings_path).unwrap(), before);
    // Explicit synthetic persisted preference from another platform: no
    // production edit API may create this on an unsupported platform.
    let mut fixture: serde_json::Value = serde_json::from_slice(&before).unwrap();
    fixture["approved_roots"][0]["gemini"] = json!("edit");
    std::fs::write(&settings_path, serde_json::to_vec(&fixture).unwrap()).unwrap();
    Settings::edit(&profile, owner_share()).unwrap();
    Settings::edit(&profile, legacy_share("edit")).unwrap();
    let settings = Settings::load(&profile).unwrap();
    assert!(!settings.gemini_edit_available("project", comgu_core_runtime::core_capabilities()));
    let runtime = CoreRuntime::start(CoreRuntimeConfig::new(&profile), lease).unwrap();
    let port = runtime.mcp_port().unwrap();
    let path = support::url_path(runtime.gemini_url().unwrap(), port);
    assert_eq!(
        support::tool_names(&support::post_json(port, path, &support::list_body(false))),
        ["read", "view_image", "find"]
    );
    let denied=support::post_json(port,path,&support::call_body(json!(1),"files_patch_v1",json!({
        "path":"a.txt","expected_sha256":comgu_gemini_gateway::crypto::digest_hex(b"unchanged"),
        "patch":{"old_text":"unchanged","new_text":"changed"}
    }))).rpc();
    assert_eq!(denied["error"]["code"], -32602);
    assert_eq!(std::fs::read(file).unwrap(), b"unchanged");
    runtime.shutdown();
    let _lease = ProfileLease::try_acquire(&profile).unwrap();
    Settings::edit(&profile, legacy_share("read")).unwrap();
    let after_downgrade = std::fs::read(&settings_path).unwrap();
    assert_eq!(
        Settings::edit(&profile, legacy_share("edit")),
        Err(comgu_core_runtime::SettingsError::GeminiEditUnavailable)
    );
    assert_eq!(
        Settings::edit(&profile, owner_share()),
        Err(comgu_core_runtime::SettingsError::GeminiEditUnavailable)
    );
    assert_eq!(std::fs::read(&settings_path).unwrap(), after_downgrade);
    Settings::edit(&profile, legacy_share("off")).unwrap();
}

#[cfg(unix)]
#[test]
fn gemini_full_desktop_requires_actual_backend_and_exact_host_ceiling() {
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
    let scratch = Scratch::new("gemini-full-desktop-no-backend");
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
                gemini: "read".into(),
            },
        )
        .unwrap();
        Settings::edit(&profile, SettingsEdit::GeminiDesktopEnabled(true)).unwrap();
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
        ["read", "view_image", "find"]
    );
    let unavailable = projection(&runtime);
    assert!(!unavailable.capabilities.screen && !unavailable.capabilities.control);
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
        ["read", "view_image", "find", "observe"]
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
    Settings::edit(&profile, SettingsEdit::GeminiDesktopEnabled(false)).unwrap();
    let revoked = projection(&runtime);
    assert!(
        !revoked.capabilities.screen
            && !revoked.capabilities.control
            && !revoked.capabilities.clipboard_read
            && !revoked.capabilities.clipboard_write
    );
    assert!(
        !revoked
            .tools
            .iter()
            .any(|tool| (tool.name == "observe" || tool.name == "computer") && tool.live)
    );
    runtime.shutdown();
}

#[test]
fn oauth_workspace_revoke_mid_forward_withholds_read_find_image_and_confirmed_patch_receipts() {
    use comgu_mcp_server::{
        BoxFuture, CoreBackend, CoreTool, EffectiveCapabilities, ToolCall, ToolContent, ToolOutcome,
    };
    use std::sync::{Mutex, mpsc};
    struct PausedWorkspace {
        entered: mpsc::SyncSender<()>,
        proceed: Arc<Mutex<mpsc::Receiver<()>>>,
    }
    impl PausedWorkspace {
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
    impl CoreBackend for PausedWorkspace {
        fn gemini_read_workspaces(&self) -> Option<&[String]> {
            static ROOTS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
            Some(ROOTS.get_or_init(|| vec!["project".into()]))
        }
        fn gemini_view_image(&self) -> bool {
            true
        }
        fn gemini_edit_workspaces(&self) -> Option<&[String]> {
            self.gemini_read_workspaces()
        }
        fn gemini_apply_patch_workspaces(&self) -> Option<&[String]> {
            self.gemini_read_workspaces()
        }

        fn call_gemini_patch<'a>(
            &'a self,
            _: &'a serde_json::Value,
            _: LiveContext,
        ) -> BoxFuture<'a, ToolOutcome> {
            self.delayed(true, false)
        }
        fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
            self.delayed(
                call.tool == CoreTool::ApplyPatch,
                call.tool == CoreTool::ViewImage,
            )
        }
    }
    const MODERN: &str = "2026-07-28";
    for (tool, modern) in [
        "read",
        "find",
        "view_image",
        "files_patch_v1",
        "apply_patch",
    ]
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
            NativeCoreBackend::new(Arc::new(ApprovedRoots::new())),
        )
        .with_gemini_backend(
            caps,
            PausedWorkspace {
                entered: entered_tx,
                proceed: Arc::new(Mutex::new(proceed_rx)),
            },
        )
        .with_gemini_guard(|| true)
        .start()
        .unwrap();
        // The raw workspace owner grant stays current. Only this authenticated
        // OAuth access session is revoked while the backend has the request.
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
        if matches!(tool, "files_patch_v1" | "apply_patch") {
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
            assert_eq!(
                rpc["result"]["structuredContent"],
                json!({"status":"updated","result_withheld":true})
            );
            assert!(rpc.to_string().contains("Do not replay"));
        } else {
            assert_eq!(response.status, 401);
            assert_eq!(response.json()["error"], "invalid_token");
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
                gemini: "read".into(),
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
                gemini: "read".into(),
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

/// Exercise actual startup/consent/transport admission with ordinary scratch
/// roots and no process launch. The separate hosted native fixture below
/// verifies real execution and PTY under the existing OS confiner.
#[cfg(target_os = "linux")]
#[test]
fn gemini_command_catalog_requires_explicit_owner_workspace_and_never_raw_route() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, Settings, SettingsEdit};
    use comgu_profile::ProfileLease;
    let scratch = Scratch::new("gemini-command-gate");
    let profile = scratch.profile();
    let clock = TestClock::new(1_700_000_000_000);
    let mut lease = Some(ProfileLease::try_acquire(&profile).unwrap());
    for alias in ["alpha", "beta"] {
        Settings::edit(&profile, SettingsEdit::Add(scratch.dir(alias))).unwrap();
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: alias.into(),
                chatgpt: true,
                gemini: "read".into(),
            },
        )
        .unwrap();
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
    let read_list = client.mcp(Some(&old.access), &list_body(), &[]).rpc();
    assert!(!read_list.to_string().contains("\"name\":\"exec_command\""));
    let old_raw = runtime.route_tokens().clone();
    let host = comgu_core_runtime::core_capabilities();
    let consent = Settings::load(&profile)
        .unwrap()
        .gemini_command_selection("alpha", host)
        .unwrap();
    Settings::edit(
        &profile,
        SettingsEdit::GeminiCommand {
            alias: "alpha".into(),
            enabled: true,
            host_ceiling: host,
            selection: Some(consent),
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
    let catalog = list["result"]["tools"].as_array().unwrap();
    for name in ["read", "view_image", "find", "exec_command", "write_stdin"] {
        assert!(catalog.iter().any(|tool| tool["name"] == name), "{list}");
    }
    let exec = catalog
        .iter()
        .find(|tool| tool["name"] == "exec_command")
        .unwrap();
    assert_eq!(
        exec["inputSchema"]["properties"]["workspace"]["enum"],
        json!(["alpha"])
    );
    let port = runtime.mcp_port().unwrap();
    let raw_path = support::url_path(runtime.gemini_url().unwrap(), port);
    let raw_list = support::post_json(port, raw_path, &list_body()).rpc();
    assert!(!raw_list.to_string().contains("\"name\":\"exec_command\""));
    let call = |workspace: &str, workdir: &str| {
        call_body(
            json!(31),
            "exec_command",
            json!({"workspace":workspace,"workdir":workdir,"cmd":"printf fixture","request_id":"gate-test"}),
        )
    };
    for (workspace, workdir) in [("beta", "/beta"), ("alpha", "/beta")] {
        let denied = client
            .mcp(Some(&tokens.access), &call(workspace, workdir), &[])
            .rpc();
        assert_eq!(denied["result"]["isError"], true, "{denied}");
    }
    let denied_raw = support::post_json(port, raw_path, &call("alpha", "/alpha")).rpc();
    assert_eq!(
        denied_raw["error"]["message"], "Tool exec_command not found",
        "{denied_raw}"
    );
    assert_eq!(client.mcp(None, &call("alpha", "/alpha"), &[]).status, 401);
    Settings::edit(
        &profile,
        SettingsEdit::GeminiCommand {
            alias: "alpha".into(),
            enabled: false,
            host_ceiling: Default::default(),
            selection: None,
        },
    )
    .unwrap();
    assert_eq!(
        client
            .mcp(Some(&tokens.access), &call("alpha", "/alpha"), &[])
            .status,
        401
    );
    assert!(runtime.shutdown().completed());
}

/// Real native Core terminal over the authenticated Gemini endpoint,
/// including a live OAuth expiry/refresh and durable status query. This is
/// run by the existing hosted Ubuntu workspace test job; no personal PC or
/// external OAuth provider/credentials are involved.
#[cfg(target_os = "linux")]
#[test]
fn gemini_scoped_native_terminal_survives_oauth_refresh_without_replaying_job() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, Settings, SettingsEdit};
    use comgu_profile::ProfileLease;
    let scratch = Scratch::new("gemini-command-native");
    let profile = scratch.profile();
    let clock = TestClock::new(1_700_000_000_000);
    let lease = ProfileLease::try_acquire(&profile).unwrap();
    Settings::edit(&profile, SettingsEdit::Add(scratch.dir("alpha"))).unwrap();
    Settings::edit(
        &profile,
        SettingsEdit::Share {
            alias: "alpha".into(),
            chatgpt: true,
            gemini: "read".into(),
        },
    )
    .unwrap();
    let host = comgu_core_runtime::core_capabilities();
    let selected = Settings::load(&profile)
        .unwrap()
        .gemini_command_selection("alpha", host)
        .unwrap();
    Settings::edit(
        &profile,
        SettingsEdit::GeminiCommand {
            alias: "alpha".into(),
            enabled: true,
            host_ceiling: host,
            selection: Some(selected),
        },
    )
    .unwrap();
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
    let args = json!({"workspace":"alpha","workdir":"/alpha","cmd":"printf 'READY\\n'; read -r value; printf 'RECEIVED:%s\\n' \"$value\"",
        "tty":true,"yield_time_ms":250,"request_id":"native-one"});
    let body = call_body(json!(1), "exec_command", args.clone());
    let first = client.mcp(Some(&token.access), &body, &[]).rpc();
    assert_ne!(first["result"]["isError"], true, "{first}");
    let job = first["result"]["structuredContent"]["job_id"]
        .as_str()
        .expect("durable job")
        .to_owned();
    let status = call_body(
        json!(2),
        "write_stdin",
        json!({"workspace":"alpha","job_id":job,"mode":"status"}),
    );
    let until = std::time::Instant::now() + Duration::from_secs(12);
    loop {
        let response = client.mcp(Some(&token.access), &status, &[]).rpc();
        assert_ne!(
            response["result"]["structuredContent"]["job_state"], "failed",
            "{response}"
        );
        if response["result"]["structuredContent"]["session_id"].is_number() {
            break;
        }
        assert!(std::time::Instant::now() < until, "{response}");
        std::thread::sleep(Duration::from_millis(30));
    }
    // Actual access expiry/refresh must not cancel the owned running process.
    clock.advance(ACCESS_TTL_MS + 1);
    assert_eq!(client.mcp(Some(&token.access), &status, &[]).status, 401);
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
    let duplicate = client.mcp(Some(access), &body, &[]).rpc();
    assert_eq!(
        duplicate["result"]["structuredContent"]["job_id"], job,
        "{duplicate}"
    );
    let input = call_body(
        json!(3),
        "write_stdin",
        json!({"workspace":"alpha","job_id":job,"chars":"ordinary fixture input\n","request_id":"native-input","yield_time_ms":250}),
    );
    let response = client.mcp(Some(access), &input, &[]).rpc();
    assert_ne!(response["result"]["isError"], true, "{response}");
    let until = std::time::Instant::now() + Duration::from_secs(12);
    loop {
        let result = client.mcp(Some(access), &status, &[]).rpc();
        let receipt = &result["result"]["structuredContent"];
        assert_ne!(receipt["job_state"], "failed", "{result}");
        if receipt["job_state"] == "succeeded" {
            assert_eq!(receipt["exit_code"], 0);
            assert!(
                receipt["detail"]
                    .as_str()
                    .unwrap()
                    .contains("RECEIVED:ordinary fixture input"),
                "{result}"
            );
            break;
        }
        assert!(std::time::Instant::now() < until, "{result}");
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(runtime.shutdown().completed());
}

/// Real OAuth and native single-root backend on the disposable hosted runner.
/// No real account, tunnel or user computer is involved.
#[cfg(target_os = "linux")]
#[test]
fn equivalent_oauth_workspace_has_core_operations_without_widening_legacy_or_raw() {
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
    Settings::edit(
        &profile,
        SettingsEdit::Share {
            alias: "alpha".into(),
            chatgpt: true,
            gemini: "read".into(),
        },
    )
    .unwrap();
    let host = comgu_core_runtime::core_capabilities();
    let selection = Settings::load(&profile)
        .unwrap()
        .gemini_shared_selection("beta", host)
        .unwrap();
    Settings::edit(
        &profile,
        SettingsEdit::GeminiShared {
            alias: "beta".into(),
            chatgpt: true,
            host_ceiling: host,
            selection,
            desktop: false,
        },
    )
    .unwrap();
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
            "find",
            "apply_patch",
            "exec_command",
            "write_stdin"
        ]
    );
    let patch = tools
        .iter()
        .find(|tool| tool["name"] == "apply_patch")
        .unwrap();
    assert_eq!(
        patch["inputSchema"]["properties"]["workspace"]["enum"],
        json!(["beta"])
    );
    let call = |name: &str, args| {
        client
            .mcp(Some(&tokens.access), &call_body(json!(21), name, args), &[])
            .rpc()
    };
    let read = call("read", json!({"workspace":"beta","paths":["/beta"]}));
    assert_ne!(read["result"]["isError"], true, "{read}");
    assert!(read.to_string().contains("full.txt"));
    assert!(!read.to_string().contains("legacy.txt"));
    let digest = call(
        "read",
        json!({"workspace":"beta","paths":["full.txt"],"text_digest":true}),
    );
    assert!(
        digest
            .to_string()
            .contains(&comgu_gemini_gateway::crypto::digest_hex(
                b"full original\n"
            ))
    );
    let image = call("view_image", json!({"workspace":"beta","path":"pixel.png"}));
    assert_eq!(image["result"]["content"][0]["mimeType"], "image/png");
    let find = call(
        "find",
        json!({"workspace":"beta","query":"full.txt","mode":"name"}),
    );
    assert!(find.to_string().contains("full.txt"));
    let created = call(
        "apply_patch",
        json!({"workspace":"beta","patch":"*** Begin Patch\n*** Add File: new.txt\n+new content\n*** End Patch"}),
    );
    assert_ne!(created["result"]["isError"], true, "{created}");
    assert_eq!(
        std::fs::read(beta.join("new.txt")).unwrap(),
        b"new content\n"
    );
    let moved = call(
        "apply_patch",
        json!({"workspace":"beta","patch":"*** Begin Patch\n*** Update File: new.txt\n*** Move to: moved.txt\n@@\n-new content\n+moved content\n*** End Patch"}),
    );
    assert_ne!(moved["result"]["isError"], true, "{moved}");
    assert!(!beta.join("new.txt").exists());
    assert_eq!(
        std::fs::read(beta.join("moved.txt")).unwrap(),
        b"moved content\n"
    );
    let deleted = call(
        "apply_patch",
        json!({"workspace":"beta","patch":"*** Begin Patch\n*** Delete File: moved.txt\n*** End Patch"}),
    );
    assert_ne!(deleted["result"]["isError"], true, "{deleted}");
    assert!(!beta.join("moved.txt").exists());
    let denied = call(
        "apply_patch",
        json!({"workspace":"alpha","patch":"*** Begin Patch\n*** Delete File: legacy.txt\n*** End Patch"}),
    );
    assert_eq!(denied["result"]["isError"], true, "{denied}");
    let denied = call(
        "apply_patch",
        json!({"workspace":"beta","patch":"*** Begin Patch\n*** Delete File: /alpha/legacy.txt\n*** End Patch"}),
    );
    assert_eq!(denied["result"]["isError"], true, "{denied}");
    let raw = support::post_json(runtime.mcp_port().unwrap(),
        &format!("/mcp/gemini/{}", runtime.route_tokens().gemini()),
        &call_body(json!(22), "apply_patch", json!({"workspace":"beta","patch":"*** Begin Patch\n*** Delete File: full.txt\n*** End Patch"}))).rpc();
    assert!(
        raw.get("error").is_some() || raw["result"]["isError"] == true,
        "{raw}"
    );
    assert_eq!(std::fs::read(&full).unwrap(), b"full original\n");
    assert_eq!(std::fs::read(&legacy).unwrap(), b"legacy unchanged\n");
    Settings::edit(
        &profile,
        SettingsEdit::Share {
            alias: "beta".into(),
            chatgpt: true,
            gemini: "off".into(),
        },
    )
    .unwrap();
    assert_eq!(
        client
            .mcp(
                Some(&tokens.access),
                &call_body(
                    json!(23),
                    "read",
                    json!({"workspace":"beta","paths":["full.txt"]})
                ),
                &[]
            )
            .status,
        401
    );
    assert_eq!(std::fs::read(&full).unwrap(), b"full original\n");
    runtime.shutdown();
}
