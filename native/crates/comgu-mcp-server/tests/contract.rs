#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_mcp_discovery_cache::{
    CoreFeatures as CacheFeatures, DesktopPlacement, EffectiveCapabilities as CacheCaps,
    ExposureCache, FeatureTool, Prerequisite, Surface, Tool,
};
use comgu_mcp_server::{CoreTool, DesktopTool, EffectiveCapabilities, LiveContext, descriptors};
use serde_json::{Value, json};
use support::*;

const PINNED_WIRE: &str =
    include_str!("../../../tests/reference/mcp/readonly-composition/pinned-wire.json");
const AUTHORITY: &str =
    include_str!("../../../tests/reference/mcp/authority/reference-authority.json");
const PINNED_DESCRIPTORS: &str = include_str!("../fixtures/pinned-core-descriptors.json");

fn pinned_wire() -> Value {
    serde_json::from_str(PINNED_WIRE).expect("pinned wire fixture")
}

fn authority() -> Value {
    serde_json::from_str(AUTHORITY).expect("authority fixture")
}

fn request(host: &str, path: &str, body: &Value, extra: &str) -> Vec<u8> {
    let body = body.to_string();
    format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n{extra}\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn success_projection(response: &TestResponse, init: bool) -> Value {
    let media = response.media().expect("media").to_owned();
    let body = response.text();
    let lines: Vec<&str> = body.lines().collect();
    let data: Vec<&str> = lines
        .iter()
        .filter_map(|line| line.strip_prefix("data:").map(str::trim))
        .collect();
    let events: Vec<&str> = lines
        .iter()
        .filter_map(|line| line.strip_prefix("event:").map(str::trim))
        .collect();
    let decoded: Value = if media == "text/event-stream" {
        serde_json::from_str(data.last().expect("one data frame")).unwrap()
    } else {
        serde_json::from_str(&body).unwrap()
    };
    let result = &decoded["result"];
    let projected = if init {
        json!({
            "protocolVersion": result["protocolVersion"],
            "serverInfo": result["serverInfo"],
            "capabilities": result["capabilities"],
            "hasInstructions": result["instructions"].as_str().is_some_and(|text| !text.is_empty())
        })
    } else {
        let meta = result.get("_meta").and_then(Value::as_object);
        let mut hints = result.as_object().unwrap().clone();
        hints.remove("tools");
        hints.remove("_meta");
        let mut projection = json!({
            "tools": result["tools"],
            "metaShape": meta.map(|object| object.keys().collect::<Vec<_>>()).unwrap_or_default(),
            "hints": hints
        });
        if let Some(server) = meta.and_then(|meta| meta.get("io.modelcontextprotocol/serverInfo")) {
            projection["metaServerInfo"] = json!({
                "name": server["name"],
                "version": server["version"]
            });
        }
        projection
    };
    json!({
        "status": response.status,
        "media": media,
        "frameCount": data.len(),
        "frameEvents": events,
        "hasEventId": lines.iter().any(|line| line.starts_with("id:")),
        "hasMcpSessionId": response.header("mcp-session-id").is_some(),
        "jsonrpc": decoded["jsonrpc"],
        "id": decoded["id"],
        "projected": projected
    })
}

#[test]
fn six_read_only_wire_projections_match_the_pinned_v4_1_7_capture() {
    let server = TestServer::start_with(read_only_live(), "4.1.7".to_owned(), None);
    let host = server.host();
    let port = server.port();
    let core = server.core_path();
    let desktop = server.desktop_path();
    let mirrors = "Mcp-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/list\r\n";
    let cases = [
        (
            "coreInitialize",
            request(&host, &core, &initialize_body(), ""),
        ),
        (
            "desktopInitialize",
            request(&host, &desktop, &initialize_body(), ""),
        ),
        (
            "coreLegacyList",
            request(&host, &core, &list_body(false), ""),
        ),
        (
            "desktopLegacyList",
            request(&host, &desktop, &list_body(false), ""),
        ),
        (
            "coreModernList",
            request(&host, &core, &list_body(true), mirrors),
        ),
        (
            "desktopModernList",
            request(&host, &desktop, &list_body(true), mirrors),
        ),
    ];
    let pinned = pinned_wire();
    for (key, bytes) in cases {
        let response = send_raw(port, bytes);
        let init = key.ends_with("Initialize");
        // The v4.1.7 capture predates the ComGu connector names; the wire
        // shape is what this differential test pins.
        let mut expected = pinned[key].clone();
        for (old, new) in [
            ("chat-on-steroids-core", "ComGu Core"),
            ("chat-on-steroids-desktop", "ComGu Desktop"),
        ] {
            for field in ["serverInfo", "metaServerInfo"] {
                if expected["projected"][field]["name"] == old {
                    expected["projected"][field]["name"] = json!(new);
                }
            }
        }
        assert_eq!(success_projection(&response, init), expected, "{key}");
    }
}

#[test]
fn product_default_version_is_v5_not_the_pinned_v4_release() {
    let server = TestServer::start(read_only_live());
    let response = post_json(
        server.port(),
        &server.host(),
        &server.core_path(),
        &initialize_body(),
    );
    let rpc = response.sse_json();
    assert_eq!(rpc["result"]["serverInfo"]["name"], "ComGu Core");
    assert_eq!(rpc["result"]["serverInfo"]["version"], VERSION);
    assert_ne!(rpc["result"]["serverInfo"]["version"], "4.1.7");
}

#[test]
fn pinned_core_descriptors_match_the_reference_fixture() {
    let pinned = pinned_wire();
    let reference = &pinned["coreLegacyList"]["projected"]["tools"];
    let local: Value = serde_json::from_str(PINNED_DESCRIPTORS).expect("local fixture");
    for tool in reference.as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        assert_eq!(local[name], *tool, "{name}");
    }
    assert_eq!(local.as_object().unwrap().len(), 3);
}

#[test]
fn authority_fixture_selected_core_rows_match() {
    let fixture = authority();
    let server = TestServer::start(read_only_live());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();
    let desktop = server.desktop_path();

    // coreDiscovery
    let discovery = post_json(port, &host, &core, &list_body(false));
    let discovered = tool_names(&discovery);
    let names: Vec<&str> = discovered.iter().map(String::as_str).collect();
    let expected: Vec<&str> = fixture["coreDiscovery"]["names"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert_eq!(names, expected);
    assert_eq!(discovery.status, fixture["coreDiscovery"]["status"]);

    // coreRead
    let read = post_json(
        port,
        &host,
        &core,
        &call_body(json!(1), "read", json!({ "paths": ["/fixture/owned.txt"] })),
    );
    assert_eq!(read.status, fixture["coreRead"]["status"]);
    let rpc = read.sse_json();
    assert!(rpc.get("error").is_none());
    assert_ne!(rpc["result"]["isError"], true);
    assert!(
        rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("synthetic")
    );

    // coreObserve: a Desktop tool name on Core is an unknown tool.
    let observe = post_json(
        port,
        &host,
        &core,
        &call_body(json!(2), "observe", json!({})),
    );
    assert_eq!(observe.status, fixture["coreObserve"]["status"]);
    assert_eq!(
        observe.sse_json()["error"]["code"],
        fixture["coreObserve"]["rpcError"]
    );

    // desktopRead: a Core tool name on Desktop is an unknown tool.
    let desktop_read = post_json(
        port,
        &host,
        &desktop,
        &call_body(json!(3), "read", json!({ "paths": ["/fixture/owned.txt"] })),
    );
    assert_eq!(desktop_read.status, fixture["desktopRead"]["status"]);
    assert_eq!(
        desktop_read.sse_json()["error"]["code"],
        fixture["desktopRead"]["rpcError"]
    );

    // cachedCoreDiscovery + cachedCoreRead after revoking every capability.
    server.set_live(LiveContext::default());
    let cached = post_json(port, &host, &core, &list_body(false));
    let cached_names: Vec<String> = tool_names(&cached);
    let expected: Vec<String> = fixture["cachedCoreDiscovery"]["names"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(cached_names, expected);
    let cached_read = post_json(
        port,
        &host,
        &core,
        &call_body(json!(4), "read", json!({ "paths": ["/fixture/owned.txt"] })),
    );
    assert_eq!(cached_read.status, fixture["cachedCoreRead"]["status"]);
    let rpc = cached_read.sse_json();
    assert!(rpc.get("error").is_none());
    assert_eq!(rpc["result"]["isError"], true);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("TOOL_DISABLED:"));
    assert!(!text.contains("synthetic"));

    // freshCoreDiscovery on a new listener with every capability off.
    let fresh = TestServer::start(LiveContext::default());
    let fresh_list = post_json(
        fresh.port(),
        &fresh.host(),
        &fresh.core_path(),
        &list_body(false),
    );
    assert_eq!(tool_names(&fresh_list), Vec::<String>::new());
    assert_eq!(fresh_list.status, fixture["freshCoreDiscovery"]["status"]);

    // Credential and metadata rows.
    let missing = post_json(port, &host, "/mcp/core/", &list_body(false));
    assert_eq!(missing.status, fixture["coreMissingCredential"]["status"]);
    assert_eq!(missing.json(), json!({ "error": "not_found" }));
    assert!(missing.json().get("result").is_none());

    let cross = post_json(
        port,
        &host,
        &format!("/mcp/core/{DESKTOP}"),
        &list_body(false),
    );
    assert_eq!(cross.status, fixture["coreWithDesktopCredential"]["status"]);
    let cross = post_json(
        port,
        &host,
        &format!("/mcp/desktop/{CORE}"),
        &list_body(false),
    );
    assert_eq!(cross.status, fixture["desktopWithCoreCredential"]["status"]);

    let core_metadata = get(port, &host, server.server.core_metadata_url());
    assert_eq!(core_metadata.status, fixture["coreMetadata"]["status"]);
    let value = core_metadata.json();
    assert_eq!(value["resource"], server.server.core_url());
    assert_eq!(value["authorization_servers"], json!([]));
    assert_eq!(value["scopes_supported"], json!([]));

    let desktop_metadata = get(port, &host, server.server.desktop_metadata_url());
    assert_eq!(
        desktop_metadata.status,
        fixture["desktopMetadata"]["status"]
    );
    let value = desktop_metadata.json();
    assert_eq!(value["resource"], server.server.desktop_url());
    assert_eq!(value["authorization_servers"], json!([]));
    assert_eq!(value["scopes_supported"], json!([]));

    let cross_metadata = get(
        port,
        &host,
        &format!("/.well-known/oauth-protected-resource/mcp/core/{DESKTOP}"),
    );
    assert_eq!(
        cross_metadata.status,
        fixture["coreMetadataWithDesktopCredential"]["status"]
    );
    let cross_metadata = get(
        port,
        &host,
        &format!("/.well-known/oauth-protected-resource/mcp/desktop/{CORE}"),
    );
    assert_eq!(
        cross_metadata.status,
        fixture["desktopMetadataWithCoreCredential"]["status"]
    );

    // Credential independence and one shared loopback origin.
    assert!(fixture["credentials"]["independent"].as_bool().unwrap());
    assert!(fixture["credentials"]["sameOrigin"].as_bool().unwrap());
    assert!(fixture["credentials"]["bothShapes"].as_bool().unwrap());
    assert_ne!(server.server.core_url(), server.server.desktop_url());
    assert_ne!(server.server.gemini_url(), server.server.core_url());
    assert_ne!(server.server.gemini_url(), server.server.desktop_url());
    assert!(
        server
            .server
            .core_url()
            .starts_with(&format!("http://127.0.0.1:{port}/mcp/core/"))
    );
    assert!(
        server
            .server
            .desktop_url()
            .starts_with(&format!("http://127.0.0.1:{port}/mcp/desktop/"))
    );
    assert!(
        server
            .server
            .gemini_url()
            .starts_with(&format!("http://127.0.0.1:{port}/mcp/gemini/"))
    );
    assert_eq!(CORE.len(), 43);
    assert_eq!(DESKTOP.len(), 43);
    assert_eq!(GEMINI.len(), 43);

    // The Gemini combined route has its own credential and metadata.
    let gemini_metadata = get(port, &host, server.server.gemini_metadata_url());
    assert_eq!(gemini_metadata.status, 200);
    let value = gemini_metadata.json();
    assert_eq!(value["resource"], server.server.gemini_url());
    assert_eq!(value["resource_name"], "ComGu Gemini");
    assert_eq!(value["authorization_servers"], json!([]));
    assert_eq!(value["scopes_supported"], json!([]));
    for path in [
        format!("/mcp/gemini/{CORE}"),
        format!("/mcp/gemini/{DESKTOP}"),
        format!("/mcp/core/{GEMINI}"),
        format!("/mcp/desktop/{GEMINI}"),
        format!("/.well-known/oauth-protected-resource/mcp/gemini/{CORE}"),
    ] {
        let response = post_json(port, &host, &path, &list_body(false));
        assert_eq!(response.status, 404, "{path}");
        assert_eq!(response.json(), json!({ "error": "not_found" }), "{path}");
    }
}

#[test]
fn discovery_cache_feature_extension_keeps_existing_contract() {
    let all_on = CacheCaps {
        browse: true,
        search: true,
        read: true,
        metadata: true,
        create: true,
        edit: true,
        move_file: true,
        delete_file: true,
        command: true,
        screen: true,
        control: true,
        clipboard_read: true,
        clipboard_write: true,
    };
    let features = CacheFeatures {
        session: true,
        agents: true,
    };
    let mut cache = ExposureCache::new(DesktopPlacement::Disabled);
    let snapshot = cache.build_for_request_with_features(Surface::Core, all_on, features);
    let names: Vec<&str> = snapshot.tools().map(Tool::name).collect();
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
    let feature_names: Vec<&str> = snapshot.feature_tools().map(FeatureTool::name).collect();
    assert_eq!(feature_names, ["session", "agents"]);
    assert_eq!(
        snapshot.assess_feature_live(FeatureTool::Session, features),
        Prerequisite::NeedsDispatchAuthorization
    );
    assert_eq!(
        snapshot.assess_feature_live(FeatureTool::Agents, CacheFeatures::default()),
        Prerequisite::DisabledByLiveCapability
    );

    // Monotonic: switching features off keeps them exposed for this listener.
    let cached =
        cache.build_for_request_with_features(Surface::Core, all_on, CacheFeatures::default());
    let feature_names: Vec<&str> = cached.feature_tools().map(FeatureTool::name).collect();
    assert_eq!(feature_names, ["session", "agents"]);
    assert_eq!(
        cached.assess_feature_live(FeatureTool::Session, CacheFeatures::default()),
        Prerequisite::DisabledByLiveCapability
    );

    // Desktop never exposes Core feature tools.
    let desktop = cache.build_for_request_with_features(Surface::Desktop, all_on, features);
    assert_eq!(desktop.feature_tools().count(), 0);

    // Fresh listener with features off never exposes them.
    let fresh = ExposureCache::new(DesktopPlacement::Disabled).build_for_request_with_features(
        Surface::Core,
        all_on,
        CacheFeatures::default(),
    );
    assert_eq!(fresh.feature_tools().count(), 0);
    assert_eq!(
        fresh.assess_feature_live(FeatureTool::Agents, features),
        Prerequisite::NotRegistered
    );

    // Existing capability-only API is unchanged.
    let mut legacy = ExposureCache::new(DesktopPlacement::Disabled);
    let snapshot = legacy.build_for_request(Surface::Core, all_on);
    assert_eq!(snapshot.tools().count(), 5);
    assert_eq!(snapshot.feature_tools().count(), 0);
}

#[test]
fn tools_list_size_and_latency_report() {
    use std::time::Instant;
    let core_all: Vec<Value> = CoreTool::ALL
        .into_iter()
        .map(descriptors::descriptor)
        .collect();
    let desktop_all: Vec<Value> = DesktopTool::ALL
        .into_iter()
        .map(descriptors::desktop_descriptor)
        .collect();
    let core_bytes: usize = core_all
        .iter()
        .map(|tool| serde_json::to_vec(tool).unwrap().len())
        .sum();
    let desktop_bytes: usize = desktop_all
        .iter()
        .map(|tool| serde_json::to_vec(tool).unwrap().len())
        .sum();
    println!(
        "descriptor bytes: core6={core_bytes} desktop2={desktop_bytes} combined8={}",
        core_bytes + desktop_bytes
    );
    assert!(
        core_bytes < 18_000,
        "core6 descriptors are {core_bytes} bytes"
    );
    assert!(
        desktop_bytes < 8_500,
        "desktop2 descriptors are {desktop_bytes} bytes"
    );
    assert!(
        core_bytes + desktop_bytes < 20_000,
        "combined8 descriptors are {} bytes",
        core_bytes + desktop_bytes
    );

    let live = LiveContext {
        capabilities: EffectiveCapabilities {
            browse: true,
            search: true,
            read: true,
            metadata: true,
            screen: true,
            control: true,
            clipboard_read: true,
            clipboard_write: true,
            ..Default::default()
        },
    };
    let server = TestServer::start(live);
    let host = server.host();
    let port = server.port();
    let core = server.core_path();
    let desktop = server.desktop_path();
    let gemini = server.gemini_path();
    // Latch find on both Core and Gemini, then widen to all six Core tools.
    for path in [&core, &desktop, &gemini] {
        let _ = post_json(port, &host, path, &list_body(false));
    }
    server.set_live(all_on_live());
    let core_list = post_json(port, &host, &core, &list_body(false));
    let desktop_list = post_json(port, &host, &desktop, &list_body(false));
    let gemini_list = post_json(port, &host, &gemini, &list_body(false));
    assert_eq!(tool_names(&core_list).len(), 6);
    assert_eq!(tool_names(&desktop_list).len(), 0);
    assert_eq!(tool_names(&gemini_list).len(), 6);
    println!(
        "tools/list body bytes: core6={} desktop0={} raw_gemini6={}",
        core_list.body.len(),
        desktop_list.body.len(),
        gemini_list.body.len()
    );
    assert!(core_list.body.len() < 18_000);
    assert!(desktop_list.body.len() < 200);
    assert!(gemini_list.body.len() < 20_000);

    let iterations = 50;
    let start = Instant::now();
    for _ in 0..iterations {
        let response = post_json(port, &host, &gemini, &list_body(false));
        assert_eq!(response.status, 200);
    }
    let elapsed = start.elapsed();
    println!(
        "gemini tools/list latency: avg {:.2} ms over {iterations} requests",
        elapsed.as_secs_f64() * 1000.0 / f64::from(iterations)
    );
}

#[test]
fn server_live_context_matches_discovery_types() {
    let live = LiveContext {
        capabilities: EffectiveCapabilities {
            read: true,
            ..Default::default()
        },
    };
    assert!(live.capabilities.read);
    let cache_caps: CacheCaps = live.capabilities;
    assert_eq!(cache_caps, live.capabilities);
}

// A generic command grant is not an owner-approved fixed project task provider.
// Even a cached v4 client calling a legacy name directly must not dispatch work.
#[test]
fn generic_command_routes_do_not_emulate_v4_fixed_project_tasks() {
    let server = TestServer::start(all_on_live());
    let host = server.host();
    let job_id = "00000000-0000-4000-8000-000000000001";
    let legacy = [
        (
            "run_project_task",
            json!({"task":"test","request_id":"fixed-qa-01"}),
        ),
        ("job_status", json!({"job_id": job_id})),
        ("job_logs", json!({"job_id": job_id, "cursor": 0})),
        ("cancel_job", json!({"job_id": job_id})),
    ];
    // Core has a generic command grant; the raw Gemini route is intentionally
    // NOT an authenticated Gemini command scope, even with all toggles on.
    for (path, command_allowed) in [(server.core_path(), true), (server.gemini_path(), false)] {
        let listing = post_json(server.port(), &host, &path, &list_body(false));
        let names = tool_names(&listing);
        assert_eq!(
            names.iter().any(|name| name == "exec_command"),
            command_allowed
        );
        for (name, arguments) in &legacy {
            assert!(
                !names.iter().any(|listed| listed.as_str() == *name),
                "{name}"
            );
            let call = call_body(json!(4), name, arguments.clone());
            let response = post_json(server.port(), &host, &path, &call);
            assert_eq!(response.status, 200);
            assert_eq!(response.sse_json()["error"]["code"], -32602, "{name}");
            assert_eq!(server.backend.call_count(), 0, "{name} reached backend");
        }
    }
    let args = json!({"cmd": "fixture"});
    let raw = post_json(
        server.port(),
        &host,
        &server.gemini_path(),
        &call_body(json!(5), "exec_command", args.clone()),
    );
    assert_eq!(raw.sse_json()["error"]["code"], -32602);
    assert_eq!(server.backend.call_count(), 0);
    let core = post_json(
        server.port(),
        &host,
        &server.core_path(),
        &call_body(json!(6), "exec_command", args),
    );
    assert_eq!(
        core.sse_json()["result"]["content"][0]["text"],
        "synthetic:exec_command:none"
    );
    assert_eq!(server.backend.call_count(), 1);
}

#[test]
fn core_tool_inventory_is_exactly_six_tools() {
    let names: Vec<&str> = CoreTool::ALL.into_iter().map(CoreTool::name).collect();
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
    assert_eq!(CoreTool::ALL.len(), 6);
    assert_eq!(CoreTool::from_name("session"), None);
    assert_eq!(CoreTool::from_name("agents"), None);
    assert_eq!(CoreTool::from_capability(Tool::Observe), None);
    assert_eq!(CoreTool::from_capability(Tool::Computer), None);
    let desktop: Vec<&str> = DesktopTool::ALL
        .into_iter()
        .map(DesktopTool::name)
        .collect();
    assert_eq!(desktop, ["observe", "computer"]);
}

#[test]
fn desktop_descriptors_match_the_v4_1_7_projection_and_size_budgets() {
    let observe = descriptors::desktop_descriptor(DesktopTool::Observe);
    let computer = descriptors::desktop_descriptor(DesktopTool::Computer);

    assert_eq!(observe["name"], "observe");
    assert_eq!(observe["title"], "Look at the desktop");
    assert_eq!(
        observe["annotations"],
        json!({
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": true
        })
    );
    let observe_props = observe["inputSchema"]["properties"].as_object().unwrap();
    let observe_fields: Vec<&str> = observe_props.keys().map(String::as_str).collect();
    assert_eq!(
        observe_fields,
        [
            "match",
            "max_elements",
            "max_width",
            "screenshot",
            "timeout_ms",
            "wait_for",
            "what",
            "window"
        ]
    );
    assert_eq!(
        observe["inputSchema"]["properties"]["what"]["enum"],
        json!(["active", "windows", "window", "ui"])
    );
    assert_eq!(
        observe["inputSchema"]["properties"]["max_width"]["maximum"],
        2560
    );
    assert_eq!(
        observe["inputSchema"]["properties"]["max_elements"]["maximum"],
        100
    );
    assert_eq!(observe["inputSchema"]["additionalProperties"], false);

    assert_eq!(computer["name"], "computer");
    assert_eq!(computer["title"], "Control mouse and keyboard");
    assert_eq!(
        computer["annotations"],
        json!({
            "readOnlyHint": false,
            "destructiveHint": true,
            "idempotentHint": false,
            "openWorldHint": true
        })
    );
    assert_eq!(computer["inputSchema"]["required"], json!(["actions"]));
    let variants = computer["inputSchema"]["properties"]["actions"]["items"]["anyOf"]
        .as_array()
        .unwrap();
    let action_names: Vec<&str> = variants
        .iter()
        .map(|variant| {
            variant["properties"]["type"]["const"]
                .as_str()
                .expect("const action name")
        })
        .collect();
    assert_eq!(
        action_names,
        [
            "click_ref",
            "set_value",
            "click",
            "double_click",
            "move",
            "drag",
            "scroll",
            "type",
            "keypress",
            "focus",
            "wait",
            "read_clipboard",
            "write_clipboard"
        ]
    );
    for variant in variants {
        assert_eq!(variant["additionalProperties"], false);
        assert_eq!(variant["required"][0], "type");
    }
    assert_eq!(
        computer["inputSchema"]["properties"]["verify"]["required"],
        json!(["until"])
    );
    assert_eq!(
        computer["inputSchema"]["properties"]["captureCrop"]["required"],
        json!(["x", "y", "width", "height"])
    );

    // v4.1.7 budgets: desktop tools/list < 8,500 bytes, computer < 6,000,
    // observe < 3,000.
    let observe_bytes = serde_json::to_vec(&observe).unwrap().len();
    let computer_bytes = serde_json::to_vec(&computer).unwrap().len();
    let desktop_bytes = observe_bytes + computer_bytes;
    assert!(observe_bytes < 3_000, "observe is {observe_bytes} bytes");
    assert!(computer_bytes < 6_000, "computer is {computer_bytes} bytes");
    assert!(
        desktop_bytes < 8_500,
        "desktop tools/list is {desktop_bytes} bytes"
    );
}
