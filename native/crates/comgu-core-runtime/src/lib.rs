#![forbid(unsafe_code)]
//! In-process Core runtime composition for one leased v5 profile.
//!
//! [`CoreRuntime`] composes the reviewed native pieces into one running Core:
//! the durable job store and runtime, the read-only Activity feed, the
//! approved-root File engine, the terminal process manager, the native Core
//! backend, the loopback MCP listener (Core and Gemini combined surfaces), the
//! connection layer (tunnel providers and the Gemini OAuth gateway) and the
//! authenticated local-control dispatch. Startup is ordered and every failure
//! unwinds in reverse; [`CoreRuntime::shutdown`] stops the connection layer,
//! the MCP listener, the process manager, the job runtime and finally releases
//! the profile lease, returning the recorded step order.
//!
//! Persistent state lives under the approved profile directory:
//! `settings.json` (bounded v5 settings: approved roots, connection
//! enablement and channel configuration including credentials for
//! `openai_tunnel`, `tailscale` and `zrok2`, and the read-only switch; on
//! Unix a file that stores any channel configuration must be owner-only,
//! `mode & 0o077 == 0`; stored secrets are redacted from `Debug` output and
//! never appear in `core.log` or `settings.summary`),
//! `v5-jobs.sqlite3` (durable jobs), `control.token` (local-control secret),
//! `mcp-routes.json` (three independent MCP route tokens), `gemini/` (gateway
//! pairing digests, expiries, route/resume records and the bounded handshake
//! log), `openai-tunnel-health.url` (loopback health URL while the tunnel
//! child runs) and `core.log` (bounded, secret-free lifecycle log).

mod connections;
mod control;
mod cua;
mod gateway;
#[cfg(any(target_os = "linux", windows))]
mod hosted_tailscale;
mod hosted_zrok;
#[cfg(any(target_os = "linux", windows))]
mod tailscale_owner_records;
#[cfg(any(target_os = "linux", windows))]
pub use hosted_tailscale::{HostedTailscaleConnect, HostedTailscaleOwner, HostedTailscaleRegrant};
pub use hosted_zrok::{
    HostedZrokConnection, HostedZrokOwner, HostedZrokOwnerError, HostedZrokPairing,
    HostedZrokStatus, PendingPairView,
};
mod gemini_command;
mod gemini_files;
mod gemini_read;
// Only Windows has a qualified native held workspace editor. No Unix
// mutation adapter or unscoped Core tool fallback is compiled here.
#[cfg(windows)]
mod gemini_edit_backend;
#[cfg(windows)]
mod gemini_patch;
mod log;
mod provider_bundle;
pub use provider_bundle::installed_openai_setup_helper;
mod providers;
mod settings;
mod tokens;
#[cfg(all(test, windows))]
mod windows_gemini_edit_endpoint_test;

pub use comgu_gemini_gateway::{
    Clock, MAX_ACCOUNTS, PairedAccount, PendingPairTicket, PinStyle, RouteSpec, RunningGateway,
};
pub use comgu_mcp_server::{
    OwnerEvent, OwnerFacts, OwnerObservations, OwnerSnapshot, SharedOriginAccess,
};
pub use comgu_tunnel::CloudflaredState;
pub use connections::{
    ConnectionConfig, ConnectionEnablement, ConnectionManager, ConnectionState, ConnectionStatus,
    ConnectionsHandle, ConnectionsState, GATEWAY_STATE_DIR, GeminiGatewayConfig, McpSurface,
    OPENAI_DESKTOP_HEALTH_FILE, OPENAI_HEALTH_FILE, OpenAiConfig, TailscaleConfig, ZrokConfig,
};
pub use control::RuntimeDispatch;
use control::RuntimeSettings;
pub use cua::{CuaDesktopBackend, cua_desktop_backend, cua_driver_path, desktop_capabilities};
pub use log::{BoundedLog, DEFAULT_LOG_LIMIT_BYTES, LOG_FILE_NAME};
pub use settings::{
    ApprovedRoot, CloudflaredSelection, CloudflaredStartApproval, GeminiCommandSelection,
    GeminiFullGrant, GeminiSharedSelection, MAX_APPROVED_ROOTS, MAX_ROOT_PATH_BYTES,
    MAX_SETTINGS_BYTES, SETTINGS_FILE, SETTINGS_VERSION, Settings, SettingsEdit, SettingsError,
    SetupAvailability,
};
pub use tokens::{ROUTE_TOKENS_FILE, RouteTokens, TokenFileError};

use comgu_core_backend::NativeCoreBackend;
use comgu_exec::{ConfinementMode, ExecConfig, ExecJobRecorder, ExecManager, ScopedExecRecorder};
use comgu_files::ApprovedRoots;
use comgu_jobs::{HandlerRegistry, JobRuntime, Mode, RuntimeConfig};
use comgu_local_control::token::{ControlToken, TokenError, ensure_token, read_token};
use comgu_mcp_server::{
    BoxFuture, DesktopBackend, DesktopToolCall, EffectiveCapabilities, LiveContext, McpServer,
    McpServerConfig, RunningServer, ToolOutcome,
};
use comgu_profile::ProfileLease;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const JOB_STORE_FILE: &str = "v5-jobs.sqlite3";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeError {
    Profile,
    Settings,
    ControlToken,
    RouteTokens,
    JobStore,
    ApprovedRoot,
    Exec,
    McpServer,
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Profile => "the profile directory is not an admitted private directory",
            Self::Settings => "the profile settings file is invalid or unsafe",
            Self::ControlToken => "the local-control token is missing or unsafe",
            Self::RouteTokens => "the MCP route token file is missing or unsafe",
            Self::JobStore => "the durable job store could not be opened",
            Self::ApprovedRoot => "an approved root could not be registered",
            Self::Exec => "the terminal process manager could not be started",
            Self::McpServer => "the loopback MCP listener could not be started",
        })
    }
}

impl std::error::Error for RuntimeError {}

/// The Core's default effective capabilities: all six Core tools are exposed
/// and Desktop capabilities stay off until a desktop backend is wired.
pub fn core_capabilities() -> EffectiveCapabilities {
    EffectiveCapabilities {
        browse: true,
        search: true,
        read: true,
        metadata: true,
        create: true,
        edit: true,
        move_file: true,
        delete_file: true,
        command: true,
        screen: false,
        control: false,
        clipboard_read: false,
        clipboard_write: false,
    }
}

/// Reduce effective capabilities to read-only: mutating file, process and
/// desktop control grants are cleared; read, browse, search, metadata and
/// screen observation stay as supplied.
pub fn read_only_capabilities(mut capabilities: EffectiveCapabilities) -> EffectiveCapabilities {
    capabilities.create = false;
    capabilities.edit = false;
    capabilities.move_file = false;
    capabilities.delete_file = false;
    capabilities.command = false;
    capabilities.control = false;
    capabilities.clipboard_write = false;
    capabilities
}

/// Configuration for one in-process Core runtime. The profile path must be
/// the already authorized private directory that the supplied lease owns.
pub struct CoreRuntimeConfig {
    pub profile: PathBuf,
    pub roots: Vec<(String, PathBuf)>,
    pub capabilities: EffectiveCapabilities,
    pub runtime: RuntimeConfig,
    pub exec: ExecConfig,
    pub log_limit_bytes: usize,
    pub desktop_backend: Option<Arc<dyn DesktopBackend>>,
    pub connections: ConnectionConfig,
    pub settings: Option<Settings>,
    cloudflared_start_approval: Option<CloudflaredStartApproval>,
}

impl CoreRuntimeConfig {
    pub fn new(profile: impl Into<PathBuf>) -> Self {
        Self {
            profile: profile.into(),
            roots: Vec::new(),
            capabilities: core_capabilities(),
            runtime: RuntimeConfig::new(2),
            exec: ExecConfig::default(),
            log_limit_bytes: DEFAULT_LOG_LIMIT_BYTES,
            desktop_backend: None,
            connections: ConnectionConfig::new(),
            settings: None,
            cloudflared_start_approval: None,
        }
    }

    /// An explicit single-generation native owner approval. Normal starts,
    /// even with a saved helper, never implicitly publish a new Quick Tunnel.
    pub fn with_cloudflared_start_approval(
        mut self,
        approval: Option<CloudflaredStartApproval>,
    ) -> Self {
        self.cloudflared_start_approval = approval;
        self
    }

    /// Use already loaded profile settings instead of loading
    /// `<profile>/settings.json` again during startup.
    pub fn with_settings(mut self, settings: Settings) -> Self {
        self.settings = Some(settings);
        self
    }

    pub fn with_roots(mut self, roots: Vec<(String, PathBuf)>) -> Self {
        self.roots = roots;
        self
    }

    pub fn with_capabilities(mut self, capabilities: EffectiveCapabilities) -> Self {
        self.capabilities = capabilities;
        self
    }

    pub fn with_runtime_config(mut self, runtime: RuntimeConfig) -> Self {
        self.runtime = runtime;
        self
    }

    pub fn with_exec_config(mut self, exec: ExecConfig) -> Self {
        self.exec = exec;
        self
    }

    pub fn with_log_limit_bytes(mut self, bytes: usize) -> Self {
        self.log_limit_bytes = bytes;
        self
    }

    pub fn with_desktop_backend(mut self, backend: Arc<dyn DesktopBackend>) -> Self {
        self.desktop_backend = Some(backend);
        self
    }

    pub fn with_connections(mut self, connections: ConnectionConfig) -> Self {
        self.connections = connections;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeHealth {
    pub lease_held: bool,
    pub jobs_open: bool,
    pub exec_ready: bool,
    pub mcp_running: bool,
    pub shutting_down: bool,
}

impl RuntimeHealth {
    pub fn healthy(&self) -> bool {
        self.lease_held
            && self.jobs_open
            && self.exec_ready
            && self.mcp_running
            && !self.shutting_down
    }
}

pub(crate) struct HealthState {
    lease_held: AtomicBool,
    jobs_open: AtomicBool,
    exec_ready: AtomicBool,
    mcp_running: AtomicBool,
    shutting_down: AtomicBool,
}

impl HealthState {
    fn new() -> Self {
        Self {
            lease_held: AtomicBool::new(false),
            jobs_open: AtomicBool::new(false),
            exec_ready: AtomicBool::new(false),
            mcp_running: AtomicBool::new(false),
            shutting_down: AtomicBool::new(false),
        }
    }

    pub(crate) fn snapshot(&self) -> RuntimeHealth {
        RuntimeHealth {
            lease_held: self.lease_held.load(Ordering::Acquire),
            jobs_open: self.jobs_open.load(Ordering::Acquire),
            exec_ready: self.exec_ready.load(Ordering::Acquire),
            mcp_running: self.mcp_running.load(Ordering::Acquire),
            shutting_down: self.shutting_down.load(Ordering::Acquire),
        }
    }

    pub(crate) fn healthy(&self) -> bool {
        self.snapshot().healthy()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShutdownStep {
    CloudflaredStopped,
    CloudflaredCleanupUnconfirmed,
    OpenAiDesktopTunnelStopped,
    OpenAiTunnelStopped,
    ZrokStopped,
    /// The local runtime continued its shutdown, but the provider did not
    /// confirm the owned share/reservation cleanup.
    ZrokCleanupUnconfirmed,
    TailscaleStopped,
    GatewayStopped,
    McpServerStopped,
    ExecStopped,
    JobsStopped,
    LeaseReleased,
}

const CORE_SHUTDOWN_STEPS: [ShutdownStep; 4] = [
    ShutdownStep::McpServerStopped,
    ShutdownStep::ExecStopped,
    ShutdownStep::JobsStopped,
    ShutdownStep::LeaseReleased,
];

const CONNECTION_SHUTDOWN_ORDER: [ShutdownStep; 6] = [
    ShutdownStep::CloudflaredStopped,
    ShutdownStep::OpenAiDesktopTunnelStopped,
    ShutdownStep::OpenAiTunnelStopped,
    ShutdownStep::ZrokStopped,
    ShutdownStep::TailscaleStopped,
    ShutdownStep::GatewayStopped,
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShutdownReport {
    pub steps: Vec<ShutdownStep>,
    pub elapsed: Duration,
}

impl ShutdownReport {
    /// True when the core steps appear exactly once in order at the end and
    /// the connection steps before them follow the reverse startup order.
    /// An unconfirmed provider cleanup is deliberately not a completed shutdown.
    pub fn completed(&self) -> bool {
        let Some(split) = self.steps.len().checked_sub(CORE_SHUTDOWN_STEPS.len()) else {
            return false;
        };
        if self.steps[split..] != CORE_SHUTDOWN_STEPS {
            return false;
        }
        let mut next = 0;
        for step in &self.steps[..split] {
            let Some(offset) = CONNECTION_SHUTDOWN_ORDER[next..]
                .iter()
                .position(|candidate| candidate == step)
            else {
                return false;
            };
            next += offset + 1;
        }
        true
    }
}

struct SharedDesktopBackend {
    backend: Arc<dyn DesktopBackend>,
    authority: comgu_mcp_server::DesktopOwnerAuthority,
}

impl DesktopBackend for SharedDesktopBackend {
    fn call<'a>(&'a self, call: DesktopToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
        let host_authority = Arc::clone(&self.authority);
        let request_authority = call.owner_authority.as_ref().map(Arc::clone);
        let authority: comgu_mcp_server::DesktopOwnerAuthority = Arc::new(move || {
            let host = host_authority();
            request_authority
                .as_ref()
                .map_or(host, |request| host.intersection(request()))
        });
        Box::pin(async move {
            // Keep private settings I/O off the MCP listener task. Atomic
            // backends receive reduced grants; CUA also checks this trusted
            // closure again after its call lock and at each driver dispatch.
            let check = Arc::clone(&authority);
            let current = tokio::task::spawn_blocking(move || check())
                .await
                .unwrap_or_default();
            let capabilities = call.live.capabilities.intersection(current);
            let allowed = match call.tool {
                comgu_mcp_server::DesktopTool::Observe => capabilities.screen,
                comgu_mcp_server::DesktopTool::Computer => {
                    capabilities.control
                        || capabilities.clipboard_read
                        || capabilities.clipboard_write
                }
            };
            if !allowed {
                return ToolOutcome::error(comgu_mcp_server::tools::desktop_disabled_message(
                    call.tool,
                ));
            }
            self.backend
                .call(DesktopToolCall {
                    live: LiveContext { capabilities },
                    owner_authority: Some(authority),
                    ..call
                })
                .await
        })
    }
}

/// Secret-free local status, and explicit owner-only private URL retrieval
/// through the actual current worker. No worker means a saved/off or
/// unavailable configuration, never a claimed established connection.
#[derive(Clone)]
pub struct CloudflaredAccess {
    worker: Option<comgu_tunnel::CloudflaredHandle>,
    idle: CloudflaredState,
}

impl CloudflaredAccess {
    pub fn status(&self) -> CloudflaredState {
        self.worker
            .as_ref()
            .map_or(self.idle, comgu_tunnel::CloudflaredHandle::status)
    }
    pub fn public_urls(
        &self,
    ) -> Option<(comgu_tunnel::PublicUrl, Option<comgu_tunnel::PublicUrl>)> {
        self.worker.as_ref()?.public_urls()
    }
}

pub struct CoreRuntime {
    profile: PathBuf,
    lease: Option<Arc<ProfileLease>>,
    jobs: Option<Arc<JobRuntime>>,
    exec: Option<Arc<ExecManager>>,
    gemini_command: Option<Arc<gemini_command::GeminiCommandService>>,
    backend: Option<NativeCoreBackend>,
    mcp: Option<RunningServer>,
    connections: ConnectionManager,
    cloudflared: Option<comgu_tunnel::CloudflaredWorker>,
    cloudflared_idle: Option<CloudflaredState>,
    control_token: ControlToken,
    tokens: RouteTokens,
    capabilities: EffectiveCapabilities,
    settings: Arc<RuntimeSettings>,
    health: Arc<HealthState>,
    log: BoundedLog,
    shutdown_grace_ms: u64,
}

impl CoreRuntime {
    /// Compose and start the in-process Core for one leased profile.
    ///
    /// Startup order: local-control token, MCP route tokens, durable job
    /// runtime, approved roots, terminal process manager, native backend,
    /// loopback MCP listener and the connection layer (gateway, Tailscale,
    /// zrok2, OpenAI tunnel). Any failure unwinds the already started pieces
    /// in reverse order and releases the lease. A connection component that
    /// is unconfigured or refused reports its state instead of failing the
    /// Core.
    pub fn start(config: CoreRuntimeConfig, lease: ProfileLease) -> Result<Self, RuntimeError> {
        Self::start_shared(config, Arc::new(lease))
    }

    /// Compose and start the in-process Core for one leased profile whose
    /// lease is also retained by the caller. The caller must keep the lease
    /// exclusive for the runtime's lifetime; the runtime releases only its
    /// own handle on shutdown.
    pub fn start_shared(
        config: CoreRuntimeConfig,
        lease: Arc<ProfileLease>,
    ) -> Result<Self, RuntimeError> {
        validate_profile(&config.profile)?;
        let mut settings = match config.settings {
            Some(settings) => settings,
            None => Settings::load(&config.profile).map_err(|_| RuntimeError::Settings)?,
        };
        let migration_blocked = settings
            .migrate_provider_credentials(&config.profile)
            .is_err();
        let blocked_openai = migration_blocked
            && settings
                .connection_settings
                .openai_tunnel
                .api_key
                .take()
                .is_some();
        let blocked_zrok = migration_blocked
            && settings
                .connection_settings
                .zrok2
                .account_token
                .take()
                .is_some();
        // An advertised host ceiling alone is not a GUI backend. The exact
        // pairing fingerprint must exclude desktop authority when no native
        // backend is installed, even if the owner's opt-in is saved for later.
        let mut gemini_host = if config.desktop_backend.is_some() {
            config.capabilities
        } else {
            EffectiveCapabilities {
                screen: false,
                control: false,
                clipboard_read: false,
                clipboard_write: false,
                ..config.capabilities
            }
        };
        // No custom policy or unconfined fallback can silently widen a
        // Gemini command grant; only the existing native default.
        gemini_host.command &= config.exec.confinement == ConfinementMode::Default;
        let gemini_files =
            gemini_files::GeminiFiles::from_profile(&settings, &config.profile, gemini_host)?;
        let gateway_grant = gemini_files.pairing_grant();
        let control_token = load_control_token(&config.profile)?;
        let tokens = RouteTokens::for_grant(
            &config.profile,
            gateway_grant.as_ref().map(|grant| grant.digest()),
        )
        .map_err(|_| RuntimeError::RouteTokens)?;
        let log = BoundedLog::open(&config.profile, config.log_limit_bytes);
        let mut roots_config = settings.root_pairs();
        roots_config.extend(config.roots.iter().cloned());
        let mut from_disk = settings.connection_config();
        from_disk.refuse_unmigrated(blocked_openai, blocked_zrok);
        // Reuse the already resolved saved providers, including when a runtime
        // override shadows one. For inactive providers a non-interactive,
        // owner-bound vault read can match the credential without opening the
        // connection or asking to unlock the user's keyring.
        let mut saved_keys = Vec::new();
        let mut hidden_provider = blocked_openai || blocked_zrok;
        let openai = &settings.connection_settings.openai_tunnel;
        let zrok = &settings.connection_settings.zrok2;
        for selected in [
            saved_activity_key(
                openai.protected_api_key.as_ref(),
                from_disk.openai.as_ref().map(|cfg| cfg.api_key.clone()),
                settings::VaultRecord::open_without_prompt,
            ),
            saved_activity_key(
                zrok.protected_account_token.as_ref(),
                from_disk
                    .zrok
                    .as_ref()
                    .and_then(|cfg| comgu_tunnel::OpenAiApiKey::new(&cfg.account_token)),
                settings::VaultRecord::open_without_prompt,
            ),
        ] {
            match selected {
                Ok(Some(key)) => saved_keys.push(key),
                Ok(None) => (),
                Err(()) => hidden_provider = true,
            }
        }
        let connections = config.connections.merged_with(from_disk);
        let activity_filter = if hidden_provider {
            comgu_jobs::presentation::ActivityFilter::credential_unavailable()
        } else {
            activity_filter(&settings, &connections, &tokens, &control_token, saved_keys)
        };
        let capabilities = settings.restrict(config.capabilities);
        let runtime_settings = Arc::new(RuntimeSettings {
            roots: roots_config.clone(),
            desktop_backend: config.desktop_backend.is_some(),
            max_concurrent_jobs: config.runtime.max_concurrent,
            exec_max_sessions: config.exec.max_sessions,
            exec_output_limit: config.exec.output_limit,
            log_limit_bytes: config.log_limit_bytes,
            read_only: settings.read_only,
            connections: connections.effective_enablement(),
        });
        let health = Arc::new(HealthState::new());
        health.lease_held.store(true, Ordering::Release);
        let disk_authority = settings.live_core_authority(&config.profile);
        let core_health = Arc::clone(&health);
        let core_authority: comgu_files::OwnerAuthority = Arc::new(move || {
            !core_health.shutting_down.load(Ordering::Acquire) && disk_authority()
        });

        let recorder = Arc::new(ExecJobRecorder::new());
        let scoped_recorder = ScopedExecRecorder::default();
        let mut handlers = HandlerRegistry::new();
        recorder
            .register(&mut handlers)
            .map_err(|_| RuntimeError::JobStore)?;
        scoped_recorder
            .register(&mut handlers)
            .map_err(|_| RuntimeError::JobStore)?;
        let mode = job_store_mode(&config.profile)?;
        let (jobs, recovery) =
            JobRuntime::open(&config.profile, mode, config.runtime.clone(), handlers)
                .map_err(|_| RuntimeError::JobStore)?;
        let jobs = Arc::new(jobs.with_activity_filter(activity_filter));
        health.jobs_open.store(true, Ordering::Release);

        let roots = Arc::new(ApprovedRoots::new());
        for (alias, folder) in &roots_config {
            if roots.add_root(alias, folder).is_err() {
                jobs.shutdown_with_grace(Duration::from_millis(config.runtime.shutdown_grace_ms));
                return Err(RuntimeError::ApprovedRoot);
            }
        }

        let exec = match ExecManager::from_shared_profile_lease(
            Arc::clone(&roots),
            Arc::clone(&lease),
            config.exec.clone(),
        ) {
            Ok(exec) => {
                let log_sink = log.clone();
                Arc::new(
                    exec.with_jobs(Arc::clone(&jobs), Arc::clone(&recorder))
                        .with_owner_authority(Arc::clone(&core_authority))
                        .with_event_log(Arc::new(move |event, detail| {
                            log_sink.event(event, detail);
                        })),
                )
            }
            Err(_) => {
                jobs.shutdown_with_grace(Duration::from_millis(config.runtime.shutdown_grace_ms));
                return Err(RuntimeError::Exec);
            }
        };
        health.exec_ready.store(true, Ordering::Release);

        let backend = NativeCoreBackend::new(Arc::clone(&roots))
            .with_owner_authority(Arc::clone(&core_authority))
            .with_jobs(Arc::clone(&jobs))
            .with_exec(Arc::clone(&exec));

        let server_config = match McpServerConfig::new(
            tokens.core(),
            tokens.desktop(),
            tokens.gemini(),
            SERVER_VERSION,
        ) {
            Ok(server_config) => server_config,
            Err(_) => {
                cleanup_failed_start(
                    &health,
                    exec,
                    backend,
                    jobs,
                    lease,
                    config.runtime.shutdown_grace_ms,
                );
                return Err(RuntimeError::RouteTokens);
            }
        };
        let mut server = McpServer::new(
            server_config,
            move || LiveContext { capabilities },
            backend.clone(),
        )
        .with_owner_observations(log.observations().clone())
        .with_core_guard(core_authority);
        // Gemini uses its own root-scoped backend and the very same grant
        // on raw admission and OAuth issuance, never generic ChatGPT patch.
        server = gemini_files.configure_server(server, capabilities);
        let gemini_command = gateway_grant
            .clone()
            .and_then(|grant| {
                gemini_command::GeminiCommandService::new(
                    &settings,
                    gemini_host,
                    grant,
                    Arc::clone(&lease),
                    Arc::clone(&jobs),
                    scoped_recorder,
                )
            })
            .map(Arc::new);
        if let Some(command) = gemini_command.as_ref() {
            server = server.with_gemini_command_backend(command.clone());
        }
        if let Some(desktop) = config.desktop_backend.clone() {
            let owner = settings.live_desktop_authority(&config.profile, config.capabilities);
            server = server.with_desktop_backend(SharedDesktopBackend {
                backend: desktop,
                authority: Arc::clone(&owner),
            });
            let initial = settings.gemini_desktop_grant(gemini_host);
            if (initial.screen
                || initial.control
                || initial.clipboard_read
                || initial.clipboard_write)
                && let Some(grant) = gateway_grant.clone()
            {
                // The authenticated gateway additionally checks its opaque
                // OAuth authority. This host callback is never a raw loopback
                // or generic ChatGPT grant: both the original Gemini pairing
                // and the local Desktop owner epoch must remain current.
                let authority: comgu_mcp_server::DesktopOwnerAuthority = Arc::new(move || {
                    if grant.is_current() {
                        owner().intersection(initial)
                    } else {
                        EffectiveCapabilities::default()
                    }
                });
                server = server.with_gemini_desktop_authority(initial, authority);
            }
        }
        // A saved Cloudflared port must not even bind without a fresh
        // native generation receipt. A previous unconfirmed child could
        // otherwise resurrect an old public URL against the same tokens.
        // Manual-only mode retains the explicit stable local port.
        let enablement = connections.effective_enablement();
        let cloudflared_selection = config
            .cloudflared_start_approval
            .and_then(|approval| approval.admit(&settings, &config.profile));
        if (!settings.cloudflared_configured()
            || (cloudflared_selection.is_some() && !enablement.openai_tunnel && !enablement.zrok2))
            && let Some(port) = settings.manual_origin_port()
            && let Some(guard) = settings.manual_origin_guard(&config.profile)
        {
            server = server
                .with_shared_origin(port)
                .with_shared_origin_guard(guard);
        }
        let mcp = match server.start() {
            Ok(server) => server,
            Err(_) => {
                cleanup_failed_start(
                    &health,
                    exec,
                    backend,
                    jobs,
                    lease,
                    config.runtime.shutdown_grace_ms,
                );
                return Err(RuntimeError::McpServer);
            }
        };
        health.mcp_running.store(true, Ordering::Release);
        // The explicit owner lane is mutually exclusive with an already
        // configured Gemini gateway or the legacy zrok mock lifecycle.
        #[cfg(any(target_os = "linux", windows))]
        let hosted_grant = gateway_grant.clone();
        let mut connections = ConnectionManager::start_owned(
            connections,
            gateway_grant,
            &config.profile,
            &mcp,
            &log,
            &lease,
            &roots_config,
        );
        #[cfg(any(target_os = "linux", windows))]
        if !enablement.gemini_gateway
            && !enablement.zrok2
            && let Some(grant) = hosted_grant
            && let Ok(target) = comgu_tunnel::LoopbackTarget::parse(mcp.gemini_url())
        {
            connections.install_hosted_tailscale(
                &config.profile,
                &lease,
                grant.clone(),
                &settings,
                &roots_config,
                gemini_host,
                target.clone(),
                mcp.authenticated_gemini_desktop(),
            );
            connections.install_hosted_zrok(
                &config.profile,
                &lease,
                grant,
                &settings,
                &roots_config,
                capabilities,
                target,
                mcp.authenticated_gemini_desktop(),
            );
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        let _ = (&mut connections, enablement);
        // Owner-managed manual mode has no helper. An explicitly selected
        // Cloudflared Quick Tunnel starts only after its exact filtered
        // listener binds, before reporting provider readiness. No automatic
        // replacement of another already configured Core public provider.
        let (cloudflared, cloudflared_idle) = if let Some(selection) = cloudflared_selection {
            let outcome = (|| {
                if enablement.openai_tunnel || enablement.zrok2 {
                    return None;
                }
                let binary = settings.cloudflared_binary(&config.profile)?;
                if Path::new(binary.path()) != selection.path() {
                    return None;
                }
                let origin = mcp.shared_origin_access()?;
                let (core_url, desktop_url) = origin.local_urls()?;
                let core = comgu_tunnel::LoopbackTarget::parse(&core_url).ok()?;
                let desktop = desktop_url
                    .as_deref()
                    .map(comgu_tunnel::LoopbackTarget::parse)
                    .transpose()
                    .ok()?;
                let plan = comgu_tunnel::plan_cloudflared_tunnel(binary, &core);
                let guard = Arc::clone(&health);
                let result = comgu_tunnel::CloudflaredWorker::start(
                    plan,
                    desktop,
                    Arc::new(move || {
                        !guard.shutting_down.load(Ordering::Acquire) && origin.is_current()
                    }),
                );
                // Retain the no-write/no-delete leaf and parent guards
                // through the real CreateProcess/child spawn boundary.
                drop(selection);
                Some(result)
            })();
            match outcome {
                Some(Ok(worker)) => {
                    log.event("cloudflared_state", "state=starting");
                    (Some(worker), Some(CloudflaredState::Stopped))
                }
                Some(Err(comgu_tunnel::CloudflaredError::CleanupUnconfirmed)) => {
                    log.event("cloudflared_state", "state=cleanup_unconfirmed");
                    (None, Some(CloudflaredState::CleanupUnconfirmed))
                }
                _ => {
                    log.event(
                        "cloudflared_state",
                        "state=unavailable reason=configuration_or_origin_refused",
                    );
                    (None, Some(CloudflaredState::Unavailable))
                }
            }
        } else if settings.cloudflared_configured() {
            log.event(
                "cloudflared_state",
                "state=stopped reason=fresh_native_owner_approval_required",
            );
            (None, Some(CloudflaredState::Stopped))
        } else {
            (None, None)
        };
        log.event(
            "core_started",
            &format!(
                "mcp_port={} roots={} recovered_interrupted={} recovered_requeued={} recovered_cancelled={}",
                mcp.port(),
                roots_config.len(),
                recovery.interrupted.len(),
                recovery.requeued.len(),
                recovery.cancelled.len()
            ),
        );
        Ok(Self {
            profile: config.profile,
            lease: Some(lease),
            jobs: Some(jobs),
            exec: Some(exec),
            gemini_command,
            backend: Some(backend),
            mcp: Some(mcp),
            connections,
            cloudflared,
            cloudflared_idle,
            control_token,
            tokens,
            capabilities,
            settings: runtime_settings,
            health,
            log,
            shutdown_grace_ms: config.runtime.shutdown_grace_ms,
        })
    }

    pub fn profile(&self) -> &Path {
        &self.profile
    }

    pub fn health(&self) -> RuntimeHealth {
        self.health.snapshot()
    }

    pub fn mcp_port(&self) -> Option<u16> {
        self.mcp.as_ref().map(RunningServer::port)
    }

    pub fn core_url(&self) -> Option<&str> {
        self.mcp.as_ref().map(RunningServer::core_url)
    }

    pub fn desktop_url(&self) -> Option<&str> {
        self.mcp.as_ref().map(RunningServer::desktop_url)
    }

    /// Trusted in-process owner access to the explicitly enabled local
    /// filtered route. No local control or MCP wire returns these tokens.
    pub fn manual_origin_access(&self) -> Option<comgu_mcp_server::SharedOriginAccess> {
        self.mcp.as_ref()?.shared_origin_access()
    }

    /// Trusted local owner handle, not a serialized control/API channel.
    pub fn cloudflared_access(&self) -> Option<CloudflaredAccess> {
        Some(CloudflaredAccess {
            worker: self
                .cloudflared
                .as_ref()
                .map(comgu_tunnel::CloudflaredWorker::handle),
            idle: self.cloudflared_idle?,
        })
    }

    pub fn gemini_url(&self) -> Option<&str> {
        self.mcp.as_ref().map(RunningServer::gemini_url)
    }

    pub fn route_tokens(&self) -> &RouteTokens {
        &self.tokens
    }

    pub fn control_token_valid(&self) -> bool {
        self.control_token.challenge().is_ok()
    }

    pub fn capabilities(&self) -> EffectiveCapabilities {
        self.capabilities
    }

    pub fn log(&self) -> &BoundedLog {
        &self.log
    }

    /// Current state of the four connection components (Tailscale, zrok2,
    /// OpenAI tunnel and the Gemini gateway).
    pub fn connections(&self) -> ConnectionsState {
        self.connections.state()
    }

    /// Cheap cloneable reader for the live connection state.
    pub fn connections_handle(&self) -> ConnectionsHandle {
        self.connections.handle()
    }

    /// Trusted in-process owner only. Never exported through the local-control
    /// token wire or the remote MCP tool registry.
    #[cfg(any(target_os = "linux", windows))]
    pub fn hosted_tailscale_owner(&self) -> Option<HostedTailscaleOwner> {
        self.connections.hosted_tailscale_owner()
    }

    pub fn hosted_zrok_owner(&self) -> Option<HostedZrokOwner> {
        self.connections.hosted_zrok_owner()
    }

    /// The running Gemini gateway, when configured and started.
    pub fn gateway(&self) -> Option<&RunningGateway> {
        self.connections.gateway()
    }

    /// Loopback port of the running Gemini gateway, when configured.
    pub fn gateway_port(&self) -> Option<u16> {
        self.connections.gateway_port()
    }

    pub fn dispatch(&self) -> RuntimeDispatch {
        RuntimeDispatch::new(
            self.profile.clone(),
            Arc::clone(&self.health),
            self.connections.handle(),
            self.capabilities,
            self.mcp.as_ref().map(RunningServer::projection_handle),
            Arc::clone(&self.settings),
        )
        .with_activity_outputs(self.jobs.as_ref().map(|j| j.activity_outputs()))
    }

    /// Serve authenticated local-control requests on an already bound private
    /// Unix socket until a `shutdown` request stops the loop.
    #[cfg(unix)]
    pub fn serve_control_unix(&self, listener: &std::os::unix::net::UnixListener) -> bool {
        let Ok(challenge) = self.control_token.challenge() else {
            return false;
        };
        comgu_local_control::host::ControlHost::new(&challenge, self.dispatch())
            .serve_unix(listener)
    }

    /// Stop the connection layer, the MCP listener, the process manager, the
    /// job runtime and release the profile lease, in that order. Every step
    /// is bounded by the configured shutdown grace, the adapter timeouts and
    /// the listener/terminal shutdown waits.
    pub fn shutdown(mut self) -> ShutdownReport {
        self.shutdown_inner()
    }

    fn shutdown_inner(&mut self) -> ShutdownReport {
        let started = Instant::now();
        let mut steps = Vec::new();
        self.health.shutting_down.store(true, Ordering::Release);

        if let Some(mut worker) = self.cloudflared.take() {
            if worker.stop() {
                steps.push(ShutdownStep::CloudflaredStopped);
                self.log.event("shutdown_step", "cloudflared_stopped");
            } else {
                steps.push(ShutdownStep::CloudflaredCleanupUnconfirmed);
                self.log
                    .event("shutdown_step", "cloudflared_cleanup_unconfirmed");
            }
        } else if self.cloudflared_idle == Some(CloudflaredState::CleanupUnconfirmed) {
            // The child may have been started even if worker construction
            // failed. Preserve the actual unconfirmed cleanup and never
            // report a clean restart to the Desktop owner.
            steps.push(ShutdownStep::CloudflaredCleanupUnconfirmed);
            self.log
                .event("shutdown_step", "cloudflared_cleanup_unconfirmed");
        }
        steps.extend(self.connections.shutdown());

        if let Some(server) = self.mcp.take() {
            server.stop();
            self.health.mcp_running.store(false, Ordering::Release);
            steps.push(ShutdownStep::McpServerStopped);
            self.log.event("shutdown_step", "mcp_stopped");
        }

        if let Some(command) = self.gemini_command.take() {
            command.shutdown();
        }

        if let Some(exec) = self.exec.take() {
            exec.shutdown();
            self.health.exec_ready.store(false, Ordering::Release);
            steps.push(ShutdownStep::ExecStopped);
            self.log.event("shutdown_step", "exec_stopped");
        }

        // Drop the backend before the job runtime so no backend clone keeps
        // the exec manager (and its shared lease) alive.
        drop(self.backend.take());

        if let Some(jobs) = self.jobs.take() {
            jobs.shutdown_with_grace(Duration::from_millis(self.shutdown_grace_ms));
            self.health.jobs_open.store(false, Ordering::Release);
            steps.push(ShutdownStep::JobsStopped);
            self.log.event("shutdown_step", "jobs_stopped");
            drop(jobs);
        }

        drop(self.lease.take());
        self.health.lease_held.store(false, Ordering::Release);
        steps.push(ShutdownStep::LeaseReleased);
        self.log.event("shutdown_step", "lease_released");

        let elapsed = started.elapsed();
        self.log.event(
            "core_stopped",
            &format!("elapsed_ms={}", elapsed.as_millis()),
        );
        ShutdownReport { steps, elapsed }
    }
}

impl Drop for CoreRuntime {
    fn drop(&mut self) {
        if self.mcp.is_some()
            || self.cloudflared.is_some()
            || self.exec.is_some()
            || self.gemini_command.is_some()
            || self.backend.is_some()
            || self.jobs.is_some()
            || self.lease.is_some()
        {
            let _ = self.shutdown_inner();
        }
    }
}

fn cleanup_failed_start(
    health: &HealthState,
    exec: Arc<ExecManager>,
    backend: NativeCoreBackend,
    jobs: Arc<JobRuntime>,
    lease: Arc<ProfileLease>,
    grace_ms: u64,
) {
    health.shutting_down.store(true, Ordering::Release);
    exec.shutdown();
    health.exec_ready.store(false, Ordering::Release);
    drop(backend);
    drop(exec);
    jobs.shutdown_with_grace(Duration::from_millis(grace_ms));
    health.jobs_open.store(false, Ordering::Release);
    drop(jobs);
    drop(lease);
    health.lease_held.store(false, Ordering::Release);
}

fn validate_profile(profile: &Path) -> Result<(), RuntimeError> {
    if !profile.is_absolute() {
        return Err(RuntimeError::Profile);
    }
    let meta = fs::symlink_metadata(profile).map_err(|_| RuntimeError::Profile)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(RuntimeError::Profile);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 {
            return Err(RuntimeError::Profile);
        }
    }
    Ok(())
}

// Never use this key to authenticate or enable a provider. Reusing the
// existing opaque, non-Debug-plaintext wrapper limits it to containment tests.
fn saved_activity_key<R>(
    record: Option<&R>,
    resolved: Option<comgu_tunnel::OpenAiApiKey>,
    open_without_prompt: impl FnOnce(&R) -> Result<String, &'static str>,
) -> Result<Option<comgu_tunnel::OpenAiApiKey>, ()> {
    let Some(record) = record else {
        return Ok(None);
    };
    if let Some(key) = resolved {
        return Ok(Some(key));
    }
    let plaintext = open_without_prompt(record).map_err(|_| ())?;
    comgu_tunnel::OpenAiApiKey::new(&plaintext)
        .map(Some)
        .ok_or(())
}

fn activity_filter(
    settings: &Settings,
    connections: &ConnectionConfig,
    routes: &RouteTokens,
    control: &ControlToken,
    mut saved_keys: Vec<comgu_tunnel::OpenAiApiKey>,
) -> comgu_jobs::presentation::ActivityFilter {
    let mut literals = vec![
        control.as_str().to_owned(),
        routes.core().to_owned(),
        routes.desktop().to_owned(),
        routes.gemini().to_owned(),
    ];
    for secret in [
        settings.connection_settings.openai_tunnel.api_key.as_ref(),
        settings.connection_settings.zrok2.account_token.as_ref(),
        connections.zrok.as_ref().map(|z| &z.account_token),
        connections.zrok.as_ref().map(|z| &z.proof_response),
    ]
    .into_iter()
    .flatten()
    {
        if !secret.is_empty() {
            literals.push(secret.clone());
        }
    }
    saved_keys.extend(
        [
            connections.openai.as_ref(),
            connections.openai_desktop.as_ref(),
        ]
        .into_iter()
        .flatten()
        .map(|o| o.api_key.clone()),
    );
    comgu_jobs::presentation::ActivityFilter::new(move |text| {
        literals
            .iter()
            .any(|s| !s.is_empty() && text.contains(s.as_str()))
            || saved_keys.iter().any(|k| k.appears_in(text))
    })
}

fn load_control_token(profile: &Path) -> Result<ControlToken, RuntimeError> {
    match read_token(profile) {
        Ok(token) => Ok(token),
        Err(TokenError::Missing) => ensure_token(profile).map_err(|_| RuntimeError::ControlToken),
        Err(_) => Err(RuntimeError::ControlToken),
    }
}

fn job_store_mode(profile: &Path) -> Result<Mode, RuntimeError> {
    match fs::symlink_metadata(profile.join(JOB_STORE_FILE)) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => Ok(Mode::OpenExisting),
        Ok(_) => Err(RuntimeError::JobStore),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Mode::CreateNew),
        Err(_) => Err(RuntimeError::JobStore),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn inactive_protected_provider_does_not_hide_unrelated_activity_and_locked_fails_closed() {
        let record = "synthetic-credential";
        let key = super::saved_activity_key(Some(&record), None, |s| Ok((*s).into()))
            .unwrap()
            .unwrap();
        let filter =
            comgu_jobs::presentation::ActivityFilter::new(move |text| key.appears_in(text));
        assert_eq!(filter.display("cargo fmt"), "cargo fmt");
        assert_eq!(filter.display("echo synthetic-credential"), "[redacted]");
        // Already resolved credentials must not touch the vault a second time.
        let resolved = comgu_tunnel::OpenAiApiKey::new("active-key").unwrap();
        assert!(
            super::saved_activity_key(Some(&record), Some(resolved), |_| panic!(
                "unexpected lookup"
            ))
            .unwrap()
            .unwrap()
            .appears_in("active-key")
        );
        // Absent credentials also require no lookup; a real locked store with
        // protected credentials is different and returns an explicit refusal.
        assert!(
            super::saved_activity_key(None::<&()>, None, |_| panic!("unexpected lookup"))
                .unwrap()
                .is_none()
        );
        assert!(super::saved_activity_key(Some(&record), None, |_| Err("locked")).is_err());
        let blocked = comgu_jobs::presentation::ActivityFilter::credential_unavailable();
        assert!(blocked.capture_unavailable());
        assert_eq!(blocked.display("cargo fmt"), "[redacted]");
    }
    use super::*;

    #[test]
    fn health_requires_every_component_and_no_shutdown() {
        let healthy = RuntimeHealth {
            lease_held: true,
            jobs_open: true,
            exec_ready: true,
            mcp_running: true,
            shutting_down: false,
        };
        assert!(healthy.healthy());
        for broken in [
            RuntimeHealth {
                lease_held: false,
                ..healthy
            },
            RuntimeHealth {
                jobs_open: false,
                ..healthy
            },
            RuntimeHealth {
                exec_ready: false,
                ..healthy
            },
            RuntimeHealth {
                mcp_running: false,
                ..healthy
            },
            RuntimeHealth {
                shutting_down: true,
                ..healthy
            },
        ] {
            assert!(!broken.healthy(), "{broken:?}");
        }
    }

    #[test]
    fn shutdown_report_requires_the_exact_reverse_order() {
        let report = ShutdownReport {
            steps: vec![
                ShutdownStep::McpServerStopped,
                ShutdownStep::ExecStopped,
                ShutdownStep::JobsStopped,
                ShutdownStep::LeaseReleased,
            ],
            elapsed: Duration::from_millis(1),
        };
        assert!(report.completed());
        let reordered = ShutdownReport {
            steps: vec![
                ShutdownStep::ExecStopped,
                ShutdownStep::McpServerStopped,
                ShutdownStep::JobsStopped,
                ShutdownStep::LeaseReleased,
            ],
            ..report
        };
        assert!(!reordered.completed());
        let with_connections = ShutdownReport {
            steps: vec![
                ShutdownStep::OpenAiTunnelStopped,
                ShutdownStep::ZrokStopped,
                ShutdownStep::TailscaleStopped,
                ShutdownStep::GatewayStopped,
                ShutdownStep::McpServerStopped,
                ShutdownStep::ExecStopped,
                ShutdownStep::JobsStopped,
                ShutdownStep::LeaseReleased,
            ],
            elapsed: Duration::from_millis(1),
        };
        assert!(with_connections.completed());
        let partial = ShutdownReport {
            steps: vec![
                ShutdownStep::ZrokStopped,
                ShutdownStep::GatewayStopped,
                ShutdownStep::McpServerStopped,
                ShutdownStep::ExecStopped,
                ShutdownStep::JobsStopped,
                ShutdownStep::LeaseReleased,
            ],
            ..report
        };
        assert!(partial.completed());
        let wrong_order = ShutdownReport {
            steps: vec![
                ShutdownStep::GatewayStopped,
                ShutdownStep::OpenAiTunnelStopped,
                ShutdownStep::McpServerStopped,
                ShutdownStep::ExecStopped,
                ShutdownStep::JobsStopped,
                ShutdownStep::LeaseReleased,
            ],
            ..report
        };
        assert!(!wrong_order.completed());
        let duplicate = ShutdownReport {
            steps: vec![
                ShutdownStep::ZrokStopped,
                ShutdownStep::ZrokStopped,
                ShutdownStep::McpServerStopped,
                ShutdownStep::ExecStopped,
                ShutdownStep::JobsStopped,
                ShutdownStep::LeaseReleased,
            ],
            ..report
        };
        assert!(!duplicate.completed());
        let connection_after_core = ShutdownReport {
            steps: vec![
                ShutdownStep::McpServerStopped,
                ShutdownStep::ExecStopped,
                ShutdownStep::JobsStopped,
                ShutdownStep::LeaseReleased,
                ShutdownStep::GatewayStopped,
            ],
            ..report
        };
        assert!(!connection_after_core.completed());
    }
}
