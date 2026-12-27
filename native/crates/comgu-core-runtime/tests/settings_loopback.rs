#![cfg(unix)]
#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_core_runtime::{
    ConnectionState, ConnectionStatus, CoreRuntime, CoreRuntimeConfig, RuntimeError, SETTINGS_FILE,
    ShutdownStep,
};
use comgu_jobs::RuntimeConfig;
use comgu_local_control::Method;
use comgu_local_control::state::{
    SettingsSummaryData, decode_settings_summary_reply, encode_settings_summary_reply,
};
use comgu_local_control::status_client::StatusReply;
use comgu_local_control::token::read_token;
use comgu_local_control::transport::{self, StateClientError};
use comgu_profile::ProfileLease;
use serde_json::json;
use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};
use support::*;

fn write_settings(profile: &Path, roots: &[(&str, &Path)], flags: [bool; 4], read_only: bool) {
    let roots: Vec<serde_json::Value> = roots
        .iter()
        .map(|(alias, path)| json!({"alias": alias, "path": path.to_string_lossy()}))
        .collect();
    let value = json!({
        "version": 1,
        "approved_roots": roots,
        "connections": {
            "gemini_gateway": flags[0],
            "tailscale": flags[1],
            "zrok2": flags[2],
            "openai_tunnel": flags[3],
        },
        "read_only": read_only,
    });
    fs::write(
        profile.join(SETTINGS_FILE),
        serde_json::to_vec_pretty(&value).unwrap(),
    )
    .unwrap();
}

fn runtime_config(profile: &Path) -> CoreRuntimeConfig {
    CoreRuntimeConfig::new(profile)
        .with_runtime_config(RuntimeConfig::new(2).with_poll_interval_ms(10))
}

struct ShutdownGuard<'a> {
    profile: &'a Path,
    token: &'a str,
    armed: bool,
}

impl<'a> ShutdownGuard<'a> {
    fn new(profile: &'a Path, token: &'a str) -> Self {
        Self {
            profile,
            token,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ShutdownGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = transport::request(self.profile, self.token, Method::Shutdown);
        }
    }
}

fn wait_for_summary(profile: &Path, token: &str) -> SettingsSummaryData {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match transport::request_settings_summary(profile, token) {
            Ok(summary) => return summary,
            Err(StateClientError::Connect) => {}
            Err(error) => panic!("settings.summary failed: {error:?}"),
        }
        assert!(Instant::now() < deadline, "control socket did not answer");
        thread::sleep(Duration::from_millis(20));
    }
}

fn canonical(path: &Path) -> std::path::PathBuf {
    fs::canonicalize(path).unwrap()
}

#[test]
fn configured_root_serves_read_and_refuses_outside_paths() {
    let scratch = Scratch::new("settings-loopback");
    let profile = scratch.profile();
    let root = scratch.dir("project");
    scratch.file("project/a.txt", b"alpha\nbeta\n");
    let outside = scratch.file("outside/secret.txt", b"top secret\n");
    write_settings(&profile, &[("project", &root)], [false; 4], false);

    let lease = ProfileLease::try_acquire(&profile).unwrap();
    let runtime = CoreRuntime::start(runtime_config(&profile), lease).expect("runtime starts");
    assert!(runtime.health().healthy());
    let port = runtime.mcp_port().expect("mcp port");
    let core_url = runtime.core_url().expect("core url").to_owned();
    let core_path = url_path(&core_url, port).to_owned();
    let token = read_token(&profile).unwrap();
    let listener = transport::unix::bind_private(&profile).unwrap();
    let served = thread::scope(|scope| {
        let server = scope.spawn(|| runtime.serve_control_unix(&listener));
        let mut shutdown = ShutdownGuard::new(&profile, token.as_str());
        let summary = wait_for_summary(&profile, token.as_str());
        assert_eq!(summary.approved_roots.len(), 1);
        assert_eq!(summary.approved_roots[0].alias, "project");
        assert_eq!(
            summary.approved_roots[0].path,
            canonical(&root).to_string_lossy()
        );
        assert!(!summary.read_only);
        assert!(!summary.connections.gemini_gateway);
        assert!(!summary.connections.tailscale);
        assert!(!summary.connections.zrok2);
        assert!(!summary.connections.openai_tunnel);
        let reply = String::from_utf8(encode_settings_summary_reply(&summary)).unwrap();
        assert!(!reply.contains(token.as_str()), "reply leaked the token");
        assert_eq!(
            decode_settings_summary_reply(reply.as_bytes()),
            Ok(summary.clone())
        );

        let read = post_json(
            port,
            &core_path,
            &call_body(json!(1), "read", json!({ "paths": ["/project/a.txt"] })),
        );
        assert_eq!(read.status, 200);
        let rpc = read.sse_json();
        assert!(rpc["result"].get("isError").is_none(), "{rpc}");
        let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("\n1\talpha\n2\tbeta"), "{text}");
        assert!(!text.contains(&root.to_string_lossy().to_string()));

        let outside_virtual = post_json(
            port,
            &core_path,
            &call_body(
                json!(2),
                "read",
                json!({ "paths": ["/outside/secret.txt"] }),
            ),
        );
        assert_eq!(outside_virtual.status, 200);
        let rpc = outside_virtual.sse_json();
        assert_eq!(rpc["result"]["isError"], true, "{rpc}");
        let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.starts_with("--- /outside/secret.txt — ERROR ---\n"),
            "{text}"
        );
        assert!(text.contains("Approved roots: /project"), "{text}");
        assert!(!text.contains("top secret"), "{text}");
        assert!(
            !text.contains(&root.to_string_lossy().to_string()),
            "{text}"
        );

        let outside_native = post_json(
            port,
            &core_path,
            &call_body(
                json!(3),
                "read",
                json!({ "paths": [outside.to_string_lossy()] }),
            ),
        );
        assert_eq!(outside_native.status, 200);
        let rpc = outside_native.sse_json();
        assert_eq!(rpc["result"]["isError"], true, "{rpc}");
        let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains("native path is not inside an approved folder"),
            "{text}"
        );
        assert!(!text.contains("top secret"), "{text}");
        assert!(
            !text.contains(&root.to_string_lossy().to_string()),
            "{text}"
        );

        assert_eq!(
            transport::request(&profile, token.as_str(), Method::Shutdown),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        shutdown.disarm();
        server.join().expect("control thread")
    });
    assert!(served, "control loop stopped by shutdown");
    drop(listener);
    transport::unix::remove_own(&profile).unwrap();

    let report = runtime.shutdown();
    assert_eq!(
        report.steps,
        [
            ShutdownStep::McpServerStopped,
            ShutdownStep::ExecStopped,
            ShutdownStep::JobsStopped,
            ShutdownStep::LeaseReleased
        ]
    );
    assert!(report.completed());
    assert!(ProfileLease::try_acquire(&profile).is_ok());
    let log = fs::read_to_string(profile.join("core.log")).unwrap();
    assert!(log.contains("core_started"), "{log}");
    assert!(!log.contains(&root.to_string_lossy().to_string()), "{log}");
    assert!(!log.contains(token.as_str()), "log leaked the token");
}

#[test]
fn read_only_settings_disable_mutating_tools() {
    let scratch = Scratch::new("settings-readonly");
    let profile = scratch.profile();
    let root = scratch.dir("project");
    scratch.file("project/a.txt", b"alpha\n");
    write_settings(&profile, &[("project", &root)], [false; 4], true);

    let lease = ProfileLease::try_acquire(&profile).unwrap();
    let runtime = CoreRuntime::start(runtime_config(&profile), lease).expect("runtime starts");
    let capabilities = runtime.capabilities();
    assert!(capabilities.read);
    assert!(capabilities.search);
    assert!(capabilities.browse);
    assert!(capabilities.metadata);
    assert!(!capabilities.create);
    assert!(!capabilities.edit);
    assert!(!capabilities.move_file);
    assert!(!capabilities.delete_file);
    assert!(!capabilities.command);
    let port = runtime.mcp_port().expect("mcp port");
    let core_url = runtime.core_url().expect("core url").to_owned();
    let core_path = url_path(&core_url, port).to_owned();
    let token = read_token(&profile).unwrap();
    let listener = transport::unix::bind_private(&profile).unwrap();
    let served = thread::scope(|scope| {
        let server = scope.spawn(|| runtime.serve_control_unix(&listener));
        let mut shutdown = ShutdownGuard::new(&profile, token.as_str());
        let summary = wait_for_summary(&profile, token.as_str());
        assert!(summary.read_only);
        let list = post_json(port, &core_path, &list_body(false));
        assert_eq!(list.status, 200);
        assert_eq!(tool_names(&list), ["read", "view_image", "find"]);
        let tools = transport::request_tools_state(&profile, token.as_str()).unwrap();
        let core = &tools.surfaces[0];
        assert!(core.capabilities.read);
        assert!(core.capabilities.search);
        assert!(!core.capabilities.create);
        assert!(!core.capabilities.edit);
        assert!(!core.capabilities.move_file);
        assert!(!core.capabilities.delete_file);
        assert!(!core.capabilities.command);
        let core_tools: Vec<(&str, bool)> = core
            .tools
            .iter()
            .map(|tool| (tool.name.as_str(), tool.live))
            .collect();
        assert_eq!(
            core_tools,
            [("read", true), ("view_image", true), ("find", true)]
        );

        let patch = post_json(
            port,
            &core_path,
            &call_body(
                json!(1),
                "apply_patch",
                json!({ "patch": "*** Begin Patch\n*** Add File: /project/new.txt\n+hello\n*** End Patch" }),
            ),
        );
        assert_eq!(patch.status, 200);
        let rpc = patch.sse_json();
        assert_eq!(rpc["error"]["code"], -32602, "{rpc}");
        assert_eq!(
            rpc["error"]["message"], "Tool apply_patch not found",
            "{rpc}"
        );
        assert!(rpc.get("result").is_none(), "{rpc}");
        assert!(!root.join("new.txt").exists());

        let exec = post_json(
            port,
            &core_path,
            &call_body(
                json!(2),
                "exec_command",
                json!({ "cmd": "\"/bin/echo\" hi", "workdir": "/project" }),
            ),
        );
        assert_eq!(exec.status, 200);
        let rpc = exec.sse_json();
        assert_eq!(rpc["error"]["code"], -32602, "{rpc}");
        assert_eq!(
            rpc["error"]["message"], "Tool exec_command not found",
            "{rpc}"
        );
        assert!(rpc.get("result").is_none(), "{rpc}");

        let read = post_json(
            port,
            &core_path,
            &call_body(json!(3), "read", json!({ "paths": ["/project/a.txt"] })),
        );
        assert_eq!(read.status, 200);
        let rpc = read.sse_json();
        assert!(rpc["result"].get("isError").is_none(), "{rpc}");
        let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("\n1\talpha"), "{text}");

        assert_eq!(
            transport::request(&profile, token.as_str(), Method::Shutdown),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        shutdown.disarm();
        server.join().expect("control thread")
    });
    assert!(served, "control loop stopped by shutdown");
    drop(listener);
    transport::unix::remove_own(&profile).unwrap();
    let report = runtime.shutdown();
    assert!(report.completed());
    assert!(ProfileLease::try_acquire(&profile).is_ok());
}

#[test]
fn enabled_connections_without_credentials_report_refused() {
    let scratch = Scratch::new("settings-connections");
    let profile = scratch.profile();
    let root = scratch.dir("project");
    write_settings(&profile, &[("project", &root)], [true; 4], false);

    let lease = ProfileLease::try_acquire(&profile).unwrap();
    let runtime = CoreRuntime::start(runtime_config(&profile), lease).expect("runtime starts");
    let state = runtime.connections();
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
    assert_eq!(state.gateway.state, ConnectionState::Refused);
    let token = read_token(&profile).unwrap();
    let listener = transport::unix::bind_private(&profile).unwrap();
    let served = thread::scope(|scope| {
        let server = scope.spawn(|| runtime.serve_control_unix(&listener));
        let mut shutdown = ShutdownGuard::new(&profile, token.as_str());
        let summary = wait_for_summary(&profile, token.as_str());
        assert!(summary.connections.gemini_gateway);
        assert!(summary.connections.tailscale);
        assert!(summary.connections.zrok2);
        assert!(summary.connections.openai_tunnel);
        assert!(!summary.read_only);

        let connections = transport::request_connections_state(&profile, token.as_str()).unwrap();
        let channel = |name: &str| {
            connections
                .channels
                .iter()
                .find(|channel| channel.channel == name)
                .unwrap()
        };
        assert_eq!(channel("gemini_gateway").state, "refused");
        assert_eq!(
            channel("gemini_gateway").detail,
            "gemini route is not configured"
        );
        assert_eq!(channel("oai_tunnel").state, "refused");
        assert_eq!(
            channel("oai_tunnel").detail,
            "openai tunnel credentials are not configured"
        );
        assert_eq!(channel("tailscale").state, "refused");
        assert_eq!(
            channel("tailscale").detail,
            "tailscale route is not configured"
        );
        assert_eq!(channel("zrok2").state, "refused");
        assert_eq!(
            channel("zrok2").detail,
            "zrok credentials are not configured"
        );
        assert_eq!(channel("chatgpt_core").state, "listening");
        assert!(
            connections
                .channels
                .iter()
                .all(|channel| channel.channel != "dotmai")
        );

        assert_eq!(
            transport::request(&profile, token.as_str(), Method::Shutdown),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        shutdown.disarm();
        server.join().expect("control thread")
    });
    assert!(served, "control loop stopped by shutdown");
    drop(listener);
    transport::unix::remove_own(&profile).unwrap();
    let report = runtime.shutdown();
    assert_eq!(
        report.steps,
        [
            ShutdownStep::McpServerStopped,
            ShutdownStep::ExecStopped,
            ShutdownStep::JobsStopped,
            ShutdownStep::LeaseReleased
        ]
    );
    assert!(report.completed());
    assert!(ProfileLease::try_acquire(&profile).is_ok());
}

#[test]
fn invalid_settings_refuse_startup_before_creating_state() {
    let scratch = Scratch::new("settings-refuse");
    let profile = scratch.profile();
    let root = scratch.dir("project");
    let child = scratch.dir("project/child");
    let valid = json!({
        "version": 1,
        "approved_roots": [{"alias": "project", "path": root.to_string_lossy()}],
        "connections": {
            "gemini_gateway": false,
            "tailscale": false,
            "zrok2": false,
            "openai_tunnel": false,
        },
        "read_only": false,
    });
    let mut unknown = valid.clone();
    unknown["extra"] = json!(true);
    let overlap = json!({
        "version": 1,
        "approved_roots": [
            {"alias": "project", "path": root.to_string_lossy()},
            {"alias": "child", "path": child.to_string_lossy()},
        ],
        "connections": {
            "gemini_gateway": false,
            "tailscale": false,
            "zrok2": false,
            "openai_tunnel": false,
        },
        "read_only": false,
    });
    let cases = vec![
        b"{".to_vec(),
        serde_json::to_vec(&unknown).unwrap(),
        serde_json::to_vec(&overlap).unwrap(),
        vec![b' '; comgu_core_runtime::MAX_SETTINGS_BYTES + 1],
    ];
    for bytes in cases {
        fs::write(profile.join(SETTINGS_FILE), &bytes).unwrap();
        let lease = ProfileLease::try_acquire(&profile).unwrap();
        assert_eq!(
            CoreRuntime::start(runtime_config(&profile), lease).err(),
            Some(RuntimeError::Settings)
        );
        assert!(!profile.join("control.token").exists());
        assert!(!profile.join("mcp-routes.json").exists());
        assert!(!profile.join("v5-jobs.sqlite3").exists());
        assert!(!profile.join("core.log").exists());
        assert!(ProfileLease::try_acquire(&profile).is_ok());
    }
}

#[test]
fn folder_grants_are_independent_and_revocation_survives_reopen() {
    use comgu_core_runtime::{Settings, SettingsEdit};
    let scratch = Scratch::new("folder-policy");
    let profile = scratch.profile();
    let docs = scratch.dir("docs");
    let code = scratch.dir("code");
    scratch.file("docs/note.txt", b"docs-only");
    scratch.file("code/note.txt", b"code-only");
    write_settings(
        &profile,
        &[("docs", &docs), ("code", &code)],
        [false; 4],
        false,
    );
    for grant in ["read", "off"] {
        let lease = ProfileLease::try_acquire(&profile).unwrap();
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: "docs".into(),
                chatgpt: false,
                gemini: grant.into(),
            },
        )
        .unwrap();
        let runtime = CoreRuntime::start(runtime_config(&profile), lease).unwrap();
        let port = runtime.mcp_port().unwrap();
        let core = url_path(runtime.core_url().unwrap(), port);
        let gemini = url_path(runtime.gemini_url().unwrap(), port);
        for (route, alias, allowed) in [
            (core, "code", true),
            (core, "docs", false),
            (gemini, "code", false),
            (gemini, "docs", grant == "read"),
        ] {
            let read = post_json(
                port,
                route,
                &call_body(
                    json!(1),
                    "read",
                    json!({"paths":[format!("/{alias}/note.txt")]}),
                ),
            );
            assert_eq!(read.status, 200);
            let rpc = read.sse_json();
            assert_eq!(
                rpc["result"]["isError"] == true || rpc.get("error").is_some(),
                !allowed,
                "{rpc}"
            );
            assert_eq!(rpc.to_string().contains(&format!("{alias}-only")), allowed);
        }
        let tools = tool_names(&post_json(port, gemini, &list_body(false)));
        if grant == "read" {
            assert_eq!(tools, ["read", "view_image", "find"]);
            let listed = post_json(port, gemini, &list_body(false)).sse_json();
            assert!(
                listed["result"]["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|tool| tool["inputSchema"]["properties"].get("workspace").is_none())
            );
            for path in ["note.txt", "*.txt"] {
                let read = post_json(
                    port,
                    gemini,
                    &call_body(json!(2), "read", json!({"paths":[path]})),
                )
                .sse_json();
                assert_ne!(read["result"]["isError"], true, "{read}");
                assert!(read.to_string().contains("docs-only"));
            }
        } else {
            assert!(tools.is_empty());
            let read = post_json(
                port,
                gemini,
                &call_body(json!(2), "read", json!({"paths":["note.txt"]})),
            )
            .sse_json();
            assert_eq!(read["error"]["code"], -32602);
        }
        assert!(runtime.shutdown().completed());
    }
}

#[test]
fn settings_edits_preserve_channel_configuration_and_reject_invalid_renames() {
    use comgu_core_runtime::{Settings, SettingsEdit};
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new("settings-edit");
    let profile = scratch.profile();
    let _lease = ProfileLease::try_acquire(&profile).unwrap();
    let path = profile.join(SETTINGS_FILE);
    let channels = json!({"openai_tunnel":{"enabled":false,"api_key":"fixture-only"},
        "zrok2":false, "tailscale":false, "gemini_gateway":false});
    fs::write(
        &path,
        json!({"version":1,"approved_roots":[],"connections":channels,"read_only":false})
            .to_string(),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    Settings::edit(&profile, SettingsEdit::Add(scratch.dir("demo"))).unwrap();
    Settings::edit(
        &profile,
        SettingsEdit::Permission {
            name: "change".into(),
            enabled: false,
        },
    )
    .unwrap();
    Settings::edit(&profile, SettingsEdit::ReadOnly(true)).unwrap();
    let before = fs::read(&path).unwrap();
    assert!(
        Settings::edit(
            &profile,
            SettingsEdit::Rename {
                alias: "demo".into(),
                replacement: "bad/name".into()
            }
        )
        .is_err()
    );
    assert_eq!(before, fs::read(&path).unwrap());
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let updated = Settings::load(&profile).unwrap();
    assert!(updated.read_only);
    assert!(
        !updated
            .restrict(comgu_core_runtime::core_capabilities())
            .command
    );
    Settings::edit(&profile, SettingsEdit::ReadOnly(false)).unwrap();
    let caps = Settings::load(&profile)
        .unwrap()
        .restrict(comgu_core_runtime::core_capabilities());
    assert!(!caps.edit && !caps.create && caps.read);
    Settings::edit(&profile, SettingsEdit::Remove("demo".into())).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["connections"], channels);
    assert_eq!(saved["approved_roots"], json!([]));
}

#[test]
fn gemini_read_find_limit_each_call_to_one_explicit_workspace() {
    let scratch = Scratch::new("gemini-selection");
    let profile = scratch.profile();
    let left = scratch.dir("left");
    let right = scratch.dir("right");
    scratch.file("left/README.md", b"\xef\xbb\xbfalpha\r\nbeta\r\n");
    for (name, bom, little_endian) in [
        ("utf16le.txt", [0xff, 0xfe], true),
        ("utf16be.txt", [0xfe, 0xff], false),
    ] {
        let mut bytes = bom.to_vec();
        for unit in "one 🦀\r\ntwo\r\n".encode_utf16() {
            bytes.extend(if little_endian {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            });
        }
        scratch.file(&format!("left/{name}"), &bytes);
    }
    scratch.file("left/utf16odd.txt", &[0xff, 0xfe, 0x61]);
    scratch.file("left/utf16badle.txt", &[0xff, 0xfe, 0x00, 0xd8]);
    scratch.file("left/utf16badbe.txt", &[0xfe, 0xff, 0xd8, 0x00]);
    scratch.file("left/exact-512k.txt", b"a\n".repeat(262144).as_slice());
    scratch.file("left/large.txt", "1234567890\n".repeat(6000).as_bytes());
    scratch.file("left/sub/child.md", b"inside subfolder");
    scratch.file("left/binary.txt", b"abc\0");
    scratch.file("left/oversized.txt", b"x".repeat(512 * 1024 + 1).as_slice());
    scratch.file(
        "left/oversized-multiline.txt",
        "abcdefghijklmn\n".repeat(45000).as_bytes(),
    );
    scratch.file("left/left.txt", b"left marker");
    scratch.file(
        "left/pixel.png",
        &[
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
            8, 4, 0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15,
            0, 1, 5, 1, 1, 39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
        ],
    );
    scratch.file("right/right.txt", b"right marker");
    let image_bytes = fs::read(left.join("pixel.png")).unwrap();
    scratch.file("right/pixel.png", &image_bytes);
    let private = scratch.file("private/pixel.png", &image_bytes);
    write_settings(
        &profile,
        &[("left", &left), ("right", &right)],
        [false; 4],
        false,
    );
    // This fixture covers read-only workspace selection. The new separately
    // qualified generic editor has an explicit-owner Linux OAuth test. Keep
    // both shares read-only here, where mutation must remain unregistered.
    let path = profile.join(SETTINGS_FILE);
    let mut fixture: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    fixture["approved_roots"][0]["gemini"] = json!("read");
    fixture["approved_roots"][1]["gemini"] = json!("read");
    fs::write(&path, serde_json::to_vec(&fixture).unwrap()).unwrap();
    let runtime = CoreRuntime::start(
        runtime_config(&profile),
        ProfileLease::try_acquire(&profile).unwrap(),
    )
    .unwrap();
    let port = runtime.mcp_port().unwrap();
    let gemini = url_path(runtime.gemini_url().unwrap(), port);
    let tools = post_json(port, gemini, &list_body(false)).sse_json();
    let listed = tools["result"]["tools"].as_array().unwrap();
    assert_eq!(listed.len(), 3);
    for tool in listed {
        assert!(matches!(
            tool["name"].as_str(),
            Some("read" | "find" | "view_image")
        ));
        assert_eq!(
            tool["inputSchema"]["properties"]["workspace"]["enum"],
            json!(["left", "right"])
        );
        assert!(
            tool["inputSchema"]["required"]
                .as_array()
                .unwrap()
                .contains(&json!("workspace"))
        );
    }
    let call = |name, args| post_json(port, gemini, &call_body(json!(1), name, args)).sse_json();
    let find = call(
        "find",
        json!({"workspace":"left","query":".txt","mode":"name"}),
    );
    assert_ne!(find["result"]["isError"], true, "{find}");
    assert!(find.to_string().contains("left.txt"), "{find}");
    assert!(!find.to_string().contains("right.txt"), "{find}");
    for args in [
        json!({"query":".txt"}),
        json!({"workspace":null,"query":".txt"}),
        json!({"workspace":"unapproved","query":".txt"}),
    ] {
        let result = call("find", args);
        assert_eq!(result["result"]["isError"], true, "{result}");
    }
    let relative = call("read", json!({"workspace":"left","paths":["left.txt"]}));
    assert_ne!(relative["result"]["isError"], true, "{relative}");
    assert!(relative.to_string().contains("left marker"));
    let glob = call("read", json!({"workspace":"left","paths":["left*.txt"]}));
    assert_ne!(glob["result"]["isError"], true, "{glob}");
    assert!(glob.to_string().contains("left marker"));
    assert!(!glob.to_string().contains("right marker"));
    let scoped_find = call(
        "find",
        json!({"workspace":"left","query":"left","path":"left.txt"}),
    );
    assert_ne!(scoped_find["result"]["isError"], true, "{scoped_find}");
    assert!(scoped_find.to_string().contains("left.txt"));
    let nested = call("read", json!({"workspace":"left","paths":["sub/*.md"]}));
    assert!(nested.to_string().contains("inside subfolder"), "{nested}");
    let recursively = call("read", json!({"workspace":"left","paths":["**/*.md"]}));
    assert!(
        recursively.to_string().contains("inside subfolder"),
        "{recursively}"
    );
    let absolute = call(
        "read",
        json!({"workspace":"left","paths":["/left/README.md"]}),
    );
    let text = absolute["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("lines 1-2 of 2"), "{text}");
    assert!(text.contains("1\talpha\n2\tbeta"), "{text}");
    assert!(
        text.contains("sha256: c3660080e3eee0ef1c03dd97ef4bb91bb952cf45f1ac2d52b2360e05fb201968"),
        "{text}"
    );
    let mixed = call(
        "read",
        json!({"workspace":"left","paths":["README.md","pixel.png","sub","binary.txt"]}),
    );
    let text = mixed["result"]["content"][0]["text"].as_str().unwrap();
    assert_ne!(mixed["result"]["isError"], true, "{mixed}");
    assert!(
        text.contains("sha256: c3660080e3eee0ef1c03dd97ef4bb91bb952cf45f1ac2d52b2360e05fb201968"),
        "{text}"
    );
    assert!(text.contains("reads text files, not directories"), "{text}");
    assert!(text.contains("reads text only"), "{text}");
    let directory = call("read", json!({"workspace":"left","paths":["/left"]}));
    assert_eq!(directory["result"]["isError"], true, "{directory}");
    let large = call(
        "read",
        json!({"workspace":"left","paths":["large.txt"],"max_bytes":524288}),
    );
    assert_ne!(large["result"]["isError"], true, "{large}");
    let page = large["result"]["content"][0]["text"].as_str().unwrap();
    assert!(page.len() <= 48 * 1024, "{} bytes", page.len());
    let next = page
        .split("continue with start_line=")
        .nth(1)
        .unwrap()
        .trim_end_matches(')')
        .parse::<usize>()
        .unwrap();
    assert!(next > 1 && next < 6000);
    let continuation = call(
        "read",
        json!({"workspace":"left","paths":["large.txt"],"start_line":next}),
    );
    assert_ne!(continuation["result"]["isError"], true, "{continuation}");
    assert!(
        continuation["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains(&format!("{next}\t1234567890"))
    );
    let aggregate = call(
        "read",
        json!({"workspace":"left","paths":["large.txt","large.txt","README.md"]}),
    );
    assert!(
        aggregate["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .len()
            <= 48 * 1024
    );
    let oversized = call(
        "read",
        json!({"workspace":"left","paths":["oversized.txt"],"start_line":1,"end_line":1}),
    );
    assert_eq!(oversized["result"]["isError"], true, "{oversized}");
    let oversized_multiline = call(
        "read",
        json!({"workspace":"left","paths":["oversized-multiline.txt"],"start_line":1,"end_line":1}),
    );
    assert_eq!(
        oversized_multiline["result"]["isError"], true,
        "{oversized_multiline}"
    );
    let too_large = oversized_multiline["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(too_large.contains("larger than 512 KiB"), "{too_large}");
    assert!(!too_large.contains("sha256:"));
    let exact = call(
        "read",
        json!({"workspace":"left","paths":["exact-512k.txt"],"start_line":262144,"end_line":262144}),
    );
    assert_ne!(exact["result"]["isError"], true, "{exact}");
    assert!(
        exact["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("262144\ta")
    );
    for (filename, digest) in [
        (
            "utf16le.txt",
            "7b5a9e1b218df522bbe80b03112f9505801c730129247211b91f87df1e94d158",
        ),
        (
            "utf16be.txt",
            "24c267a9cb9fb7a503617428d30fe934e735ab749a2d37696eb4a88436888eb0",
        ),
    ] {
        let valid = call("read", json!({"workspace":"left","paths":[filename]}));
        assert_ne!(valid["result"]["isError"], true, "{valid}");
        let result = valid["result"]["content"][0]["text"].as_str().unwrap();
        assert!(result.contains("1\tone 🦀\n2\ttwo"), "{result}");
        assert!(result.contains(&format!("sha256: {digest}")), "{result}");
    }
    for filename in ["utf16odd.txt", "utf16badle.txt", "utf16badbe.txt"] {
        let malformed = call("read", json!({"workspace":"left","paths":[filename]}));
        assert_eq!(malformed["result"]["isError"], true, "{malformed}");
        assert!(!malformed.to_string().contains("sha256:"));
    }
    let traversal = call(
        "read",
        json!({"workspace":"left","paths":["../right/right.txt"]}),
    );
    assert_eq!(traversal["result"]["isError"], true, "{traversal}");
    assert!(!traversal.to_string().contains("right marker"));
    let bad_scope = call(
        "find",
        json!({"workspace":"left","query":"right","path":"../right"}),
    );
    assert_eq!(bad_scope["result"]["isError"], true, "{bad_scope}");
    assert!(!bad_scope.to_string().contains("right marker"));
    let read_tool = listed.iter().find(|tool| tool["name"] == "read").unwrap();
    assert_eq!(read_tool["title"], "Read text files");
    assert!(
        read_tool["description"]
            .as_str()
            .unwrap()
            .contains("48 KiB")
    );
    assert!(
        read_tool["inputSchema"]["properties"]["paths"]["description"]
            .as_str()
            .unwrap()
            .contains("Workspace-relative")
    );
    let outside = call(
        "read",
        json!({"workspace":"left","paths":["/right/right.txt"]}),
    );
    assert_eq!(outside["result"]["isError"], true, "{outside}");
    assert!(!outside.to_string().contains("right marker"));
    let inside = call(
        "read",
        json!({"workspace":"right","paths":["/right/right.txt"]}),
    );
    assert!(
        inside["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("right marker")
    );
    let image = call(
        "read",
        json!({"workspace":"left","paths":["/left/pixel.png"]}),
    );
    assert_eq!(image["result"]["isError"], true, "{image}");
    assert!(
        image["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("reads text only")
    );
    // The shared native image engine accepts actual approved image bytes,
    // with exactly the same one-workspace selection as text read/find.
    for path in ["pixel.png", "/left/pixel.png"] {
        let viewed = call("view_image", json!({"workspace":"left","path":path}));
        assert_ne!(viewed["result"]["isError"], true, "{viewed}");
        assert_eq!(viewed["result"]["content"][0]["type"], "image");
        assert_eq!(viewed["result"]["content"][0]["mimeType"], "image/png");
        assert_eq!(
            viewed["result"]["content"][0]["data"],
            comgu_gemini_gateway::crypto::base64_standard_encode(&image_bytes)
        );
    }
    for args in [
        json!({"path":"pixel.png"}),
        json!({"workspace":"unknown","path":"pixel.png"}),
        json!({"workspace":"left","path":"../right/pixel.png"}),
        json!({"workspace":"left","path":"/right/pixel.png"}),
        json!({"workspace":"left","path":right.join("pixel.png")}),
        json!({"workspace":"left","path":private}),
        json!({"workspace":"left","path":"binary.txt"}),
    ] {
        let rejected = call("view_image", args);
        assert_eq!(rejected["result"]["isError"], true, "{rejected}");
        assert_ne!(rejected["result"]["content"][0]["type"], "image");
        assert!(!rejected.to_string().contains(
            &comgu_gemini_gateway::crypto::base64_standard_encode(&image_bytes)
        ));
    }
    for tool in ["exec_command", "write_stdin", "apply_patch"] {
        assert_eq!(call(tool, json!({}))["error"]["code"], -32602);
    }
    let core = url_path(runtime.core_url().unwrap(), port);
    let core_tools = post_json(port, core, &list_body(false)).sse_json();
    assert!(
        core_tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|tool| tool["inputSchema"]["properties"].get("workspace").is_none())
    );
    assert!(runtime.shutdown().completed());
}
