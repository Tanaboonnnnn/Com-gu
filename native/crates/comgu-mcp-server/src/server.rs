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

use crate::http::{self, BodyError, DEFAULT_BODY_LIMIT, HeadError, Headers, RequestHead, Response};
use crate::request_id::normalize_request_id;
use crate::strict_json;
use crate::surface::{
    PROFILES, PROTECTED_RESOURCE_PREFIX, ResolvedTool, SurfaceEndpoint, SurfaceProfile,
};
use crate::tools::{
    CoreBackend, CoreTool, DesktopBackend, DesktopOwnerAuthority, DesktopTool, DesktopToolCall,
    LiveContext, SurfaceStateProjection, SurfaceToolState, ToolCall, ToolContent, ToolOutcome,
    UnavailableDesktopBackend, assess_desktop_live, assess_live, desktop_disabled_message,
    disabled_message, withheld_core_outcome,
};
use comgu_core_mcp_admission::{InvalidCredentialSet, Purpose, RouteCredentials, Surface};
use comgu_core_mcp_envelope::{
    Body, Claim, Decision, Era, Id, InitParams, LEGACY_VERSIONS, MODERN_VERSION, MODERN_VERSIONS,
    Method, Rejection, Reply, Request, negotiate,
};
use comgu_mcp_discovery_cache::{
    EffectiveCapabilities, ExposureCache, ExposureSnapshot, Prerequisite,
};
use serde_json::{Value, json};
use std::fmt;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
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
const KEEP_ALIVE_IDLE: Duration = Duration::from_secs(30);

const META_VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const META_CAPABILITIES_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const SERVER_INFO_META_KEY: &str = "io.modelcontextprotocol/serverInfo";

/// Configuration for one MCP listener. The three tokens are the persisted
/// per-surface route credentials (Core, Desktop and the Gemini combined
/// route); they are validated by the admission crate and never logged.
pub struct McpServerConfig {
    credentials: RouteCredentials,
    routes: [String; 3],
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
            routes: [
                SurfaceProfile::of(Surface::Core).route_path(core_token),
                SurfaceProfile::of(Surface::Desktop).route_path(desktop_token),
                SurfaceProfile::of(Surface::Gemini).route_path(gemini_token),
            ],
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
    listener_live: Arc<AtomicBool>,
    authenticated_gemini_desktop: Option<AuthenticatedGeminiDesktopHandle>,
    desktop_live: Option<Arc<dyn Fn() -> LiveContext + Send + Sync>>,
    core_guard: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    gemini_caps: Option<EffectiveCapabilities>,
    gemini_file_catalog: bool,
    gemini_full_catalog: bool,
    gemini_image_catalog: bool,
    gemini_generic_patch_catalog: bool,
    gemini_edit_catalog: bool,
    port: u16,
    endpoints: [SurfaceEndpoint; 3],
    shared_origin: Option<SharedOriginAccess>,
    caches: Arc<[Mutex<ExposureCache>; 3]>,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Local in-process owner access only. Never serialize or Debug the route
/// credentials; the caller may display them in an explicitly requested native
/// dialog while this exact listener and saved owner intent remain current.
#[derive(Clone)]
pub struct SharedOriginAccess {
    listener_live: Arc<AtomicBool>,
    guard: comgu_files::OwnerAuthority,
    core_url: String,
    desktop_url: Option<String>,
}

impl SharedOriginAccess {
    #[must_use]
    pub fn is_current(&self) -> bool {
        self.listener_live.load(Ordering::Acquire)
            && (self.guard)()
            && self.listener_live.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn local_urls(&self) -> Option<(String, Option<String>)> {
        self.is_current()
            .then(|| (self.core_url.clone(), self.desktop_url.clone()))
    }
}

/// Cloneable read-only handle to the listener's per-surface exposure caches.
/// Projecting never widens exposure; it only reads the current snapshots.
#[derive(Clone)]
pub struct SurfaceProjectionHandle {
    core_guard: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    equivalent_file_guard: Option<comgu_files::OwnerAuthority>,
    gemini_desktop: Option<GeminiDesktopProjection>,
    gemini_command: Option<GeminiCommandProjection>,
    gemini_caps: Option<EffectiveCapabilities>,
    gemini_file_catalog: bool,
    gemini_full_catalog: bool,
    gemini_image_catalog: bool,
    gemini_generic_patch_catalog: bool,
    gemini_edit_catalog: bool,
    caches: Arc<[Mutex<ExposureCache>; 3]>,
}

#[derive(Clone)]
struct GeminiDesktopProjection {
    ceiling: EffectiveCapabilities,
    owner_authority: DesktopOwnerAuthority,
    listener_live: Arc<AtomicBool>,
}

#[derive(Clone)]
struct GeminiCommandProjection {
    listener_live: Arc<AtomicBool>,
    guard: comgu_files::OwnerAuthority,
    backend: Arc<dyn GeminiCommandBackend>,
}

impl SurfaceProjectionHandle {
    /// Local listening and metadata probes alone do not constitute MCP traffic.
    #[must_use]
    pub fn request_seen(&self, surface: &str) -> bool {
        PROFILES
            .iter()
            .find(|p| p.surface_name() == surface)
            .is_some_and(|profile| {
                let key = profile.cache_surface();
                self.caches[key.index()]
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .request_seen(key)
            })
    }

    /// Project every surface's current exposure and live guard state for the
    /// supplied capabilities.
    #[must_use]
    pub fn project(&self, capabilities: EffectiveCapabilities) -> Vec<SurfaceStateProjection> {
        let core_current = self.core_guard.as_ref().is_none_or(|guard| guard());
        let equivalent_current = self
            .equivalent_file_guard
            .as_ref()
            .is_none_or(|guard| guard());
        // Existing local ToolsState request, not an OAuth connection claim
        // or new background poll. Retired owner/root scope is no longer live.
        let command_current = capabilities.command
            && self.gemini_command.as_ref().is_some_and(|scope| {
                scope.listener_live.load(Ordering::Acquire)
                    && (scope.guard)()
                    && !scope.backend.command_workspaces().is_empty()
                    && scope.listener_live.load(Ordering::Acquire)
            });
        PROFILES
            .iter()
            .map(|profile| {
                let snapshot = self.caches[profile.cache_surface().index()]
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .snapshot(profile.cache_surface());
                let effective = if (profile.cache_surface() == Surface::Core && !core_current)
                    || (profile.cache_surface() == Surface::Gemini && !equivalent_current)
                {
                    EffectiveCapabilities::default()
                } else if profile.cache_surface() == Surface::Gemini {
                    self.gemini_caps
                        .map_or(capabilities, |caps| capabilities.intersection(caps))
                } else {
                    capabilities
                };
                let mut projection = profile.project(snapshot, effective);
                if self.gemini_file_catalog && profile.cache_surface() == Surface::Gemini {
                    projection.tools.retain(|tool| {
                        gemini_file_tool(
                            tool.name,
                            self.gemini_image_catalog,
                            self.gemini_generic_patch_catalog,
                        )
                    });
                    if let Some(tool) = projection
                        .tools
                        .iter_mut()
                        .find(|tool| tool.name == "apply_patch")
                    {
                        // Gemini generic edits require read AND edit even
                        // though the generic Core tool's coarse gate accepts
                        // other file operations on other surfaces.
                        tool.live = if self.gemini_full_catalog {
                            effective.create
                                || effective.edit
                                || effective.move_file
                                || effective.delete_file
                        } else {
                            effective.read && effective.edit
                        };
                    }
                    if self.gemini_edit_catalog
                        && assess_live(
                            snapshot,
                            CoreTool::ApplyPatch,
                            LiveContext {
                                capabilities: effective,
                            },
                        ) != Prerequisite::NotRegistered
                    {
                        projection.tools.push(SurfaceToolState {
                            name: GEMINI_PATCH_NAME,
                            live: effective.read && effective.edit,
                        });
                    }
                }
                if profile.cache_surface() == Surface::Gemini {
                    projection
                        .tools
                        .retain(|tool| !is_gemini_command_tool(tool.name));
                    projection.capabilities.command = command_current;
                    if self.gemini_command.is_some() {
                        for tool in [CoreTool::ExecCommand, CoreTool::WriteStdin] {
                            projection.tools.push(SurfaceToolState {
                                name: tool.name(),
                                live: projection.capabilities.command,
                            });
                        }
                    }
                }
                if profile.cache_surface() == Surface::Gemini
                    && let Some(desktop) = &self.gemini_desktop
                {
                    // Local status reflects actual owner scope, not a live
                    // OAuth connection. No raw-route or CUA backend is called.
                    let current = if desktop.listener_live.load(Ordering::Acquire) {
                        desktop
                            .ceiling
                            .intersection(capabilities)
                            .intersection((desktop.owner_authority)())
                    } else {
                        EffectiveCapabilities::default()
                    };
                    projection.capabilities.screen = current.screen;
                    projection.capabilities.control = current.control;
                    projection.capabilities.clipboard_read = current.clipboard_read;
                    projection.capabilities.clipboard_write = current.clipboard_write;
                    for tool in DesktopTool::ALL {
                        if desktop_tool_allowed(tool, desktop.ceiling) {
                            projection.tools.push(SurfaceToolState {
                                name: tool.name(),
                                live: desktop_tool_allowed(tool, current),
                            });
                        }
                    }
                }
                projection
            })
            .collect()
    }
}

/// In-process capabilities available only to the trusted OAuth gateway,
/// not a raw HTTP route. The existing handle type also carries the optional
/// scoped command service, so local and hosted gateways share one boundary.
#[derive(Clone)]
pub struct AuthenticatedGeminiDesktopHandle {
    context: Arc<ConnectionContext>,
    listener_live: Arc<AtomicBool>,
    desktop: Option<(EffectiveCapabilities, DesktopOwnerAuthority)>,
    command: Option<GeminiCommandConfig>,
}

/// Only trusted host composition can install this service. The call receives
/// an in-process proof, never an HTTP header or model-supplied principal.
pub trait GeminiCommandBackend: Send + Sync + 'static {
    fn command_workspaces(&self) -> Vec<String>;
    fn call(
        &self,
        tool: CoreTool,
        arguments: &Value,
        authority: GeminiCommandAuthority,
    ) -> ToolOutcome;
}

/// Separate current request and admitted-job lifetime. A backend MUST use
/// request_current for new exec/input/status; lifetime_current is monitoring
/// only, and normal access refresh does not kill an admitted job.
#[derive(Clone)]
pub struct GeminiCommandAuthority {
    principal: [u8; 32],
    request_current: comgu_files::OwnerAuthority,
    lifetime_current: comgu_files::OwnerAuthority,
}

impl GeminiCommandAuthority {
    #[must_use]
    pub fn principal(&self) -> [u8; 32] {
        self.principal
    }

    #[must_use]
    pub fn request_current(&self) -> comgu_files::OwnerAuthority {
        Arc::clone(&self.request_current)
    }

    #[must_use]
    pub fn lifetime_current(&self) -> comgu_files::OwnerAuthority {
        Arc::clone(&self.lifetime_current)
    }
}

#[derive(Clone)]
struct GeminiCommandConfig {
    workspaces: Arc<[String]>,
    backend: Arc<dyn GeminiCommandBackend>,
}

struct AuthenticatedDesktopScope {
    ceiling: EffectiveCapabilities,
    live: EffectiveCapabilities,
    authority: DesktopOwnerAuthority,
}

struct AuthenticatedCommandScope {
    config: GeminiCommandConfig,
    authority: GeminiCommandAuthority,
}

struct AuthenticatedGeminiScope {
    files: Option<comgu_files::OwnerAuthority>,
    desktop: Option<AuthenticatedDesktopScope>,
    command: Option<AuthenticatedCommandScope>,
}

fn desktop_only(caps: EffectiveCapabilities) -> EffectiveCapabilities {
    EffectiveCapabilities {
        screen: caps.screen,
        control: caps.control,
        clipboard_read: caps.clipboard_read,
        clipboard_write: caps.clipboard_write,
        ..Default::default()
    }
}

fn desktop_tool_allowed(tool: DesktopTool, caps: EffectiveCapabilities) -> bool {
    match tool {
        DesktopTool::Observe => caps.screen,
        DesktopTool::Computer => caps.control || caps.clipboard_read || caps.clipboard_write,
    }
}

fn has_desktop_grant(caps: EffectiveCapabilities) -> bool {
    DesktopTool::ALL
        .into_iter()
        .any(|tool| desktop_tool_allowed(tool, caps))
}

impl AuthenticatedGeminiDesktopHandle {
    /// The trusted gateway must dispatch equivalent files in-process, never
    /// through its tokenized legacy loopback fallback.
    pub fn has_equivalent_files(&self) -> bool {
        self.context
            .gemini
            .as_ref()
            .is_some_and(|(_, backend)| !backend.gemini_full_workspaces().is_empty())
    }

    /// Trusted in-process OAuth dispatch, never another listener. Each
    /// command request retains a stable authenticated principal and the
    /// exact access receipt; queued native work must recheck that receipt.
    pub async fn dispatch(
        &self,
        headers: &Headers,
        body: &[u8],
        principal: [u8; 32],
        session_current: comgu_files::OwnerAuthority,
        lifetime_current: comgu_files::OwnerAuthority,
    ) -> Response {
        if body.len() > self.context.config.body_limit {
            return Response::json_error(413, "payload_too_large");
        }
        if let Some(response) = ambiguous_headers(headers) {
            return response;
        }
        let mut scope = AuthenticatedGeminiScope {
            files: None,
            desktop: None,
            command: None,
        };
        if self.has_equivalent_files() {
            let listener = Arc::clone(&self.listener_live);
            let session = Arc::clone(&session_current);
            let retired = AtomicBool::new(false);
            let guard: comgu_files::OwnerAuthority = Arc::new(move || {
                if retired.load(Ordering::Acquire) {
                    return false;
                }
                let valid = listener.load(Ordering::Acquire)
                    && session()
                    && listener.load(Ordering::Acquire);
                if !valid {
                    retired.store(true, Ordering::Release);
                }
                valid && !retired.load(Ordering::Acquire)
            });
            let check = Arc::clone(&guard);
            if !tokio::task::spawn_blocking(move || check())
                .await
                .unwrap_or(false)
            {
                return Response::json_error(401, "invalid_token");
            }
            scope.files = Some(guard);
        }
        if let Some((ceiling, owner)) = &self.desktop {
            let ceiling = *ceiling;
            let owner = Arc::clone(owner);
            let listener_live = Arc::clone(&self.listener_live);
            let session_current = Arc::clone(&session_current);
            let retired = AtomicBool::new(false);
            let authority: DesktopOwnerAuthority = Arc::new(move || {
                let none = EffectiveCapabilities::default();
                if retired.load(Ordering::Acquire)
                    || !listener_live.load(Ordering::Acquire)
                    || !session_current()
                {
                    retired.store(true, Ordering::Release);
                    return none;
                }
                let live = ceiling.intersection(owner());
                if live != ceiling
                    || !has_desktop_grant(live)
                    || !listener_live.load(Ordering::Acquire)
                    || !session_current()
                {
                    retired.store(true, Ordering::Release);
                    return none;
                }
                live
            });
            let check = Arc::clone(&authority);
            let live = tokio::task::spawn_blocking(move || check())
                .await
                .unwrap_or_default();
            if has_desktop_grant(live) {
                scope.desktop = Some(AuthenticatedDesktopScope {
                    ceiling,
                    live,
                    authority,
                });
            }
        }
        if let Some(config) = &self.command {
            let request_current = self.command_guard(session_current);
            let lifetime_current = self.command_guard(lifetime_current);
            let check = Arc::clone(&request_current);
            if tokio::task::spawn_blocking(move || check())
                .await
                .unwrap_or(false)
            {
                scope.command = Some(AuthenticatedCommandScope {
                    config: config.clone(),
                    authority: GeminiCommandAuthority {
                        principal,
                        request_current,
                        lifetime_current,
                    },
                });
            }
        }
        if (scope.files.is_none() && scope.desktop.is_none() && scope.command.is_none())
            || !gemini_grant_current(&self.context, Surface::Gemini).await
        {
            return Response::json_error(401, "invalid_token");
        }
        handle_mcp(
            &self.context,
            Surface::Gemini,
            headers,
            body,
            Some(&scope),
            false,
        )
        .await
    }

    fn command_guard(&self, current: comgu_files::OwnerAuthority) -> comgu_files::OwnerAuthority {
        let listener = Arc::clone(&self.listener_live);
        let live = Arc::clone(&self.context.live);
        let retired = AtomicBool::new(false);
        Arc::new(move || {
            if retired.load(Ordering::Acquire) {
                return false;
            }
            let valid = listener.load(Ordering::Acquire)
                && live().capabilities.command
                && current()
                && listener.load(Ordering::Acquire)
                && live().capabilities.command;
            if !valid {
                retired.store(true, Ordering::Release);
            }
            valid && !retired.load(Ordering::Acquire)
        })
    }
}

impl RunningServer {
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    #[must_use]
    pub fn core_url(&self) -> &str {
        self.endpoint(Surface::Core).url.as_str()
    }

    /// Optional owner-configured filtered whole-origin transport targets.
    /// The shared listener uses the same Core/Desktop credential and state,
    /// but can never admit the internal Gemini path or its metadata.
    #[must_use]
    pub fn shared_core_url(&self) -> Option<&str> {
        self.shared_origin
            .as_ref()
            .filter(|access| access.is_current())
            .map(|access| access.core_url.as_str())
    }

    #[must_use]
    pub fn shared_desktop_url(&self) -> Option<&str> {
        self.shared_origin
            .as_ref()
            .filter(|access| access.is_current())
            .and_then(|access| access.desktop_url.as_deref())
    }

    #[must_use]
    pub fn shared_origin_access(&self) -> Option<SharedOriginAccess> {
        self.shared_origin.clone()
    }

    /// True only for a wired dedicated Desktop backend with at least one
    /// active owner-granted desktop capability. Publishing still requires
    /// an independently configured provider and this route's own credential.
    #[must_use]
    pub fn desktop_grants_active(&self) -> bool {
        self.desktop_live.as_ref().is_some_and(|live| {
            let caps = live().capabilities;
            caps.screen || caps.control || caps.clipboard_read || caps.clipboard_write
        })
    }

    /// Granted OAuth-only in-process Desktop projection, never a raw URL.
    #[must_use]
    pub fn authenticated_gemini_desktop(&self) -> Option<AuthenticatedGeminiDesktopHandle> {
        self.authenticated_gemini_desktop.clone()
    }

    #[must_use]
    pub fn desktop_url(&self) -> &str {
        self.endpoint(Surface::Desktop).url.as_str()
    }

    #[must_use]
    pub fn gemini_url(&self) -> &str {
        self.endpoint(Surface::Gemini).url.as_str()
    }

    #[must_use]
    pub fn core_metadata_url(&self) -> &str {
        self.endpoint(Surface::Core).metadata_url.as_str()
    }

    #[must_use]
    pub fn desktop_metadata_url(&self) -> &str {
        self.endpoint(Surface::Desktop).metadata_url.as_str()
    }

    #[must_use]
    pub fn gemini_metadata_url(&self) -> &str {
        self.endpoint(Surface::Gemini).metadata_url.as_str()
    }

    fn endpoint(&self, surface: Surface) -> &SurfaceEndpoint {
        &self.endpoints[surface.index()]
    }

    /// Project every surface's current exposure and live guard state for the
    /// supplied capabilities.
    #[must_use]
    pub fn surface_projections(
        &self,
        capabilities: EffectiveCapabilities,
    ) -> Vec<SurfaceStateProjection> {
        self.projection_handle().project(capabilities)
    }

    /// Cloneable read-only handle to this listener's exposure caches.
    #[must_use]
    pub fn projection_handle(&self) -> SurfaceProjectionHandle {
        SurfaceProjectionHandle {
            core_guard: self.core_guard.clone(),
            equivalent_file_guard: self
                .authenticated_gemini_desktop
                .as_ref()
                .filter(|handle| handle.has_equivalent_files())
                .and_then(|handle| {
                    let guard = handle.context.gemini_guard.clone()?;
                    let listener = Arc::clone(&handle.listener_live);
                    Some(
                        Arc::new(move || listener.load(Ordering::Acquire) && guard())
                            as comgu_files::OwnerAuthority,
                    )
                }),
            gemini_desktop: self
                .authenticated_gemini_desktop
                .as_ref()
                .and_then(|handle| {
                    handle.desktop.as_ref().map(|(ceiling, owner_authority)| {
                        GeminiDesktopProjection {
                            ceiling: *ceiling,
                            owner_authority: Arc::clone(owner_authority),
                            listener_live: Arc::clone(&handle.listener_live),
                        }
                    })
                }),
            gemini_command: self
                .authenticated_gemini_desktop
                .as_ref()
                .and_then(|handle| {
                    Some(GeminiCommandProjection {
                        listener_live: Arc::clone(&handle.listener_live),
                        guard: Arc::clone(handle.context.gemini_guard.as_ref()?),
                        backend: Arc::clone(&handle.command.as_ref()?.backend),
                    })
                }),
            gemini_caps: self.gemini_caps,
            gemini_file_catalog: self.gemini_file_catalog,
            gemini_full_catalog: self.gemini_full_catalog,
            gemini_image_catalog: self.gemini_image_catalog,
            gemini_generic_patch_catalog: self.gemini_generic_patch_catalog,
            gemini_edit_catalog: self.gemini_edit_catalog,
            caches: Arc::clone(&self.caches),
        }
    }

    pub fn stop(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        self.listener_live.store(false, Ordering::Release);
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
    observations: crate::OwnerObservations,
    config: McpServerConfig,
    live: Arc<dyn Fn() -> LiveContext + Send + Sync>,
    backend: Arc<dyn CoreBackend>,
    core_guard: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    gemini: Option<(EffectiveCapabilities, Arc<dyn CoreBackend>)>,
    gemini_guard: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    desktop_backend: Option<Arc<dyn DesktopBackend>>,
    gemini_desktop: Option<(EffectiveCapabilities, DesktopOwnerAuthority)>,
    gemini_command_backend: Option<Arc<dyn GeminiCommandBackend>>,
    shared_origin_port: Option<u16>,
    shared_origin_guard: comgu_files::OwnerAuthority,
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
            observations: crate::OwnerObservations::default(),
            core_guard: None,
            gemini: None,
            gemini_guard: None,
            desktop_backend: None,
            gemini_desktop: None,
            gemini_command_backend: None,
            shared_origin_port: None,
            shared_origin_guard: Arc::new(|| true),
        }
    }

    /// A process-local feed owned by the native host. No read route is exposed on MCP.
    #[must_use]
    pub fn with_owner_observations(mut self, observations: crate::OwnerObservations) -> Self {
        self.observations = observations;
        self
    }

    /// Current trusted owner grant for the independent ChatGPT Core surface.
    /// Host-only; metadata and other credential surfaces are unaffected.
    #[must_use]
    pub fn with_core_guard(mut self, guard: Arc<dyn Fn() -> bool + Send + Sync>) -> Self {
        self.core_guard = Some(guard);
        self
    }

    /// Give the combined route its own approved roots and capability ceiling.
    #[must_use]
    pub fn with_gemini_backend(
        mut self,
        caps: EffectiveCapabilities,
        backend: impl CoreBackend,
    ) -> Self {
        self.gemini = Some((caps, Arc::new(backend)));
        self
    }

    /// A host-owned live authority check for the tokenized Gemini route.
    /// Raw and OAuth-forwarded requests have the same admission requirements.
    #[must_use]
    pub fn with_gemini_guard(mut self, guard: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.gemini_guard = Some(Arc::new(guard));
        self
    }

    /// Explicitly install the host's Desktop backend and enable its separate
    /// tokenized route. Live screen/control/clipboard grants are still
    /// required. Without a backend, the separate route exposes no tools.
    #[must_use]
    pub fn with_desktop_backend(mut self, backend: impl DesktopBackend) -> Self {
        self.desktop_backend = Some(Arc::new(backend));
        self
    }

    /// Install the independent owner opt-in for authenticated Gemini only.
    /// This never changes the capability catalog or dispatch of the raw route.
    #[must_use]
    pub fn with_gemini_desktop_authority(
        mut self,
        initial_caps: EffectiveCapabilities,
        authority: DesktopOwnerAuthority,
    ) -> Self {
        self.gemini_desktop = Some((desktop_only(initial_caps), authority));
        self
    }

    /// Actual native scoped command service for authenticated Gemini only.
    /// No raw tokenized route, no generic unconfined backend fallback.
    #[must_use]
    pub fn with_gemini_command_backend(mut self, backend: Arc<dyn GeminiCommandBackend>) -> Self {
        self.gemini_command_backend = Some(backend);
        self
    }

    /// Enable one local-only filtered origin for an explicit Core/Desktop
    /// manual or whole-origin provider plan. Port 0 is a provider-owned
    /// ephemeral target; fixed owner ports must be >=1024. No public
    /// connection or provider is created here.
    pub fn with_shared_origin(mut self, local_port: u16) -> Self {
        self.shared_origin_port = Some(local_port);
        self
    }

    /// Additional current owner intent for a configured filtered origin.
    pub fn with_shared_origin_guard(mut self, guard: comgu_files::OwnerAuthority) -> Self {
        self.shared_origin_guard = guard;
        self
    }

    /// Starts the listener on `127.0.0.1:0` on a dedicated thread with a
    /// current-thread Tokio runtime.
    pub fn start(self) -> Result<RunningServer, ServerError> {
        let routes = self.config.routes.clone();
        let core_guard = self.core_guard.clone();
        let desktop_live = self
            .desktop_backend
            .is_some()
            .then(|| Arc::clone(&self.live));
        let gemini_file_catalog = self
            .gemini
            .as_ref()
            .is_some_and(|(_, backend)| backend.gemini_read_workspaces().is_some());
        let gemini_full_catalog = gemini_file_catalog
            && self.gemini_guard.is_some()
            && self
                .gemini
                .as_ref()
                .is_some_and(|(_, backend)| !backend.gemini_full_workspaces().is_empty());
        let gemini_image_catalog = gemini_file_catalog
            && self.gemini_guard.is_some()
            && self.gemini.as_ref().is_some_and(|(_, backend)| {
                backend.gemini_view_image()
                    || backend
                        .gemini_full_workspaces()
                        .iter()
                        .any(|(_, caps)| caps.read)
            });
        let gemini_generic_patch_catalog = gemini_file_catalog
            && self.gemini_guard.is_some()
            && self.gemini.as_ref().is_some_and(|(_, backend)| {
                backend
                    .gemini_apply_patch_workspaces()
                    .is_some_and(|aliases| !aliases.is_empty())
                    || backend
                        .gemini_full_workspaces()
                        .iter()
                        .any(|(_, caps)| file_tool_allowed(CoreTool::ApplyPatch, *caps))
            });
        let gemini_edit_catalog = gemini_file_catalog
            && self.gemini_guard.is_some()
            && self.gemini.as_ref().is_some_and(|(_, backend)| {
                backend
                    .gemini_authenticated_edit_workspaces()
                    .is_some_and(|aliases| !aliases.is_empty())
            });
        let gemini_caps = self.gemini.as_ref().map(|(caps, _)| *caps);
        // An independent scoped Gemini backend and grant guard, alongside
        // the actual shared Desktop backend, are required. A generic listener
        // cannot gain authenticated Desktop merely by setting capability bits.
        let gemini_desktop = self.gemini_desktop.clone().filter(|(caps, _)| {
            gemini_file_catalog
                && self.gemini_guard.is_some()
                && self.desktop_backend.is_some()
                && has_desktop_grant(*caps)
        });
        let gemini_command = self.gemini_command_backend.as_ref().and_then(|backend| {
            if !gemini_file_catalog
                || self.gemini_guard.is_none()
                || !(self.live)().capabilities.command
            {
                return None;
            }
            let mut workspaces = backend.command_workspaces();
            workspaces.sort_unstable();
            workspaces.dedup();
            if workspaces.is_empty()
                || workspaces
                    .iter()
                    .any(|alias| !comgu_files::valid_alias(alias))
            {
                return None;
            }
            Some(GeminiCommandConfig {
                workspaces: workspaces.into(),
                backend: Arc::clone(backend),
            })
        });
        let listener_live = Arc::new(AtomicBool::new(true));
        let thread_live = Arc::clone(&listener_live);
        let caches: Arc<[Mutex<ExposureCache>; 3]> = Arc::new(std::array::from_fn(|index| {
            Mutex::new(ExposureCache::new(
                PROFILES[index].placement(self.desktop_backend.is_some()),
            ))
        }));
        let thread_caches = Arc::clone(&caches);
        let source_guard = Arc::clone(&self.shared_origin_guard);
        let source_live = Arc::clone(&listener_live);
        let shared_guard: comgu_files::OwnerAuthority = Arc::new(move || {
            source_live.load(Ordering::Acquire)
                && source_guard()
                && source_live.load(Ordering::Acquire)
        });
        let thread_guard = Arc::clone(&shared_guard);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<
            Result<(u16, Option<u16>, Arc<ConnectionContext>), ServerError>,
        >();
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("comgu-mcp-server".to_owned())
            .spawn(move || {
                struct Retire(Arc<AtomicBool>, crate::OwnerObservations);
                impl Drop for Retire {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::Release);
                        self.1.set_bound_port(0);
                    }
                }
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
                // Retire before Runtime waits for blocking command work
                // on an unexpected unwind.
                let _retire = Retire(thread_live, self.observations.clone());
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
                    // A refused shared port never tears down unrelated
                    // Core/Gemini routes or silently substitutes another port.
                    let shared_listener = match self.shared_origin_port {
                        Some(port)
                            if (port == 0 || port >= 1024) && (self.shared_origin_guard)() =>
                        {
                            bind_loopback_at(port).await.ok()
                        }
                        _ => None,
                    };
                    let shared_listener = shared_listener.and_then(|listener| {
                        let port = listener.local_addr().ok()?.port();
                        Some((listener, port))
                    });
                    let shared_port = shared_listener.as_ref().map(|(_, port)| *port);
                    let server_version = self.config.server_version.clone();
                    self.observations.set_bound_port(port);
                    let context = Arc::new(ConnectionContext {
                        observations: self.observations,
                        port,
                        shared_origin_guard: thread_guard,
                        config: self.config,
                        live: self.live,
                        backend: self.backend,
                        core_guard: self.core_guard,
                        gemini: self.gemini,
                        gemini_guard: self.gemini_guard,
                        desktop_backend: self
                            .desktop_backend
                            .unwrap_or_else(|| Arc::new(UnavailableDesktopBackend)),
                        caches: thread_caches,
                        responses: Mutex::new(ResponseCache::default()),
                        infos: std::array::from_fn(|index| {
                            PROFILES[index].server_info(&server_version)
                        }),
                    });
                    let _ = ready_tx.send(Ok((port, shared_port, Arc::clone(&context))));
                    serve(listener, shared_listener, context, shutdown_rx).await;
                });
            })
            .map_err(|_| ServerError::Thread)?;
        let (port, shared_port, context) = match ready_rx.recv() {
            Ok(Ok(ready)) => ready,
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
        let endpoints =
            std::array::from_fn(|index| PROFILES[index].endpoint(&base, &routes[index]));
        let shared_origin = shared_port.map(|port| {
            let base = format!("http://127.0.0.1:{port}");
            SharedOriginAccess {
                listener_live: Arc::clone(&listener_live),
                guard: shared_guard,
                core_url: PROFILES[Surface::Core.index()]
                    .endpoint(&base, &routes[Surface::Core.index()])
                    .url,
                desktop_url: desktop_live
                    .as_ref()
                    .filter(|live| has_desktop_grant(live().capabilities))
                    .map(|_| {
                        PROFILES[Surface::Desktop.index()]
                            .endpoint(&base, &routes[Surface::Desktop.index()])
                            .url
                    }),
            }
        });
        let authenticated_gemini_desktop = (gemini_full_catalog
            || gemini_desktop.is_some()
            || gemini_command.is_some())
        .then(|| AuthenticatedGeminiDesktopHandle {
            context,
            listener_live: Arc::clone(&listener_live),
            desktop: gemini_desktop,
            command: gemini_command,
        });
        Ok(RunningServer {
            listener_live,
            authenticated_gemini_desktop,
            desktop_live,
            core_guard,
            gemini_caps,
            gemini_file_catalog,
            gemini_full_catalog,
            gemini_image_catalog,
            gemini_generic_patch_catalog,
            gemini_edit_catalog,
            port,
            endpoints,
            shared_origin,
            caches,
            shutdown: Some(shutdown_tx),
            thread: Some(thread),
        })
    }
}

async fn bind_loopback() -> Result<TcpListener, ServerError> {
    bind_loopback_at(0).await
}

async fn bind_loopback_at(port: u16) -> Result<TcpListener, ServerError> {
    for attempt in 0..5u64 {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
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
    observations: crate::OwnerObservations,
    port: u16,
    shared_origin_guard: comgu_files::OwnerAuthority,
    config: McpServerConfig,
    live: Arc<dyn Fn() -> LiveContext + Send + Sync>,
    backend: Arc<dyn CoreBackend>,
    core_guard: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    gemini: Option<(EffectiveCapabilities, Arc<dyn CoreBackend>)>,
    gemini_guard: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    desktop_backend: Arc<dyn DesktopBackend>,
    caches: Arc<[Mutex<ExposureCache>; 3]>,
    responses: Mutex<ResponseCache>,
    infos: [Value; 3],
}

#[derive(Default)]
struct ResponseCache {
    lists: Vec<ListCacheEntry>,
    inits: Vec<InitCacheEntry>,
}

struct ListCacheEntry {
    surface: Surface,
    snapshot: ExposureSnapshot,
    modern: bool,
    result: Arc<str>,
}

struct InitCacheEntry {
    surface: Surface,
    version: &'static str,
    result: Arc<str>,
}

const GEMINI_PATCH_NAME: &str = "files_patch_v1";
fn gemini_patch_descriptor(all: &[String], edits: &[String]) -> Value {
    let mut descriptor = json!({
        "name": GEMINI_PATCH_NAME,
        "description": "Replace one unique snippet in an existing UTF-8 text file (512 KiB max). Read first. Combined snippets up to 32 KiB. Re-read on conflict.",
        "inputSchema":{
            "type":"object",
            "properties":{
                "path":{"type":"string","minLength":1,"maxLength":1024,"description":"Relative to the approved workspace, e.g. src/main.ts."},
                "expected_sha256":{"type":"string","pattern":"^[a-fA-F0-9]{64}$","description":"Raw file sha256 from the read header."},
                "patch":{
                    "type":"object",
                    "properties":{
                        "old_text":{"type":"string","minLength":1,"maxLength":32768,"description":"One unique literal snippet, without displayed line numbers."},
                        "new_text":{"type":"string","maxLength":32768}
                    },
                    "required":["old_text","new_text"],"additionalProperties":false
                }
            },
            "required":["path","expected_sha256","patch"],
            "additionalProperties":false
        },
        "annotations":{"readOnlyHint":false,"destructiveHint":true,"idempotentHint":false,"openWorldHint":false}
    });
    if all.len() > 1 {
        let schema = &mut descriptor["inputSchema"];
        schema["properties"]["workspace"] = json!({
            "type":"string","enum":edits,
            "description":"Choose one approved folder name. All paths in this call refer to this folder only."
        });
        if let Some(required) = schema["required"].as_array_mut() {
            required.push(json!("workspace"));
        }
    }
    descriptor
}

fn gemini_file_tool(name: &str, images: bool, generic_patch: bool) -> bool {
    matches!(name, "read" | "find")
        || (images && name == "view_image")
        || (generic_patch && name == "apply_patch")
}

fn file_tool_allowed(tool: CoreTool, caps: EffectiveCapabilities) -> bool {
    match tool {
        CoreTool::Read => caps.read || caps.browse || caps.metadata,
        CoreTool::ViewImage => caps.read,
        CoreTool::Find => caps.search,
        CoreTool::ApplyPatch => caps.create || caps.edit || caps.move_file || caps.delete_file,
        _ => false,
    }
}

impl ConnectionContext {
    fn authenticated_file_aliases(
        &self,
        tool: CoreTool,
        live: EffectiveCapabilities,
    ) -> Vec<String> {
        let Some((_, backend)) = &self.gemini else {
            return Vec::new();
        };
        let mut aliases: Vec<_> = backend
            .gemini_full_workspaces()
            .iter()
            .filter(|(_, caps)| file_tool_allowed(tool, live.intersection(*caps)))
            .map(|(alias, _)| alias.clone())
            .collect();
        let legacy = match tool {
            CoreTool::Read if live.read => backend.gemini_read_workspaces(),
            CoreTool::Find if live.search => backend.gemini_read_workspaces(),
            CoreTool::ViewImage if live.read && backend.gemini_view_image() => {
                backend.gemini_read_workspaces()
            }
            CoreTool::ApplyPatch if live.read && live.edit => {
                backend.gemini_apply_patch_workspaces()
            }
            _ => None,
        };
        if let Some(legacy) = legacy {
            aliases.extend_from_slice(legacy);
        }
        aliases.sort_unstable();
        aliases.dedup();
        aliases
    }

    fn authenticated_all_aliases(&self) -> Vec<String> {
        let Some((_, backend)) = &self.gemini else {
            return Vec::new();
        };
        let mut aliases = backend
            .gemini_read_workspaces()
            .unwrap_or_default()
            .to_vec();
        aliases.extend(
            backend
                .gemini_full_workspaces()
                .iter()
                .map(|(alias, _)| alias.clone()),
        );
        aliases.sort_unstable();
        aliases.dedup();
        aliases
    }

    fn authenticated_file_descriptors(&self, live: EffectiveCapabilities) -> Vec<Value> {
        let mut tools = Vec::new();
        let all = self.authenticated_all_aliases();
        for tool in [
            CoreTool::Read,
            CoreTool::ViewImage,
            CoreTool::Find,
            CoreTool::ApplyPatch,
        ] {
            let aliases = self.authenticated_file_aliases(tool, live);
            if aliases.is_empty() {
                continue;
            }
            let mut descriptor = crate::descriptors::descriptor(tool);
            let detail = if tool == CoreTool::ApplyPatch {
                " Full-owner-shared workspaces use the Core V4A operations permitted by their individual current grant. Legacy Edit permits existing-file updates only. Choose one approved workspace. Never blindly replay an unconfirmed mutation."
            } else if tool == CoreTool::Read {
                " Full-owner-shared workspaces use the Core read/browse/metadata permissions individually. Legacy Read/Edit remains text-only. For the exact snippet files_patch_v1, text_digest=true requests the original bounded text-and-raw-SHA-256 format. All paths stay in the selected workspace."
            } else {
                " Select one approved workspace. All paths refer to that workspace only."
            };
            if let Some(description) = descriptor["description"].as_str() {
                descriptor["description"] = json!(format!("{description}{detail}"));
            }
            if tool == CoreTool::Read {
                descriptor["inputSchema"]["properties"]["text_digest"] = json!({"type":"boolean","description":"Request the original bounded text plus raw SHA-256 for files_patch_v1; requires Read, regular text file only."});
            }
            if all.len() > 1 {
                let schema = &mut descriptor["inputSchema"];
                schema["properties"]["workspace"] = json!({"type":"string","enum":aliases,"description":"Select one approved folder. All paths must remain inside it."});
                if let Some(required) = schema["required"].as_array_mut() {
                    required.push(json!("workspace"));
                } else {
                    schema["required"] = json!(["workspace"]);
                }
            }
            tools.push(descriptor);
        }
        if live.read
            && live.edit
            && let Some((_, backend)) = &self.gemini
            && let Some(edits) = backend.gemini_authenticated_edit_workspaces()
            && !edits.is_empty()
        {
            tools.push(gemini_patch_descriptor(&all, edits));
        }
        tools
    }

    fn workspace_catalog(&self, surface: Surface) -> Option<&[String]> {
        if surface != Surface::Gemini {
            return None;
        }
        self.gemini.as_ref()?.1.gemini_read_workspaces()
    }

    fn image_catalog(&self, surface: Surface) -> bool {
        self.gemini_guard.is_some()
            && self
                .workspace_catalog(surface)
                .is_some_and(|aliases| !aliases.is_empty())
            && self
                .gemini
                .as_ref()
                .is_some_and(|(_, backend)| backend.gemini_view_image())
    }

    fn generic_patch_catalog(&self, surface: Surface) -> Option<&[String]> {
        if self.gemini_guard.is_none() || self.workspace_catalog(surface).is_none() {
            return None;
        }
        self.gemini
            .as_ref()?
            .1
            .gemini_apply_patch_workspaces()
            .filter(|aliases| !aliases.is_empty())
    }

    fn edit_catalog(&self, surface: Surface) -> Option<&[String]> {
        // Independent of the generic Core tool inventory and never available
        // for an unguarded custom Gemini backend.
        if self.gemini_guard.is_none() || self.workspace_catalog(surface).is_none() {
            return None;
        }
        self.gemini
            .as_ref()?
            .1
            .gemini_edit_workspaces()
            .filter(|aliases| !aliases.is_empty())
    }

    fn instructions(&self, surface: Surface) -> &'static str {
        if self.generic_patch_catalog(surface).is_some() {
            return "ComGu Gemini exposes only tools enabled for explicitly shared workspaces. Read before editing. apply_patch updates existing files only in one Edit-shared folder; creating, moving and deleting files are not granted by Gemini Edit. files_patch_v1 is a separate exact snippet tool on qualified native platforms. Use tools/list for the actual tools and select the workspace when required.";
        }
        match (
            self.edit_catalog(surface).is_some(),
            self.image_catalog(surface),
        ) {
            (true, true) => {
                "ComGu Gemini provides text read, image viewing, find and exact snippet edits only inside explicitly shared folders and according to their individual grants. Use tools/list for the current tools. If more than one folder is shared, select one workspace for each call."
            }
            (true, false) => {
                "ComGu Gemini provides text read, find and exact snippet edits only inside explicitly shared folders and according to their individual grants. Use tools/list for the current tools. If more than one folder is shared, select one workspace for each call."
            }
            (false, true) => {
                "ComGu Gemini provides text read, image viewing and find only inside folders explicitly shared with Gemini. Use tools/list for the current tools. If more than one folder is shared, select one workspace for each call."
            }
            (false, false) if self.workspace_catalog(surface).is_some() => {
                "ComGu Gemini provides text read and find only inside folders explicitly shared with Gemini. Use tools/list for the current tools. If more than one folder is shared, select one workspace for each call."
            }
            _ => SurfaceProfile::of(surface).instructions(),
        }
    }

    fn for_surface(&self, surface: Surface) -> (LiveContext, &dyn CoreBackend) {
        let mut live = (self.live)();
        if surface == Surface::Gemini
            && let Some((caps, backend)) = &self.gemini
        {
            // A cached route can never restore a revoked live grant.
            live.capabilities = live.capabilities.intersection(*caps);
            return (live, backend.as_ref());
        }
        (live, self.backend.as_ref())
    }

    fn snapshot(&self, surface: Surface, live: LiveContext) -> ExposureSnapshot {
        let profile = SurfaceProfile::of(surface);
        self.caches[profile.cache_surface().index()]
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .build_for_request(profile.cache_surface(), live.capabilities)
    }

    fn server_info(&self, surface: Surface) -> &Value {
        &self.infos[surface.index()]
    }

    fn list_result_json(
        &self,
        surface: Surface,
        snapshot: ExposureSnapshot,
        modern: bool,
    ) -> Arc<str> {
        let mut cache = self
            .responses
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = cache.lists.iter().find(|entry| {
            entry.surface == surface && entry.snapshot == snapshot && entry.modern == modern
        }) {
            return Arc::clone(&entry.result);
        }
        let mut tools = SurfaceProfile::of(surface).descriptors(snapshot);
        if surface == Surface::Gemini {
            tools.retain(|tool| !tool["name"].as_str().is_some_and(is_gemini_command_tool));
        }
        if let Some(aliases) = self.workspace_catalog(surface) {
            tools.retain(|tool| {
                !aliases.is_empty()
                    && tool["name"].as_str().is_some_and(|name| {
                        gemini_file_tool(
                            name,
                            self.image_catalog(surface),
                            self.generic_patch_catalog(surface).is_some(),
                        )
                    })
            });
            for tool in &mut tools {
                if tool["name"] == "read" {
                    tool["title"] = json!("Read text files");
                    tool["description"] = json!(
                        "Read only approved regular UTF-8 or BOM-marked UTF-16 text files. Relative paths and globs resolve within the chosen workspace; absolute paths must remain inside it. Returns numbered lines and the raw file SHA-256. Results page at 48 KiB per call; files larger than 512 KiB are currently refused, including range reads."
                    );
                    tool["inputSchema"]["properties"]["paths"]["description"] = json!(
                        "Workspace-relative paths or approved absolute paths; supports globs (*, ?, **)."
                    );
                    tool["inputSchema"]["properties"]["max_bytes"]["description"] = json!(
                        "Per-file text limit, subject to the 48 KiB aggregate response cap. Continue with start_line when more lines follow."
                    );
                } else if tool["name"] == "view_image" {
                    tool["inputSchema"]["properties"]["path"]["description"] = json!(
                        "One workspace-relative image file or approved absolute path inside the selected workspace."
                    );
                } else if tool["name"] == "find" {
                    tool["inputSchema"]["properties"]["path"]["description"] = json!(
                        "Search a workspace-relative file/folder or approved absolute path. Omit to search only the selected folder."
                    );
                }
                if tool["name"] == "apply_patch" {
                    tool["description"] = json!(
                        "Use the Core V4A patch syntax to update existing text files in one Edit-shared workspace. Read first. Update File hunks only; Add File, Delete File and Move to are not allowed. Relative paths resolve inside the selected workspace. Inspect the files before retrying an unconfirmed mutation."
                    );
                }
                if aliases.len() > 1 {
                    let offered = if tool["name"] == "apply_patch" {
                        self.generic_patch_catalog(surface).unwrap_or(&[])
                    } else {
                        aliases
                    };
                    let schema = &mut tool["inputSchema"];
                    schema["properties"]["workspace"] = json!({
                        "type": "string", "enum": offered,
                        "description": "Choose one approved folder name. All paths in this call refer to this folder only."
                    });
                    if let Some(required) = schema["required"].as_array_mut() {
                        required.push(json!("workspace"));
                    } else {
                        schema["required"] = json!(["workspace"]);
                    }
                }
            }
        }
        if let (Some(all), Some(edits)) =
            (self.workspace_catalog(surface), self.edit_catalog(surface))
            && snapshot
                .tools()
                .any(|tool| tool == CoreTool::ApplyPatch.capability())
        {
            tools.push(gemini_patch_descriptor(all, edits));
        }
        let mut result = json!({ "tools": tools });
        if modern {
            result["resultType"] = json!("complete");
            result["ttlMs"] = json!(0);
            result["cacheScope"] = json!("private");
            result["_meta"] = json!({ SERVER_INFO_META_KEY: self.server_info(surface) });
        }
        let serialized: Arc<str> =
            Arc::from(serde_json::to_string(&result).unwrap_or_else(|_| "{}".to_owned()));
        cache.lists.push(ListCacheEntry {
            surface,
            snapshot,
            modern,
            result: Arc::clone(&serialized),
        });
        serialized
    }

    fn init_result_json(&self, surface: Surface, version: &'static str) -> Arc<str> {
        let mut cache = self
            .responses
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = cache
            .inits
            .iter()
            .find(|entry| entry.surface == surface && entry.version == version)
        {
            return Arc::clone(&entry.result);
        }
        let result = json!({
            "protocolVersion": version,
            "serverInfo": self.server_info(surface),
            "capabilities": { "tools": { "listChanged": true } },
            "instructions": self.instructions(surface),
        });
        let serialized: Arc<str> =
            Arc::from(serde_json::to_string(&result).unwrap_or_else(|_| "{}".to_owned()));
        cache.inits.push(InitCacheEntry {
            surface,
            version,
            result: Arc::clone(&serialized),
        });
        serialized
    }
}

// Fairly poll both optional sockets in the same runtime and job/cache
// state. No extra worker pool, proxy parser or provider process here.
async fn accept_origin(
    listener: &TcpListener,
    shared: Option<&(TcpListener, u16)>,
    primary_port: u16,
    prefer_shared: bool,
) -> std::io::Result<(TcpStream, std::net::SocketAddr, u16, bool)> {
    use std::task::Poll;
    std::future::poll_fn(|cx| {
        if prefer_shared
            && let Some((socket, port)) = shared
            && let Poll::Ready(result) = socket.poll_accept(cx)
        {
            return Poll::Ready(result.map(|(stream, peer)| (stream, peer, *port, true)));
        }
        if let Poll::Ready(result) = listener.poll_accept(cx) {
            return Poll::Ready(result.map(|(stream, peer)| (stream, peer, primary_port, false)));
        }
        if !prefer_shared
            && let Some((socket, port)) = shared
            && let Poll::Ready(result) = socket.poll_accept(cx)
        {
            return Poll::Ready(result.map(|(stream, peer)| (stream, peer, *port, true)));
        }
        Poll::Pending
    })
    .await
}

async fn serve(
    listener: TcpListener,
    shared: Option<(TcpListener, u16)>,
    context: Arc<ConnectionContext>,
    mut shutdown: tokio::sync::oneshot::Receiver<()>,
) {
    let mut tasks = tokio::task::JoinSet::new();
    let mut prefer_shared = false;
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
        match tokio::time::timeout(
            ACCEPT_POLL,
            accept_origin(&listener, shared.as_ref(), context.port, prefer_shared),
        )
        .await
        {
            Ok(Ok((stream, peer, local_port, filtered))) => {
                prefer_shared = !filtered;
                if !peer.ip().is_loopback() {
                    continue;
                }
                let context = Arc::clone(&context);
                tasks.spawn(async move {
                    handle_connection(stream, context, local_port, filtered).await;
                });
            }
            Ok(Err(_)) => {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Err(_) => {}
        }
    }
    drop(listener);
    drop(shared);
    let drain = async { while tasks.join_next().await.is_some() {} };
    if tokio::time::timeout(SHUTDOWN_DRAIN, drain).await.is_err() {
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
    }
}

async fn handle_connection(
    mut stream: TcpStream,
    context: Arc<ConnectionContext>,
    local_port: u16,
    filtered: bool,
) {
    let _ = stream.set_nodelay(true);
    let mut pending: Vec<u8> = Vec::new();
    let mut first = true;
    loop {
        let head_result = if first {
            tokio::time::timeout(
                HEADER_TIMEOUT,
                http::read_head_with(
                    &mut stream,
                    std::mem::take(&mut pending),
                    http::HEADER_LIMIT,
                ),
            )
            .await
        } else {
            tokio::time::timeout(
                KEEP_ALIVE_IDLE,
                http::read_head_with(
                    &mut stream,
                    std::mem::take(&mut pending),
                    http::HEADER_LIMIT,
                ),
            )
            .await
        };
        let (head_bytes, leftover) = match head_result {
            Ok(Ok(pair)) => pair,
            Ok(Err(HeadError::TooLarge)) => {
                let response = Response::json_error(431, "headers_too_large").draining();
                let _ = write_and_close(&mut stream, &response).await;
                return;
            }
            Ok(Err(_)) => return,
            Err(_) => {
                if first {
                    let response = Response::json_error(408, "timeout").draining();
                    let _ = write_and_close(&mut stream, &response).await;
                }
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
        let (response, next_pending) = match tokio::time::timeout(
            REQUEST_TIMEOUT,
            handle_request(&context, &mut stream, &head, leftover, local_port, filtered),
        )
        .await
        {
            Ok(pair) => pair,
            Err(_) => (Response::json_error(408, "timeout").draining(), Vec::new()),
        };
        if response.keep_alive {
            if http::write_response(&mut stream, &response).await.is_err() {
                return;
            }
            pending = next_pending;
            first = false;
            continue;
        }
        let _ = write_and_close(&mut stream, &response).await;
        return;
    }
}

async fn write_and_close(stream: &mut TcpStream, response: &Response) -> std::io::Result<()> {
    http::write_response(stream, response).await?;
    let _ = stream.shutdown().await;
    if response.drain {
        let _ = tokio::time::timeout(DRAIN_TIMEOUT, http::drain(stream, DRAIN_LIMIT)).await;
    }
    Ok(())
}

async fn core_grant_current(context: &ConnectionContext, surface: Surface) -> bool {
    if surface != Surface::Core {
        return true;
    }
    let Some(guard) = context.core_guard.as_ref().map(Arc::clone) else {
        return true;
    };
    // Settings and native identity checks may block; don't do them on the
    // MCP event loop. Old Core requests cannot race a new owner epoch.
    tokio::task::spawn_blocking(move || guard())
        .await
        .unwrap_or(false)
}

async fn gemini_grant_current(context: &ConnectionContext, surface: Surface) -> bool {
    if surface != Surface::Gemini {
        return true;
    }
    let Some(guard) = context.gemini_guard.as_ref().map(Arc::clone) else {
        // Only legacy standalone/test listeners without an independent
        // Gemini backend retain the original low-level fixture contract.
        // An independently configured grant is not usable without its guard.
        return context.gemini.is_none();
    };
    // Never perform filesystem/settings I/O on the async listener worker.
    tokio::task::spawn_blocking(move || guard())
        .await
        .unwrap_or(false)
}

async fn shared_origin_current(context: &ConnectionContext, filtered: bool) -> bool {
    if !filtered {
        return true;
    }
    let guard = Arc::clone(&context.shared_origin_guard);
    tokio::task::spawn_blocking(move || guard())
        .await
        .unwrap_or(false)
}

async fn handle_request(
    context: &ConnectionContext,
    stream: &mut TcpStream,
    head: &RequestHead,
    leftover: Vec<u8>,
    local_port: u16,
    filtered: bool,
) -> (Response, Vec<u8>) {
    let path = match head.target.split_once('?') {
        Some((path, _)) => path,
        None => head.target.as_str(),
    };
    let admitted = match context.config.credentials.admit_path(path.as_bytes()) {
        Ok(admitted) => admitted,
        Err(_) => return (Response::json_error(404, "not_found"), Vec::new()),
    };
    // The whole-origin transport never exposes the internal Gemini bearer
    // path, including its resource metadata. Existing exact credential
    // admission, host/origin checks and owner tool guards remain unchanged.
    if filtered && admitted.surface() == Surface::Gemini {
        return (Response::json_error(404, "not_found"), Vec::new());
    }
    if let Some(response) = ambiguous_headers(&head.headers) {
        return (response, Vec::new());
    }
    if let Err(response) = check_host_origin(local_port, &head.headers) {
        return (response, Vec::new());
    }
    if !shared_origin_current(context, filtered).await {
        return (Response::json_error(404, "not_found"), Vec::new());
    }
    if admitted.purpose() == Purpose::ProtectedResourceMetadata {
        if !gemini_grant_current(context, admitted.surface()).await {
            return (Response::json_error(404, "not_found"), Vec::new());
        }
        let base_path = path.strip_prefix(PROTECTED_RESOURCE_PREFIX).unwrap_or(path);
        let resource_name = SurfaceProfile::of(admitted.surface()).resource_name();
        let body = json!({
            "resource": format!("http://127.0.0.1:{}{}", local_port, base_path),
            "resource_name": resource_name,
            "authorization_servers": [],
            "scopes_supported": [],
        });
        return (
            Response::json(200, &body).with_header("Cache-Control", "no-store"),
            Vec::new(),
        );
    }
    if head.method != "POST" {
        return (
            Response::json_error(405, "method_not_allowed").with_header("Allow", "POST"),
            Vec::new(),
        );
    }
    if head.headers.get("transfer-encoding").is_none() {
        if let Some(raw) = head.headers.get("content-length") {
            if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
                return (Response::json_error(400, "bad_request"), Vec::new());
            }
            match raw.parse::<usize>() {
                Ok(length) if length <= context.config.body_limit => {}
                _ => {
                    return (
                        Response::json_error(413, "payload_too_large").draining(),
                        Vec::new(),
                    );
                }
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
                return (Response::empty(400), Vec::new());
            }
        } else {
            return (Response::json_error(417, "expectation_failed"), Vec::new());
        }
    }
    let wants_keep_alive = request_wants_keep_alive(&head.headers);
    let (body, remaining) = match tokio::time::timeout(
        REQUEST_TIMEOUT,
        http::read_body_with_leftover(stream, leftover, &head.headers, context.config.body_limit),
    )
    .await
    {
        Ok(Ok(pair)) => pair,
        Ok(Err(BodyError::TooLarge)) => {
            return (
                Response::json_error(413, "payload_too_large").draining(),
                Vec::new(),
            );
        }
        Ok(Err(_)) => return (Response::json_error(400, "bad_request"), Vec::new()),
        Err(_) => return (Response::json_error(408, "timeout").draining(), Vec::new()),
    };
    let content_type = match single_header(&head.headers, "content-type") {
        Ok(Some(value)) => value,
        Ok(None) => {
            return (
                Response::json_error(415, "unsupported_media_type"),
                Vec::new(),
            );
        }
        Err(()) => return (Response::json_error(400, "bad_request"), Vec::new()),
    };
    if !is_json_content_type(content_type) {
        return (
            Response::json_error(415, "unsupported_media_type"),
            Vec::new(),
        );
    }
    let accept = match single_header(&head.headers, "accept") {
        Ok(Some(value)) => value,
        Ok(None) => return (Response::json_error(406, "not_acceptable"), Vec::new()),
        Err(()) => return (Response::json_error(400, "bad_request"), Vec::new()),
    };
    if !accepts_mcp(accept) {
        return (Response::json_error(406, "not_acceptable"), Vec::new());
    }
    // Recheck after all body reads and framing checks, immediately before
    // dispatch. An already-admitted but slow request cannot begin new work
    // after the workspace has been revoked.
    if !gemini_grant_current(context, admitted.surface()).await {
        return (Response::json_error(404, "not_found"), Vec::new());
    }
    if !shared_origin_current(context, filtered).await {
        return (Response::json_error(404, "not_found"), Vec::new());
    }
    let mut response = handle_mcp(
        context,
        admitted.surface(),
        &head.headers,
        &body,
        None,
        filtered,
    )
    .await;
    if wants_keep_alive && !response.drain {
        response.keep_alive = true;
        (response, remaining)
    } else {
        (response, Vec::new())
    }
}

fn request_wants_keep_alive(headers: &Headers) -> bool {
    headers.count("connection") == 1
        && headers.get("connection").is_some_and(|value| {
            value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("keep-alive"))
        })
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

fn encode_id(id: Id<'_>) -> Value {
    match id {
        Id::Integer(value) => json!(value),
        Id::String(value) => json!(value),
    }
}

fn encode_id_json(id: Id<'_>) -> String {
    match id {
        Id::Integer(value) => value.to_string(),
        Id::String(value) => serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned()),
    }
}

fn rpc_success(id: Id<'_>, result: Value, modern: bool) -> Response {
    let result_json = serde_json::to_string(&result).unwrap_or_else(|_| "{}".to_owned());
    rpc_success_cached(id, &result_json, modern)
}

fn rpc_success_cached(id: Id<'_>, result: &str, modern: bool) -> Response {
    let id_json = encode_id_json(id);
    let mut body = Vec::with_capacity(result.len() + id_json.len() + 48);
    if !modern {
        body.extend_from_slice(b"event: message\ndata: ");
    }
    body.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":");
    body.extend_from_slice(id_json.as_bytes());
    body.extend_from_slice(b",\"result\":");
    body.extend_from_slice(result.as_bytes());
    body.push(b'}');
    if modern {
        Response::json_bytes(200, body)
    } else {
        body.extend_from_slice(b"\n\n");
        Response::sse_framed(200, body)
    }
}

fn rpc_success_outcome(
    id: Id<'_>,
    outcome: &ToolOutcome,
    modern: bool,
    server_info: &Value,
) -> Response {
    let id_json = encode_id_json(id);
    let content_len: usize = outcome
        .content
        .iter()
        .map(|content| match content {
            ToolContent::Text(text) => text.len() + 64,
            ToolContent::Image { data, mime_type } => data.len() + mime_type.len() + 96,
        })
        .sum();
    let mut body = Vec::with_capacity(content_len + id_json.len() + 256);
    if !modern {
        body.extend_from_slice(b"event: message\ndata: ");
    }
    body.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":");
    body.extend_from_slice(id_json.as_bytes());
    body.extend_from_slice(b",\"result\":");
    write_outcome_result(&mut body, outcome, modern, server_info);
    body.push(b'}');
    if modern {
        Response::json_bytes(200, body)
    } else {
        body.extend_from_slice(b"\n\n");
        Response::sse_framed(200, body)
    }
}

fn write_outcome_result(
    body: &mut Vec<u8>,
    outcome: &ToolOutcome,
    modern: bool,
    server_info: &Value,
) {
    body.extend_from_slice(b"{\"content\":[");
    for (index, content) in outcome.content.iter().enumerate() {
        if index > 0 {
            body.push(b',');
        }
        match content {
            ToolContent::Text(text) => {
                body.extend_from_slice(b"{\"type\":\"text\",\"text\":");
                let _ = serde_json::to_writer(&mut *body, text);
                body.push(b'}');
            }
            ToolContent::Image { data, mime_type } => {
                body.extend_from_slice(b"{\"type\":\"image\",\"data\":");
                let _ = serde_json::to_writer(&mut *body, data);
                body.extend_from_slice(b",\"mimeType\":");
                let _ = serde_json::to_writer(&mut *body, mime_type);
                body.push(b'}');
            }
        }
    }
    body.extend_from_slice(b"]");
    if outcome.is_error {
        body.extend_from_slice(b",\"isError\":true");
    }
    if let Some(structured) = &outcome.structured_content {
        body.extend_from_slice(b",\"structuredContent\":");
        let _ = serde_json::to_writer(&mut *body, structured);
    }
    if modern {
        body.extend_from_slice(
            b",\"resultType\":\"complete\",\"_meta\":{\"io.modelcontextprotocol/serverInfo\":",
        );
        let _ = serde_json::to_writer(&mut *body, server_info);
        body.push(b'}');
    }
    body.push(b'}');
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

fn parse_rpc_id(object: &serde_json::Map<String, Value>) -> Result<Option<Id<'_>>, Response> {
    Ok(match object.get("id") {
        None => None,
        Some(Value::Number(number)) => match number.as_i64() {
            Some(integer) => Some(Id::Integer(integer)),
            None => return Err(protocol_error(400, None, -32600, "Invalid Request")),
        },
        Some(Value::String(text)) => Some(Id::String(text.as_str())),
        Some(_) => return Err(protocol_error(400, None, -32600, "Invalid Request")),
    })
}

async fn handle_mcp(
    context: &ConnectionContext,
    surface: Surface,
    headers: &Headers,
    body: &[u8],
    authenticated: Option<&AuthenticatedGeminiScope>,
    filtered: bool,
) -> Response {
    let value = match strict_json::parse(body) {
        Ok(value) => value,
        Err(_) => return Response::json_error(400, "invalid_json"),
    };
    let Some(object) = value.as_object() else {
        return protocol_error(400, None, -32600, "Invalid Request");
    };
    let jsonrpc_ok = object.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
    let id = match parse_rpc_id(object) {
        Ok(id) => id,
        Err(response) => return response,
    };
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return protocol_error(400, id, -32600, "Invalid Request");
    };
    if !jsonrpc_ok {
        return protocol_error(400, id, -32600, "Invalid Request");
    }
    let params = object.get("params").and_then(Value::as_object);
    if method == "tools/call" {
        return handle_tools_call(
            context,
            surface,
            headers,
            id,
            params,
            authenticated,
            filtered,
        )
        .await;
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
    let response = match decision {
        Decision::Reply { id, reply } => {
            let (mut live, _) = context.for_surface(surface);
            if !core_grant_current(context, surface).await {
                live.capabilities = EffectiveCapabilities::default();
            }
            let snapshot = context.snapshot(surface, live);
            match reply {
                Reply::Initialized { version } => {
                    let result = context.init_result_json(surface, version);
                    if let Some(scope) = authenticated {
                        let mut value: Value = serde_json::from_str(&result).unwrap_or_default();
                        value["instructions"] =
                            json!(gemini_authenticated_instructions(context, scope));
                        rpc_success(id, value, false)
                    } else {
                        rpc_success_cached(id, &result, false)
                    }
                }
                Reply::ListTools(era) => {
                    let modern = matches!(era, Era::Modern);
                    let result = context.list_result_json(surface, snapshot, modern);
                    if let Some(scope) = authenticated {
                        let mut value: Value = serde_json::from_str(&result).unwrap_or_default();
                        if let Some(tools) = value.get_mut("tools").and_then(Value::as_array_mut) {
                            if scope.files.is_some() {
                                *tools = context.authenticated_file_descriptors(live.capabilities);
                            }
                            if let Some(command) = &scope.command {
                                for tool in [CoreTool::ExecCommand, CoreTool::WriteStdin] {
                                    tools.push(gemini_command_descriptor(
                                        tool,
                                        &command.config.workspaces,
                                    ));
                                }
                            }
                            if let Some(desktop) = &scope.desktop {
                                for tool in DesktopTool::ALL {
                                    if desktop_tool_allowed(tool, desktop.ceiling) {
                                        tools.push(crate::descriptors::desktop_descriptor(tool));
                                    }
                                }
                            }
                        }
                        rpc_success(id, value, modern)
                    } else {
                        rpc_success_cached(id, &result, modern)
                    }
                }
                Reply::Discover { supported_versions } => {
                    let server_info = context.server_info(surface);
                    let result = json!({
                        "supportedVersions": supported_versions,
                        "capabilities": { "tools": { "listChanged": true } },
                        "instructions": authenticated.map_or_else(|| context.instructions(surface).to_owned(), |scope| gemini_authenticated_instructions(context, scope)),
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
    };
    if !shared_origin_current(context, filtered).await {
        Response::json_error(404, "not_found")
    } else {
        response
    }
}

struct ValidToolCall<'a> {
    id: Id<'a>,
    name: &'a str,
    arguments: &'a Value,
    modern: bool,
}

fn validate_tool_call<'a>(
    headers: &Headers,
    id: Option<Id<'a>>,
    params: Option<&'a serde_json::Map<String, Value>>,
) -> Result<ValidToolCall<'a>, Response> {
    let Some(id) = id else {
        return Err(Response::empty(202));
    };
    let Some(params) = params else {
        return Err(protocol_error(400, Some(id), -32602, "Invalid params"));
    };
    if params
        .keys()
        .any(|key| !matches!(key.as_str(), "name" | "arguments" | "_meta"))
    {
        return Err(protocol_error(400, Some(id), -32602, "Invalid params"));
    }
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Err(protocol_error(400, Some(id), -32602, "Invalid params"));
    };
    let arguments = match params.get("arguments") {
        None => &Value::Null,
        Some(value @ Value::Object(_)) => value,
        Some(_) => return Err(protocol_error(400, Some(id), -32602, "Invalid params")),
    };
    let claim = claim_from_params(Some(params));
    let protocol_header = headers.get("mcp-protocol-version");
    let method_header = headers.get("mcp-method");
    let name_header = headers.get("mcp-name");
    let modern = match claim {
        Claim::Invalid => return Err(protocol_error(400, Some(id), -32602, "Invalid envelope")),
        Claim::Absent => {
            if protocol_header
                .map(|header| header.trim_matches([' ', '\t']))
                .is_some_and(|header| header >= MODERN_VERSION)
            {
                return Err(protocol_error(400, Some(id), -32602, "Invalid envelope"));
            }
            if let Some(header) = protocol_header {
                let header = header.trim_matches([' ', '\t']);
                if !LEGACY_VERSIONS.contains(&header) {
                    return Err(protocol_error(
                        400,
                        None,
                        -32000,
                        "Invalid legacy protocol header",
                    ));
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
                return Err(protocol_error(400, Some(id), -32020, "Header mismatch"));
            }
            if !MODERN_VERSIONS.contains(&version) {
                return Err(protocol_error(
                    400,
                    Some(id),
                    -32022,
                    "Unsupported protocol revision",
                ));
            }
            if header.is_none() || method_header.is_none() || name_header.is_none() {
                return Err(protocol_error(400, Some(id), -32020, "Header mismatch"));
            }
            true
        }
    };
    Ok(ValidToolCall {
        id,
        name,
        arguments,
        modern,
    })
}

/// Principal-preserving gateway extensions must not forward desktop work to
/// a tokenized raw route. While no trusted native Gemini window consent/input
/// backend exists, refuse recognized desktop calls here with the identical
/// envelope checks and unregistered-tool response used by the normal MCP
/// listener. Other valid methods remain on their existing workspace route.
/// No backend runs and no desktop registration or grant is created.
#[must_use]
pub fn unregistered_gemini_desktop_call(headers: &Headers, body: &[u8]) -> Option<Response> {
    unregistered_gemini_scoped_call(headers, body, false)
}

/// Exact authenticated-only command and Desktop tool names; never forward
/// such calls through a tokenized raw MCP endpoint.
#[must_use]
pub fn unregistered_gemini_authenticated_call(headers: &Headers, body: &[u8]) -> Option<Response> {
    unregistered_gemini_scoped_call(headers, body, true)
}

fn unregistered_gemini_scoped_call(
    headers: &Headers,
    body: &[u8],
    command: bool,
) -> Option<Response> {
    let value = match strict_json::parse(body) {
        Ok(value) => value,
        Err(_) => return Some(Response::json_error(400, "invalid_json")),
    };
    let object = value.as_object()?;
    if object.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    let params = object.get("params").and_then(Value::as_object)?;
    let name = params.get("name").and_then(Value::as_str)?;
    if DesktopTool::from_name(name).is_none() && !(command && is_gemini_command_tool(name)) {
        return None;
    }
    let id = match parse_rpc_id(object) {
        Ok(id) => id,
        Err(response) => return Some(response),
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(protocol_error(400, id, -32600, "Invalid Request"));
    }
    Some(match validate_tool_call(headers, id, Some(params)) {
        Ok(call) => rpc_error(
            call.id,
            -32602,
            &format!("Tool {} not found", call.name),
            call.modern,
        ),
        Err(response) => response,
    })
}

fn is_gemini_command_tool(name: &str) -> bool {
    matches!(name, "exec_command" | "write_stdin")
}

fn gemini_authenticated_instructions(
    context: &ConnectionContext,
    scope: &AuthenticatedGeminiScope,
) -> String {
    let mut instructions = if scope.files.is_some() {
        "ComGu Gemini combines the approved Core and Desktop tools on one authenticated connector. Full-owner-shared folders use the same native Core file engine and individually granted operations. Legacy Read/Edit folders retain their narrower scopes. Choose one workspace; do not replay an unconfirmed mutation. The separate exact snippet files_patch_v1 is available only on qualified native platforms.".to_owned()
    } else {
        context.instructions(Surface::Gemini).to_owned()
    };
    if scope.command.is_some() {
        instructions.push_str(" Terminal access is separately approved for the listed command workspaces only. Use the scoped native exec_command/write_stdin tools, with a stable request_id per new command or nonempty input and job_id for durable status. Never replay a command whose result is unconfirmed.");
    }
    if scope.desktop.is_some() {
        instructions.push_str(" The owner has separately approved Full Desktop for this authenticated Gemini connection. Desktop tools use the same foreground mouse/keyboard and window selection as ChatGPT, and are not isolated to a window. Use only the enabled screen/input/clipboard grants; background input is not available.");
    }
    instructions
}

fn gemini_command_descriptor(tool: CoreTool, workspaces: &[String]) -> Value {
    let mut descriptor = crate::descriptors::descriptor(tool);
    let schema = &mut descriptor["inputSchema"];
    schema["properties"]["workspace"] = json!({
        "type":"string", "enum":workspaces,
        "description":"Select one of the explicitly approved command workspaces."
    });
    schema["properties"]["request_id"] = json!({
        "type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9._:-]+$",
        "description":"Stable unique identifier for this new operation. Reuse it only to recover the same result; never repeat a possibly applied effect under a new identifier."
    });
    let mut required = Vec::new();
    if workspaces.len() > 1 {
        required.push(json!("workspace"));
    }
    match tool {
        CoreTool::ExecCommand => required.push(json!("request_id")),
        CoreTool::WriteStdin => {
            schema["properties"]["job_id"] = json!({
                "type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9._:-]+$",
                "description":"Durable owned job identifier. Supply mode=status to recover status after a session is unavailable."
            });
            schema["properties"]["request_id"]["description"] = json!(
                "Required for nonempty input except durable Ctrl-C cancellation. Reuse the same identifier to recover a possibly admitted input, not a new one."
            );
            schema["anyOf"] = json!([{"required":["session_id"]},{"required":["job_id"]}]);
        }
        _ => unreachable!("only terminal descriptors"),
    }
    schema["required"] = Value::Array(required);
    let properties = &mut descriptor["outputSchema"]["properties"];
    properties["job_id"] = json!({"type":"string","description":"Durable job identifier."});
    properties["job_state"] = json!({"type":"string"});
    properties["detail"] = json!({"type":"string"});
    properties["input_repeated"] = json!({"type":"boolean"});
    properties["confinement"] = json!({"type":"string"});
    properties["confinement_limitations"] =
        json!({"type":"string","description":"Actual native confinement limitations."});
    descriptor
}

fn revoked_desktop_result(
    tool: DesktopTool,
    arguments: &Value,
    outcome: &ToolOutcome,
) -> ToolOutcome {
    if tool == DesktopTool::Observe {
        return ToolOutcome::error(
            "TOOL_DISABLED: authorization revoked before observation result delivery.",
        );
    }
    let total = arguments
        .get("actions")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let bounded_count = |text: &str, prefix: &str| -> Option<usize> {
        let tail = text.split_once(prefix)?.1;
        let digits: String = tail
            .chars()
            .take_while(char::is_ascii_digit)
            .take(3)
            .collect();
        let count: usize = digits.parse().ok()?;
        (count <= total && total <= 20).then_some(count)
    };
    // Only numeric counts are retained; no returned text, image, clipboard,
    // driver error detail or user input is included after revocation.
    if !outcome.is_error && (1..=20).contains(&total) {
        return ToolOutcome::error(format!(
            "POSTCONDITION_FAILED: completed_count={total}. Authorization revoked; result withheld. Do not replay completed actions."
        ));
    }
    if let Some(ToolContent::Text(text)) = outcome.content.first() {
        if text.starts_with("PARTIAL_BATCH: completed_count=")
            && let Some(completed) = bounded_count(text, "completed_count=")
            && let Some(failed) = bounded_count(text, "failed_index=")
            && failed == completed
            && failed < total
        {
            return ToolOutcome::error(format!(
                "PARTIAL_BATCH: completed_count={completed} failed_index={failed}. Authorization revoked; result withheld. Do not replay completed actions."
            ));
        }
        if (text.starts_with("POSTCONDITION_FAILED:") || text.starts_with("CAPTURE_FAILED:"))
            && let Some(completed) = bounded_count(text, "completed_count=")
        {
            return ToolOutcome::error(format!(
                "POSTCONDITION_FAILED: completed_count={completed}. Authorization revoked; result withheld. Do not replay completed actions."
            ));
        }
    }
    ToolOutcome::error(
        "OUTCOME_UNCONFIRMED: authorization revoked; result withheld. Prior actions may already have executed. Do not replay automatically.",
    )
}

// Only confirmed mutation status survives authorization loss. Never echo
// file paths, hashes, snippets, clipboard data or backend error details.
fn withheld_gemini_patch_outcome(confirmed: bool) -> ToolOutcome {
    let mut outcome = ToolOutcome::error(if confirmed {
        "PATCH_APPLIED_RESULT_WITHHELD: the patch was confirmed applied; authorization was revoked before result delivery. Do not replay; inspect the file when authorized."
    } else {
        "PATCH_UNCONFIRMED: authorization was revoked before result delivery. A prior mutation may have occurred. Do not replay; inspect the file when authorized."
    });
    if confirmed {
        outcome.structured_content = Some(json!({"status":"updated", "result_withheld":true}));
    }
    outcome
}

/// A trusted in-process OAuth proxy can withhold a delayed workspace patch
/// receipt using the same exact RPC envelope and a data-free status. No raw
/// result or user-provided principal enters this renderer.
#[must_use]
pub fn withheld_gemini_patch_response(
    headers: &Headers,
    body: &[u8],
    confirmed: bool,
    server_version: &str,
) -> Option<Response> {
    let value = strict_json::parse(body).ok()?;
    let object = value.as_object()?;
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || object.get("method").and_then(Value::as_str) != Some("tools/call")
    {
        return None;
    }
    let id = parse_rpc_id(object).ok()?;
    let params = object.get("params").and_then(Value::as_object)?;
    let call = validate_tool_call(headers, id, Some(params)).ok()?;
    if !matches!(call.name, GEMINI_PATCH_NAME | "apply_patch") {
        return None;
    }
    Some(rpc_success_outcome(
        call.id,
        &withheld_gemini_patch_outcome(confirmed),
        call.modern,
        &SurfaceProfile::of(Surface::Gemini).server_info(server_version),
    ))
}

async fn handle_tools_call(
    context: &ConnectionContext,
    surface: Surface,
    headers: &Headers,
    id: Option<Id<'_>>,
    params: Option<&serde_json::Map<String, Value>>,
    authenticated: Option<&AuthenticatedGeminiScope>,
    filtered: bool,
) -> Response {
    let ValidToolCall {
        id,
        name,
        arguments,
        modern,
    } = match validate_tool_call(headers, id, params) {
        Ok(call) => call,
        Err(response) => return response,
    };
    let (live, backend) = context.for_surface(surface);
    let snapshot = context.snapshot(surface, live);
    if surface == Surface::Gemini && is_gemini_command_tool(name) {
        let Some(command) = authenticated.and_then(|scope| scope.command.as_ref()) else {
            return rpc_error(id, -32602, &format!("Tool {name} not found"), modern);
        };
        let tool = CoreTool::from_name(name).expect("exact terminal name");
        let backend = Arc::clone(&command.config.backend);
        let authority = command.authority.clone();
        let observations = context.observations.clone();
        let arguments = arguments.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            let current = authority.request_current();
            if !current() {
                return ToolOutcome::error(comgu_files::OWNER_AUTHORITY_REVOKED);
            }
            let started = observations.begin(surface);
            let outcome = backend.call(tool, &arguments, authority);
            let durable = crate::OwnerObservations::durable(tool.name(), &outcome);
            let outcome = if current() {
                outcome
            } else {
                // A native command/input may have taken effect and a long
                // job may still be running. Never deliver private output or
                // job/session handles after revocation, or invite replay.
                if outcome.is_error
                    && outcome.structured_content.is_none()
                    && matches!(outcome.content.as_slice(), [ToolContent::Text(message)] if message == comgu_files::OWNER_AUTHORITY_REVOKED)
                {
                    outcome
                } else {
                    ToolOutcome::error(if outcome.is_error {
                        "COMMAND_UNCONFIRMED: authorization was revoked before result delivery. Effects may have occurred; inspect local Activity before repeating. Do not replay."
                    } else {
                        "COMMAND_RESULT_WITHHELD: the admitted operation returned a result, but authorization was revoked before delivery. A job may still be running. Inspect local Activity; do not replay."
                    })
                }
            };
            observations.completed(surface, tool.name(), started, &outcome, durable);
            outcome
        }).await.unwrap_or_else(|_| ToolOutcome::error("COMMAND_UNCONFIRMED: native command result unavailable. Inspect local Activity before repeating; do not replay."));
        return rpc_success_outcome(id, &outcome, modern, context.server_info(surface));
    }
    if surface == Surface::Gemini
        && let Some(desktop) = authenticated.and_then(|scope| scope.desktop.as_ref())
        && let Some(tool) = DesktopTool::from_name(name)
    {
        if !desktop_tool_allowed(tool, desktop.ceiling) {
            return rpc_error(id, -32602, &format!("Tool {name} not found"), modern);
        }
        let authority = Arc::clone(&desktop.authority);
        let check = Arc::clone(&authority);
        let live = desktop.live.intersection(
            tokio::task::spawn_blocking(move || check())
                .await
                .unwrap_or_default(),
        );
        let outcome = if desktop_tool_allowed(tool, live) {
            let started = context.observations.begin(surface);
            let request_id = request_id_header(headers);
            let outcome = context
                .desktop_backend
                .call(DesktopToolCall {
                    tool,
                    arguments,
                    request_id: request_id.as_deref(),
                    live: LiveContext { capabilities: live },
                    owner_authority: Some(Arc::clone(&authority)),
                })
                .await;
            let current = tokio::task::spawn_blocking(move || authority())
                .await
                .unwrap_or_default();
            let outcome = if desktop_tool_allowed(tool, current) {
                outcome
            } else {
                // Capture/clipboard may have completed while the owner or
                // OAuth grant was revoked. Never deliver that data after a
                // known revocation. Native side effects cannot be undone;
                // preserve acknowledged progress without inviting replay.
                revoked_desktop_result(tool, arguments, &outcome)
            };
            context
                .observations
                .completed(surface, tool.name(), started, &outcome, false);
            outcome
        } else {
            ToolOutcome::error(desktop_disabled_message(tool))
        };
        return rpc_success_outcome(id, &outcome, modern, context.server_info(surface));
    }
    if surface == Surface::Gemini
        && let Some(authority) = authenticated.and_then(|scope| scope.files.as_ref())
    {
        let strict = name == GEMINI_PATCH_NAME;
        let file_tool = CoreTool::from_name(name).filter(|tool| {
            matches!(
                tool,
                CoreTool::Read | CoreTool::ViewImage | CoreTool::Find | CoreTool::ApplyPatch
            )
        });
        if strict || file_tool.is_some() {
            let check = Arc::clone(authority);
            if !tokio::task::spawn_blocking(move || check())
                .await
                .unwrap_or(false)
            {
                return rpc_success_outcome(
                    id,
                    &ToolOutcome::error(comgu_files::OWNER_AUTHORITY_REVOKED),
                    modern,
                    context.server_info(surface),
                );
            }
            let (started, outcome) = if strict {
                if !live.capabilities.read
                    || !live.capabilities.edit
                    || backend
                        .gemini_authenticated_edit_workspaces()
                        .is_none_or(|aliases| aliases.is_empty())
                {
                    return rpc_error(id, -32602, &format!("Tool {name} not found"), modern);
                }
                let started = context.observations.begin(surface);
                let outcome = backend
                    .call_gemini_authenticated_patch(arguments, live, Arc::clone(authority))
                    .await;
                (started, outcome)
            } else {
                let tool = file_tool.expect("file tool");
                if context
                    .authenticated_file_aliases(tool, live.capabilities)
                    .is_empty()
                {
                    return rpc_error(id, -32602, &format!("Tool {name} not found"), modern);
                }
                let request_id = request_id_header(headers);
                let started = context.observations.begin(surface);
                let outcome = backend
                    .call_gemini_authenticated(
                        ToolCall {
                            tool,
                            arguments,
                            request_id: request_id.as_deref(),
                            live,
                        },
                        Arc::clone(authority),
                    )
                    .await;
                (started, outcome)
            };
            let check = Arc::clone(authority);
            let outcome = if tokio::task::spawn_blocking(move || check())
                .await
                .unwrap_or(false)
                && gemini_grant_current(context, surface).await
            {
                outcome
            } else if strict || file_tool == Some(CoreTool::ApplyPatch) {
                // Successful native Core output is withheld on revoke; do not
                // fabricate an applied receipt from an ambiguous result.
                withheld_gemini_patch_outcome(
                    strict && !outcome.is_error
                        || (!outcome.is_error
                            && outcome
                                .structured_content
                                .as_ref()
                                .is_some_and(|receipt| receipt["status"] == "updated")),
                )
            } else {
                ToolOutcome::error(
                    "TOOL_DISABLED: Gemini workspace authorization revoked before result delivery.",
                )
            };
            let operation = file_tool.map_or(GEMINI_PATCH_NAME, CoreTool::name);
            context
                .observations
                .completed(surface, operation, started, &outcome, false);
            return rpc_success_outcome(id, &outcome, modern, context.server_info(surface));
        }
    }
    if name == GEMINI_PATCH_NAME {
        if context.edit_catalog(surface).is_none()
            || assess_live(snapshot, CoreTool::ApplyPatch, live) == Prerequisite::NotRegistered
        {
            return rpc_error(id, -32602, &format!("Tool {name} not found"), modern);
        }
        let outcome = if live.capabilities.read && live.capabilities.edit {
            let started = context.observations.begin(surface);
            let outcome = backend.call_gemini_patch(arguments, live).await;
            let outcome = if gemini_grant_current(context, surface).await {
                outcome
            } else {
                withheld_gemini_patch_outcome(!outcome.is_error)
            };
            context
                .observations
                .completed(surface, GEMINI_PATCH_NAME, started, &outcome, false);
            outcome
        } else {
            ToolOutcome::error("TOOL_DISABLED: read and edit must both be enabled.")
        };
        return rpc_success_outcome(id, &outcome, modern, context.server_info(surface));
    }
    if surface == Surface::Gemini
        && name == "apply_patch"
        && context.workspace_catalog(surface).is_some()
    {
        if context.generic_patch_catalog(surface).is_none()
            || assess_live(snapshot, CoreTool::ApplyPatch, live) == Prerequisite::NotRegistered
        {
            return rpc_error(id, -32602, &format!("Tool {name} not found"), modern);
        }
        let outcome = if live.capabilities.read && live.capabilities.edit {
            let started = context.observations.begin(surface);
            let request_id = request_id_header(headers);
            let outcome = backend
                .call(ToolCall {
                    tool: CoreTool::ApplyPatch,
                    arguments,
                    request_id: request_id.as_deref(),
                    live,
                })
                .await;
            let outcome = if gemini_grant_current(context, surface).await {
                outcome
            } else {
                let confirmed = !outcome.is_error
                    && outcome
                        .structured_content
                        .as_ref()
                        .is_some_and(|receipt| receipt["status"] == "updated");
                withheld_gemini_patch_outcome(confirmed)
            };
            context.observations.completed(
                surface,
                CoreTool::ApplyPatch.name(),
                started,
                &outcome,
                false,
            );
            outcome
        } else {
            ToolOutcome::error("TOOL_DISABLED: read and edit must both be enabled.")
        };
        return rpc_success_outcome(id, &outcome, modern, context.server_info(surface));
    }
    let profile = SurfaceProfile::of(surface);
    if context.workspace_catalog(surface).is_some_and(|aliases| {
        aliases.is_empty()
            || !gemini_file_tool(
                name,
                context.image_catalog(surface),
                context.generic_patch_catalog(surface).is_some(),
            )
    }) {
        return rpc_error(id, -32602, &format!("Tool {name} not found"), modern);
    }
    let Some(resolved) = profile.resolve(name) else {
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
                rpc_success_outcome(id, &outcome, modern, server_info)
            }
            Prerequisite::NeedsDispatchAuthorization => {
                if !core_grant_current(context, surface).await
                    || !shared_origin_current(context, filtered).await
                {
                    return rpc_success_outcome(
                        id,
                        &ToolOutcome::error(comgu_files::OWNER_AUTHORITY_REVOKED),
                        modern,
                        server_info,
                    );
                }
                let started = context.observations.begin(surface);
                let request_id = request_id_header(headers);
                let outcome = backend
                    .call(ToolCall {
                        tool,
                        arguments,
                        request_id: request_id.as_deref(),
                        live,
                    })
                    .await;
                let durable = crate::OwnerObservations::durable(tool.name(), &outcome);
                let outcome = if !core_grant_current(context, surface).await
                    || !shared_origin_current(context, filtered).await
                {
                    withheld_core_outcome(tool, &outcome)
                } else if surface == Surface::Gemini
                    && matches!(tool, CoreTool::Read | CoreTool::Find | CoreTool::ViewImage)
                    && !gemini_grant_current(context, surface).await
                {
                    // Owner scope may have changed while glob/search/read
                    // was in flight. Withhold even error text from the data
                    // backend rather than letting stale authority see it.
                    ToolOutcome::error(
                        "TOOL_DISABLED: Gemini workspace authorization revoked before result delivery.",
                    )
                } else {
                    outcome
                };
                context
                    .observations
                    .completed(surface, tool.name(), started, &outcome, durable);
                rpc_success_outcome(id, &outcome, modern, server_info)
            }
        },
        ResolvedTool::Desktop(tool) => match assess_desktop_live(snapshot, tool, live) {
            Prerequisite::NotRegistered => {
                rpc_error(id, -32602, &format!("Tool {name} not found"), modern)
            }
            Prerequisite::DisabledByLiveCapability => {
                let outcome = ToolOutcome::error(desktop_disabled_message(tool));
                rpc_success_outcome(id, &outcome, modern, server_info)
            }
            Prerequisite::NeedsDispatchAuthorization => {
                if !shared_origin_current(context, filtered).await {
                    return rpc_success_outcome(
                        id,
                        &ToolOutcome::error(comgu_files::OWNER_AUTHORITY_REVOKED),
                        modern,
                        server_info,
                    );
                }
                // The existing native Desktop backend intersects this
                // optional authority with its own owner ceiling at every
                // dispatched action. A retired filtered origin cannot make
                // a newly queued native click/clipboard action admissible.
                let owner_authority: Option<DesktopOwnerAuthority> = filtered.then(|| {
                    let guard = Arc::clone(&context.shared_origin_guard);
                    let live = Arc::clone(&context.live);
                    Arc::new(move || {
                        if guard() {
                            live().capabilities
                        } else {
                            EffectiveCapabilities::default()
                        }
                    }) as DesktopOwnerAuthority
                });
                let started = context.observations.begin(surface);
                let request_id = request_id_header(headers);
                let outcome = context
                    .desktop_backend
                    .call(DesktopToolCall {
                        tool,
                        arguments,
                        request_id: request_id.as_deref(),
                        live,
                        owner_authority,
                    })
                    .await;
                let outcome = if !shared_origin_current(context, filtered).await {
                    revoked_desktop_result(tool, arguments, &outcome)
                } else {
                    outcome
                };
                context
                    .observations
                    .completed(surface, tool.name(), started, &outcome, false);
                rpc_success_outcome(id, &outcome, modern, server_info)
            }
        },
    }
}

fn request_id_header(headers: &Headers) -> Option<String> {
    if headers.count("x-request-id") == 1 {
        headers
            .get("x-request-id")
            .and_then(|value| normalize_request_id(&[value]))
    } else {
        None
    }
}
