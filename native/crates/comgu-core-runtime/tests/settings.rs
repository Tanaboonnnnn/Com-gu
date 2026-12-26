#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_core_backend::NativeCoreBackend;
use comgu_core_runtime::{
    ApprovedRoot, BoundedLog, ConnectionConfig, ConnectionEnablement, ConnectionManager,
    ConnectionState, ConnectionStatus, ConnectionsState, DEFAULT_LOG_LIMIT_BYTES,
    GeminiGatewayConfig, MAX_APPROVED_ROOTS, MAX_SETTINGS_BYTES, OPENAI_HEALTH_FILE, RouteSpec,
    SETTINGS_FILE, Settings, SettingsError, ShutdownStep,
};
use comgu_files::ApprovedRoots;
use comgu_mcp_server::{LiveContext, McpServer, McpServerConfig, RunningServer};
use comgu_provider_mocks::{
    DUMMY_OPENAI_API_KEY, DUMMY_TUNNEL_ID, DUMMY_ZROK_TOKEN, RESERVED_NAME, TailscaleMock,
    ZrokMock, shared_serve_config,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use support::Scratch;

const TAILSCALE_HOST: &str = "node.fixture.ts.net";
const TAILSCALE_SHARED: &str = "https://node.fixture.ts.net/comgu";
const LOCAL_PORT: u16 = 43_827;
const PROOF_PATH: &str = "/.well-known/comgu-route-check/abcdefghijklmnopqrstuvwxyz012345";
const PROOF_RESPONSE: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopq";

fn settings_json(roots: &[(&str, &Path)], flags: [bool; 4], read_only: bool) -> Vec<u8> {
    let roots: Vec<String> = roots
        .iter()
        .map(|(alias, path)| {
            format!(
                "{{\"alias\":{},\"path\":{}}}",
                serde_json::to_string(alias).unwrap(),
                serde_json::to_string(path.to_string_lossy().as_ref()).unwrap()
            )
        })
        .collect();
    format!(
        "{{\"version\":1,\"approved_roots\":[{}],\"connections\":{{\"gemini_gateway\":{},\"tailscale\":{},\"zrok2\":{},\"openai_tunnel\":{}}},\"read_only\":{}}}",
        roots.join(","),
        flags[0], flags[1], flags[2], flags[3], read_only
    )
    .into_bytes()
}

fn canonical(path: &Path) -> PathBuf {
    let canonical = fs::canonicalize(path).unwrap();
    #[cfg(windows)]
    {
        let text = canonical.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    canonical
}

fn write_settings(profile: &Path, bytes: &[u8]) {
    fs::write(profile.join(SETTINGS_FILE), bytes).unwrap();
}

fn start_server(scratch: &Scratch) -> (RunningServer, PathBuf) {
    let root = scratch.dir("server-project");
    scratch.file("server-project/a.txt", b"alpha\n");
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

#[test]
fn load_accepts_valid_settings_and_canonicalizes_roots() {
    let scratch = Scratch::new("settings-valid");
    let profile = scratch.profile();
    let root = scratch.dir("root");
    scratch.dir("root/sub");
    let other = scratch.dir("root/other");
    let spelling = root.join("sub").join("..").join("other");
    write_settings(
        &profile,
        &settings_json(&[("project", &spelling)], [true, false, true, false], true),
    );
    let settings = Settings::load(&profile).unwrap();
    assert_eq!(
        settings.approved_roots,
        vec![ApprovedRoot {
            chatgpt: true,
            gemini: "off".into(),
            gemini_command: false,
            gemini_command_identity: None,
            gemini_full_grant: None,
            alias: "project".to_owned(),
            path: canonical(&other),
        }]
    );
    assert_eq!(
        settings.connections,
        ConnectionEnablement {
            gemini_gateway: true,
            tailscale: false,
            zrok2: true,
            openai_tunnel: false,
        }
    );
    assert!(settings.read_only);
    assert_eq!(
        settings.root_pairs(),
        vec![("project".to_owned(), canonical(&other))]
    );

    let empty = scratch.dir("empty");
    assert_eq!(Settings::load(&empty), Ok(Settings::default()));
}

#[test]
fn load_refuses_malformed_unknown_oversized_and_unsafe_files() {
    let scratch = Scratch::new("settings-invalid");
    let profile = scratch.profile();
    write_settings(&profile, b"{");
    assert_eq!(Settings::load(&profile), Err(SettingsError::Malformed));

    let root = scratch.dir("root");
    let valid = String::from_utf8(settings_json(&[("project", &root)], [false; 4], false)).unwrap();
    write_settings(
        &profile,
        valid
            .replace("\"read_only\":false", "\"read_only\":false,\"extra\":true")
            .as_bytes(),
    );
    assert_eq!(Settings::load(&profile), Err(SettingsError::UnknownField));

    write_settings(&profile, &vec![b' '; MAX_SETTINGS_BYTES + 1]);
    assert_eq!(Settings::load(&profile), Err(SettingsError::TooLarge));

    let directory_profile = scratch.dir("directory-profile");
    fs::create_dir(directory_profile.join(SETTINGS_FILE)).unwrap();
    assert_eq!(
        Settings::load(&directory_profile),
        Err(SettingsError::Unsafe)
    );

    #[cfg(unix)]
    {
        let target = scratch.file("target.json", valid.as_bytes());
        let link_profile = scratch.dir("link-profile");
        std::os::unix::fs::symlink(&target, link_profile.join(SETTINGS_FILE)).unwrap();
        assert_eq!(Settings::load(&link_profile), Err(SettingsError::Unsafe));
    }
}

#[test]
fn load_refuses_invalid_duplicate_and_overlapping_roots() {
    let scratch = Scratch::new("settings-roots");
    let profile = scratch.profile();
    let root = scratch.dir("root");
    let child = scratch.dir("root/child");
    let file = scratch.file("file.txt", b"x");
    let too_many: Vec<PathBuf> = (0..=MAX_APPROVED_ROOTS)
        .map(|index| scratch.dir(&format!("many/{index}")))
        .collect();
    let too_many_roots: Vec<String> = too_many
        .iter()
        .enumerate()
        .map(|(index, path)| {
            format!(
                "{{\"alias\":\"root{index}\",\"path\":{}}}",
                serde_json::to_string(path.to_string_lossy().as_ref()).unwrap()
            )
        })
        .collect();
    let too_many_json = format!(
        "{{\"version\":1,\"approved_roots\":[{}],\"connections\":{{\"gemini_gateway\":false,\"tailscale\":false,\"zrok2\":false,\"openai_tunnel\":false}},\"read_only\":false}}",
        too_many_roots.join(",")
    );
    let cases: Vec<Vec<u8>> = vec![
        settings_json(
            &[("project", Path::new("relative/path"))],
            [false; 4],
            false,
        ),
        settings_json(
            &[("project", Path::new(r"\\server\share"))],
            [false; 4],
            false,
        ),
        settings_json(
            &[("project", Path::new("//server/share"))],
            [false; 4],
            false,
        ),
        settings_json(&[("project", Path::new("/"))], [false; 4], false),
        settings_json(
            &[("project", &scratch.path.join("missing"))],
            [false; 4],
            false,
        ),
        settings_json(&[("project", &file)], [false; 4], false),
        settings_json(&[("Bad Alias", &root)], [false; 4], false),
        settings_json(
            &[("project", &root), ("project", &child)],
            [false; 4],
            false,
        ),
        settings_json(&[("project", &root), ("other", &root)], [false; 4], false),
        settings_json(&[("project", &root), ("other", &child)], [false; 4], false),
        settings_json(&[("project", &child), ("other", &root)], [false; 4], false),
        too_many_json.into_bytes(),
    ];
    for bytes in cases {
        write_settings(&profile, &bytes);
        assert_eq!(
            Settings::load(&profile),
            Err(SettingsError::InvalidRoot),
            "{}",
            String::from_utf8_lossy(&bytes)
        );
    }
    #[cfg(windows)]
    {
        write_settings(
            &profile,
            &settings_json(&[("project", Path::new(r"C:\"))], [false; 4], false),
        );
        assert_eq!(Settings::load(&profile), Err(SettingsError::InvalidRoot));
    }
}

#[test]
fn connection_config_maps_settings_flags() {
    let scratch = Scratch::new("settings-connections");
    let profile = scratch.profile();
    let root = scratch.dir("root");

    write_settings(&profile, &settings_json(&[], [false; 4], false));
    let disabled = Settings::load(&profile).unwrap();
    let config = disabled.connection_config();
    assert!(config.gateway.is_none());
    assert!(config.tailscale.is_none());
    assert!(config.zrok.is_none());
    assert!(config.openai.is_none());
    assert_eq!(
        config.effective_enablement(),
        ConnectionEnablement::default()
    );

    write_settings(
        &profile,
        &settings_json(&[("project", &root)], [true; 4], false),
    );
    let enabled = Settings::load(&profile).unwrap();
    let config = enabled.connection_config();
    assert!(config.gateway.is_some());
    assert!(config.tailscale.is_none());
    assert!(config.zrok.is_none());
    assert!(config.openai.is_none());
    assert_eq!(
        config.effective_enablement(),
        ConnectionEnablement {
            gemini_gateway: true,
            tailscale: true,
            zrok2: true,
            openai_tunnel: true,
        }
    );

    let explicit = ConnectionConfig::new()
        .with_enablement(ConnectionEnablement {
            tailscale: true,
            ..ConnectionEnablement::default()
        })
        .with_gateway(GeminiGatewayConfig::start(
            RouteSpec::Manual {
                issuer: "https://bridge.example.test".to_owned(),
            },
            0,
        ));
    let merged = explicit.merged_with(config);
    assert_eq!(
        merged.effective_enablement(),
        ConnectionEnablement {
            gemini_gateway: true,
            tailscale: true,
            zrok2: true,
            openai_tunnel: true,
        }
    );
    let gateway = merged.gateway.expect("explicit gateway config wins");
    assert!(format!("{gateway:?}").contains("restore: false"));
}

#[test]
fn enabled_connections_without_credentials_report_refused() {
    let scratch = Scratch::new("settings-refused");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);

    let disabled = Settings::default();
    let mut manager = ConnectionManager::start(
        ConnectionConfig::from_settings(&disabled),
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
        &profile,
        &server,
        &log,
    );
    for status in [
        manager.state().tailscale,
        manager.state().zrok,
        manager.state().openai,
        manager.state().gateway,
    ] {
        assert_eq!(status.state, ConnectionState::NotConfigured);
    }
    assert!(manager.shutdown().is_empty());

    let enabled = Settings {
        approved_roots: Vec::new(),
        connections: ConnectionEnablement {
            gemini_gateway: true,
            tailscale: true,
            zrok2: true,
            openai_tunnel: true,
        },
        read_only: false,
        ..Settings::default()
    };
    let mut manager = ConnectionManager::start(
        ConnectionConfig::from_settings(&enabled),
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
        &profile,
        &server,
        &log,
    );
    let state = manager.state();
    assert_eq!(
        state.gateway,
        ConnectionStatus::refused("gemini route is not configured")
    );
    assert_eq!(
        state.tailscale,
        ConnectionStatus::refused("tailscale route is not configured")
    );
    assert_eq!(
        state.zrok,
        ConnectionStatus::refused("zrok credentials are not configured")
    );
    assert_eq!(
        state.openai,
        ConnectionStatus::refused("openai tunnel credentials are not configured")
    );
    assert!(manager.shutdown().is_empty());
}

fn write_connections(profile: &Path, connections: serde_json::Value) {
    let settings = serde_json::json!({
        "version": 1,
        "approved_roots": [],
        "connections": connections,
        "read_only": false,
    });
    write_settings(profile, &serde_json::to_vec(&settings).unwrap());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            profile.join(SETTINGS_FILE),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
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

fn channel_status(state: ConnectionsState, channel: &str) -> ConnectionStatus {
    match channel {
        "tailscale" => state.tailscale,
        "zrok2" => state.zrok,
        "openai_tunnel" => state.openai,
        "gemini_gateway" => state.gateway,
        _ => panic!("unknown channel {channel}"),
    }
}

#[test]
fn stored_channel_configs_start_from_settings() {
    let scratch = Scratch::new("settings-channels-start");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let tailscale = TailscaleMock::start_tcp().unwrap();
    tailscale.set_serve_config(shared_serve_config(TAILSCALE_HOST, LOCAL_PORT));
    let zrok = ZrokMock::start().unwrap();
    zrok.set_proof(PROOF_PATH, PROOF_RESPONSE);
    let binary = support::mock_tunnel_client_binary();
    let binary_text = binary.to_string_lossy().into_owned();
    write_connections(
        &profile,
        serde_json::json!({
            "gemini_gateway": false,
            "tailscale": {
                "enabled": true,
                "issuer": TAILSCALE_SHARED,
                "selected_root": "comgu-root",
                "local_port": LOCAL_PORT,
                "endpoint": format!("http://127.0.0.1:{}", tailscale.addr().port()),
            },
            "zrok2": {
                "enabled": true,
                "api_base_url": zrok.base_url(),
                "account_token": DUMMY_ZROK_TOKEN,
                "reserved_name": RESERVED_NAME,
                "surface": "core",
                "proof_base_url": zrok.base_url(),
                "proof_path": PROOF_PATH,
                "proof_response": PROOF_RESPONSE,
            },
            "openai_tunnel": {
                "enabled": true,
                "tunnel_id": DUMMY_TUNNEL_ID,
                "api_key": DUMMY_OPENAI_API_KEY,
                "binary_path": binary_text,
                "surface": "core",
            },
        }),
    );
    let settings = Settings::load(&profile).unwrap();
    let config = settings.connection_config();
    assert!(config.tailscale.is_some());
    assert!(config.zrok.is_some());
    assert!(config.openai.is_some());
    assert!(config.gateway.is_none());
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
    assert_eq!(state.gateway.state, ConnectionState::NotConfigured);
    assert_eq!(zrok.reservations(), vec![RESERVED_NAME.to_owned()]);
    assert!(profile.join(OPENAI_HEALTH_FILE).is_file());

    let debug = format!("{settings:?}");
    for secret in [
        DUMMY_OPENAI_API_KEY,
        DUMMY_TUNNEL_ID,
        DUMMY_ZROK_TOKEN,
        PROOF_PATH,
        PROOF_RESPONSE,
        TAILSCALE_SHARED,
        binary_text.as_str(),
    ] {
        assert!(!debug.contains(secret), "settings Debug leaked {secret}");
    }

    let steps = manager.shutdown();
    assert_eq!(
        steps,
        vec![
            ShutdownStep::OpenAiTunnelStopped,
            ShutdownStep::ZrokStopped,
            ShutdownStep::TailscaleStopped,
        ]
    );
    assert!(zrok.reservations().is_empty());
    assert!(!profile.join(OPENAI_HEALTH_FILE).exists());
    let log_text = fs::read_to_string(profile.join("core.log")).unwrap();
    for secret in [
        DUMMY_OPENAI_API_KEY,
        DUMMY_TUNNEL_ID,
        DUMMY_ZROK_TOKEN,
        PROOF_PATH,
        PROOF_RESPONSE,
    ] {
        assert!(!log_text.contains(secret), "core.log leaked {secret}");
    }
}

#[test]
fn incomplete_or_invalid_channel_configs_report_refused() {
    let scratch = Scratch::new("settings-channels-refused");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let binary = if cfg!(windows) {
        r"C:\comgu\tunnel-client.exe"
    } else {
        "/opt/comgu/tunnel-client"
    };
    let missing_binary = if cfg!(windows) {
        r"C:\comgu\missing-tunnel-client.exe"
    } else {
        "/opt/comgu/missing-tunnel-client"
    };
    let directory_binary = scratch.dir("not-a-binary");
    let directory_binary = directory_binary.to_string_lossy().into_owned();
    let cases: Vec<(serde_json::Value, &str, &str)> = vec![
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": {"enabled": true, "selected_root": "comgu-root", "local_port": LOCAL_PORT}, "zrok2": false, "openai_tunnel": false}),
            "tailscale",
            "tailscale route issuer is not configured",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": {"enabled": true, "issuer": "https://example.test/comgu", "selected_root": "comgu-root", "local_port": LOCAL_PORT}, "zrok2": false, "openai_tunnel": false}),
            "tailscale",
            "tailscale route issuer is invalid",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": {"enabled": true, "issuer": TAILSCALE_SHARED, "selected_root": "comgu-root", "local_port": 80}, "zrok2": false, "openai_tunnel": false}),
            "tailscale",
            "tailscale local port is invalid",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": {"enabled": true, "issuer": TAILSCALE_SHARED, "selected_root": "comgu-root", "local_port": LOCAL_PORT, "endpoint": "http://10.0.0.1:41112"}, "zrok2": false, "openai_tunnel": false}),
            "tailscale",
            "tailscale localapi endpoint refused",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": false, "zrok2": {"enabled": true, "api_base_url": "http://127.0.0.1:43829", "reserved_name": RESERVED_NAME, "proof_base_url": "http://127.0.0.1:43829", "proof_path": PROOF_PATH, "proof_response": PROOF_RESPONSE}, "openai_tunnel": false}),
            "zrok2",
            "zrok account token is not configured",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": false, "zrok2": {"enabled": true, "api_base_url": "https://api.zrok.io", "account_token": DUMMY_ZROK_TOKEN, "reserved_name": RESERVED_NAME, "proof_base_url": "http://127.0.0.1:43829", "proof_path": PROOF_PATH, "proof_response": PROOF_RESPONSE}, "openai_tunnel": false}),
            "zrok2",
            "zrok api endpoint refused",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": false, "zrok2": {"enabled": true, "api_base_url": "http://127.0.0.1:43829", "account_token": DUMMY_ZROK_TOKEN, "reserved_name": "Bad Name", "proof_base_url": "http://127.0.0.1:43829", "proof_path": PROOF_PATH, "proof_response": PROOF_RESPONSE}, "openai_tunnel": false}),
            "zrok2",
            "zrok reserved name refused",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": false, "zrok2": {"enabled": true, "api_base_url": "http://127.0.0.1:43829", "account_token": DUMMY_ZROK_TOKEN, "reserved_name": RESERVED_NAME, "proof_base_url": "http://127.0.0.1:43829", "proof_path": "/.well-known/comgu-route-check/short", "proof_response": PROOF_RESPONSE}, "openai_tunnel": false}),
            "zrok2",
            "zrok proof refused",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": false, "zrok2": {"enabled": true, "api_base_url": "http://127.0.0.1:43829", "account_token": DUMMY_ZROK_TOKEN, "reserved_name": RESERVED_NAME, "proof_base_url": "https://tan-comgu-mcp.shares.zrok.io", "proof_path": PROOF_PATH, "proof_response": PROOF_RESPONSE}, "openai_tunnel": false}),
            "zrok2",
            "zrok proof invalid",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": false, "zrok2": false, "openai_tunnel": {"enabled": true, "api_key": DUMMY_OPENAI_API_KEY, "binary_path": binary}}),
            "openai_tunnel",
            "openai tunnel id is not configured",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": false, "zrok2": false, "openai_tunnel": {"enabled": true, "tunnel_id": "tunnel_xyz", "api_key": DUMMY_OPENAI_API_KEY, "binary_path": binary}}),
            "openai_tunnel",
            "openai tunnel id invalid",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": false, "zrok2": false, "openai_tunnel": {"enabled": true, "tunnel_id": DUMMY_TUNNEL_ID, "binary_path": binary}}),
            "openai_tunnel",
            "openai api key is not configured",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": false, "zrok2": false, "openai_tunnel": {"enabled": true, "tunnel_id": DUMMY_TUNNEL_ID, "api_key": DUMMY_OPENAI_API_KEY}}),
            "openai_tunnel",
            "openai tunnel client binary is not configured",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": false, "zrok2": false, "openai_tunnel": {"enabled": true, "tunnel_id": DUMMY_TUNNEL_ID, "api_key": DUMMY_OPENAI_API_KEY, "binary_path": "tunnel-client.exe"}}),
            "openai_tunnel",
            "openai tunnel client binary invalid",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": false, "zrok2": false, "openai_tunnel": {"enabled": true, "tunnel_id": DUMMY_TUNNEL_ID, "api_key": DUMMY_OPENAI_API_KEY, "binary_path": r"\\server\share\tunnel-client.exe"}}),
            "openai_tunnel",
            "openai tunnel client binary invalid",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": false, "zrok2": false, "openai_tunnel": {"enabled": true, "tunnel_id": DUMMY_TUNNEL_ID, "api_key": DUMMY_OPENAI_API_KEY, "binary_path": missing_binary}}),
            "openai_tunnel",
            "openai tunnel client binary unavailable",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": false, "zrok2": false, "openai_tunnel": {"enabled": true, "tunnel_id": DUMMY_TUNNEL_ID, "api_key": DUMMY_OPENAI_API_KEY, "binary_path": directory_binary}}),
            "openai_tunnel",
            "openai tunnel client binary is not a regular file",
        ),
        (
            serde_json::json!({"gemini_gateway": false, "tailscale": false, "zrok2": false, "openai_tunnel": {"enabled": true, "tunnel_id": DUMMY_TUNNEL_ID, "api_key": DUMMY_OPENAI_API_KEY, "binary_path": binary, "surface": "desktop"}}),
            "openai_tunnel",
            "openai tunnel surface is invalid",
        ),
    ];
    for (connections, channel, reason) in cases {
        write_connections(&profile, connections);
        let settings = Settings::load(&profile).unwrap();
        let mut manager = ConnectionManager::start(
            settings.connection_config(),
            Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
            &profile,
            &server,
            &log,
        );
        let status = channel_status(manager.state(), channel);
        assert_eq!(
            status,
            ConnectionStatus::refused(reason),
            "channel {channel}"
        );
        assert!(manager.shutdown().is_empty());
    }
}

#[test]
fn disabled_channels_with_stored_config_stay_not_configured() {
    let scratch = Scratch::new("settings-channels-disabled");
    let profile = scratch.profile();
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let binary = support::mock_tunnel_client_binary();
    write_connections(
        &profile,
        serde_json::json!({
            "gemini_gateway": false,
            "tailscale": {
                "enabled": false,
                "issuer": TAILSCALE_SHARED,
                "selected_root": "comgu-root",
                "local_port": LOCAL_PORT,
            },
            "zrok2": {
                "enabled": false,
                "api_base_url": "http://127.0.0.1:43829",
                "account_token": DUMMY_ZROK_TOKEN,
                "reserved_name": RESERVED_NAME,
                "proof_base_url": "http://127.0.0.1:43829",
                "proof_path": PROOF_PATH,
                "proof_response": PROOF_RESPONSE,
            },
            "openai_tunnel": {
                "enabled": false,
                "tunnel_id": DUMMY_TUNNEL_ID,
                "api_key": DUMMY_OPENAI_API_KEY,
                "binary_path": binary.to_string_lossy(),
            },
        }),
    );
    let settings = Settings::load(&profile).unwrap();
    assert_eq!(settings.connections, ConnectionEnablement::default());
    let config = settings.connection_config();
    assert!(config.tailscale.is_none());
    assert!(config.zrok.is_none());
    assert!(config.openai.is_none());
    let mut manager = ConnectionManager::start(
        config,
        Some(comgu_gemini_gateway::PairingGrant::new([1; 32], || true)),
        &profile,
        &server,
        &log,
    );
    for status in [
        manager.state().tailscale,
        manager.state().zrok,
        manager.state().openai,
        manager.state().gateway,
    ] {
        assert_eq!(status.state, ConnectionState::NotConfigured);
    }
    assert!(manager.shutdown().is_empty());
}

/// Windows' supported owner enters via an explicitly admitted held profile,
/// not the generic Unix lease constructor. These tests exercise atomic
/// Settings::edit on a disposable synthetic directory under a fixture-only
/// exclusive file handle; they do not qualify Windows owner/profile setup.
#[cfg(windows)]
fn windows_settings_fixture_lock(profile: &Path) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    assert!(matches!(
        comgu_profile::ProfileLease::try_acquire(profile),
        Err(comgu_profile::LeaseError::Unsupported)
    ));
    // A freshly created, zero-share Windows file handle exclusively owns
    // this fixture for its lifetime without the newer File::try_lock API.
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .create_new(true)
        .open(profile.join(".settings-test-fixture.lock"))
        .unwrap()
}

#[cfg(any(unix, windows))]
#[test]
fn owner_can_enable_and_disable_saved_providers_without_changing_credentials() {
    use comgu_core_runtime::SettingsEdit;
    let scratch = Scratch::new("settings-toggle-provider");
    let profile = scratch.profile();
    #[cfg(unix)]
    let _lease = comgu_profile::ProfileLease::try_acquire(&profile).unwrap();
    #[cfg(windows)]
    let _fixture_lock = windows_settings_fixture_lock(&profile);
    let (server, _root) = start_server(&scratch);
    let log = BoundedLog::open(&profile, DEFAULT_LOG_LIMIT_BYTES);
    let tailscale = TailscaleMock::start_tcp().unwrap();
    tailscale.set_serve_config(shared_serve_config(TAILSCALE_HOST, LOCAL_PORT));
    let zrok = ZrokMock::start().unwrap();
    zrok.set_proof(PROOF_PATH, PROOF_RESPONSE);
    // The fixture tunnel client is local only and the other two adapters
    // contact the explicit loopback test services above.
    let binary = support::mock_tunnel_client_binary();
    let initial = serde_json::json!({
        "gemini_gateway": false,
        "tailscale": {
            "enabled": false, "issuer": TAILSCALE_SHARED,
            "selected_root": "comgu-root", "local_port": LOCAL_PORT,
            "endpoint": format!("http://127.0.0.1:{}", tailscale.addr().port())
        },
        "zrok2": {
            "enabled": false, "api_base_url": zrok.base_url(), "account_token": DUMMY_ZROK_TOKEN,
            "reserved_name": RESERVED_NAME, "surface": "core", "proof_base_url": zrok.base_url(),
            "proof_path": PROOF_PATH, "proof_response": PROOF_RESPONSE
        },
        "openai_tunnel": {
            "enabled": false, "tunnel_id": DUMMY_TUNNEL_ID,
            "api_key": DUMMY_OPENAI_API_KEY, "binary_path": binary.to_string_lossy(), "surface": "core"
        }
    });
    write_connections(&profile, initial.clone());
    let channels = ["tailscale", "zrok2", "openai_tunnel"];
    let saved = Settings::load(&profile).unwrap();
    for channel in channels {
        assert!(saved.saved_provider_ready(channel));
    }
    assert_eq!(saved.connections, ConnectionEnablement::default());
    assert!(zrok.reservations().is_empty());
    assert!(!profile.join(OPENAI_HEALTH_FILE).exists());
    let mut expected = initial.clone();
    for channel in channels {
        Settings::edit(
            &profile,
            SettingsEdit::ProviderEnabled {
                name: channel.into(),
                enabled: true,
            },
        )
        .unwrap();
        expected[channel]["enabled"] = serde_json::json!(true);
    }
    // Only the enable bits change, not secrets, endpoints, surface selection
    // or a different provider's configuration.
    let read_channels = || {
        let doc: serde_json::Value =
            serde_json::from_slice(&fs::read(profile.join(SETTINGS_FILE)).unwrap()).unwrap();
        doc["connections"].clone()
    };
    let protected = read_channels();
    let mut after_disable = initial;
    for (provider, field) in [("openai_tunnel", "api_key"), ("zrok2", "account_token")] {
        let value = &protected[provider][field];
        assert!(value["os_vault_v1"].is_string());
        expected[provider][field] = value.clone();
        after_disable[provider][field] = value.clone();
    }
    let disk = fs::read_to_string(profile.join(SETTINGS_FILE)).unwrap();
    assert!(!disk.contains(DUMMY_OPENAI_API_KEY));
    assert!(!disk.contains(DUMMY_ZROK_TOKEN));
    assert_eq!(protected, expected);
    let mut manager = ConnectionManager::start(
        Settings::load(&profile).unwrap().connection_config(),
        None,
        &profile,
        &server,
        &log,
    );
    wait_for_state(&manager, |state| {
        state.openai == ConnectionStatus::running("openai tunnel connected")
    });
    assert_eq!(
        manager.state().zrok,
        ConnectionStatus::running("zrok loopback proof matched; public route unverified")
    );
    assert_eq!(
        manager.state().tailscale,
        ConnectionStatus::running("tailscale serve mapping matches")
    );
    assert!(profile.join(OPENAI_HEALTH_FILE).exists());
    assert_eq!(zrok.reservations(), vec![RESERVED_NAME.to_owned()]);
    for channel in channels {
        Settings::edit(
            &profile,
            SettingsEdit::ProviderEnabled {
                name: channel.into(),
                enabled: false,
            },
        )
        .unwrap();
    }
    assert_eq!(read_channels(), after_disable);
    manager.shutdown();
    // Like the desktop owner Lifecycle, shut down the existing generation
    // before starting the next one from the newly saved settings.
    assert!(!profile.join(OPENAI_HEALTH_FILE).exists());
    assert!(zrok.reservations().is_empty());
    let mut stopped = ConnectionManager::start(
        Settings::load(&profile).unwrap().connection_config(),
        None,
        &profile,
        &server,
        &log,
    );
    assert_eq!(stopped.state(), ConnectionsState::all_not_configured());
    assert!(stopped.shutdown().is_empty());
}

#[cfg(any(unix, windows))]
#[test]
fn saved_provider_toggle_rejects_unknown_incomplete_and_raw_gemini_configuration() {
    use comgu_core_runtime::SettingsEdit;
    let scratch = Scratch::new("settings-provider-toggle-refusal");
    let profile = scratch.profile();
    #[cfg(unix)]
    let _lease = comgu_profile::ProfileLease::try_acquire(&profile).unwrap();
    #[cfg(windows)]
    let _fixture_lock = windows_settings_fixture_lock(&profile);
    let path = profile.join(SETTINGS_FILE);
    write_connections(
        &profile,
        serde_json::json!({
            "gemini_gateway": false, "tailscale": false, "zrok2": true,
            "openai_tunnel": {
                "enabled": false, "tunnel_id": DUMMY_TUNNEL_ID,
                "api_key": DUMMY_OPENAI_API_KEY,
                "binary_path": support::mock_tunnel_client_binary().to_string_lossy(),
                "surface": "gemini"
            }
        }),
    );
    let original = fs::read(&path).unwrap();
    let ready = Settings::load(&profile).unwrap();
    for name in [
        "openai_tunnel",
        "tailscale",
        "zrok2",
        "gemini_gateway",
        "unknown",
    ] {
        assert!(!ready.saved_provider_ready(name));
        assert!(
            Settings::edit(
                &profile,
                SettingsEdit::ProviderEnabled {
                    name: name.into(),
                    enabled: true
                }
            )
            .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), original);
    }
    // Disable is permitted even if the existing provider config is broken.
    Settings::edit(
        &profile,
        SettingsEdit::ProviderEnabled {
            name: "zrok2".into(),
            enabled: false,
        },
    )
    .unwrap();
    assert!(!Settings::load(&profile).unwrap().connections.zrok2);
}

#[test]
fn optional_openai_desktop_id_must_be_distinct_and_well_formed() {
    assert!(Settings::validate_openai_desktop_id(DUMMY_TUNNEL_ID, None).is_ok());
    assert!(
        Settings::validate_openai_desktop_id(
            DUMMY_TUNNEL_ID,
            Some("tunnel_abcdef0123456789abcdef0123456789")
        )
        .is_ok()
    );
    assert!(Settings::validate_openai_desktop_id(DUMMY_TUNNEL_ID, Some(DUMMY_TUNNEL_ID)).is_err());
    assert!(Settings::validate_openai_desktop_id(DUMMY_TUNNEL_ID, Some("invalid")).is_err());
}
#[cfg(any(unix, windows))]
#[test]
fn saved_openai_desktop_id_validation_refuses_only_invalid_optional_lane() {
    use comgu_core_runtime::SettingsEdit;
    let scratch = Scratch::new("settings-desktop-id-validation");
    let profile = scratch.profile();
    #[cfg(unix)]
    let _lease = comgu_profile::ProfileLease::try_acquire(&profile).unwrap();
    #[cfg(windows)]
    let _fixture_lock = windows_settings_fixture_lock(&profile);
    // Actual locally owned executable, never launched or contacted.
    let binary = std::env::current_exe().unwrap();
    let path = profile.join(SETTINGS_FILE);
    let valid_id = "tunnel_abcdef0123456789abcdef0123456789";
    for (id, invalid, ready) in [
        (None, false, false),
        (Some(""), false, false),
        (Some("malformed"), true, false),
        (Some(DUMMY_TUNNEL_ID), true, false),
        (Some(valid_id), false, true),
    ] {
        let mut channels = serde_json::json!({
            "gemini_gateway": false, "tailscale": false, "zrok2": false,
            "openai_tunnel": {"enabled": false, "tunnel_id": DUMMY_TUNNEL_ID,
                "api_key": DUMMY_OPENAI_API_KEY, "binary_path": binary.to_string_lossy(), "surface": "core"}
        });
        if let Some(id) = id {
            channels["openai_tunnel"]["desktop_tunnel_id"] = serde_json::json!(id);
        }
        write_connections(&profile, channels.clone());
        let saved = Settings::load(&profile).unwrap();
        assert!(saved.saved_provider_ready("openai_tunnel"));
        assert_eq!(saved.openai_desktop_invalid(), invalid);
        assert_eq!(saved.openai_desktop_saved(), ready);
        assert!(saved.connection_config().openai.is_none());
        assert!(saved.connection_config().openai_desktop.is_none());
        // There is no separate arbitrary Desktop enable mutation.
        let before = fs::read(&path).unwrap();
        assert!(
            Settings::edit(
                &profile,
                SettingsEdit::ProviderEnabled {
                    name: "openai_desktop".into(),
                    enabled: true
                }
            )
            .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        Settings::edit(
            &profile,
            SettingsEdit::ProviderEnabled {
                name: "openai_tunnel".into(),
                enabled: true,
            },
        )
        .unwrap();
        channels["openai_tunnel"]["enabled"] = serde_json::json!(true);
        let enabled = Settings::load(&profile).unwrap();
        assert!(enabled.connections.openai_tunnel);
        assert_eq!(enabled.openai_desktop_invalid(), invalid);
        assert_eq!(enabled.openai_desktop_saved(), ready);
        let config = enabled.connection_config();
        assert!(config.openai.is_some(), "valid Core must stay usable");
        assert_eq!(config.openai_desktop.is_some(), ready);
        let doc: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let protected = &doc["connections"]["openai_tunnel"]["api_key"];
        assert!(protected["os_vault_v1"].is_string());
        assert!(!doc.to_string().contains(DUMMY_OPENAI_API_KEY));
        channels["openai_tunnel"]["api_key"] = protected.clone();
        assert_eq!(
            doc["connections"], channels,
            "preserve the private optional ID for repair"
        );
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            assert!(!format!("{enabled:?}").contains(id));
        }
    }
}

#[cfg(unix)]
#[test]
fn first_openai_setup_writes_only_disabled_private_configuration() {
    use comgu_core_runtime::SettingsEdit;
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new("settings-first-openai");
    let profile = scratch.profile();
    let _lease = comgu_profile::ProfileLease::try_acquire(&profile).unwrap();
    let binary = support::mock_tunnel_client_binary();
    let settings_path = profile.join(SETTINGS_FILE);
    let desktop_id = "tunnel_abcdef0123456789abcdef0123456789";
    assert!(!settings_path.exists());
    assert!(
        Settings::load(&profile)
            .unwrap()
            .openai_setup_available(&profile)
    );
    Settings::edit(
        &profile,
        SettingsEdit::ConfigureOpenAiCore {
            tunnel_id: DUMMY_TUNNEL_ID.into(),
            desktop_tunnel_id: Some(desktop_id.into()),
            api_key: DUMMY_OPENAI_API_KEY.into(),
            binary: binary.clone(),
        },
    )
    .unwrap();
    let saved = Settings::load(&profile).unwrap();
    assert!(saved.openai_setup_available(&profile));
    assert!(saved.saved_provider_ready("openai_tunnel"));
    assert!(!saved.connections.openai_tunnel);
    assert!(saved.connection_config().openai.is_none());
    assert!(!profile.join(OPENAI_HEALTH_FILE).exists());
    assert_eq!(
        fs::metadata(&settings_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(saved.openai_desktop_saved());
    assert!(!format!("{saved:?}").contains(DUMMY_OPENAI_API_KEY));
    assert!(!format!("{saved:?}").contains(desktop_id));
    let doc: serde_json::Value =
        serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();
    assert!(doc["connections"]["openai_tunnel"]["api_key"]["os_vault_v1"].is_string());
    assert!(!doc.to_string().contains(DUMMY_OPENAI_API_KEY));
    assert_eq!(doc["connections"]["openai_tunnel"]["surface"], "core");
    assert_eq!(
        doc["connections"]["openai_tunnel"]["desktop_tunnel_id"],
        desktop_id
    );
    assert_eq!(doc["connections"]["openai_tunnel"]["enabled"], false);
    assert_eq!(doc["connections"]["zrok2"], false);
    assert_eq!(doc["connections"]["tailscale"], false);
    assert_eq!(doc["connections"]["gemini_gateway"], false);

    Settings::edit(
        &profile,
        SettingsEdit::ProviderEnabled {
            name: "openai_tunnel".into(),
            enabled: true,
        },
    )
    .unwrap();
    let enabled = fs::read(&settings_path).unwrap();
    assert_eq!(
        Settings::edit(
            &profile,
            SettingsEdit::ConfigureOpenAiCore {
                tunnel_id: DUMMY_TUNNEL_ID.into(),
                desktop_tunnel_id: None,
                api_key: "sk-other-fixture".into(),
                binary
            }
        ),
        Err(SettingsError::DisableProviderFirst)
    );
    assert_eq!(fs::read(&settings_path).unwrap(), enabled);
}

// This only edits a disposable private profile; it does not start a helper,
// authenticate, simulate a live connection or require a real OpenAI key.
#[cfg(target_os = "linux")]
#[test]
fn confirmed_openai_setup_is_one_protected_edit_and_forget_removes_only_a_disabled_key() {
    use comgu_core_runtime::SettingsEdit;
    let scratch = Scratch::new("openai-owner-edits");
    let profile = scratch.profile();
    let _lease = comgu_profile::ProfileLease::try_acquire(&profile).unwrap();
    let path = profile.join(SETTINGS_FILE);
    let desktop = "tunnel_abcdef0123456789abcdef0123456789";
    let binary = support::mock_tunnel_client_binary();
    Settings::edit(&profile, SettingsEdit::Add(scratch.dir("project"))).unwrap();
    let before: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    Settings::edit(
        &profile,
        SettingsEdit::ConfigureAndEnableOpenAiCore {
            tunnel_id: DUMMY_TUNNEL_ID.into(),
            desktop_tunnel_id: Some(desktop.into()),
            api_key: DUMMY_OPENAI_API_KEY.into(),
            binary,
        },
    )
    .unwrap();
    let enabled_bytes = fs::read(&path).unwrap();
    let enabled_doc: serde_json::Value = serde_json::from_slice(&enabled_bytes).unwrap();
    let enabled = Settings::load(&profile).unwrap();
    assert!(enabled.connections.openai_tunnel && enabled.openai_desktop_saved());
    assert_eq!(enabled.openai_credential_state(), "protected");
    assert_eq!(
        enabled.openai_setup_ids(),
        (Some(DUMMY_TUNNEL_ID), Some(desktop))
    );
    assert_eq!(enabled_doc["approved_roots"], before["approved_roots"]);
    assert!(enabled_doc["connections"]["openai_tunnel"]["api_key"]["os_vault_v1"].is_string());
    assert!(!String::from_utf8_lossy(&enabled_bytes).contains(DUMMY_OPENAI_API_KEY));
    assert_eq!(
        Settings::edit(&profile, SettingsEdit::ForgetOpenAiCredential),
        Err(SettingsError::DisableProviderFirst)
    );
    assert_eq!(fs::read(&path).unwrap(), enabled_bytes);
    Settings::edit(
        &profile,
        SettingsEdit::ProviderEnabled {
            name: "openai_tunnel".into(),
            enabled: false,
        },
    )
    .unwrap();
    let mut expected: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    expected["connections"]["openai_tunnel"]
        .as_object_mut()
        .unwrap()
        .remove("api_key");
    Settings::edit(&profile, SettingsEdit::ForgetOpenAiCredential).unwrap();
    let after = Settings::load(&profile).unwrap();
    assert_eq!(after.openai_credential_state(), "missing");
    assert_eq!(
        after.openai_setup_ids(),
        (Some(DUMMY_TUNNEL_ID), Some(desktop))
    );
    assert!(!after.saved_provider_ready("openai_tunnel"));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(&path).unwrap()).unwrap(),
        expected
    );
    assert!(!profile.join(OPENAI_HEALTH_FILE).exists());
}

#[cfg(target_os = "linux")]
#[test]
fn forgetting_an_unmigratable_disabled_legacy_key_never_requires_vault_unlock() {
    use comgu_core_runtime::SettingsEdit;
    let scratch = Scratch::new("openai-forget-legacy");
    let profile = scratch.profile();
    let _lease = comgu_profile::ProfileLease::try_acquire(&profile).unwrap();
    write_connections(
        &profile,
        serde_json::json!({
            "openai_tunnel":{"enabled":false,"tunnel_id":DUMMY_TUNNEL_ID,
                "api_key":"synthetic unsealable legacy fixture"},
            "zrok2":false,"tailscale":false,"gemini_gateway":false
        }),
    );
    let path = profile.join(SETTINGS_FILE);
    let mut expected: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    expected["connections"]["openai_tunnel"]
        .as_object_mut()
        .unwrap()
        .remove("api_key");
    Settings::edit(&profile, SettingsEdit::ForgetOpenAiCredential).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(&path).unwrap()).unwrap(),
        expected
    );
}

#[cfg(target_os = "linux")]
#[test]
fn atomic_openai_setup_refuses_conflicting_publication_without_touching_credentials() {
    use comgu_core_runtime::SettingsEdit;
    let scratch = Scratch::new("openai-owner-conflict");
    let profile = scratch.profile();
    let _lease = comgu_profile::ProfileLease::try_acquire(&profile).unwrap();
    let binary = support::mock_tunnel_client_binary();
    // A valid, saved Quick Tunnel; nothing is executed or published.
    write_connections(
        &profile,
        serde_json::json!({
            "openai_tunnel":false,"zrok2":false,"tailscale":false,"gemini_gateway":false,
            "manual_origin":{"enabled":true,"local_port":43831,"generation":"a823456789abcdef0123456789abcdef","cloudflared_binary":binary}
        }),
    );
    let path = profile.join(SETTINGS_FILE);
    let prior = fs::read(&path).unwrap();
    assert!(Settings::load(&profile).unwrap().cloudflared_configured());
    assert_eq!(
        Settings::edit(
            &profile,
            SettingsEdit::ConfigureAndEnableOpenAiCore {
                tunnel_id: DUMMY_TUNNEL_ID.into(),
                desktop_tunnel_id: None,
                api_key: DUMMY_OPENAI_API_KEY.into(),
                binary,
            }
        ),
        Err(SettingsError::DisableProviderFirst)
    );
    assert_eq!(fs::read(&path).unwrap(), prior);
    assert!(!profile.join(OPENAI_HEALTH_FILE).exists());
}

#[test]
fn setup_projection_never_displays_an_unvalidated_tunnel_id_or_legacy_secret() {
    let scratch = Scratch::new("openai-safe-projection");
    let profile = scratch.profile();
    write_connections(
        &profile,
        serde_json::json!({
            "openai_tunnel":{"enabled":false,"api_key":DUMMY_OPENAI_API_KEY,
                "tunnel_id":DUMMY_OPENAI_API_KEY,"desktop_tunnel_id":"unvalidated-private-input"},
            "zrok2":false,"tailscale":false,"gemini_gateway":false
        }),
    );
    let saved = Settings::load(&profile).unwrap();
    assert_eq!(saved.openai_setup_ids(), (None, None));
    assert_eq!(saved.openai_credential_state(), "legacy_pending");
    assert_eq!(Settings::default().openai_credential_state(), "missing");
}

#[cfg(unix)]
#[test]
fn first_openai_setup_rejects_bad_inputs_and_model_shared_executable() {
    use comgu_core_runtime::SettingsEdit;
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new("settings-openai-refuse");
    let profile = scratch.profile();
    let _lease = comgu_profile::ProfileLease::try_acquire(&profile).unwrap();
    let binary = support::mock_tunnel_client_binary();
    for (id, key) in [
        ("bad-id", DUMMY_OPENAI_API_KEY.to_owned()),
        (DUMMY_TUNNEL_ID, "".to_owned()),
        (
            DUMMY_TUNNEL_ID,
            "key
value"
                .to_owned(),
        ),
        (DUMMY_TUNNEL_ID, "x".repeat(513)),
    ] {
        assert!(
            Settings::edit(
                &profile,
                SettingsEdit::ConfigureOpenAiCore {
                    tunnel_id: id.into(),
                    desktop_tunnel_id: None,
                    api_key: key,
                    binary: binary.clone()
                }
            )
            .is_err()
        );
        assert!(!profile.join(SETTINGS_FILE).exists());
    }
    let shared = scratch.dir("shared");
    let helper = scratch.file("shared/tunnel-client", b"fixture only; not executed");
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    Settings::edit(&profile, SettingsEdit::Add(shared)).unwrap();
    let before = fs::read(profile.join(SETTINGS_FILE)).unwrap();
    assert_eq!(
        Settings::edit(
            &profile,
            SettingsEdit::ConfigureOpenAiCore {
                tunnel_id: DUMMY_TUNNEL_ID.into(),
                desktop_tunnel_id: None,
                api_key: DUMMY_OPENAI_API_KEY.into(),
                binary: helper
            }
        ),
        Err(SettingsError::ProviderConfigurationUnavailable)
    );
    assert_eq!(fs::read(profile.join(SETTINGS_FILE)).unwrap(), before);
}

#[cfg(windows)]
#[test]
fn first_openai_setup_refuses_generic_windows_fixture_profiles() {
    let scratch = Scratch::new("settings-unqualified-windows");
    let profile = scratch.profile();
    // A synthetic temporary directory is not the installed owner's fixed
    // credential-storage authorization, even if generic parser fixtures work.
    assert!(!Settings::default().openai_setup_available(&profile));
    assert!(!Settings::default().tailscale_setup_available(&profile));
    assert!(!profile.join(SETTINGS_FILE).exists());
    let fake_installed = scratch.dir("ComGu5NativeState");
    assert!(Settings::load(&fake_installed).is_err());
}

#[cfg(unix)]
#[test]
fn saved_openai_helper_requires_owner_execute_permission() {
    use comgu_core_runtime::SettingsEdit;
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new("settings-provider-execute");
    let profile = scratch.profile();
    let _lease = comgu_profile::ProfileLease::try_acquire(&profile).unwrap();
    let binary = scratch.file("tunnel-client", b"fixture only; not executed");
    let path = profile.join(SETTINGS_FILE);
    write_connections(
        &profile,
        serde_json::json!({
            "gemini_gateway": false, "tailscale": false, "zrok2": false,
            "openai_tunnel": {
                "enabled": false, "tunnel_id": DUMMY_TUNNEL_ID,
                "api_key": DUMMY_OPENAI_API_KEY,
                "binary_path": binary.to_string_lossy(), "surface": "core"
            }
        }),
    );
    let unchanged = fs::read(&path).unwrap();
    for mode in [0o600, 0o611] {
        fs::set_permissions(&binary, fs::Permissions::from_mode(mode)).unwrap();
        assert!(
            !Settings::load(&profile)
                .unwrap()
                .saved_provider_ready("openai_tunnel")
        );
        assert_eq!(
            Settings::edit(
                &profile,
                SettingsEdit::ProviderEnabled {
                    name: "openai_tunnel".into(),
                    enabled: true
                }
            ),
            Err(SettingsError::ProviderConfigurationUnavailable)
        );
        assert_eq!(fs::read(&path).unwrap(), unchanged);
    }
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        Settings::load(&profile)
            .unwrap()
            .saved_provider_ready("openai_tunnel")
    );
}

#[cfg(unix)]
#[test]
fn secrets_settings_file_with_group_or_world_access_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new("settings-channels-mode");
    let profile = scratch.profile();
    let settings = serde_json::json!({
        "version": 1,
        "approved_roots": [],
        "connections": {
            "gemini_gateway": false,
            "tailscale": false,
            "zrok2": false,
            "openai_tunnel": {
                "enabled": true,
                "tunnel_id": DUMMY_TUNNEL_ID,
                "api_key": DUMMY_OPENAI_API_KEY,
                "binary_path": support::mock_tunnel_client_binary().to_string_lossy(),
            },
        },
        "read_only": false,
    });
    let path = profile.join(SETTINGS_FILE);
    fs::write(&path, serde_json::to_vec(&settings).unwrap()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        Settings::load(&profile),
        Err(SettingsError::InsecurePermissions)
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(Settings::load(&profile).is_ok());
}

#[test]
fn native_gemini_only_add_is_atomic_and_never_shares_the_folder_with_chatgpt() {
    use comgu_core_runtime::SettingsEdit;
    let scratch = Scratch::new("settings-gemini-only-add");
    let profile = scratch.profile();
    #[cfg(unix)]
    let _lease = comgu_profile::ProfileLease::try_acquire(&profile).unwrap();
    #[cfg(windows)]
    let _fixture_lock = windows_settings_fixture_lock(&profile);
    let chatgpt = scratch.dir("gpt-project");
    let gemini = scratch.dir("gemini-project");
    let nested = scratch.dir("gemini-project/nested");
    Settings::edit(&profile, SettingsEdit::Add(chatgpt.clone())).unwrap();
    Settings::edit(&profile, SettingsEdit::AddGeminiReadOnly(gemini.clone())).unwrap();
    let settings = Settings::load(&profile).unwrap();
    assert_eq!(settings.approved_roots.len(), 2);
    assert_eq!(settings.root_pairs().len(), 1);
    assert_eq!(settings.root_pairs()[0].1, canonical(&chatgpt));
    let root = settings
        .approved_roots
        .iter()
        .find(|root| root.path == canonical(&gemini))
        .unwrap();
    assert!(!root.chatgpt);
    assert_eq!(root.gemini, "read");
    assert!(!root.gemini_command);

    let settings_path = profile.join(SETTINGS_FILE);
    let before = fs::read(&settings_path).unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&before).unwrap();
    let row = &doc["approved_roots"][1];
    assert_eq!(row["chatgpt"], false);
    assert_eq!(row["gemini"], "read");
    assert!(row.get("gemini_full_grant").is_none());
    for invalid in [chatgpt, gemini, nested, profile.clone()] {
        assert!(Settings::edit(&profile, SettingsEdit::AddGeminiReadOnly(invalid)).is_err());
        assert_eq!(fs::read(&settings_path).unwrap(), before);
    }

    // A GPT request for the existing Gemini-only directory must not merge or
    // grant access as a side effect of selecting a duplicate path.
    assert!(Settings::edit(&profile, SettingsEdit::Add(root.path.clone())).is_err());
    assert_eq!(fs::read(&settings_path).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn gemini_only_add_refuses_profile_spelled_through_an_aliased_parent() {
    use comgu_core_runtime::SettingsEdit;
    use std::os::unix::fs::DirBuilderExt;
    let scratch = Scratch::new("settings-profile-alias");
    let real = scratch.dir("real");
    let alias = scratch.path.join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let profile = alias.join("comgu5");
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    builder.create(&profile).unwrap();
    let _lease = comgu_profile::ProfileLease::try_acquire(&profile).unwrap();
    assert!(Settings::edit(&profile, SettingsEdit::AddGeminiReadOnly(profile.clone())).is_err());
    assert!(!profile.join(SETTINGS_FILE).exists());
}

#[cfg(unix)]
#[test]
fn tailscale_observer_owner_setup_saves_disabled_stock_localapi_only() {
    use comgu_core_runtime::SettingsEdit;
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new("settings-tailscale-observer");
    let profile = scratch.profile();
    let _lease = comgu_profile::ProfileLease::try_acquire(&profile).unwrap();
    let shared = scratch.dir("project");
    Settings::edit(&profile, SettingsEdit::Add(shared)).unwrap();
    let path = profile.join(SETTINGS_FILE);
    let before = fs::read(&path).unwrap();
    let configure = |issuer: &str, root: &str, port| SettingsEdit::ConfigureTailscaleObserver {
        issuer: issuer.into(),
        selected_root: root.into(),
        local_port: port,
    };
    assert!(
        Settings::load(&profile)
            .unwrap()
            .tailscale_setup_available(&profile)
    );
    for (issuer, root, port) in [
        ("https://node.fixture.ts.net:8443", "project", 43827),
        ("https://node.fixture.ts.net", "project", 43827),
        ("https://evil.example/comgu", "project", 43827),
        ("https://node.fixture.ts.net/comgu", "unknown", 43827),
        ("https://node.fixture.ts.net/comgu", "project", 443),
    ] {
        assert!(Settings::edit(&profile, configure(issuer, root, port)).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    Settings::edit(
        &profile,
        configure("https://node.fixture.ts.net/comgu", "project", 43827),
    )
    .unwrap();
    let loaded = Settings::load(&profile).unwrap();
    assert!(loaded.saved_provider_ready("tailscale"));
    assert!(!loaded.connections.tailscale);
    assert!(loaded.connection_config().tailscale.is_none());
    assert!(loaded.tailscale_setup_available(&profile));
    assert!(!format!("{loaded:?}").contains("node.fixture.ts.net"));
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let doc: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        doc["connections"]["tailscale"],
        serde_json::json!({
            "enabled": false, "issuer": "https://node.fixture.ts.net/comgu",
            "selected_root": "project", "local_port": 43827
        })
    );
    assert_eq!(doc["connections"]["zrok2"], false);
    assert_eq!(doc["connections"]["openai_tunnel"], false);
    assert_eq!(doc["connections"]["gemini_gateway"], false);
    Settings::edit(
        &profile,
        SettingsEdit::ProviderEnabled {
            name: "tailscale".into(),
            enabled: true,
        },
    )
    .unwrap();
    let enabled = Settings::load(&profile).unwrap();
    assert!(!enabled.tailscale_setup_available(&profile));
    assert!(enabled.connection_config().tailscale.is_some());
    let before_replace = fs::read(&path).unwrap();
    assert_eq!(
        Settings::edit(
            &profile,
            configure("https://node.fixture.ts.net/comgu", "project", 43828)
        ),
        Err(SettingsError::DisableProviderFirst)
    );
    assert_eq!(fs::read(&path).unwrap(), before_replace);
}

#[cfg(unix)]
#[test]
fn owner_manual_origin_is_explicit_fixed_private_and_revocable() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, SettingsEdit};
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new("manual-origin");
    let profile = scratch.profile();
    let lease = comgu_profile::ProfileLease::try_acquire(&profile).unwrap();
    assert!(
        Settings::load(&profile)
            .unwrap()
            .manual_origin_port()
            .is_none()
    );
    assert!(Settings::edit(&profile, SettingsEdit::ManualOrigin(Some(0))).is_err());
    assert!(Settings::edit(&profile, SettingsEdit::ManualOrigin(Some(1023))).is_err());
    let probe = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    Settings::edit(&profile, SettingsEdit::ManualOrigin(Some(port))).unwrap();
    assert_eq!(
        Settings::load(&profile).unwrap().manual_origin_port(),
        Some(port)
    );
    assert_eq!(
        fs::metadata(profile.join(SETTINGS_FILE))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    // Existing native fixture bootstrap stays separate from external provider
    // or live account use. No remote share is created by this configuration.
    let runtime = CoreRuntime::start(
        CoreRuntimeConfig::new(profile.clone())
            .with_capabilities(comgu_core_runtime::core_capabilities()),
        lease,
    )
    .unwrap();
    let access = runtime.manual_origin_access().expect("exact fixed bind");
    let (url, desktop) = access.local_urls().unwrap();
    assert_eq!(
        url,
        format!(
            "http://127.0.0.1:{port}/mcp/core/{}",
            runtime.route_tokens().core()
        )
    );
    assert!(desktop.is_none());
    Settings::edit(&profile, SettingsEdit::ManualOrigin(None)).unwrap();
    assert!(access.local_urls().is_none());
    // Even saving the same port creates a fresh generation; the currently
    // retired listener can never regain access to this owner intent.
    Settings::edit(&profile, SettingsEdit::ManualOrigin(Some(port))).unwrap();
    assert!(access.local_urls().is_none());
    assert!(runtime.shutdown().completed());
}

#[cfg(target_os = "linux")]
#[test]
fn saved_cloudflared_without_fresh_native_receipt_never_starts_public_helper() {
    use comgu_core_runtime::{CloudflaredState, CoreRuntime, CoreRuntimeConfig, SettingsEdit};
    let scratch = Scratch::new("saved-quick-tunnel");
    let profile = scratch.profile();
    let lease = comgu_profile::ProfileLease::try_acquire(&profile).unwrap();
    // This is non-launching Cloudflared setup, which deliberately requires
    // trusted ancestor directories. The OpenAI hard-link fixture lives in
    // system temporary storage and is not valid under that separate policy.
    let binary = support::built_mock_tunnel_client_binary();
    let probe = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    // Saves local owner configuration only; this fixture never starts the helper.
    Settings::edit(
        &profile,
        SettingsEdit::ConfigureCloudflared {
            port,
            binary: binary.clone(),
        },
    )
    .unwrap();
    let saved = Settings::load(&profile).unwrap();
    assert!(saved.cloudflared_configured());
    // The saved config itself is not a native picker/confirmation receipt.
    // No native helper may start during a normal Core boot.
    let runtime = CoreRuntime::start(CoreRuntimeConfig::new(&profile), lease).unwrap();
    let access = runtime.cloudflared_access().unwrap();
    assert_eq!(access.status(), CloudflaredState::Stopped);
    assert!(access.public_urls().is_none());
    assert!(
        runtime.manual_origin_access().is_none(),
        "saved Quick Tunnel cannot resurrect an old externally mapped port without fresh native consent"
    );
    let local = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
        .expect("saved Quick Tunnel port remains closed and unclaimed");
    drop(local);
    let report = runtime.shutdown();
    assert!(report.completed());
    assert!(!report.steps.contains(&ShutdownStep::CloudflaredStopped));
}

#[cfg(target_os = "linux")]
#[test]
fn failed_legacy_provider_migration_refuses_launch_but_core_stays_live() {
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, SettingsEdit};
    let scratch = Scratch::new("legacy-credential-runtime-refusal");
    let profile = scratch.profile();
    let lease = comgu_profile::ProfileLease::try_acquire(&profile).unwrap();
    let binary = support::mock_tunnel_client_binary();
    let key = "synthetic fixture with a space";
    write_connections(
        &profile,
        serde_json::json!({
            "gemini_gateway":false,"tailscale":false,"zrok2":false,
            "openai_tunnel":{"enabled":true,"api_key":key,"tunnel_id":DUMMY_TUNNEL_ID,
                "binary_path":binary.to_string_lossy(),"surface":"core"}
        }),
    );
    let path = profile.join(SETTINGS_FILE);
    let prior = fs::read(&path).unwrap();
    let runtime = CoreRuntime::start(CoreRuntimeConfig::new(&profile), lease).unwrap();
    assert_eq!(
        runtime.connections().openai,
        ConnectionStatus::refused(
            "secure credential migration unavailable; original settings retained"
        )
    );
    assert!(!profile.join(OPENAI_HEALTH_FILE).exists());
    assert_eq!(fs::read(&path).unwrap(), prior);
    Settings::edit(
        &profile,
        SettingsEdit::ProviderEnabled {
            name: "openai_tunnel".into(),
            enabled: false,
        },
    )
    .unwrap();
    Settings::edit(&profile, SettingsEdit::ReadOnly(true)).unwrap();
    assert!(runtime.shutdown().completed());
    assert!(!Settings::load(&profile).unwrap().connections.openai_tunnel);
}
