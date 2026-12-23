//! Connection planning across the OpenAI, cloudflared and manual providers.
//!
//! The planner composes the provider adapters without binding a listener,
//! launching a process or reading a credential. It preserves the v4.1.7
//! ownership rules: Core is always published, Desktop is optional and its
//! failure never fails Core, OpenAI keeps separate Core and Desktop tunnel
//! IDs, whole-origin transports share one public URL, and Linux may keep
//! Desktop tools on the Core connector only when explicitly configured.

use std::fmt;

use crate::cloudflared::{CloudflaredLaunchPlan, plan_cloudflared_tunnel};
use crate::openai::{OpenAiApiKey, OpenAiLaunchPlan, SurfaceLabel, TunnelId, plan_openai_tunnel};
use crate::refusal::{Refusal, RouteCredentialState};
use crate::target::{LocatedBinary, LoopbackTarget, PublicUrl};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TunnelKind {
    OpenAi,
    Cloudflared,
    Manual,
}

impl TunnelKind {
    #[must_use]
    pub fn from_config(value: &str) -> Option<Self> {
        match value {
            "openai" => Some(Self::OpenAi),
            "cloudflared" => Some(Self::Cloudflared),
            "manual" => Some(Self::Manual),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Platform {
    Linux,
    Windows,
    MacOs,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DesktopRights {
    pub requested: bool,
    pub supported: bool,
    pub available: bool,
}

impl DesktopRights {
    #[must_use]
    pub const fn none() -> Self {
        Self {
            requested: false,
            supported: false,
            available: false,
        }
    }

    #[must_use]
    pub const fn available() -> Self {
        Self {
            requested: true,
            supported: true,
            available: true,
        }
    }

    #[must_use]
    pub const fn is_available(&self) -> bool {
        self.requested && self.supported && self.available
    }
}

#[derive(Clone, Default)]
pub struct AvailableBinaries {
    pub tunnel_client: Option<LocatedBinary>,
    pub cloudflared: Option<LocatedBinary>,
}

impl fmt::Debug for AvailableBinaries {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("AvailableBinaries")
            .field("tunnel_client", &self.tunnel_client)
            .field("cloudflared", &self.cloudflared)
            .finish()
    }
}

/// Stored tunnel settings. Empty strings mean "unset", matching v4 config.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TunnelSettings<'a> {
    pub kind: TunnelKind,
    pub core_tunnel_id: &'a str,
    pub desktop_tunnel_id: &'a str,
    pub binary_path: &'a str,
    pub linux_desktop_on_core: bool,
}

/// The existing loopback MCP endpoints for both surfaces. The paths carry
/// the separate Core and Desktop route credentials.
#[derive(Clone)]
pub struct LocalEndpoint {
    pub core: LoopbackTarget,
    pub desktop: LoopbackTarget,
}

impl fmt::Debug for LocalEndpoint {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("LocalEndpoint")
            .field("core", &self.core)
            .field("desktop", &self.desktop)
            .finish()
    }
}

pub struct ConnectionInputs<'a> {
    pub platform: Platform,
    pub settings: &'a TunnelSettings<'a>,
    pub route_credentials: RouteCredentialState,
    pub desktop: DesktopRights,
    pub binaries: &'a AvailableBinaries,
    pub api_key: Option<&'a str>,
    pub local: &'a LocalEndpoint,
    pub discovery_headers: &'a [(String, String)],
    pub health_url_file: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalServerPlan {
    /// The existing loopback MCP server starts first, as in v4.
    pub start_existing_loopback: bool,
    /// The tunnel adapters never bind a new public or local listener.
    pub bind_new_listener: bool,
}

pub struct ManualPlan {
    local_url: LoopbackTarget,
}

impl ManualPlan {
    #[must_use]
    pub fn local_url(&self) -> &LoopbackTarget {
        &self.local_url
    }

    /// Manual routing never invents a public URL.
    #[must_use]
    pub fn public_url(&self) -> Option<PublicUrl> {
        None
    }

    #[must_use]
    pub fn detail(&self) -> &'static str {
        "Local server running. Expose it with your own tunnel and use the URL below."
    }
}

impl fmt::Debug for ManualPlan {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ManualPlan")
            .field("local_url", &self.local_url)
            .finish()
    }
}

pub enum CorePlan {
    OpenAi(OpenAiLaunchPlan),
    Cloudflared(CloudflaredLaunchPlan),
    Manual(ManualPlan),
}

impl fmt::Debug for CorePlan {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OpenAi(plan) => out.debug_tuple("CorePlan::OpenAi").field(plan).finish(),
            Self::Cloudflared(plan) => out
                .debug_tuple("CorePlan::Cloudflared")
                .field(plan)
                .finish(),
            Self::Manual(plan) => out.debug_tuple("CorePlan::Manual").field(plan).finish(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DesktopNotPublished {
    MissingDesktopTunnelId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DesktopFailure {
    InvalidDesktopTunnelId,
    SharedTunnelId,
}

pub enum DesktopPlan {
    /// Desktop permissions are not requested, supported or proven.
    NotRequested,
    /// Linux OpenAI shared mode: Desktop tools ride the Core connector.
    SharedOnCore,
    /// Cloudflared/manual: Desktop is reachable at its own path on the same
    /// public origin; no second tunnel is started.
    WholeOriginSibling,
    /// OpenAI path with a separate, distinct Desktop tunnel ID.
    OpenAiSeparate(OpenAiLaunchPlan),
    /// OpenAI path with no Desktop tunnel ID configured yet.
    NotPublished(DesktopNotPublished),
    /// Contained Desktop failure: Core stays up.
    Failed(DesktopFailure),
}

impl fmt::Debug for DesktopPlan {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRequested => out.write_str("DesktopPlan::NotRequested"),
            Self::SharedOnCore => out.write_str("DesktopPlan::SharedOnCore"),
            Self::WholeOriginSibling => out.write_str("DesktopPlan::WholeOriginSibling"),
            Self::OpenAiSeparate(plan) => out
                .debug_tuple("DesktopPlan::OpenAiSeparate")
                .field(plan)
                .finish(),
            Self::NotPublished(reason) => out
                .debug_tuple("DesktopPlan::NotPublished")
                .field(reason)
                .finish(),
            Self::Failed(reason) => out
                .debug_tuple("DesktopPlan::Failed")
                .field(reason)
                .finish(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SurfaceProjection {
    /// Linux + OpenAI + explicit `linuxDesktopOnCore`.
    pub desktop_on_core: bool,
    pub core_listed: bool,
    pub desktop_listed: bool,
    pub desktop_tools_on_core: bool,
}

pub struct ConnectionPlan {
    pub local_server: LocalServerPlan,
    pub core: CorePlan,
    pub desktop: DesktopPlan,
    pub surfaces: SurfaceProjection,
}

impl fmt::Debug for ConnectionPlan {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ConnectionPlan")
            .field("local_server", &self.local_server)
            .field("core", &self.core)
            .field("desktop", &self.desktop)
            .field("surfaces", &self.surfaces)
            .finish()
    }
}

#[must_use]
pub fn desktop_uses_core(platform: Platform, settings: &TunnelSettings<'_>) -> bool {
    platform == Platform::Linux
        && settings.kind == TunnelKind::OpenAi
        && settings.linux_desktop_on_core
}

/// Plans one connection generation. Fails closed when a required right
/// cannot be proven; Desktop-only problems are contained in `DesktopPlan`.
pub fn plan_connection(inputs: &ConnectionInputs<'_>) -> Result<ConnectionPlan, Refusal> {
    if inputs.route_credentials != RouteCredentialState::ExistingPair {
        return Err(Refusal::RouteCredentialsNotReady(inputs.route_credentials));
    }
    let settings = inputs.settings;
    let desktop_on_core = desktop_uses_core(inputs.platform, settings);
    let desktop_available = inputs.desktop.is_available();
    let (core, desktop) = match settings.kind {
        TunnelKind::OpenAi => {
            let api_key = inputs
                .api_key
                .and_then(OpenAiApiKey::new)
                .ok_or(Refusal::MissingApiKey)?;
            let core_id = TunnelId::parse(settings.core_tunnel_id)
                .map_err(|_| Refusal::InvalidCoreTunnelId)?;
            let binary = inputs
                .binaries
                .tunnel_client
                .clone()
                .ok_or(Refusal::MissingTunnelClient)?;
            let core_plan = plan_openai_tunnel(
                binary.clone(),
                core_id.clone(),
                api_key.clone(),
                inputs.local.core.clone(),
                inputs.discovery_headers,
                inputs.health_url_file,
                SurfaceLabel::Core,
            )?;
            let desktop_plan = if !desktop_available {
                DesktopPlan::NotRequested
            } else if desktop_on_core {
                DesktopPlan::SharedOnCore
            } else if settings.desktop_tunnel_id.is_empty() {
                DesktopPlan::NotPublished(DesktopNotPublished::MissingDesktopTunnelId)
            } else {
                match TunnelId::parse(settings.desktop_tunnel_id) {
                    Err(_) => DesktopPlan::Failed(DesktopFailure::InvalidDesktopTunnelId),
                    Ok(desktop_id) if desktop_id == core_id => {
                        DesktopPlan::Failed(DesktopFailure::SharedTunnelId)
                    }
                    Ok(desktop_id) => {
                        let plan = plan_openai_tunnel(
                            binary,
                            desktop_id,
                            api_key,
                            inputs.local.desktop.clone(),
                            inputs.discovery_headers,
                            inputs.health_url_file,
                            SurfaceLabel::Desktop,
                        )?;
                        DesktopPlan::OpenAiSeparate(plan)
                    }
                }
            };
            (CorePlan::OpenAi(core_plan), desktop_plan)
        }
        TunnelKind::Cloudflared => {
            let binary = inputs
                .binaries
                .cloudflared
                .clone()
                .ok_or(Refusal::MissingCloudflared)?;
            let core_plan = plan_cloudflared_tunnel(binary, &inputs.local.core);
            let desktop_plan = if desktop_available {
                DesktopPlan::WholeOriginSibling
            } else {
                DesktopPlan::NotRequested
            };
            (CorePlan::Cloudflared(core_plan), desktop_plan)
        }
        TunnelKind::Manual => {
            let core_plan = CorePlan::Manual(ManualPlan {
                local_url: inputs.local.core.clone(),
            });
            let desktop_plan = if desktop_available {
                DesktopPlan::WholeOriginSibling
            } else {
                DesktopPlan::NotRequested
            };
            (core_plan, desktop_plan)
        }
    };
    Ok(ConnectionPlan {
        local_server: LocalServerPlan {
            start_existing_loopback: true,
            bind_new_listener: false,
        },
        core,
        desktop,
        surfaces: SurfaceProjection {
            desktop_on_core,
            core_listed: true,
            desktop_listed: desktop_available && !desktop_on_core,
            desktop_tools_on_core: desktop_on_core && desktop_available,
        },
    })
}

/// Core-affecting transport settings normalized the way v4 compares them:
/// hidden OpenAI IDs do not bounce a cloudflared/manual connection, and a
/// manual binary path is irrelevant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CoreTransport<'a> {
    pub kind: TunnelKind,
    pub tunnel_id: &'a str,
    pub binary_path: &'a str,
}

#[must_use]
pub fn core_transport<'a>(settings: &'a TunnelSettings<'a>) -> CoreTransport<'a> {
    CoreTransport {
        kind: settings.kind,
        tunnel_id: if settings.kind == TunnelKind::OpenAi {
            settings.core_tunnel_id
        } else {
            ""
        },
        binary_path: if settings.kind == TunnelKind::Manual {
            ""
        } else {
            settings.binary_path
        },
    }
}

#[must_use]
pub fn same_core_transport(left: &CoreTransport<'_>, right: &CoreTransport<'_>) -> bool {
    left == right
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsChange {
    NoOp,
    /// Disconnected with a pending shared-Desktop reconnect on the OpenAI path.
    Connect,
    /// Desktop permission boundary or `linuxDesktopOnCore` changed.
    ReconnectDesktopCapabilities,
    /// Core transport method, ID or binary path changed.
    ReconnectCore,
    /// OpenAI Desktop tunnel ID changed: stop the old tunnel, apply the new.
    HotSwapDesktop,
    /// OpenAI Desktop is no longer available: stop its tunnel.
    StopDesktop,
}

pub struct SettingsChangeInputs<'a> {
    pub connected: bool,
    pub pending_shared_desktop_reconnect: bool,
    pub active_core_transport: Option<CoreTransport<'a>>,
    pub active_desktop_requested: bool,
    pub active_desktop_on_core: bool,
    pub active_desktop_tunnel_id: Option<&'a str>,
    pub desired: &'a TunnelSettings<'a>,
    pub desired_desktop_requested: bool,
    pub desired_desktop_available: bool,
    pub platform: Platform,
}

/// Pure model of v4 `applySettings`: decides whether a settings save needs a
/// reconnect, a Desktop hot-swap, a Desktop stop or nothing at all.
#[must_use]
pub fn plan_settings_change(inputs: &SettingsChangeInputs<'_>) -> SettingsChange {
    let desired_on_core = desktop_uses_core(inputs.platform, inputs.desired);
    if !inputs.connected {
        return if inputs.pending_shared_desktop_reconnect
            && inputs.desired.kind == TunnelKind::OpenAi
        {
            SettingsChange::Connect
        } else {
            SettingsChange::NoOp
        };
    }
    if inputs.desired_desktop_requested != inputs.active_desktop_requested
        || desired_on_core != inputs.active_desktop_on_core
    {
        return SettingsChange::ReconnectDesktopCapabilities;
    }
    let desired_transport = core_transport(inputs.desired);
    if let Some(active) = &inputs.active_core_transport {
        if !same_core_transport(active, &desired_transport) {
            return SettingsChange::ReconnectCore;
        }
    }
    if inputs.desired.kind != TunnelKind::OpenAi {
        return SettingsChange::NoOp;
    }
    if inputs.active_desktop_on_core {
        return SettingsChange::NoOp;
    }
    if !inputs.desired_desktop_available {
        return SettingsChange::StopDesktop;
    }
    if inputs.active_desktop_tunnel_id == Some(inputs.desired.desktop_tunnel_id) {
        return SettingsChange::NoOp;
    }
    SettingsChange::HotSwapDesktop
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectionState {
    Disconnected,
    StartingServer,
    ConnectingTunnel,
    Connected,
    Offline,
    AuthFailed,
    TunnelUnavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SurfaceState {
    Off,
    Starting,
    Live,
    Error,
}

/// Projects a whole-connection tunnel report onto one connector card.
#[must_use]
pub fn surface_state_for_connection(state: ConnectionState) -> SurfaceState {
    match state {
        ConnectionState::Connected => SurfaceState::Live,
        ConnectionState::StartingServer | ConnectionState::ConnectingTunnel => {
            SurfaceState::Starting
        }
        ConnectionState::Disconnected
        | ConnectionState::Offline
        | ConnectionState::AuthFailed
        | ConnectionState::TunnelUnavailable => SurfaceState::Error,
    }
}
