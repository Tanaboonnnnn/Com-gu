#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_mcp_server::{CoreFeatures, CoreTool, EffectiveCapabilities, LiveContext};
use serde_json::json;
use support::*;

fn read_ep() -> LiveContext {
    read_only_live()
}

fn all_on() -> LiveContext {
    all_on_live()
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
            "write_stdin",
            "session",
            "agents"
        ]
    );
    assert_eq!(names.len(), 7);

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
        "/mcp/core/wrong-token".to_owned(),
        format!("/mcp/core/{wrong_token}"),
        format!("/mcp/desktop/{CORE}"),
        format!("/mcp/core/{DESKTOP}"),
        format!("/mcp/core/{CORE}/extra"),
        format!("/mcp/core/%41{}", &CORE[1..]),
        "/.well-known/oauth-protected-resource".to_owned(),
        format!("/.well-known/oauth-protected-resource/mcp/core/{DESKTOP}"),
        format!("/.well-known/oauth-protected-resource/mcp/desktop/{CORE}"),
    ];
    for path in &paths {
        let response = post_json(port, &host, path, &body);
        assert_eq!(response.status, 404, "{path}");
        assert_eq!(response.json(), json!({ "error": "not_found" }), "{path}");
        assert!(!response.text().contains(CORE), "{path}");
        assert!(!response.text().contains(DESKTOP), "{path}");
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
        features: CoreFeatures::default(),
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
        features: CoreFeatures::default(),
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
        features: CoreFeatures::default(),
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
fn feature_tools_are_monotonic_and_guarded_live() {
    let server = TestServer::start(all_on());
    let host = server.host();
    let port = server.port();
    let core = server.core_path();

    let listed = post_json(port, &host, &core, &list_body(false));
    assert_eq!(
        tool_names(&listed),
        [
            "read",
            "view_image",
            "apply_patch",
            "exec_command",
            "write_stdin",
            "session",
            "agents"
        ]
    );

    let session = post_json(
        port,
        &host,
        &core,
        &call_body(json!(1), "session", json!({ "action": "search" })),
    );
    assert_eq!(
        session.sse_json()["result"]["content"][0]["text"],
        "synthetic:session:none"
    );
    let agents = post_json(
        port,
        &host,
        &core,
        &call_body(json!(2), "agents", json!({ "action": "status" })),
    );
    assert_eq!(
        agents.sse_json()["result"]["content"][0]["text"],
        "synthetic:agents:none"
    );

    // Switch both features off: names stay listed, handlers refuse.
    let mut live = all_on();
    live.features = CoreFeatures::default();
    server.set_live(live);
    let cached = post_json(port, &host, &core, &list_body(false));
    assert_eq!(
        tool_names(&cached),
        [
            "read",
            "view_image",
            "apply_patch",
            "exec_command",
            "write_stdin",
            "session",
            "agents"
        ]
    );
    let session_off = post_json(
        port,
        &host,
        &core,
        &call_body(json!(3), "session", json!({ "action": "search" })),
    );
    let rpc = session_off.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("FEATURE_DISABLED: Session recording")
    );
    let agents_off = post_json(
        port,
        &host,
        &core,
        &call_body(json!(4), "agents", json!({ "action": "status" })),
    );
    let rpc = agents_off.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("FEATURE_DISABLED: Multi-agent mode")
    );
    assert_eq!(server.backend.call_count(), 2);

    // A fresh listener with features off never lists them.
    let fresh = TestServer::start(LiveContext {
        capabilities: all_on().capabilities,
        features: CoreFeatures::default(),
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
