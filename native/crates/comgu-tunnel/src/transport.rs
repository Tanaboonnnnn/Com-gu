//! Minimal loopback transport seams for the provider adapters.
//!
//! Production defaults are unchanged: the adapters still never bind a
//! listener, launch a process or contact a provider on their own. These
//! helpers exist so the real adapters can be exercised against local mock
//! providers over real sockets, HTTP and a supervised child process.
//!
//! Every TCP endpoint is restricted to loopback addresses and every HTTP base
//! URL must be plain `http://127.0.0.1:<port>` or `http://[::1]:<port>`.
//! There is no DNS resolution, redirect following or TLS in this module.
//! The stock LocalAPI Unix socket and Windows protected pipe use the same
//! fixed read-only endpoints. Status requests exclude peer inventory.

use std::fmt;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
#[cfg(unix)]
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

#[cfg(unix)]
use std::os::unix::net::UnixStream;

use serde_json::Value;
use url::Url;

use crate::issuer::{IssuerKind, classify_issuer};
use crate::openai::{
    ClientStatus, OpenAiHealth, OpenAiLaunchPlan, OpenAiObservation, PollHealth,
    parse_client_status, parse_poll_health,
};
use crate::serve::{BoundServe, MAX_SERVE_INPUT_BYTES, ServeParseFailure, observe_serve};
use crate::tailscale::{LocalListener, Node, SharedPolicy, TailscaleRoute, TailscaleStatus};
use crate::zrok::ZROK_PROOF_PREFIX;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const IO_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_HEALTH_BODY_BYTES: usize = 64 * 1024;
// The real tunnel-client's Prometheus `/metrics` body is dominated by
// per-route HTTP histograms and runs past 128 KiB on a live tunnel, so the
// health cap would reject it as TooLarge and hide every successful poll.
const MAX_METRICS_BODY_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransportError {
    InvalidEndpoint,
    Unavailable,
    Malformed,
    TooLarge,
    HttpStatus(u16),
}

/// Explicit Tailscale LocalAPI endpoint. The Unix socket and the fixed
/// Administrators-protected Windows service pipe are production defaults;
/// loopback TCP remains the local fixture/owner configuration seam.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LocalApiEndpoint {
    #[cfg(unix)]
    Unix(PathBuf),
    /// No caller-provided pipe name or alternate user-owned fallback.
    #[cfg(windows)]
    WindowsStock,
    LoopbackTcp(SocketAddr),
}

impl LocalApiEndpoint {
    #[cfg(unix)]
    #[must_use]
    pub fn unix(path: impl Into<PathBuf>) -> Self {
        Self::Unix(path.into())
    }

    pub fn loopback_tcp(addr: SocketAddr) -> Result<Self, TransportError> {
        if !addr.ip().is_loopback() || addr.port() == 0 {
            return Err(TransportError::InvalidEndpoint);
        }
        Ok(Self::LoopbackTcp(addr))
    }

    /// Production Unix default.
    #[cfg(unix)]
    #[must_use]
    pub fn production_default() -> Self {
        Self::Unix(PathBuf::from("/var/run/tailscale/tailscaled.sock"))
    }

    #[cfg(windows)]
    #[must_use]
    pub fn production_default() -> Self {
        Self::WindowsStock
    }
}

/// Loopback-only plain HTTP base URL for the mock provider seams.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoopbackHttpBase {
    addr: SocketAddr,
    host: String,
}

impl LoopbackHttpBase {
    pub fn parse(value: &str) -> Result<Self, TransportError> {
        let Some(rest) = value.strip_prefix("http://") else {
            return Err(TransportError::InvalidEndpoint);
        };
        if rest.is_empty()
            || rest.contains(['/', '?', '#', '@', '\\'])
            || rest.bytes().any(|b| b.is_ascii_control() || b == b' ')
        {
            return Err(TransportError::InvalidEndpoint);
        }
        let (host, port) = if let Some(port) = rest.strip_prefix("127.0.0.1:") {
            ("127.0.0.1", port)
        } else if let Some(port) = rest.strip_prefix("[::1]:") {
            ("[::1]", port)
        } else {
            return Err(TransportError::InvalidEndpoint);
        };
        if port.is_empty()
            || port.len() > 5
            || port.starts_with('0')
            || !port.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(TransportError::InvalidEndpoint);
        }
        let port: u16 = port.parse().map_err(|_| TransportError::InvalidEndpoint)?;
        if port == 0 {
            return Err(TransportError::InvalidEndpoint);
        }
        let ip: IpAddr = if host == "127.0.0.1" {
            IpAddr::from([127, 0, 0, 1])
        } else {
            "::1".parse().map_err(|_| TransportError::InvalidEndpoint)?
        };
        Ok(Self {
            addr: SocketAddr::new(ip, port),
            host: host.to_owned(),
        })
    }

    pub fn from_addr(addr: SocketAddr) -> Result<Self, TransportError> {
        if !addr.ip().is_loopback() || addr.port() == 0 {
            return Err(TransportError::InvalidEndpoint);
        }
        let host = match addr.ip() {
            IpAddr::V4(ip) => ip.to_string(),
            IpAddr::V6(ip) => format!("[{ip}]"),
        };
        Ok(Self { addr, host })
    }

    #[must_use]
    pub fn base_url(&self) -> String {
        format!("http://{}:{}", self.host, self.addr.port())
    }

    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalApiError {
    InvalidEndpoint,
    Unavailable,
    Malformed,
    TooLarge,
    HttpStatus(u16),
    ServeParse(ServeParseFailure),
}

/// Parsed `/localapi/v0/status` observation. Debug never contains node keys.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalApiStatus {
    backend_state: String,
    running: bool,
    dns_name: String,
    online: bool,
    explicit_owner_online: bool,
    tailscale_ips: Vec<String>,
    magic_dns_suffix: String,
    cert_domains: Vec<String>,
    capabilities: Vec<String>,
    cap_map_keys: Vec<String>,
}

impl LocalApiStatus {
    pub fn parse(raw: &[u8]) -> Result<Self, LocalApiError> {
        let value: Value = serde_json::from_slice(raw).map_err(|_| LocalApiError::Malformed)?;
        let object = value.as_object().ok_or(LocalApiError::Malformed)?;
        let backend_state = object
            .get("BackendState")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let running = match object.get("Running").and_then(Value::as_bool) {
            Some(running) => running && (backend_state.is_empty() || backend_state == "Running"),
            None => backend_state == "Running",
        };
        let self_object = object.get("Self").and_then(Value::as_object);
        let dns_name = self_object
            .and_then(|node| node.get("DNSName"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let reported_online = self_object
            .and_then(|node| node.get("Online"))
            .and_then(Value::as_bool);
        // Older observer-only diagnostics tolerate an omitted Self.Online
        // field. Never inherit that optimistic fallback for owner preflight.
        let explicit_owner_online = reported_online == Some(true)
            && backend_state == "Running"
            && object
                .get("Running")
                .is_none_or(|v| v.as_bool() == Some(true));
        let online = reported_online.unwrap_or(true);
        let mut tailscale_ips = string_array(object.get("TailscaleIPs"));
        if tailscale_ips.is_empty() {
            tailscale_ips = string_array(self_object.and_then(|node| node.get("TailscaleIPs")));
        }
        let magic_dns_suffix = object
            .get("MagicDNSSuffix")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                object
                    .get("CurrentTailnet")
                    .and_then(Value::as_object)
                    .and_then(|tailnet| tailnet.get("MagicDNSSuffix"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        let cert_domains = string_array(object.get("CertDomains"));
        let capabilities = string_array(self_object.and_then(|node| node.get("Capabilities")));
        let cap_map_keys = self_object
            .and_then(|node| node.get("CapMap"))
            .and_then(Value::as_object)
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default();
        Ok(Self {
            backend_state,
            running,
            dns_name,
            online,
            explicit_owner_online,
            tailscale_ips,
            magic_dns_suffix,
            cert_domains,
            capabilities,
            cap_map_keys,
        })
    }

    #[must_use]
    pub fn backend_state(&self) -> &str {
        &self.backend_state
    }

    #[must_use]
    pub fn running(&self) -> bool {
        self.running
    }

    #[must_use]
    pub fn dns_name(&self) -> &str {
        &self.dns_name
    }

    #[must_use]
    pub fn online(&self) -> bool {
        self.online
    }

    #[must_use]
    pub fn tailscale_ips(&self) -> &[String] {
        &self.tailscale_ips
    }

    #[must_use]
    pub fn magic_dns_suffix(&self) -> &str {
        &self.magic_dns_suffix
    }

    #[must_use]
    pub fn cert_domains(&self) -> &[String] {
        &self.cert_domains
    }

    #[must_use]
    pub fn capabilities(&self) -> &[String] {
        &self.capabilities
    }

    #[must_use]
    pub fn cap_map_keys(&self) -> &[String] {
        &self.cap_map_keys
    }

    /// Mirrors the v4 `permits443` capability check: HTTPS and Funnel plus a
    /// funnel-ports allowlist covering 443.
    #[must_use]
    pub fn shared_policy(&self) -> SharedPolicy {
        self.funnel_policy(443)
    }

    #[must_use]
    pub fn funnel_policy(&self, port: u16) -> SharedPolicy {
        let keys: Vec<&str> = if self.cap_map_keys.is_empty() {
            self.capabilities.iter().map(String::as_str).collect()
        } else {
            self.cap_map_keys.iter().map(String::as_str).collect()
        };
        if keys.is_empty() {
            return SharedPolicy::Unavailable;
        }
        if !keys.contains(&"https") || !keys.contains(&"funnel") {
            return SharedPolicy::Disabled;
        }
        if keys.iter().any(|key| funnel_ports_cover(key, port)) {
            SharedPolicy::Allows443
        } else {
            SharedPolicy::Disabled
        }
    }

    /// Stricter source evidence for a conditional reservation proposal.
    /// Observer compatibility is not a grant to publish a route.
    #[must_use]
    pub fn node_for_owner_preflight(&self) -> Node<'_> {
        if !self.explicit_owner_online {
            return Node::Unknown;
        }
        self.node()
    }

    #[must_use]
    pub fn node(&self) -> Node<'_> {
        if !self.running || !self.online {
            return Node::Offline;
        }
        if self.dns_name.is_empty() {
            return Node::Unknown;
        }
        Node::Running {
            dns_name: &self.dns_name,
            shared_policy: self.shared_policy(),
        }
    }
}

/// Parsed `/localapi/v0/prefs` subset. Unknown fields, including any dummy
/// node/auth keys, are never stored or printed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TailscalePrefs {
    advertise_services: Vec<String>,
    want_running: bool,
    logged_out: bool,
}

impl TailscalePrefs {
    pub fn parse(raw: &[u8]) -> Result<Self, LocalApiError> {
        let value: Value = serde_json::from_slice(raw).map_err(|_| LocalApiError::Malformed)?;
        let object = value.as_object().ok_or(LocalApiError::Malformed)?;
        let advertise_services = string_array(object.get("AdvertiseServices"));
        let want_running = object
            .get("WantRunning")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let logged_out = object
            .get("LoggedOut")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Ok(Self {
            advertise_services,
            want_running,
            logged_out,
        })
    }

    #[must_use]
    pub fn advertise_services(&self) -> &[String] {
        &self.advertise_services
    }

    #[must_use]
    pub fn want_running(&self) -> bool {
        self.want_running
    }

    #[must_use]
    pub fn logged_out(&self) -> bool {
        self.logged_out
    }
}

/// Exact bounded daemon read used to prepare owner-only compare-and-swap edits.
/// It is not an authorization to open a route. Never serialize the full
/// document or its opaque validator to a browser, an MCP caller or logs.
pub struct StockServeSnapshot {
    body: Vec<u8>,
    etag: String,
}
impl StockServeSnapshot {
    #[must_use]
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    #[must_use]
    pub fn etag(&self) -> &str {
        &self.etag
    }
}

fn conditional_snapshot(response: RawResponse) -> Result<StockServeSnapshot, LocalApiError> {
    if response.status != 200 {
        return Err(LocalApiError::HttpStatus(response.status));
    }
    let mut tags = response.headers.iter().filter(|(k, _)| k == "etag");
    let (_, tag) = tags.next().ok_or(LocalApiError::Malformed)?;
    let mut encodings = response
        .headers
        .iter()
        .filter(|(k, _)| k == "content-encoding");
    if tags.next().is_some()
        || tag.len() != 64
        || !tag
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || encodings.next().is_some_and(|(_, v)| v != "identity")
        || encodings.next().is_some()
    {
        return Err(LocalApiError::Malformed);
    }
    Ok(StockServeSnapshot {
        etag: tag.clone(),
        body: response.body,
    })
}

/// Production owner preflight only: unlike the read-only observer, callers
/// cannot provide a test socket, TCP address, pipe, HTTP path or headers.
/// The consumer MUST verify SHA-256 over these exact bytes before proposing
/// a conditional edit. An absent ETag never falls back to an unconditional write.
#[cfg(any(unix, windows))]
pub fn read_stock_serve_for_owner() -> Result<StockServeSnapshot, LocalApiError> {
    let response = localapi_get(
        &LocalApiEndpoint::production_default(),
        "/localapi/v0/serve-config",
        MAX_SERVE_INPUT_BYTES,
    )
    .map_err(map_localapi)?;
    conditional_snapshot(response)
}

/// Tailscale LocalAPI client over an explicit Unix socket or loopback TCP
/// endpoint. It only performs read-only GETs of the three observer endpoints.
#[derive(Clone, Debug)]
pub struct LocalApiClient {
    endpoint: LocalApiEndpoint,
}

impl LocalApiClient {
    #[must_use]
    pub fn new(endpoint: LocalApiEndpoint) -> Self {
        Self { endpoint }
    }

    pub fn status(&self) -> Result<LocalApiStatus, LocalApiError> {
        let response = localapi_get(&self.endpoint, "/localapi/v0/status", MAX_BODY_BYTES)
            .map_err(map_localapi)?;
        if response.status != 200 {
            return Err(LocalApiError::HttpStatus(response.status));
        }
        LocalApiStatus::parse(&response.body)
    }

    pub fn serve_config(&self) -> Result<Vec<u8>, LocalApiError> {
        let response = localapi_get(
            &self.endpoint,
            "/localapi/v0/serve-config",
            MAX_SERVE_INPUT_BYTES,
        )
        .map_err(map_localapi)?;
        if response.status != 200 {
            return Err(LocalApiError::HttpStatus(response.status));
        }
        Ok(response.body)
    }

    pub fn prefs(&self) -> Result<TailscalePrefs, LocalApiError> {
        let response = localapi_get(&self.endpoint, "/localapi/v0/prefs", MAX_BODY_BYTES)
            .map_err(map_localapi)?;
        if response.status != 200 {
            return Err(LocalApiError::HttpStatus(response.status));
        }
        TailscalePrefs::parse(&response.body)
    }

    pub fn observe_serve(
        &self,
        canonical_issuer: &str,
        local_port: u16,
    ) -> Result<BoundServe, LocalApiError> {
        let raw = self.serve_config()?;
        observe_serve(&raw, canonical_issuer, local_port).map_err(LocalApiError::ServeParse)
    }

    /// Fetches status and Serve config, then runs the existing classifier.
    pub fn classify(
        &self,
        route: &TailscaleRoute,
        listener: LocalListener,
    ) -> Result<TailscaleStatus, LocalApiError> {
        let status = self.status()?;
        let serve = self.observe_serve(route.canonical_issuer(), route.port())?;
        Ok(serve.classify(status.node(), listener))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ZrokApiError {
    InvalidEndpoint,
    InvalidToken,
    InvalidName,
    InvalidTarget,
    Unauthorized,
    Conflict,
    NotFound,
    HttpStatus(u16),
    Malformed,
    Unavailable,
    OriginMismatch,
}

/// Reserved zrok2 name returned by the API. Debug redacts the public origin.
#[derive(Clone, Eq, PartialEq)]
pub struct ZrokReservation {
    name: String,
    origin: String,
}

impl ZrokReservation {
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn origin(&self) -> &str {
        &self.origin
    }
}

impl fmt::Debug for ZrokReservation {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ZrokReservation")
            .field("name", &self.name)
            .field("origin", &"[redacted]")
            .finish()
    }
}

/// Active zrok2 share returned by the API. Debug redacts the share token and
/// public origin.
#[derive(Clone, Eq, PartialEq)]
pub struct ZrokShare {
    name: String,
    origin: String,
    token: String,
}

impl ZrokShare {
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Share token; only the stop/status calls should consume it.
    #[must_use]
    pub fn token(&self) -> &str {
        &self.token
    }
}

impl fmt::Debug for ZrokShare {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ZrokShare")
            .field("name", &self.name)
            .field("origin", &"[redacted]")
            .field("token", &"[redacted]")
            .finish()
    }
}

/// Loopback-only zrok2 API client seam. The hosted HTTPS transport is not
/// implemented in this slice; callers must pass an explicit loopback base URL.
#[derive(Clone)]
pub struct ZrokApiClient {
    base: LoopbackHttpBase,
    token: String,
}

impl ZrokApiClient {
    pub fn new(base_url: &str, account_token: &str) -> Result<Self, ZrokApiError> {
        let base = LoopbackHttpBase::parse(base_url).map_err(|_| ZrokApiError::InvalidEndpoint)?;
        if account_token.is_empty()
            || account_token.len() > 512
            || account_token
                .bytes()
                .any(|b| b.is_ascii_control() || b == b' ')
        {
            return Err(ZrokApiError::InvalidToken);
        }
        Ok(Self {
            base,
            token: account_token.to_owned(),
        })
    }

    pub fn reserve(&self, name: &str) -> Result<ZrokReservation, ZrokApiError> {
        validate_name(name)?;
        let body = serde_json::json!({ "name": name });
        let response = self.request("POST", "/v2/reserve", Some(&body))?;
        if !matches!(response.status, 200 | 201) {
            return Err(zrok_status_error(response.status));
        }
        let value = json_value(&response)?;
        let returned_name = value
            .get("name")
            .and_then(Value::as_str)
            .ok_or(ZrokApiError::Malformed)?;
        let origin = value
            .get("origin")
            .and_then(Value::as_str)
            .ok_or(ZrokApiError::Malformed)?;
        if returned_name != name {
            return Err(ZrokApiError::OriginMismatch);
        }
        validate_origin(name, origin)?;
        Ok(ZrokReservation {
            name: name.to_owned(),
            origin: origin.to_owned(),
        })
    }

    pub fn share(
        &self,
        name: &str,
        target: &crate::target::LoopbackTarget,
    ) -> Result<ZrokShare, ZrokApiError> {
        validate_name(name)?;
        let body = serde_json::json!({ "name": name, "target": target.origin() });
        let response = self.request("POST", "/v2/share", Some(&body))?;
        if !matches!(response.status, 200 | 201) {
            return Err(zrok_status_error(response.status));
        }
        let value = json_value(&response)?;
        let returned_name = value
            .get("name")
            .and_then(Value::as_str)
            .ok_or(ZrokApiError::Malformed)?;
        let origin = value
            .get("origin")
            .and_then(Value::as_str)
            .ok_or(ZrokApiError::Malformed)?;
        let token = value
            .get("share_token")
            .and_then(Value::as_str)
            .ok_or(ZrokApiError::Malformed)?;
        let state = value
            .get("state")
            .and_then(Value::as_str)
            .ok_or(ZrokApiError::Malformed)?;
        if returned_name != name {
            return Err(ZrokApiError::OriginMismatch);
        }
        validate_origin(name, origin)?;
        if state != "active" || !valid_share_token(token) {
            return Err(ZrokApiError::Malformed);
        }
        Ok(ZrokShare {
            name: name.to_owned(),
            origin: origin.to_owned(),
            token: token.to_owned(),
        })
    }

    pub fn stop(&self, share_token: &str) -> Result<(), ZrokApiError> {
        if !valid_share_token(share_token) {
            return Err(ZrokApiError::InvalidToken);
        }
        let path = format!("/v2/share/{share_token}");
        let response = self.request("DELETE", &path, None)?;
        if !matches!(response.status, 200 | 204) {
            return Err(zrok_status_error(response.status));
        }
        Ok(())
    }

    pub fn release(&self, name: &str) -> Result<(), ZrokApiError> {
        validate_name(name)?;
        let path = format!("/v2/reserve/{name}");
        let response = self.request("DELETE", &path, None)?;
        if !matches!(response.status, 200 | 204) {
            return Err(zrok_status_error(response.status));
        }
        Ok(())
    }

    pub fn share_state(&self, share_token: &str) -> Result<String, ZrokApiError> {
        if !valid_share_token(share_token) {
            return Err(ZrokApiError::InvalidToken);
        }
        let path = format!("/v2/share/{share_token}");
        let response = self.request("GET", &path, None)?;
        if response.status != 200 {
            return Err(zrok_status_error(response.status));
        }
        let value = json_value(&response)?;
        value
            .get("state")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or(ZrokApiError::Malformed)
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<RawResponse, ZrokApiError> {
        let authorization = format!("Bearer {}", self.token);
        let mut headers = vec![
            ("Authorization", authorization.as_str()),
            ("Accept", "application/json"),
        ];
        let encoded = match body {
            Some(value) => {
                headers.push(("Content-Type", "application/json"));
                Some(serde_json::to_vec(value).map_err(|_| ZrokApiError::Malformed)?)
            }
            None => None,
        };
        loopback_request(
            &self.base,
            method,
            path,
            &headers,
            encoded.as_deref(),
            MAX_HEALTH_BODY_BYTES,
        )
        .map_err(|error| match error {
            TransportError::InvalidEndpoint => ZrokApiError::InvalidEndpoint,
            TransportError::Malformed => ZrokApiError::Malformed,
            TransportError::TooLarge => ZrokApiError::Malformed,
            TransportError::Unavailable | TransportError::HttpStatus(_) => {
                ZrokApiError::Unavailable
            }
        })
    }
}

impl fmt::Debug for ZrokApiClient {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ZrokApiClient")
            .field("base", &self.base.base_url())
            .field("token", &"[redacted]")
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ZrokProofError {
    Invalid,
    Unreachable,
    Access,
    Interstitial,
    WrongTarget,
}

/// Validated zrok2 public route proof. Debug redacts every field.
#[derive(Clone, Eq, PartialEq)]
pub struct ZrokProof {
    issuer: String,
    path: String,
    response: String,
}

impl ZrokProof {
    pub fn new(issuer: &str, path: &str, response: &str) -> Result<Self, ZrokProofError> {
        if !matches!(classify_issuer(issuer), Some(issuer) if issuer.kind() == IssuerKind::Zrok2Reserved)
        {
            return Err(ZrokProofError::Invalid);
        }
        let Some(token) = path.strip_prefix(ZROK_PROOF_PREFIX) else {
            return Err(ZrokProofError::Invalid);
        };
        if token.len() != 32 || !token.bytes().all(proof_char) {
            return Err(ZrokProofError::Invalid);
        }
        if response.len() != 43 || !response.bytes().all(proof_char) {
            return Err(ZrokProofError::Invalid);
        }
        Ok(Self {
            issuer: issuer.to_owned(),
            path: path.to_owned(),
            response: response.to_owned(),
        })
    }

    #[must_use]
    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    #[must_use]
    pub fn response(&self) -> &str {
        &self.response
    }
}

impl fmt::Debug for ZrokProof {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ZrokProof")
            .field("issuer", &"[redacted]")
            .field("path", &"[redacted]")
            .field("response", &"[redacted]")
            .finish()
    }
}

/// Loopback test seam for the v4 public-link proof check: same shape,
/// status, content-type, interstitial and exact-body rules, without DNS or
/// TLS. The issuer is still validated as a canonical `.shares.zrok.io` origin.
pub fn verify_zrok_proof_loopback(base_url: &str, proof: &ZrokProof) -> Result<(), ZrokProofError> {
    let base = LoopbackHttpBase::parse(base_url).map_err(|_| ZrokProofError::Invalid)?;
    let response = loopback_request(
        &base,
        "GET",
        &proof.path,
        &[
            ("Accept", "text/plain"),
            ("Accept-Encoding", "identity"),
            ("Cache-Control", "no-store"),
            ("User-Agent", "ComGu/5 (public-link verifier)"),
        ],
        None,
        4096,
    )
    .map_err(|_| ZrokProofError::Unreachable)?;
    match response.status {
        200 => {}
        401 | 403 | 407 | 300..=399 => return Err(ZrokProofError::Access),
        _ => return Err(ZrokProofError::WrongTarget),
    }
    let body = std::str::from_utf8(&response.body).map_err(|_| ZrokProofError::WrongTarget)?;
    if contains_interstitial(body) {
        return Err(ZrokProofError::Interstitial);
    }
    if response.header("content-encoding").is_some() {
        return Err(ZrokProofError::WrongTarget);
    }
    let content_type = response.header("content-type").unwrap_or("");
    if !content_type.to_ascii_lowercase().starts_with("text/plain") {
        return Err(ZrokProofError::WrongTarget);
    }
    if body != proof.response {
        return Err(ZrokProofError::WrongTarget);
    }
    Ok(())
}

/// Loopback health client for the OpenAI tunnel-client's local `/readyz`,
/// `/metrics` and `/api/status` endpoints.
#[derive(Clone, Debug)]
pub struct OpenAiHealthClient {
    base: LoopbackHttpBase,
}

impl OpenAiHealthClient {
    pub fn new(base_url: &str) -> Result<Self, TransportError> {
        Ok(Self {
            base: LoopbackHttpBase::parse(base_url)?,
        })
    }

    pub fn from_url_file(path: &str) -> Result<Self, TransportError> {
        let text = std::fs::read_to_string(path).map_err(|_| TransportError::Unavailable)?;
        Self::new(text.trim())
    }

    #[must_use]
    pub fn base_url(&self) -> String {
        self.base.base_url()
    }

    #[must_use]
    pub fn readyz(&self) -> bool {
        matches!(
            loopback_request(&self.base, "GET", "/readyz", &[], None, MAX_HEALTH_BODY_BYTES),
            Ok(response) if response.status == 200
        )
    }

    /// Positive evidence that the old loopback health socket is closed.
    /// A timed-out request or a non-200 response does not establish this.
    #[must_use]
    pub fn endpoint_closed(&self) -> bool {
        // Windows may take longer to report WSAECONNREFUSED after a
        // listener closes. Give the OS a bounded observation window; a
        // timeout remains unknown and never authorizes a replacement.
        let timeout = if cfg!(windows) {
            Duration::from_secs(4)
        } else {
            CONNECT_TIMEOUT
        };
        TcpStream::connect_timeout(&self.base.addr(), timeout)
            .is_err_and(|err| err.kind() == std::io::ErrorKind::ConnectionRefused)
    }

    #[must_use]
    pub fn poll_health(&self) -> Option<PollHealth> {
        let response = loopback_request(
            &self.base,
            "GET",
            "/metrics",
            &[],
            None,
            MAX_METRICS_BODY_BYTES,
        )
        .ok()?;
        if response.status != 200 {
            return None;
        }
        let text = String::from_utf8(response.body).ok()?;
        Some(parse_poll_health(&text))
    }

    #[must_use]
    pub fn client_status(&self) -> Option<ClientStatus> {
        let response = loopback_request(
            &self.base,
            "GET",
            "/api/status",
            &[],
            None,
            MAX_HEALTH_BODY_BYTES,
        )
        .ok()?;
        if response.status != 200 {
            return None;
        }
        let text = String::from_utf8(response.body).ok()?;
        parse_client_status(&text)
    }

    /// One watch tick over real HTTP, feeding the existing health machine.
    pub fn observe(&self, health: &mut OpenAiHealth, now_ms: i64) -> OpenAiObservation {
        if !self.readyz() {
            return health.observe(now_ms, false, None, None);
        }
        let poll = self.poll_health();
        let status = self.client_status();
        health.observe(now_ms, true, poll.as_ref(), status.as_ref())
    }
}

/// Supervised `tunnel-client` child process. Spawns only the plan's program
/// with the plan's argv and environment; `spawn_with_env` is the test-only
/// seam for mock control-plane configuration.
pub struct OpenAiProcess {
    child: Child,
    lines: Receiver<String>,
    clean_eofs: Arc<AtomicUsize>,
    pid: u32,
}

impl OpenAiProcess {
    pub fn spawn(plan: &OpenAiLaunchPlan) -> std::io::Result<Self> {
        Self::spawn_with_env(plan, &[])
    }

    pub fn spawn_with_env(
        plan: &OpenAiLaunchPlan,
        extra_env: &[(String, String)],
    ) -> std::io::Result<Self> {
        match std::fs::remove_file(plan.health_url_file()) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let mut command = Command::new(plan.program());
        command.args(plan.args());
        command.env_clear();
        for (name, value) in plan.env() {
            command.env(name, value);
        }
        for (name, value) in extra_env {
            command.env(name, value);
        }
        #[cfg(windows)]
        {
            // A supervised background tunnel is not a user terminal. Keep
            // its existing captured output, but do not open a console.
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
            if let Some(system_root) = std::env::var_os("SystemRoot") {
                command.env("SystemRoot", system_root);
            }
            if let Some(windir) = std::env::var_os("WINDIR") {
                command.env("WINDIR", windir);
            }
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn()?;
        let pid = child.id();
        let (sender, lines) = mpsc::channel();
        let clean_eofs = Arc::new(AtomicUsize::new(0));
        if let Some(stdout) = child.stdout.take() {
            spawn_reader(stdout, sender.clone(), Arc::clone(&clean_eofs));
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_reader(stderr, sender, Arc::clone(&clean_eofs));
        }
        Ok(Self {
            child,
            lines,
            clean_eofs,
            pid,
        })
    }

    #[must_use]
    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    pub fn wait(&mut self) -> std::io::Result<ExitStatus> {
        self.child.wait()
    }

    #[must_use]
    pub fn next_line(&self, timeout: Duration) -> Option<String> {
        self.lines.recv_timeout(timeout).ok()
    }

    /// For exit reconciliation, distinguish EOF (both reader threads are
    /// done) from a timeout (a reader/descendant may still hold its pipe).
    pub fn next_exit_line(&self, timeout: Duration) -> Result<String, RecvTimeoutError> {
        self.lines.recv_timeout(timeout)
    }

    #[must_use]
    pub fn output_closed_cleanly(&self) -> bool {
        self.clean_eofs.load(Ordering::Acquire) == 2
    }

    #[must_use]
    pub fn drain_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        while let Ok(line) = self.lines.try_recv() {
            lines.push(line);
        }
        lines
    }

    pub fn stop(&mut self) -> std::io::Result<()> {
        if self.child.try_wait()?.is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        Ok(())
    }
}

impl fmt::Debug for OpenAiProcess {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("OpenAiProcess")
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

impl Drop for OpenAiProcess {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn windows_closed_pipe(error: &std::io::Error) -> bool {
    #[cfg(windows)]
    {
        // Microsoft's ReadFile contract reports ERROR_BROKEN_PIPE (109)
        // when the write handle of a pipe is closed. ERROR_PIPE_NOT_CONNECTED
        // (233) reports no process at its other end. Other errors, including
        // timeouts and ERROR_NO_DATA, are not affirmative closure.
        matches!(error.raw_os_error(), Some(109 | 233))
    }
    #[cfg(not(windows))]
    {
        let _ = error;
        false
    }
}

fn spawn_reader<R: Read + Send + 'static>(
    reader: R,
    sender: Sender<String>,
    clean_eofs: Arc<AtomicUsize>,
) {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => {
                    clean_eofs.fetch_add(1, Ordering::AcqRel);
                    break;
                }
                Err(error) if windows_closed_pipe(&error) => {
                    clean_eofs.fetch_add(1, Ordering::AcqRel);
                    break;
                }
                Err(_) => break,
                Ok(_) => {
                    let trimmed = line.trim_end_matches(['\r', '\n']).to_owned();
                    if !trimmed.is_empty() && sender.send(trimmed).is_err() {
                        break;
                    }
                }
            }
        }
    });
}

fn string_array(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn funnel_ports_cover(key: &str, port: u16) -> bool {
    let Ok(url) = Url::parse(key) else {
        return false;
    };
    if url.scheme() != "https"
        || url.host_str() != Some("tailscale.com")
        || url.path() != "/cap/funnel-ports"
    {
        return false;
    }
    let Some(query) = url.query() else {
        return false;
    };
    if !query.starts_with("ports=") || url.query_pairs().count() != 1 {
        return false;
    }
    if key != format!("https://tailscale.com/cap/funnel-ports?{query}") {
        return false;
    }
    let Some(ports) = url
        .query_pairs()
        .find(|(name, _)| name.as_ref() == "ports")
        .map(|(_, value)| value)
    else {
        return false;
    };
    ports.split(',').any(|part| {
        let mut range = part.split('-');
        let first = range.next().unwrap_or("");
        let last = range.next().unwrap_or(first);
        if range.next().is_some() {
            return false;
        }
        let valid = |text: &str| {
            !text.is_empty()
                && text.len() <= 5
                && !text.starts_with('0')
                && text.bytes().all(|b| b.is_ascii_digit())
        };
        if !valid(first) || !valid(last) {
            return false;
        }
        let (Ok(first), Ok(last)) = (first.parse::<u32>(), last.parse::<u32>()) else {
            return false;
        };
        first <= u32::from(port) && (u32::from(port)..=65535).contains(&last)
    })
}

fn validate_name(name: &str) -> Result<(), ZrokApiError> {
    if crate::issuer::valid_root(name) {
        Ok(())
    } else {
        Err(ZrokApiError::InvalidName)
    }
}

fn validate_origin(name: &str, origin: &str) -> Result<(), ZrokApiError> {
    let expected = format!("https://{name}.shares.zrok.io");
    if origin != expected
        || !matches!(classify_issuer(origin), Some(issuer) if issuer.kind() == IssuerKind::Zrok2Reserved)
    {
        return Err(ZrokApiError::OriginMismatch);
    }
    Ok(())
}

fn valid_share_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 128
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn proof_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

fn contains_interstitial(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    let mut start = 0;
    while let Some(position) = lower[start..].find("<meta") {
        let begin = start + position;
        let end = (begin + 200).min(lower.len());
        let window = &lower[begin..end];
        if window.contains("content=\"zrok interstitial\"")
            || window.contains("content='zrok interstitial'")
        {
            return true;
        }
        start = begin + 5;
    }
    false
}

fn json_value(response: &RawResponse) -> Result<Value, ZrokApiError> {
    serde_json::from_slice(&response.body).map_err(|_| ZrokApiError::Malformed)
}

fn zrok_status_error(status: u16) -> ZrokApiError {
    match status {
        401 | 403 => ZrokApiError::Unauthorized,
        404 => ZrokApiError::NotFound,
        409 => ZrokApiError::Conflict,
        other => ZrokApiError::HttpStatus(other),
    }
}

fn map_localapi(error: TransportError) -> LocalApiError {
    match error {
        TransportError::InvalidEndpoint => LocalApiError::InvalidEndpoint,
        TransportError::Unavailable => LocalApiError::Unavailable,
        TransportError::Malformed => LocalApiError::Malformed,
        TransportError::TooLarge => LocalApiError::TooLarge,
        TransportError::HttpStatus(status) => LocalApiError::HttpStatus(status),
    }
}

struct RawResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl RawResponse {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

fn localapi_get(
    endpoint: &LocalApiEndpoint,
    path: &str,
    max_body: usize,
) -> Result<RawResponse, TransportError> {
    match endpoint {
        #[cfg(unix)]
        LocalApiEndpoint::Unix(socket) => {
            let stream = connect_unix(socket)?;
            let request = stock_tailscale_request(path)?;
            exchange(stream, &request, max_body)
        }
        #[cfg(windows)]
        LocalApiEndpoint::WindowsStock => {
            let request = stock_tailscale_request(path)?;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()
                .map_err(|_| TransportError::Unavailable)?;
            runtime.block_on(stock_tailscale_pipe(
                WINDOWS_TAILSCALE_PIPE,
                &request,
                max_body,
            ))
        }
        LocalApiEndpoint::LoopbackTcp(addr) => {
            let stream = connect_tcp(*addr)?;
            let host = format!("{}:{}", addr.ip(), addr.port());
            let request = build_request("GET", tailscale_observer_path(path)?, &host, &[], None)?;
            exchange(stream, &request, max_body)
        }
    }
}

// Source contract: tailscale/paths/paths.go (blob 1bd33e20...) defines
// this Administrators-protected stock service name; no developer/user pipe
// fallback. The official safesocket client uses Identification impersonation
// (pipe_windows.go b026dc9f...); Tokio ClientOptions uses it by default too.
#[cfg(windows)]
const WINDOWS_TAILSCALE_PIPE: &str =
    r"\\.\pipe\ProtectedPrefix\Administrators\Tailscale\tailscaled";

fn stock_tailscale_request(path: &str) -> Result<Vec<u8>, TransportError> {
    build_request(
        "GET",
        tailscale_observer_path(path)?,
        "local-tailscaled.sock",
        &[],
        None,
    )
}

// Identical allowlist for stock OS transports and the loopback test seam.
fn tailscale_observer_path(path: &str) -> Result<&str, TransportError> {
    match path {
        // Official LocalAPI status without peer data, like v4's fixed CLI.
        "/localapi/v0/status" => Ok("/localapi/v0/status?peers=false"),
        "/localapi/v0/serve-config" | "/localapi/v0/prefs" => Ok(path),
        _ => Err(TransportError::InvalidEndpoint),
    }
}

#[cfg(windows)]
async fn stock_tailscale_pipe(
    name: &str,
    request: &[u8],
    max_body: usize,
) -> Result<RawResponse, TransportError> {
    use tokio::net::windows::named_pipe::ClientOptions;
    // No retry to an unprotected or caller-selected pipe. Busy/missing/denied
    // stock service is an honest observation refusal, not a false ready.
    let pipe = ClientOptions::new()
        .open(name)
        .map_err(|_| TransportError::Unavailable)?;
    stock_tailscale_exchange(pipe, request, max_body).await
}

#[cfg(any(windows, test))]
async fn stock_tailscale_exchange<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    mut pipe: S,
    request: &[u8],
    max_body: usize,
) -> Result<RawResponse, TransportError> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    // One total deadline, not one fresh timeout per byte/chunk. No worker,
    // process, indefinite blocking read or output capture left behind.
    tokio::time::timeout(IO_TIMEOUT, async {
        pipe.write_all(request)
            .await
            .map_err(|_| TransportError::Unavailable)?;
        pipe.flush()
            .await
            .map_err(|_| TransportError::Unavailable)?;
        let mut raw = Vec::new();
        let mut buf = [0_u8; 4096];
        let mut expected = None;
        loop {
            let read = pipe
                .read(&mut buf)
                .await
                .map_err(|_| TransportError::Unavailable)?;
            if read == 0 {
                if expected.is_some_and(|total| raw.len() != total) {
                    return Err(TransportError::Malformed);
                }
                break;
            }
            raw.extend_from_slice(&buf[..read]);
            if raw.len() > MAX_HEADER_BYTES + max_body + 4096 {
                return Err(TransportError::TooLarge);
            }
            if expected.is_none() {
                if let Some(end) = find_header_end(&raw) {
                    if end > MAX_HEADER_BYTES {
                        return Err(TransportError::TooLarge);
                    }
                    let (_, headers) = parse_head(&raw[..end])?;
                    if let Some(length) = content_length(&headers)? {
                        if headers.iter().any(|(key, _)| key == "transfer-encoding") {
                            return Err(TransportError::Malformed);
                        }
                        if length > max_body {
                            return Err(TransportError::TooLarge);
                        }
                        expected = Some(end + 4 + length);
                    }
                } else if raw.len() > MAX_HEADER_BYTES {
                    return Err(TransportError::TooLarge);
                }
            }
            if let Some(total) = expected {
                if raw.len() > total {
                    return Err(TransportError::Malformed);
                }
                if raw.len() == total {
                    break;
                }
            }
        }
        parse_response(&raw, max_body)
    })
    .await
    .map_err(|_| TransportError::Unavailable)?
}

fn loopback_request(
    base: &LoopbackHttpBase,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    max_body: usize,
) -> Result<RawResponse, TransportError> {
    let stream = connect_tcp(base.addr)?;
    let host = format!("{}:{}", base.host, base.addr.port());
    let request = build_request(method, path, &host, headers, body)?;
    exchange(stream, &request, max_body)
}

fn connect_tcp(addr: SocketAddr) -> Result<TcpStream, TransportError> {
    if !addr.ip().is_loopback() {
        return Err(TransportError::InvalidEndpoint);
    }
    let stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .map_err(|_| TransportError::Unavailable)?;
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    Ok(stream)
}

#[cfg(unix)]
fn connect_unix(path: &std::path::Path) -> Result<UnixStream, TransportError> {
    let stream = UnixStream::connect(path).map_err(|_| TransportError::Unavailable)?;
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    Ok(stream)
}

fn build_request(
    method: &str,
    path: &str,
    host: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Result<Vec<u8>, TransportError> {
    if !matches!(method, "GET" | "POST" | "DELETE")
        || !path.starts_with('/')
        || path.bytes().any(|b| b.is_ascii_control() || b == b' ')
    {
        return Err(TransportError::InvalidEndpoint);
    }
    let mut out =
        format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept: */*\r\n");
    for (name, value) in headers {
        if name.is_empty()
            || name.bytes().any(|b| b.is_ascii_control() || b == b' ')
            || value.bytes().any(|b| b.is_ascii_control())
        {
            return Err(TransportError::InvalidEndpoint);
        }
        out.push_str(name);
        out.push_str(": ");
        out.push_str(value);
        out.push_str("\r\n");
    }
    if let Some(body) = body {
        out.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    out.push_str("\r\n");
    let mut bytes = out.into_bytes();
    if let Some(body) = body {
        bytes.extend_from_slice(body);
    }
    Ok(bytes)
}

fn exchange<S: Read + Write>(
    mut stream: S,
    request: &[u8],
    max_body: usize,
) -> Result<RawResponse, TransportError> {
    stream
        .write_all(request)
        .map_err(|_| TransportError::Unavailable)?;
    stream.flush().map_err(|_| TransportError::Unavailable)?;
    let mut raw = Vec::new();
    let mut buffer = [0_u8; 4096];
    let mut expected: Option<usize> = None;
    loop {
        let read = stream
            .read(&mut buffer)
            .map_err(|_| TransportError::Unavailable)?;
        if read == 0 {
            break;
        }
        raw.extend_from_slice(&buffer[..read]);
        if raw.len() > MAX_HEADER_BYTES + max_body + 4096 {
            return Err(TransportError::TooLarge);
        }
        if expected.is_none() {
            if let Some(end) = find_header_end(&raw) {
                let (_, headers) = parse_head(&raw[..end])?;
                let body_start = end + 4;
                if let Some(length) = content_length(&headers)? {
                    if length > max_body {
                        return Err(TransportError::TooLarge);
                    }
                    expected = Some(body_start + length);
                }
            } else if raw.len() > MAX_HEADER_BYTES {
                return Err(TransportError::TooLarge);
            }
        }
        if let Some(total) = expected {
            if raw.len() >= total {
                raw.truncate(total);
                break;
            }
        }
    }
    parse_response(&raw, max_body)
}

fn find_header_end(raw: &[u8]) -> Option<usize> {
    raw.windows(4).position(|window| window == b"\r\n\r\n")
}

fn parse_head(head: &[u8]) -> Result<(u16, Vec<(String, String)>), TransportError> {
    let text = std::str::from_utf8(head).map_err(|_| TransportError::Malformed)?;
    let mut lines = text.split("\r\n");
    let status_line = lines.next().ok_or(TransportError::Malformed)?;
    let mut parts = status_line.split(' ');
    let version = parts.next().ok_or(TransportError::Malformed)?;
    if !version.starts_with("HTTP/1.") {
        return Err(TransportError::Malformed);
    }
    let status: u16 = parts
        .next()
        .ok_or(TransportError::Malformed)?
        .parse()
        .map_err(|_| TransportError::Malformed)?;
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line.split_once(':').ok_or(TransportError::Malformed)?;
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
    }
    Ok((status, headers))
}

fn content_length(headers: &[(String, String)]) -> Result<Option<usize>, TransportError> {
    let mut length = None;
    for (name, value) in headers {
        if name == "content-length" {
            let parsed: usize = value.parse().map_err(|_| TransportError::Malformed)?;
            if let Some(existing) = length {
                if existing != parsed {
                    return Err(TransportError::Malformed);
                }
            } else {
                length = Some(parsed);
            }
        }
    }
    Ok(length)
}

fn parse_response(raw: &[u8], max_body: usize) -> Result<RawResponse, TransportError> {
    let end = find_header_end(raw).ok_or(TransportError::Malformed)?;
    let (status, headers) = parse_head(&raw[..end])?;
    let body_raw = &raw[end + 4..];
    let chunked = headers.iter().any(|(name, value)| {
        name == "transfer-encoding" && value.to_ascii_lowercase().contains("chunked")
    });
    let body = if chunked {
        decode_chunked(body_raw, max_body)?
    } else {
        if body_raw.len() > max_body {
            return Err(TransportError::TooLarge);
        }
        body_raw.to_vec()
    };
    Ok(RawResponse {
        status,
        headers,
        body,
    })
}

fn decode_chunked(mut raw: &[u8], max_body: usize) -> Result<Vec<u8>, TransportError> {
    let mut out = Vec::new();
    loop {
        let line_end = raw
            .windows(2)
            .position(|window| window == b"\r\n")
            .ok_or(TransportError::Malformed)?;
        let size_text =
            std::str::from_utf8(&raw[..line_end]).map_err(|_| TransportError::Malformed)?;
        let size_text = size_text.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16).map_err(|_| TransportError::Malformed)?;
        raw = &raw[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if size > max_body.saturating_sub(out.len()) {
            return Err(TransportError::TooLarge);
        }
        if raw.len() < size + 2 {
            return Err(TransportError::Malformed);
        }
        out.extend_from_slice(&raw[..size]);
        if &raw[size..size + 2] != b"\r\n" {
            return Err(TransportError::Malformed);
        }
        raw = &raw[size + 2..];
    }
}

#[cfg(test)]
mod stock_tailscale_contract_tests {
    use super::*;

    #[test]
    fn stock_tailscale_framing_refuses_truncated_and_oversized_replies() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            let request = stock_tailscale_request("/localapi/v0/status").unwrap();
            for (reply, success) in [
                (
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}".as_slice(),
                    true,
                ),
                (
                    b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n{}".as_slice(),
                    false,
                ),
                (
                    b"HTTP/1.1 200 OK\r\nContent-Length: 999\r\n\r\n{}".as_slice(),
                    false,
                ),
                (
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n{}"
                        .as_slice(),
                    false,
                ),
                (
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n"
                        .as_slice(),
                    true,
                ),
            ] {
                let (client, mut daemon) = tokio::io::duplex(4096);
                let sent = request.clone();
                let peer = tokio::spawn(async move {
                    let mut read = vec![0; sent.len()];
                    daemon.read_exact(&mut read).await.unwrap();
                    assert_eq!(read, sent);
                    daemon.write_all(reply).await.unwrap();
                    daemon.shutdown().await.unwrap();
                });
                let result = stock_tailscale_exchange(client, &request, 24).await;
                peer.await.unwrap();
                assert_eq!(result.is_ok(), success);
                if let Ok(response) = result {
                    assert_eq!(response.status, 200);
                    assert_eq!(response.body, b"{}");
                }
            }
        });
    }

    #[cfg(windows)]
    #[test]
    fn stock_tailscale_adapter_uses_real_local_named_pipe_http_fixture() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::windows::named_pipe::ServerOptions;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            // Only this private test helper can accept a synthetic name. Never
            // connect to the actual vendor service in CI or load account data.
            let fixture = format!(
                r"\\.\pipe\comgu-tailscale-observer-test-{}",
                std::process::id()
            );
            let mut server = ServerOptions::new()
                .first_pipe_instance(true)
                .create(&fixture)
                .unwrap();
            let request = stock_tailscale_request("/localapi/v0/serve-config").unwrap();
            let expected = request.clone();
            let peer = tokio::spawn(async move {
                server.connect().await.unwrap();
                let mut got = vec![0; expected.len()];
                server.read_exact(&mut got).await.unwrap();
                assert_eq!(got, expected);
                server
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                    .await
                    .unwrap();
                // Keep the server handle alive until the client consumes the
                // response/closes. Dropping a Windows pipe can discard unread
                // buffered bytes even after a successful write.
                let mut closed = [0_u8; 1];
                let _ = tokio::time::timeout(IO_TIMEOUT, server.read(&mut closed)).await;
            });
            let response = stock_tailscale_pipe(&fixture, &request, 64).await.unwrap();
            peer.await.unwrap();
            assert_eq!(response.status, 200);
            assert_eq!(response.body, b"{}");
            assert_eq!(
                LocalApiEndpoint::production_default(),
                LocalApiEndpoint::WindowsStock
            );
        });
    }

    #[test]
    fn owner_preflight_does_not_inherit_observer_online_fallback() {
        let missing = LocalApiStatus::parse(
            br#"{"BackendState":"Running","Self":{"DNSName":"node.example.ts.net."}}"#,
        )
        .unwrap();
        assert!(matches!(missing.node(), Node::Running { .. }));
        assert!(matches!(missing.node_for_owner_preflight(), Node::Unknown));
        let wrong = LocalApiStatus::parse(br#"{"BackendState":"Running","Running":"yes","Self":{"Online":true,"DNSName":"node.example.ts.net."}}"#).unwrap();
        assert!(matches!(wrong.node_for_owner_preflight(), Node::Unknown));
        let explicit = LocalApiStatus::parse(br#"{"BackendState":"Running","Self":{"Online":true,"DNSName":"node.example.ts.net."}}"#).unwrap();
        assert!(matches!(
            explicit.node_for_owner_preflight(),
            Node::Running { .. }
        ));
    }

    #[test]
    fn owner_snapshot_rejects_unconditional_or_ambiguous_revisions() {
        let rev = "0".repeat(64);
        let get = |status, headers: &[(&str, &str)]| {
            conditional_snapshot(RawResponse {
                status,
                headers: headers
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                body: b"null".to_vec(),
            })
        };
        assert!(get(200, &[("etag", &rev), ("content-encoding", "identity")]).is_ok());
        assert!(get(200, &[]).is_err());
        assert!(get(304, &[("etag", &rev)]).is_err());
        assert!(get(200, &[("etag", &rev), ("etag", &rev)]).is_err());
        assert!(get(200, &[("etag", "weak")]).is_err());
        assert!(get(200, &[("etag", &rev), ("content-encoding", "gzip")]).is_err());
        assert!(
            get(
                200,
                &[
                    ("etag", &rev),
                    ("content-encoding", "identity"),
                    ("content-encoding", "identity")
                ]
            )
            .is_err()
        );
    }

    #[test]
    fn stock_tailscale_requests_are_fixed_read_only_and_omit_peers() {
        let request = stock_tailscale_request("/localapi/v0/status").unwrap();
        let text = String::from_utf8(request).unwrap();
        assert!(text.starts_with("GET /localapi/v0/status?peers=false HTTP/1.1\r\n"));
        assert!(text.contains("\r\nHost: local-tailscaled.sock\r\n"));
        assert!(text.contains("\r\nConnection: close\r\n"));
        for path in ["/localapi/v0/serve-config", "/localapi/v0/prefs"] {
            let text = String::from_utf8(stock_tailscale_request(path).unwrap()).unwrap();
            assert!(text.starts_with(&format!("GET {path} HTTP/1.1\r\n")));
        }
        assert_eq!(
            stock_tailscale_request("/localapi/v0/start"),
            Err(TransportError::InvalidEndpoint)
        );
        assert_eq!(
            stock_tailscale_request("/localapi/v0/status?peers=true"),
            Err(TransportError::InvalidEndpoint)
        );
    }
}
