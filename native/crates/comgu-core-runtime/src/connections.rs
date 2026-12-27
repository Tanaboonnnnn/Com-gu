//! Connection layer: tunnel provider adapters and the Gemini OAuth gateway.
//!
//! [`ConnectionManager`] owns the configured tunnel providers (Tailscale
//! LocalAPI observation, zrok2 reserved-route API, OpenAI tunnel-client child)
//! and the Gemini OAuth 2.1 loopback gateway. Components start after the
//! loopback MCP listener and stop before it in reverse order. A component that
//! is not configured reports [`ConnectionState::NotConfigured`]; one that
//! cannot prove its route or fails to start reports
//! [`ConnectionState::Refused`] with a fixed, secret-free reason and leaves
//! nothing running.

use crate::ShutdownStep;
use crate::gateway::GatewayProvider;
use crate::log::BoundedLog;
use crate::providers::{OpenAiProvider, TailscaleProvider, ZrokProvider, zrok_cleanup_unconfirmed};
use crate::settings::{OpenAiTunnelSettings, TailscaleSettings, ZrokSettings};
use comgu_gemini_gateway::{Clock, PinStyle, RouteSpec, RunningGateway};
use comgu_mcp_server::RunningServer;
use comgu_tunnel::{
    IssuerKind, LocalApiEndpoint, LocalListener, LocatedBinary, LoopbackHttpBase, LoopbackTarget,
    OpenAiApiKey, TailscaleRoute, TailscaleRouteError, TunnelId, ZrokApiClient, ZrokApiError,
    ZrokProof, classify_issuer,
};
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Profile subdirectory owned by the Gemini gateway (`pairing.json`,
/// `handshake-status.ndjson` and the saved route/resume records).
pub const GATEWAY_STATE_DIR: &str = "gemini";
/// Loopback health URL file written by the OpenAI `tunnel-client` child.
pub const OPENAI_HEALTH_FILE: &str = "openai-tunnel-health.url";
/// Never share a health URL file between the independent OpenAI children.
pub const OPENAI_DESKTOP_HEALTH_FILE: &str = "openai-desktop-tunnel-health.url";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Running,
    Stopped,
    Refused,
    NotConfigured,
}

impl ConnectionState {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Stopped => "stopped",
            Self::Refused => "refused",
            Self::NotConfigured => "not_configured",
        }
    }
}

/// One connection component's state and fixed, secret-free reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectionStatus {
    pub state: ConnectionState,
    pub reason: &'static str,
}

impl ConnectionStatus {
    #[must_use]
    pub const fn not_configured() -> Self {
        Self {
            state: ConnectionState::NotConfigured,
            reason: "not configured",
        }
    }

    #[must_use]
    pub const fn running(reason: &'static str) -> Self {
        Self {
            state: ConnectionState::Running,
            reason,
        }
    }

    #[must_use]
    pub const fn stopped(reason: &'static str) -> Self {
        Self {
            state: ConnectionState::Stopped,
            reason,
        }
    }

    #[must_use]
    pub const fn refused(reason: &'static str) -> Self {
        Self {
            state: ConnectionState::Refused,
            reason,
        }
    }
}

/// Snapshot of the four connection components the Core owns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectionsState {
    pub tailscale: ConnectionStatus,
    pub zrok: ConnectionStatus,
    pub openai: ConnectionStatus,
    pub openai_desktop: ConnectionStatus,
    pub gateway: ConnectionStatus,
}

impl ConnectionsState {
    #[must_use]
    pub const fn all_not_configured() -> Self {
        Self {
            tailscale: ConnectionStatus::not_configured(),
            zrok: ConnectionStatus::not_configured(),
            openai: ConnectionStatus::not_configured(),
            openai_desktop: ConnectionStatus::not_configured(),
            gateway: ConnectionStatus::not_configured(),
        }
    }
}

/// Cheap cloneable reader for the live connection state. The control
/// dispatch can hold one and read it without touching the runtime.
#[derive(Clone)]
pub struct ConnectionsHandle {
    state: Arc<Mutex<ConnectionsState>>,
}

impl Default for ConnectionsHandle {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(ConnectionsState::all_not_configured())),
        }
    }
}

impl ConnectionsHandle {
    #[cfg(test)]
    pub(crate) fn from_state(state: Arc<Mutex<ConnectionsState>>) -> Self {
        Self { state }
    }

    #[must_use]
    pub fn state(&self) -> ConnectionsState {
        *self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Which loopback MCP surface a tunnel provider publishes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpSurface {
    Core,
    Desktop,
    Gemini,
}

impl McpSurface {
    pub(crate) fn target(self, server: &RunningServer) -> Option<LoopbackTarget> {
        let url = match self {
            Self::Core => server.core_url(),
            // A provider's stable public endpoint would survive local-token
            // rotation. Gemini must use the grant-bound OAuth gateway;
            // publishing its raw internal bearer path is not supported.
            // Desktop publication is reserved for the distinct OpenAI worker,
            // not the generic single-route provider selector.
            Self::Gemini | Self::Desktop => return None,
        };
        LoopbackTarget::parse(url).ok()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OpenAiLane {
    Core,
    Desktop,
}

impl OpenAiLane {
    pub(crate) const fn health_file(self) -> &'static str {
        match self {
            Self::Core => OPENAI_HEALTH_FILE,
            Self::Desktop => OPENAI_DESKTOP_HEALTH_FILE,
        }
    }

    pub(crate) const fn event(self) -> &'static str {
        match self {
            Self::Core => "openai_state",
            Self::Desktop => "openai_desktop_state",
        }
    }

    pub(crate) fn target(
        self,
        surface: McpSurface,
        server: &RunningServer,
    ) -> Option<LoopbackTarget> {
        match (self, surface) {
            (Self::Core, McpSurface::Core) => surface.target(server),
            (Self::Desktop, McpSurface::Desktop) if server.desktop_grants_active() => {
                LoopbackTarget::parse(server.desktop_url()).ok()
            }
            _ => None,
        }
    }
}

/// Tailscale LocalAPI observation for one guided route. The adapter only
/// performs read-only LocalAPI GETs; it never edits Serve or Funnel.
pub struct TailscaleConfig {
    pub endpoint: LocalApiEndpoint,
    pub route: TailscaleRoute,
    pub listener: LocalListener,
    pub watch_interval_ms: u64,
}

impl TailscaleConfig {
    #[must_use]
    pub fn new(endpoint: LocalApiEndpoint, route: TailscaleRoute, listener: LocalListener) -> Self {
        Self {
            endpoint,
            route,
            listener,
            watch_interval_ms: 2_000,
        }
    }

    #[must_use]
    pub fn with_watch_interval_ms(mut self, watch_interval_ms: u64) -> Self {
        self.watch_interval_ms = watch_interval_ms.max(1);
        self
    }
}

impl fmt::Debug for TailscaleConfig {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("TailscaleConfig")
            .field("endpoint", &self.endpoint)
            .field("route", &self.route)
            .field("listener", &self.listener)
            .field("watch_interval_ms", &self.watch_interval_ms)
            .finish()
    }
}

/// zrok2 reserved-route lifecycle: reserve, share, one-time route proof and
/// explicit stop/release. The API and proof endpoints are loopback-only in
/// this slice; a non-loopback proof base is refused.
pub struct ZrokConfig {
    pub api_base_url: String,
    pub account_token: String,
    pub reserved_name: String,
    pub surface: McpSurface,
    pub proof_base_url: String,
    pub proof_path: String,
    pub proof_response: String,
}

impl ZrokConfig {
    #[must_use]
    pub fn new(
        api_base_url: impl Into<String>,
        account_token: impl Into<String>,
        reserved_name: impl Into<String>,
        surface: McpSurface,
    ) -> Self {
        Self {
            api_base_url: api_base_url.into(),
            account_token: account_token.into(),
            reserved_name: reserved_name.into(),
            surface,
            proof_base_url: String::new(),
            proof_path: String::new(),
            proof_response: String::new(),
        }
    }

    #[must_use]
    pub fn with_proof(
        mut self,
        proof_base_url: impl Into<String>,
        proof_path: impl Into<String>,
        proof_response: impl Into<String>,
    ) -> Self {
        self.proof_base_url = proof_base_url.into();
        self.proof_path = proof_path.into();
        self.proof_response = proof_response.into();
        self
    }
}

impl fmt::Debug for ZrokConfig {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ZrokConfig")
            .field("api_base_url", &self.api_base_url)
            .field("account_token", &"[redacted]")
            .field("reserved_name", &self.reserved_name)
            .field("surface", &self.surface)
            .field("proof_base_url", &self.proof_base_url)
            .field("proof_path", &"[redacted]")
            .field("proof_response", &"[redacted]")
            .finish()
    }
}

/// OpenAI Secure MCP Tunnel provider. The runtime builds the launch plan
/// with a health URL file under the profile directory and supervises the
/// `tunnel-client` child.
pub struct OpenAiConfig {
    pub binary: LocatedBinary,
    pub tunnel_id: TunnelId,
    pub api_key: OpenAiApiKey,
    pub surface: McpSurface,
    pub discovery_headers: Vec<(String, String)>,
    pub startup_timeout_ms: u64,
    pub watch_interval_ms: u64,
    pub extra_env: Vec<(String, String)>,
}

impl OpenAiConfig {
    #[must_use]
    pub fn new(
        binary: LocatedBinary,
        tunnel_id: TunnelId,
        api_key: OpenAiApiKey,
        surface: McpSurface,
    ) -> Self {
        Self {
            binary,
            tunnel_id,
            api_key,
            surface,
            discovery_headers: Vec::new(),
            startup_timeout_ms: 5_000,
            watch_interval_ms: 1_000,
            extra_env: Vec::new(),
        }
    }

    /// Build the explicit second tunnel from an already admitted Core
    /// helper and API key. Never replace the Core ID or target.
    pub fn for_desktop_tunnel_id(&self, id: &str) -> Result<Self, &'static str> {
        let tunnel_id = crate::settings::checked_openai_desktop_id(&self.tunnel_id, id)?;
        if self.surface != McpSurface::Core {
            return Err("openai desktop requires a separately configured core tunnel");
        }
        Ok(Self {
            binary: self.binary.clone(),
            tunnel_id,
            api_key: self.api_key.clone(),
            surface: McpSurface::Desktop,
            discovery_headers: self.discovery_headers.clone(),
            startup_timeout_ms: self.startup_timeout_ms,
            watch_interval_ms: self.watch_interval_ms,
            extra_env: self.extra_env.clone(),
        })
    }

    #[must_use]
    pub fn with_discovery_headers(mut self, headers: Vec<(String, String)>) -> Self {
        self.discovery_headers = headers;
        self
    }

    #[must_use]
    pub fn with_startup_timeout_ms(mut self, startup_timeout_ms: u64) -> Self {
        self.startup_timeout_ms = startup_timeout_ms.max(1);
        self
    }

    #[must_use]
    pub fn with_watch_interval_ms(mut self, watch_interval_ms: u64) -> Self {
        self.watch_interval_ms = watch_interval_ms.max(1);
        self
    }

    /// Test-only seam forwarded to the child environment (for example the
    /// mock control-plane URL). Production callers leave this empty.
    #[must_use]
    pub fn with_extra_env(mut self, extra_env: Vec<(String, String)>) -> Self {
        self.extra_env = extra_env;
        self
    }
}

impl fmt::Debug for OpenAiConfig {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("OpenAiConfig")
            .field("binary", &self.binary)
            .field("tunnel_id", &self.tunnel_id)
            .field("api_key", &self.api_key)
            .field("surface", &self.surface)
            .field("discovery_headers", &"[redacted]")
            .field("startup_timeout_ms", &self.startup_timeout_ms)
            .field("watch_interval_ms", &self.watch_interval_ms)
            .field("extra_env", &"[redacted]")
            .finish()
    }
}

/// Gemini gateway configuration. `route: Some(..)` starts a fresh gateway for
/// that route (restoring pairing state bound to the same issuer and kind);
/// `route: None` restores the saved route and pairing state from the profile
/// without re-pairing. Port `0` binds an ephemeral loopback port.
pub struct GeminiGatewayConfig {
    pub route: Option<RouteSpec>,
    pub port: u16,
    pub pin_style: PinStyle,
    pub clock: Option<Clock>,
}

impl GeminiGatewayConfig {
    #[must_use]
    pub fn start(route: RouteSpec, port: u16) -> Self {
        Self {
            route: Some(route),
            port,
            pin_style: PinStyle::Opaque,
            clock: None,
        }
    }

    #[must_use]
    pub fn restore(port: u16) -> Self {
        Self {
            route: None,
            port,
            pin_style: PinStyle::Opaque,
            clock: None,
        }
    }

    #[must_use]
    pub fn with_pin_style(mut self, pin_style: PinStyle) -> Self {
        self.pin_style = pin_style;
        self
    }

    #[must_use]
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = Some(clock);
        self
    }
}

impl fmt::Debug for GeminiGatewayConfig {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("GeminiGatewayConfig")
            .field("restore", &self.route.is_none())
            .field("port", &self.port)
            .field("pin_style", &self.pin_style)
            .finish_non_exhaustive()
    }
}

/// Enablement flags for the four connection components. A flag only requests
/// a component; it never carries credentials, tokens or route secrets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConnectionEnablement {
    pub gemini_gateway: bool,
    pub tailscale: bool,
    pub zrok2: bool,
    pub openai_tunnel: bool,
}

/// Fixed, secret-free refusal reasons for enabled components whose stored
/// configuration is missing or invalid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ConnectionRefusals {
    gemini_gateway: Option<&'static str>,
    tailscale: Option<&'static str>,
    zrok2: Option<&'static str>,
    openai_tunnel: Option<&'static str>,
    openai_desktop: Option<&'static str>,
}

/// Connection components the Core starts with the runtime. Every component
/// config is optional; an unset component reports `NotConfigured` and never
/// starts, unless its enablement flag requests it without configuration, in
/// which case it reports `Refused` with a fixed reason.
#[derive(Default)]
pub struct ConnectionConfig {
    pub tailscale: Option<TailscaleConfig>,
    pub zrok: Option<ZrokConfig>,
    pub openai: Option<OpenAiConfig>,
    pub openai_desktop: Option<OpenAiConfig>,
    pub gateway: Option<GeminiGatewayConfig>,
    retained_gateway: bool,
    retained_openai: [Option<Arc<OpenAiTunnelSettings>>; 2],
    pub enablement: ConnectionEnablement,
    refusals: ConnectionRefusals,
}

impl ConnectionConfig {
    pub(crate) fn refuse_unmigrated(&mut self, openai: bool, zrok: bool) {
        const WHY: &str = "secure credential migration unavailable; original settings retained";
        if openai {
            self.refusals.openai_tunnel = Some(WHY);
        }
        if zrok {
            self.refusals.zrok2 = Some(WHY);
        }
    }
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_tailscale(mut self, config: TailscaleConfig) -> Self {
        self.tailscale = Some(config);
        self
    }

    #[must_use]
    pub fn with_zrok(mut self, config: ZrokConfig) -> Self {
        self.zrok = Some(config);
        self
    }

    #[must_use]
    pub fn with_openai(mut self, config: OpenAiConfig) -> Self {
        self.retained_openai[0] = None;
        self.openai = Some(config);
        self
    }

    /// Explicit optional second Secure Tunnel; never reuse or repurpose Core.
    /// The saved settings/UI integration must supply its own admitted ID.
    #[must_use]
    pub fn with_openai_desktop(mut self, config: OpenAiConfig) -> Self {
        self.retained_openai[1] = None;
        self.openai_desktop = Some(config);
        self
    }

    #[must_use]
    pub fn with_gateway(mut self, config: GeminiGatewayConfig) -> Self {
        self.gateway = Some(config);
        self.retained_gateway = false;
        self
    }

    #[must_use]
    pub fn with_enablement(mut self, enablement: ConnectionEnablement) -> Self {
        self.enablement = enablement;
        self
    }

    /// Build the runtime connection configuration from v5 settings. The Gemini
    /// gateway restores saved profile-owned pairing state without credentials.
    /// Tailscale, zrok2 and the OpenAI tunnel start from the channel
    /// configuration stored in `settings.json`; an enabled channel with
    /// missing or invalid configuration reports a fixed refusal reason
    /// instead of starting or faking a connection.
    #[must_use]
    pub fn from_settings(settings: &crate::settings::Settings) -> Self {
        let enablement = settings.connections;
        let stored = &settings.connection_settings;
        let mut config = Self::new().with_enablement(enablement);
        if enablement.gemini_gateway {
            // Persisted start is not the programmatic ephemeral fixture. A
            // fixed external mapping can reopen only with the exact held
            // saved route and current retained pair; never mint a new pair.
            config = config.with_gateway(GeminiGatewayConfig::restore(0));
            config.retained_gateway = true;
        }
        if enablement.tailscale {
            match tailscale_from_settings(&stored.tailscale) {
                Ok(tailscale) => config = config.with_tailscale(tailscale),
                Err(reason) => config.refusals.tailscale = Some(reason),
            }
        }
        if enablement.zrok2 {
            match zrok_from_settings(&stored.zrok2) {
                Ok(zrok) => config = config.with_zrok(zrok),
                Err(reason) => config.refusals.zrok2 = Some(reason),
            }
        }
        if enablement.openai_tunnel {
            // Optional saved Desktop ID is the explicit opt-in to a second
            // tunnel. Existing Core credentials/enablement are unchanged.
            let desktop_id = stored
                .openai_tunnel
                .desktop_tunnel_id
                .as_deref()
                .filter(|id| !id.is_empty());
            let admitted = openai_from_settings(&stored.openai_tunnel).and_then(|config| {
                crate::provider_bundle::validate_scope(settings, Path::new(config.binary.path()))?;
                Ok(config)
            });
            match admitted {
                Ok(openai) => {
                    if let Some(id) = desktop_id {
                        match openai.for_desktop_tunnel_id(id) {
                            Ok(desktop) => config = config.with_openai_desktop(desktop),
                            Err(reason) => config.refusals.openai_desktop = Some(reason),
                        }
                    }
                    config = config.with_openai(openai);
                    let retained = Arc::new(stored.openai_tunnel.clone());
                    if config.openai_desktop.is_some() {
                        config.retained_openai[1] = Some(Arc::clone(&retained));
                    }
                    config.retained_openai[0] = Some(retained);
                }
                Err(reason) => {
                    config.refusals.openai_tunnel = Some(reason);
                    if desktop_id.is_some() {
                        config.refusals.openai_desktop =
                            Some("openai desktop requires a separately configured core tunnel");
                    }
                }
            }
        }
        config
    }

    /// Effective enablement: a component is enabled when it has an explicit
    /// configuration or its enablement flag is set.
    #[must_use]
    pub fn effective_enablement(&self) -> ConnectionEnablement {
        ConnectionEnablement {
            gemini_gateway: self.gateway.is_some() || self.enablement.gemini_gateway,
            tailscale: self.tailscale.is_some() || self.enablement.tailscale,
            zrok2: self.zrok.is_some() || self.enablement.zrok2,
            openai_tunnel: self.openai.is_some() || self.enablement.openai_tunnel,
        }
    }

    /// Merge settings-derived configuration under explicit programmatic
    /// configuration: explicit component configs win and enablement flags are
    /// combined.
    #[must_use]
    pub fn merged_with(self, fallback: Self) -> Self {
        let retained_gateway = if self.gateway.is_some() {
            self.retained_gateway
        } else {
            fallback.retained_gateway
        };
        Self {
            retained_openai: [
                if self.openai.is_some() {
                    self.retained_openai[0].clone()
                } else {
                    fallback.retained_openai[0].clone()
                },
                if self.openai_desktop.is_some() {
                    self.retained_openai[1].clone()
                } else {
                    fallback.retained_openai[1].clone()
                },
            ],
            tailscale: self.tailscale.or(fallback.tailscale),
            zrok: self.zrok.or(fallback.zrok),
            openai: self.openai.or(fallback.openai),
            openai_desktop: self.openai_desktop.or(fallback.openai_desktop),
            gateway: self.gateway.or(fallback.gateway),
            retained_gateway,
            enablement: ConnectionEnablement {
                gemini_gateway: self.enablement.gemini_gateway
                    || fallback.enablement.gemini_gateway,
                tailscale: self.enablement.tailscale || fallback.enablement.tailscale,
                zrok2: self.enablement.zrok2 || fallback.enablement.zrok2,
                openai_tunnel: self.enablement.openai_tunnel || fallback.enablement.openai_tunnel,
            },
            refusals: ConnectionRefusals {
                gemini_gateway: self
                    .refusals
                    .gemini_gateway
                    .or(fallback.refusals.gemini_gateway),
                tailscale: self.refusals.tailscale.or(fallback.refusals.tailscale),
                zrok2: self.refusals.zrok2.or(fallback.refusals.zrok2),
                openai_tunnel: self
                    .refusals
                    .openai_tunnel
                    .or(fallback.refusals.openai_tunnel),
                openai_desktop: self
                    .refusals
                    .openai_desktop
                    .or(fallback.refusals.openai_desktop),
            },
        }
    }
}

/// Validates only the requested existing provider configuration. No provider
/// is started or contacted here. Raw Gemini paths remain OAuth-gateway only.
pub(crate) fn saved_provider_ready(
    stored: &crate::settings::ConnectionSettings,
    name: &str,
) -> bool {
    match name {
        "openai_tunnel" => {
            openai_key_present(&stored.openai_tunnel)
                && openai_endpoint(&stored.openai_tunnel)
                    .is_ok_and(|(_, _, surface)| surface == McpSurface::Core)
        }
        "tailscale" => tailscale_from_settings(&stored.tailscale).is_ok(),
        "zrok2" => {
            zrok_endpoint(&stored.zrok2).is_ok_and(|endpoint| {
                endpoint.surface == McpSurface::Core
                    && (stored.zrok2.protected_account_token.is_some()
                        || stored.zrok2.account_token.as_deref().is_some_and(|key| {
                            ZrokApiClient::new(endpoint.api_base_url, key).is_ok()
                        }))
            })
        }
        _ => false,
    }
}

/// Validate the optional second lane independently of Core readiness. The
/// exact checked constructor also used by runtime admission verifies ID
/// shape, distinctness and the actual local Core helper/credentials. This
/// is a local hint, not a provider call or an enable action.
pub(crate) fn saved_openai_desktop_ready(stored: &OpenAiTunnelSettings) -> bool {
    let Some(id) = stored
        .desktop_tunnel_id
        .as_deref()
        .filter(|id| !id.is_empty())
    else {
        return false;
    };
    openai_key_present(stored)
        && openai_endpoint(stored).is_ok_and(|(_, core, surface)| {
            surface == McpSurface::Core
                && crate::settings::checked_openai_desktop_id(&core, id).is_ok()
        })
}

fn channel_surface(
    stored: Option<&str>,
    invalid: &'static str,
) -> Result<McpSurface, &'static str> {
    match stored {
        None | Some("") | Some("core") => Ok(McpSurface::Core),
        Some("gemini") => Ok(McpSurface::Gemini),
        Some(_) => Err(invalid),
    }
}

fn tailscale_from_settings(stored: &TailscaleSettings) -> Result<TailscaleConfig, &'static str> {
    if stored.is_empty() {
        return Err("tailscale route is not configured");
    }
    let issuer = stored
        .issuer
        .as_deref()
        .ok_or("tailscale route issuer is not configured")?;
    let selected_root = stored
        .selected_root
        .as_deref()
        .ok_or("tailscale route root is not configured")?;
    let port = stored
        .local_port
        .ok_or("tailscale route port is not configured")?;
    let port = u16::try_from(port)
        .ok()
        .filter(|port| (1024..=65535).contains(port))
        .ok_or("tailscale local port is invalid")?;
    let route =
        TailscaleRoute::parse(selected_root, issuer, port).map_err(|error| match error {
            TailscaleRouteError::InvalidRoot => "tailscale route root is invalid",
            TailscaleRouteError::InvalidPort => "tailscale local port is invalid",
            TailscaleRouteError::InvalidIssuer => "tailscale route issuer is invalid",
            TailscaleRouteError::NotGuided => "tailscale route issuer is not guided",
            TailscaleRouteError::WrongProvider => "tailscale route is not a tailscale issuer",
        })?;
    let endpoint = tailscale_endpoint(stored.endpoint.as_deref())?;
    Ok(TailscaleConfig::new(
        endpoint,
        route,
        LocalListener::NoOwnerPortFree,
    ))
}

/// Resolves the Tailscale LocalAPI endpoint from trusted user configuration
/// in the owner-only profile settings file. A Unix socket path is accepted as
/// given (any absolute path, not only the production default); loopback TCP
/// is restricted to numeric loopback addresses.
fn tailscale_endpoint(stored: Option<&str>) -> Result<LocalApiEndpoint, &'static str> {
    match stored {
        Some(value) if value.starts_with("http://") => {
            let base = LoopbackHttpBase::parse(value)
                .map_err(|_| "tailscale localapi endpoint refused")?;
            LocalApiEndpoint::loopback_tcp(base.addr())
                .map_err(|_| "tailscale localapi endpoint refused")
        }
        Some(value) => unix_tailscale_endpoint(value),
        None => default_tailscale_endpoint(),
    }
}

/// The Unix socket path is trusted user configuration from the owner-only
/// settings file; it is not restricted to the production default.
#[cfg(unix)]
fn unix_tailscale_endpoint(value: &str) -> Result<LocalApiEndpoint, &'static str> {
    if value.is_empty()
        || value.bytes().any(|b| b.is_ascii_control() || b == b' ')
        || !value.starts_with('/')
    {
        return Err("tailscale localapi endpoint refused");
    }
    Ok(LocalApiEndpoint::unix(value))
}

#[cfg(not(unix))]
fn unix_tailscale_endpoint(_value: &str) -> Result<LocalApiEndpoint, &'static str> {
    Err("tailscale localapi endpoint refused")
}

#[cfg(any(unix, windows))]
fn default_tailscale_endpoint() -> Result<LocalApiEndpoint, &'static str> {
    Ok(LocalApiEndpoint::production_default())
}

#[cfg(not(any(unix, windows)))]
fn default_tailscale_endpoint() -> Result<LocalApiEndpoint, &'static str> {
    Err("tailscale localapi endpoint is not configured")
}

struct ZrokEndpoint<'a> {
    api_base_url: &'a str,
    reserved_name: &'a str,
    surface: McpSurface,
    proof_base_url: &'a str,
    proof_path: &'a str,
    proof_response: &'a str,
}
fn zrok_endpoint(stored: &ZrokSettings) -> Result<ZrokEndpoint<'_>, &'static str> {
    if stored.is_empty() {
        return Err("zrok credentials are not configured");
    }
    let api_base_url = stored
        .api_base_url
        .as_deref()
        .ok_or("zrok api endpoint is not configured")?;
    let reserved_name = stored
        .reserved_name
        .as_deref()
        .ok_or("zrok reserved name is not configured")?;
    let proof_base_url = stored
        .proof_base_url
        .as_deref()
        .ok_or("zrok proof is not configured")?;
    let proof_path = stored
        .proof_path
        .as_deref()
        .ok_or("zrok proof is not configured")?;
    let proof_response = stored
        .proof_response
        .as_deref()
        .ok_or("zrok proof is not configured")?;
    let surface = channel_surface(stored.surface.as_deref(), "zrok surface is invalid")?;
    let issuer = format!("https://{reserved_name}.shares.zrok.io");
    if !matches!(
        classify_issuer(&issuer),
        Some(issuer) if issuer.kind() == IssuerKind::Zrok2Reserved
    ) {
        return Err("zrok reserved name refused");
    }
    ZrokProof::new(&issuer, proof_path, proof_response).map_err(|_| "zrok proof refused")?;
    LoopbackHttpBase::parse(proof_base_url).map_err(|_| "zrok proof invalid")?;
    LoopbackHttpBase::parse(api_base_url).map_err(|_| "zrok api endpoint refused")?;
    Ok(ZrokEndpoint {
        api_base_url,
        reserved_name,
        surface,
        proof_base_url,
        proof_path,
        proof_response,
    })
}
fn zrok_from_settings(stored: &ZrokSettings) -> Result<ZrokConfig, &'static str> {
    let ZrokEndpoint {
        api_base_url,
        reserved_name,
        surface,
        proof_base_url,
        proof_path,
        proof_response,
    } = zrok_endpoint(stored)?;
    let unlocked = stored
        .protected_account_token
        .as_ref()
        .map(|record| record.open())
        .transpose()?;
    let account_token = unlocked
        .as_deref()
        .or(stored.account_token.as_deref())
        .ok_or("zrok account token is not configured")?;
    ZrokApiClient::new(api_base_url, account_token).map_err(|error| match error {
        ZrokApiError::InvalidEndpoint => "zrok api endpoint refused",
        ZrokApiError::InvalidToken => "zrok account token refused",
        _ => "zrok api configuration refused",
    })?;
    Ok(
        ZrokConfig::new(api_base_url, account_token, reserved_name, surface).with_proof(
            proof_base_url,
            proof_path,
            proof_response,
        ),
    )
}

fn openai_key_present(stored: &OpenAiTunnelSettings) -> bool {
    stored.protected_api_key.is_some()
        || stored
            .api_key
            .as_ref()
            .is_some_and(|k| !k.is_empty() && !k.bytes().any(|b| b.is_ascii_control()))
}
fn openai_from_settings(stored: &OpenAiTunnelSettings) -> Result<OpenAiConfig, &'static str> {
    // An absent credential is actionable before probing the helper path. The
    // endpoint still validates first when configured credentials must unlock.
    // Keep the wholly empty configuration and missing tunnel-ID diagnoses.
    if stored.tunnel_id.is_some() && stored.api_key.is_none() && stored.protected_api_key.is_none()
    {
        return Err("openai api key is not configured");
    }
    let (binary, tunnel_id, surface) = openai_endpoint(stored)?;
    let unlocked = stored
        .protected_api_key
        .as_ref()
        .map(|record| record.open())
        .transpose()?;
    let value = unlocked
        .as_deref()
        .or(stored.api_key.as_deref())
        .ok_or("openai api key is not configured")?;
    if value.bytes().any(|b| b.is_ascii_control()) {
        return Err("openai api key invalid");
    }
    let api_key = OpenAiApiKey::new(value).ok_or("openai api key missing")?;
    Ok(OpenAiConfig::new(binary, tunnel_id, api_key, surface))
}
fn openai_endpoint(
    stored: &OpenAiTunnelSettings,
) -> Result<(LocatedBinary, TunnelId, McpSurface), &'static str> {
    if stored.is_empty() {
        return Err("openai tunnel credentials are not configured");
    }
    let tunnel_id = stored
        .tunnel_id
        .as_deref()
        .ok_or("openai tunnel id is not configured")?;
    let binary_path = stored
        .binary_path
        .as_deref()
        .ok_or("openai tunnel client binary is not configured")?;
    let surface = channel_surface(
        stored.surface.as_deref(),
        "openai tunnel surface is invalid",
    )?;
    let tunnel_id = TunnelId::parse(tunnel_id).map_err(|_| "openai tunnel id invalid")?;
    if binary_path.bytes().any(|b| b.is_ascii_control())
        || binary_path.starts_with(r"\\")
        || binary_path.starts_with("//")
        || !Path::new(binary_path).is_absolute()
    {
        return Err("openai tunnel client binary invalid");
    }
    let metadata =
        std::fs::metadata(binary_path).map_err(|_| "openai tunnel client binary unavailable")?;
    if !metadata.is_file() {
        return Err("openai tunnel client binary is not a regular file");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.uid() != rustix::process::geteuid().as_raw()
            && !(metadata.uid() == 0
                && crate::provider_bundle::is_packaged_path(Path::new(binary_path)))
        {
            return Err("openai tunnel client binary owner refused");
        }
        // Ownership was just established: group/other execute bits do not
        // establish that this owner can execute the saved helper.
        if metadata.mode() & 0o100 == 0 {
            return Err("openai tunnel client binary is not executable by its owner");
        }
    }
    let binary =
        LocatedBinary::new(binary_path).ok_or("openai tunnel client binary is not configured")?;
    Ok((binary, tunnel_id, surface))
}

/// Owns the started connection components for one Core runtime.
///
/// Startup order is gateway, Tailscale, zrok2, OpenAI; shutdown stops them in
/// reverse order (OpenAI child, zrok2 share, Tailscale observer, gateway
/// listener). Each stop is bounded by the adapter's own timeouts. A refused
/// provider cleanup is reported as unconfirmed, not as a successful stop.
pub struct ConnectionManager {
    state: Arc<Mutex<ConnectionsState>>,
    tailscale: Option<TailscaleProvider>,
    zrok: Option<ZrokProvider>,
    zrok_startup_cleanup_unconfirmed: bool,
    openai: Option<OpenAiProvider>,
    openai_desktop: Option<OpenAiProvider>,
    gateway: Option<GatewayProvider>,
    hosted_zrok: Option<crate::HostedZrokOwner>,
    #[cfg(any(target_os = "linux", windows))]
    hosted_tailscale: Option<crate::HostedTailscaleOwner>,
    log: BoundedLog,
}

impl ConnectionManager {
    pub fn start(
        config: ConnectionConfig,
        gateway_grant: Option<comgu_gemini_gateway::PairingGrant>,
        profile: &Path,
        server: &RunningServer,
        log: &BoundedLog,
    ) -> Self {
        Self::start_inner(config, gateway_grant, profile, server, log, None)
    }

    /// Owned profile startup may qualify an existing fixed retained route;
    /// direct programmatic fixture calls do not obtain that authority.
    pub(crate) fn start_owned(
        config: ConnectionConfig,
        gateway_grant: Option<comgu_gemini_gateway::PairingGrant>,
        profile: &Path,
        server: &RunningServer,
        log: &BoundedLog,
        lease: &Arc<comgu_profile::ProfileLease>,
        roots: &[(String, std::path::PathBuf)],
    ) -> Self {
        Self::start_inner(
            config,
            gateway_grant,
            profile,
            server,
            log,
            Some((lease, roots)),
        )
    }

    fn start_inner(
        config: ConnectionConfig,
        gateway_grant: Option<comgu_gemini_gateway::PairingGrant>,
        profile: &Path,
        server: &RunningServer,
        log: &BoundedLog,
        owner: Option<crate::gateway::RetainedGatewayOwner<'_>>,
    ) -> Self {
        let state = Arc::new(Mutex::new(ConnectionsState::all_not_configured()));
        let enablement = config.enablement;
        let [core_snapshot, desktop_snapshot] = config.retained_openai;
        let additional: Vec<_> = owner
            .into_iter()
            .flat_map(|(_, roots)| roots.iter().map(|(_, path)| path.clone()))
            .collect();
        let workspace_inputs = Arc::new(additional);
        let refusals = config.refusals;
        // An observed loss of a retained Tailscale route retires this
        // lifetime, even if the daemon recovers before the next MCP call.
        let retained_mapping = config
            .retained_gateway
            .then(|| Arc::new(std::sync::atomic::AtomicBool::new(true)));
        let gateway = match config.gateway {
            Some(gateway) if config.retained_gateway => GatewayProvider::start_retained(
                gateway,
                gateway_grant,
                profile,
                server,
                &state,
                log,
                owner,
                config.tailscale.as_ref(),
                retained_mapping.clone(),
            ),
            Some(config) => {
                GatewayProvider::start(config, gateway_grant, profile, server, &state, log)
            }
            None => {
                if enablement.gemini_gateway {
                    let status = ConnectionStatus::refused(
                        refusals
                            .gemini_gateway
                            .unwrap_or("gemini gateway configuration is unavailable"),
                    );
                    if set_gateway(&state, status) {
                        log.event("gateway_refused", &format!("reason={}", status.reason));
                    }
                }
                None
            }
        };
        let tailscale = match config.tailscale {
            Some(config) => Some(TailscaleProvider::start(
                config,
                &state,
                log,
                retained_mapping,
            )),
            None => {
                if enablement.tailscale {
                    let status = ConnectionStatus::refused(
                        refusals
                            .tailscale
                            .unwrap_or("tailscale route is not configured"),
                    );
                    if set_tailscale(&state, status) {
                        log.event(
                            "tailscale_observed",
                            &format!("state={} reason={}", status.state.as_str(), status.reason),
                        );
                    }
                }
                None
            }
        };
        let zrok = match config.zrok {
            Some(config) => ZrokProvider::start(config, server, &state, log),
            None => {
                if enablement.zrok2 {
                    let status = ConnectionStatus::refused(
                        refusals
                            .zrok2
                            .unwrap_or("zrok credentials are not configured"),
                    );
                    if set_zrok(&state, status) {
                        log.event(
                            "zrok_state",
                            &format!("state={} reason={}", status.state.as_str(), status.reason),
                        );
                    }
                }
                None
            }
        };
        // Validate the second ID against the independently configured Core
        // tunnel before either worker can start. Desktop failure is contained.
        let desktop_config = config.openai_desktop;
        let desktop_refusal = desktop_config.as_ref().and_then(|desktop| {
            let Some(core) = config
                .openai
                .as_ref()
                .filter(|core| core.surface == McpSurface::Core)
            else {
                return Some("openai desktop requires a separately configured core tunnel");
            };
            if desktop.surface != McpSurface::Desktop {
                Some("openai desktop surface refused")
            } else if desktop.tunnel_id == core.tunnel_id {
                Some("openai desktop requires a distinct tunnel id")
            } else if !server.desktop_grants_active() {
                Some("openai desktop backend or owner grants unavailable")
            } else {
                None
            }
        });
        let openai = match config.openai {
            Some(config) => OpenAiProvider::start(
                OpenAiLane::Core,
                config,
                profile,
                server,
                &state,
                log,
                crate::provider_bundle::LaunchScope::new(
                    profile,
                    Arc::clone(&workspace_inputs),
                    core_snapshot,
                ),
            ),
            None => {
                if enablement.openai_tunnel {
                    let status = ConnectionStatus::refused(
                        refusals
                            .openai_tunnel
                            .unwrap_or("openai tunnel credentials are not configured"),
                    );
                    if set_openai(&state, status) {
                        log.event(
                            "openai_state",
                            &format!("state={} reason={}", status.state.as_str(), status.reason),
                        );
                    }
                }
                None
            }
        };
        let desktop_refusal = desktop_refusal.or_else(|| {
            if desktop_config.is_none() {
                refusals.openai_desktop
            } else {
                None
            }
        });
        let openai_desktop = match (desktop_config, desktop_refusal) {
            (_, Some(reason)) => {
                if set_openai_desktop(&state, ConnectionStatus::refused(reason)) {
                    log.event(
                        "openai_desktop_state",
                        &format!("state=refused reason={reason}"),
                    );
                }
                None
            }
            (Some(config), None) => OpenAiProvider::start(
                OpenAiLane::Desktop,
                config,
                profile,
                server,
                &state,
                log,
                crate::provider_bundle::LaunchScope::new(
                    profile,
                    workspace_inputs,
                    desktop_snapshot,
                ),
            ),
            (None, _) => None,
        };
        let zrok_startup_cleanup_unconfirmed = zrok.is_none()
            && zrok_cleanup_unconfirmed(
                state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .zrok,
            );
        Self {
            state,
            tailscale,
            zrok,
            zrok_startup_cleanup_unconfirmed,
            openai,
            openai_desktop,
            gateway,
            hosted_zrok: None,
            #[cfg(any(target_os = "linux", windows))]
            hosted_tailscale: None,
            log: log.clone(),
        }
    }

    #[must_use]
    pub fn handle(&self) -> ConnectionsHandle {
        ConnectionsHandle {
            state: Arc::clone(&self.state),
        }
    }

    #[must_use]
    pub fn state(&self) -> ConnectionsState {
        self.handle().state()
    }

    #[must_use]
    pub fn gateway(&self) -> Option<&RunningGateway> {
        self.gateway.as_ref().map(GatewayProvider::gateway)
    }

    #[must_use]
    pub fn gateway_port(&self) -> Option<u16> {
        self.gateway.as_ref().map(GatewayProvider::port)
    }

    #[cfg(any(target_os = "linux", windows))]
    #[allow(clippy::too_many_arguments)] // actual owner lease and backend scope
    pub(crate) fn install_hosted_zrok(
        &mut self,
        profile: &Path,
        lease: &Arc<comgu_profile::ProfileLease>,
        grant: comgu_gemini_gateway::PairingGrant,
        settings: &crate::Settings,
        roots: &[(String, std::path::PathBuf)],
        caps: crate::EffectiveCapabilities,
        target: comgu_tunnel::LoopbackTarget,
        authenticated_desktop: Option<comgu_mcp_server::server::AuthenticatedGeminiDesktopHandle>,
    ) {
        if self.gateway.is_none() && self.zrok.is_none() {
            match crate::HostedZrokOwner::new(
                profile,
                lease,
                grant,
                settings,
                roots,
                caps,
                target,
                authenticated_desktop,
                Arc::clone(&self.state),
                self.log.clone(),
            ) {
                Ok(owner) => {
                    owner.schedule_startup_proof();
                    self.hosted_zrok = Some(owner);
                }
                Err(reason) => self
                    .log
                    .event("zrok_startup_skipped", &format!("reason={reason}")),
            }
        } else {
            self.log
                .event("zrok_startup_skipped", "reason=not_installed");
        }
    }

    #[cfg(any(target_os = "linux", windows))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn install_hosted_tailscale(
        &mut self,
        profile: &Path,
        lease: &Arc<comgu_profile::ProfileLease>,
        grant: comgu_gemini_gateway::PairingGrant,
        settings: &crate::Settings,
        roots: &[(String, std::path::PathBuf)],
        caps: crate::EffectiveCapabilities,
        target: comgu_tunnel::LoopbackTarget,
        authenticated_desktop: Option<comgu_mcp_server::server::AuthenticatedGeminiDesktopHandle>,
    ) {
        if self.gateway.is_none() && self.zrok.is_none() && self.tailscale.is_none() {
            match crate::HostedTailscaleOwner::new(
                profile,
                lease,
                grant,
                settings,
                roots,
                caps,
                target,
                authenticated_desktop,
                Arc::clone(&self.state),
                self.log.clone(),
            ) {
                Ok(owner) => {
                    self.log.event(
                        "tailscale_startup_skipped",
                        &format!("reason={}", owner.startup_skip_reason()),
                    );
                    owner.report_startup_state();
                    self.hosted_tailscale = Some(owner);
                }
                Err(reason) => self
                    .log
                    .event("tailscale_startup_skipped", &format!("reason={reason}")),
            }
        } else {
            self.log
                .event("tailscale_startup_skipped", "reason=not_installed");
        }
    }

    #[cfg(any(target_os = "linux", windows))]
    pub(crate) fn hosted_tailscale_owner(&self) -> Option<crate::HostedTailscaleOwner> {
        self.hosted_tailscale.clone()
    }

    pub(crate) fn hosted_zrok_owner(&self) -> Option<crate::HostedZrokOwner> {
        self.hosted_zrok.clone()
    }

    /// Stop every started component in reverse startup order and return the
    /// recorded steps. Calling it again is a no-op.
    pub fn shutdown(&mut self) -> Vec<ShutdownStep> {
        let mut steps = Vec::new();
        if let Some(desktop) = self.openai_desktop.take() {
            desktop.stop(&self.state, &self.log);
            steps.push(ShutdownStep::OpenAiDesktopTunnelStopped);
        }
        if let Some(openai) = self.openai.take() {
            openai.stop(&self.state, &self.log);
            steps.push(ShutdownStep::OpenAiTunnelStopped);
        }
        if let Some(zrok) = self.zrok.take() {
            steps.push(if zrok.stop(&self.state, &self.log) {
                ShutdownStep::ZrokStopped
            } else {
                ShutdownStep::ZrokCleanupUnconfirmed
            });
        } else if std::mem::take(&mut self.zrok_startup_cleanup_unconfirmed) {
            steps.push(ShutdownStep::ZrokCleanupUnconfirmed);
        }
        if let Some(tailscale) = self.tailscale.take() {
            tailscale.stop(&self.state, &self.log);
            steps.push(ShutdownStep::TailscaleStopped);
        }
        #[cfg(any(target_os = "linux", windows))]
        if let Some(owner) = self.hosted_tailscale.take() {
            owner.shutdown();
        }
        if let Some(owner) = self.hosted_zrok.take()
            && owner.shutdown()
        {
            steps.push(ShutdownStep::GatewayStopped);
        }
        if let Some(gateway) = self.gateway.take() {
            gateway.stop(&self.state, &self.log);
            steps.push(ShutdownStep::GatewayStopped);
        }
        steps
    }
}

impl Drop for ConnectionManager {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

pub(crate) fn set_tailscale(
    state: &Arc<Mutex<ConnectionsState>>,
    status: ConnectionStatus,
) -> bool {
    let mut guard = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let changed = guard.tailscale != status;
    guard.tailscale = status;
    changed
}

pub(crate) fn set_zrok(state: &Arc<Mutex<ConnectionsState>>, status: ConnectionStatus) -> bool {
    let mut guard = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let changed = guard.zrok != status;
    guard.zrok = status;
    changed
}

pub(crate) fn set_openai(state: &Arc<Mutex<ConnectionsState>>, status: ConnectionStatus) -> bool {
    let mut guard = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let changed = guard.openai != status;
    guard.openai = status;
    changed
}

pub(crate) fn set_openai_desktop(
    state: &Arc<Mutex<ConnectionsState>>,
    status: ConnectionStatus,
) -> bool {
    let mut guard = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let changed = guard.openai_desktop != status;
    guard.openai_desktop = status;
    changed
}

pub(crate) fn set_gateway(state: &Arc<Mutex<ConnectionsState>>, status: ConnectionStatus) -> bool {
    let mut guard = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let changed = guard.gateway != status;
    guard.gateway = status;
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedicated_openai_lanes_choose_only_their_exact_private_surface() {
        use comgu_core_backend::NativeCoreBackend;
        use comgu_files::ApprovedRoots;
        use comgu_mcp_server::{
            LiveContext, McpServer, McpServerConfig, UnavailableDesktopBackend,
        };
        let server = McpServer::new(
            McpServerConfig::new(
                "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
                "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC",
                "synthetic",
            )
            .unwrap(),
            || LiveContext {
                capabilities: crate::desktop_capabilities(),
            },
            NativeCoreBackend::new(Arc::new(ApprovedRoots::new())),
        )
        .with_desktop_backend(UnavailableDesktopBackend)
        .start()
        .unwrap();
        assert_eq!(
            OpenAiLane::Core
                .target(McpSurface::Core, &server)
                .unwrap()
                .url(),
            server.core_url()
        );
        assert_eq!(
            OpenAiLane::Desktop
                .target(McpSurface::Desktop, &server)
                .unwrap()
                .url(),
            server.desktop_url()
        );
        assert_ne!(server.core_url(), server.desktop_url());
        assert!(
            OpenAiLane::Core
                .target(McpSurface::Desktop, &server)
                .is_none()
        );
        assert!(
            OpenAiLane::Desktop
                .target(McpSurface::Core, &server)
                .is_none()
        );
        assert!(
            OpenAiLane::Desktop
                .target(McpSurface::Gemini, &server)
                .is_none()
        );
        assert!(McpSurface::Desktop.target(&server).is_none());
    }

    #[test]
    fn desktop_config_uses_distinct_validated_id_and_never_replaces_core() {
        let core_id = "tunnel_0123456789abcdef0123456789abcdef";
        let desktop_id = "tunnel_abcdef0123456789abcdef0123456789";
        let core = OpenAiConfig::new(
            LocatedBinary::new("/synthetic/tunnel-client").unwrap(),
            TunnelId::parse(core_id).unwrap(),
            OpenAiApiKey::new("synthetic-test-key").unwrap(),
            McpSurface::Core,
        );
        assert_eq!(
            core.for_desktop_tunnel_id("bad").unwrap_err(),
            "openai desktop tunnel id invalid"
        );
        assert_eq!(
            core.for_desktop_tunnel_id(core_id).unwrap_err(),
            "openai desktop requires a distinct tunnel id"
        );
        let desktop = core.for_desktop_tunnel_id(desktop_id).unwrap();
        assert_eq!(desktop.surface, McpSurface::Desktop);
        assert_eq!(desktop.tunnel_id, TunnelId::parse(desktop_id).unwrap());
        assert_eq!(core.surface, McpSurface::Core);
        assert_eq!(core.tunnel_id, TunnelId::parse(core_id).unwrap());
        assert_eq!(core.watch_interval_ms, 1_000);
        assert!(desktop.binary == core.binary && desktop.api_key == core.api_key);
    }

    #[test]
    fn desktop_saved_id_is_optional_and_invalidity_is_contained() {
        let core_id = "tunnel_0123456789abcdef0123456789abcdef";
        let desktop_id = "tunnel_abcdef0123456789abcdef0123456789";
        let mut settings = crate::settings::Settings::default();
        settings.connections.openai_tunnel = true;
        let stored = &mut settings.connection_settings.openai_tunnel;
        stored.tunnel_id = Some(core_id.to_owned());
        stored.api_key = Some("synthetic-test-key".to_owned());
        // A real admitted owner executable, never launched by this config test.
        stored.binary_path = Some(
            std::env::current_exe()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        );
        let config = ConnectionConfig::from_settings(&settings);
        assert!(config.openai.is_some());
        assert!(config.openai_desktop.is_none());
        assert!(config.refusals.openai_desktop.is_none());

        for (id, expected) in [
            (core_id, "openai desktop requires a distinct tunnel id"),
            ("malformed", "openai desktop tunnel id invalid"),
        ] {
            settings.connection_settings.openai_tunnel.desktop_tunnel_id = Some(id.to_owned());
            let config = ConnectionConfig::from_settings(&settings);
            assert_eq!(
                config.openai.unwrap().tunnel_id,
                TunnelId::parse(core_id).unwrap()
            );
            assert!(config.openai_desktop.is_none());
            assert_eq!(config.refusals.openai_desktop, Some(expected));
        }
        settings.connection_settings.openai_tunnel.desktop_tunnel_id = Some(desktop_id.to_owned());
        let config = ConnectionConfig::from_settings(&settings);
        assert_eq!(config.openai.unwrap().surface, McpSurface::Core);
        let desktop = config.openai_desktop.unwrap();
        assert_eq!(desktop.surface, McpSurface::Desktop);
        assert_eq!(desktop.tunnel_id, TunnelId::parse(desktop_id).unwrap());

        // Saving an ID is not an enable action, and disabling the existing
        // owner provider must leave both children not configured.
        settings.connections.openai_tunnel = false;
        let disabled = ConnectionConfig::from_settings(&settings);
        assert!(disabled.openai.is_none() && disabled.openai_desktop.is_none());
        assert!(disabled.refusals.openai_desktop.is_none());
    }

    #[test]
    fn statuses_carry_fixed_labels_and_default_to_not_configured() {
        let state = ConnectionsState::all_not_configured();
        for status in [state.tailscale, state.zrok, state.openai, state.gateway] {
            assert_eq!(status.state, ConnectionState::NotConfigured);
            assert_eq!(status.reason, "not configured");
            assert_eq!(status.state.as_str(), "not_configured");
        }
        assert_eq!(ConnectionStatus::running("r").state.as_str(), "running");
        assert_eq!(ConnectionStatus::stopped("s").state.as_str(), "stopped");
        assert_eq!(ConnectionStatus::refused("f").state.as_str(), "refused");
        let handle = ConnectionsHandle::default();
        assert_eq!(handle.state(), state);
    }

    #[test]
    fn config_debug_redacts_credentials_and_issuers() {
        let zrok = ZrokConfig::new(
            "http://127.0.0.1:43829",
            "zrok_test_secret_token",
            "tan-comgu-mcp",
            McpSurface::Core,
        )
        .with_proof(
            "http://127.0.0.1:43830",
            "/.well-known/comgu-route-check/secret-proof-path",
            "secret-proof-response",
        );
        let debug = format!("{zrok:?}");
        for secret in [
            "zrok_test_secret_token",
            "secret-proof-path",
            "secret-proof-response",
        ] {
            assert!(!debug.contains(secret), "zrok Debug leaked {secret}");
        }
        let gateway = GeminiGatewayConfig::start(
            RouteSpec::Manual {
                issuer: "https://bridge.example.test".to_owned(),
            },
            0,
        );
        let debug = format!("{gateway:?}");
        assert!(!debug.contains("bridge.example.test"));
    }
}
