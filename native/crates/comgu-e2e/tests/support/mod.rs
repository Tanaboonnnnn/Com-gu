#![allow(dead_code)]

use comgu_core_backend::NativeCoreBackend;
use comgu_exec::{ExecConfig, ExecJobRecorder, ExecManager};
use comgu_files::ApprovedRoots;
use comgu_jobs::{HandlerRegistry, JobRecord, JobRuntime, JobState, Mode, RuntimeConfig};
use comgu_mcp_server::{
    CoreBackend, EffectiveCapabilities, LiveContext, McpServer, McpServerConfig, RunningServer,
};
use comgu_terminal::OwnerProof;
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const CORE: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
pub const DESKTOP: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
pub const GEMINI: &str = "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC";
pub const VERSION: &str = "2026-07-28";
pub const SERVER_VERSION: &str = "5.0.0-dev.0";
pub const FIXED_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

pub fn fixture_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_comgu-e2e-fixture"))
}

pub fn fixture_in(root: &Path) -> PathBuf {
    let source = fixture_binary();
    let target = root.join(source.file_name().expect("fixture binary name"));
    if !target.exists() {
        fs::copy(&source, &target).expect("copy fixture binary into approved root");
    }
    target
}

pub fn core_helper_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_comgu-e2e-core"))
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn test_tmp_base() -> PathBuf {
    match std::env::var_os("COMGU_TEST_TMP") {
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
    }
}

pub struct Scratch {
    pub path: PathBuf,
}

impl Scratch {
    pub fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = test_tmp_base();
        fs::create_dir_all(&base).unwrap();
        #[cfg(unix)]
        let base = base.canonicalize().unwrap();
        let path = base.join(format!(
            "comgu-e2e-{label}-{}-{}",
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

    pub fn private_dir(&self, rel: &str) -> PathBuf {
        let path = self.path.join(rel);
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
        let base = test_tmp_base();
        fs::create_dir_all(&base).unwrap();
        #[cfg(unix)]
        let base = base.canonicalize().unwrap();
        let path = base.join(format!(
            "comgu-e2e-profile-{label}-{}-{}",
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

pub struct Stack {
    pub runtime: Arc<JobRuntime>,
    pub recorder: Arc<ExecJobRecorder>,
    pub exec: Arc<ExecManager>,
    pub backend: NativeCoreBackend,
}

pub fn build_stack(roots: Arc<ApprovedRoots>, profile: &Path, exec_config: ExecConfig) -> Stack {
    let recorder = Arc::new(ExecJobRecorder::new());
    let mut handlers = HandlerRegistry::new();
    recorder.register(&mut handlers).unwrap();
    let (runtime, report) = JobRuntime::open(
        profile,
        Mode::CreateNew,
        RuntimeConfig::new(2).with_poll_interval_ms(10),
        handlers,
    )
    .expect("job runtime opens");
    assert!(report.is_empty());
    let runtime = Arc::new(runtime);
    let exec = Arc::new(
        ExecManager::from_owner_proof(Arc::clone(&roots), OwnerProof::fixture(), exec_config)
            .expect("exec manager")
            .with_jobs(Arc::clone(&runtime), Arc::clone(&recorder)),
    );
    let backend = NativeCoreBackend::new(Arc::clone(&roots))
        .with_jobs(Arc::clone(&runtime))
        .with_exec(Arc::clone(&exec));
    Stack {
        runtime,
        recorder,
        exec,
        backend,
    }
}

pub struct E2eFixture {
    pub scratch: Scratch,
    pub root: PathBuf,
    pub fixture_bin: PathBuf,
    pub profile: TempProfile,
    pub roots: Arc<ApprovedRoots>,
    pub runtime: Arc<JobRuntime>,
    pub recorder: Arc<ExecJobRecorder>,
    pub exec: Arc<ExecManager>,
    pub backend: NativeCoreBackend,
}

impl E2eFixture {
    pub fn new(label: &str) -> Self {
        let scratch = Scratch::new(label);
        let root = scratch.dir("project");
        scratch.dir("project/sub");
        scratch.dir("project/empty");
        scratch.file("project/a.txt", b"alpha\nbeta\ngamma\n");
        scratch.file("project/sub/b.txt", b"nested\n");
        scratch.file("project/pic.png", &tiny_png());
        scratch.file("project/old.txt", b"old\n");
        let profile = TempProfile::new(label);
        let roots = Arc::new(ApprovedRoots::new());
        roots.add_root("project", &root).unwrap();
        let fixture_bin = fixture_in(&root);
        let stack = build_stack(Arc::clone(&roots), &profile.0, ExecConfig::default());
        Self {
            scratch,
            root,
            fixture_bin,
            profile,
            roots,
            runtime: stack.runtime,
            recorder: stack.recorder,
            exec: stack.exec,
            backend: stack.backend,
        }
    }

    pub fn shutdown(&self) {
        self.exec.shutdown();
        self.runtime.shutdown();
    }
}

impl Drop for E2eFixture {
    fn drop(&mut self) {
        self.exec.shutdown();
        self.runtime.shutdown();
    }
}

pub fn control_token(profile: &Path) -> comgu_local_control::token::ControlToken {
    #[cfg(unix)]
    {
        comgu_local_control::token::ensure_token(profile).expect("control token")
    }
    #[cfg(windows)]
    {
        let path = profile.join(comgu_local_control::token::TOKEN_NAME);
        if !path.exists() {
            fs::write(&path, format!("{FIXED_TOKEN}\n")).unwrap();
        }
        comgu_local_control::token::read_token(profile).expect("control token")
    }
}

pub fn assert_no_job_sidecars(profile: &Path) {
    for suffix in ["-journal", "-wal", "-shm"] {
        let sidecar = profile.join(format!("v5-jobs.sqlite3{suffix}"));
        assert!(
            !sidecar.exists(),
            "leaked SQLite sidecar: {}",
            sidecar.display()
        );
    }
}

pub fn list_tree(root: &Path) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap())
            .collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let rel = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push(rel);
            if entry.file_type().unwrap().is_dir() {
                walk(base, &path, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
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

pub fn line(text: &str) -> String {
    if cfg!(windows) {
        format!("{text}\r")
    } else {
        format!("{text}\n")
    }
}

pub fn command(program: &Path, args: &str) -> String {
    let quoted = format!("\"{}\"", program.display());
    let invocation = if cfg!(windows) {
        format!("& {quoted}")
    } else {
        quoted
    };
    let base = if args.is_empty() {
        invocation
    } else {
        format!("{invocation} {args}")
    };
    if cfg!(windows) {
        format!("{base}; exit $LASTEXITCODE")
    } else {
        base
    }
}

pub fn result_text(rpc: &Value) -> &str {
    rpc["result"]["content"][0]["text"]
        .as_str()
        .expect("text content")
}

pub fn parse_marker(output: &str, prefix: &str) -> Option<u32> {
    let index = output.find(prefix)?;
    let rest = &output[index + prefix.len()..];
    let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}

#[cfg(unix)]
pub fn process_alive(pid: u32) -> bool {
    let output = match std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
    {
        Ok(output) => output,
        Err(_) => return false,
    };
    if !output.status.success() {
        return false;
    }
    let stat = String::from_utf8_lossy(&output.stdout);
    let stat = stat.trim();
    !stat.is_empty() && !stat.starts_with('Z')
}

#[cfg(windows)]
pub fn process_alive(pid: u32) -> bool {
    let output = match std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
    {
        Ok(output) => output,
        Err(_) => return false,
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let needle = format!("\"{pid}\"");
    text.lines().any(|line| {
        line.split(',')
            .nth(1)
            .is_some_and(|field| field.trim() == needle)
    })
}

#[cfg(unix)]
pub fn kill_process(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(windows)]
pub fn kill_process(pid: u32) -> bool {
    std::process::Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

pub fn wait_until_dead(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if !process_alive(pid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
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
        .set_read_timeout(Some(Duration::from_secs(30)))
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

pub fn search_without_command_live() -> LiveContext {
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
            command: false,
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

pub fn wait_for_job(
    backend: &NativeCoreBackend,
    predicate: impl Fn(&JobRecord) -> bool,
) -> JobRecord {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(jobs) = backend.list_jobs(50)
            && let Some(job) = jobs.into_iter().find(|job| predicate(job))
        {
            return job;
        }
        assert!(
            Instant::now() < deadline,
            "job did not reach the expected state"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn wait_for_exec_job(backend: &NativeCoreBackend, needle: &str, state: JobState) -> JobRecord {
    wait_for_job(backend, |job| {
        job.kind == "exec_command"
            && job.state == state
            && String::from_utf8_lossy(&job.payload).contains(needle)
    })
}

pub fn poll_output_until(
    server: &TestServer,
    session_id: i64,
    initial: &str,
    timeout: Duration,
    mut ready: impl FnMut(&str) -> bool,
) -> String {
    let deadline = Instant::now() + timeout;
    let mut collected = initial.to_owned();
    while !ready(&collected) {
        assert!(
            Instant::now() < deadline,
            "output did not reach the expected state: {collected:?}"
        );
        let poll = server.call(
            json!(0),
            "write_stdin",
            json!({ "session_id": session_id, "yield_time_ms": 5000 }),
        );
        let rpc = poll.sse_json();
        assert!(rpc["result"].get("isError").is_none(), "{rpc}");
        collected.push_str(
            rpc["result"]["structuredContent"]["output"]
                .as_str()
                .unwrap_or(""),
        );
    }
    collected
}

pub fn poll_output(server: &TestServer, session_id: i64, initial: &str, needle: &str) -> String {
    poll_output_until(
        server,
        session_id,
        initial,
        Duration::from_secs(20),
        |text| text.contains(needle),
    )
}

pub fn wait_for_session_exit(server: &TestServer, session_id: i64) -> Value {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let poll = server.call(
            json!(0),
            "write_stdin",
            json!({ "session_id": session_id, "yield_time_ms": 5000 }),
        );
        let rpc = poll.sse_json();
        assert!(rpc["result"].get("isError").is_none(), "{rpc}");
        if rpc["result"]["structuredContent"]
            .get("session_id")
            .is_none()
        {
            return rpc;
        }
        assert!(Instant::now() < deadline, "session did not exit: {rpc}");
    }
}

pub fn wait_for_status(
    server: &TestServer,
    session_id: i64,
    status_handle: &str,
    expected: &str,
) -> Value {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let status = server.call(
            json!(0),
            "write_stdin",
            json!({
                "session_id": session_id,
                "mode": "status",
                "status_handle": status_handle,
            }),
        );
        let rpc = status.sse_json();
        assert!(rpc["result"].get("isError").is_none(), "{rpc}");
        if rpc["result"]["structuredContent"]["command_status"] == expected {
            return rpc;
        }
        assert!(
            Instant::now() < deadline,
            "status did not become {expected}: {rpc}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
