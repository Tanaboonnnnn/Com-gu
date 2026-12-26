#![allow(dead_code)]

use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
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

pub fn mock_tunnel_client_name() -> &'static str {
    if cfg!(windows) {
        "mock-tunnel-client.exe"
    } else {
        "mock-tunnel-client"
    }
}

/// Locate the `mock-tunnel-client` binary built by `comgu-provider-mocks`.
///
/// Cargo's artifact layout differs across toolchains: older cargo places test
/// binaries in `target/<profile>/deps/` and bins in `target/<profile>/`, while
/// newer cargo uses per-unit directories under
/// `target/<profile>/build/<crate>/<hash>/`. Walk up from the test executable
/// and accept the first matching layout.
pub fn find_mock_tunnel_client(exe: &Path) -> Result<PathBuf, Vec<PathBuf>> {
    let name = mock_tunnel_client_name();
    let mut searched = Vec::new();
    for dir in exe.ancestors().skip(1) {
        let direct = dir.join(name);
        if direct.is_file() {
            return Ok(direct);
        }
        searched.push(direct);
        let deps = dir.join("deps").join(name);
        if deps.is_file() {
            return Ok(deps);
        }
        searched.push(deps);
        let build = dir.join("build").join("comgu-provider-mocks");
        let mut hashes: Vec<PathBuf> = match fs::read_dir(&build) {
            Ok(entries) => entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| path.is_dir())
                .collect(),
            Err(_) => Vec::new(),
        };
        hashes.sort();
        if hashes.is_empty() {
            searched.push(build.join("*").join("out").join(name));
            searched.push(build.join("*").join(name));
        }
        for hash in hashes {
            for candidate in [
                hash.join("out").join(name),
                hash.join(name),
                hash.join("deps").join(name),
            ] {
                if candidate.is_file() {
                    return Ok(candidate);
                }
                searched.push(candidate);
            }
        }
    }
    Err(searched)
}

pub fn mock_tunnel_client_binary() -> PathBuf {
    // Cargo may hard-link its build output. Exercise the same ordinary,
    // non-shared file that a user chooses rather than granting a test bypass.
    thread_local! {
        static HELPER: (Scratch, PathBuf) = {
            let dir = Scratch::new("isolated-openai-helper");
            let to = dir.path.join(mock_tunnel_client_name());
            fs::copy(built_mock_tunnel_client_binary(), &to).unwrap();
            #[cfg(unix)] {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&to, fs::Permissions::from_mode(0o700)).unwrap();
            }
            // Windows TEMP paths may contain a DOS 8.3 alias. Native owner
            // setup saves the canonical local drive path, and retained helper
            // validation properly rejects changed paths/aliases. Give the
            // fixture that same canonical identity rather than weakening the
            // check or accepting a UNC target.
            #[cfg(windows)]
            let to = {
                let canonical = fs::canonicalize(to).unwrap();
                let text = canonical.to_str().unwrap();
                let local = text.strip_prefix(r"\\?\").expect("local canonical path");
                assert!(local.as_bytes().get(1) == Some(&b':'));
                PathBuf::from(local)
            };
            (dir, to)
        };
    }
    HELPER.with(|entry| entry.1.clone())
}

pub fn built_mock_tunnel_client_binary() -> PathBuf {
    if let Ok(path) = std::env::var("COMGU_MOCK_TUNNEL_CLIENT") {
        return PathBuf::from(path);
    }
    let exe = std::env::current_exe().unwrap();
    match find_mock_tunnel_client(&exe) {
        Ok(path) => path,
        Err(searched) => {
            let searched = searched
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            panic!(
                "mock-tunnel-client binary missing; searched: {searched}; build comgu-provider-mocks first"
            );
        }
    }
}
