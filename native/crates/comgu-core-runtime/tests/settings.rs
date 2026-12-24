#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_core_backend::NativeCoreBackend;
use comgu_core_runtime::{
    ApprovedRoot, BoundedLog, ConnectionConfig, ConnectionEnablement, ConnectionManager,
    ConnectionState, ConnectionStatus, DEFAULT_LOG_LIMIT_BYTES, GeminiGatewayConfig,
    MAX_APPROVED_ROOTS, MAX_SETTINGS_BYTES, RouteSpec, SETTINGS_FILE, Settings, SettingsError,
};
use comgu_files::ApprovedRoots;
use comgu_mcp_server::{LiveContext, McpServer, McpServerConfig, RunningServer};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use support::Scratch;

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
    };
    let mut manager = ConnectionManager::start(
        ConnectionConfig::from_settings(&enabled),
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
