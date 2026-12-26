//! Loopback OpenAI tunnel control-plane emulator.
//!
//! Emulates registration, control-plane polling, `/api/status` JSON,
//! Prometheus `/metrics` text and queued log lines for the mock
//! `tunnel-client` child. Dummy API key and tunnel ID are test-only.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::http::{HttpServer, Request, Response};

pub const DUMMY_OPENAI_API_KEY: &str = "sk-test-comgu-mock-0123456789abcdef";
pub const DUMMY_TUNNEL_ID: &str = "tunnel_0123456789abcdef0123456789abcdef";

pub struct OpenAiControlMock {
    server: HttpServer,
    state: Arc<Mutex<OpenAiState>>,
}

struct OpenAiState {
    api_key: String,
    tunnel_id: String,
    registered: bool,
    auth_ok: bool,
    poll_ok: bool,
    poll_cycles: u64,
    poll_errors: u64,
    last_success_ms: i64,
    metrics_padding_bytes: usize,
    status: Value,
    log_lines: Vec<String>,
    requests: Vec<String>,
}

impl OpenAiControlMock {
    pub fn start(api_key: &str, tunnel_id: &str) -> std::io::Result<Self> {
        let state = Arc::new(Mutex::new(OpenAiState {
            api_key: api_key.to_owned(),
            tunnel_id: tunnel_id.to_owned(),
            registered: false,
            auth_ok: true,
            poll_ok: true,
            poll_cycles: 0,
            poll_errors: 0,
            last_success_ms: 0,
            metrics_padding_bytes: 0,
            status: default_status(),
            log_lines: Vec::new(),
            requests: Vec::new(),
        }));
        let server = HttpServer::tcp(handler(Arc::clone(&state)))?;
        Ok(Self { server, state })
    }

    pub fn start_default() -> std::io::Result<Self> {
        Self::start(DUMMY_OPENAI_API_KEY, DUMMY_TUNNEL_ID)
    }

    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.server.addr()
    }

    #[must_use]
    pub fn base_url(&self) -> String {
        self.server.base_url()
    }

    pub fn set_poll_ok(&self, ok: bool) {
        self.lock().poll_ok = ok;
    }

    pub fn set_auth_ok(&self, ok: bool) {
        self.lock().auth_ok = ok;
    }

    pub fn set_status(&self, status: Value) {
        self.lock().status = status;
    }

    pub fn set_probe_status(&self, probe: &str) {
        let mut state = self.lock();
        if let Some(channel) = state
            .status
            .get_mut("channels")
            .and_then(Value::as_array_mut)
            .and_then(|channels| channels.first_mut())
            .and_then(Value::as_object_mut)
        {
            channel.insert("probe_status".to_owned(), json!(probe));
        }
    }

    pub fn set_metadata_error(&self, error: Option<&str>) {
        let mut state = self.lock();
        if let Some(root) = state.status.as_object_mut() {
            root.insert(
                "tunnel_metadata_error".to_owned(),
                json!(error.unwrap_or("")),
            );
        }
    }

    pub fn set_route(&self, target: &str, mode: &str, proxy: &str) {
        let mut state = self.lock();
        if let Some(root) = state.status.as_object_mut() {
            root.insert(
                "control_plane_route".to_owned(),
                json!({
                    "target": target,
                    "route_mode": mode,
                    "proxy_source": proxy
                }),
            );
        }
    }

    /// Pads `/v1/metrics` with per-route HTTP histogram lines until the body
    /// reaches at least `bytes` bytes, like the real tunnel-client does.
    pub fn set_metrics_padding_bytes(&self, bytes: usize) {
        self.lock().metrics_padding_bytes = bytes;
    }

    pub fn push_log_line(&self, line: &str) {
        self.lock().log_lines.push(line.to_owned());
    }

    #[must_use]
    pub fn registered(&self) -> bool {
        self.lock().registered
    }

    #[must_use]
    pub fn poll_cycles(&self) -> u64 {
        self.lock().poll_cycles
    }

    #[must_use]
    pub fn poll_errors(&self) -> u64 {
        self.lock().poll_errors
    }

    #[must_use]
    pub fn last_success_ms(&self) -> i64 {
        self.lock().last_success_ms
    }

    #[must_use]
    pub fn requests(&self) -> Vec<String> {
        self.lock().requests.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, OpenAiState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[must_use]
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn default_status() -> Value {
    json!({
        "version": "0.1.0-mock",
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
}

fn handler(state: Arc<Mutex<OpenAiState>>) -> impl Fn(&Request) -> Response + Send + 'static {
    move |request| {
        let mut state = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state
            .requests
            .push(format!("{} {}", request.method, request.path));
        match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/v1/register") => register(&mut state, request),
            ("POST", "/v1/poll") => poll(&mut state, request),
            ("GET", "/v1/status") => {
                if !authorized(&state, request) {
                    return unauthorized();
                }
                Response::json(200, state.status.clone())
            }
            ("GET", "/v1/metrics") => {
                if !authorized(&state, request) {
                    return unauthorized();
                }
                Response::text(200, metrics_text(&state))
            }
            ("GET", "/v1/logs") => {
                if !authorized(&state, request) {
                    return unauthorized();
                }
                let after = request
                    .query
                    .as_deref()
                    .and_then(|query| query.strip_prefix("after="))
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(0)
                    .min(state.log_lines.len());
                Response::text(200, state.log_lines[after..].join("\n"))
            }
            ("GET", "/v1/events") => {
                if !authorized(&state, request) {
                    return unauthorized();
                }
                let body = state
                    .log_lines
                    .iter()
                    .map(|line| format!("data: {line}\n\n"))
                    .collect::<String>();
                Response {
                    status: 200,
                    content_type: "text/event-stream".to_owned(),
                    body: body.into_bytes(),
                    headers: Vec::new(),
                }
            }
            _ => Response::json(404, json!({ "error": "not found" })),
        }
    }
}

fn authorized(state: &OpenAiState, request: &Request) -> bool {
    let expected = format!("Bearer {}", state.api_key);
    state.auth_ok && request.header("authorization") == Some(expected.as_str())
}

fn unauthorized() -> Response {
    Response::json(
        401,
        json!({
            "error": {
                "code": "invalid_api_key",
                "message": "Incorrect API key provided"
            }
        }),
    )
}

fn register(state: &mut OpenAiState, request: &Request) -> Response {
    if !authorized(state, request) {
        return unauthorized();
    }
    let Some(body) = request.json() else {
        return Response::json(400, json!({ "error": "invalid json" }));
    };
    let Some(tunnel_id) = body.get("tunnel_id").and_then(Value::as_str) else {
        return Response::json(400, json!({ "error": "missing tunnel_id" }));
    };
    if tunnel_id != state.tunnel_id {
        return Response::json(
            404,
            json!({ "error": { "code": "tunnel_not_found", "message": "Tunnel not found" } }),
        );
    }
    state.registered = true;
    Response::json(
        200,
        json!({ "tunnel_id": tunnel_id, "registered": true, "poll_interval_ms": 20 }),
    )
}

fn poll(state: &mut OpenAiState, request: &Request) -> Response {
    if !authorized(state, request) {
        return unauthorized();
    }
    if !state.poll_ok {
        state.poll_errors += 1;
        return Response::json(
            503,
            json!({
                "error": "poll failed: dial tcp 127.0.0.1:9: connectex: No connection could be made because the target machine actively refused it."
            }),
        );
    }
    state.poll_cycles += 1;
    state.last_success_ms = now_ms();
    Response::json(
        200,
        json!({ "ok": true, "last_success_ms": state.last_success_ms }),
    )
}

fn metrics_text(state: &OpenAiState) -> String {
    let seconds = if state.last_success_ms > 0 {
        format!("{:.3}", state.last_success_ms as f64 / 1000.0)
    } else {
        "0".to_owned()
    };
    let mut text = format!(
        "# HELP commands_poll_last_successful_timestamp_seconds Unix timestamp of the last successful control-plane poll.\n# TYPE commands_poll_last_successful_timestamp_seconds gauge\ncommands_poll_last_successful_timestamp_seconds {seconds}\n# HELP commands_poll_cycles_total Control-plane poll cycles started.\n# TYPE commands_poll_cycles_total counter\ncommands_poll_cycles_total {}\n# HELP commands_poll_errors_total Control-plane poll errors.\n# TYPE commands_poll_errors_total counter\ncommands_poll_errors_total{{error_kind=\"network\"}} {}\n",
        state.poll_cycles, state.poll_errors
    );
    text.push_str(&metrics_padding(state.metrics_padding_bytes));
    text
}

/// Per-route `http_client_*` histograms like the real client emits; they push
/// its `/metrics` body past 128 KiB on a live tunnel.
fn metrics_padding(bytes: usize) -> String {
    const BUCKETS: [&str; 16] = [
        "0", "5", "10", "25", "50", "75", "100", "250", "500", "750", "1000", "2500", "5000",
        "7500", "10000", "+Inf",
    ];
    let mut out = String::new();
    let mut route = 0_usize;
    while out.len() < bytes {
        let labels = format!(
            "http_request_method=\"GET\",http_response_status_code=\"200\",http_route=\"/v1/tunnels/tunnel_0123456789abcdef0123456789abcdef/route{route}\",network_protocol_name=\"http\",network_protocol_version=\"1.1\",otel_scope_name=\"go.opentelemetry.io/contrib/instrumentation/net/http/otelhttp\",otel_scope_schema_url=\"\",otel_scope_version=\"0.63.0\",server_address=\"api.openai.com\",url_scheme=\"https\""
        );
        for bucket in BUCKETS {
            out.push_str(&format!(
                "http_client_request_body_size_bytes_bucket{{{labels},le=\"{bucket}\"}} 1\n"
            ));
        }
        route += 1;
    }
    out
}
