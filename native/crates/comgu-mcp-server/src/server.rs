//! Loopback Core MCP listener.
//!
//! One listener bound to `127.0.0.1` on an ephemeral port serves the Core,
//! Desktop and Gemini combined tokenized paths. Every request passes the
//! v4.1.7 admission order: exact raw path credential, loopback Host, loopback
//! Origin (when present), bounded body, JSON media checks, then JSON-RPC
//! negotiation. Discovery exposure is monotonic for the lifetime of this
//! listener and live guards are evaluated per call.
//!
//! ChatGPT keeps the separate Core and Desktop surfaces. The Gemini combined
//! path registers the Core capability tools plus the Desktop tools on one
//! server and reports `serverInfo.name` `chat-on-steroids-gemini`.

use crate::descriptors;
use crate::http::{self, BodyError, DEFAULT_BODY_LIMIT, HeadError, Headers, RequestHead, Response};
use crate::request_id::normalize_request_id;
use crate::strict_json;
use crate::tools::{
    CoreBackend, CoreTool, DesktopBackend, DesktopTool, DesktopToolCall, LiveContext, ToolCall,
    ToolOutcome, UnavailableDesktopBackend, assess_desktop_live, assess_live,
    desktop_disabled_message, disabled_message, exposed_desktop_tools, exposed_tools,
};
use comgu_core_mcp_admission::{
    InvalidCredentialSet, Purpose, RouteCredentials, Surface as RouteSurface,
};
use comgu_core_mcp_envelope::{
    Body, Claim, Decision, Era, Id, InitParams, LEGACY_VERSIONS, MODERN_VERSION, MODERN_VERSIONS,
    Method, Rejection, Reply, Request, negotiate,
};
use comgu_mcp_discovery_cache::{
    DesktopPlacement, ExposureCache, ExposureSnapshot, Prerequisite, Surface as CacheSurface,
};
use serde_json::{Value, json};
use std::fmt;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};

const HEADER_TIMEOUT: Duration = Duration::from_secs(30);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
const DRAIN_TIMEOUT: Duration = Duration::from_millis(500);
const DRAIN_LIMIT: usize = 64 * 1024 * 1024;
const ACCEPT_POLL: Duration = Duration::from_millis(20);
const SHUTDOWN_DRAIN: Duration = Duration::from_secs(5);

const META_VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const META_CAPABILITIES_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const SERVER_INFO_META_KEY: &str = "io.modelcontextprotocol/serverInfo";

const INSTRUCTIONS: &str = "ComGu Core exposes approved files, patches and a terminal on this computer. Read before editing, stay inside the approved workspace roots, and use only the tools and permissions the app currently grants.";
const GEMINI_INSTRUCTIONS: &str = "ComGu Gemini exposes approved files, patches, a terminal, and desktop observation and control on this computer. Read before editing, stay inside the approved workspace roots, and use only the tools and permissions the app currently grants.";

/// Configuration for one MCP listener. The three tokens are the persisted
/// per-surface route credentials (Core, Desktop and the Gemini combined
/// route); they are validated by the admission crate and never logged.
pub struct McpServerConfig {
    credentials: RouteCredentials,
    core_path: String,
    desktop_path: String,
    gemini_path: String,
    server_version: String,
    body_limit: usize,
}

impl fmt::Debug for McpServerConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("McpServerConfig")
            .field("credentials", &"[redacted]")
            .field("server_version", &self.server_version)
            .field("body_limit", &self.body_limit)
            .finish()
    }
}

impl McpServerConfig {
    /// Validates the three independent 43-byte base64url route tokens.
    pub fn new(
        core_token: &str,
        desktop_token: &str,
        gemini_token: &str,
        server_version: impl Into<String>,
    ) -> Result<Self, InvalidCredentialSet> {
        let credentials = RouteCredentials::new(
            core_token.as_bytes(),
            desktop_token.as_bytes(),
            gemini_token.as_bytes(),
        )?;
        Ok(Self {
            credentials,
            core_path: format!("/mcp/core/{core_token}"),
            desktop_path: format!("/mcp/desktop/{desktop_token}"),
            gemini_path: format!("/mcp/gemini/{gemini_token}"),
            server_version: server_version.into(),
            body_limit: DEFAULT_BODY_LIMIT,
        })
    }

    #[must_use]
    pub fn with_body_limit(mut self, body_limit: usize) -> Self {
        self.body_limit = body_limit;
        self
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServerError {
    Bind,
    Runtime,
    Thread,
}

impl fmt::Display for ServerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Bind => "could not bind the loopback MCP listener",
            Self::Runtime => "could not start the MCP listener runtime",
            Self::Thread => "could not start the MCP listener thread",
        })
    }
}

impl std::error::Error for ServerError {}

/// A bound, running loopback listener. Dropping it stops the listener and
/// joins its thread.
pub struct RunningServer {
    port: u16,
    core_url: String,
    desktop_url: String,
    gemini_url: String,
    core_metadata_url: String,
    desktop_metadata_url: String,
    gemini_metadata_url: String,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl RunningServer {
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    #[must_use]
    pub fn core_url(&self) -> &str {
        &self.core_url
    }

    #[must_use]
    pub fn desktop_url(&self) -> &str {
        &self.desktop_url
    }

    #[must_use]
    pub fn gemini_url(&self) -> &str {
        &self.gemini_url
    }

    #[must_use]
    pub fn core_metadata_url(&self) -> &str {
        &self.core_metadata_url
    }

    #[must_use]
    pub fn desktop_metadata_url(&self) -> &str {
        &self.desktop_metadata_url
    }

    #[must_use]
    pub fn gemini_metadata_url(&self) -> &str {
        &self.gemini_metadata_url
    }

    pub fn stop(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        if let Some(sender) = self.shutdown.take() {
            let _ = sender.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

/// The MCP server: one listener, per-surface exposure caches, one Core
/// backend and one Desktop backend seam.
pub struct McpServer {
    config: McpServerConfig,
    live: Arc<dyn Fn() -> LiveContext + Send + Sync>,
    backend: Arc<dyn CoreBackend>,
    desktop_backend: Arc<dyn DesktopBackend>,
}

impl McpServer {
    pub fn new(
        config: McpServerConfig,
        live: impl Fn() -> LiveContext + Send + Sync + 'static,
        backend: impl CoreBackend,
    ) -> Self {
        Self {
            config,
            live: Arc::new(live),
            backend: Arc::new(backend),
            desktop_backend: Arc::new(UnavailableDesktopBackend),
        }
    }

    /// Replaces the default `TOOL_UNAVAILABLE` Desktop seam. The CUA adapter
    /// is not wired here; this exists so a future adapter (and tests) can
    /// supply the Desktop tool implementation.
    #[must_use]
    pub fn with_desktop_backend(mut self, backend: impl DesktopBackend) -> Self {
        self.desktop_backend = Arc::new(backend);
        self
    }

    /// Starts the listener on `127.0.0.1:0` on a dedicated thread with a
    /// current-thread Tokio runtime.
    pub fn start(self) -> Result<RunningServer, ServerError> {
        let core_path = self.config.core_path.clone();
        let desktop_path = self.config.desktop_path.clone();
        let gemini_path = self.config.gemini_path.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<u16, ServerError>>();
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("comgu-mcp-server".to_owned())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(_) => {
                        let _ = ready_tx.send(Err(ServerError::Runtime));
                        return;
                    }
                };
                runtime.block_on(async move {
                    let listener = match bind_loopback().await {
                        Ok(listener) => listener,
                        Err(error) => {
                            let _ = ready_tx.send(Err(error));
                            return;
                        }
                    };
                    let port = match listener.local_addr() {
                        Ok(address) => address.port(),
                        Err(_) => {
                            let _ = ready_tx.send(Err(ServerError::Bind));
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(port));
                    let context = Arc::new(ConnectionContext {
                        port,
                        config: self.config,
                        live: self.live,
                        backend: self.backend,
                        desktop_backend: self.desktop_backend,
                        cache: Mutex::new(ExposureCache::new(DesktopPlacement::Disabled)),
                        combined_cache: Mutex::new(ExposureCache::new(
                            DesktopPlacement::SeparateSurface,
                        )),
                    });
                    serve(listener, context, shutdown_rx).await;
                });
            })
            .map_err(|_| ServerError::Thread)?;
        let port = match ready_rx.recv() {
            Ok(Ok(port)) => port,
            Ok(Err(error)) => {
                let _ = thread.join();
                return Err(error);
            }
            Err(_) => {
                let _ = thread.join();
                return Err(ServerError::Thread);
            }
        };
        let base = format!("http://127.0.0.1:{port}");
        Ok(RunningServer {
            port,
            core_url: format!("{base}{core_path}"),
            desktop_url: format!("{base}{desktop_path}"),
            gemini_url: format!("{base}{gemini_path}"),
            core_metadata_url: format!("{base}/.well-known/oauth-protected-resource{core_path}"),
            desktop_metadata_url: format!(
                "{base}/.well-known/oauth-protected-resource{desktop_path}"
            ),
            gemini_metadata_url: format!(
                "{base}/.well-known/oauth-protected-resource{gemini_path}"
            ),
            shutdown: Some(shutdown_tx),
            thread: Some(thread),
        })
    }
}

async fn bind_loopback() -> Result<TcpListener, ServerError> {
    for attempt in 0..5u64 {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await {
            Ok(listener) => return Ok(listener),
            Err(error) => {
                let retryable = matches!(
                    error.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::AddrInUse
                );
                if !retryable || attempt == 4 {
                    return Err(ServerError::Bind);
                }
                tokio::time::sleep(Duration::from_millis(50 * (attempt + 1))).await;
            }
        }
    }
    Err(ServerError::Bind)
}

struct ConnectionContext {
    port: u16,
    config: McpServerConfig,
    live: Arc<dyn Fn() -> LiveContext + Send + Sync>,
    backend: Arc<dyn CoreBackend>,
    desktop_backend: Arc<dyn DesktopBackend>,
    cache: Mutex<ExposureCache>,
    combined_cache: Mutex<ExposureCache>,
}

impl ConnectionContext {
    fn server_info(&self, surface: RouteSurface) -> Value {
        let name = match surface {
            RouteSurface::Core => "chat-on-steroids-core",
            RouteSurface::Desktop => "chat-on-steroids-desktop",
            RouteSurface::Gemini => "chat-on-steroids-gemini",
        };
        json!({ "name": name, "version": self.config.server_version })
    }

    fn snapshot(&self, surface: RouteSurface, live: LiveContext) -> ExposureSnapshot {
        match surface {
            RouteSurface::Gemini => self
                .combined_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .build_for_request(CacheSurface::Gemini, live.capabilities),
            RouteSurface::Core | RouteSurface::Desktop => self
                .cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .build_for_request(cache_surface(surface), live.capabilities),
        }
    }
}

async fn serve(
    listener: TcpListener,
    context: Arc<ConnectionContext>,
    mut shutdown: tokio::sync::oneshot::Receiver<()>,
) {
    let mut tasks = tokio::task::JoinSet::new();
    loop {
        while tasks.try_join_next().is_some() {}
        let stop = match shutdown.try_recv() {
            Ok(()) => true,
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => true,
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => false,
        };
        if stop {
            break;
        }
        match tokio::time::timeout(ACCEPT_POLL, listener.accept()).await {
            Ok(Ok((stream, peer))) => {
                if !peer.ip().is_loopback() {
                    continue;
                }
                let context = Arc::clone(&context);
                tasks.spawn(async move {
                    handle_connection(stream, context).await;
                });
            }
            Ok(Err(_)) => {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Err(_) => {}
        }
    }
    drop(listener);
    let drain = async { while tasks.join_next().await.is_some() {} };
    if tokio::time::timeout(SHUTDOWN_DRAIN, drain).await.is_err() {
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
    }
}

async fn handle_connection(mut stream: TcpStream, context: Arc<ConnectionContext>) {
    let _ = stream.set_nodelay(true);
    let head_result = tokio::time::timeout(
        HEADER_TIMEOUT,
        http::read_head(&mut stream, http::HEADER_LIMIT),
    )
    .await;
    let (head_bytes, leftover) = match head_result {
        Ok(Ok(pair)) => pair,
        Ok(Err(HeadError::TooLarge)) => {
            let response = Response::json_error(431, "headers_too_large").draining();
            let _ = write_and_close(&mut stream, &response).await;
            return;
        }
        Ok(Err(_)) => return,
        Err(_) => {
            let response = Response::json_error(408, "timeout").draining();
            let _ = write_and_close(&mut stream, &response).await;
            return;
        }
    };
    let head = match http::parse_head(&head_bytes) {
        Ok(head) => head,
        Err(_) => {
            let response = Response::json_error(400, "bad_request");
            let _ = write_and_close(&mut stream, &response).await;
            return;
        }
    };
    let response = match tokio::time::timeout(
        REQUEST_TIMEOUT,
        handle_request(&context, &mut stream, &head, leftover),
    )
    .await
    {
        Ok(response) => response,
        Err(_) => Response::json_error(408, "timeout").draining(),
    };
    let _ = write_and_close(&mut stream, &response).await;
}

async fn write_and_close(stream: &mut TcpStream, response: &Response) -> std::io::Result<()> {
    http::write_response(stream, response).await?;
    let _ = stream.shutdown().await;
    if response.drain {
        let _ = tokio::time::timeout(DRAIN_TIMEOUT, http::drain(stream, DRAIN_LIMIT)).await;
    }
    Ok(())
}

async fn handle_request(
    context: &ConnectionContext,
    stream: &mut TcpStream,
    head: &RequestHead,
    leftover: Vec<u8>,
) -> Response {
    let path = match head.target.split_once('?') {
        Some((path, _)) => path,
        None => head.target.as_str(),
    };
    let admitted = match context.config.credentials.admit_path(path.as_bytes()) {
        Ok(admitted) => admitted,
        Err(_) => return Response::json_error(404, "not_found"),
    };
    if let Some(response) = ambiguous_headers(&head.headers) {
        return response;
    }
    if let Err(response) = check_host_origin(context.port, &head.headers) {
        return response;
    }
    if admitted.purpose() == Purpose::ProtectedResourceMetadata {
        let base_path = path
            .strip_prefix("/.well-known/oauth-protected-resource")
            .unwrap_or(path);
        let resource_name = match admitted.surface() {
            RouteSurface::Core => "ComGu Core",
            RouteSurface::Desktop => "ComGu Desktop",
            RouteSurface::Gemini => "ComGu Gemini",
        };
        let body = json!({
            "resource": format!("http://127.0.0.1:{}{}", context.port, base_path),
            "resource_name": resource_name,
            "authorization_servers": [],
            "scopes_supported": [],
        });
        return Response::json(200, &body).with_header("Cache-Control", "no-store");
    }
    if head.method != "POST" {
        return Response::json_error(405, "method_not_allowed").with_header("Allow", "POST");
    }
    if head.headers.get("transfer-encoding").is_none() {
        if let Some(raw) = head.headers.get("content-length") {
            if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
                return Response::json_error(400, "bad_request");
            }
            match raw.parse::<usize>() {
                Ok(length) if length <= context.config.body_limit => {}
                _ => return Response::json_error(413, "payload_too_large").draining(),
            }
        }
    }
    if let Some(expect) = head.headers.get("expect") {
        if expect.eq_ignore_ascii_case("100-continue") {
            if stream
                .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
                .await
                .is_err()
                || stream.flush().await.is_err()
            {
                return Response::empty(400);
            }
        } else {
            return Response::json_error(417, "expectation_failed");
        }
    }
    let body = match tokio::time::timeout(
        REQUEST_TIMEOUT,
        http::read_body(stream, leftover, &head.headers, context.config.body_limit),
    )
    .await
    {
        Ok(Ok(body)) => body,
        Ok(Err(BodyError::TooLarge)) => {
            return Response::json_error(413, "payload_too_large").draining();
        }
        Ok(Err(_)) => return Response::json_error(400, "bad_request"),
        Err(_) => return Response::json_error(408, "timeout").draining(),
    };
    let content_type = match single_header(&head.headers, "content-type") {
        Ok(Some(value)) => value,
        Ok(None) => return Response::json_error(415, "unsupported_media_type"),
        Err(()) => return Response::json_error(400, "bad_request"),
    };
    if !is_json_content_type(content_type) {
        return Response::json_error(415, "unsupported_media_type");
    }
    let accept = match single_header(&head.headers, "accept") {
        Ok(Some(value)) => value,
        Ok(None) => return Response::json_error(406, "not_acceptable"),
        Err(()) => return Response::json_error(400, "bad_request"),
    };
    if !accepts_mcp(accept) {
        return Response::json_error(406, "not_acceptable");
    }
    handle_mcp(context, admitted.surface(), &head.headers, &body).await
}

fn ambiguous_headers(headers: &Headers) -> Option<Response> {
    for name in [
        "host",
        "content-length",
        "transfer-encoding",
        "content-type",
        "accept",
        "origin",
        "mcp-protocol-version",
        "mcp-method",
        "mcp-name",
        "expect",
    ] {
        if headers.count(name) > 1 {
            return Some(Response::json_error(400, "bad_request"));
        }
    }
    None
}

fn single_header<'a>(headers: &'a Headers, name: &str) -> Result<Option<&'a str>, ()> {
    let mut values = headers.all(name).into_iter();
    let first = values.next();
    if values.next().is_some() {
        return Err(());
    }
    Ok(first)
}

fn check_host_origin(port: u16, headers: &Headers) -> Result<(), Response> {
    let host = match single_header(headers, "host") {
        Ok(Some(host)) => host,
        _ => return Err(Response::json_error(400, "bad_request")),
    };
    if !host_is_loopback(host, port) {
        return Err(Response::json_error(403, "forbidden_host"));
    }
    match single_header(headers, "origin") {
        Ok(None) => Ok(()),
        Ok(Some(origin)) => {
            if origin_is_loopback(origin) {
                Ok(())
            } else {
                Err(Response::json_error(403, "forbidden_origin"))
            }
        }
        Err(()) => Err(Response::json_error(400, "bad_request")),
    }
}

fn split_host_port(value: &str) -> Option<(&str, Option<&str>)> {
    if let Some(rest) = value.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        if after.is_empty() {
            return Some((host, None));
        }
        let port = after.strip_prefix(':')?;
        return Some((host, Some(port)));
    }
    match value.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => Some((host, Some(port))),
        Some(_) => None,
        None => Some((value, None)),
    }
}

fn loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}

fn host_is_loopback(value: &str, port: u16) -> bool {
    let value = value.trim();
    let Some((host, port_part)) = split_host_port(value) else {
        return false;
    };
    if !loopback_host(host) {
        return false;
    }
    match port_part {
        None => true,
        Some(port_text) => port_text.parse::<u16>().ok() == Some(port),
    }
}

fn origin_is_loopback(value: &str) -> bool {
    let value = value.trim();
    let rest = match value
        .strip_prefix("http://")
        .or_else(|| value.strip_prefix("https://"))
    {
        Some(rest) => rest,
        None => return false,
    };
    if rest.is_empty()
        || rest.contains('/')
        || rest.contains('?')
        || rest.contains('#')
        || rest.contains('@')
    {
        return false;
    }
    let Some((host, port_part)) = split_host_port(rest) else {
        return false;
    };
    if !loopback_host(host) {
        return false;
    }
    match port_part {
        None => true,
        Some(port_text) => port_text.parse::<u16>().is_ok(),
    }
}

fn is_json_content_type(value: &str) -> bool {
    value
        .split(';')
        .next()
        .map(str::trim)
        .is_some_and(|media| media.eq_ignore_ascii_case("application/json"))
}

fn accepts_mcp(value: &str) -> bool {
    let mut json = false;
    let mut sse = false;
    for part in value.split(',') {
        let media = part.split(';').next().unwrap_or("").trim();
        if media.eq_ignore_ascii_case("application/json") {
            json = true;
        }
        if media.eq_ignore_ascii_case("text/event-stream") {
            sse = true;
        }
    }
    json && sse
}

fn cache_surface(surface: RouteSurface) -> CacheSurface {
    match surface {
        RouteSurface::Core => CacheSurface::Core,
        RouteSurface::Desktop => CacheSurface::Desktop,
        RouteSurface::Gemini => CacheSurface::Gemini,
    }
}

fn encode_id(id: Id<'_>) -> Value {
    match id {
        Id::Integer(value) => json!(value),
        Id::String(value) => json!(value),
    }
}

fn rpc_success(id: Id<'_>, result: Value, modern: bool) -> Response {
    let value = json!({ "jsonrpc": "2.0", "id": encode_id(id), "result": result });
    if modern {
        Response::json(200, &value)
    } else {
        Response::sse(200, &value)
    }
}

fn rpc_error(id: Id<'_>, code: i32, message: &str, modern: bool) -> Response {
    let value = json!({
        "jsonrpc": "2.0",
        "id": encode_id(id),
        "error": { "code": code, "message": message },
    });
    if modern {
        Response::json(200, &value)
    } else {
        Response::sse(200, &value)
    }
}

fn protocol_error(status: u16, id: Option<Id<'_>>, code: i32, message: &str) -> Response {
    let value = json!({
        "jsonrpc": "2.0",
        "id": id.map_or(Value::Null, encode_id),
        "error": { "code": code, "message": message },
    });
    Response::json(status, &value)
}

fn rejection_message(reason: Rejection) -> &'static str {
    match reason {
        Rejection::InvalidRpc => "Invalid Request",
        Rejection::HeaderMismatch => "Header mismatch",
        Rejection::InvalidEnvelope => "Invalid envelope",
        Rejection::UnsupportedRevision => "Unsupported protocol revision",
        Rejection::InvalidLegacyHeader => "Invalid legacy protocol header",
        Rejection::BadLegacyInitializeParams => "Invalid initialize params",
        Rejection::UnknownLegacyMethod | Rejection::UnknownModernMethod => "Method not found",
    }
}

fn claim_from_params(params: Option<&serde_json::Map<String, Value>>) -> Claim<'_> {
    let Some(params) = params else {
        return Claim::Absent;
    };
    let Some(meta) = params.get("_meta") else {
        return Claim::Absent;
    };
    let Value::Object(meta) = meta else {
        return Claim::Invalid;
    };
    match meta.get(META_VERSION_KEY) {
        None => Claim::Absent,
        Some(Value::String(version)) => {
            if matches!(meta.get(META_CAPABILITIES_KEY), Some(Value::Object(_))) {
                Claim::Version(version.as_str())
            } else {
                Claim::Invalid
            }
        }
        Some(_) => Claim::Invalid,
    }
}

fn init_params(params: Option<&serde_json::Map<String, Value>>) -> InitParams<'_> {
    let Some(params) = params else {
        return InitParams::Malformed;
    };
    let Some(Value::String(version)) = params.get("protocolVersion") else {
        return InitParams::Malformed;
    };
    let Some(Value::Object(_)) = params.get("capabilities") else {
        return InitParams::Malformed;
    };
    let Some(Value::Object(client)) = params.get("clientInfo") else {
        return InitParams::Malformed;
    };
    let name_ok = client
        .get("name")
        .and_then(Value::as_str)
        .is_some_and(|name| !name.is_empty());
    let version_ok = client
        .get("version")
        .and_then(Value::as_str)
        .is_some_and(|version| !version.is_empty());
    if name_ok && version_ok {
        InitParams::Valid {
            requested_version: version,
        }
    } else {
        InitParams::Malformed
    }
}

async fn handle_mcp(
    context: &ConnectionContext,
    surface: RouteSurface,
    headers: &Headers,
    body: &[u8],
) -> Response {
    let value = match strict_json::parse(body) {
        Ok(value) => value,
        Err(_) => return Response::json_error(400, "invalid_json"),
    };
    let Some(object) = value.as_object() else {
        return protocol_error(400, None, -32600, "Invalid Request");
    };
    let jsonrpc_ok = object.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
    let id: Option<Id<'_>> = match object.get("id") {
        None => None,
        Some(Value::Number(number)) => match number.as_i64() {
            Some(integer) => Some(Id::Integer(integer)),
            None => return protocol_error(400, None, -32600, "Invalid Request"),
        },
        Some(Value::String(text)) => Some(Id::String(text.as_str())),
        Some(_) => return protocol_error(400, None, -32600, "Invalid Request"),
    };
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return protocol_error(400, id, -32600, "Invalid Request");
    };
    if !jsonrpc_ok {
        return protocol_error(400, id, -32600, "Invalid Request");
    }
    let params = object.get("params").and_then(Value::as_object);
    if method == "tools/call" {
        return handle_tools_call(context, surface, headers, id, params).await;
    }
    if object
        .get("params")
        .is_some_and(|value| !value.is_object() && !value.is_null())
    {
        return protocol_error(400, id, -32602, "Invalid params");
    }
    let claim = claim_from_params(params);
    let envelope_method = match method {
        "initialize" => Method::Initialize(init_params(params)),
        "tools/list" => Method::ListTools,
        "server/discover" => Method::Discover,
        "ping" => Method::Ping,
        "notifications/initialized" => Method::LegacyInitialized,
        other => Method::Unsupported(other),
    };
    let protocol_header = headers.get("mcp-protocol-version");
    let method_header = headers.get("mcp-method");
    let body = match id {
        Some(id) => Body::Request {
            id,
            method: envelope_method,
        },
        None => Body::Notification {
            method: envelope_method,
        },
    };
    let decision = negotiate(Request {
        body,
        claim,
        protocol_header,
        method_header,
    });
    match decision {
        Decision::Reply { id, reply } => {
            let live = (context.live)();
            let snapshot = context.snapshot(surface, live);
            let server_info = context.server_info(surface);
            let instructions = match surface {
                RouteSurface::Gemini => GEMINI_INSTRUCTIONS,
                RouteSurface::Core | RouteSurface::Desktop => INSTRUCTIONS,
            };
            match reply {
                Reply::Initialized { version } => {
                    let result = json!({
                        "protocolVersion": version,
                        "serverInfo": server_info,
                        "capabilities": { "tools": { "listChanged": true } },
                        "instructions": instructions,
                    });
                    rpc_success(id, result, false)
                }
                Reply::ListTools(era) => {
                    let modern = matches!(era, Era::Modern);
                    let tools: Vec<Value> = match surface {
                        RouteSurface::Core => exposed_tools(snapshot)
                            .into_iter()
                            .map(descriptors::descriptor)
                            .collect(),
                        RouteSurface::Desktop => exposed_desktop_tools(snapshot)
                            .into_iter()
                            .map(descriptors::desktop_descriptor)
                            .collect(),
                        RouteSurface::Gemini => {
                            let mut tools: Vec<Value> = exposed_tools(snapshot)
                                .into_iter()
                                .map(descriptors::descriptor)
                                .collect();
                            tools.extend(
                                exposed_desktop_tools(snapshot)
                                    .into_iter()
                                    .map(descriptors::desktop_descriptor),
                            );
                            tools
                        }
                    };
                    let mut result = json!({ "tools": tools });
                    if modern {
                        result["resultType"] = json!("complete");
                        result["ttlMs"] = json!(0);
                        result["cacheScope"] = json!("private");
                        result["_meta"] = json!({ SERVER_INFO_META_KEY: server_info });
                    }
                    rpc_success(id, result, modern)
                }
                Reply::Discover { supported_versions } => {
                    let result = json!({
                        "supportedVersions": supported_versions,
                        "capabilities": { "tools": { "listChanged": true } },
                        "instructions": instructions,
                        "resultType": "complete",
                        "ttlMs": 0,
                        "cacheScope": "private",
                        "_meta": { SERVER_INFO_META_KEY: server_info },
                    });
                    rpc_success(id, result, true)
                }
                Reply::Pong => rpc_success(id, json!({}), false),
            }
        }
        Decision::Reject { id, reason } => protocol_error(
            reason.http_status(),
            id,
            reason.code(),
            rejection_message(reason),
        ),
        Decision::NoBody202 => Response::empty(202),
        Decision::OutsideSlice => {
            if id.is_none() {
                Response::empty(202)
            } else {
                protocol_error(400, id, -32600, "Invalid Request")
            }
        }
    }
}

async fn handle_tools_call(
    context: &ConnectionContext,
    surface: RouteSurface,
    headers: &Headers,
    id: Option<Id<'_>>,
    params: Option<&serde_json::Map<String, Value>>,
) -> Response {
    let Some(id) = id else {
        return Response::empty(202);
    };
    let Some(params) = params else {
        return protocol_error(400, Some(id), -32602, "Invalid params");
    };
    if params
        .keys()
        .any(|key| !matches!(key.as_str(), "name" | "arguments" | "_meta"))
    {
        return protocol_error(400, Some(id), -32602, "Invalid params");
    }
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return protocol_error(400, Some(id), -32602, "Invalid params");
    };
    let arguments = match params.get("arguments") {
        None => &Value::Null,
        Some(value @ Value::Object(_)) => value,
        Some(_) => return protocol_error(400, Some(id), -32602, "Invalid params"),
    };
    let claim = claim_from_params(Some(params));
    let protocol_header = headers.get("mcp-protocol-version");
    let method_header = headers.get("mcp-method");
    let name_header = headers.get("mcp-name");
    let modern = match claim {
        Claim::Invalid => return protocol_error(400, Some(id), -32602, "Invalid envelope"),
        Claim::Absent => {
            if protocol_header
                .map(|header| header.trim_matches([' ', '\t']))
                .is_some_and(|header| header >= MODERN_VERSION)
            {
                return protocol_error(400, Some(id), -32602, "Invalid envelope");
            }
            if let Some(header) = protocol_header {
                let header = header.trim_matches([' ', '\t']);
                if !LEGACY_VERSIONS.contains(&header) {
                    return protocol_error(400, None, -32000, "Invalid legacy protocol header");
                }
            }
            false
        }
        Claim::Version(version) => {
            let header = protocol_header.map(|value| value.trim_matches([' ', '\t']));
            let method_header = method_header.map(|value| value.trim_matches([' ', '\t']));
            let name_header = name_header.map(|value| value.trim_matches([' ', '\t']));
            if header.is_some_and(|value| value != version)
                || method_header.is_some_and(|value| value != "tools/call")
                || name_header.is_some_and(|value| value != name)
            {
                return protocol_error(400, Some(id), -32020, "Header mismatch");
            }
            if !MODERN_VERSIONS.contains(&version) {
                return protocol_error(400, Some(id), -32022, "Unsupported protocol revision");
            }
            if header.is_none() || method_header.is_none() || name_header.is_none() {
                return protocol_error(400, Some(id), -32020, "Header mismatch");
            }
            true
        }
    };
    let live = (context.live)();
    let snapshot = context.snapshot(surface, live);
    let resolved = match surface {
        RouteSurface::Core => CoreTool::from_name(name).map(ResolvedTool::Core),
        RouteSurface::Desktop => DesktopTool::from_name(name).map(ResolvedTool::Desktop),
        RouteSurface::Gemini => CoreTool::from_name(name)
            .map(ResolvedTool::Core)
            .or_else(|| DesktopTool::from_name(name).map(ResolvedTool::Desktop)),
    };
    let Some(resolved) = resolved else {
        return rpc_error(id, -32602, &format!("Tool {name} not found"), modern);
    };
    let server_info = context.server_info(surface);
    match resolved {
        ResolvedTool::Core(tool) => match assess_live(snapshot, tool, live) {
            Prerequisite::NotRegistered => {
                rpc_error(id, -32602, &format!("Tool {name} not found"), modern)
            }
            Prerequisite::DisabledByLiveCapability => {
                let outcome = ToolOutcome::error(disabled_message(tool));
                rpc_success(id, outcome.to_result(modern, &server_info), modern)
            }
            Prerequisite::NeedsDispatchAuthorization => {
                let request_id = normalize_request_id(&headers.all("x-request-id"));
                let outcome = context
                    .backend
                    .call(ToolCall {
                        tool,
                        arguments,
                        request_id: request_id.as_deref(),
                        live,
                    })
                    .await;
                rpc_success(id, outcome.to_result(modern, &server_info), modern)
            }
        },
        ResolvedTool::Desktop(tool) => match assess_desktop_live(snapshot, tool, live) {
            Prerequisite::NotRegistered => {
                rpc_error(id, -32602, &format!("Tool {name} not found"), modern)
            }
            Prerequisite::DisabledByLiveCapability => {
                let outcome = ToolOutcome::error(desktop_disabled_message(tool));
                rpc_success(id, outcome.to_result(modern, &server_info), modern)
            }
            Prerequisite::NeedsDispatchAuthorization => {
                let request_id = normalize_request_id(&headers.all("x-request-id"));
                let outcome = context
                    .desktop_backend
                    .call(DesktopToolCall {
                        tool,
                        arguments,
                        request_id: request_id.as_deref(),
                        live,
                    })
                    .await;
                rpc_success(id, outcome.to_result(modern, &server_info), modern)
            }
        },
    }
}

enum ResolvedTool {
    Core(CoreTool),
    Desktop(DesktopTool),
}
