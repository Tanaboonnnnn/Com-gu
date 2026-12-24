//! Tunnel provider adapters owned by the Core runtime.
//!
//! Each provider starts from a validated configuration, records a fixed
//! state/reason in the shared [`ConnectionsState`] and stops cleanly in
//! reverse order. No provider logs a credential, route path, issuer host or
//! executable path.

use crate::connections::{
    ConnectionStatus, ConnectionsState, McpSurface, OPENAI_HEALTH_FILE, OpenAiConfig,
    TailscaleConfig, ZrokConfig, set_openai, set_tailscale, set_zrok,
};
use crate::log::BoundedLog;
use comgu_mcp_server::RunningServer;
use comgu_tunnel::{
    LocalApiClient, LocalApiError, LocalListener, OpenAiHealth, OpenAiHealthClient,
    OpenAiLineEvent, OpenAiObservation, OpenAiProcess, OpenAiReport, OpenAiState, Refusal,
    RouteConflict, SurfaceLabel, TailscaleRoute, TailscaleStatus, ZrokApiClient, ZrokApiError,
    ZrokProof, ZrokProofError, classify_openai_line, plan_openai_tunnel,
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
}

impl TailscaleProvider {
    pub(crate) fn start(
        config: TailscaleConfig,
        state: &Arc<Mutex<ConnectionsState>>,
        log: &BoundedLog,
    ) -> Self {
        let client = LocalApiClient::new(config.endpoint);
        let route = config.route;
        let listener = config.listener;
        let interval = Duration::from_millis(config.watch_interval_ms.max(1));
        let initial = observe_tailscale(&client, &route, listener);
        set_tailscale(state, initial);
        log.event(
            "tailscale_observed",
            &format!("state={} reason={}", initial.state.as_str(), initial.reason),
        );
        let (sender, receiver) = std::sync::mpsc::channel::<()>();
        let thread_state = Arc::clone(state);
        let thread_log = log.clone();
        let thread = std::thread::Builder::new()
            .name("comgu-tailscale-provider".to_owned())
            .spawn(move || {
                loop {
                    match receiver.recv_timeout(interval) {
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                    let status = observe_tailscale(&client, &route, listener);
                    if set_tailscale(&thread_state, status) {
                        thread_log.event(
                            "tailscale_observed",
                            &format!("state={} reason={}", status.state.as_str(), status.reason),
                        );
                    }
                }
            })
            .ok();
        Self {
            stop: Some(sender),
            thread,
        }
    }

    pub(crate) fn stop(mut self, state: &Arc<Mutex<ConnectionsState>>, log: &BoundedLog) {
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

fn observe_tailscale(
    client: &LocalApiClient,
    route: &TailscaleRoute,
    listener: LocalListener,
) -> ConnectionStatus {
    match client.classify(route, listener) {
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
                ConnectionStatus::refused("zrok loopback target refused"),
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
                let _ = client.release(&config.reserved_name);
                update_zrok(
                    state,
                    ConnectionStatus::refused(zrok_api_reason(error)),
                    log,
                );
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
                let _ = client.stop(share.token());
                let _ = client.release(&config.reserved_name);
                update_zrok(state, ConnectionStatus::refused("zrok proof refused"), log);
                return None;
            }
        };
        if let Err(error) = verify_zrok_proof_loopback(&config.proof_base_url, &proof) {
            let _ = client.stop(share.token());
            let _ = client.release(&config.reserved_name);
            update_zrok(
                state,
                ConnectionStatus::refused(zrok_proof_reason(error)),
                log,
            );
            return None;
        }
        update_zrok(state, ConnectionStatus::running("zrok route proven"), log);
        Some(Self {
            client,
            share_token: share.token().to_owned(),
            reserved_name: config.reserved_name,
        })
    }

    pub(crate) fn stop(self, state: &Arc<Mutex<ConnectionsState>>, log: &BoundedLog) {
        let _ = self.client.stop(&self.share_token);
        let _ = self.client.release(&self.reserved_name);
        update_zrok(state, ConnectionStatus::stopped("zrok route stopped"), log);
        log.event("connection_stopped", "zrok");
    }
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
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

struct ChildGuard {
    process: Option<OpenAiProcess>,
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
        config: OpenAiConfig,
        profile: &Path,
        server: &RunningServer,
        state: &Arc<Mutex<ConnectionsState>>,
        log: &BoundedLog,
    ) -> Option<Self> {
        let Some(target) = config.surface.target(server) else {
            update_openai(
                state,
                ConnectionStatus::refused("openai loopback target refused"),
                log,
            );
            return None;
        };
        let health_file = profile.join(OPENAI_HEALTH_FILE);
        let health_file_text = health_file.to_string_lossy().into_owned();
        let label = match config.surface {
            McpSurface::Core => SurfaceLabel::Core,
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
                    state,
                    ConnectionStatus::refused(openai_refusal_reason(refusal)),
                    log,
                );
                return None;
            }
        };
        let process = match OpenAiProcess::spawn_with_env(&plan, &config.extra_env) {
            Ok(process) => process,
            Err(_) => {
                update_openai(
                    state,
                    ConnectionStatus::refused("openai tunnel client could not start"),
                    log,
                );
                return None;
            }
        };
        let mut guard = ChildGuard {
            process: Some(process),
        };
        let deadline = Instant::now() + Duration::from_millis(config.startup_timeout_ms.max(1));
        let settle = Duration::from_millis(OPENAI_STARTUP_SETTLE_MS);
        let mut health_client = None;
        let mut auth_failed = false;
        let mut ready_since: Option<Instant> = None;
        loop {
            if let Some(process) = guard.process() {
                for line in process.drain_lines() {
                    if classify_openai_line(&line) == OpenAiLineEvent::AuthFailure {
                        auth_failed = true;
                    }
                }
            }
            let exited = match guard.process() {
                Some(process) => matches!(process.try_wait(), Ok(Some(_))),
                None => true,
            };
            if exited && !auth_failed {
                if let Some(process) = guard.process() {
                    while let Some(line) = process.next_line(Duration::from_millis(50)) {
                        if classify_openai_line(&line) == OpenAiLineEvent::AuthFailure {
                            auth_failed = true;
                        }
                    }
                }
            }
            if auth_failed || exited {
                break;
            }
            if let Ok(client) = OpenAiHealthClient::from_url_file(&health_file_text)
                && client.readyz()
            {
                let since = *ready_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= settle {
                    health_client = Some(client);
                    break;
                }
            } else {
                ready_since = None;
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let Some(client) = health_client else {
            guard.stop();
            let _ = std::fs::remove_file(&health_file);
            let reason = if auth_failed {
                "openai tunnel auth failed"
            } else {
                "openai tunnel client did not become ready"
            };
            update_openai(state, ConnectionStatus::refused(reason), log);
            return None;
        };
        update_openai(
            state,
            ConnectionStatus::running("openai tunnel client ready"),
            log,
        );
        let (sender, receiver) = std::sync::mpsc::channel::<()>();
        let interval = Duration::from_millis(config.watch_interval_ms.max(1));
        let health = OpenAiHealth::new(now_ms());
        let thread_state = Arc::clone(state);
        let thread_log = log.clone();
        let error_state = Arc::clone(state);
        let error_log = log.clone();
        let thread_health_file = health_file.clone();
        let spawned = std::thread::Builder::new()
            .name("comgu-openai-tunnel".to_owned())
            .spawn(move || {
                watch_openai(
                    guard,
                    client,
                    health,
                    receiver,
                    interval,
                    thread_state,
                    thread_log,
                    thread_health_file,
                );
            });
        match spawned {
            Ok(thread) => Some(Self {
                stop: Some(sender),
                thread: Some(thread),
            }),
            Err(_) => {
                let _ = std::fs::remove_file(&health_file);
                update_openai(
                    &error_state,
                    ConnectionStatus::refused("openai tunnel watcher could not start"),
                    &error_log,
                );
                None
            }
        }
    }

    pub(crate) fn stop(mut self, state: &Arc<Mutex<ConnectionsState>>, log: &BoundedLog) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        update_openai(
            state,
            ConnectionStatus::stopped("openai tunnel stopped"),
            log,
        );
        log.event("connection_stopped", "openai");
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

fn drain_openai_lines_blocking(guard: &mut ChildGuard, health: &mut OpenAiHealth) -> bool {
    let mut auth_failed = false;
    if let Some(process) = guard.process() {
        while let Some(line) = process.next_line(Duration::from_millis(50)) {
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

#[allow(clippy::too_many_arguments)]
fn watch_openai(
    mut guard: ChildGuard,
    health_client: OpenAiHealthClient,
    mut health: OpenAiHealth,
    stop: Receiver<()>,
    interval: Duration,
    state: Arc<Mutex<ConnectionsState>>,
    log: BoundedLog,
    health_file: PathBuf,
) {
    loop {
        if drain_openai_lines(&mut guard, &mut health) {
            update_openai(
                &state,
                ConnectionStatus::refused("openai tunnel auth failed"),
                &log,
            );
            break;
        }
        let exited = match guard.process() {
            Some(process) => matches!(process.try_wait(), Ok(Some(_))),
            None => true,
        };
        if exited {
            let reason = if drain_openai_lines_blocking(&mut guard, &mut health) {
                "openai tunnel auth failed"
            } else {
                "openai tunnel client exited"
            };
            update_openai(&state, ConnectionStatus::refused(reason), &log);
            break;
        }
        match health_client.observe(&mut health, now_ms()) {
            OpenAiObservation::Restart { .. } => {
                update_openai(
                    &state,
                    ConnectionStatus::refused("openai tunnel stopped responding"),
                    &log,
                );
                break;
            }
            OpenAiObservation::Report(report) => {
                update_openai(&state, openai_report_status(&report), &log);
            }
        }
        match stop.recv_timeout(interval) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    guard.stop();
    let _ = std::fs::remove_file(&health_file);
}

fn update_openai(state: &Arc<Mutex<ConnectionsState>>, status: ConnectionStatus, log: &BoundedLog) {
    if set_openai(state, status) {
        log.event(
            "openai_state",
            &format!("state={} reason={}", status.state.as_str(), status.reason),
        );
    }
}

fn openai_report_status(report: &OpenAiReport) -> ConnectionStatus {
    match report.state {
        OpenAiState::Connected => ConnectionStatus::running("openai tunnel connected"),
        OpenAiState::Offline => ConnectionStatus::refused("openai tunnel offline"),
        OpenAiState::AuthFailed => ConnectionStatus::refused("openai tunnel auth failed"),
        OpenAiState::Unavailable => ConnectionStatus::refused("openai tunnel unavailable"),
        OpenAiState::Connecting => ConnectionStatus::running("openai tunnel connecting"),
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
