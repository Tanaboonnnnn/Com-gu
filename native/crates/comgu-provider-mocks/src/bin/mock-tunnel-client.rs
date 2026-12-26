//! Mock `tunnel-client` child process for lifecycle tests.
//!
//! Speaks the same argv and environment as the real OpenAI tunnel launch
//! plan, writes its loopback health URL file, serves `/readyz`, `/metrics`
//! and `/api/status`, prints realistic JSON log lines and exits on request
//! (`POST /__mock/exit`, `POST /__mock/crash`) or when killed.
#![deny(unsafe_code)]

use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use comgu_provider_mocks::http::{self, Request, Response};
use comgu_provider_mocks::now_ms;

const VERSION: &str = "0.1.0-mock";

struct HealthState {
    ready: bool,
    status_json: String,
    metrics_text: String,
}

fn main() {
    std::process::exit(run());
}

#[cfg(windows)]
#[allow(unsafe_code)] // one read-only current-process HWND observation in the test mock
fn observe_console_window() -> i32 {
    use windows_sys::Win32::{
        System::Console::GetConsoleWindow, UI::WindowsAndMessaging::IsWindowVisible,
    };
    // GetConsoleWindow is documented to return null when the process has no
    // associated console, and a message-only HWND in pseudoconsole sessions.
    // SAFETY: parameterless query for this process' existing console window.
    let console = unsafe { GetConsoleWindow() };
    if console.is_null() {
        return 0;
    }
    // SAFETY: only inspect the OS-returned HWND; no pointer dereference, window
    // mutation, handle ownership transfer, or external account is involved.
    if unsafe { IsWindowVisible(console) } != 0 {
        23 // local console window visible
    } else {
        17 // associated console, but no visible window (e.g. ConPTY)
    }
}

fn run() -> i32 {
    // CI-only child probe. A console device can be opened in a headless
    // console as well; its presence does not prove a user-visible window.
    #[cfg(windows)]
    if std::env::var_os("COMGU_MOCK_PROBE_CONSOLE").is_some() {
        return observe_console_window();
    }

    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) != Some("run") {
        println!(
            "{}",
            json_line(
                "ERROR",
                "invalid arguments",
                Some("expected: run --control-plane.tunnel-id ...")
            )
        );
        return 2;
    }
    let mut tunnel_id = None;
    let mut health_addr = None;
    let mut health_url_file = None;
    let mut index = 2;
    while index < args.len() {
        match args[index].as_str() {
            "--control-plane.tunnel-id" => {
                tunnel_id = args.get(index + 1).cloned();
                index += 2;
            }
            "--health.listen-addr" => {
                health_addr = args.get(index + 1).cloned();
                index += 2;
            }
            "--health.url-file" => {
                health_url_file = args.get(index + 1).cloned();
                index += 2;
            }
            "--log.format" | "--log.level" => {
                index += 2;
            }
            _ => {
                index += 1;
            }
        }
    }
    let Some(tunnel_id) = tunnel_id else {
        println!("{}", json_line("ERROR", "missing tunnel id", None));
        return 2;
    };
    if !valid_tunnel_id(&tunnel_id) {
        println!(
            "{}",
            json_line(
                "ERROR",
                "invalid tunnel id",
                Some("tunnel id must look like tunnel_ followed by 32 hex characters")
            )
        );
        return 2;
    }
    let Some(health_addr) = health_addr else {
        println!("{}", json_line("ERROR", "missing health listen addr", None));
        return 2;
    };
    let Some(health_url_file) = health_url_file else {
        println!("{}", json_line("ERROR", "missing health url file", None));
        return 2;
    };
    let api_key = std::env::var("CONTROL_PLANE_API_KEY").unwrap_or_default();
    if api_key.is_empty() {
        println!(
            "{}",
            json_line(
                "ERROR",
                "invalid_api_key",
                Some("401 Unauthorized: missing CONTROL_PLANE_API_KEY")
            )
        );
        return 2;
    }
    let mcp_server_url = std::env::var("MCP_SERVER_URL").unwrap_or_default();
    if !valid_mcp_server_url(&mcp_server_url) {
        println!(
            "{}",
            json_line(
                "ERROR",
                "invalid MCP_SERVER_URL",
                Some("expected url=http://127.0.0.1:<port>/<path>,channel=main")
            )
        );
        return 2;
    }
    let control_url = std::env::var("COMGU_MOCK_CONTROL_URL")
        .ok()
        .filter(|value| !value.is_empty());
    if let Some(url) = &control_url {
        if !valid_loopback_base(url) {
            println!(
                "{}",
                json_line(
                    "ERROR",
                    "invalid mock control url",
                    Some("control url must be loopback http")
                )
            );
            return 2;
        }
    }
    // Optional test-fixture rendezvous, before *any* listener, health file
    // or control-plane registration exists. Unlike a sleep in the test,
    // this keeps a new generation from advancing while Windows probes the
    // previous closed socket. This binary is only the provider mock.
    if !wait_for_health_start_gate() {
        println!(
            "{}",
            json_line("ERROR", "mock health start gate failed", None)
        );
        return 2;
    }
    let listener = match TcpListener::bind(&health_addr) {
        Ok(listener) => listener,
        Err(_) => {
            println!(
                "{}",
                json_line("ERROR", "health listener bind failed", None)
            );
            return 2;
        }
    };
    let local_addr = match listener.local_addr() {
        Ok(addr) => addr,
        Err(_) => return 2,
    };
    let health_base = format!("http://127.0.0.1:{}", local_addr.port());
    if write_url_file(&health_url_file, &health_base).is_err() {
        println!(
            "{}",
            json_line("ERROR", "health url file write failed", None)
        );
        return 2;
    }
    let state = Arc::new(Mutex::new(HealthState {
        ready: true,
        status_json: default_status_json(),
        metrics_text: metrics_text(0, 0, 0),
    }));
    let exit = Arc::new(AtomicBool::new(false));
    let crash = Arc::new(AtomicBool::new(false));
    let health_thread = {
        let state = Arc::clone(&state);
        let exit = Arc::clone(&exit);
        let crash = Arc::clone(&crash);
        thread::spawn(move || serve_health(listener, state, exit, crash))
    };
    println!("{}", json_line("INFO", "tunnel client starting", None));
    let harpoon = serde_json::json!({
        "level": "WARN",
        "msg": "harpoon host auto-registration failed",
        "inclusion_reason": "loopback",
        "error": "loopback host is not eligible"
    });
    println!("{harpoon}");
    println!("{}", json_line("INFO", "health server listening", None));

    let mut log_index = 0_usize;
    let mut last_error: Option<String> = None;
    let mut last_success_ms = 0_i64;
    let mut polls = 0_u64;
    let mut errors = 0_u64;
    let mut status_json = default_status_json();
    let mut metrics = metrics_text(0, 0, 0);
    if let Some(control) = &control_url {
        match register(control, &api_key, &tunnel_id) {
            Ok(()) => println!(
                "{}",
                json_line("INFO", "registered with control plane", None)
            ),
            Err(RegisterError::Auth) => {
                println!(
                    "{}",
                    json_line("ERROR", "invalid_api_key", Some("401 Unauthorized"))
                );
                return 3;
            }
            Err(RegisterError::Other(message)) => {
                println!(
                    "{}",
                    json_line("ERROR", "registration failed", Some(&message))
                );
                return 3;
            }
        }
    } else {
        last_success_ms = now_ms();
        polls = 1;
        metrics = metrics_text(last_success_ms, polls, errors);
        update_state(&state, &status_json, &metrics);
    }
    loop {
        if exit.load(Ordering::SeqCst) {
            // Model a graceful provider exit rather than terminating a
            // still-listening worker with ExitProcess. The handler finishes
            // the exit response, releases its listener and joins first.
            return if health_thread.join().is_ok() { 0 } else { 1 };
        }
        if crash.load(Ordering::SeqCst) {
            return 1;
        }
        if let Some(control) = &control_url {
            let authorization = format!("Bearer {api_key}");
            match http::request(
                control,
                "POST",
                "/v1/poll",
                &[("Authorization", &authorization)],
                None,
            ) {
                Ok(response) if response.status == 200 => {
                    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&response.body) {
                        if let Some(ms) = value
                            .get("last_success_ms")
                            .and_then(serde_json::Value::as_i64)
                        {
                            last_success_ms = ms;
                        }
                    }
                    polls += 1;
                    if last_error.take().is_some() {
                        println!(
                            "{}",
                            json_line("INFO", "control plane poll recovered", None)
                        );
                    }
                }
                Ok(response) if response.status == 401 || response.status == 403 => {
                    println!(
                        "{}",
                        json_line("ERROR", "invalid_api_key", Some("401 Unauthorized"))
                    );
                    return 3;
                }
                Ok(response) => {
                    errors += 1;
                    let message = serde_json::from_slice::<serde_json::Value>(&response.body)
                        .ok()
                        .and_then(|value| {
                            value
                                .get("error")
                                .and_then(serde_json::Value::as_str)
                                .map(str::to_owned)
                        })
                        .unwrap_or_else(|| {
                            format!("poll failed: control plane returned {}", response.status)
                        });
                    if last_error.as_deref() != Some(message.as_str()) {
                        println!("{}", json_line("ERROR", "poll failed", Some(&message)));
                        last_error = Some(message);
                    }
                }
                Err(_) => {
                    errors += 1;
                    let message = "poll failed: dial tcp 127.0.0.1:9: connectex: No connection could be made because the target machine actively refused it.".to_owned();
                    if last_error.as_deref() != Some(message.as_str()) {
                        println!("{}", json_line("ERROR", "poll failed", Some(&message)));
                        last_error = Some(message);
                    }
                }
            }
            if let Ok(response) = http::request(
                control,
                "GET",
                "/v1/status",
                &[("Authorization", &authorization)],
                None,
            ) {
                if response.status == 200 {
                    if let Ok(text) = String::from_utf8(response.body) {
                        status_json = text;
                    }
                }
            }
            if let Ok(response) = http::request(
                control,
                "GET",
                "/v1/metrics",
                &[("Authorization", &authorization)],
                None,
            ) {
                if response.status == 200 {
                    if let Ok(text) = String::from_utf8(response.body) {
                        metrics = text;
                    }
                }
            }
            let logs_path = format!("/v1/logs?after={log_index}");
            if let Ok(response) = http::request(
                control,
                "GET",
                &logs_path,
                &[("Authorization", &authorization)],
                None,
            ) {
                if response.status == 200 {
                    if let Ok(text) = String::from_utf8(response.body) {
                        for line in text.lines().filter(|line| !line.is_empty()) {
                            println!("{line}");
                            log_index += 1;
                        }
                    }
                }
            }
            if last_error.is_some() {
                metrics = metrics_text(last_success_ms, polls, errors);
            }
            update_state(&state, &status_json, &metrics);
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn serve_health(
    listener: TcpListener,
    state: Arc<Mutex<HealthState>>,
    exit: Arc<AtomicBool>,
    crash: Arc<AtomicBool>,
) {
    let exit_requested = Arc::clone(&exit);
    listener
        .set_nonblocking(true)
        .expect("fixture listener nonblocking");
    let handler = move |request: &Request| match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/readyz") => {
            let ready = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .ready;
            if ready {
                Response::text(200, "ok")
            } else {
                Response::text(503, "not ready")
            }
        }
        ("GET", "/metrics") => {
            let text = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .metrics_text
                .clone();
            Response::text(200, text)
        }
        ("GET", "/api/status") => {
            let text = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .status_json
                .clone();
            Response {
                status: 200,
                content_type: "application/json".to_owned(),
                body: text.into_bytes(),
                headers: Vec::new(),
            }
        }
        ("POST", "/__mock/exit") => {
            exit.store(true, Ordering::SeqCst);
            Response::json(200, serde_json::json!({ "exiting": true }))
        }
        ("POST", "/__mock/crash") => {
            crash.store(true, Ordering::SeqCst);
            Response::json(200, serde_json::json!({ "crashing": true }))
        }
        ("POST", "/__mock/unready") => {
            state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .ready = false;
            Response::json(200, serde_json::json!({ "ready": false }))
        }
        ("POST", "/__mock/ready") => {
            state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .ready = true;
            Response::json(200, serde_json::json!({ "ready": true }))
        }
        _ => Response::json(404, serde_json::json!({ "error": "not found" })),
    };
    while !exit_requested.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                let _ = http::handle_connection(stream, &handler);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(2));
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => panic!("fixture health listener failed: {}", error.kind()),
        }
    }
}

enum RegisterError {
    Auth,
    Other(String),
}

fn register(control: &str, api_key: &str, tunnel_id: &str) -> Result<(), RegisterError> {
    let authorization = format!("Bearer {api_key}");
    let body = serde_json::json!({ "tunnel_id": tunnel_id, "channels": ["main"] }).to_string();
    let response = http::request(
        control,
        "POST",
        "/v1/register",
        &[
            ("Authorization", &authorization),
            ("Content-Type", "application/json"),
        ],
        Some(body.as_bytes()),
    )
    .map_err(|_| RegisterError::Other("control plane unreachable".to_owned()))?;
    match response.status {
        200 => Ok(()),
        401 | 403 => Err(RegisterError::Auth),
        status => Err(RegisterError::Other(format!(
            "control plane returned {status}"
        ))),
    }
}

fn update_state(state: &Arc<Mutex<HealthState>>, status_json: &str, metrics: &str) {
    let mut state = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.status_json = status_json.to_owned();
    state.metrics_text = metrics.to_owned();
}

fn wait_for_health_start_gate() -> bool {
    let Some(path) = std::env::var_os("COMGU_MOCK_HEALTH_START_GATE") else {
        return true;
    };
    let path = std::path::PathBuf::from(path);
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut waiting = false;
    loop {
        match std::fs::metadata(&path) {
            Ok(metadata) => return metadata.is_file(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return false,
        }
        if !waiting {
            // Notify the parent test that this generation really arrived
            // at the gate, without starting a listener or publishing a URL.
            if std::fs::write(path.with_extension("waiting"), b"waiting").is_err() {
                return false;
            }
            waiting = true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn write_url_file(path: &str, url: &str) -> std::io::Result<()> {
    let temp = format!("{path}.tmp");
    std::fs::write(&temp, format!("{url}\n"))?;
    let _ = std::fs::remove_file(path);
    std::fs::rename(&temp, path)
}

fn json_line(level: &str, msg: &str, error: Option<&str>) -> String {
    let mut value = serde_json::json!({ "level": level, "msg": msg, "version": VERSION });
    if let Some(error) = error {
        value["error"] = serde_json::Value::String(error.to_owned());
    }
    value.to_string()
}

fn default_status_json() -> String {
    serde_json::json!({
        "version": VERSION,
        "uptime_seconds": 1,
        "tunnel_metadata_error": "",
        "control_plane_route": {
            "target": "api.openai.com:443",
            "route_mode": "direct",
            "proxy_source": "none"
        },
        "channels": [
            { "name": "main", "probe_status": "ok" }
        ]
    })
    .to_string()
}

fn metrics_text(last_success_ms: i64, polls: u64, errors: u64) -> String {
    let seconds = if last_success_ms > 0 {
        format!("{:.3}", last_success_ms as f64 / 1000.0)
    } else {
        "0".to_owned()
    };
    format!(
        "# HELP commands_poll_last_successful_timestamp_seconds Unix timestamp of the last successful control-plane poll.\n# TYPE commands_poll_last_successful_timestamp_seconds gauge\ncommands_poll_last_successful_timestamp_seconds {seconds}\n# HELP commands_poll_cycles_total Control-plane poll cycles started.\n# TYPE commands_poll_cycles_total counter\ncommands_poll_cycles_total {polls}\n# HELP commands_poll_errors_total Control-plane poll errors.\n# TYPE commands_poll_errors_total counter\ncommands_poll_errors_total{{error_kind=\"network\"}} {errors}\n"
    )
}

fn valid_tunnel_id(value: &str) -> bool {
    value.strip_prefix("tunnel_").is_some_and(|hex| {
        hex.len() == 32
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    })
}

fn valid_mcp_server_url(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("url=") else {
        return false;
    };
    let Some((url, channel)) = rest.rsplit_once(",channel=") else {
        return false;
    };
    if channel != "main" {
        return false;
    }
    let Some(authority_and_path) = url.strip_prefix("http://") else {
        return false;
    };
    let Some((authority, path)) = authority_and_path.split_once('/') else {
        return false;
    };
    if path.is_empty() {
        return false;
    }
    let host_ok = authority.starts_with("127.0.0.1:")
        || authority.starts_with("localhost:")
        || authority.starts_with("[::1]:");
    host_ok
        && authority
            .rsplit_once(':')
            .is_some_and(|(_, port)| port.parse::<u16>().is_ok_and(|port| port > 0))
}

fn valid_loopback_base(value: &str) -> bool {
    let Some(rest) = value
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| value.strip_prefix("http://[::1]:"))
    else {
        return false;
    };
    !rest.is_empty()
        && rest.len() <= 5
        && !rest.starts_with('0')
        && rest.bytes().all(|byte| byte.is_ascii_digit())
        && rest.parse::<u16>().is_ok_and(|port| port > 0)
}
