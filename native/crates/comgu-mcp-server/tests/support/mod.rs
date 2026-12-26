#![allow(dead_code)]

use comgu_mcp_server::{
    BoxFuture, CoreBackend, CoreTool, DesktopBackend, DesktopTool, DesktopToolCall, LiveContext,
    McpServer, McpServerConfig, RunningServer, ToolCall, ToolOutcome,
};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const CORE: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
pub const DESKTOP: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
pub const GEMINI: &str = "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC";
pub const VERSION: &str = "2026-07-28";

#[derive(Clone, Debug, PartialEq)]
pub struct RecordedCall {
    pub tool: CoreTool,
    pub arguments: Value,
    pub request_id: Option<String>,
}

#[derive(Clone, Default)]
pub struct SyntheticBackend {
    inner: Arc<Mutex<Vec<RecordedCall>>>,
}

impl SyntheticBackend {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn calls(&self) -> Vec<RecordedCall> {
        self.inner.lock().unwrap().clone()
    }

    pub fn call_count(&self) -> usize {
        self.inner.lock().unwrap().len()
    }
}

impl CoreBackend for SyntheticBackend {
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
        let recorded = RecordedCall {
            tool: call.tool,
            arguments: call.arguments.clone(),
            request_id: call.request_id.map(str::to_owned),
        };
        self.inner.lock().unwrap().push(recorded);
        let text = format!(
            "synthetic:{}:{}",
            call.tool.name(),
            call.request_id.unwrap_or("none")
        );
        let outcome = if call
            .arguments
            .get("fail")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            ToolOutcome::error("synthetic failure")
        } else if call
            .arguments
            .get("structured")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            ToolOutcome {
                content: vec![comgu_mcp_server::ToolContent::Text(text)],
                is_error: false,
                structured_content: Some(json!({ "ok": true })),
            }
        } else {
            ToolOutcome::text(text)
        };
        Box::pin(async move { outcome })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordedDesktopCall {
    pub tool: DesktopTool,
    pub arguments: Value,
    pub request_id: Option<String>,
}

#[derive(Clone, Default)]
pub struct SyntheticDesktopBackend {
    inner: Arc<Mutex<Vec<RecordedDesktopCall>>>,
}

impl SyntheticDesktopBackend {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn calls(&self) -> Vec<RecordedDesktopCall> {
        self.inner.lock().unwrap().clone()
    }

    pub fn call_count(&self) -> usize {
        self.inner.lock().unwrap().len()
    }
}

impl DesktopBackend for SyntheticDesktopBackend {
    fn call<'a>(&'a self, call: DesktopToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
        let recorded = RecordedDesktopCall {
            tool: call.tool,
            arguments: call.arguments.clone(),
            request_id: call.request_id.map(str::to_owned),
        };
        self.inner.lock().unwrap().push(recorded);
        let text = format!(
            "synthetic:{}:{}",
            call.tool.name(),
            call.request_id.unwrap_or("none")
        );
        let outcome = if call
            .arguments
            .get("fail")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            ToolOutcome::error("synthetic desktop failure")
        } else {
            ToolOutcome::text(text)
        };
        Box::pin(async move { outcome })
    }
}

pub struct TestServer {
    pub observations: comgu_mcp_server::OwnerObservations,
    pub server: RunningServer,
    pub backend: SyntheticBackend,
    pub desktop_backend: Option<SyntheticDesktopBackend>,
    pub live: Arc<Mutex<LiveContext>>,
}

impl TestServer {
    pub fn start(live: LiveContext) -> Self {
        Self::start_with(live, VERSION.to_owned(), None)
    }

    pub fn start_with(
        live: LiveContext,
        server_version: String,
        body_limit: Option<usize>,
    ) -> Self {
        Self::build(live, server_version, body_limit, None)
    }

    pub fn start_with_desktop(live: LiveContext) -> Self {
        Self::build(
            live,
            VERSION.to_owned(),
            None,
            Some(SyntheticDesktopBackend::new()),
        )
    }

    fn build(
        live: LiveContext,
        server_version: String,
        body_limit: Option<usize>,
        desktop_backend: Option<SyntheticDesktopBackend>,
    ) -> Self {
        let live = Arc::new(Mutex::new(live));
        let live_source = Arc::clone(&live);
        let backend = SyntheticBackend::new();
        let mut config =
            McpServerConfig::new(CORE, DESKTOP, GEMINI, server_version).expect("tokens");
        if let Some(limit) = body_limit {
            config = config.with_body_limit(limit);
        }
        let observations = comgu_mcp_server::OwnerObservations::default();
        let mut server = McpServer::new(
            config,
            move || *live_source.lock().unwrap(),
            backend.clone(),
        )
        .with_owner_observations(observations.clone());
        if let Some(desktop) = &desktop_backend {
            server = server.with_desktop_backend(desktop.clone());
        }
        let server = server.start().expect("server starts");
        Self {
            server,
            backend,
            desktop_backend,
            observations,
            live,
        }
    }

    pub fn port(&self) -> u16 {
        self.server.port()
    }

    pub fn set_live(&self, live: LiveContext) {
        *self.live.lock().unwrap() = live;
    }

    pub fn core_path(&self) -> String {
        format!("/mcp/core/{CORE}")
    }

    pub fn desktop_path(&self) -> String {
        format!("/mcp/desktop/{DESKTOP}")
    }

    pub fn gemini_path(&self) -> String {
        format!("/mcp/gemini/{GEMINI}")
    }

    pub fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port())
    }
}

#[derive(Debug)]
pub struct TestResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl TestResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn media(&self) -> Option<&str> {
        self.header("content-type")
            .map(|value| value.split(';').next().unwrap_or("").trim())
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("json body")
    }

    pub fn sse_json(&self) -> Value {
        let text = self.text();
        let data: Vec<&str> = text
            .lines()
            .filter_map(|line| line.strip_prefix("data:").map(str::trim))
            .collect();
        assert_eq!(data.len(), 1, "one data frame: {text:?}");
        serde_json::from_str(data[0]).expect("sse json")
    }

    pub fn rpc(&self) -> Value {
        if self.media() == Some("text/event-stream") {
            self.sse_json()
        } else {
            self.json()
        }
    }
}

pub fn parse_response(raw: &[u8]) -> TestResponse {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut response = httparse::Response::new(&mut headers);
    let consumed = match response.parse(raw) {
        Ok(httparse::Status::Complete(consumed)) => consumed,
        other => panic!(
            "bad response: {other:?} raw={:?}",
            String::from_utf8_lossy(raw)
        ),
    };
    let status = response.code.expect("status");
    let parsed_headers: Vec<(String, String)> = response
        .headers
        .iter()
        .map(|header| {
            (
                header.name.to_ascii_lowercase(),
                String::from_utf8_lossy(header.value).trim().to_owned(),
            )
        })
        .collect();
    let body = raw[consumed..].to_vec();
    TestResponse {
        status,
        headers: parsed_headers,
        body,
    }
}

pub fn read_one_response(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> TestResponse {
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break position + 4;
        }
        let read = stream.read(&mut chunk).expect("read response head");
        assert!(read > 0, "connection closed before response head");
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head_text = String::from_utf8_lossy(&buffer[..head_end - 4]).into_owned();
    let content_length = head_text
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .expect("content-length");
    while buffer.len() < head_end + content_length {
        let read = stream.read(&mut chunk).expect("read response body");
        assert!(read > 0, "connection closed before response body");
        buffer.extend_from_slice(&chunk[..read]);
    }
    let raw: Vec<u8> = buffer.drain(..head_end + content_length).collect();
    parse_response(&raw)
}

pub fn send_raw(port: u16, bytes: Vec<u8>) -> TestResponse {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut writer = stream.try_clone().unwrap();
    let handle = std::thread::spawn(move || {
        let _ = writer.write_all(&bytes);
        let _ = writer.flush();
        let _ = writer.shutdown(std::net::Shutdown::Write);
    });
    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw);
    let _ = handle.join();
    parse_response(&raw)
}

pub fn build_request(
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    content_length: bool,
) -> Vec<u8> {
    let mut out = format!("{method} {target} HTTP/1.1\r\n");
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    if content_length {
        out.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    out.push_str("\r\n");
    let mut bytes = out.into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

pub fn default_headers(host: &str) -> Vec<(String, String)> {
    vec![
        ("Host".to_owned(), host.to_owned()),
        ("Content-Type".to_owned(), "application/json".to_owned()),
        (
            "Accept".to_owned(),
            "application/json, text/event-stream".to_owned(),
        ),
    ]
}

pub fn post_json(port: u16, host: &str, target: &str, body: &Value) -> TestResponse {
    post_json_headers(port, host, target, body, &[])
}

pub fn post_json_headers(
    port: u16,
    host: &str,
    target: &str,
    body: &Value,
    extra: &[(&str, &str)],
) -> TestResponse {
    let mut headers = default_headers(host);
    for (name, value) in extra {
        headers.push(((*name).to_owned(), (*value).to_owned()));
    }
    let header_refs: Vec<(&str, &str)> = headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let bytes = build_request(
        "POST",
        target,
        &header_refs,
        body.to_string().as_bytes(),
        true,
    );
    send_raw(port, bytes)
}

pub fn post_chunked(port: u16, host: &str, target: &str, chunks: &[&[u8]]) -> TestResponse {
    let headers = default_headers(host);
    let header_refs: Vec<(&str, &str)> = headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let mut out = format!("POST {target} HTTP/1.1\r\n");
    for (name, value) in &header_refs {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("Transfer-Encoding: chunked\r\n\r\n");
    let mut bytes = out.into_bytes();
    for chunk in chunks {
        bytes.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
        bytes.extend_from_slice(chunk);
        bytes.extend_from_slice(b"\r\n");
    }
    bytes.extend_from_slice(b"0\r\n\r\n");
    send_raw(port, bytes)
}

pub fn post_chunked_raw(port: u16, host: &str, target: &str, chunks: &[Vec<u8>]) -> TestResponse {
    let headers = default_headers(host);
    let mut out = format!("POST {target} HTTP/1.1\r\n");
    for (name, value) in &headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("Transfer-Encoding: chunked\r\n\r\n");
    let mut bytes = out.into_bytes();
    for chunk in chunks {
        bytes.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
        bytes.extend_from_slice(chunk);
        bytes.extend_from_slice(b"\r\n");
    }
    bytes.extend_from_slice(b"0\r\n\r\n");
    send_raw(port, bytes)
}

pub fn get(port: u16, host: &str, target: &str) -> TestResponse {
    let target = match target.strip_prefix("http://") {
        Some(rest) => match rest.find('/') {
            Some(index) => &rest[index..],
            None => "/",
        },
        None => target,
    };
    let headers = format!("Host: {host}\r\n");
    let bytes = format!("GET {target} HTTP/1.1\r\n{headers}\r\n").into_bytes();
    send_raw(port, bytes)
}

pub fn initialize_body() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "fixture", "version": "1" }
        }
    })
}

pub fn list_body(modern: bool) -> Value {
    let params = if modern {
        json!({
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": VERSION,
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        })
    } else {
        json!({})
    };
    json!({ "jsonrpc": "2.0", "id": "discover", "method": "tools/list", "params": params })
}

pub fn call_body(id: Value, name: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments }
    })
}

pub fn modern_call_body(id: Value, name: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": name,
            "arguments": arguments,
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": VERSION,
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    })
}

pub fn tool_names(response: &TestResponse) -> Vec<String> {
    response.rpc()["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

pub fn read_only_live() -> LiveContext {
    LiveContext {
        capabilities: comgu_mcp_server::EffectiveCapabilities {
            browse: true,
            search: true,
            read: true,
            metadata: true,
            ..Default::default()
        },
    }
}

pub fn all_on_live() -> LiveContext {
    LiveContext {
        capabilities: comgu_mcp_server::EffectiveCapabilities {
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
        },
    }
}
