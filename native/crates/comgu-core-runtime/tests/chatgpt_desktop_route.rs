//! Dedicated ChatGPT Desktop route uses only configured native CUA backend
//! and live desktop grants. Gemini remains an independent file-only scope.

#![cfg(unix)]
#![forbid(unsafe_code)]
#[allow(dead_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, SETTINGS_FILE, desktop_capabilities};
use comgu_mcp_server::{BoxFuture, DesktopBackend, DesktopToolCall, ToolOutcome};
use comgu_profile::ProfileLease;
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use support::*;

struct CountingDesktop(Arc<AtomicUsize>);

impl DesktopBackend for CountingDesktop {
    fn call<'a>(&'a self, _request: DesktopToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { ToolOutcome::text("synthetic desktop response") })
    }
}

#[test]
fn dedicated_chatgpt_desktop_route_uses_configured_backend_only() {
    let scratch = Scratch::new("gemini-desktop-scope");
    let profile = scratch.profile();
    let project = scratch.dir("project");
    std::fs::write(
        profile.join(SETTINGS_FILE),
        serde_json::to_vec(&json!({
            "version": 1,
            "approved_roots": [{"alias": "project", "path": project, "chatgpt": true, "gemini": "read"}],
            "connections": {
                "gemini_gateway": false, "tailscale": false, "zrok2": false, "openai_tunnel": false
            },
            "read_only": false,
        })).unwrap(),
    ).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = CoreRuntime::start(
        CoreRuntimeConfig::new(&profile)
            .with_capabilities(desktop_capabilities())
            .with_desktop_backend(Arc::new(CountingDesktop(Arc::clone(&calls)))),
        ProfileLease::try_acquire(&profile).unwrap(),
    )
    .unwrap();
    let port = runtime.mcp_port().unwrap();
    let gemini = url_path(runtime.gemini_url().unwrap(), port);
    let desktop = url_path(runtime.desktop_url().unwrap(), port);
    let core = url_path(runtime.core_url().unwrap(), port);
    let names = tool_names(&post_json(port, desktop, &list_body(false)));
    assert_eq!(names, ["observe", "computer"]);
    assert!(
        tool_names(&post_json(port, core, &list_body(false)))
            .iter()
            .all(|name| name != "observe" && name != "computer")
    );

    assert_eq!(
        tool_names(&post_json(port, gemini, &list_body(false))),
        ["read", "view_image", "find"]
    );
    let caps = runtime.capabilities();
    assert!(caps.screen && caps.control && caps.clipboard_read && caps.clipboard_write);
    for (name, args) in [
        ("observe", json!({})),
        ("computer", json!({"actions": [{"type": "wait", "ms": 0}]})),
        ("computer", json!({"actions": [{"type": "read_clipboard"}]})),
    ] {
        let result = post_json(port, gemini, &call_body(json!(1), name, args)).sse_json();
        assert!(
            result.get("error").is_some() || result["result"]["isError"] == true,
            "{result}"
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let wrong = format!("/mcp/desktop/{}", gemini.rsplit('/').next().unwrap());
    assert_ne!(
        post_json(port, &wrong, &call_body(json!(2), "observe", json!({}))).status,
        200
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    for (name, args) in [
        ("observe", json!({})),
        ("computer", json!({"actions": [{"type": "wait", "ms": 0}]})),
    ] {
        let result = post_json(port, desktop, &call_body(json!(3), name, args)).sse_json();
        assert!(
            result.to_string().contains("synthetic desktop response"),
            "{result}"
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    // Owner UI saves before Core drain. Simulate that exact window by
    // retaining the old listener and its already-listed Desktop tools.
    use comgu_core_runtime::{Settings, SettingsEdit};
    for enabled in [false, true] {
        Settings::edit(
            &profile,
            SettingsEdit::Permission {
                name: "desktop".into(),
                enabled,
            },
        )
        .unwrap();
        let response =
            post_json(port, desktop, &call_body(json!(4), "observe", json!({}))).sse_json();
        assert_eq!(response["result"]["isError"], true, "{response}");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(runtime.shutdown().completed());

    // A newly admitted runtime may serve permissions explicitly restored by
    // the owner; the previous generation never reopens on its old listener.
    let restarted = CoreRuntime::start(
        CoreRuntimeConfig::new(&profile)
            .with_capabilities(desktop_capabilities())
            .with_desktop_backend(Arc::new(CountingDesktop(Arc::clone(&calls)))),
        ProfileLease::try_acquire(&profile).unwrap(),
    )
    .unwrap();
    let port = restarted.mcp_port().unwrap();
    let desktop = url_path(restarted.desktop_url().unwrap(), port);
    assert_eq!(
        tool_names(&post_json(port, desktop, &list_body(false))),
        ["observe", "computer"]
    );
    let response = post_json(port, desktop, &call_body(json!(5), "observe", json!({}))).sse_json();
    assert!(
        response.to_string().contains("synthetic desktop response"),
        "{response}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(restarted.shutdown().completed());
}
