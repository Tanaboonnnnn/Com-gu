//! Tunnel provider adapters owned by the Core runtime.
//!
//! Each provider starts from a validated configuration, records a fixed
//! state/reason in the shared [`ConnectionsState`] and stops cleanly in
//! reverse order. No provider logs a credential, route path, issuer host or
//! executable path.

use crate::connections::{
    ConnectionStatus, ConnectionsState, McpSurface, OpenAiConfig, OpenAiLane, TailscaleConfig,
    ZrokConfig, set_openai, set_openai_desktop, set_tailscale, set_zrok,
};
use crate::log::BoundedLog;
use comgu_mcp_server::RunningServer;
use comgu_tunnel::{
    LocalApiClient, LocalApiError, LocalListener, OpenAiHealth, OpenAiHealthClient,
    OpenAiLaunchPlan, OpenAiObservation, OpenAiProcess, OpenAiReport, OpenAiState, POLL_FRESH_MS,
    Refusal, RouteConflict, SurfaceLabel, TailscaleRoute, TailscaleStatus, ZrokApiClient,
    ZrokApiError, ZrokProof, ZrokProofError, backoff_ms, classify_openai_line, plan_openai_tunnel,
    verify_zrok_proof_loopback,
};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

/// Time the tunnel child must stay ready and alive before startup declares
/// success, so an immediate registration or auth failure is refused at
/// startup instead of racing the watcher.
const OPENAI_STARTUP_SETTLE_MS: u64 = 250;

// ------------------------------------------------------------- Tailscale

pub(crate) struct TailscaleProvider {
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
    retained_mapping: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl TailscaleProvider {
    pub(crate) fn start(
        config: TailscaleConfig,
        state: &Arc<Mutex<ConnectionsState>>,
        log: &BoundedLog,
        retained_mapping: Option<Arc<std::sync::atomic::AtomicBool>>,
    ) -> Self {
        let client = LocalApiClient::new(config.endpoint);
        let route = config.route;
        let listener = config.listener;
        let interval = Duration::from_millis(config.watch_interval_ms.max(1));
        let initial = observe_tailscale(&client, &route, listener, &retained_mapping);
        set_tailscale(state, initial);
        log.event(
            "tailscale_observed",
            &format!("state={} reason={}", initial.state.as_str(), initial.reason),
        );
        let (sender, receiver) = std::sync::mpsc::channel::<()>();
        let thread_state = Arc::clone(state);
        let thread_log = log.clone();
        let watched_mapping = retained_mapping.clone();
        let thread = std::thread::Builder::new()
            .name("comgu-tailscale-provider".to_owned())
            .spawn(move || {
                struct RetireObservation(Option<Arc<std::sync::atomic::AtomicBool>>);
                impl Drop for RetireObservation {
                    fn drop(&mut self) {
                        if let Some(mapping) = &self.0 {
                            mapping.store(false, std::sync::atomic::Ordering::Release);
                        }
                    }
                }
                let _retire = RetireObservation(watched_mapping.clone());
                loop {
                    match receiver.recv_timeout(interval) {
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                    let status = observe_tailscale(&client, &route, listener, &watched_mapping);
                    if set_tailscale(&thread_state, status) {
                        thread_log.event(
                            "tailscale_observed",
                            &format!("state={} reason={}", status.state.as_str(), status.reason),
                        );
                    }
                }
            })
            .ok();
        if thread.is_none() {
            let refused = ConnectionStatus::refused("tailscale observer could not start");
            retire_tailscale_mapping(&retained_mapping, false);
            set_tailscale(state, refused);
            log.event(
                "tailscale_observed",
                "state=refused reason=tailscale observer could not start",
            );
        }
        Self {
            stop: Some(sender),
            thread,
            retained_mapping,
        }
    }

    pub(crate) fn stop(mut self, state: &Arc<Mutex<ConnectionsState>>, log: &BoundedLog) {
        retire_tailscale_mapping(&self.retained_mapping, false);
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        set_tailscale(
            state,
            ConnectionStatus::stopped("tailscale provider stopped"),
        );
        log.event("connection_stopped", "tailscale");
    }
}

// No recovery of an already retired retained mapping in the same owner
// session. A fresh owned restore is required after observed loss.
fn retire_tailscale_mapping(retained: &Option<Arc<std::sync::atomic::AtomicBool>>, exact: bool) {
    if !exact && let Some(retained) = retained {
        retained.store(false, std::sync::atomic::Ordering::Release);
    }
}

fn exact_retained_tailscale_status(status: TailscaleStatus) -> bool {
    matches!(
        status,
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    )
}

fn observe_tailscale(
    client: &LocalApiClient,
    route: &TailscaleRoute,
    listener: LocalListener,
    retained: &Option<Arc<std::sync::atomic::AtomicBool>>,
) -> ConnectionStatus {
    let observation = client.classify(route, listener);
    // Dedicated-port foreground mappings can still appear as "running"
    // for ordinary observers; only the exact preflight typed state retains
    // previously admitted owner proof.
    retire_tailscale_mapping(
        retained,
        observation.is_ok_and(exact_retained_tailscale_status),
    );
    match observation {
        Ok(status) => tailscale_status(status),
        Err(error) => ConnectionStatus::refused(tailscale_error_reason(error)),
    }
}

fn tailscale_status(status: TailscaleStatus) -> ConnectionStatus {
    match status {
        TailscaleStatus::NeedsVerification { mapped: true, .. } => {
            ConnectionStatus::running("tailscale serve mapping matches")
        }
        TailscaleStatus::NeedsVerification { mapped: false, .. } => {
            ConnectionStatus::refused("tailscale serve mapping missing")
        }
        TailscaleStatus::NeedsExplicitReservation { .. } => {
            ConnectionStatus::refused("tailscale serve needs explicit reservation")
        }
        TailscaleStatus::WrongProvider => {
            ConnectionStatus::refused("tailscale route is not a tailscale issuer")
        }
        TailscaleStatus::InvalidLocalPort => {
            ConnectionStatus::refused("tailscale local port is invalid")
        }
        TailscaleStatus::Missing => ConnectionStatus::refused("tailscale node is missing"),
        TailscaleStatus::Offline => ConnectionStatus::refused("tailscale node is offline"),
        TailscaleStatus::Unknown => ConnectionStatus::refused("tailscale status is unknown"),
        TailscaleStatus::WrongHost => {
            ConnectionStatus::refused("tailscale node host does not match")
        }
        TailscaleStatus::LegacyLocalOnly => {
            ConnectionStatus::refused("tailscale legacy 443 route is local only")
        }
        TailscaleStatus::FunnelDisabled => {
            ConnectionStatus::refused("tailscale funnel is disabled")
        }
        TailscaleStatus::PortBusy => ConnectionStatus::refused("tailscale local port is busy"),
        TailscaleStatus::Conflict(conflict) => ConnectionStatus::refused(match conflict {
            RouteConflict::OtherHostOrDuplicate => {
                "tailscale serve conflict: other host or duplicate"
            }
            RouteConflict::ForegroundShared443 => "tailscale serve conflict: foreground shared 443",
            RouteConflict::Private => "tailscale serve conflict: private mapping",
            RouteConflict::Incompatible => "tailscale serve conflict: incompatible mapping",
            RouteConflict::LocalPortReserved => "tailscale serve conflict: local port reserved",
            RouteConflict::Namespace => "tailscale serve conflict: namespace",
            RouteConflict::PartialNamespace => "tailscale serve conflict: partial namespace",
            RouteConflict::AmbiguousMount => "tailscale serve conflict: ambiguous mount",
            RouteConflict::RootFallback => "tailscale serve conflict: root fallback",
        }),
    }
}

fn tailscale_error_reason(error: LocalApiError) -> &'static str {
    match error {
        LocalApiError::InvalidEndpoint => "tailscale localapi endpoint refused",
        LocalApiError::Unavailable => "tailscale localapi unavailable",
        LocalApiError::Malformed => "tailscale localapi response malformed",
        LocalApiError::TooLarge => "tailscale localapi response too large",
        LocalApiError::HttpStatus(_) => "tailscale localapi status refused",
        LocalApiError::ServeParse(_) => "tailscale serve config malformed",
    }
}

// ------------------------------------------------------------------ zrok2

pub(crate) struct ZrokProvider {
    client: ZrokApiClient,
    share_token: String,
    reserved_name: String,
}

impl ZrokProvider {
    pub(crate) fn start(
        config: ZrokConfig,
        server: &RunningServer,
        state: &Arc<Mutex<ConnectionsState>>,
        log: &BoundedLog,
    ) -> Option<Self> {
        let Some(target) = config.surface.target(server) else {
            update_zrok(
                state,
                ConnectionStatus::refused(if config.surface == McpSurface::Gemini {
                    "zrok raw gemini requires oauth gateway"
                } else {
                    "zrok loopback target refused"
                }),
                log,
            );
            return None;
        };
        let client = match ZrokApiClient::new(&config.api_base_url, &config.account_token) {
            Ok(client) => client,
            Err(_) => {
                update_zrok(
                    state,
                    ConnectionStatus::refused("zrok api configuration refused"),
                    log,
                );
                return None;
            }
        };
        let reservation = match client.reserve(&config.reserved_name) {
            Ok(reservation) => reservation,
            Err(error) => {
                update_zrok(
                    state,
                    ConnectionStatus::refused(zrok_api_reason(error)),
                    log,
                );
                return None;
            }
        };
        let share = match client.share(&config.reserved_name, &target) {
            Ok(share) => share,
            Err(error) => {
                if client.release(&config.reserved_name).is_err() {
                    note_zrok_cleanup_failure(state, log, "zrok reservation release unconfirmed");
                } else {
                    update_zrok(
                        state,
                        ConnectionStatus::refused(zrok_api_reason(error)),
                        log,
                    );
                }
                return None;
            }
        };
        let proof = match ZrokProof::new(
            reservation.origin(),
            &config.proof_path,
            &config.proof_response,
        ) {
            Ok(proof) => proof,
            Err(_) => {
                if let Err(reason) =
                    cleanup_zrok_share(&client, share.token(), &config.reserved_name)
                {
                    note_zrok_cleanup_failure(state, log, reason);
                } else {
                    update_zrok(state, ConnectionStatus::refused("zrok proof refused"), log);
                }
                return None;
            }
        };
        if let Err(error) = verify_zrok_proof_loopback(&config.proof_base_url, &proof) {
            if let Err(reason) = cleanup_zrok_share(&client, share.token(), &config.reserved_name) {
                note_zrok_cleanup_failure(state, log, reason);
            } else {
                update_zrok(
                    state,
                    ConnectionStatus::refused(zrok_proof_reason(error)),
                    log,
                );
            }
            return None;
        }
        update_zrok(
            state,
            ConnectionStatus::running("zrok loopback proof matched; public route unverified"),
            log,
        );
        Some(Self {
            client,
            share_token: share.token().to_owned(),
            reserved_name: config.reserved_name,
        })
    }

    pub(crate) fn stop(self, state: &Arc<Mutex<ConnectionsState>>, log: &BoundedLog) -> bool {
        if let Err(reason) =
            cleanup_zrok_share(&self.client, &self.share_token, &self.reserved_name)
        {
            note_zrok_cleanup_failure(state, log, reason);
            false
        } else {
            update_zrok(state, ConnectionStatus::stopped("zrok route stopped"), log);
            log.event("connection_stopped", "zrok");
            true
        }
    }
}

fn cleanup_zrok_share(client: &ZrokApiClient, token: &str, name: &str) -> Result<(), &'static str> {
    // Only release the reservation after the owned share has definitely
    // stopped. A failed/ambiguous stop is not permission to free its name.
    client
        .stop(token)
        .map_err(|_| "zrok share stop unconfirmed")?;
    client
        .release(name)
        .map_err(|_| "zrok reservation release unconfirmed")?;
    Ok(())
}

pub(crate) fn zrok_cleanup_unconfirmed(status: ConnectionStatus) -> bool {
    status == ConnectionStatus::refused("zrok share stop unconfirmed")
        || status == ConnectionStatus::refused("zrok reservation release unconfirmed")
}

fn note_zrok_cleanup_failure(
    state: &Arc<Mutex<ConnectionsState>>,
    log: &BoundedLog,
    reason: &'static str,
) {
    update_zrok(state, ConnectionStatus::refused(reason), log);
    log.event("connection_cleanup_unconfirmed", "zrok");
}

fn update_zrok(state: &Arc<Mutex<ConnectionsState>>, status: ConnectionStatus, log: &BoundedLog) {
    if set_zrok(state, status) {
        log.event(
            "zrok_state",
            &format!("state={} reason={}", status.state.as_str(), status.reason),
        );
    }
}

fn zrok_api_reason(error: ZrokApiError) -> &'static str {
    match error {
        ZrokApiError::InvalidEndpoint => "zrok api endpoint refused",
        ZrokApiError::InvalidToken => "zrok account token refused",
        ZrokApiError::InvalidName => "zrok reserved name refused",
        ZrokApiError::InvalidTarget => "zrok loopback target refused",
        ZrokApiError::Unauthorized => "zrok api unauthorized",
        ZrokApiError::Conflict => "zrok reservation conflict",
        ZrokApiError::NotFound => "zrok reservation not found",
        ZrokApiError::HttpStatus(_) => "zrok api status refused",
        ZrokApiError::Malformed => "zrok api response malformed",
        ZrokApiError::Unavailable => "zrok api unavailable",
        ZrokApiError::OriginMismatch => "zrok origin mismatch",
    }
}

fn zrok_proof_reason(error: ZrokProofError) -> &'static str {
    match error {
        ZrokProofError::Invalid => "zrok proof invalid",
        ZrokProofError::Unreachable => "zrok proof unreachable",
        ZrokProofError::Access => "zrok proof access refused",
        ZrokProofError::Interstitial => "zrok proof interstitial",
        ZrokProofError::WrongTarget => "zrok proof wrong target",
    }
}

// ---------------------------------------------------------------- OpenAI

pub(crate) struct OpenAiProvider {
    lane: OpenAiLane,
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

struct ChildGuard {
    process: Option<OpenAiProcess>,
    _helper_lease: crate::provider_bundle::ProviderLease,
}

impl ChildGuard {
    fn process(&mut self) -> Option<&mut OpenAiProcess> {
        self.process.as_mut()
    }

    fn stop(&mut self) {
        if let Some(mut process) = self.process.take() {
            let _ = process.stop();
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.stop();
    }
}

impl OpenAiProvider {
    pub(crate) fn start(
        lane: OpenAiLane,
        config: OpenAiConfig,
        profile: &Path,
        server: &RunningServer,
        state: &Arc<Mutex<ConnectionsState>>,
        log: &BoundedLog,
        launch_scope: crate::provider_bundle::LaunchScope,
    ) -> Option<Self> {
        let Some(target) = lane.target(config.surface, server) else {
            update_openai(
                lane,
                state,
                ConnectionStatus::refused(if config.surface == McpSurface::Gemini {
                    "openai raw gemini requires oauth gateway"
                } else {
                    "openai loopback target refused"
                }),
                log,
            );
            return None;
        };
        let health_file = profile.join(lane.health_file());
        let health_file_text = health_file.to_string_lossy().into_owned();
        let label = match config.surface {
            McpSurface::Core => SurfaceLabel::Core,
            McpSurface::Desktop => SurfaceLabel::Desktop,
            McpSurface::Gemini => SurfaceLabel::Gemini,
        };
        let plan = match plan_openai_tunnel(
            config.binary,
            config.tunnel_id,
            config.api_key,
            target,
            &config.discovery_headers,
            &health_file_text,
            label,
        ) {
            Ok(plan) => plan,
            Err(refusal) => {
                update_openai(
                    lane,
                    state,
                    ConnectionStatus::refused(openai_refusal_reason(refusal)),
                    log,
                );
                return None;
            }
        };
        let start_timeout = Duration::from_millis(config.startup_timeout_ms.max(1));
        let (guard, client) = match start_openai_child(
            &launch_scope,
            &plan,
            &config.extra_env,
            start_timeout,
            None,
        ) {
            Ok(pair) => pair,
            Err(reason) => {
                update_openai(lane, state, ConnectionStatus::refused(reason), log);
                return None;
            }
        };
        update_openai(lane, state, AWAITING_OPENAI_POLL, log);
        let (sender, receiver) = std::sync::mpsc::channel::<()>();
        let interval = Duration::from_millis(config.watch_interval_ms.max(1));
        let health = OpenAiHealth::new(now_ms());
        let thread_state = Arc::clone(state);
        let thread_log = log.clone();
        let error_state = Arc::clone(state);
        let error_log = log.clone();
        let thread_health_file = health_file.clone();
        let spawned = std::thread::Builder::new()
            .name(
                match lane {
                    OpenAiLane::Core => "comgu-openai-tunnel",
                    OpenAiLane::Desktop => "comgu-openai-desktop-tunnel",
                }
                .to_owned(),
            )
            .spawn(move || {
                watch_openai(
                    lane,
                    guard,
                    client,
                    health,
                    plan,
                    config.extra_env,
                    start_timeout,
                    receiver,
                    interval,
                    thread_state,
                    thread_log,
                    thread_health_file,
                    launch_scope,
                );
            });
        match spawned {
            Ok(thread) => Some(Self {
                lane,
                stop: Some(sender),
                thread: Some(thread),
            }),
            Err(_) => {
                let _ = std::fs::remove_file(&health_file);
                update_openai(
                    lane,
                    &error_state,
                    ConnectionStatus::refused("openai tunnel watcher could not start"),
                    &error_log,
                );
                None
            }
        }
    }

    pub(crate) fn stop(mut self, state: &Arc<Mutex<ConnectionsState>>, log: &BoundedLog) {
        let lane = self.lane;
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        update_openai(
            lane,
            state,
            ConnectionStatus::stopped("openai tunnel stopped"),
            log,
        );
        log.event(
            "connection_stopped",
            match lane {
                OpenAiLane::Core => "openai",
                OpenAiLane::Desktop => "openai_desktop",
            },
        );
    }
}

fn drain_openai_lines(guard: &mut ChildGuard, health: &mut OpenAiHealth) -> bool {
    let mut auth_failed = false;
    if let Some(process) = guard.process() {
        for line in process.drain_lines() {
            let event = classify_openai_line(&line);
            if let Some(report) = health.note_line(&event, now_ms())
                && report.state == OpenAiState::AuthFailed
            {
                auth_failed = true;
            }
        }
    }
    auth_failed
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExitEvidence {
    PipesClosed,
    AuthFailed,
    Unknown,
}

/// Bounded exit reconciliation. A timeout (including inherited live pipes)
/// isn't EOF; do not launch a replacement while its predecessor is ambiguous.
fn exit_evidence(guard: &mut ChildGuard, health: &mut OpenAiHealth) -> ExitEvidence {
    let Some(process) = guard.process() else {
        return ExitEvidence::Unknown;
    };
    // Pipe readers may complete asynchronously after the process handle
    // becomes signalled (notably on Windows under concurrent CI load).
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        match process.next_exit_line(deadline.saturating_duration_since(Instant::now())) {
            Ok(line) => {
                if health
                    .note_line(&classify_openai_line(&line), now_ms())
                    .is_some_and(|report| report.state == OpenAiState::AuthFailed)
                {
                    return ExitEvidence::AuthFailed;
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                return if process.output_closed_cleanly() {
                    ExitEvidence::PipesClosed
                } else {
                    ExitEvidence::Unknown
                };
            }
            Err(RecvTimeoutError::Timeout) => return ExitEvidence::Unknown,
        }
    }
    ExitEvidence::Unknown
}

fn start_openai_child(
    scope: &crate::provider_bundle::LaunchScope,
    plan: &OpenAiLaunchPlan,
    extra_env: &[(String, String)],
    timeout: Duration,
    stop: Option<&Receiver<()>>,
) -> Result<(ChildGuard, OpenAiHealthClient), &'static str> {
    if let Some(stop) = stop
        && !matches!(stop.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty))
    {
        return Err("openai tunnel reconnect cancelled");
    }
    let program = Path::new(plan.program());
    let helper_lease = crate::provider_bundle::for_launch(&scope.profile, program)?;
    scope.immediately_before_spawn(program, || {
        stop.is_some_and(|s| !matches!(s.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)))
    })?;
    let process = OpenAiProcess::spawn_with_env(plan, extra_env)
        .map_err(|_| "openai tunnel client could not start")?;
    let mut guard = ChildGuard {
        process: Some(process),
        _helper_lease: helper_lease,
    };
    let deadline = Instant::now() + timeout;
    let settle = Duration::from_millis(OPENAI_STARTUP_SETTLE_MS);
    let mut ready_since: Option<Instant> = None;
    let mut health = OpenAiHealth::new(now_ms());
    let reason = loop {
        if drain_openai_lines(&mut guard, &mut health) {
            break "openai tunnel auth failed";
        }
        match guard.process().and_then(|p| p.try_wait().ok()) {
            Some(None) => {}
            Some(Some(_)) => {
                break if exit_evidence(&mut guard, &mut health) == ExitEvidence::AuthFailed {
                    "openai tunnel auth failed"
                } else {
                    "openai tunnel client did not become ready"
                };
            }
            None => break "openai tunnel child state unavailable",
        }
        if let Ok(client) = OpenAiHealthClient::from_url_file(plan.health_url_file())
            && client.readyz()
        {
            let since = *ready_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= settle {
                if let Some(stop) = stop
                    && !matches!(stop.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty))
                {
                    break "openai tunnel reconnect cancelled";
                }
                return Ok((guard, client));
            }
        } else {
            ready_since = None;
        }
        if Instant::now() >= deadline {
            break "openai tunnel client did not become ready";
        }
        let wait = Duration::from_millis(10);
        if let Some(stop) = stop {
            if !matches!(stop.recv_timeout(wait), Err(RecvTimeoutError::Timeout)) {
                break "openai tunnel reconnect cancelled";
            }
        } else {
            std::thread::sleep(wait);
        }
    };
    guard.stop();
    let _ = std::fs::remove_file(plan.health_url_file());
    Err(reason)
}

#[allow(clippy::too_many_arguments)]
fn reconcile_openai_exit(
    lane: OpenAiLane,
    guard: &mut ChildGuard,
    health_client: &OpenAiHealthClient,
    health: &mut OpenAiHealth,
    exit: std::process::ExitStatus,
    state: &Arc<Mutex<ConnectionsState>>,
    log: &BoundedLog,
    retry_available: bool,
) -> bool {
    let evidence = exit_evidence(guard, health);
    let reason = if evidence == ExitEvidence::AuthFailed {
        "openai tunnel auth failed"
    } else if !retry_available || !exit.success() {
        "openai tunnel client exited"
    } else if evidence != ExitEvidence::PipesClosed {
        "openai tunnel exit pipes unconfirmed"
    } else if !health_client.endpoint_closed() {
        "openai tunnel exit health socket unconfirmed"
    } else {
        return true;
    };
    update_openai(lane, state, ConnectionStatus::refused(reason), log);
    false
}

// A true result is permission to retry the original explicit configuration,
// not permission to re-run an MCP tool or to change its route/credentials.
#[allow(clippy::too_many_arguments)]
fn watch_openai_generation(
    lane: OpenAiLane,
    guard: &mut ChildGuard,
    health_client: &OpenAiHealthClient,
    health: &mut OpenAiHealth,
    stop: &Receiver<()>,
    interval: Duration,
    state: &Arc<Mutex<ConnectionsState>>,
    log: &BoundedLog,
    retry_available: bool,
    generation_floor_ms: i64,
) -> bool {
    let mut evidence = OpenAiConnectionEvidence {
        refused_through_ms: generation_floor_ms,
        ..Default::default()
    };
    loop {
        if drain_openai_lines(guard, health) {
            update_openai(
                lane,
                state,
                ConnectionStatus::refused("openai tunnel auth failed"),
                log,
            );
            return false;
        }
        match guard.process().and_then(|p| p.try_wait().ok()) {
            Some(None) => {}
            Some(Some(exit)) => {
                return reconcile_openai_exit(
                    lane,
                    guard,
                    health_client,
                    health,
                    exit,
                    state,
                    log,
                    retry_available,
                );
            }
            None => {
                update_openai(
                    lane,
                    state,
                    ConnectionStatus::refused("openai tunnel child state unavailable"),
                    log,
                );
                return false;
            }
        }
        match health_client.observe(health, now_ms()) {
            OpenAiObservation::Restart { .. } => {
                // /readyz can disappear just before the OS observes process
                // exit. Give that state a bounded reconciliation window, not
                // permission to start alongside an unresponsive child.
                let deadline = Instant::now() + Duration::from_millis(250);
                loop {
                    match guard.process().and_then(|p| p.try_wait().ok()) {
                        Some(Some(exit)) => {
                            return reconcile_openai_exit(
                                lane,
                                guard,
                                health_client,
                                health,
                                exit,
                                state,
                                log,
                                retry_available,
                            );
                        }
                        None => break,
                        Some(None) => {}
                    }
                    if Instant::now() >= deadline {
                        break;
                    }
                    if !matches!(
                        stop.recv_timeout(Duration::from_millis(10)),
                        Err(RecvTimeoutError::Timeout)
                    ) {
                        return false;
                    }
                }
                // A still-running but unresponsive child may have descendants;
                // stop it but refuse automatic replacement on uncertain evidence.
                update_openai(
                    lane,
                    state,
                    ConnectionStatus::refused("openai tunnel stopped responding"),
                    log,
                );
                return false;
            }
            OpenAiObservation::Report(report) => {
                let status = evidence.status(&report, now_ms());
                if lane == OpenAiLane::Core
                    && status.state == crate::ConnectionState::Running
                    && let Some(at) = report.handshake_at.and_then(|v| u64::try_from(v).ok())
                {
                    log.observations().observe_core_handshake(at);
                }
                update_openai(lane, state, status, log);
            }
        }
        if !matches!(stop.recv_timeout(interval), Err(RecvTimeoutError::Timeout)) {
            return false;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn watch_openai(
    lane: OpenAiLane,
    mut guard: ChildGuard,
    mut health_client: OpenAiHealthClient,
    mut health: OpenAiHealth,
    plan: OpenAiLaunchPlan,
    extra_env: Vec<(String, String)>,
    start_timeout: Duration,
    stop: Receiver<()>,
    interval: Duration,
    state: Arc<Mutex<ConnectionsState>>,
    log: BoundedLog,
    health_file: PathBuf,
    launch_scope: crate::provider_bundle::LaunchScope,
) {
    let mut generation_floor = 0;
    let mut retry_available = true;
    loop {
        let retry = watch_openai_generation(
            lane,
            &mut guard,
            &health_client,
            &mut health,
            &stop,
            interval,
            &state,
            &log,
            retry_available,
            generation_floor,
        );
        guard.stop();
        match std::fs::remove_file(&health_file) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                update_openai(
                    lane,
                    &state,
                    ConnectionStatus::refused("openai tunnel health cleanup failed"),
                    &log,
                );
                break;
            }
        }
        if !retry {
            break;
        }
        retry_available = false;
        update_openai(
            lane,
            &state,
            ConnectionStatus::refused("openai tunnel reconnect pending"),
            &log,
        );
        if !matches!(
            stop.recv_timeout(Duration::from_millis(backoff_ms(1))),
            Err(RecvTimeoutError::Timeout)
        ) {
            break;
        }
        generation_floor = now_ms();
        match start_openai_child(&launch_scope, &plan, &extra_env, start_timeout, Some(&stop)) {
            Ok((child, client)) => {
                guard = child;
                health_client = client;
                health = OpenAiHealth::new(generation_floor);
                update_openai(lane, &state, AWAITING_OPENAI_POLL, &log);
            }
            Err(reason) => {
                update_openai(lane, &state, ConnectionStatus::refused(reason), &log);
                break;
            }
        }
    }
}

fn update_openai(
    lane: OpenAiLane,
    state: &Arc<Mutex<ConnectionsState>>,
    status: ConnectionStatus,
    log: &BoundedLog,
) {
    let changed = match lane {
        OpenAiLane::Core => set_openai(state, status),
        OpenAiLane::Desktop => set_openai_desktop(state, status),
    };
    if changed {
        log.event(
            lane.event(),
            &format!("state={} reason={}", status.state.as_str(), status.reason),
        );
    }
}

// The private IPC vocabulary does not have "connecting". Refuse the claim
// of connectivity (not the child process) until there is positive evidence.
const AWAITING_OPENAI_POLL: ConnectionStatus =
    ConnectionStatus::refused("awaiting verified openai control-plane poll");

struct OpenAiConnectionEvidence {
    // A quiet period or a missing metrics response cannot rehabilitate the
    // exact same poll after a confirmed outage. Only a later success can.
    refused_through_ms: i64,
    // One bounded startup grace per child, never renewed by a quiet poll.
    pending_until: Option<Instant>,
}

impl Default for OpenAiConnectionEvidence {
    fn default() -> Self {
        Self {
            refused_through_ms: 0,
            pending_until: Some(Instant::now() + Duration::from_millis(POLL_FRESH_MS as u64)),
        }
    }
}

impl OpenAiConnectionEvidence {
    fn pending(&self, at: Instant) -> ConnectionStatus {
        if self.pending_until.is_some_and(|end| at <= end) {
            AWAITING_OPENAI_POLL
        } else {
            ConnectionStatus::refused("openai control-plane poll not confirmed")
        }
    }

    fn status(&mut self, report: &OpenAiReport, now: i64) -> ConnectionStatus {
        self.status_at(report, now, Instant::now())
    }

    fn status_at(&mut self, report: &OpenAiReport, now: i64, at: Instant) -> ConnectionStatus {
        match report.state {
            OpenAiState::Connected => match report.handshake_at {
                None => self.pending(at),
                Some(at)
                    if at > self.refused_through_ms
                        && now
                            .checked_sub(at)
                            .is_some_and(|age| (0..=POLL_FRESH_MS).contains(&age)) =>
                {
                    self.pending_until = None;
                    ConnectionStatus::running("openai tunnel connected")
                }
                Some(_) => {
                    ConnectionStatus::refused("openai control-plane poll not confirmed fresh")
                }
            },
            OpenAiState::Offline => {
                if let Some(at) = report.handshake_at.filter(|at| *at <= now) {
                    self.refused_through_ms = self.refused_through_ms.max(at);
                }
                ConnectionStatus::refused("openai tunnel offline")
            }
            OpenAiState::AuthFailed => ConnectionStatus::refused("openai tunnel auth failed"),
            OpenAiState::Unavailable => ConnectionStatus::refused("openai tunnel unavailable"),
            OpenAiState::Connecting => self.pending(at),
        }
    }
}

fn openai_refusal_reason(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::RouteCredentialsNotReady(_) => "openai route credentials not ready",
        Refusal::MissingApiKey => "openai api key missing",
        Refusal::InvalidCoreTunnelId => "openai tunnel id invalid",
        Refusal::InvalidDesktopTunnelId => "openai desktop tunnel id invalid",
        Refusal::SharedTunnelId => "openai tunnel id shared",
        Refusal::MissingTunnelClient => "openai tunnel client missing",
        Refusal::MissingCloudflared => "cloudflared binary missing",
        Refusal::InvalidDiscoveryHeader => "openai discovery header invalid",
        Refusal::InvalidHealthFile => "openai health file invalid",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_status_requires_a_recent_poll_and_new_evidence_after_outage() {
        let now = 10 * POLL_FRESH_MS;
        let mut evidence = OpenAiConnectionEvidence::default();
        let mut report = OpenAiReport {
            state: OpenAiState::Connected,
            detail: String::new(),
            handshake_at: None,
            health: Default::default(),
            changed: false,
        };
        let verified = ConnectionStatus::running("openai tunnel connected");
        assert_eq!(evidence.status(&report, now), AWAITING_OPENAI_POLL);
        let after_grace = evidence.pending_until.unwrap() + Duration::from_millis(1);
        let no_proof = ConnectionStatus::refused("openai control-plane poll not confirmed");
        assert_eq!(evidence.status_at(&report, now, after_grace), no_proof);
        report.state = OpenAiState::Connecting;
        assert_eq!(evidence.status_at(&report, now, after_grace), no_proof);
        report.state = OpenAiState::Connected;
        for bad in [0, now - POLL_FRESH_MS - 1, now + 1, i64::MAX] {
            report.handshake_at = Some(bad);
            assert_ne!(evidence.status(&report, now), verified);
        }
        report.handshake_at = Some(now - POLL_FRESH_MS);
        assert_eq!(evidence.status(&report, now), verified);
        assert_ne!(evidence.status(&report, now + 1), verified);
        report.handshake_at = Some(now);
        report.state = OpenAiState::Offline;
        assert_ne!(evidence.status(&report, now), verified);
        report.state = OpenAiState::Connected;
        assert_ne!(evidence.status(&report, now + 1), verified);
        report.handshake_at = Some(now + 1);
        assert_eq!(evidence.status(&report, now + 2), verified);
        // Loss after an established connection is not a fresh startup grace.
        report.handshake_at = None;
        assert_eq!(evidence.status(&report, now + 2), no_proof);
    }
}

#[cfg(test)]
mod retained_tailscale_status_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn foreground_mapping_does_not_retain_background_owner_proof() {
        let guard = Arc::new(AtomicBool::new(true));
        let retained = Some(Arc::clone(&guard));
        let foreground = TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: true,
        };
        assert_eq!(
            tailscale_status(foreground),
            ConnectionStatus::running("tailscale serve mapping matches")
        );
        retire_tailscale_mapping(&retained, exact_retained_tailscale_status(foreground));
        assert!(!guard.load(Ordering::Acquire));
        let background = TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false,
        };
        retire_tailscale_mapping(&retained, exact_retained_tailscale_status(background));
        assert!(!guard.load(Ordering::Acquire));
    }
}
