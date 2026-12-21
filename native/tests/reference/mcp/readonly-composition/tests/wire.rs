#![forbid(unsafe_code)]
#[path = "support/fixture.rs"]
mod fixture;
use comgu_mcp_discovery_cache::EffectiveCapabilities as Caps;
use fixture::{BODY_LIMIT, CORE, DESKTOP, Harness};
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::time::Duration;
const PIN: &str = include_str!("../pinned-wire.json");
const HOST: &str = "127.0.0.1:49152";
const VERSION: &str = "2026-07-28";

fn endpoint(role: &str, token: &[u8]) -> String {
    format!("/mcp/{role}/{}", std::str::from_utf8(token).unwrap())
}
fn initialize() -> Value {
    json!({"jsonrpc":"2.0","id":7,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}
    }})
}
fn list(modern: bool) -> Value {
    let params = if modern {
        json!({"_meta":{"io.modelcontextprotocol/protocolVersion":VERSION,"io.modelcontextprotocol/clientCapabilities":{}}})
    } else {
        json!({})
    };
    json!({"jsonrpc":"2.0","id":"discover","method":"tools/list","params":params})
}
fn request(host: &str, path: &str, body: &Value, extra: &str) -> Vec<u8> {
    let body = body.to_string();
    format!("POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n{extra}\r\n{body}",body.len()).into_bytes()
}
fn cases(host: &str) -> Vec<(&'static str, Vec<u8>)> {
    let core = endpoint("core", CORE);
    let desktop = endpoint("desktop", DESKTOP);
    let mirrors = "Mcp-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/list\r\n";
    vec![
        ("coreInitialize", request(host, &core, &initialize(), "")),
        (
            "desktopInitialize",
            request(host, &desktop, &initialize(), ""),
        ),
        ("coreLegacyList", request(host, &core, &list(false), "")),
        (
            "desktopLegacyList",
            request(host, &desktop, &list(false), ""),
        ),
        ("coreModernList", request(host, &core, &list(true), mirrors)),
        (
            "desktopModernList",
            request(host, &desktop, &list(true), mirrors),
        ),
    ]
}
fn split(raw: &[u8]) -> (u16, String, bool, &str) {
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut res = httparse::Response::new(&mut headers);
    let start = res.parse(raw).unwrap().unwrap();
    let header = |name: &str| {
        res.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| std::str::from_utf8(h.value).unwrap())
    };
    let body = std::str::from_utf8(&raw[start..]).unwrap();
    assert_eq!(
        header("content-length").unwrap().parse::<usize>().unwrap(),
        body.len()
    );
    (
        res.code.unwrap(),
        header("content-type")
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned(),
        header("mcp-session-id").is_some(),
        body,
    )
}
fn success_projection(raw: &[u8], init: bool) -> Value {
    let (status, media, session, body) = split(raw);
    let lines: Vec<_> = body.lines().collect();
    let data: Vec<_> = lines
        .iter()
        .filter_map(|line| line.strip_prefix("data:").map(str::trim))
        .collect();
    let events: Vec<_> = lines
        .iter()
        .filter_map(|line| line.strip_prefix("event:").map(str::trim))
        .collect();
    let d: Value = serde_json::from_str(if media == "text/event-stream" {
        data.last().expect("one data frame")
    } else {
        body
    })
    .unwrap();
    let result = &d["result"];
    let projected = if init {
        json!({"protocolVersion":result["protocolVersion"],"serverInfo":result["serverInfo"],
            "capabilities":result["capabilities"],"hasInstructions":result["instructions"].as_str().is_some_and(|s|!s.is_empty())})
    } else {
        let meta = result.get("_meta").and_then(Value::as_object);
        let mut hints = result.as_object().unwrap().clone();
        hints.remove("tools");
        hints.remove("_meta");
        let mut p = json!({"tools":result["tools"],"metaShape":meta.map(|obj|obj.keys().collect::<Vec<_>>()).unwrap_or_default(),"hints":hints});
        if let Some(server) = meta.and_then(|m| m.get("io.modelcontextprotocol/serverInfo")) {
            p["metaServerInfo"] = json!({"name":server["name"],"version":server["version"]});
        }
        p
    };
    json!({"status":status,"media":media,"frameCount":data.len(),"frameEvents":events,
      "hasEventId":lines.iter().any(|line|line.starts_with("id:")),"hasMcpSessionId":session,"jsonrpc":d["jsonrpc"],"id":d["id"],"projected":projected})
}
fn against_pinned(raw: &[u8], key: &str) {
    let pin: Value = serde_json::from_str(PIN).unwrap();
    assert_eq!(
        success_projection(raw, key.ends_with("Initialize")),
        pin[key],
        "{key}"
    );
}

struct ShortRead<'a>(&'a [u8]);
impl Read for ShortRead<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = out.len().min(self.0.len()).min(3);
        let (render, rest) = self.0.split_at(n);
        self.0 = rest;
        out[..n].copy_from_slice(render);
        Ok(n)
    }
}
struct ShortWrite(Vec<u8>);
impl Write for ShortWrite {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = bytes.len().min(4);
        self.0.extend_from_slice(&bytes[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn six_read_only_successes_match_pinned_shapes_under_fragmented_io() {
    let mut harness = Harness::new();
    for (key, bytes) in cases(HOST) {
        let mut response = ShortWrite(Vec::new());
        harness
            .serve_one(ShortRead(&bytes), &mut response, HOST)
            .unwrap();
        against_pinned(&response.0, key);
    }
}

#[test]
fn real_ipv4_loopback_uses_streams_and_matches_pinned_transport() {
    // Test-only listener and one explicitly local, synthetic client. No daemon
    // or API exists outside this test. Connect before accept, then threads only
    // for handling the established pair; bounded timeouts prevent hanging.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("loopback available");
    let address = listener.local_addr().unwrap();
    let host = address.to_string();
    let mut harness = Harness::new();
    for (key, bytes) in cases(&host) {
        let mut client = TcpStream::connect_timeout(&address, Duration::from_secs(3)).unwrap();
        let (mut server, peer) = listener.accept().unwrap();
        assert!(peer.ip().is_loopback());
        for socket in [&client, &server] {
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(3)))
                .unwrap();
        }
        let mut reader = server.try_clone().unwrap();
        std::thread::scope(|thread| {
            let server_host = &host;
            let h = &mut harness;
            let worker = thread.spawn(move || h.serve_one(&mut reader, &mut server, server_host));
            client.write_all(&bytes).unwrap();
            let mut wire = Vec::new();
            std::io::Read::by_ref(&mut client)
                .take(1024 * 1024)
                .read_to_end(&mut wire)
                .unwrap();
            worker.join().unwrap().unwrap();
            against_pinned(&wire, key);
        });
    }
}

fn round(harness: &mut Harness, bytes: &[u8]) -> Vec<u8> {
    let mut response = Vec::new();
    harness.serve_one(bytes, &mut response, HOST).unwrap();
    response
}

#[test]
fn wrong_surface_fixture_token_and_unserved_metadata_do_not_seed_cache() {
    let mut harness = Harness::new();
    let wrong = endpoint("core", DESKTOP);
    let reply = round(&mut harness, &request(HOST, &wrong, &list(false), ""));
    assert_eq!(split(&reply).0, 404);
    let meta = format!(
        "/.well-known/oauth-protected-resource{}",
        endpoint("core", CORE)
    );
    let reply = round(&mut harness, &request(HOST, &meta, &list(false), ""));
    assert_eq!(split(&reply).0, 404);
    // If any rejected request seeded the read cache while fixture caps were on,
    // its remembered tools would still appear after all current caps are off.
    harness.caps = Caps::default();
    let reply = round(
        &mut harness,
        &request(HOST, &endpoint("core", CORE), &list(false), ""),
    );
    assert_eq!(
        success_projection(&reply, false)["projected"]["tools"],
        json!([])
    );
}

#[test]
fn mismatched_headers_and_oversized_or_ambiguous_frames_fail_in_test_harness() {
    let mut harness = Harness::new();
    let core = endpoint("core", CORE);
    let mismatched = request(
        HOST,
        &core,
        &list(true),
        "Mcp-Protocol-Version: 2026-07-28\r\nMcp-Method: ping\r\n",
    );
    let response = round(&mut harness, &mismatched);
    let (status, _, _, body) = split(&response);
    assert_eq!(status, 400);
    assert_eq!(
        serde_json::from_str::<Value>(body).unwrap()["error"]["code"],
        -32020
    );
    let oversized = format!(
        "POST {core} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\n\r\n",
        BODY_LIMIT + 1
    );
    assert_eq!(split(&round(&mut harness, oversized.as_bytes())).0, 413);
    let ambiguous = request(HOST, &core, &list(false), "Content-Length: 3\r\n");
    assert_eq!(split(&round(&mut harness, &ambiguous)).0, 400);
    let ambiguous = request(HOST, &core, &list(false), "Transfer-Encoding: chunked\r\n");
    assert_eq!(split(&round(&mut harness, &ambiguous)).0, 400);
}

#[test]
fn admitted_first_list_and_raw_query_still_use_the_read_only_fixture() {
    let mut harness = Harness::new();
    let with_query = format!("{}?synthetic=1", endpoint("core", CORE));
    let reply = round(&mut harness, &request(HOST, &with_query, &list(false), ""));
    against_pinned(&reply, "coreLegacyList");
    let irrelevant = json!({"jsonrpc":"2.0","id":7,"method":"fixture/not-supported","params":{}});
    let denied = round(&mut harness, &request(HOST, &with_query, &irrelevant, ""));
    assert_eq!(split(&denied).0, 400);
}
