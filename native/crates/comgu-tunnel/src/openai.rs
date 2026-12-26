//! OpenAI Secure MCP Tunnel adapter model.
//!
//! The OpenAI path keeps separate Core and optional Desktop tunnel IDs. The
//! API key travels only in the child environment, never in argv or Debug
//! output. `/readyz` is a local liveness gate; "connected" requires a fresh
//! completed control-plane poll, and an outage is confirmed only after a run
//! of unreachable complaints outlives a poll cycle.

use std::fmt;

use serde_json::Value;

use crate::refusal::Refusal;
use crate::target::{LocatedBinary, LoopbackTarget};

pub const TUNNEL_ID_PREFIX: &str = "tunnel_";
pub const TUNNEL_ID_HEX_LEN: usize = 32;
pub const OPENAI_TUNNEL_CLIENT: &str = "tunnel-client";
pub const OPENAI_HEALTH_LISTEN_ADDR: &str = "127.0.0.1:0";
pub const OPENAI_DISCOVERY_HEADER: &str = "x-local-tunnel-probe";

pub const WATCH_INTERVAL_MS: u64 = 15_000;
pub const READY_TIMEOUT_MS: u64 = 60_000;
pub const MAX_BACKOFF_MS: u64 = 60_000;
pub const OFFLINE_RECHECK_MS: u64 = 5_000;
pub const RECOVERY_QUIET_MS: i64 = 30_000;
pub const UNREACHABLE_CONFIRM_MS: i64 = 35_000;
pub const POLL_FRESH_MS: i64 = 95_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TunnelIdError {
    InvalidShape,
}

/// Validated `tunnel_<32 lowercase hex>` identifier. Debug output redacts it.
#[derive(Clone, Eq, PartialEq)]
pub struct TunnelId(String);

impl TunnelId {
    pub fn parse(value: &str) -> Result<Self, TunnelIdError> {
        let Some(hex) = value.strip_prefix(TUNNEL_ID_PREFIX) else {
            return Err(TunnelIdError::InvalidShape);
        };
        if hex.len() != TUNNEL_ID_HEX_LEN
            || !hex
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        {
            return Err(TunnelIdError::InvalidShape);
        }
        Ok(Self(value.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for TunnelId {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("TunnelId([redacted])")
    }
}

/// Non-empty OpenAI control-plane API key. Debug output redacts it.
#[derive(Clone, Eq, PartialEq)]
pub struct OpenAiApiKey(String);

impl OpenAiApiKey {
    #[must_use]
    pub fn new(value: &str) -> Option<Self> {
        if value.is_empty() {
            None
        } else {
            Some(Self(value.to_owned()))
        }
    }

    /// Match accidental disclosure without exporting the credential into a
    /// display DTO or requiring a vault read to render a history row.
    pub fn appears_in(&self, text: &str) -> bool {
        text.contains(self.0.as_str())
    }
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for OpenAiApiKey {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("OpenAiApiKey([redacted])")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SurfaceLabel {
    Core,
    Desktop,
    Gemini,
}

/// Launch plan for one `tunnel-client` process. The API key and the secret
/// loopback path are exposed only through `env()` for the spawner; Debug
/// output never contains either.
pub struct OpenAiLaunchPlan {
    binary: LocatedBinary,
    tunnel_id: TunnelId,
    api_key: OpenAiApiKey,
    local_url: LoopbackTarget,
    discovery_headers: Vec<(String, String)>,
    health_url_file: String,
    label: SurfaceLabel,
}

impl OpenAiLaunchPlan {
    #[must_use]
    pub fn program(&self) -> &str {
        self.binary.path()
    }

    #[must_use]
    pub fn label(&self) -> SurfaceLabel {
        self.label
    }

    #[must_use]
    pub fn health_url_file(&self) -> &str {
        &self.health_url_file
    }

    #[must_use]
    pub fn args(&self) -> Vec<String> {
        vec![
            "run".to_owned(),
            "--control-plane.tunnel-id".to_owned(),
            self.tunnel_id.as_str().to_owned(),
            "--health.listen-addr".to_owned(),
            OPENAI_HEALTH_LISTEN_ADDR.to_owned(),
            "--health.url-file".to_owned(),
            self.health_url_file.clone(),
            "--log.format".to_owned(),
            "json".to_owned(),
            "--log.level".to_owned(),
            "info".to_owned(),
        ]
    }

    /// Child environment. The API key and the secret local MCP URL stay out
    /// of argv and process listings.
    #[must_use]
    pub fn env(&self) -> Vec<(String, String)> {
        let mut env = vec![
            (
                "CONTROL_PLANE_API_KEY".to_owned(),
                self.api_key.as_str().to_owned(),
            ),
            (
                "MCP_SERVER_URL".to_owned(),
                format!("url={},channel=main", self.local_url.url()),
            ),
        ];
        if !self.discovery_headers.is_empty() {
            let headers = self
                .discovery_headers
                .iter()
                .map(|(name, value)| format!("{name}: {value}"))
                .collect::<Vec<_>>()
                .join(", ");
            env.push(("MCP_DISCOVERY_EXTRA_HEADERS".to_owned(), headers));
        }
        env
    }
}

impl fmt::Debug for OpenAiLaunchPlan {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("OpenAiLaunchPlan")
            .field("label", &self.label)
            .field("binary", &self.binary)
            .field("tunnel_id", &"[redacted]")
            .field("api_key", &"[redacted]")
            .field("local_url", &self.local_url)
            .field("discovery_headers", &"[redacted]")
            .field("health_url_file", &"[redacted]")
            .finish()
    }
}

/// Builds the OpenAI launch plan after validating every required right.
pub fn plan_openai_tunnel(
    binary: LocatedBinary,
    tunnel_id: TunnelId,
    api_key: OpenAiApiKey,
    local_url: LoopbackTarget,
    discovery_headers: &[(String, String)],
    health_url_file: &str,
    label: SurfaceLabel,
) -> Result<OpenAiLaunchPlan, Refusal> {
    if health_url_file.is_empty() || health_url_file.bytes().any(|b| b.is_ascii_control()) {
        return Err(Refusal::InvalidHealthFile);
    }
    for (name, value) in discovery_headers {
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || value.bytes().any(|b| b.is_ascii_control())
        {
            return Err(Refusal::InvalidDiscoveryHeader);
        }
    }
    Ok(OpenAiLaunchPlan {
        binary,
        tunnel_id,
        api_key,
        local_url,
        discovery_headers: discovery_headers.to_vec(),
        health_url_file: health_url_file.to_owned(),
        label,
    })
}

// ------------------------------------------------------------ log lines

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OpenAiLineEvent {
    AuthFailure,
    Unreachable { reason: &'static str },
    Warning { text: String },
    Ignored,
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    let hay = haystack.as_bytes();
    let needle = needle.as_bytes();
    if needle.is_empty() || needle.len() > hay.len() {
        return false;
    }
    let mut index = 0;
    while index + needle.len() <= hay.len() {
        if &hay[index..index + needle.len()] == needle {
            let before = index == 0 || !is_word_byte(hay[index - 1]);
            let after =
                index + needle.len() == hay.len() || !is_word_byte(hay[index + needle.len()]);
            if before && after {
                return true;
            }
        }
        index += 1;
    }
    false
}

fn is_auth_failure(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    [
        "401",
        "403",
        "unauthorized",
        "invalid_api_key",
        "invalid api key",
        "invalid_request_error",
        "forbidden",
    ]
    .iter()
    .any(|needle| contains_word(&lower, needle))
}

/// True when the raw provider text describes a control-plane reachability
/// failure rather than a broken tunnel or an auth error.
#[must_use]
pub fn is_unreachable_error(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    [
        "poll failed",
        "no such host",
        "dial tcp",
        "i/o timeout",
        "connection aborted",
        "connection was aborted",
        "connection refused",
        "connection was refused",
        "connection reset",
        "connection was reset",
        "network is unreachable",
        "network is down",
        "no route to host",
        "tls handshake timeout",
        "temporary failure in name resolution",
        "forcibly closed",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Turns a Go network error into a fixed, non-identifying phrase. The raw
/// text (hostnames, addresses, ports) never reaches the UI.
#[must_use]
pub fn describe_network_error(raw: &str) -> &'static str {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("no such host") || lower.contains("name resolution") {
        return "no internet connection";
    }
    if lower.contains("connection aborted")
        || lower.contains("connection was aborted")
        || lower.contains("connection reset")
        || lower.contains("connection was reset")
        || lower.contains("forcibly closed")
    {
        return "the connection dropped";
    }
    if lower.contains("refused") {
        return "the connection was refused";
    }
    if lower.contains("timeout") {
        return "the connection timed out";
    }
    if lower.contains("network is unreachable")
        || lower.contains("network is down")
        || lower.contains("no route to host")
    {
        return "the network is unreachable";
    }
    "a network error"
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// Classifies one `tunnel-client` stdout/stderr line. JSON records are
/// preferred; plain-text fallback covers older clients and crash paths.
#[must_use]
pub fn classify_openai_line(line: &str) -> OpenAiLineEvent {
    if is_auth_failure(line) {
        return OpenAiLineEvent::AuthFailure;
    }
    if let Ok(Value::Object(event)) = serde_json::from_str::<Value>(line) {
        let level = event
            .get("level")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_uppercase();
        let message = event
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or("tunnel-client event");
        if level == "WARN"
            && message == "harpoon host auto-registration failed"
            && event.get("inclusion_reason").and_then(Value::as_str) == Some("loopback")
        {
            return OpenAiLineEvent::Ignored;
        }
        if matches!(level.as_str(), "ERROR" | "FATAL" | "WARN") {
            let error_text = event.get("error").and_then(Value::as_str).unwrap_or("");
            if is_unreachable_error(message) || is_unreachable_error(error_text) {
                let raw = if error_text.is_empty() {
                    message
                } else {
                    error_text
                };
                return OpenAiLineEvent::Unreachable {
                    reason: describe_network_error(raw),
                };
            }
            let text = if error_text.is_empty() {
                format!("{level} {message}")
            } else {
                format!("{level} {message}: {error_text}")
            };
            return OpenAiLineEvent::Warning {
                text: truncate_chars(&text, 400),
            };
        }
        return OpenAiLineEvent::Ignored;
    }
    let lower = line.to_ascii_lowercase();
    if contains_word(&lower, "error")
        || contains_word(&lower, "fatal")
        || contains_word(&lower, "warn")
    {
        if is_unreachable_error(line) {
            return OpenAiLineEvent::Unreachable {
                reason: describe_network_error(line),
            };
        }
        return OpenAiLineEvent::Warning {
            text: truncate_chars(line, 400),
        };
    }
    OpenAiLineEvent::Ignored
}

// ------------------------------------------------------- health metrics

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PollHealth {
    pub last_success_ms: Option<i64>,
    pub polls: Option<u64>,
    pub errors: Option<u64>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClientStatus {
    pub version: Option<String>,
    pub probe: Option<String>,
    pub metadata_error: Option<String>,
    pub uptime_seconds: Option<u64>,
    pub route: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TunnelHealth {
    pub poll_errors: Option<u64>,
    pub uptime_seconds: Option<u64>,
    pub route: Option<String>,
    pub probe: Option<String>,
    pub client_version: Option<String>,
}

/// Sums every sample of a Prometheus metric, ignoring labels. A metric name
/// must match exactly or be followed by a label set or whitespace.
#[must_use]
pub fn read_metric(text: &str, name: &str) -> Option<f64> {
    let mut total: Option<f64> = None;
    for line in text.lines() {
        if line.starts_with('#') {
            continue;
        }
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix(name) else {
            continue;
        };
        if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('{') {
            continue;
        }
        let rest = if let Some(labels) = rest.strip_prefix('{') {
            let Some(close) = labels.find('}') else {
                continue;
            };
            &labels[close + 1..]
        } else {
            rest
        };
        let token = rest.split_whitespace().next().unwrap_or("");
        let Ok(value) = token.parse::<f64>() else {
            continue;
        };
        if value.is_finite() {
            total = Some(total.unwrap_or(0.0) + value);
        }
    }
    total
}

#[must_use]
pub fn parse_poll_health(metrics: &str) -> PollHealth {
    let seconds = read_metric(metrics, "commands_poll_last_successful_timestamp_seconds");
    PollHealth {
        last_success_ms: seconds
            .filter(|value| *value > 0.0)
            .map(|value| (value * 1000.0).round() as i64),
        polls: read_metric(metrics, "commands_poll_cycles_total")
            .map(|value| value.max(0.0) as u64),
        errors: read_metric(metrics, "commands_poll_errors_total")
            .map(|value| value.max(0.0) as u64),
    }
}

fn non_empty_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn client_status_from_value(value: &Value) -> ClientStatus {
    let Some(object) = value.as_object() else {
        return ClientStatus::default();
    };
    let channels = object
        .get("channels")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let main = channels.iter().find_map(|channel| {
        let channel = channel.as_object()?;
        (channel.get("name").and_then(Value::as_str) == Some("main")).then_some(channel)
    });
    let route = object
        .get("control_plane_route")
        .and_then(Value::as_object)
        .and_then(|route| {
            let target = non_empty_string(route.get("target"))?;
            let mode = non_empty_string(route.get("route_mode"));
            let proxy = non_empty_string(route.get("proxy_source"));
            let suffix = match proxy {
                Some(proxy) if proxy != "none" => format!("via {proxy}"),
                _ => mode.unwrap_or_else(|| "direct".to_owned()),
            };
            Some(format!("{target} · {suffix}"))
        });
    ClientStatus {
        version: non_empty_string(object.get("version")),
        probe: main.and_then(|channel| non_empty_string(channel.get("probe_status"))),
        metadata_error: non_empty_string(object.get("tunnel_metadata_error")),
        uptime_seconds: object
            .get("uptime_seconds")
            .and_then(Value::as_f64)
            .filter(|seconds| *seconds >= 0.0)
            .map(|seconds| seconds as u64),
        route,
    }
}

/// Parses `/api/status` JSON. Invalid JSON yields `None`; missing fields are
/// reported as `None` rather than guessed.
#[must_use]
pub fn parse_client_status(json: &str) -> Option<ClientStatus> {
    let value: Value = serde_json::from_str(json).ok()?;
    Some(client_status_from_value(&value))
}

// --------------------------------------------------- outage confirmation

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnreachableRun {
    pub since: i64,
    pub handshake_before: Option<i64>,
}

pub const NO_OUTAGE: UnreachableRun = UnreachableRun {
    since: 0,
    handshake_before: None,
};

/// True once a run has gone unanswered long enough to be an outage, not a
/// retry.
#[must_use]
pub fn outage_confirmed(run: UnreachableRun, now_ms: i64) -> bool {
    run.since != 0 && now_ms - run.since >= UNREACHABLE_CONFIRM_MS
}

/// True when a poll has completed since the run began, which ends it. A run
/// that started before the client ever polled ends on the first success.
#[must_use]
pub fn outage_recovered(run: UnreachableRun, last_handshake: Option<i64>) -> bool {
    if run.since == 0 {
        return false;
    }
    let Some(last_handshake) = last_handshake else {
        return false;
    };
    match run.handshake_before {
        None => true,
        Some(before) => last_handshake > before,
    }
}

#[must_use]
pub fn backoff_ms(attempts: u32) -> u64 {
    if attempts == 0 {
        return 0;
    }
    let shift = (attempts - 1).min(20);
    (2_000_u64.saturating_mul(1_u64 << shift)).min(MAX_BACKOFF_MS)
}

/// "just now", "12s ago", "4m ago" — for a timestamp that may be null or in
/// the future.
#[must_use]
pub fn ago(at_ms: Option<i64>, now_ms: i64) -> String {
    let Some(at_ms) = at_ms else {
        return "never".to_owned();
    };
    let seconds = (((now_ms - at_ms) as f64) / 1000.0).round().max(0.0) as i64;
    if seconds < 3 {
        return "just now".to_owned();
    }
    if seconds < 90 {
        return format!("{seconds}s ago");
    }
    let minutes = ((seconds as f64) / 60.0).round() as i64;
    if minutes < 90 {
        format!("{minutes}m ago")
    } else {
        format!("{}h ago", ((minutes as f64) / 60.0).round() as i64)
    }
}

// ------------------------------------------------------ health machine

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenAiState {
    Connecting,
    Connected,
    Offline,
    AuthFailed,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenAiShown {
    Connected,
    Offline,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenAiReport {
    pub state: OpenAiState,
    pub detail: String,
    pub handshake_at: Option<i64>,
    pub health: TunnelHealth,
    /// True when the shown state changed (or this is the first report).
    pub changed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OpenAiObservation {
    /// `/readyz` failed: the client is broken and must be restarted.
    Restart {
        detail: String,
    },
    Report(OpenAiReport),
}

/// Pure model of the v4 OpenAI tunnel health/proof loop. It never contacts
/// the control plane; callers feed it local `/readyz`, `/metrics` and
/// `/api/status` observations.
pub struct OpenAiHealth {
    launched_at: i64,
    last_handshake: Option<i64>,
    last_unreachable: i64,
    unreachable_reason: Option<&'static str>,
    run: UnreachableRun,
    poll_errors: u64,
    shown: Option<OpenAiShown>,
    health: TunnelHealth,
}

impl OpenAiHealth {
    #[must_use]
    pub fn new(launched_at: i64) -> Self {
        Self {
            launched_at,
            last_handshake: None,
            last_unreachable: 0,
            unreachable_reason: None,
            run: NO_OUTAGE,
            poll_errors: 0,
            shown: None,
            health: TunnelHealth::default(),
        }
    }

    #[must_use]
    pub fn last_handshake(&self) -> Option<i64> {
        self.last_handshake
    }

    #[must_use]
    pub fn shown(&self) -> Option<OpenAiShown> {
        self.shown
    }

    /// Records a classified provider line. Auth failure is terminal; an
    /// unreachable complaint opens or continues a run without changing the
    /// shown state until `observe` confirms it.
    pub fn note_line(&mut self, event: &OpenAiLineEvent, now_ms: i64) -> Option<OpenAiReport> {
        match event {
            OpenAiLineEvent::AuthFailure => Some(OpenAiReport {
                state: OpenAiState::AuthFailed,
                detail: "The tunnel rejected the API key or tunnel ID. Check both in Connection settings."
                    .to_owned(),
                handshake_at: self.last_handshake,
                health: self.health.clone(),
                changed: true,
            }),
            OpenAiLineEvent::Unreachable { reason } => {
                self.last_unreachable = now_ms;
                self.unreachable_reason = Some(reason);
                if self.run.since == 0 {
                    self.run = UnreachableRun {
                        since: now_ms,
                        handshake_before: self.last_handshake,
                    };
                }
                None
            }
            OpenAiLineEvent::Warning { .. } | OpenAiLineEvent::Ignored => None,
        }
    }

    fn refresh_health(
        &mut self,
        poll: Option<&PollHealth>,
        client: Option<&ClientStatus>,
    ) -> Option<i64> {
        if let Some(last) = poll.and_then(|poll| poll.last_success_ms) {
            self.last_handshake = Some(last);
        }
        if outage_recovered(self.run, self.last_handshake) {
            self.run = NO_OUTAGE;
        }
        self.health = TunnelHealth {
            poll_errors: poll.and_then(|poll| poll.errors),
            uptime_seconds: client.and_then(|client| client.uptime_seconds),
            route: client.and_then(|client| client.route.clone()),
            probe: client.and_then(|client| client.probe.clone()),
            client_version: client.and_then(|client| client.version.clone()),
        };
        if let Some(errors) = poll.and_then(|poll| poll.errors) {
            if errors > self.poll_errors {
                self.poll_errors = errors;
            }
        }
        poll.map(|poll| poll.last_success_ms.unwrap_or(0))
    }

    fn report(&mut self, state: OpenAiState, detail: String) -> OpenAiReport {
        let shown = match state {
            OpenAiState::Connected => OpenAiShown::Connected,
            _ => OpenAiShown::Offline,
        };
        let changed = self.shown != Some(shown);
        self.shown = Some(shown);
        OpenAiReport {
            state,
            detail,
            handshake_at: self.last_handshake,
            health: self.health.clone(),
            changed,
        }
    }

    /// One watch tick. A failed `/readyz` asks for a restart; otherwise the
    /// report is `Connected` only when a completed control-plane poll is
    /// fresh (or the client is still inside its first-poll grace period) and
    /// no confirmed outage run is open.
    pub fn observe(
        &mut self,
        now_ms: i64,
        readyz_ok: bool,
        poll: Option<&PollHealth>,
        client: Option<&ClientStatus>,
    ) -> OpenAiObservation {
        if !readyz_ok {
            return OpenAiObservation::Restart {
                detail: "The tunnel stopped responding.".to_owned(),
            };
        }
        let read = self.refresh_health(poll, client);
        let since = self.last_handshake.unwrap_or(self.launched_at);
        let stale = match read {
            None => now_ms - self.last_unreachable < RECOVERY_QUIET_MS,
            Some(_) => now_ms - since > POLL_FRESH_MS || outage_confirmed(self.run, now_ms),
        };
        if stale {
            if self.unreachable_reason.is_none() {
                self.unreachable_reason = Some("it stopped answering");
            }
            let reason = self.unreachable_reason.unwrap_or("it stopped answering");
            let detail = format!(
                "This PC cannot reach OpenAI — {reason}. Last verified handshake {}. ChatGPT cannot use the connector until it is back; the tunnel keeps retrying on its own.",
                ago(self.last_handshake, now_ms)
            );
            OpenAiObservation::Report(self.report(OpenAiState::Offline, detail))
        } else {
            let detail = match self.last_handshake {
                Some(at) => format!(
                    "Connected. Last verified handshake with OpenAI {}. Pick the tunnel in ChatGPT.",
                    ago(Some(at), now_ms)
                ),
                None => "Connected. Pick the tunnel in ChatGPT.".to_owned(),
            };
            OpenAiObservation::Report(self.report(OpenAiState::Connected, detail))
        }
    }
}
