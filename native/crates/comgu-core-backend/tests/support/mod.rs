#![allow(dead_code)]

use comgu_mcp_server::{
    CoreBackend, EffectiveCapabilities, LiveContext, McpServer, McpServerConfig, RunningServer,
};
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const CORE: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
pub const DESKTOP: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
pub const GEMINI: &str = "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC";
pub const VERSION: &str = "2026-07-28";
pub const SERVER_VERSION: &str = "5.0.0-dev.0";

pub struct Scratch {
    pub path: PathBuf,
}

impl Scratch {
    pub fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = match std::env::var_os("COMGU_TEST_TMP") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => std::env::temp_dir(),
        };
        fs::create_dir_all(&base).unwrap();
        let path = base.join(format!(
            "comgu-core-backend-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self { path }
    }

    pub fn dir(&self, rel: &str) -> PathBuf {
        let path = self.path.join(rel);
        fs::create_dir_all(&path).unwrap();
        path
    }

    pub fn file(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, bytes).unwrap();
        path
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.path.join(rel)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub struct TempProfile(pub PathBuf);

impl TempProfile {
    pub fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = match std::env::var_os("COMGU_TEST_TMP") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => std::env::temp_dir(),
        };
        fs::create_dir_all(&base).unwrap();
        #[cfg(unix)]
        let base = base.canonicalize().unwrap();
        let path = base.join(format!(
            "comgu-core-backend-profile-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder.create(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempProfile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn native(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub fn assert_no_physical_leak(text: &str, root: &Path) {
    let raw = root.to_string_lossy().into_owned();
    assert!(
        !text.contains(&raw),
        "response leaked physical root {raw:?}: {text}"
    );
    if let Ok(canonical) = fs::canonicalize(root) {
        let canonical = canonical.to_string_lossy().into_owned();
        assert!(
            !text.contains(&canonical),
            "response leaked canonical root {canonical:?}: {text}"
        );
        let stripped = canonical.strip_prefix(r"\\?\").unwrap_or(&canonical);
        assert!(
            !text.contains(stripped),
            "response leaked canonical root {stripped:?}: {text}"
        );
    }
}

pub struct TestServer {
    pub server: RunningServer,
    pub live: Arc<Mutex<LiveContext>>,
}

impl TestServer {
    pub fn start(backend: impl CoreBackend, live: LiveContext) -> Self {
        let live = Arc::new(Mutex::new(live));
        let live_source = Arc::clone(&live);
        let config = McpServerConfig::new(CORE, DESKTOP, GEMINI, SERVER_VERSION).expect("tokens");
        let server = McpServer::new(config, move || *live_source.lock().unwrap(), backend)
            .start()
            .expect("server starts");
        Self { server, live }
    }

    pub fn port(&self) -> u16 {
        self.server.port()
    }

    pub fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port())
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

    pub fn set_live(&self, live: LiveContext) {
        *self.live.lock().unwrap() = live;
    }

    pub fn post(&self, target: &str, body: &Value) -> TestResponse {
        post_json(self.port(), &self.host(), target, body)
    }

    pub fn post_headers(&self, target: &str, body: &Value, extra: &[(&str, &str)]) -> TestResponse {
        post_json_headers(self.port(), &self.host(), target, body, extra)
    }

    pub fn initialize(&self) -> TestResponse {
        self.post(&self.core_path(), &initialize_body())
    }

    pub fn list(&self, modern: bool) -> TestResponse {
        self.post(&self.core_path(), &list_body(modern))
    }

    pub fn call(&self, id: Value, name: &str, arguments: Value) -> TestResponse {
        self.post(&self.core_path(), &call_body(id, name, arguments))
    }

    pub fn modern_call(&self, id: Value, name: &str, arguments: Value) -> TestResponse {
        self.post_headers(
            &self.core_path(),
            &modern_call_body(id, name, arguments),
            &[
                ("Mcp-Protocol-Version", VERSION),
                ("Mcp-Method", "tools/call"),
                ("Mcp-Name", name),
            ],
        )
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

pub fn build_request(method: &str, target: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut out = format!("{method} {target} HTTP/1.1\r\n");
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str(&format!("Content-Length: {}\r\n", body.len()));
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
    let bytes = build_request("POST", target, &header_refs, body.to_string().as_bytes());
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
    let bytes = format!("GET {target} HTTP/1.1\r\nHost: {host}\r\n\r\n").into_bytes();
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

pub fn read_browse_live() -> LiveContext {
    LiveContext {
        capabilities: EffectiveCapabilities {
            browse: true,
            search: true,
            read: true,
            metadata: true,
            ..Default::default()
        },
    }
}

pub fn metadata_only_live() -> LiveContext {
    LiveContext {
        capabilities: EffectiveCapabilities {
            metadata: true,
            ..Default::default()
        },
    }
}

pub fn tiny_png() -> Vec<u8> {
    vec![
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x04, 0x00, 0x00, 0x00, 0xb5,
        0x1c, 0x0c, 0x02, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0x64,
        0xf8, 0x0f, 0x00, 0x01, 0x05, 0x01, 0x01, 0x27, 0x18, 0xe3, 0x66, 0x00, 0x00, 0x00, 0x00,
        0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ]
}

pub fn tiny_png_base64() -> &'static str {
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
}

pub fn mutation_live() -> LiveContext {
    LiveContext {
        capabilities: EffectiveCapabilities {
            create: true,
            edit: true,
            move_file: true,
            delete_file: true,
            ..Default::default()
        },
    }
}

pub fn all_on_live() -> LiveContext {
    LiveContext {
        capabilities: EffectiveCapabilities {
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
