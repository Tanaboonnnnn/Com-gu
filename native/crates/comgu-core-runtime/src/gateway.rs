//! Gemini OAuth gateway wiring: loopback `/mcp` proxy to the Core MCP server.
//!
//! The gateway listener binds `127.0.0.1` and forwards authenticated `/mcp`
//! requests to the Core's Gemini combined surface over loopback HTTP. The
//! proxy never logs the tokenized route path, the bearer token or the body.

use crate::connections::{
    ConnectionStatus, ConnectionsState, GATEWAY_STATE_DIR, GeminiGatewayConfig, TailscaleConfig,
    set_gateway,
};
use crate::log::BoundedLog;
use comgu_gemini_gateway::gateway::AuthenticatedProxyAuthority;
use comgu_gemini_gateway::{
    BoxFuture, GatewayConfig, GatewayError, McpProxy, PairingGrant, ProxyRequest, ProxyResponse,
    RestoreOptions, RunningGateway,
};
use comgu_mcp_server::RunningServer;
use comgu_mcp_server::server::AuthenticatedGeminiDesktopHandle;
use comgu_tunnel::LoopbackTarget;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PROXY_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const PROXY_IO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE_HEAD_BYTES: usize = 64 * 1024;
const MAX_RESPONSE_BODY_BYTES: usize = 16 * 1024 * 1024;
const FORWARDED_MCP_HEADERS: [&str; 3] = ["mcp-protocol-version", "mcp-method", "mcp-name"];

pub(crate) type RetainedGatewayOwner<'a> = (
    &'a Arc<comgu_profile::ProfileLease>,
    &'a [(String, std::path::PathBuf)],
);

#[cfg(target_os = "linux")]
mod retained_route {
    use super::*;
    use crate::{Settings, settings::TailscaleSettings};
    use comgu_gemini_gateway::RouteRecord;
    use comgu_tunnel::{LocalApiClient, LocalListener, TailscaleStatus, classify_issuer};
    use std::{
        fs::File,
        os::fd::AsRawFd,
        path::PathBuf,
        sync::{
            Weak,
            atomic::{AtomicBool, Ordering},
        },
    };

    // The saved route is pinned to the actual leased directory, exact bytes,
    // approved single workspace and owner enablement. The original
    // PairingGrant separately pins the live filesystem/capability scope.
    struct RetainedArea {
        profile: PathBuf,
        lease: Weak<comgu_profile::ProfileLease>,
        directory: File,
        route: Vec<u8>,
        root: String,
        tailscale: Option<TailscaleSettings>,
        states: Arc<Mutex<ConnectionsState>>,
        mapping_current: Arc<AtomicBool>,
    }

    impl RetainedArea {
        fn held_path(&self) -> PathBuf {
            PathBuf::from(format!("/proc/self/fd/{}", self.directory.as_raw_fd()))
        }

        fn current(&self) -> bool {
            let Some(lease) = self.lease.upgrade() else {
                return false;
            };
            if !lease.owns_zrok_profile(&self.profile) {
                return false;
            }
            let Ok(Some(named)) = lease.open_retained_gemini_dir() else {
                return false;
            };
            let (Ok(named), Ok(held)) =
                (rustix::fs::fstat(named), rustix::fs::fstat(&self.directory))
            else {
                return false;
            };
            if (named.st_dev, named.st_ino) != (held.st_dev, held.st_ino)
                || RunningGateway::read_retained_owner_route(&self.held_path()).as_ref()
                    != Ok(&self.route)
            {
                return false;
            }
            let Ok(settings) = Settings::load(&self.profile) else {
                return false;
            };
            let mut roots = settings.approved_roots.iter().filter(|r| r.gemini != "off");
            settings.connections.gemini_gateway
                && roots.next().is_some_and(|r| r.alias == self.root)
                && roots.next().is_none()
                && !settings
                    .approved_roots
                    .iter()
                    .any(|r| overlaps(&self.profile, &r.path))
                && self.tailscale.as_ref().is_none_or(|saved| {
                    self.mapping_current.load(Ordering::Acquire)
                        && settings.connections.tailscale
                        && &settings.connection_settings.tailscale == saved
                        // No duplicate LocalAPI polling per MCP action. The
                        // existing observation worker reports missing/private/
                        // changed maps; an observed refusal closes this proof.
                        && self.states.lock().is_ok_and(|state| state.tailscale == ConnectionStatus::running("tailscale serve mapping matches"))
                })
        }
    }

    fn overlaps(profile: &Path, other: &Path) -> bool {
        profile.starts_with(other) || other.starts_with(profile)
    }

    #[allow(clippy::too_many_arguments)] // retained owner/observer authority
    pub(super) fn restore(
        config: GeminiGatewayConfig,
        grant: PairingGrant,
        profile: &Path,
        server: &RunningServer,
        owner: RetainedGatewayOwner<'_>,
        active_observer: Option<&TailscaleConfig>,
        states: &Arc<Mutex<ConnectionsState>>,
        mapping_current: Arc<AtomicBool>,
    ) -> Result<RunningGateway, GatewayError> {
        let (lease, roots) = owner;
        if !lease.owns_zrok_profile(profile)
            || !grant.is_current()
            || roots.iter().any(|(_, path)| {
                std::fs::canonicalize(path).map_or(true, |path| overlaps(profile, &path))
            })
        {
            return Err(GatewayError::RetainedPairRequired);
        }
        let directory = lease
            .open_retained_gemini_dir()
            .map_err(|_| GatewayError::RouteMismatch)?
            .ok_or(GatewayError::NoRoute)?;
        let directory = File::from(directory);
        let path = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()));
        let bytes = RunningGateway::read_retained_owner_route(&path)?;
        let record = RouteRecord::parse(&bytes).map_err(|_| GatewayError::RouteMismatch)?;
        let settings = Settings::load(profile).map_err(|_| GatewayError::RetainedPairRequired)?;
        let mut approved = settings.approved_roots.iter().filter(|r| r.gemini != "off");
        if !settings.connections.gemini_gateway
            || !approved
                .next()
                .is_some_and(|r| r.alias == record.selected_root)
            || approved.next().is_some()
            || settings
                .approved_roots
                .iter()
                .any(|r| overlaps(profile, &r.path))
        {
            return Err(GatewayError::RetainedPairRequired);
        }
        // Do not silently claim or establish a Tailscale mapping. Existing
        // owner-enabled saved observation must match the exact route, and
        // read-only provider evidence must prove the same existing public map.
        let tailscale = if classify_issuer(&record.issuer).is_some() {
            let observer = settings
                .connection_config()
                .tailscale
                .ok_or(GatewayError::RouteMismatch)?;
            let active = active_observer.ok_or(GatewayError::RouteMismatch)?;
            if active.endpoint != observer.endpoint
                || active.route.canonical_issuer() != observer.route.canonical_issuer()
                || active.route.selected_root() != observer.route.selected_root()
                || active.route.port() != observer.route.port()
                || observer.route.canonical_issuer() != record.issuer
                || observer.route.selected_root() != record.selected_root
                || observer.route.port() != record.port
                || !matches!(
                    LocalApiClient::new(observer.endpoint)
                        .classify(&observer.route, LocalListener::NoOwnerPortFree),
                    Ok(TailscaleStatus::NeedsVerification {
                        mapped: true,
                        foreground: false
                    })
                )
            {
                return Err(GatewayError::RouteMismatch);
            }
            // The same observer starts immediately after the restored
            // listener. Before it starts, use only this actual fresh read.
            crate::connections::set_tailscale(
                states,
                ConnectionStatus::running("tailscale serve mapping matches"),
            );
            Some(settings.connection_settings.tailscale)
        } else {
            None
        };
        let area = Arc::new(RetainedArea {
            profile: profile.to_path_buf(),
            lease: Arc::downgrade(lease),
            directory,
            route: bytes,
            root: record.selected_root.clone(),
            tailscale,
            states: Arc::clone(states),
            mapping_current,
        });
        let owned_path = area.held_path();
        if !area.current() || !grant.is_current() {
            return Err(GatewayError::RetainedPairRequired);
        }
        let retired = AtomicBool::new(false);
        let exact_grant = PairingGrant::new(grant.digest(), move || {
            if retired.load(Ordering::Acquire) {
                return false;
            }
            let valid = grant.is_current() && area.current();
            if !valid {
                retired.store(true, Ordering::Release);
            }
            valid && !retired.load(Ordering::Acquire)
        });
        let target =
            LoopbackTarget::parse(server.gemini_url()).map_err(|_| GatewayError::InvalidRoute)?;
        let proxy: Arc<dyn McpProxy> = Arc::new(
            CoreMcpProxy::new(target, exact_grant)
                .with_authenticated_desktop(server.authenticated_gemini_desktop()),
        );
        RunningGateway::restore_retained_owner_route(
            &owned_path,
            &record.selected_root,
            proxy,
            RestoreOptions {
                port_override: None,
                pin_style: config.pin_style,
                clock: config.clock,
            },
        )
    }
}

pub(crate) struct GatewayProvider {
    gateway: RunningGateway,
}

impl GatewayProvider {
    pub(crate) fn start(
        config: GeminiGatewayConfig,
        grant: Option<PairingGrant>,
        profile: &Path,
        server: &RunningServer,
        state: &Arc<Mutex<ConnectionsState>>,
        log: &BoundedLog,
    ) -> Option<Self> {
        let Some(target) = LoopbackTarget::parse(server.gemini_url()).ok() else {
            update_gateway(
                state,
                ConnectionStatus::refused("gemini loopback target refused"),
                log,
            );
            return None;
        };
        let Some(grant) = grant else {
            update_gateway(
                state,
                ConnectionStatus::refused("gemini workspace grant unavailable"),
                log,
            );
            return None;
        };
        let proxy: Arc<dyn McpProxy> = Arc::new(
            CoreMcpProxy::new(target, grant)
                .with_authenticated_desktop(server.authenticated_gemini_desktop()),
        );
        let state_dir = profile.join(GATEWAY_STATE_DIR);
        let result = match config.route {
            Some(route) => {
                let mut gateway_config = GatewayConfig::new(route, config.port, &state_dir)
                    .with_pin_style(config.pin_style);
                if let Some(clock) = config.clock {
                    gateway_config = gateway_config.with_clock(clock);
                }
                RunningGateway::start(gateway_config, proxy)
            }
            None => RunningGateway::restore(
                &state_dir,
                proxy,
                RestoreOptions {
                    port_override: Some(config.port),
                    pin_style: config.pin_style,
                    clock: config.clock,
                },
            ),
        };
        Self::report_start(result, state, log)
    }

    #[allow(clippy::too_many_arguments)] // existing owner lease and exact observer
    pub(crate) fn start_retained(
        config: GeminiGatewayConfig,
        grant: Option<PairingGrant>,
        profile: &Path,
        server: &RunningServer,
        state: &Arc<Mutex<ConnectionsState>>,
        log: &BoundedLog,
        owner: Option<RetainedGatewayOwner<'_>>,
        observer: Option<&TailscaleConfig>,
        mapping_current: Option<Arc<std::sync::atomic::AtomicBool>>,
    ) -> Option<Self> {
        let result = match (grant, owner, mapping_current) {
            #[cfg(target_os = "linux")]
            (Some(grant), Some(owner), Some(mapping_current)) => retained_route::restore(
                config,
                grant,
                profile,
                server,
                owner,
                observer,
                state,
                mapping_current,
            ),
            // Generic legacy directories on other platforms do not carry a
            // held owner proof. Never silently bind their external port.
            #[cfg(not(target_os = "linux"))]
            (Some(_), Some(_), Some(_)) => {
                let _ = (config, profile, server, observer);
                Err(GatewayError::RetainedPairRequired)
            }
            _ => Err(GatewayError::NoRoute),
        };
        Self::report_start(result, state, log)
    }

    fn report_start(
        result: Result<RunningGateway, GatewayError>,
        state: &Arc<Mutex<ConnectionsState>>,
        log: &BoundedLog,
    ) -> Option<Self> {
        match result {
            Ok(gateway) => {
                let port = gateway.port();
                let grant_reset = gateway.grant_reset();
                if grant_reset {
                    log.event("gemini_pairing_revoked", "reason=grant_changed");
                }
                update_gateway(
                    state,
                    ConnectionStatus::running(if grant_reset {
                        "Gemini connector pairing was revoked because the Gemini grant changed — re-pair"
                    } else {
                        "gemini gateway listening"
                    }),
                    log,
                );
                log.event("gateway_started", &format!("port={port}"));
                Some(Self { gateway })
            }
            Err(error) => {
                let reason = gateway_reason(error);
                update_gateway(state, ConnectionStatus::refused(reason), log);
                log.event("gateway_refused", &format!("reason={reason}"));
                None
            }
        }
    }

    pub(crate) fn gateway(&self) -> &RunningGateway {
        &self.gateway
    }

    pub(crate) fn port(&self) -> u16 {
        self.gateway.port()
    }

    pub(crate) fn stop(self, state: &Arc<Mutex<ConnectionsState>>, log: &BoundedLog) {
        self.gateway.stop();
        update_gateway(
            state,
            ConnectionStatus::stopped("gemini gateway stopped"),
            log,
        );
        log.event("connection_stopped", "gateway");
    }
}

fn update_gateway(
    state: &Arc<Mutex<ConnectionsState>>,
    status: ConnectionStatus,
    log: &BoundedLog,
) {
    if set_gateway(state, status) {
        log.event(
            "gateway_state",
            &format!("state={} reason={}", status.state.as_str(), status.reason),
        );
    }
}

fn gateway_reason(error: GatewayError) -> &'static str {
    match error {
        GatewayError::InvalidRoute => "gemini route is invalid",
        GatewayError::InvalidPort => "gemini loopback port is invalid",
        GatewayError::State(_) => "gemini pairing state is unsafe",
        GatewayError::Rejected(_) => "gemini pairing rejected",
        GatewayError::Stopped => "gemini route is stopped",
        GatewayError::NoRoute => "gemini route is not configured",
        GatewayError::RouteMismatch => "gemini route does not match",
        GatewayError::StaleIntent => "gemini zrok resume intent is stale",
        GatewayError::RetainedPairRequired => {
            "gemini current retained pairing or private owner route unavailable"
        }
        GatewayError::NotZrok => "gemini route is not zrok2",
        GatewayError::Zrok(_) => "gemini zrok admission refused",
        GatewayError::Bind => "gemini gateway listener could not bind",
        GatewayError::Runtime => "gemini gateway runtime could not start",
        GatewayError::Thread => "gemini gateway thread could not start",
        GatewayError::Crypto => "gemini gateway randomness unavailable",
        GatewayError::Io => "gemini gateway I/O failed",
    }
}

/// Loopback HTTP proxy from the gateway's authenticated `/mcp` endpoint to
/// the Core MCP server's Gemini combined surface.
pub(crate) struct CoreMcpProxy {
    target: LoopbackTarget,
    grant: PairingGrant,
    authenticated_desktop: Option<AuthenticatedGeminiDesktopHandle>,
}

impl CoreMcpProxy {
    pub(crate) fn new(target: LoopbackTarget, grant: PairingGrant) -> Self {
        Self {
            target,
            grant,
            authenticated_desktop: None,
        }
    }

    pub(crate) fn with_authenticated_desktop(
        mut self,
        handle: Option<AuthenticatedGeminiDesktopHandle>,
    ) -> Self {
        self.authenticated_desktop = handle;
        self
    }
}

impl McpProxy for CoreMcpProxy {
    fn pairing_grant(&self) -> PairingGrant {
        self.grant.clone()
    }
    fn forward(&self, request: ProxyRequest) -> BoxFuture<'static, ProxyResponse> {
        // The legacy internal seam carries no OAuth authority. It must never
        // send desktop calls to the raw Gemini endpoint either.
        if let Some(response) = self.unregistered_desktop_response(&request) {
            return Box::pin(async move { response });
        }
        self.forward_workspace(request)
    }

    fn forward_authenticated(
        &self,
        request: ProxyRequest,
        authority: AuthenticatedProxyAuthority,
    ) -> BoxFuture<'static, ProxyResponse> {
        // Workspace tools retain their original independently scoped raw
        // routing. Only discovery/initialize and exact desktop/terminal calls enter
        // the optional in-process authenticated scope.
        let refused = self.unregistered_desktop_response(&request);
        let catalog = self.authenticated_desktop.is_some()
            && request.method == "POST"
            && comgu_mcp_server::strict_json::parse(&request.body)
                .ok()
                .is_some_and(|value| {
                    matches!(
                        value.get("method").and_then(serde_json::Value::as_str),
                        Some("initialize" | "tools/list" | "server/discover")
                    )
                });
        if let Some(handle) = self.authenticated_desktop.clone()
            && (catalog
                || refused.is_some()
                || (request.method == "POST" && handle.has_equivalent_files()))
        {
            let headers = match comgu_mcp_server::http::parse_head(
                proxy_request_head(&self.target, &request).as_bytes(),
            ) {
                Ok(head) => head.headers,
                Err(_) => {
                    return Box::pin(async {
                        ProxyResponse::json(400, &serde_json::json!({"error":"bad_request"}))
                    });
                }
            };
            let grant = self.grant.clone();
            let matching_principal = authority.principal() == request.principal;
            let principal = comgu_gemini_gateway::crypto::sha256(authority.principal().as_bytes());
            let lifetime_grant = grant.clone();
            let lifetime_authority = authority.clone();
            let session_current: Arc<dyn Fn() -> bool + Send + Sync> =
                Arc::new(move || matching_principal && authority.is_current_for(&grant));
            let lifetime_current: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
                matching_principal && lifetime_authority.lifetime_current_for(&lifetime_grant)
            });
            return Box::pin(async move {
                into_proxy_response(
                    handle
                        .dispatch(
                            &headers,
                            &request.body,
                            principal,
                            session_current,
                            lifetime_current,
                        )
                        .await,
                )
            });
        }
        let Some(response) = refused else {
            return self.forward_authenticated_workspace(request, authority);
        };
        let grant = self.grant.clone();
        Box::pin(async move {
            // No separate owner opt-in/actual backend: retain an ordinary
            // unregistered-tool response. A bearer alone is not Desktop approval.
            let current = tokio::task::spawn_blocking(move || {
                authority.principal() == request.principal && authority.is_current_for(&grant)
            })
            .await
            .unwrap_or(false);
            if current {
                response
            } else {
                ProxyResponse::json(401, &serde_json::json!({"error":"invalid_token"}))
            }
        })
    }
}

impl CoreMcpProxy {
    fn forward_workspace(&self, request: ProxyRequest) -> BoxFuture<'static, ProxyResponse> {
        let target = self.target.clone();
        Box::pin(async move {
            match tokio::task::spawn_blocking(move || forward_blocking(&target, &request)).await {
                Ok(response) => response,
                Err(_) => ProxyResponse::text(502, "bad gateway"),
            }
        })
    }

    fn forward_authenticated_workspace(
        &self,
        request: ProxyRequest,
        authority: AuthenticatedProxyAuthority,
    ) -> BoxFuture<'static, ProxyResponse> {
        let target = self.target.clone();
        let grant = self.grant.clone();
        Box::pin(async move {
            match tokio::task::spawn_blocking(move || {
                let matching_principal = authority.principal() == request.principal;
                let current = || matching_principal && authority.is_current_for(&grant);
                // Revalidate on the blocking worker, including after connect
                // and before sending any HTTP bytes. A raw Core credential
                // authorizes only its workspace; it cannot substitute for
                // the current OAuth session or hosted ingress proof.
                let (response, attempted) = forward_blocking_checked(&target, &request, &current);
                if !attempted || current() {
                    response
                } else {
                    // A read or catalog response may contain private paths,
                    // text or images, even in error details. Never deliver
                    // those bytes after a known revocation. A mutation may
                    // already have completed: render only the data-free
                    // confirmed/unknown receipt, never a retryable failure.
                    withheld_workspace_response(&target, &request, &response)
                }
            })
            .await
            {
                Ok(response) => response,
                Err(_) => ProxyResponse::text(502, "bad gateway"),
            }
        })
    }

    fn unregistered_desktop_response(&self, request: &ProxyRequest) -> Option<ProxyResponse> {
        if request.method != "POST" {
            return None;
        }
        let head = proxy_request_head(&self.target, request);
        let headers = match comgu_mcp_server::http::parse_head(head.as_bytes()) {
            Ok(head) => head.headers,
            Err(_) => {
                return Some(ProxyResponse::json(
                    400,
                    &serde_json::json!({"error":"bad_request"}),
                ));
            }
        };
        let response = comgu_mcp_server::server::unregistered_gemini_authenticated_call(
            &headers,
            &request.body,
        )?;
        Some(into_proxy_response(response))
    }
}

fn into_proxy_response(response: comgu_mcp_server::http::Response) -> ProxyResponse {
    ProxyResponse {
        status: response.status,
        content_type: response.content_type.map(str::to_owned),
        headers: response
            .extra_headers
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
        body: response.body,
    }
}

fn invalid_proxy_authority() -> ProxyResponse {
    ProxyResponse::json(401, &serde_json::json!({"error":"invalid_token"}))
}

fn forward_blocking(target: &LoopbackTarget, request: &ProxyRequest) -> ProxyResponse {
    forward_blocking_checked(target, request, &|| true).0
}

/// Track whether bytes could have reached the raw backend. A network error
/// after write is not proof that a side-effecting operation did not execute.
fn forward_blocking_checked(
    target: &LoopbackTarget,
    request: &ProxyRequest,
    current: &dyn Fn() -> bool,
) -> (ProxyResponse, bool) {
    if request.method != "POST" {
        return (ProxyResponse::text(405, "method not allowed"), false);
    }
    if !current() {
        return (invalid_proxy_authority(), false);
    }
    let Some(addr) = target_addr(target) else {
        return (ProxyResponse::text(502, "bad gateway"), false);
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, PROXY_CONNECT_TIMEOUT) else {
        return (ProxyResponse::text(502, "bad gateway"), false);
    };
    let _ = stream.set_read_timeout(Some(PROXY_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(PROXY_IO_TIMEOUT));
    let head = proxy_request_head(target, request);
    if !current() {
        return (invalid_proxy_authority(), false);
    }
    if stream.write_all(head.as_bytes()).is_err()
        || stream.write_all(&request.body).is_err()
        || stream.flush().is_err()
    {
        return (ProxyResponse::text(502, "bad gateway"), true);
    }
    (
        read_response(&mut stream).unwrap_or_else(|| ProxyResponse::text(502, "bad gateway")),
        true,
    )
}

fn confirmed_workspace_patch(request: &ProxyRequest, response: &ProxyResponse) -> bool {
    if response.status != 200 {
        return false;
    }
    let Ok(request) = comgu_mcp_server::strict_json::parse(&request.body) else {
        return false;
    };
    let Some(id) = request.get("id") else {
        return false;
    };
    // The raw MCP server emits either one compact SSE data frame or JSON.
    // Never interpret arbitrary backend text, only exact receipt fields.
    let body = match response.content_type.as_deref() {
        Some("application/json") => response.body.as_slice(),
        Some("text/event-stream") => {
            let Some(body) = response
                .body
                .strip_prefix(b"event: message\ndata: ")
                .and_then(|body| body.strip_suffix(b"\n\n"))
            else {
                return false;
            };
            body
        }
        _ => return false,
    };
    let Ok(value) = comgu_mcp_server::strict_json::parse(body) else {
        return false;
    };
    if value.get("jsonrpc").and_then(serde_json::Value::as_str) != Some("2.0")
        || value.get("id") != Some(id)
    {
        return false;
    }
    let Some(result) = value.get("result").and_then(serde_json::Value::as_object) else {
        return false;
    };
    let Some(receipt) = result
        .get("structuredContent")
        .and_then(serde_json::Value::as_object)
    else {
        return false;
    };
    receipt.get("status").and_then(serde_json::Value::as_str) == Some("updated")
        && match result.get("isError") {
            None | Some(serde_json::Value::Bool(false)) => true,
            Some(serde_json::Value::Bool(true)) => {
                receipt
                    .get("result_withheld")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
            }
            _ => false,
        }
}

fn withheld_workspace_response(
    target: &LoopbackTarget,
    request: &ProxyRequest,
    response: &ProxyResponse,
) -> ProxyResponse {
    let Ok(head) =
        comgu_mcp_server::http::parse_head(proxy_request_head(target, request).as_bytes())
    else {
        return invalid_proxy_authority();
    };
    let confirmed = confirmed_workspace_patch(request, response);
    comgu_mcp_server::server::withheld_gemini_patch_response(
        &head.headers,
        &request.body,
        confirmed,
        crate::SERVER_VERSION,
    )
    .map_or_else(invalid_proxy_authority, into_proxy_response)
}

// Reuse exactly the existing allowlist and normalization for both ordinary
// workspace forwarding and the in-process disabled-desktop response.
fn proxy_request_head(target: &LoopbackTarget, request: &ProxyRequest) -> String {
    let mut head = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n",
        target.path(),
        target.host_header(),
        request.body.len()
    );
    for name in FORWARDED_MCP_HEADERS {
        if let Some((_, value)) = request
            .headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            && valid_header_value(value)
        {
            head.push_str(name);
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
    }
    head.push_str("\r\n");
    head
}

fn target_addr(target: &LoopbackTarget) -> Option<SocketAddr> {
    let origin = target.origin();
    let authority = origin.strip_prefix("http://")?;
    authority.parse().ok()
}

fn valid_header_value(value: &str) -> bool {
    !value.is_empty() && value.len() <= 1024 && !value.bytes().any(|byte| byte.is_ascii_control())
}

fn read_response(stream: &mut TcpStream) -> Option<ProxyResponse> {
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            if position > MAX_RESPONSE_HEAD_BYTES {
                return None;
            }
            break position;
        }
        if buffer.len() > MAX_RESPONSE_HEAD_BYTES {
            return None;
        }
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = std::str::from_utf8(&buffer[..head_end]).ok()?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next()?;
    let mut parts = status_line.split_whitespace();
    if parts.next()? != "HTTP/1.1" {
        return None;
    }
    let status: u16 = parts.next()?.parse().ok()?;
    let mut content_type = None;
    let mut content_length: Option<usize> = None;
    for line in lines {
        let (name, value) = line.split_once(':')?;
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        match name.as_str() {
            "content-type" => content_type = Some(value.to_owned()),
            "content-length" => content_length = Some(value.parse().ok()?),
            _ => {}
        }
    }
    let mut body = buffer[head_end + 4..].to_vec();
    if let Some(length) = content_length {
        if length > MAX_RESPONSE_BODY_BYTES {
            return None;
        }
        while body.len() < length {
            let read = stream.read(&mut chunk).ok()?;
            if read == 0 {
                return None;
            }
            body.extend_from_slice(&chunk[..read]);
            if body.len() > MAX_RESPONSE_BODY_BYTES {
                return None;
            }
        }
        body.truncate(length);
    } else {
        loop {
            let read = stream.read(&mut chunk).ok()?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read]);
            if body.len() > MAX_RESPONSE_BODY_BYTES {
                return None;
            }
        }
    }
    Some(ProxyResponse {
        status,
        content_type,
        headers: Vec::new(),
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    fn serve_once(response: &'static [u8]) -> (SocketAddr, thread::JoinHandle<Vec<u8>>) {
        serve_once_owned(response.to_vec())
    }

    fn serve_once_owned(response: Vec<u8>) -> (SocketAddr, thread::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = Vec::new();
            let mut content_length = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 {
                    break;
                }
                if let Some(value) = line.strip_prefix("Content-Length: ") {
                    content_length = value.trim().parse().unwrap();
                }
                request.extend_from_slice(line.as_bytes());
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0u8; content_length];
            reader.read_exact(&mut body).unwrap();
            request.extend_from_slice(&body);
            let _ = stream.write_all(&response);
            let _ = stream.flush();
            request
        });
        (addr, handle)
    }

    fn request() -> ProxyRequest {
        ProxyRequest {
            method: "POST".to_owned(),
            path: "/mcp".to_owned(),
            headers: vec![
                ("Host".to_owned(), "public.example.test".to_owned()),
                ("Authorization".to_owned(), "Bearer secret".to_owned()),
                ("mcp-protocol-version".to_owned(), "2026-07-28".to_owned()),
                ("mcp-method".to_owned(), "tools/list".to_owned()),
                ("mcp-name".to_owned(), "bad\r\nvalue".to_owned()),
            ],
            body: br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#.to_vec(),
            principal: "gemini".to_owned(),
        }
    }

    #[test]
    fn proxy_forwards_only_safe_mcp_headers_and_parses_the_response() {
        let response = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{\"result\":\"ok\"}\n";
        let (addr, handle) = serve_once(response);
        let target =
            LoopbackTarget::parse(&format!("http://{addr}/mcp/gemini/secret-route")).unwrap();
        let proxy = CoreMcpProxy::new(target, PairingGrant::new([1; 32], || true));
        let result = block_on(proxy.forward(request()));
        assert_eq!(result.status, 200);
        assert_eq!(result.content_type.as_deref(), Some("application/json"));
        assert_eq!(result.body, b"{\"result\":\"ok\"}\n");
        let raw = String::from_utf8(handle.join().unwrap()).unwrap();
        assert!(raw.starts_with("POST /mcp/gemini/secret-route HTTP/1.1\r\n"));
        assert!(raw.contains(&format!("Host: {addr}\r\n")));
        assert!(raw.contains("Accept: application/json, text/event-stream\r\n"));
        assert!(raw.contains("mcp-protocol-version: 2026-07-28\r\n"));
        assert!(raw.contains("mcp-method: tools/list\r\n"));
        assert!(!raw.contains("mcp-name"));
        assert!(!raw.contains("Authorization"));
        assert!(!raw.contains("public.example.test"));
        assert!(raw.ends_with("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}"));
    }

    #[test]
    fn desktop_calls_never_reach_raw_loopback_even_without_oauth_proof() {
        // A raw connection would fail with 502; these responses are generated
        // in-process and cannot start the desktop backend.
        let target = LoopbackTarget::parse("http://127.0.0.1:9/mcp/gemini/secret-route").unwrap();
        let proxy = CoreMcpProxy::new(target, PairingGrant::new([1; 32], || true));
        let mut call = request();
        call.headers.clear();
        call.body =
            br#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"observe"}}"#
                .to_vec();
        let legacy = block_on(proxy.forward(call.clone()));
        assert_eq!(legacy.status, 200);
        assert_eq!(legacy.content_type.as_deref(), Some("text/event-stream"));
        assert!(
            String::from_utf8(legacy.body)
                .unwrap()
                .contains("Tool observe not found")
        );
        call.headers = vec![
            ("mcp-protocol-version".into(), "2026-07-28".into()),
            ("mcp-method".into(), "tools/call".into()),
            ("mcp-name".into(), "computer".into()),
        ];
        call.body = br#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"computer","arguments":{},"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}"#.to_vec();
        let modern = block_on(proxy.forward(call.clone()));
        assert_eq!(modern.status, 200);
        assert_eq!(modern.content_type.as_deref(), Some("application/json"));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&modern.body).unwrap()["error"]["message"],
            "Tool computer not found"
        );
        call.headers[2].1 = "observe".into();
        let mismatch = block_on(proxy.forward(call.clone()));
        assert_eq!(mismatch.status, 400);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&mismatch.body).unwrap()["error"]["code"],
            -32020
        );
        call.headers.clear();
        call.body = br#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"read","name":"computer"}}"#.to_vec();
        let ambiguous = block_on(proxy.forward(call.clone()));
        assert_eq!(ambiguous.status, 400);
        call.body =
            br#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"read"}}"#.to_vec();
        assert_eq!(block_on(proxy.forward(call)).status, 502);
    }

    #[test]
    fn proxy_refuses_oversized_response_head_and_body() {
        let target = |addr: SocketAddr| {
            LoopbackTarget::parse(&format!("http://{addr}/mcp/gemini/secret-route")).unwrap()
        };
        let oversized_head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Pad: {}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
            "a".repeat(MAX_RESPONSE_HEAD_BYTES + 1)
        )
        .into_bytes();
        let (addr, handle) = serve_once_owned(oversized_head);
        let proxy = CoreMcpProxy::new(target(addr), PairingGrant::new([1; 32], || true));
        let result = block_on(proxy.forward(request()));
        assert_eq!(result.status, 502);
        let _ = handle.join();

        let oversized_body = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            MAX_RESPONSE_BODY_BYTES + 1
        )
        .into_bytes();
        let (addr, handle) = serve_once_owned(oversized_body);
        let proxy = CoreMcpProxy::new(target(addr), PairingGrant::new([1; 32], || true));
        let result = block_on(proxy.forward(request()));
        assert_eq!(result.status, 502);
        let _ = handle.join();
    }

    #[test]
    fn proxy_refuses_non_post_and_unreachable_targets() {
        let target = LoopbackTarget::parse("http://127.0.0.1:9/mcp/gemini/secret-route").unwrap();
        let proxy = CoreMcpProxy::new(target, PairingGrant::new([1; 32], || true));
        let mut get = request();
        get.method = "GET".to_owned();
        let result = block_on(proxy.forward(get));
        assert_eq!(result.status, 405);
        let result = block_on(proxy.forward(request()));
        assert_eq!(result.status, 502);
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future)
    }
}
