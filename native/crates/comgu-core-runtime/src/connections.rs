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
use crate::providers::{OpenAiProvider, TailscaleProvider, ZrokProvider};
use comgu_gemini_gateway::{Clock, PinStyle, RouteSpec, RunningGateway};
use comgu_mcp_server::RunningServer;
use comgu_tunnel::{
    LocalApiEndpoint, LocalListener, LocatedBinary, LoopbackTarget, OpenAiApiKey, TailscaleRoute,
    TunnelId,
};
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Profile subdirectory owned by the Gemini gateway (`pairing.json`,
/// `handshake-status.ndjson` and the saved route/resume records).
pub const GATEWAY_STATE_DIR: &str = "gemini";
/// Loopback health URL file written by the OpenAI `tunnel-client` child.
pub const OPENAI_HEALTH_FILE: &str = "openai-tunnel-health.url";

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
    pub gateway: ConnectionStatus,
}

impl ConnectionsState {
    #[must_use]
    pub const fn all_not_configured() -> Self {
        Self {
            tailscale: ConnectionStatus::not_configured(),
            zrok: ConnectionStatus::not_configured(),
            openai: ConnectionStatus::not_configured(),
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
    Gemini,
}

impl McpSurface {
    pub(crate) fn target(self, server: &RunningServer) -> Option<LoopbackTarget> {
        let url = match self {
            Self::Core => server.core_url(),
            Self::Gemini => server.gemini_url(),
        };
        LoopbackTarget::parse(url).ok()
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
            watch_interval_ms: 250,
            extra_env: Vec::new(),
        }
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

/// Connection components the Core starts with the runtime. Every component
/// config is optional; an unset component reports `NotConfigured` and never
/// starts, unless its enablement flag requests it without configuration, in
/// which case it reports `Refused` with a fixed reason.
#[derive(Default)]
pub struct ConnectionConfig {
    pub tailscale: Option<TailscaleConfig>,
    pub zrok: Option<ZrokConfig>,
    pub openai: Option<OpenAiConfig>,
    pub gateway: Option<GeminiGatewayConfig>,
    pub enablement: ConnectionEnablement,
}

impl ConnectionConfig {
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
        self.openai = Some(config);
        self
    }

    #[must_use]
    pub fn with_gateway(mut self, config: GeminiGatewayConfig) -> Self {
        self.gateway = Some(config);
        self
    }

    #[must_use]
    pub fn with_enablement(mut self, enablement: ConnectionEnablement) -> Self {
        self.enablement = enablement;
        self
    }

    /// Build the runtime connection configuration from v5 settings. Only the
    /// Gemini gateway can be restored from profile-owned pairing state without
    /// credentials; the other enabled components are marked enabled and are
    /// reported as refused until their configuration and credentials are
    /// supplied by a later slice.
    #[must_use]
    pub fn from_settings(settings: &crate::settings::Settings) -> Self {
        let enablement = settings.connections;
        let mut config = Self::new().with_enablement(enablement);
        if enablement.gemini_gateway {
            config = config.with_gateway(GeminiGatewayConfig::restore(0));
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
        Self {
            tailscale: self.tailscale.or(fallback.tailscale),
            zrok: self.zrok.or(fallback.zrok),
            openai: self.openai.or(fallback.openai),
            gateway: self.gateway.or(fallback.gateway),
            enablement: ConnectionEnablement {
                gemini_gateway: self.enablement.gemini_gateway
                    || fallback.enablement.gemini_gateway,
                tailscale: self.enablement.tailscale || fallback.enablement.tailscale,
                zrok2: self.enablement.zrok2 || fallback.enablement.zrok2,
                openai_tunnel: self.enablement.openai_tunnel || fallback.enablement.openai_tunnel,
            },
        }
    }
}

/// Owns the started connection components for one Core runtime.
///
/// Startup order is gateway, Tailscale, zrok2, OpenAI; shutdown stops them in
/// reverse order (OpenAI child, zrok2 share, Tailscale observer, gateway
/// listener). Each stop is bounded by the adapter's own timeouts and leaves
/// no child process, share or listener behind.
pub struct ConnectionManager {
    state: Arc<Mutex<ConnectionsState>>,
    tailscale: Option<TailscaleProvider>,
    zrok: Option<ZrokProvider>,
    openai: Option<OpenAiProvider>,
    gateway: Option<GatewayProvider>,
    log: BoundedLog,
}

impl ConnectionManager {
    pub fn start(
        config: ConnectionConfig,
        profile: &Path,
        server: &RunningServer,
        log: &BoundedLog,
    ) -> Self {
        let state = Arc::new(Mutex::new(ConnectionsState::all_not_configured()));
        let enablement = config.enablement;
        let gateway = match config.gateway {
            Some(config) => GatewayProvider::start(config, profile, server, &state, log),
            None => {
                if enablement.gemini_gateway {
                    let status =
                        ConnectionStatus::refused("gemini gateway configuration is unavailable");
                    if set_gateway(&state, status) {
                        log.event("gateway_refused", &format!("reason={}", status.reason));
                    }
                }
                None
            }
        };
        let tailscale = match config.tailscale {
            Some(config) => Some(TailscaleProvider::start(config, &state, log)),
            None => {
                if enablement.tailscale {
                    let status = ConnectionStatus::refused("tailscale route is not configured");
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
                    let status = ConnectionStatus::refused("zrok credentials are not configured");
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
        let openai = match config.openai {
            Some(config) => OpenAiProvider::start(config, profile, server, &state, log),
            None => {
                if enablement.openai_tunnel {
                    let status =
                        ConnectionStatus::refused("openai tunnel credentials are not configured");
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
        Self {
            state,
            tailscale,
            zrok,
            openai,
            gateway,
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

    /// Stop every started component in reverse startup order and return the
    /// recorded steps. Calling it again is a no-op.
    pub fn shutdown(&mut self) -> Vec<ShutdownStep> {
        let mut steps = Vec::new();
        if let Some(openai) = self.openai.take() {
            openai.stop(&self.state, &self.log);
            steps.push(ShutdownStep::OpenAiTunnelStopped);
        }
        if let Some(zrok) = self.zrok.take() {
            zrok.stop(&self.state, &self.log);
            steps.push(ShutdownStep::ZrokStopped);
        }
        if let Some(tailscale) = self.tailscale.take() {
            tailscale.stop(&self.state, &self.log);
            steps.push(ShutdownStep::TailscaleStopped);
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
