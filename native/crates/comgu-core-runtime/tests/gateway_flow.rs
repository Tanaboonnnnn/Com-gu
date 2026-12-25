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

    // A genuine OAuth bearer still does not establish local native window
    // consent. The in-process desktop boundary refuses both legacy calls.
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

/// Unix production builds have no qualified native mutation backend.
/// Even a folder explicitly configured as edit must fail closed.
#[cfg(unix)]
#[test]
fn unsupported_platform_production_edit_grant_keeps_read_find_only() {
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
        ["read", "find"]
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
        ["read", "find"]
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
        ["read", "find", "observe"]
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
fn oauth_workspace_revoke_mid_forward_withholds_read_find_and_confirmed_patch_receipts() {
    use comgu_mcp_server::{
        BoxFuture, CoreBackend, EffectiveCapabilities, ToolCall, ToolContent, ToolOutcome,
    };
    use std::sync::{Mutex, mpsc};
    struct PausedWorkspace {
        entered: mpsc::SyncSender<()>,
        proceed: Arc<Mutex<mpsc::Receiver<()>>>,
    }
    impl PausedWorkspace {
        fn delayed(&self, patch: bool) -> BoxFuture<'static, ToolOutcome> {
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
        fn gemini_edit_workspaces(&self) -> Option<&[String]> {
            self.gemini_read_workspaces()
        }
        fn call_gemini_patch<'a>(
            &'a self,
            _: &'a serde_json::Value,
            _: LiveContext,
        ) -> BoxFuture<'a, ToolOutcome> {
            self.delayed(true)
        }
        fn call<'a>(&'a self, _: ToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
            self.delayed(false)
        }
    }
    const MODERN: &str = "2026-07-28";
    for (tool, modern) in ["read", "find", "files_patch_v1"]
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
        if tool == "files_patch_v1" {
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
