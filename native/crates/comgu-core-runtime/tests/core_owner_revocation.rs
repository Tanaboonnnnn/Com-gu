#![cfg(unix)]
#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, Settings, SettingsEdit};
use comgu_profile::ProfileLease;
use serde_json::{Value, json};
use support::{Scratch, call_body, post_json, url_path};

/// Actual TCP MCP admission on the same running Core that owns the local
/// settings lease. No external account, provider, user file or shell runs.
#[test]
fn retired_chatgpt_core_refuses_old_access_before_drain_and_restores_only_on_restart() {
    let scratch = Scratch::new("core-live-revoke");
    let profile = scratch.profile();
    let root = scratch.dir("project");
    let file = scratch.file("project/a.txt", b"ordinary private fixture\n");
    let lease = ProfileLease::try_acquire(&profile).unwrap();
    Settings::edit(&profile, SettingsEdit::Add(root)).unwrap();
    Settings::edit(
        &profile,
        SettingsEdit::Share {
            alias: "project".into(),
            chatgpt: true,
        },
    )
    .unwrap();
    let runtime = CoreRuntime::start(CoreRuntimeConfig::new(&profile), lease).unwrap();
    let port = runtime.mcp_port().unwrap();
    let discovered = support::tool_names(&post_json(
        port,
        url_path(runtime.core_url().unwrap(), port),
        &support::list_body(false),
    ));
    // v4 first-build find latch intentionally omits find when Command is enabled.
    assert_eq!(
        discovered,
        [
            "read",
            "view_image",
            "apply_patch",
            "exec_command",
            "write_stdin"
        ]
    );
    let core_call = |runtime: &CoreRuntime, tool: &str, arguments: Value| {
        let port = runtime.mcp_port().unwrap();
        post_json(
            port,
            url_path(runtime.core_url().unwrap(), port),
            &call_body(json!(1), tool, arguments),
        )
        .rpc()
    };
    let read =
        |runtime: &CoreRuntime| core_call(runtime, "read", json!({"paths":["/project/a.txt"]}));
    assert!(
        read(&runtime)
            .to_string()
            .contains("ordinary private fixture")
    );
    // Actual owner saves while listener still running, then restores the
    // bit before any stale listener checks it. No old authority may revive.
    for enabled in [false, true] {
        Settings::edit(
            &profile,
            SettingsEdit::Permission {
                name: "command".into(),
                enabled,
            },
        )
        .unwrap();
    }
    for (tool, args) in [
        ("read", json!({"paths":["/project/a.txt"]})),
        ("view_image", json!({"path":"/project/a.txt"})),
        (
            "exec_command",
            json!({"cmd":"printf no-launch","workdir":"/project"}),
        ),
        (
            "write_stdin",
            json!({"session_id":1000,"chars":"never-send"}),
        ),
        (
            "apply_patch",
            json!({"patch":"*** Begin Patch\n*** Add File: /project/denied.txt\n+never-written\n*** End Patch"}),
        ),
    ] {
        let refused = core_call(&runtime, tool, args);
        assert_eq!(refused["result"]["isError"], true, "{tool}: {refused}");
        assert_eq!(
            refused["result"]["content"][0]["text"],
            comgu_files::OWNER_AUTHORITY_REVOKED
        );
        assert!(!refused.to_string().contains("ordinary private fixture"));
    }
    assert!(!scratch.path.join("project/denied.txt").exists());
    assert_eq!(std::fs::read(&file).unwrap(), b"ordinary private fixture\n");
    // Gemini shares the same Core authority as ChatGPT: the retired grant
    // refuses it too, and only a restart re-admits the new owner epoch.
    let port = runtime.mcp_port().unwrap();
    let gemini = url_path(runtime.gemini_url().unwrap(), port);
    let refused = post_json(
        port,
        gemini,
        &call_body(json!(2), "read", json!({"paths":["/project/a.txt"]})),
    )
    .rpc();
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert_eq!(
        refused["result"]["content"][0]["text"],
        comgu_files::OWNER_AUTHORITY_REVOKED
    );
    assert!(!refused.to_string().contains("ordinary private fixture"));
    let tokens = runtime.route_tokens().clone();
    runtime.shutdown();
    let lease = ProfileLease::try_acquire(&profile).unwrap();
    let next = CoreRuntime::start(CoreRuntimeConfig::new(&profile), lease).unwrap();
    assert_eq!(tokens.core(), next.route_tokens().core());
    assert_eq!(tokens.desktop(), next.route_tokens().desktop());
    // The Gemini route token is derived from the shared grant, so the new
    // owner epoch rotates it while Core/Desktop route identities stay.
    assert_ne!(tokens.gemini(), next.route_tokens().gemini());
    assert!(read(&next).to_string().contains("ordinary private fixture"));
    let port = next.mcp_port().unwrap();
    let old_gemini = post_json(
        port,
        &format!("/mcp/gemini/{}", tokens.gemini()),
        &call_body(json!(3), "read", json!({"paths":["/project/a.txt"]})),
    );
    assert_eq!(old_gemini.status, 404);
    let approved = post_json(
        port,
        url_path(next.gemini_url().unwrap(), port),
        &call_body(json!(4), "read", json!({"paths":["/project/a.txt"]})),
    )
    .rpc();
    assert!(approved.to_string().contains("ordinary private fixture"));
    next.shutdown();
}

#[test]
fn same_chatgpt_core_listener_recovers_after_temporary_root_unavailability() {
    let scratch = Scratch::new("core-live-availability");
    let profile = scratch.profile();
    let root = scratch.dir("project");
    scratch.file("project/a.txt", b"ordinary original root\n");
    let other = scratch.dir("other");
    scratch.file("other/b.txt", b"ordinary second root\n");
    let lease = ProfileLease::try_acquire(&profile).unwrap();
    Settings::edit(&profile, SettingsEdit::Add(root.clone())).unwrap();
    Settings::edit(&profile, SettingsEdit::Add(other)).unwrap();
    let runtime = CoreRuntime::start(CoreRuntimeConfig::new(&profile), lease).unwrap();
    let port = runtime.mcp_port().unwrap();
    let core = url_path(runtime.core_url().unwrap(), port);
    let read = |path: &str| {
        post_json(
            port,
            core,
            &call_body(json!(1), "read", json!({"paths":[path]})),
        )
        .rpc()
    };
    assert!(
        read("/project/a.txt")
            .to_string()
            .contains("ordinary original root")
    );
    assert!(
        read("/other/b.txt")
            .to_string()
            .contains("ordinary second root")
    );
    let offline = scratch.path.join("offline");
    // Metadata-only test in owned scratch. Both tools are refused while the
    // original root's native identity is unavailable; no mutation attempted.
    std::fs::rename(&root, &offline).unwrap();
    for path in ["/project/a.txt", "/other/b.txt"] {
        let refused = read(path);
        assert_eq!(refused["result"]["isError"], true);
        assert_eq!(
            refused["result"]["content"][0]["text"],
            comgu_files::OWNER_AUTHORITY_REVOKED
        );
        assert!(!refused.to_string().contains("ordinary "));
    }
    std::fs::rename(&offline, &root).unwrap();
    assert!(
        read("/project/a.txt")
            .to_string()
            .contains("ordinary original root")
    );
    assert!(
        read("/other/b.txt")
            .to_string()
            .contains("ordinary second root")
    );
    runtime.shutdown();
}
