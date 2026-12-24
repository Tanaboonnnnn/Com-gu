#![allow(dead_code)]

use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

pub struct Scratch {
    pub path: PathBuf,
}

impl Scratch {
    pub fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = match std::env::var_os("COMGU_TEST_TMP") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => {
                #[cfg(target_os = "macos")]
                {
                    PathBuf::from("/tmp")
                }
                #[cfg(not(target_os = "macos"))]
                {
                    std::env::temp_dir()
                }
            }
        };
        fs::create_dir_all(&base).unwrap();
        #[cfg(unix)]
        let base = base.canonicalize().unwrap();
        let path = base.join(format!(
            "cgr-{label}-{}-{}",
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

    pub fn profile(&self) -> PathBuf {
        let path = self.path.join("comgu5");
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder.create(&path).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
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

pub fn post_json(port: u16, target: &str, body: &Value) -> TestResponse {
    let host = format!("127.0.0.1:{port}");
    let body = body.to_string();
    let request = format!(
        "POST {target} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    send_raw(port, request.into_bytes())
}

pub fn send_raw(port: u16, bytes: Vec<u8>) -> TestResponse {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    stream.write_all(&bytes).unwrap();
    stream.flush().unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    parse_response(&raw)
}

fn parse_response(raw: &[u8]) -> TestResponse {
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("response head");
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut lines = head.split("\r\n");
    let status_line = lines.next().expect("status line");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .expect("status code")
        .parse()
        .expect("numeric status");
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        })
        .collect();
    TestResponse {
        status,
        headers,
        body: raw[split + 4..].to_vec(),
    }
}

pub fn list_body(modern: bool) -> Value {
    let params = if modern {
        json!({
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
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

pub fn tool_names(response: &TestResponse) -> Vec<String> {
    response.rpc()["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

pub fn url_path(url: &str, port: u16) -> &str {
    url.strip_prefix(&format!("http://127.0.0.1:{port}"))
        .expect("loopback url")
}
