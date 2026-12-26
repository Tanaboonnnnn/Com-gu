#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_mcp_server::{CoreTool, DesktopTool, EffectiveCapabilities, LiveContext};
use serde_json::json;
use support::*;

fn read_ep() -> LiveContext {
    read_only_live()
}

fn all_on() -> LiveContext {
    all_on_live()
}

#[test]
fn owner_activity_distinguishes_discovery_denial_and_real_dispatch_over_loopback() {
    // Preserve the v4.1.7 first-discovery Find latch: a listener that
    // starts with command enabled deliberately omits find. Discover with
    // search on and command off, then widen without losing the cached tool.
    let mut initial = all_on();
    initial.capabilities.command = false;
    let server = TestServer::start_with_desktop(initial);
    let feed = &server.observations;
    assert!(feed.check_local_listener());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();
    let desktop = server.desktop_path();
    let gemini = server.gemini_path();
    assert!(feed.facts().unwrap().last_chatgpt_call_ms.is_none());
    for (path, needed) in [(&core, "find"), (&desktop, "observe"), (&gemini, "read")] {
        let listed = post_json(port, &host, path, &list_body(false));
        assert_eq!(listed.status, 200);
        assert!(
            tool_names(&listed).iter().any(|name| name == needed),
            "{needed} must actually be registered"
        );
    }
    let unknown = post_json(
        port,
        &host,
        &core,
        &call_body(json!(1), "not_a_tool", json!({})),
    );
    assert_eq!(unknown.status, 200);
    assert_eq!(unknown.sse_json()["error"]["code"], -32602);
    let wrong_credential = post_json(
        port,
        &host,
        &format!("/mcp/core/{DESKTOP}"),
        &call_body(json!(2), "read", json!({})),
    );
    assert_eq!(wrong_credential.status, 404);
    assert_eq!(wrong_credential.json(), json!({"error":"not_found"}));
    let mut denied = all_on();
    denied.capabilities.search = false;
    server.set_live(denied);
    let refused = post_json(
        port,
        &host,
        &core,
        &call_body(json!(3), "find", json!({"private":"DO_NOT_EXPORT"})),
    );
    assert_eq!(refused.status, 200);
    let rpc = refused.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        rpc["result"]["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("TOOL_DISABLED: find is disabled"))
    );
    assert_eq!(server.backend.call_count(), 0);
    assert_eq!(server.desktop_backend.as_ref().unwrap().call_count(), 0);
    let not_dispatched = feed.facts().unwrap();
    assert_eq!((not_dispatched.calls, not_dispatched.errors), (0, 0));
    assert!(not_dispatched.last_chatgpt_call_ms.is_none());
    assert!(feed.snapshot().unwrap().events.is_empty());
    server.set_live(all_on());
    for (index, (path, name, fail)) in [
        (&gemini, "read", false),
        (&desktop, "observe", false),
        (&core, "find", true),
    ]
    .into_iter()
    .enumerate()
    {
        let caller = format!("DO_NOT_EXPORT-{name}");
        let response = post_json_headers(
            port,
            &host,
            path,
            &call_body(
                json!(4 + index),
                name,
                json!({"private":"DO_NOT_EXPORT", "fail":fail}),
            ),
            &[("x-request-id", &caller)],
        );
        assert_eq!(response.status, 200);
        let rpc = response.sse_json();
        // A JSON-RPC refusal has HTTP 200 but no result; do not equate that
        // with a successful dispatch. Confirm the actual synthetic backend
        // result and its error bit before checking the observations.
        assert!(rpc["error"].is_null(), "{name}: {rpc}");
        assert!(rpc["result"].is_object(), "{name}: {rpc}");
        if fail {
            assert_eq!(rpc["result"]["isError"], true, "{name}: {rpc}");
            assert_eq!(rpc["result"]["content"][0]["text"], "synthetic failure");
        } else {
            assert!(rpc["result"].get("isError").is_none(), "{name}: {rpc}");
            assert_eq!(
                rpc["result"]["content"][0]["text"],
                format!("synthetic:{name}:{caller}")
            );
        }
        let facts = feed.facts().unwrap();
        assert_eq!(facts.calls, (index + 1) as u64);
        // Gemini dispatch uses the same feed but isn't a Core/Desktop call.
        assert_eq!(facts.last_chatgpt_call_ms.is_some(), index != 0);
        assert!(facts.last_verified_link_ms.is_none());
    }
    let core_calls = server.backend.calls();
    assert_eq!(
        core_calls.iter().map(|c| c.tool).collect::<Vec<_>>(),
        [CoreTool::Read, CoreTool::Find]
    );
    assert_eq!(
        core_calls[0].request_id.as_deref(),
        Some("DO_NOT_EXPORT-read")
    );
    assert_eq!(core_calls[1].arguments["fail"], true);
    let desktop_calls = server.desktop_backend.as_ref().unwrap().calls();
    assert_eq!(desktop_calls.len(), 1);
    assert_eq!(desktop_calls[0].tool, DesktopTool::Observe);
    let snap = feed.snapshot().unwrap();
    assert_eq!(
        snap.events
            .iter()
            .map(|e| (e.source, e.operation, e.status))
            .collect::<Vec<_>>(),
        [
            ("core", "find", "error"),
            ("desktop", "observe", "ok"),
            ("gemini", "read", "ok")
        ]
    );
    let facts = feed.facts().unwrap();
    assert_eq!((facts.calls, facts.errors), (3, 1));
    assert!(facts.last_chatgpt_call_ms.is_some());
    assert!(facts.last_verified_link_ms.is_none());
    let serialized = serde_json::to_string(&snap).unwrap();
    assert!(!serialized.contains("DO_NOT_EXPORT"));
    assert!(!serialized.contains("synthetic"));
    for token in [CORE, DESKTOP, GEMINI] {
        assert!(!serialized.contains(token));
    }
}

#[test]
fn legacy_initialize_list_and_call_over_real_loopback() {
    let server = TestServer::start(read_ep());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();

    let init = post_json(port, &host, &core, &initialize_body());
    assert_eq!(init.status, 200);
    assert_eq!(init.media(), Some("text/event-stream"));
    assert!(init.header("mcp-session-id").is_none());
    let text = init.text();
    assert_eq!(text.matches("event: message").count(), 1);
    assert!(!text.lines().any(|line| line.starts_with("id:")));
    let rpc = init.sse_json();
    assert_eq!(rpc["jsonrpc"], "2.0");
    assert_eq!(rpc["id"], 7);
    assert_eq!(rpc["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(rpc["result"]["serverInfo"]["name"], "chat-on-steroids-core");
    assert_eq!(rpc["result"]["serverInfo"]["version"], VERSION);
    assert_eq!(rpc["result"]["capabilities"]["tools"]["listChanged"], true);
    assert!(
        rpc["result"]["instructions"]
            .as_str()
            .is_some_and(|value| !value.is_empty())
    );

    let list = post_json(port, &host, &core, &list_body(false));
    assert_eq!(list.status, 200);
    assert_eq!(list.media(), Some("text/event-stream"));
    assert_eq!(tool_names(&list), ["read", "view_image", "find"]);
    let tools = list.sse_json()["result"]["tools"].clone();
    assert_eq!(tools[0]["name"], "read");
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
    assert_eq!(tools[0]["inputSchema"]["required"][0], "paths");

    let call = post_json_headers(
        port,
        &host,
        &core,
        &call_body(json!(11), "read", json!({ "paths": ["/project/a.txt"] })),
        &[("x-request-id", "wfr_abc123/att1")],
    );
    assert_eq!(call.status, 200);
    assert_eq!(call.media(), Some("text/event-stream"));
    let rpc = call.sse_json();
    assert_eq!(rpc["id"], 11);
    assert_eq!(
        rpc["result"]["content"][0]["text"],
        "synthetic:read:wfr_abc123"
    );
    assert!(rpc["result"].get("isError").is_none());
    let calls = server.backend.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].tool, CoreTool::Read);
    assert_eq!(calls[0].arguments["paths"][0], "/project/a.txt");
    assert_eq!(calls[0].request_id.as_deref(), Some("wfr_abc123"));

    let unknown = post_json(
        port,
        &host,
        &core,
        &call_body(json!(12), "not_a_tool", json!({})),
    );
    assert_eq!(unknown.status, 200);
    assert_eq!(unknown.sse_json()["error"]["code"], -32602);

    let cross_surface = post_json(
        port,
        &host,
        &core,
        &call_body(json!(13), "observe", json!({})),
    );
    assert_eq!(cross_surface.status, 200);
    assert_eq!(cross_surface.sse_json()["error"]["code"], -32602);

    let notification = post_json(
        port,
        &host,
        &core,
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    );
    assert_eq!(notification.status, 202);
    assert!(notification.body.is_empty());

    let ping = post_json(
        port,
        &host,
        &core,
        &json!({ "jsonrpc": "2.0", "id": 14, "method": "ping", "params": {} }),
    );
    assert_eq!(ping.status, 200);
    assert_eq!(ping.media(), Some("text/event-stream"));
    assert_eq!(ping.sse_json()["result"], json!({}));
}

#[test]
fn modern_envelope_list_call_and_discover() {
    let server = TestServer::start(all_on());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();
    let mirrors = [
        ("Mcp-Protocol-Version", VERSION),
        ("Mcp-Method", "tools/list"),
    ];

    let list = post_json_headers(port, &host, &core, &list_body(true), &mirrors);
    assert_eq!(list.status, 200);
    assert_eq!(list.media(), Some("application/json"));
    let rpc = list.json();
    assert_eq!(rpc["id"], "discover");
    let result = &rpc["result"];
    assert_eq!(result["resultType"], "complete");
    assert_eq!(result["ttlMs"], 0);
    assert_eq!(result["cacheScope"], "private");
    assert_eq!(
        result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "chat-on-steroids-core"
    );
    let names: Vec<&str> = result["tools"]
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
    assert_eq!(names.len(), 5);
    for removed in ["session", "agents"] {
        let unknown = post_json(
            port,
            &host,
            &core,
            &call_body(json!(removed), removed, json!({})),
        );
        assert_eq!(unknown.status, 200, "{removed}");
        let rpc = unknown.sse_json();
        assert_eq!(rpc["error"]["code"], -32602, "{removed}");
        assert_eq!(
            rpc["error"]["message"],
            format!("Tool {removed} not found"),
            "{removed}"
        );
    }

    let call = post_json_headers(
        port,
        &host,
        &core,
        &modern_call_body(json!("m1"), "read", json!({ "paths": ["/project/a.txt"] })),
        &[
            ("Mcp-Protocol-Version", VERSION),
            ("Mcp-Method", "tools/call"),
            ("Mcp-Name", "read"),
        ],
    );
    assert_eq!(call.status, 200);
    assert_eq!(call.media(), Some("application/json"));
    let rpc = call.json();
    assert_eq!(rpc["id"], "m1");
    assert_eq!(rpc["result"]["resultType"], "complete");
    assert_eq!(
        rpc["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "chat-on-steroids-core"
    );
    assert_eq!(rpc["result"]["content"][0]["text"], "synthetic:read:none");

    let wrong_name = post_json_headers(
        port,
        &host,
        &core,
        &modern_call_body(json!(2), "read", json!({})),
        &[
            ("Mcp-Protocol-Version", VERSION),
            ("Mcp-Method", "tools/call"),
            ("Mcp-Name", "apply_patch"),
        ],
    );
    assert_eq!(wrong_name.status, 400);
    assert_eq!(wrong_name.json()["error"]["code"], -32020);

    let missing_name = post_json_headers(
        port,
        &host,
        &core,
        &modern_call_body(json!(3), "read", json!({})),
        &[
            ("Mcp-Protocol-Version", VERSION),
            ("Mcp-Method", "tools/call"),
        ],
    );
    assert_eq!(missing_name.status, 400);
    assert_eq!(missing_name.json()["error"]["code"], -32020);

    let wrong_method = post_json_headers(
        port,
        &host,
        &core,
        &modern_call_body(json!(4), "read", json!({})),
        &[
            ("Mcp-Protocol-Version", VERSION),
            ("Mcp-Method", "tools/list"),
            ("Mcp-Name", "read"),
        ],
    );
    assert_eq!(wrong_method.status, 400);
    assert_eq!(wrong_method.json()["error"]["code"], -32020);

    let future = json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": {
            "name": "read",
            "arguments": {},
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2099-01-01",
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });
    let unsupported = post_json_headers(
        port,
        &host,
        &core,
        &future,
        &[
            ("Mcp-Protocol-Version", "2099-01-01"),
            ("Mcp-Method", "tools/call"),
            ("Mcp-Name", "read"),
        ],
    );
    assert_eq!(unsupported.status, 400);
    assert_eq!(unsupported.json()["error"]["code"], -32022);

    let discover = post_json_headers(
        port,
        &host,
        &core,
        &json!({
            "jsonrpc": "2.0",
            "id": "d",
            "method": "server/discover",
            "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": VERSION,
                    "io.modelcontextprotocol/clientCapabilities": {}
                }
            }
        }),
        &[
            ("Mcp-Protocol-Version", VERSION),
            ("Mcp-Method", "server/discover"),
        ],
    );
    assert_eq!(discover.status, 200);
    assert_eq!(discover.media(), Some("application/json"));
    let rpc = discover.json();
    assert_eq!(rpc["result"]["supportedVersions"], json!([VERSION]));
    assert_eq!(rpc["result"]["resultType"], "complete");
    assert_eq!(rpc["result"]["ttlMs"], 0);
    assert_eq!(rpc["result"]["cacheScope"], "private");
    assert_eq!(
        rpc["result"]["capabilities"]["tools"]["listChanged"],
        json!(true)
    );
    assert!(rpc["result"]["_meta"]["io.modelcontextprotocol/serverInfo"].is_object());

    let modern_ping = post_json_headers(
        port,
        &host,
        &core,
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "ping",
            "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": VERSION,
                    "io.modelcontextprotocol/clientCapabilities": {}
                }
            }
        }),
        &[("Mcp-Protocol-Version", VERSION), ("Mcp-Method", "ping")],
    );
    assert_eq!(modern_ping.status, 404);
    assert_eq!(modern_ping.json()["error"]["code"], -32601);
}

#[test]
fn tokenized_path_rejection_and_protected_resource_metadata() {
    let server = TestServer::start(read_ep());
    let host = server.host();
    let port = server.port();
    let body = list_body(false);
    let wrong_token = "Z".repeat(43);
    let paths = [
        "/".to_owned(),
        "/mcp".to_owned(),
        "/mcp/".to_owned(),
        "/mcp/core".to_owned(),
        "/mcp/core/".to_owned(),
        "/mcp/gemini".to_owned(),
        "/mcp/gemini/".to_owned(),
        "/mcp/core/wrong-token".to_owned(),
        format!("/mcp/core/{wrong_token}"),
        format!("/mcp/desktop/{CORE}"),
        format!("/mcp/core/{DESKTOP}"),
        format!("/mcp/gemini/{CORE}"),
        format!("/mcp/gemini/{DESKTOP}"),
        format!("/mcp/core/{GEMINI}"),
        format!("/mcp/desktop/{GEMINI}"),
        format!("/mcp/core/{CORE}/extra"),
        format!("/mcp/core/%41{}", &CORE[1..]),
        "/.well-known/oauth-protected-resource".to_owned(),
        format!("/.well-known/oauth-protected-resource/mcp/core/{DESKTOP}"),
        format!("/.well-known/oauth-protected-resource/mcp/desktop/{CORE}"),
        format!("/.well-known/oauth-protected-resource/mcp/gemini/{CORE}"),
    ];
    for path in &paths {
        let response = post_json(port, &host, path, &body);
        assert_eq!(response.status, 404, "{path}");
        assert_eq!(response.json(), json!({ "error": "not_found" }), "{path}");
        assert!(!response.text().contains(CORE), "{path}");
        assert!(!response.text().contains(DESKTOP), "{path}");
        assert!(!response.text().contains(GEMINI), "{path}");
    }

    let with_query = post_json(
        port,
        &host,
        &format!("{}?synthetic=1", server.core_path()),
        &body,
    );
    assert_eq!(with_query.status, 200);
    assert_eq!(tool_names(&with_query), ["read", "view_image", "find"]);

    let metadata = get(port, &host, server.server.core_metadata_url());
    assert_eq!(metadata.status, 200);
    assert_eq!(metadata.media(), Some("application/json"));
    assert_eq!(metadata.header("cache-control"), Some("no-store"));
    let value = metadata.json();
    assert_eq!(value["resource"], server.server.core_url());
    assert_eq!(value["resource_name"], "ComGu Core");
    assert_eq!(value["authorization_servers"], json!([]));
    assert_eq!(value["scopes_supported"], json!([]));

    let desktop_metadata = get(port, &host, server.server.desktop_metadata_url());
    assert_eq!(desktop_metadata.status, 200);
    let value = desktop_metadata.json();
    assert_eq!(value["resource"], server.server.desktop_url());
    assert_eq!(value["resource_name"], "ComGu Desktop");

    let gemini_metadata = get(port, &host, server.server.gemini_metadata_url());
    assert_eq!(gemini_metadata.status, 200);
    assert_eq!(gemini_metadata.media(), Some("application/json"));
    assert_eq!(gemini_metadata.header("cache-control"), Some("no-store"));
    let value = gemini_metadata.json();
    assert_eq!(value["resource"], server.server.gemini_url());
    assert_eq!(value["resource_name"], "ComGu Gemini");
    assert_eq!(value["authorization_servers"], json!([]));
    assert_eq!(value["scopes_supported"], json!([]));

    let bad_host_metadata = {
        let target = server.server.core_metadata_url();
        let path = target
            .strip_prefix(&format!("http://127.0.0.1:{}", port))
            .unwrap();
        let bytes = format!("GET {path} HTTP/1.1\r\nHost: files.example.com\r\n\r\n").into_bytes();
        send_raw(port, bytes)
    };
    assert_eq!(bad_host_metadata.status, 403);
}

#[test]
fn host_and_origin_checks_reject_non_loopback_values() {
    let server = TestServer::start(read_ep());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();
    let body = list_body(false);

    for bad_host in [
        "files.example.com".to_owned(),
        format!("127.0.0.1.evil.com:{port}"),
        format!("localhost.evil.com:{port}"),
        format!("192.168.1.2:{port}"),
        "127.0.0.1:1".to_owned(),
        format!("[::1]:{}", port.wrapping_add(1)),
    ] {
        let response = post_json_headers(port, &bad_host, &core, &body, &[]);
        assert_eq!(response.status, 403, "{bad_host}");
        assert_eq!(response.json(), json!({ "error": "forbidden_host" }));
    }

    for good_host in [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
        "localhost".to_owned(),
    ] {
        let response = post_json_headers(port, &good_host, &core, &body, &[]);
        assert_eq!(response.status, 200, "{good_host}");
    }

    for bad_origin in [
        "https://evil.example.com",
        "null",
        "http://127.0.0.1.evil.com",
        "http://localhost:3000/path",
        "file://",
    ] {
        let response = post_json_headers(port, &host, &core, &body, &[("Origin", bad_origin)]);
        assert_eq!(response.status, 403, "{bad_origin}");
        assert_eq!(response.json(), json!({ "error": "forbidden_origin" }));
    }

    for good_origin in [
        format!("http://127.0.0.1:{port}"),
        "http://localhost:3000".to_owned(),
        format!("https://[::1]:{port}"),
    ] {
        let response = post_json_headers(port, &host, &core, &body, &[("Origin", &good_origin)]);
        assert_eq!(response.status, 200, "{good_origin}");
    }

    let duplicate_host = {
        let bytes = format!(
            "POST {core} HTTP/1.1\r\nHost: {host}\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n\r\n{}",
            body.to_string().len(),
            body
        )
        .into_bytes();
        send_raw(port, bytes)
    };
    assert_eq!(duplicate_host.status, 400);

    let missing_host = {
        let bytes = format!(
            "POST {core} HTTP/1.1\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n\r\n{}",
            body.to_string().len(),
            body
        )
        .into_bytes();
        send_raw(port, bytes)
    };
    assert_eq!(missing_host.status, 400);
}

#[test]
fn bounded_body_reading_for_content_length_and_chunked_requests() {
    let server = TestServer::start(read_ep());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();
    let limit = 8 * 1024 * 1024usize;

    // Declared oversized Content-Length is refused on headers alone.
    let oversized_head = format!(
        "POST {core} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n\r\n",
        limit + 1
    )
    .into_bytes();
    let response = send_raw(port, oversized_head);
    assert_eq!(response.status, 413);
    assert_eq!(response.json(), json!({ "error": "payload_too_large" }));

    // Chunked request with a valid body works without Content-Length.
    let list = list_body(false).to_string();
    let (first, second) = list.split_at(list.len() / 2);
    let response = post_chunked(port, &host, &core, &[first.as_bytes(), second.as_bytes()]);
    assert_eq!(response.status, 200);
    assert_eq!(tool_names(&response), ["read", "view_image", "find"]);

    // Chunked request over the same 8 MiB bound is refused.
    let chunk = vec![b'x'; 64 * 1024];
    let chunks: Vec<Vec<u8>> = (0..129).map(|_| chunk.clone()).collect();
    let response = post_chunked_raw(port, &host, &core, &chunks);
    assert_eq!(response.status, 413);
    assert_eq!(response.json(), json!({ "error": "payload_too_large" }));

    // Malformed chunk framing is refused.
    let malformed = format!(
        "POST {core} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n"
    )
    .into_bytes();
    let response = send_raw(port, malformed);
    assert_eq!(response.status, 400);

    // Ambiguous framing is refused.
    let both = format!(
        "POST {core} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n{{}}"
    )
    .into_bytes();
    assert_eq!(send_raw(port, both).status, 400);

    let duplicate_length = format!(
        "POST {core} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{{}}"
    )
    .into_bytes();
    assert_eq!(send_raw(port, duplicate_length).status, 400);

    // The server keeps serving after every rejection.
    let after = post_json(port, &host, &core, &list_body(false));
    assert_eq!(after.status, 200);
    assert_eq!(tool_names(&after), ["read", "view_image", "find"]);
}

#[test]
fn small_body_limit_applies_to_both_framings() {
    let server = TestServer::start_with(read_ep(), VERSION.to_owned(), Some(256));
    let host = server.host();
    let port = server.port();
    let core = server.core_path();

    let small = post_json(port, &host, &core, &list_body(false));
    assert_eq!(small.status, 200);

    let big = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/list",
        "params": { "padding": "x".repeat(300) }
    });
    let response = post_json(port, &host, &core, &big);
    assert_eq!(response.status, 413);

    let text = big.to_string();
    let response = post_chunked(port, &host, &core, &[text.as_bytes()]);
    assert_eq!(response.status, 413);
}

#[test]
fn oversized_request_head_is_refused_with_431() {
    let server = TestServer::start(read_ep());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();
    let oversized = format!(
        "POST {core} HTTP/1.1\r\nHost: {host}\r\nX-Pad: {}\r\nContent-Length: 0\r\n\r\n",
        "a".repeat(9 * 1024)
    )
    .into_bytes();
    let response = send_raw(port, oversized);
    assert_eq!(response.status, 431);
    assert_eq!(response.json(), json!({ "error": "headers_too_large" }));

    let after = post_json(port, &host, &core, &list_body(false));
    assert_eq!(after.status, 200);
    assert_eq!(tool_names(&after), ["read", "view_image", "find"]);
}

#[test]
fn media_and_method_checks() {
    let server = TestServer::start(read_ep());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();
    let body = list_body(false).to_string();

    let wrong_type = format!(
        "POST {core} HTTP/1.1\r\nHost: {host}\r\nContent-Type: text/plain\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let response = send_raw(port, wrong_type.into_bytes());
    assert_eq!(response.status, 415);

    let missing_accept = format!(
        "POST {core} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let response = send_raw(port, missing_accept.into_bytes());
    assert_eq!(response.status, 406);

    let get_response = get(port, &host, &core);
    assert_eq!(get_response.status, 405);
    assert_eq!(get_response.header("allow"), Some("POST"));

    let malformed = format!(
        "POST {core} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: 5\r\n\r\n{{bad!"
    );
    let response = send_raw(port, malformed.into_bytes());
    assert_eq!(response.status, 400);
    assert_eq!(response.json(), json!({ "error": "invalid_json" }));

    let duplicate_keys = format!(
        "POST {core} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n\r\n{}",
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","method":"ping"}"#.len(),
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","method":"ping"}"#
    );
    let response = send_raw(port, duplicate_keys.into_bytes());
    assert_eq!(response.status, 400);
    assert_eq!(response.json(), json!({ "error": "invalid_json" }));

    let not_rpc = post_json(port, &host, &core, &json!({ "hello": "world" }));
    assert_eq!(not_rpc.status, 400);
    assert_eq!(not_rpc.json()["error"]["code"], -32600);

    let bad_jsonrpc = post_json(
        port,
        &host,
        &core,
        &json!({ "jsonrpc": "1.0", "id": 7, "method": "tools/list", "params": {} }),
    );
    assert_eq!(bad_jsonrpc.status, 400);
    assert_eq!(bad_jsonrpc.json()["error"]["code"], -32600);
    assert_eq!(bad_jsonrpc.json()["id"], 7);
}

#[test]
fn exposure_cache_is_monotonic_per_listener() {
    let server = TestServer::start(read_ep());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();

    let first = post_json(port, &host, &core, &list_body(false));
    assert_eq!(tool_names(&first), ["read", "view_image", "find"]);

    // Revoke every capability: the cached names stay listed.
    server.set_live(LiveContext::default());
    let cached = post_json(port, &host, &core, &list_body(false));
    assert_eq!(tool_names(&cached), ["read", "view_image", "find"]);
    let refused = post_json(
        port,
        &host,
        &core,
        &call_body(json!(1), "read", json!({ "paths": ["/project/a.txt"] })),
    );
    assert_eq!(refused.status, 200);
    let rpc = refused.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("TOOL_DISABLED: read is disabled")
    );
    assert_eq!(server.backend.call_count(), 0);

    // Enabling command execution widens the surface without deleting find.
    server.set_live(LiveContext {
        capabilities: EffectiveCapabilities {
            read: true,
            search: true,
            create: true,
            command: true,
            ..Default::default()
        },
    });
    let widened = post_json(port, &host, &core, &list_body(false));
    assert_eq!(
        tool_names(&widened),
        [
            "read",
            "view_image",
            "find",
            "apply_patch",
            "exec_command",
            "write_stdin"
        ]
    );
    let exec = post_json(
        port,
        &host,
        &core,
        &call_body(json!(2), "exec_command", json!({ "cmd": "echo hi" })),
    );
    assert_eq!(
        exec.sse_json()["result"]["content"][0]["text"],
        "synthetic:exec_command:none"
    );

    // A fresh listener with command enabled omits find.
    let fresh = TestServer::start(LiveContext {
        capabilities: EffectiveCapabilities {
            read: true,
            search: true,
            create: true,
            command: true,
            ..Default::default()
        },
    });
    let fresh_list = post_json(
        fresh.port(),
        &fresh.host(),
        &fresh.core_path(),
        &list_body(false),
    );
    assert_eq!(
        tool_names(&fresh_list),
        [
            "read",
            "view_image",
            "apply_patch",
            "exec_command",
            "write_stdin"
        ]
    );

    // A fresh listener with command disabled exposes find and not the exec pair.
    let search_only = TestServer::start(LiveContext {
        capabilities: EffectiveCapabilities {
            read: true,
            search: true,
            ..Default::default()
        },
    });
    let search_list = post_json(
        search_only.port(),
        &search_only.host(),
        &search_only.core_path(),
        &list_body(false),
    );
    assert_eq!(tool_names(&search_list), ["read", "view_image", "find"]);

    // Desktop surface never exposes Core tools.
    let desktop = post_json(port, &host, &server.desktop_path(), &list_body(false));
    assert_eq!(desktop.status, 200);
    assert_eq!(tool_names(&desktop), Vec::<String>::new());
}

#[test]
fn session_and_agents_are_not_registered_on_core_or_gemini() {
    let server = TestServer::start(all_on());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();
    let gemini = server.gemini_path();

    for path in [&core, &gemini] {
        let listed = post_json(port, &host, path, &list_body(false));
        let names = tool_names(&listed);
        assert!(
            !names
                .iter()
                .any(|name| name == "session" || name == "agents"),
            "{path}: {names:?}"
        );
        for removed in ["session", "agents"] {
            let unknown = post_json(
                port,
                &host,
                path,
                &call_body(json!(removed), removed, json!({ "action": "search" })),
            );
            assert_eq!(unknown.status, 200, "{path} {removed}");
            let rpc = unknown.sse_json();
            assert_eq!(rpc["error"]["code"], -32602, "{path} {removed}");
            assert_eq!(
                rpc["error"]["message"],
                format!("Tool {removed} not found"),
                "{path} {removed}"
            );
        }
    }
    assert_eq!(server.backend.call_count(), 0);
}

fn read_search_desktop_live() -> LiveContext {
    LiveContext {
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
    }
}

#[test]
fn gemini_combined_surface_lists_core_and_desktop_tools() {
    let server = TestServer::start_with_desktop(read_search_desktop_live());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();
    let desktop = server.desktop_path();
    let gemini = server.gemini_path();

    // ChatGPT Core path: Core tools only, no Desktop tools.
    let core_list = post_json(port, &host, &core, &list_body(false));
    assert_eq!(tool_names(&core_list), ["read", "view_image", "find"]);
    // ChatGPT Desktop remains separate and serves the explicitly wired backend.
    let desktop_list = post_json(port, &host, &desktop, &list_body(false));
    assert_eq!(desktop_list.status, 200);
    assert_eq!(tool_names(&desktop_list), ["observe", "computer"]);
    // Gemini combined path: Core + Desktop tools.
    let gemini_list = post_json(port, &host, &gemini, &list_body(false));
    assert_eq!(gemini_list.status, 200);
    assert_eq!(
        tool_names(&gemini_list),
        ["read", "view_image", "find", "observe", "computer"]
    );

    // Initialize reports the Gemini serverInfo name and combined instructions.
    let init = post_json(port, &host, &gemini, &initialize_body());
    let rpc = init.sse_json();
    assert_eq!(
        rpc["result"]["serverInfo"]["name"],
        "chat-on-steroids-gemini"
    );
    assert_eq!(rpc["result"]["serverInfo"]["version"], VERSION);
    assert!(
        rpc["result"]["instructions"]
            .as_str()
            .is_some_and(|text| text.contains("desktop"))
    );
    let core_init = post_json(port, &host, &core, &initialize_body());
    assert_eq!(
        core_init.sse_json()["result"]["serverInfo"]["name"],
        "chat-on-steroids-core"
    );
    let desktop_init = post_json(port, &host, &desktop, &initialize_body());
    assert_eq!(
        desktop_init.sse_json()["result"]["serverInfo"]["name"],
        "chat-on-steroids-desktop"
    );

    // Modern envelope on the combined path carries the Gemini serverInfo meta.
    let mirrors = [
        ("Mcp-Protocol-Version", VERSION),
        ("Mcp-Method", "tools/list"),
    ];
    let modern = post_json_headers(port, &host, &gemini, &list_body(true), &mirrors);
    assert_eq!(modern.status, 200);
    assert_eq!(modern.media(), Some("application/json"));
    assert_eq!(
        modern.json()["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "chat-on-steroids-gemini"
    );

    // Widen the live capabilities: Core lists all six Core tools; Gemini lists
    // all six Core tools plus both Desktop tools; dedicated Desktop stays separate.
    let mut live = read_search_desktop_live();
    live.capabilities.create = true;
    live.capabilities.edit = true;
    live.capabilities.command = true;
    server.set_live(live);
    let core_wide = post_json(port, &host, &core, &list_body(false));
    assert_eq!(
        tool_names(&core_wide),
        [
            "read",
            "view_image",
            "find",
            "apply_patch",
            "exec_command",
            "write_stdin"
        ]
    );
    let gemini_wide = post_json(port, &host, &gemini, &list_body(false));
    assert_eq!(
        tool_names(&gemini_wide),
        [
            "read",
            "view_image",
            "find",
            "apply_patch",
            "observe",
            "computer"
        ]
    );
    let desktop_wide = post_json(port, &host, &desktop, &list_body(false));
    assert_eq!(tool_names(&desktop_wide), ["observe", "computer"]);

    // Cross-surface calls stay unknown tools. Raw Gemini terminal calls
    // require the separate authenticated in-process command service.
    for (path, tool) in [
        (&gemini, "exec_command"),
        (&gemini, "write_stdin"),
        (&core, "observe"),
        (&core, "computer"),
        (&desktop, "read"),
        (&desktop, "apply_patch"),
    ] {
        let response = post_json(port, &host, path, &call_body(json!(1), tool, json!({})));
        assert_eq!(response.status, 200, "{path} {tool}");
        let rpc = response.sse_json();
        assert_eq!(rpc["error"]["code"], -32602, "{path} {tool}");
        assert_eq!(
            rpc["error"]["message"],
            format!("Tool {tool} not found"),
            "{path} {tool}"
        );
    }

    // Gemini dispatches Core tools to the Core backend and Desktop tools to
    // the Desktop seam.
    let read = post_json(
        port,
        &host,
        &gemini,
        &call_body(json!(2), "read", json!({ "paths": ["/project/a.txt"] })),
    );
    assert_eq!(
        read.sse_json()["result"]["content"][0]["text"],
        "synthetic:read:none"
    );
    let observe = post_json(
        port,
        &host,
        &gemini,
        &call_body(json!(3), "observe", json!({ "what": "windows" })),
    );
    assert_eq!(
        observe.sse_json()["result"]["content"][0]["text"],
        "synthetic:observe:none"
    );
    let computer = post_json(
        port,
        &host,
        &gemini,
        &call_body(
            json!(4),
            "computer",
            json!({ "actions": [{ "type": "wait", "ms": 0 }] }),
        ),
    );
    assert_eq!(
        computer.sse_json()["result"]["content"][0]["text"],
        "synthetic:computer:none"
    );
    let calls = server
        .desktop_backend
        .as_ref()
        .expect("desktop backend")
        .calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].tool, DesktopTool::Observe);
    assert_eq!(calls[0].arguments["what"], "windows");
    assert_eq!(calls[1].tool, DesktopTool::Computer);
    assert_eq!(server.backend.call_count(), 1);
}

#[test]
fn dedicated_desktop_route_requires_wired_backend_and_live_owner_grants() {
    let absent = TestServer::start(all_on());
    let listed = post_json(
        absent.port(),
        &absent.host(),
        &absent.desktop_path(),
        &list_body(false),
    );
    assert!(tool_names(&listed).is_empty());

    let server = TestServer::start_with_desktop(all_on());
    let host = server.host();
    let port = server.port();
    let desktop = server.desktop_path();
    let names = post_json(port, &host, &desktop, &list_body(false));
    assert_eq!(tool_names(&names), ["observe", "computer"]);
    let backend = server.desktop_backend.as_ref().unwrap();

    // Correct surface path with another surface's token is never admitted.
    let wrong = format!("/mcp/desktop/{GEMINI}");
    let denied = post_json(
        port,
        &host,
        &wrong,
        &call_body(json!(1), "observe", json!({})),
    );
    assert_ne!(denied.status, 200);
    assert_eq!(backend.call_count(), 0);

    // Discovery remains monotonic, but these cached descriptors are not grants.
    let mut revoked = all_on();
    revoked.capabilities.screen = false;
    revoked.capabilities.control = false;
    revoked.capabilities.clipboard_read = false;
    revoked.capabilities.clipboard_write = false;
    server.set_live(revoked);
    let cached = post_json(port, &host, &desktop, &list_body(false));
    assert_eq!(tool_names(&cached), ["observe", "computer"]);
    for tool in ["observe", "computer"] {
        let response =
            post_json(port, &host, &desktop, &call_body(json!(2), tool, json!({}))).sse_json();
        assert_eq!(response["result"]["isError"], true, "{response}");
    }
    assert_eq!(backend.call_count(), 0);

    server.set_live(all_on());
    for tool in ["observe", "computer"] {
        let response =
            post_json(port, &host, &desktop, &call_body(json!(3), tool, json!({}))).sse_json();
        assert_ne!(response["result"]["isError"], true, "{response}");
    }
    assert_eq!(backend.call_count(), 2);
}

#[test]
fn gemini_live_guards_refuse_after_revoke_and_recover_on_regrant() {
    let server = TestServer::start_with_desktop(all_on());
    let host = server.host();
    let port = server.port();
    let gemini = server.gemini_path();

    let listed = post_json(port, &host, &gemini, &list_body(false));
    assert_eq!(
        tool_names(&listed),
        ["read", "view_image", "apply_patch", "observe", "computer"]
    );

    // Revoke screen: observe stays listed, refuses with the v4.1.7 message.
    let mut live = all_on();
    live.capabilities.screen = false;
    server.set_live(live);
    let cached = post_json(port, &host, &gemini, &list_body(false));
    assert_eq!(
        tool_names(&cached),
        ["read", "view_image", "apply_patch", "observe", "computer"]
    );
    let observe = post_json(
        port,
        &host,
        &gemini,
        &call_body(json!(1), "observe", json!({})),
    );
    let rpc = observe.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert_eq!(
        rpc["result"]["content"][0]["text"],
        "TOOL_DISABLED: screen observation was turned off."
    );
    assert_eq!(server.desktop_backend.as_ref().unwrap().call_count(), 0);

    // Revoke control and both clipboard permissions: computer refuses.
    let mut live = all_on();
    live.capabilities.control = false;
    live.capabilities.clipboard_read = false;
    live.capabilities.clipboard_write = false;
    server.set_live(live);
    let computer = post_json(
        port,
        &host,
        &gemini,
        &call_body(
            json!(2),
            "computer",
            json!({ "actions": [{ "type": "wait", "ms": 0 }] }),
        ),
    );
    let rpc = computer.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert_eq!(
        rpc["result"]["content"][0]["text"],
        "TOOL_DISABLED: mouse and keyboard control is disabled and no clipboard permission is active."
    );
    assert_eq!(server.desktop_backend.as_ref().unwrap().call_count(), 0);

    // Clipboard alone keeps computer live (control off, clipboard read on).
    let mut live = all_on();
    live.capabilities.control = false;
    live.capabilities.clipboard_read = true;
    live.capabilities.clipboard_write = false;
    server.set_live(live);
    let clipboard = post_json(
        port,
        &host,
        &gemini,
        &call_body(
            json!(3),
            "computer",
            json!({ "actions": [{ "type": "read_clipboard" }] }),
        ),
    );
    assert_eq!(
        clipboard.sse_json()["result"]["content"][0]["text"],
        "synthetic:computer:none"
    );
    assert_eq!(server.desktop_backend.as_ref().unwrap().call_count(), 1);

    // Revoke read: a Core tool on Gemini refuses with TOOL_DISABLED.
    let mut live = all_on();
    live.capabilities.read = false;
    live.capabilities.browse = false;
    live.capabilities.metadata = false;
    server.set_live(live);
    let read = post_json(
        port,
        &host,
        &gemini,
        &call_body(json!(4), "read", json!({ "paths": ["/project/a.txt"] })),
    );
    let rpc = read.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("TOOL_DISABLED: read is disabled")
    );
    assert_eq!(server.backend.call_count(), 0);

    // Re-granting lets the same exposed tools run again.
    server.set_live(all_on());
    let observe = post_json(
        port,
        &host,
        &gemini,
        &call_body(json!(5), "observe", json!({})),
    );
    assert_eq!(
        observe.sse_json()["result"]["content"][0]["text"],
        "synthetic:observe:none"
    );
    let read = post_json(
        port,
        &host,
        &gemini,
        &call_body(json!(6), "read", json!({ "paths": ["/project/a.txt"] })),
    );
    assert_eq!(
        read.sse_json()["result"]["content"][0]["text"],
        "synthetic:read:none"
    );
}

#[test]
fn gemini_desktop_tools_return_tool_unavailable_until_cua_adapter_is_wired() {
    let server = TestServer::start(all_on());
    let host = server.host();
    let port = server.port();
    let gemini = server.gemini_path();

    let listed = post_json(port, &host, &gemini, &list_body(false));
    assert_eq!(
        tool_names(&listed),
        ["read", "view_image", "apply_patch", "observe", "computer"]
    );
    for (id, tool, arguments) in [
        (json!(1), "observe", json!({ "what": "windows" })),
        (
            json!(2),
            "computer",
            json!({ "actions": [{ "type": "wait", "ms": 0 }] }),
        ),
    ] {
        let response = post_json(port, &host, &gemini, &call_body(id, tool, arguments));
        let rpc = response.sse_json();
        assert_eq!(rpc["result"]["isError"], true, "{tool}: {rpc}");
        assert_eq!(
            rpc["result"]["content"][0]["text"],
            format!(
                "TOOL_UNAVAILABLE: {tool} is not available in this native build: no desktop driver is wired."
            )
        );
    }
}

#[test]
fn live_guard_refuses_after_permission_revoke_and_recovers_on_regrant() {
    let server = TestServer::start(all_on());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();

    let ok = post_json(
        port,
        &host,
        &core,
        &call_body(
            json!(1),
            "apply_patch",
            json!({ "patch": "*** Begin Patch\n*** End Patch" }),
        ),
    );
    assert_eq!(
        ok.sse_json()["result"]["content"][0]["text"],
        "synthetic:apply_patch:none"
    );
    assert_eq!(server.backend.call_count(), 1);

    let mut live = all_on();
    live.capabilities.create = false;
    live.capabilities.edit = false;
    live.capabilities.move_file = false;
    live.capabilities.delete_file = false;
    server.set_live(live);
    let refused = post_json(
        port,
        &host,
        &core,
        &call_body(
            json!(2),
            "apply_patch",
            json!({ "patch": "*** Begin Patch\n*** End Patch" }),
        ),
    );
    let rpc = refused.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("TOOL_DISABLED: apply_patch is disabled")
    );
    assert_eq!(server.backend.call_count(), 1);

    // Re-granting the permission lets the same exposed tool run again.
    let mut live = all_on();
    live.capabilities.edit = true;
    server.set_live(live);
    let regranted = post_json(
        port,
        &host,
        &core,
        &call_body(
            json!(3),
            "apply_patch",
            json!({ "patch": "*** Begin Patch\n*** End Patch" }),
        ),
    );
    assert_eq!(
        regranted.sse_json()["result"]["content"][0]["text"],
        "synthetic:apply_patch:none"
    );
    assert_eq!(server.backend.call_count(), 2);

    // Command permission revoke refuses exec_command and write_stdin.
    let mut live = all_on();
    live.capabilities.command = false;
    server.set_live(live);
    for (id, tool) in [(4, "exec_command"), (5, "write_stdin")] {
        let refused = post_json(port, &host, &core, &call_body(json!(id), tool, json!({})));
        let rpc = refused.sse_json();
        assert_eq!(rpc["result"]["isError"], true);
        let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with(&format!("TOOL_DISABLED: {tool} is disabled")));
    }
    assert_eq!(server.backend.call_count(), 2);
}

#[test]
fn request_id_normalization_over_loopback() {
    let server = TestServer::start(read_ep());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();
    let body = call_body(json!(1), "read", json!({ "paths": ["/project/a.txt"] }));

    type RequestIdCase<'a> = (Vec<(&'a str, &'a str)>, Option<&'a str>);
    let cases: Vec<RequestIdCase<'_>> = vec![
        (
            vec![("x-request-id", "wfr_abc123/att1")],
            Some("wfr_abc123"),
        ),
        (
            vec![("x-request-id", "  wfr_trim  /suffix")],
            Some("wfr_trim"),
        ),
        (vec![("x-request-id", "wfr_plain")], Some("wfr_plain")),
        (vec![("x-request-id", "wfr_a/att1/extra")], Some("wfr_a")),
        (
            vec![
                ("x-request-id", "wfr_one/att1"),
                ("x-request-id", "wfr_two/att1"),
            ],
            None,
        ),
        (vec![("x-request-id", "wfr bad/att1")], None),
        (vec![("x-request-id", "/att1")], None),
        (vec![("x-request-id", "")], None),
        (vec![], None),
    ];
    for (headers, expected) in cases {
        let response = post_json_headers(port, &host, &core, &body, &headers);
        assert_eq!(response.status, 200);
        let calls = server.backend.calls();
        let last = calls.last().expect("backend call");
        assert_eq!(last.request_id.as_deref(), expected, "{headers:?}");
    }
    let long = format!("{}/att1", "a".repeat(101));
    let response = post_json_headers(port, &host, &core, &body, &[("x-request-id", &long)]);
    assert_eq!(response.status, 200);
    assert_eq!(server.backend.calls().last().unwrap().request_id, None);
}

#[test]
fn tools_call_argument_validation_and_structured_results() {
    let server = TestServer::start(read_ep());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();

    for (id, params) in [
        (json!(1), json!({})),
        (json!(2), json!({ "name": 7 })),
        (json!(3), json!({ "name": "read", "arguments": "nope" })),
        (
            json!(4),
            json!({ "name": "read", "arguments": {}, "extra": true }),
        ),
    ] {
        let response = post_json(
            port,
            &host,
            &core,
            &json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params }),
        );
        assert_eq!(response.status, 400, "{params}");
        assert_eq!(response.json()["error"]["code"], -32602, "{params}");
    }

    let no_params = post_json(
        port,
        &host,
        &core,
        &json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call" }),
    );
    assert_eq!(no_params.status, 400);
    assert_eq!(no_params.json()["error"]["code"], -32602);

    let notification = post_json(
        port,
        &host,
        &core,
        &json!({ "jsonrpc": "2.0", "method": "tools/call", "params": { "name": "read", "arguments": {} } }),
    );
    assert_eq!(notification.status, 202);
    assert!(notification.body.is_empty());

    let structured = post_json(
        port,
        &host,
        &core,
        &call_body(json!(6), "read", json!({ "structured": true })),
    );
    let rpc = structured.sse_json();
    assert_eq!(rpc["result"]["structuredContent"], json!({ "ok": true }));

    let failed = post_json(
        port,
        &host,
        &core,
        &call_body(json!(7), "read", json!({ "fail": true })),
    );
    let rpc = failed.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert_eq!(rpc["result"]["content"][0]["text"], "synthetic failure");
}

#[test]
fn keep_alive_connection_serves_multiple_and_pipelined_requests() {
    use std::io::{Read, Write};
    let server = TestServer::start(read_ep());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let body = list_body(false).to_string();
    let keep_alive = format!(
        "POST {core} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nConnection: keep-alive\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(keep_alive.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut buffered = Vec::new();
    let first = read_one_response(&mut stream, &mut buffered);
    assert_eq!(first.status, 200);
    assert_eq!(first.header("connection"), Some("keep-alive"));
    assert_eq!(tool_names(&first), ["read", "view_image", "find"]);

    // Two pipelined requests on the same connection are answered in order.
    let mut pipelined = keep_alive.clone();
    pipelined.push_str(&keep_alive);
    stream.write_all(pipelined.as_bytes()).unwrap();
    stream.flush().unwrap();
    let second = read_one_response(&mut stream, &mut buffered);
    let third = read_one_response(&mut stream, &mut buffered);
    assert_eq!(second.status, 200);
    assert_eq!(third.status, 200);
    assert_eq!(second.header("connection"), Some("keep-alive"));
    assert_eq!(third.header("connection"), Some("keep-alive"));
    assert_eq!(tool_names(&second), ["read", "view_image", "find"]);
    assert_eq!(tool_names(&third), ["read", "view_image", "find"]);

    // A request without keep-alive still closes the connection.
    let close = format!(
        "POST {core} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(close.as_bytes()).unwrap();
    stream.flush().unwrap();
    let last = read_one_response(&mut stream, &mut buffered);
    assert_eq!(last.status, 200);
    assert_eq!(last.header("connection"), Some("close"));
    assert!(buffered.is_empty());
    let mut rest = Vec::new();
    let _ = stream.read_to_end(&mut rest);
    assert!(rest.is_empty());
}

#[test]
fn server_stops_and_releases_the_port() {
    let server = TestServer::start(read_ep());
    let port = server.port();
    let host = server.host();
    let core = server.core_path();
    assert_eq!(post_json(port, &host, &core, &list_body(false)).status, 200);
    server.server.stop();
    let mut connected = false;
    for _ in 0..20 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            connected = true;
            std::thread::sleep(std::time::Duration::from_millis(25));
        } else {
            break;
        }
    }
    assert!(!connected, "listener should stop accepting after stop()");
}

#[test]
fn envelope_rejections_match_pinned_protocol_decisions() {
    let server = TestServer::start(read_ep());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();

    let legacy_unsupported_header = post_json_headers(
        port,
        &host,
        &core,
        &list_body(false),
        &[("Mcp-Protocol-Version", "2020-01-01")],
    );
    assert_eq!(legacy_unsupported_header.status, 400);
    let rpc = legacy_unsupported_header.json();
    assert_eq!(rpc["error"]["code"], -32000);
    assert_eq!(rpc["id"], serde_json::Value::Null);

    let legacy_unknown = post_json(
        port,
        &host,
        &core,
        &json!({ "jsonrpc": "2.0", "id": 7, "method": "fixture/unknown", "params": {} }),
    );
    assert_eq!(legacy_unknown.status, 200);
    assert_eq!(legacy_unknown.rpc()["error"]["code"], -32601);

    let bad_init = post_json(
        port,
        &host,
        &core,
        &json!({ "jsonrpc": "2.0", "id": 7, "method": "initialize", "params": {} }),
    );
    assert_eq!(bad_init.status, 200);
    assert_eq!(bad_init.rpc()["error"]["code"], -32603);

    let modern_missing_header = post_json_headers(
        port,
        &host,
        &core,
        &list_body(true),
        &[("Mcp-Method", "tools/list")],
    );
    assert_eq!(modern_missing_header.status, 400);
    assert_eq!(modern_missing_header.json()["error"]["code"], -32020);

    let modern_missing_method = post_json_headers(
        port,
        &host,
        &core,
        &list_body(true),
        &[("Mcp-Protocol-Version", VERSION)],
    );
    assert_eq!(modern_missing_method.status, 400);
    assert_eq!(modern_missing_method.json()["error"]["code"], -32020);

    let future = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/list",
        "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2099-01-01",
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });
    let modern_future = post_json_headers(
        port,
        &host,
        &core,
        &future,
        &[
            ("Mcp-Protocol-Version", "2099-01-01"),
            ("Mcp-Method", "tools/list"),
        ],
    );
    assert_eq!(modern_future.status, 400);
    assert_eq!(modern_future.json()["error"]["code"], -32022);

    let invalid_claim = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/list",
        "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": 1,
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });
    let modern_invalid = post_json_headers(
        port,
        &host,
        &core,
        &invalid_claim,
        &[
            ("Mcp-Protocol-Version", VERSION),
            ("Mcp-Method", "tools/list"),
        ],
    );
    assert_eq!(modern_invalid.status, 400);
    assert_eq!(modern_invalid.json()["error"]["code"], -32602);

    let missing_caps = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/list",
        "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": VERSION
            }
        }
    });
    let modern_missing_caps = post_json_headers(
        port,
        &host,
        &core,
        &missing_caps,
        &[
            ("Mcp-Protocol-Version", VERSION),
            ("Mcp-Method", "tools/list"),
        ],
    );
    assert_eq!(modern_missing_caps.status, 400);
    assert_eq!(modern_missing_caps.json()["error"]["code"], -32602);

    let legacy_claim = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/list",
        "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2025-06-18",
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });
    let modern_legacy_claim = post_json_headers(
        port,
        &host,
        &core,
        &legacy_claim,
        &[
            ("Mcp-Protocol-Version", "2025-06-18"),
            ("Mcp-Method", "tools/list"),
        ],
    );
    assert_eq!(modern_legacy_claim.status, 400);
    assert_eq!(modern_legacy_claim.json()["error"]["code"], -32022);

    let modern_initialize = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "fixture", "version": "1" },
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": VERSION,
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });
    let modern_init = post_json_headers(
        port,
        &host,
        &core,
        &modern_initialize,
        &[
            ("Mcp-Protocol-Version", VERSION),
            ("Mcp-Method", "initialize"),
        ],
    );
    assert_eq!(modern_init.status, 404);
    assert_eq!(modern_init.json()["error"]["code"], -32601);

    let fallback_initialize = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "fixture", "version": "1" },
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": VERSION
            }
        }
    });
    let fallback = post_json(port, &host, &core, &fallback_initialize);
    assert_eq!(fallback.status, 200);
    assert_eq!(
        fallback.sse_json()["result"]["protocolVersion"],
        "2025-06-18"
    );

    let array_params = post_json(
        port,
        &host,
        &core,
        &json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list", "params": [] }),
    );
    assert_eq!(array_params.status, 400);
    assert_eq!(array_params.json()["error"]["code"], -32602);
}

#[test]
fn expect_100_continue_is_answered_before_the_body() {
    use std::io::{Read, Write};
    let server = TestServer::start(read_ep());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();
    let body = list_body(false).to_string();
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let head = format!(
        "POST {core} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nExpect: 100-continue\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut interim = [0u8; 25];
    stream.read_exact(&mut interim).unwrap();
    assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");
    stream.write_all(body.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let response = parse_response(&raw);
    assert_eq!(response.status, 200);
    assert_eq!(tool_names(&response), ["read", "view_image", "find"]);
}

#[test]
fn raw_gemini_read_find_image_and_patch_withhold_mid_call_revocation() {
    use comgu_mcp_server::{
        BoxFuture, CoreBackend, McpServer, McpServerConfig, ToolCall, ToolContent, ToolOutcome,
    };
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use std::time::Duration;
    struct Delayed {
        entered: mpsc::SyncSender<()>,
        finish: Arc<Mutex<mpsc::Receiver<()>>>,
    }
    impl Delayed {
        fn delayed(&self, patch: bool, image: bool) -> BoxFuture<'static, ToolOutcome> {
            let entered = self.entered.clone();
            let finish = self.finish.clone();
            Box::pin(async move {
                tokio::task::spawn_blocking(move || {
                    entered.send(()).unwrap();
                    finish
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                })
                .await
                .unwrap();
                if patch {
                    ToolOutcome {
                        content: vec![ToolContent::Text("secret-patch-data".into())],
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
                    ToolOutcome::text("secret-workspace-file-content")
                }
            })
        }
    }
    impl CoreBackend for Delayed {
        fn gemini_read_workspaces(&self) -> Option<&[String]> {
            static WORKSPACES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
            Some(WORKSPACES.get_or_init(|| vec!["docs".into()]))
        }
        fn gemini_view_image(&self) -> bool {
            true
        }
        fn gemini_edit_workspaces(&self) -> Option<&[String]> {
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
            self.delayed(false, call.tool == CoreTool::ViewImage)
        }
    }
    for tool in ["read", "find", "view_image", "files_patch_v1"] {
        let grant = Arc::new(AtomicBool::new(true));
        let guard = Arc::clone(&grant);
        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (finish_tx, finish_rx) = mpsc::sync_channel(1);
        let caps = EffectiveCapabilities {
            read: true,
            search: true,
            edit: true,
            ..Default::default()
        };
        let server = McpServer::new(
            McpServerConfig::new(CORE, DESKTOP, GEMINI, VERSION).unwrap(),
            move || LiveContext { capabilities: caps },
            SyntheticBackend::new(),
        )
        .with_gemini_backend(
            caps,
            Delayed {
                entered: entered_tx,
                finish: Arc::new(Mutex::new(finish_rx)),
            },
        )
        .with_gemini_guard(move || guard.load(Ordering::Acquire))
        .start()
        .unwrap();
        let port = server.port();
        let path = format!("/mcp/gemini/{GEMINI}");
        let host = format!("127.0.0.1:{port}");
        let worker = std::thread::spawn(move || {
            post_json(port, &host, &path, &call_body(json!(44), tool, json!({})))
        });
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        grant.store(false, Ordering::Release);
        finish_tx.send(()).unwrap();
        let result = worker.join().unwrap();
        assert_eq!(result.status, 200);
        let value = result.sse_json();
        assert_eq!(value["result"]["isError"], true);
        assert!(!value.to_string().contains("secret-"), "{value}");
        assert!(!value.to_string().contains("c2VjcmV0LWltYWdl"), "{value}");
        if tool == "files_patch_v1" {
            assert_eq!(
                value["result"]["structuredContent"],
                json!({"status":"updated","result_withheld":true})
            );
            assert!(value.to_string().contains("Do not replay"));
        } else {
            assert!(
                value
                    .to_string()
                    .contains("authorization revoked before result delivery")
            );
        }
        let next = post_json(
            port,
            &format!("127.0.0.1:{port}"),
            &format!("/mcp/gemini/{GEMINI}"),
            &call_body(json!(45), tool, json!({})),
        );
        assert_eq!(next.status, 404);
        server.stop();
    }
}

#[test]
fn core_mid_call_authority_loss_preserves_dispatch_refusal_and_withholds_result() {
    use comgu_mcp_server::{
        BoxFuture, CoreBackend, McpServer, McpServerConfig, ToolCall, ToolContent, ToolOutcome,
    };
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use std::time::Duration;

    struct Delayed {
        entered: mpsc::SyncSender<()>,
        finish: Arc<Mutex<mpsc::Receiver<()>>>,
        outcome: ToolOutcome,
    }
    impl CoreBackend for Delayed {
        fn call<'a>(&'a self, _: ToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
            let entered = self.entered.clone();
            let finish = self.finish.clone();
            let outcome = self.outcome.clone();
            Box::pin(async move {
                tokio::task::spawn_blocking(move || {
                    entered.send(()).unwrap();
                    finish
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                })
                .await
                .unwrap();
                outcome
            })
        }
    }

    for modern in [false, true] {
        for tool in CoreTool::ALL {
            for kind in ["not dispatched", "success", "error"] {
                let grant = Arc::new(AtomicBool::new(true));
                let guard = Arc::clone(&grant);
                let (entered_tx, entered_rx) = mpsc::sync_channel(1);
                let (finish_tx, finish_rx) = mpsc::sync_channel(1);
                let outcome = if kind == "not dispatched" {
                    ToolOutcome::error(comgu_files::OWNER_AUTHORITY_REVOKED)
                } else {
                    ToolOutcome {
                        content: vec![ToolContent::Text("private-fixture-output".into())],
                        is_error: kind == "error",
                        structured_content: Some(json!({
                            "output": "private-fixture-structured",
                            "terminal_handle": "private-fixture-handle"
                        })),
                    }
                };
                let expected_dispatch = outcome.content.clone();
                let mut live = all_on();
                // The first built inventory exposes find OR the terminal pair.
                if tool == CoreTool::Find {
                    live.capabilities.command = false;
                }
                let server = McpServer::new(
                    McpServerConfig::new(CORE, DESKTOP, GEMINI, VERSION).unwrap(),
                    move || live,
                    Delayed {
                        entered: entered_tx,
                        finish: Arc::new(Mutex::new(finish_rx)),
                        outcome,
                    },
                )
                .with_core_guard(Arc::new(move || guard.load(Ordering::Acquire)))
                .start()
                .unwrap();
                let port = server.port();
                let call = move |id| {
                    let path = format!("/mcp/core/{CORE}");
                    let host = format!("127.0.0.1:{port}");
                    let name = tool.name();
                    if modern {
                        post_json_headers(
                            port,
                            &host,
                            &path,
                            &modern_call_body(json!(id), name, json!({})),
                            &[
                                ("Mcp-Protocol-Version", VERSION),
                                ("Mcp-Method", "tools/call"),
                                ("Mcp-Name", name),
                            ],
                        )
                    } else {
                        post_json(port, &host, &path, &call_body(json!(id), name, json!({})))
                    }
                };
                let worker = std::thread::spawn(move || call(44));
                entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                grant.store(false, Ordering::Release);
                finish_tx.send(()).unwrap();
                let result = worker.join().unwrap();
                assert_eq!(result.status, 200);
                assert_eq!(
                    result.media(),
                    Some(if modern {
                        "application/json"
                    } else {
                        "text/event-stream"
                    })
                );
                let rpc = result.rpc();
                assert_eq!(rpc["jsonrpc"], "2.0");
                assert_eq!(rpc["id"], 44);
                let response = &rpc["result"];
                let message = response["content"][0]["text"].as_str().unwrap();
                let should_error = kind != "success"
                    || matches!(tool, CoreTool::Read | CoreTool::Find | CoreTool::ViewImage);
                assert_eq!(response["isError"].as_bool().unwrap_or(false), should_error);
                assert!(response.get("structuredContent").is_none(), "{rpc}");
                assert!(!rpc.to_string().contains("private-fixture-"), "{rpc}");
                if kind == "not dispatched" {
                    let [ToolContent::Text(expected)] = expected_dispatch.as_slice() else {
                        panic!("dispatch fixture")
                    };
                    assert_eq!(message, expected, "{tool:?}");
                } else if matches!(tool, CoreTool::Read | CoreTool::Find | CoreTool::ViewImage) {
                    assert!(message.contains("before result delivery"));
                } else if kind == "success" {
                    assert!(message.contains("do not replay automatically"));
                } else {
                    assert!(message.contains("Effects may already have occurred"));
                }
                let next = call(45).rpc();
                assert_eq!(next["result"]["isError"], true);
                assert!(
                    next["result"]["content"][0]["text"]
                        .as_str()
                        .unwrap()
                        .contains("before dispatch")
                );
                server.stop();
            }
        }
    }
}

#[test]
fn optional_shared_origin_reuses_core_desktop_only_and_excludes_gemini() {
    use comgu_mcp_server::{McpServer, McpServerConfig};
    use std::sync::{Arc, Mutex};

    let backend = SyntheticBackend::new();
    let desktop = SyntheticDesktopBackend::new();
    let live = Arc::new(Mutex::new(all_on_live()));
    let live_source = Arc::clone(&live);
    let server = McpServer::new(
        McpServerConfig::new(CORE, DESKTOP, GEMINI, VERSION.to_owned()).unwrap(),
        move || *live_source.lock().unwrap(),
        backend.clone(),
    )
    .with_desktop_backend(desktop.clone())
    .with_shared_origin(0)
    .start()
    .unwrap();
    let core = format!("/mcp/core/{CORE}");
    let desk = format!("/mcp/desktop/{DESKTOP}");
    let gemini = format!("/mcp/gemini/{GEMINI}");
    let shared_url = server.shared_core_url().unwrap();
    let shared_host = shared_url
        .strip_prefix("http://")
        .unwrap()
        .strip_suffix(&core)
        .unwrap();
    let shared_port: u16 = shared_host.rsplit_once(':').unwrap().1.parse().unwrap();
    assert_ne!(shared_port, server.port());
    assert_eq!(
        server.shared_desktop_url().unwrap(),
        format!("http://{shared_host}{desk}")
    );
    let primary_host = format!("127.0.0.1:{}", server.port());
    // Both listeners use the same backend and permissions, not separate
    // state/runtime/job queues.
    for (port, host) in [
        (server.port(), primary_host.as_str()),
        (shared_port, shared_host),
    ] {
        let response = post_json(
            port,
            host,
            &core,
            &call_body(json!(1), "read", json!({"paths":["/project/a.txt"]})),
        );
        assert_eq!(response.status, 200);
        assert_eq!(
            response.sse_json()["result"]["content"][0]["text"],
            "synthetic:read:none"
        );
    }
    assert_eq!(backend.call_count(), 2);
    assert_eq!(
        post_json(shared_port, shared_host, &desk, &list_body(false)).status,
        200
    );
    assert_eq!(
        get(
            shared_port,
            shared_host,
            &format!("/.well-known/oauth-protected-resource{core}")
        )
        .json()["resource"],
        shared_url
    );
    assert_eq!(
        post_json(server.port(), &primary_host, &gemini, &list_body(false)).status,
        200
    );
    // Even the exact valid private token cannot reach the internal Gemini
    // MCP listener or the corresponding metadata through the new origin.
    assert_eq!(
        post_json(shared_port, shared_host, &gemini, &list_body(false)).status,
        404
    );
    assert_eq!(
        get(
            shared_port,
            shared_host,
            &format!("/.well-known/oauth-protected-resource{gemini}")
        )
        .status,
        404
    );
    assert_eq!(
        post_json(
            shared_port,
            shared_host,
            &format!("/mcp/core/{GEMINI}"),
            &list_body(false)
        )
        .status,
        404
    );
    // A credential on one listener does not relax the checked Host.
    assert_ne!(
        post_json(shared_port, &primary_host, &core, &list_body(false)).status,
        200
    );
    // The shared read tool has an intentional coarse grant of read OR
    // browse OR metadata. The synthetic backend is not the real file
    // backend's argument-level authorization, so revoke every prerequisite
    // to test identical listener-level refusal without dispatch.
    {
        let mut context = live.lock().unwrap();
        context.capabilities.read = false;
        context.capabilities.browse = false;
        context.capabilities.metadata = false;
    }
    for (port, host) in [
        (server.port(), primary_host.as_str()),
        (shared_port, shared_host),
    ] {
        let refused = post_json(
            port,
            host,
            &core,
            &call_body(json!(2), "read", json!({"paths":["/project/a.txt"]})),
        );
        assert_eq!(refused.status, 200);
        let rpc = refused.sse_json();
        assert_eq!(rpc["id"], 2);
        assert_eq!(rpc["result"]["isError"], true);
        assert_eq!(
            rpc["result"]["content"][0]["text"],
            "TOOL_DISABLED: read is disabled by the current ComGu permissions. Ask the user to enable reading in the app."
        );
    }
    assert_eq!(backend.call_count(), 2);
}

#[test]
fn shared_origin_is_opt_in_and_refuses_bound_fixed_port_without_breaking_core() {
    use comgu_mcp_server::{McpServer, McpServerConfig};
    let plain = TestServer::start(all_on_live());
    assert!(plain.server.shared_core_url().is_none());
    assert!(plain.server.shared_desktop_url().is_none());
    let occupied = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let fixed = occupied.local_addr().unwrap().port();
    let server = McpServer::new(
        McpServerConfig::new(CORE, DESKTOP, GEMINI, VERSION.to_owned()).unwrap(),
        all_on_live,
        SyntheticBackend::new(),
    )
    .with_shared_origin(fixed)
    .start()
    .unwrap();
    assert!(server.shared_core_url().is_none());
    assert!(server.shared_desktop_url().is_none());
    assert_eq!(
        post_json(
            server.port(),
            &format!("127.0.0.1:{}", server.port()),
            &format!("/mcp/core/{CORE}"),
            &list_body(false)
        )
        .status,
        200
    );
}

#[test]
fn manual_origin_current_guard_retires_without_affecting_primary() {
    use comgu_mcp_server::{McpServer, McpServerConfig};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let current = Arc::new(AtomicBool::new(true));
    let guard = Arc::clone(&current);
    let backend = SyntheticBackend::new();
    let server = McpServer::new(
        McpServerConfig::new(CORE, DESKTOP, GEMINI, VERSION.to_owned()).unwrap(),
        all_on_live,
        backend.clone(),
    )
    .with_shared_origin(0)
    .with_shared_origin_guard(Arc::new(move || guard.load(Ordering::Acquire)))
    .start()
    .unwrap();
    let handle = server.shared_origin_access().unwrap();
    let (url, desktop) = handle.local_urls().unwrap();
    assert!(desktop.is_none(), "no unwired Desktop URL disclosure");
    let path = format!("/mcp/core/{CORE}");
    let host = url
        .strip_prefix("http://")
        .unwrap()
        .strip_suffix(&path)
        .unwrap();
    let port = host.rsplit_once(':').unwrap().1.parse().unwrap();
    current.store(false, Ordering::Release);
    assert!(handle.local_urls().is_none());
    let request = call_body(json!(1), "read", json!({"paths":["/project/a.txt"]}));
    assert_eq!(post_json(port, host, &path, &request).status, 404);
    assert_eq!(backend.call_count(), 0);
    assert_eq!(
        post_json(
            server.port(),
            &format!("127.0.0.1:{}", server.port()),
            &path,
            &request
        )
        .status,
        200
    );
    assert_eq!(backend.call_count(), 1);
    server.stop();
    current.store(true, Ordering::Release);
    assert!(
        handle.local_urls().is_none(),
        "closed listener cannot revive"
    );
}

#[test]
fn filtered_origin_revoked_after_admitted_effect_returns_data_free_no_replay_receipt() {
    use comgu_mcp_server::{
        BoxFuture, CoreBackend, McpServer, McpServerConfig, ToolCall, ToolOutcome,
    };
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use std::time::Duration;
    struct Paused {
        entered: mpsc::SyncSender<()>,
        finish: Arc<Mutex<mpsc::Receiver<()>>>,
    }
    impl CoreBackend for Paused {
        fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
            assert_eq!(call.tool, CoreTool::ApplyPatch);
            let entered = self.entered.clone();
            let finish = Arc::clone(&self.finish);
            Box::pin(async move {
                tokio::task::spawn_blocking(move || {
                    entered.send(()).unwrap();
                    finish
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                    ToolOutcome::text("private-fixture-effect-confirmed")
                })
                .await
                .unwrap()
            })
        }
    }
    let current = Arc::new(AtomicBool::new(true));
    let check = Arc::clone(&current);
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    let (finish_tx, finish_rx) = mpsc::sync_channel(1);
    let server = McpServer::new(
        McpServerConfig::new(CORE, DESKTOP, GEMINI, VERSION).unwrap(),
        all_on_live,
        Paused {
            entered: entered_tx,
            finish: Arc::new(Mutex::new(finish_rx)),
        },
    )
    .with_shared_origin(0)
    .with_shared_origin_guard(Arc::new(move || check.load(Ordering::Acquire)))
    .start()
    .unwrap();
    let path = format!("/mcp/core/{CORE}");
    let host = server
        .shared_core_url()
        .unwrap()
        .strip_prefix("http://")
        .unwrap()
        .strip_suffix(&path)
        .unwrap()
        .to_owned();
    let port = host.rsplit_once(':').unwrap().1.parse().unwrap();
    let worker = std::thread::spawn(move || {
        post_json(
            port,
            &host,
            &path,
            &call_body(
                json!(51),
                "apply_patch",
                json!({"patch":"*** Begin Patch\n*** End Patch"}),
            ),
        )
    });
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    current.store(false, Ordering::Release);
    finish_tx.send(()).unwrap();
    let result = worker.join().unwrap();
    assert_eq!(result.status, 200, "not a replay-inviting HTTP refusal");
    let rpc = result.sse_json();
    assert_eq!(rpc["id"], 51);
    let message = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(message.contains("do not replay automatically"));
    assert!(!rpc.to_string().contains("private-fixture"));
    assert!(rpc["result"].get("structuredContent").is_none());
}
