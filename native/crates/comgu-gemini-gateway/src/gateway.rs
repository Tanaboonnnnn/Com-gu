//! Loopback Gemini OAuth 2.1 gateway.
//!
//! One listener bound to `127.0.0.1` serves the OAuth metadata, dynamic
//! client registration (public routes only), pairing consent, token exchange
//! and refresh, and the bearer-protected `/mcp` proxy seam. Pairing state is
//! bound to the route issuer, kind and workspace grant; tokens are persisted as
//! digests with expiries and restored on startup with the listener.

use std::collections::BTreeSet;
use std::fmt;
use std::future::Future;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use comgu_tunnel::{
    HostedZrokProofError, IssuerKind, ZROK_LOOPBACK_PORT, ZrokAdmission, ZrokAdmissionError,
    ZrokChallengeAuthority, ZrokFinishPrepared, ZrokForwardAuthority,
    ZrokProof as TransportZrokProof, ZrokRequest, ZrokResumeIntent, ZrokResumeRecord,
    ZrokSavedRoute, ZrokServeDecision, classify_issuer, verify_zrok_proof_hosted,
};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

use crate::crypto::{
    base64_standard_decode, base64url_encode, ct_eq, digest_b64, hmac_sha256, random_bytes,
};
use crate::http::{self, BodyError, HeadError, RequestHead, Response};
use crate::issuer::{
    ROUTE_RECORD_MAX_BYTES, RouteInfo, RouteKind, RouteRecord, RouteSpec,
    encode_zrok_resume_active, encode_zrok_resume_stopped, encode_zrok_route, google_callback,
    is_manual_issuer, parse_zrok_resume, parse_zrok_route, route_identity, scope_digest,
    valid_selected_root,
};
use crate::state::{
    Armed, AuthRequest, Clock, ExchangeRequest, Failure, PairedAccount, PairingGrant,
    PairingStatus, PairingStore, PinStyle, RefreshRequest, Rejection, StateError, VerifyStatus,
    ensure_private_dir, read_bounded, system_clock, write_private_atomic,
};
use crate::status::HandshakeLog;
use crate::tailscale_managed::Gate as TailscaleGate;

const HEADER_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const ACCEPT_POLL: Duration = Duration::from_millis(20);
const SHUTDOWN_DRAIN: Duration = Duration::from_secs(5);
const CONFIRMATION_TTL_MS: u64 = 120_000;
const MAX_TARGET_BYTES: usize = 4096;
// A connection owns at most one blocking admission or active proxy future.
// Keep the listener responsive under slow local disk/proof callbacks without
// spawning an unbounded number of blocking jobs.
const MAX_IN_FLIGHT_CONNECTIONS: usize = 32;

const FORM_POLICY: &[(&str, &str)] = &[
    (
        "Content-Security-Policy",
        "default-src 'none'; form-action 'self' https://oauth-redirect.googleusercontent.com https://oauth-redirect-sandbox.googleusercontent.com https://oauth-redirect-test.googleusercontent.com; base-uri 'none'; frame-ancestors 'none'",
    ),
    ("X-Frame-Options", "DENY"),
    ("Referrer-Policy", "same-origin"),
];

const APPROVED_POLICY: &[(&str, &str)] = &[
    (
        "Content-Security-Policy",
        "default-src 'none'; form-action 'self' https://oauth-redirect.googleusercontent.com https://oauth-redirect-sandbox.googleusercontent.com https://oauth-redirect-test.googleusercontent.com; base-uri 'none'; frame-ancestors 'none'",
    ),
    ("X-Frame-Options", "DENY"),
    ("Referrer-Policy", "no-referrer"),
];

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Request forwarded to the Core MCP proxy after bearer validation. The raw
/// bearer token and cookies are stripped; the stable principal is supplied.
#[derive(Clone, Debug)]
pub struct ProxyRequest {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub principal: String,
}

/// Opaque, in-process proof of this request's authenticated OAuth session.
/// Only the gateway can issue one after validating the bearer. It retains
/// the access record's digest, not the bearer, and must never be serialized
/// to raw MCP, a client-controlled header, or a public tool argument.
#[derive(Clone)]
pub struct AuthenticatedProxyAuthority {
    principal: String,
    access_digest: String,
    store: Arc<PairingStore>,
    listener_live: Arc<AtomicBool>,
    revoke_epoch: Arc<AtomicU64>,
    admitted_epoch: u64,
    retired: Arc<AtomicBool>,
    // Access refresh retires the request, not a previously admitted job's
    // independent monitored pairing lifetime.
    lifetime_retired: Arc<AtomicBool>,
    tailscale: Option<Arc<TailscaleGate>>,
    zrok: Option<ZrokForwardAuthority>,
}

impl fmt::Debug for AuthenticatedProxyAuthority {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AuthenticatedProxyAuthority(<redacted>)")
    }
}

impl AuthenticatedProxyAuthority {
    pub fn principal(&self) -> &str {
        &self.principal
    }

    /// The authority must be bound to this exact host grant predicate, not
    /// merely an equal digest. Authentication already checks that live
    /// predicate, so a proxy need not immediately perform the same disk scan.
    #[must_use]
    pub fn is_current_for(&self, grant: &PairingGrant) -> bool {
        self.store.matches_grant(grant) && self.is_current()
    }

    /// Only for monitoring an already admitted native job. Preserve stable
    /// ownership across normal access expiry/refresh, but retire on pairing,
    /// owner grant, listener or hosted route withdrawal. Never use this to
    /// admit an exec, input, status-read or other new remote operation.
    #[must_use]
    pub fn lifetime_current_for(&self, grant: &PairingGrant) -> bool {
        if self.lifetime_retired.load(Ordering::Acquire) {
            return false;
        }
        let current = || {
            self.listener_live.load(Ordering::Acquire)
                && self.store.epoch_current(self.admitted_epoch)
        };
        let valid = self.tailscale.as_ref().is_none_or(|g| g.active())
            && self.store.matches_grant(grant)
            && current()
            && self
                .store
                .principal_lifetime_current(&self.principal, self.admitted_epoch)
            && self
                .zrok
                .as_ref()
                .is_none_or(ZrokForwardAuthority::is_current)
            && current();
        if !valid {
            self.lifetime_retired.store(true, Ordering::Release);
        }
        valid && !self.lifetime_retired.load(Ordering::Acquire)
    }

    /// A refreshed or re-paired access session needs fresh local consent,
    /// even if its stable issuer/client principal is unchanged.
    pub fn same_session(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.listener_live, &other.listener_live)
            && Arc::ptr_eq(&self.revoke_epoch, &other.revoke_epoch)
            && self.admitted_epoch == other.admitted_epoch
            && Arc::ptr_eq(&self.store, &other.store)
            && match (&self.zrok, &other.zrok) {
                (None, None) => true,
                (Some(left), Some(right)) => left.same_generation(right),
                _ => false,
            }
            && self.principal == other.principal
            && ct_eq(
                self.access_digest.as_bytes(),
                other.access_digest.as_bytes(),
            )
    }

    /// May read private local pairing/settings state; call from a blocking
    /// worker before every consent/capture/dispatch boundary. A revoked,
    /// expired, refreshed, replaced or unreadable token fails closed.
    pub fn is_current(&self) -> bool {
        if self.retired.load(Ordering::Acquire) {
            return false;
        }
        let current_epoch = || {
            self.admitted_epoch & 1 == 0
                && self.revoke_epoch.load(Ordering::Acquire) == self.admitted_epoch
                && self.listener_live.load(Ordering::Acquire)
        };
        let valid = current_epoch() && self.tailscale.as_ref().is_none_or(|g|g.active())
            && self
                .store
                .authenticate_digest(Some(&self.access_digest))
                .is_ok_and(|(status, principal)| {
                    status == VerifyStatus::Valid && principal.as_deref() == Some(&self.principal)
                })
            // Check the exact hosted generation and its live disk/publication
            // proof once, at the dispatch boundary after the bearer check.
            // The surrounding epoch checks are cheap; neither permission is
            // cached and neither check can revive a retired request.
            && self.zrok.as_ref().is_none_or(ZrokForwardAuthority::is_current)
            && current_epoch();
        if !valid {
            self.retired.store(true, Ordering::Release);
        }
        valid && !self.retired.load(Ordering::Acquire)
    }
}

#[derive(Clone, Debug)]
pub struct ProxyResponse {
    pub status: u16,
    pub content_type: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl ProxyResponse {
    #[must_use]
    pub fn json(status: u16, value: &Value) -> Self {
        Self {
            status,
            content_type: Some("application/json".to_owned()),
            headers: Vec::new(),
            body: serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec()),
        }
    }

    #[must_use]
    pub fn text(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            content_type: Some("text/plain; charset=utf-8".to_owned()),
            headers: Vec::new(),
            body: body.into().into_bytes(),
        }
    }
}

/// The Core MCP forwarding seam. Production wiring forwards to the native
/// Core MCP server; tests supply a stub.
pub trait McpProxy: Send + Sync {
    /// The immutable grant for the backend this proxy actually forwards to.
    /// Changes of authorized workspace identity, grant generation or
    /// capability ceiling must change this value.
    fn pairing_grant(&self) -> PairingGrant;
    fn forward(&self, request: ProxyRequest) -> BoxFuture<'static, ProxyResponse>;

    /// Authenticated in-process extension boundary. Default workspace proxies
    /// preserve their existing behavior and do not receive bearer material.
    /// A scoped extension must use this opaque proof, not `request.principal`
    /// supplied by a caller of the existing internal forwarding seam.
    fn forward_authenticated(
        &self,
        request: ProxyRequest,
        _authority: AuthenticatedProxyAuthority,
    ) -> BoxFuture<'static, ProxyResponse> {
        self.forward(request)
    }
}

#[derive(Clone)]
pub struct GatewayConfig {
    pub route: RouteSpec,
    pub port: u16,
    pub state_dir: PathBuf,
    pub pin_style: PinStyle,
    pub clock: Option<Clock>,
}

impl fmt::Debug for GatewayConfig {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("GatewayConfig")
            .field("route", &self.route)
            .field("port", &self.port)
            .field("pin_style", &self.pin_style)
            .finish_non_exhaustive()
    }
}

impl GatewayConfig {
    #[must_use]
    pub fn new(route: RouteSpec, port: u16, state_dir: impl Into<PathBuf>) -> Self {
        Self {
            route,
            port,
            state_dir: state_dir.into(),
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

#[derive(Clone)]
pub struct RestoreOptions {
    pub port_override: Option<u16>,
    pub pin_style: PinStyle,
    pub clock: Option<Clock>,
}

impl Default for RestoreOptions {
    fn default() -> Self {
        Self {
            port_override: None,
            pin_style: PinStyle::Opaque,
            clock: None,
        }
    }
}

impl fmt::Debug for RestoreOptions {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("RestoreOptions")
            .field("port_override", &self.port_override)
            .field("pin_style", &self.pin_style)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GatewayError {
    InvalidRoute,
    InvalidPort,
    State(StateError),
    Rejected(Rejection),
    Stopped,
    NoRoute,
    RouteMismatch,
    StaleIntent,
    RetainedPairRequired,
    NotZrok,
    Zrok(ZrokAdmissionError),
    Bind,
    Runtime,
    Thread,
    Crypto,
    Io,
}

impl fmt::Display for GatewayError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRoute => out.write_str("invalid Gemini route"),
            Self::InvalidPort => out.write_str("invalid Gemini loopback port"),
            Self::State(error) => write!(out, "{error}"),
            Self::Rejected(rejection) => write!(out, "pairing rejected: {}", rejection.reason()),
            Self::Stopped => out.write_str("Gemini route is stopped"),
            Self::NoRoute => out.write_str("no saved Gemini route"),
            Self::RouteMismatch => out.write_str("saved Gemini route does not match"),
            Self::StaleIntent => out.write_str("saved zrok2 resume intent is stale"),
            Self::RetainedPairRequired => out.write_str("current retained Gemini pairing required"),
            Self::NotZrok => out.write_str("route is not zrok2"),
            Self::Zrok(error) => write!(out, "zrok admission refused: {error:?}"),
            Self::Bind => out.write_str("could not bind the loopback gateway listener"),
            Self::Runtime => out.write_str("could not start the gateway runtime"),
            Self::Thread => out.write_str("could not start the gateway thread"),
            Self::Crypto => out.write_str("operating system randomness unavailable"),
            Self::Io => out.write_str("gateway I/O failed"),
        }
    }
}

impl std::error::Error for GatewayError {}

impl From<StateError> for GatewayError {
    fn from(error: StateError) -> Self {
        Self::State(error)
    }
}

impl From<Failure> for GatewayError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Rejected(rejection) => Self::Rejected(rejection),
            Failure::State(error) => Self::State(error),
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct ZrokProof {
    pub path: String,
    pub response: String,
}

impl fmt::Debug for ZrokProof {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ZrokProof").finish_non_exhaustive()
    }
}

// Exact proof cancellation on error/unwind, with no owner/disk callback
// under the admission mutex. Never operate on a replacement challenge.
struct PendingZrokAttempt<'a> {
    gate: &'a Mutex<ZrokAdmission>,
    authority: ZrokChallengeAuthority,
    armed: bool,
}

impl Drop for PendingZrokAttempt<'_> {
    fn drop(&mut self) {
        if self.armed
            && let Ok(mut gate) = self.gate.lock()
        {
            gate.cancel_proof_attempt(&self.authority);
        }
    }
}

// A newly committed proof is not publication authority. If the final
// current-owner check fails or unwinds, retire that exact grant.
struct CommittedZrokAttempt<'a> {
    gate: &'a Mutex<ZrokAdmission>,
    authority: ZrokForwardAuthority,
    armed: bool,
}

impl Drop for CommittedZrokAttempt<'_> {
    fn drop(&mut self) {
        if self.armed
            && let Ok(mut gate) = self.gate.lock()
        {
            gate.cancel_granted_proof(&self.authority);
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum HostedZrokVerificationError {
    Admission(GatewayError),
    Proof(HostedZrokProofError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GatewayStatus {
    pub listening: bool,
    pub paired: bool,
    pub has_tokens: bool,
    pub resumable: bool,
    pub access_active: bool,
    pub refresh_active: bool,
    pub zrok_ready: Option<bool>,
}

// An unexpected listener thread failure must retire in-memory GUI authority
// even though ordinary OAuth credentials intentionally survive restart.
struct RetireProxyAuthority(Arc<AtomicBool>);

impl Drop for RetireProxyAuthority {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct GatewayContext {
    tailscale: Option<Arc<TailscaleGate>>,
    listener_live: Arc<AtomicBool>,
    revoke_epoch: Arc<AtomicU64>,
    port: u16,
    info: RouteInfo,
    store: Arc<PairingStore>,
    log: Arc<HandshakeLog>,
    proxy: Arc<dyn McpProxy>,
    clock: Clock,
    form_key: [u8; 32],
    pin_style: PinStyle,
    zrok: Option<Arc<Mutex<ZrokAdmission>>>,
}

/// A bound, running Gemini gateway. Dropping it stops the listener and joins
/// its thread.
pub struct RunningGateway {
    listener_live: Arc<AtomicBool>,
    port: u16,
    route: RouteInfo,
    state_dir: PathBuf,
    owner_private: bool,
    owner_records: Option<Arc<dyn crate::HostedOwnerRecords>>,
    store: Arc<PairingStore>,
    log: Arc<HandshakeLog>,
    zrok: Option<Arc<Mutex<ZrokAdmission>>>,
    grant_reset: bool,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    stopped: bool,
}

impl fmt::Debug for RunningGateway {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("RunningGateway")
            .field("port", &self.port)
            .field("route", &self.route)
            .field("stopped", &self.stopped)
            .finish_non_exhaustive()
    }
}

impl RunningGateway {
    /// Starts a gateway for `config.route`, restoring any pairing state bound
    /// to the same issuer, kind and workspace grant. A file for another issuer or
    /// route is refused rather than adopted.
    pub fn start(config: GatewayConfig, proxy: Arc<dyn McpProxy>) -> Result<Self, GatewayError> {
        Self::start_inner(config, proxy, None, None, false, None)
    }

    /// Trusted local owner only: state_dir is an already held, verified private
    /// directory owned by the active profile lease. Never run chmod/icacls on
    /// this path. The host must retain its held-directory identity and validate
    /// existing fixed state files throughout the listener's lifetime.
    /// OAuth forwarding stays gated until the owner durably commits intent.
    pub fn start_owner_zrok(
        config: GatewayConfig,
        proxy: Arc<dyn McpProxy>,
        publication: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Result<Self, GatewayError> {
        if !cfg!(target_os = "linux")
            || !matches!(config.route, RouteSpec::Zrok2 { .. })
            || config.port != ZROK_LOOPBACK_PORT
        {
            return Err(GatewayError::InvalidRoute);
        }
        Self::start_inner(config, proxy, Some(publication), None, false, None)
    }

    /// Fixed-port owner route with a typed platform-private record backend.
    /// This is a trusted local constructor, not a route/credential RPC.
    /// The lexical state_dir is only diagnostic; no generic state fallback.
    pub fn start_owner_zrok_with_records(
        config: GatewayConfig,
        proxy: Arc<dyn McpProxy>,
        publication: Arc<dyn Fn() -> bool + Send + Sync>,
        records: Arc<dyn crate::HostedOwnerRecords>,
    ) -> Result<Self, GatewayError> {
        if !matches!(config.route, RouteSpec::Zrok2 { .. }) || config.port != ZROK_LOOPBACK_PORT {
            return Err(GatewayError::InvalidRoute);
        }
        Self::start_inner(config, proxy, Some(publication), Some(records), false, None)
    }

    /// Read only the fixed retained non-zrok route from an already held,
    /// verified owner directory. A second route namespace is ambiguous.
    #[cfg(target_os = "linux")]
    pub fn read_retained_owner_route(state_dir: &Path) -> Result<Vec<u8>, GatewayError> {
        if crate::owned_state::read(
            &state_dir.join("gemini-zrok-route.json"),
            ROUTE_RECORD_MAX_BYTES,
        )?
        .is_some()
            || crate::owned_state::read(
                &state_dir.join("gemini-zrok-resume.json"),
                ROUTE_RECORD_MAX_BYTES,
            )?
            .is_some()
        {
            return Err(GatewayError::RouteMismatch);
        }
        let bytes =
            crate::owned_state::read(&state_dir.join("gemini-route.json"), ROUTE_RECORD_MAX_BYTES)?
                .ok_or(GatewayError::NoRoute)?;
        // Reject sequence shorthand as well as malformed/unknown fields.
        if bytes
            .iter()
            .find(|byte| !byte.is_ascii_whitespace())
            .is_none_or(|byte| *byte != b'{')
        {
            return Err(GatewayError::RouteMismatch);
        }
        RouteRecord::parse(&bytes).map_err(|_| GatewayError::RouteMismatch)?;
        Ok(bytes)
    }

    /// Trusted Core owner only: state_dir is an already-held private
    /// directory and the live PairingGrant must additionally bind the exact
    /// route/root/owner intent. No new pairing, public provisioning, port
    /// override or raw zrok proof is performed by this restore.
    #[cfg(target_os = "linux")]
    pub fn restore_retained_owner_route(
        state_dir: &Path,
        selected_root: &str,
        proxy: Arc<dyn McpProxy>,
        options: RestoreOptions,
    ) -> Result<Self, GatewayError> {
        if options.port_override.is_some() {
            return Err(GatewayError::InvalidPort);
        }
        let bytes = Self::read_retained_owner_route(state_dir)?;
        let record = RouteRecord::parse(&bytes).map_err(|_| GatewayError::RouteMismatch)?;
        if record.selected_root != selected_root {
            return Err(GatewayError::RouteMismatch);
        }
        let route = match classify_issuer(&record.issuer) {
            Some(classified) if classified.kind() != IssuerKind::Zrok2Reserved => {
                RouteSpec::Tailscale {
                    issuer: record.issuer,
                }
            }
            Some(_) => return Err(GatewayError::RouteMismatch),
            None if is_manual_issuer(&record.issuer) => RouteSpec::Manual {
                issuer: record.issuer,
            },
            None => return Err(GatewayError::RouteMismatch),
        };
        Self::start_inner(
            GatewayConfig {
                route,
                port: record.port,
                state_dir: state_dir.to_path_buf(),
                pin_style: options.pin_style,
                clock: options.clock,
            },
            proxy,
            None,
            None,
            true,
            None,
        )
    }

    pub(crate) fn start_owner_tailscale(
        config: GatewayConfig,
        proxy: Arc<dyn McpProxy>,
        records: Arc<dyn crate::HostedOwnerRecords>,
        held: std::net::TcpListener,
        gate: Arc<TailscaleGate>,
    ) -> Result<Self, GatewayError> {
        if !matches!(config.route, RouteSpec::Tailscale { .. })
            || config.port != 0
            || held.local_addr().map_or(true, |addr| {
                addr.ip() != Ipv4Addr::LOCALHOST || addr.port() < 1024
            })
        {
            return Err(GatewayError::InvalidRoute);
        }
        Self::start_inner(
            config,
            proxy,
            None,
            Some(records),
            false,
            Some((held, gate)),
        )
    }

    fn start_inner(
        config: GatewayConfig,
        proxy: Arc<dyn McpProxy>,
        publication: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
        owner_records: Option<Arc<dyn crate::HostedOwnerRecords>>,
        retain_pair: bool,
        tailscale: Option<(std::net::TcpListener, Arc<TailscaleGate>)>,
    ) -> Result<Self, GatewayError> {
        let info = config
            .route
            .info()
            .map_err(|_| GatewayError::InvalidRoute)?;
        info.validate_port(config.port)
            .map_err(|_| GatewayError::InvalidPort)?;
        let owner_private = publication.is_some() || retain_pair || tailscale.is_some();
        if !owner_private {
            ensure_private_dir(&config.state_dir)?;
        }
        let clock = config.clock.unwrap_or_else(system_clock);
        let store = PairingStore::new(
            config.state_dir.join("pairing.json"),
            info.issuer(),
            info.kind(),
            proxy.pairing_grant(),
            config.pin_style,
            Arc::clone(&clock),
        );
        let log = HandshakeLog::new(&config.state_dir);
        let (store, log) = if let Some(records) = owner_records.as_ref() {
            (
                store.with_owner_records(records.clone()),
                log.with_owner_records(records.clone()),
            )
        } else if owner_private {
            (store.with_owner_private(), log.with_owner_private())
        } else {
            (store, log)
        };
        let store = Arc::new(store);
        let log = Arc::new(log);
        let existed = store.exists();
        // A previously enabled external mapping must never start accepting
        // traffic for an unbound/revoked/expired pairing. Unlike the explicit
        // local setup, restore does not reset or rearm the persisted pair.
        let grant_reset = if retain_pair {
            if !store.can_resume()? {
                return Err(GatewayError::RetainedPairRequired);
            }
            false
        } else {
            store.prepare_grant()?
        };
        let paired = store.paired().map_err(GatewayError::State)?;
        let status = store.status().map_err(GatewayError::State)?;
        log.record(
            "startup",
            &[
                ("routeKind", json!(info.kind().as_str())),
                ("restored", json!(existed && !grant_reset)),
                ("grantReset", json!(grant_reset)),
                ("paired", json!(paired)),
                ("hasTokens", json!(status.has_tokens)),
                ("resumable", json!(status.resumable)),
                ("accessActive", json!(status.access_active)),
                ("refreshActive", json!(status.refresh_active)),
            ],
        );
        let zrok = if info.is_zrok() {
            let mut admission = ZrokAdmission::new(info.issuer()).map_err(GatewayError::Zrok)?;
            if let Some(gate) = publication {
                admission = admission.with_publication_gate(gate);
            }
            Some(Arc::new(Mutex::new(admission)))
        } else {
            None
        };
        let mut form_key = [0_u8; 32];
        random_bytes(&mut form_key).map_err(|_| GatewayError::Crypto)?;
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<u16, GatewayError>>();
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let thread_info = info.clone();
        let thread_store = Arc::clone(&store);
        let thread_log = Arc::clone(&log);
        let thread_zrok = zrok.clone();
        let thread_clock = Arc::clone(&clock);
        let thread_proxy = Arc::clone(&proxy);
        let listener_live = Arc::new(AtomicBool::new(true));
        let thread_epoch = store.revocation_epoch();
        let thread_live = Arc::clone(&listener_live);
        let pin_style = config.pin_style;
        let bind_port = config.port;
        let thread = std::thread::Builder::new()
            .name("comgu-gemini-gateway".to_owned())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(_) => {
                        let _ = ready_tx.send(Err(GatewayError::Runtime));
                        return;
                    }
                };
                // Declared after Runtime: unexpected unwind retires proxy
                // authority before the runtime waits on blocking workers.
                let _retire_proof = RetireProxyAuthority(Arc::clone(&thread_live));
                runtime.block_on(async move {
                    let (bound, tailscale) = match tailscale {
                        Some((held, gate)) => (TcpListener::from_std(held), Some(gate)),
                        None => (
                            TcpListener::bind((Ipv4Addr::LOCALHOST, bind_port)).await,
                            None,
                        ),
                    };
                    let listener = match bound {
                        Ok(listener) => listener,
                        Err(_) => {
                            let _ = ready_tx.send(Err(GatewayError::Bind));
                            return;
                        }
                    };
                    let port = match listener.local_addr() {
                        Ok(address) => address.port(),
                        Err(_) => {
                            let _ = ready_tx.send(Err(GatewayError::Bind));
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(port));
                    let context = Arc::new(GatewayContext {
                        tailscale,
                        listener_live: thread_live,
                        revoke_epoch: thread_epoch,
                        port,
                        info: thread_info,
                        store: thread_store,
                        log: thread_log,
                        proxy: thread_proxy,
                        clock: thread_clock,
                        form_key,
                        pin_style,
                        zrok: thread_zrok,
                    });
                    serve(listener, context, shutdown_rx).await;
                });
            })
            .map_err(|_| GatewayError::Thread)?;
        let port = match ready_rx.recv() {
            Ok(Ok(port)) => port,
            Ok(Err(error)) => {
                let _ = thread.join();
                return Err(error);
            }
            Err(_) => {
                let _ = thread.join();
                return Err(GatewayError::Thread);
            }
        };
        Ok(Self {
            listener_live,
            port,
            route: info,
            state_dir: config.state_dir,
            owner_private,
            owner_records,
            store,
            log,
            zrok,
            grant_reset,
            shutdown: Some(shutdown_tx),
            thread: Some(thread),
            stopped: false,
        })
    }

    /// Restores the saved route, resume intent and pairing state from
    /// `state_dir` and starts the listener without re-pairing. zrok2 requires
    /// an active resume intent whose route identity matches the saved route
    /// file; an explicit Stop or stale intent refuses to start.
    pub fn restore(
        state_dir: impl AsRef<Path>,
        proxy: Arc<dyn McpProxy>,
        options: RestoreOptions,
    ) -> Result<Self, GatewayError> {
        let state_dir = state_dir.as_ref().to_path_buf();
        let zrok_route_path = state_dir.join("gemini-zrok-route.json");
        let zrok_resume_path = state_dir.join("gemini-zrok-resume.json");
        let route_path = state_dir.join("gemini-route.json");
        let zrok_route_exists = zrok_route_path.is_file();
        let route_exists = route_path.is_file();
        if zrok_route_exists && route_exists {
            return Err(GatewayError::RouteMismatch);
        }
        if zrok_route_exists {
            let bytes = read_bounded(&zrok_route_path, ROUTE_RECORD_MAX_BYTES)?
                .ok_or(GatewayError::NoRoute)?;
            let saved = parse_zrok_route(&bytes).map_err(|_| GatewayError::RouteMismatch)?;
            let resume_bytes = read_bounded(&zrok_resume_path, ROUTE_RECORD_MAX_BYTES)?
                .ok_or(GatewayError::StaleIntent)?;
            let intent = parse_zrok_resume(&resume_bytes).map_err(|_| GatewayError::StaleIntent)?;
            let ZrokResumeIntent::Active(record) = intent else {
                return Err(GatewayError::Stopped);
            };
            if record.route().canonical_issuer() != saved.canonical_issuer()
                || record.route().selected_root() != saved.selected_root()
                || crate::crypto::hex(record.route_identity()) != route_identity(&bytes)
            {
                return Err(GatewayError::StaleIntent);
            }
            let port = options.port_override.unwrap_or(ZROK_LOOPBACK_PORT);
            let config = GatewayConfig {
                route: RouteSpec::Zrok2 {
                    issuer: saved.canonical_issuer().to_owned(),
                },
                port,
                state_dir,
                pin_style: options.pin_style,
                clock: options.clock,
            };
            return Self::start(config, proxy);
        }
        if route_exists {
            let bytes =
                read_bounded(&route_path, ROUTE_RECORD_MAX_BYTES)?.ok_or(GatewayError::NoRoute)?;
            let record = RouteRecord::parse(&bytes).map_err(|_| GatewayError::RouteMismatch)?;
            let route = match classify_issuer(&record.issuer) {
                Some(classified) if classified.kind() != IssuerKind::Zrok2Reserved => {
                    RouteSpec::Tailscale {
                        issuer: record.issuer.clone(),
                    }
                }
                Some(_) => return Err(GatewayError::RouteMismatch),
                None if is_manual_issuer(&record.issuer) => RouteSpec::Manual {
                    issuer: record.issuer.clone(),
                },
                None => return Err(GatewayError::RouteMismatch),
            };
            let port = options.port_override.unwrap_or(record.port);
            let config = GatewayConfig {
                route,
                port,
                state_dir,
                pin_style: options.pin_style,
                clock: options.clock,
            };
            return Self::start(config, proxy);
        }
        Err(GatewayError::NoRoute)
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    #[must_use]
    pub fn route(&self) -> &RouteInfo {
        &self.route
    }

    #[must_use]
    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    #[must_use]
    pub fn log_path(&self) -> &Path {
        self.log.path()
    }

    #[must_use]
    pub fn store(&self) -> &PairingStore {
        &self.store
    }

    pub fn arm(&self) -> Result<Armed, GatewayError> {
        self.store.arm(false).map_err(GatewayError::from)
    }

    pub fn arm_manual(&self) -> Result<Armed, GatewayError> {
        self.store.arm(true).map_err(GatewayError::from)
    }

    pub fn can_resume(&self) -> Result<bool, GatewayError> {
        self.store.can_resume().map_err(GatewayError::State)
    }

    /// True when this startup found a pairing bound to another grant and
    /// revoked it before binding the listener. Never true for a retained
    /// external mapping, which refuses instead of resetting.
    #[must_use]
    pub fn grant_reset(&self) -> bool {
        self.grant_reset
    }

    pub fn status(&self) -> Result<GatewayStatus, GatewayError> {
        let pairing: PairingStatus = self.store.status().map_err(GatewayError::State)?;
        Ok(GatewayStatus {
            listening: !self.stopped,
            paired: pairing.paired,
            has_tokens: pairing.has_tokens,
            resumable: pairing.resumable,
            access_active: pairing.access_active,
            refresh_active: pairing.refresh_active,
            zrok_ready: self.zrok.as_ref().map(|_| self.zrok_ready()),
        })
    }

    pub fn revoke(&self) -> Result<(), GatewayError> {
        self.store.revoke().map_err(GatewayError::State)
    }

    pub fn accounts(&self) -> Result<Vec<PairedAccount>, GatewayError> {
        self.store.accounts().map_err(GatewayError::State)
    }

    pub fn revoke_account(&self, account_id: &str) -> Result<bool, GatewayError> {
        self.store
            .revoke_account(account_id)
            .map_err(GatewayError::from)
    }

    pub fn revoke_client(&self, client_id: &str) -> Result<bool, GatewayError> {
        self.store
            .revoke_client(client_id)
            .map_err(GatewayError::from)
    }

    fn write_state(&self, path: &Path, bytes: &[u8]) -> Result<(), StateError> {
        if let Some(records) = &self.owner_records {
            let record = match path.file_name().and_then(|name| name.to_str()) {
                Some("gemini-zrok-route.json") => crate::HostedOwnerRecord::Route,
                Some("gemini-zrok-resume.json") => crate::HostedOwnerRecord::Resume,
                _ => return Err(StateError::Io),
            };
            if bytes.len() > ROUTE_RECORD_MAX_BYTES {
                return Err(StateError::TooLarge);
            }
            records.replace(record, bytes)
        } else if self.owner_private {
            crate::owned_state::write(path, bytes)
        } else {
            write_private_atomic(path, bytes)
        }
    }

    /// Persists the saved route record for Tailscale/manual routes, or the
    /// zrok2 route record without an active resume intent.
    pub fn save_route(&self, selected_root: &str) -> Result<(), GatewayError> {
        if !valid_selected_root(selected_root) {
            return Err(GatewayError::InvalidRoute);
        }
        match self.route.kind() {
            RouteKind::Tailscale | RouteKind::Manual => {
                let record = RouteRecord {
                    selected_root: selected_root.to_owned(),
                    issuer: self.route.issuer().to_owned(),
                    port: self.port,
                };
                self.write_state(&self.state_dir.join("gemini-route.json"), &record.encode())
                    .map_err(GatewayError::State)
            }
            RouteKind::Zrok2 => {
                let saved = ZrokSavedRoute::parse(self.route.issuer(), selected_root)
                    .map_err(|_| GatewayError::InvalidRoute)?;
                self.write_state(
                    &self.state_dir.join("gemini-zrok-route.json"),
                    &encode_zrok_route(&saved),
                )
                .map_err(GatewayError::State)
            }
        }
    }

    /// Persists the zrok2 route file and an active resume intent bound to the
    /// exact route-file bytes and caller-supplied scope material.
    pub fn connect_zrok(
        &self,
        selected_root: &str,
        scope_material: &str,
        capabilities: u8,
    ) -> Result<(), GatewayError> {
        self.connect_zrok_with_startup_proof(selected_root, scope_material, capabilities, false)
    }

    /// Called only after the owner-approved hosted proof, or reproof of the
    /// unchanged v2 opt-in. All other callers retain the historical v1 record.
    pub fn connect_zrok_with_startup_proof(
        &self,
        selected_root: &str,
        scope_material: &str,
        capabilities: u8,
        startup_proof: bool,
    ) -> Result<(), GatewayError> {
        if self.route.kind() != RouteKind::Zrok2 {
            return Err(GatewayError::NotZrok);
        }
        if !valid_selected_root(selected_root)
            || scope_material.is_empty()
            || !(1..=7).contains(&capabilities)
            || capabilities & 3 == 0
        {
            return Err(GatewayError::InvalidRoute);
        }
        let saved = ZrokSavedRoute::parse(self.route.issuer(), selected_root)
            .map_err(|_| GatewayError::InvalidRoute)?;
        let route_bytes = encode_zrok_route(&saved);
        self.write_state(&self.state_dir.join("gemini-zrok-route.json"), &route_bytes)
            .map_err(GatewayError::State)?;
        let identity = route_identity(&route_bytes);
        let scope = scope_digest(scope_material);
        let record = ZrokResumeRecord::parse(
            self.route.issuer(),
            selected_root,
            &identity,
            &scope,
            capabilities,
        )
        .map_err(|_| GatewayError::InvalidRoute)?;
        self.write_state(
            &self.state_dir.join("gemini-zrok-resume.json"),
            &encode_zrok_resume_active(&record.with_startup_proof(startup_proof)),
        )
        .map_err(GatewayError::State)
    }

    /// Persists the explicit zrok2 Stop intent and stops the listener.
    pub fn stop_zrok(&mut self) -> Result<(), GatewayError> {
        if self.route.kind() != RouteKind::Zrok2 {
            return Err(GatewayError::NotZrok);
        }
        if self.stopped {
            return Err(GatewayError::Stopped);
        }
        self.write_state(
            &self.state_dir.join("gemini-zrok-resume.json"),
            &encode_zrok_resume_stopped(),
        )
        .map_err(GatewayError::State)?;
        self.shutdown_inner();
        self.stopped = true;
        Ok(())
    }

    /// Owner-only, authenticated local action after approval for this exact
    /// Reserved Name and associated listener/route/scope generation. Does not
    /// reserve, start, modify or release any external zrok share; this merely
    /// proves the preconfigured share. Keep owner intent checks monotonic
    /// across cancellation, settings changes and Stop. The retained callback
    /// must be non-reentrant and must not invoke gateway methods. No automatic restore
    /// caller may invoke this from route-file presence alone.
    pub fn zrok_verify_hosted(
        &self,
        still_current: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Result<(), HostedZrokVerificationError> {
        // v4's external share targets the fixed owner-owned local ingress.
        // Ephemeral listener ports remain only a local test seam.
        if self.route.kind() != RouteKind::Zrok2 {
            return Err(HostedZrokVerificationError::Admission(
                GatewayError::NotZrok,
            ));
        }
        if self.port != ZROK_LOOPBACK_PORT {
            return Err(HostedZrokVerificationError::Admission(
                GatewayError::InvalidPort,
            ));
        }
        self.verify_zrok_attempt(still_current, |proof, current| {
            verify_zrok_proof_hosted(proof, current)
        })
    }

    fn verify_zrok_attempt(
        &self,
        still_current: impl Fn() -> bool + Send + Sync + 'static,
        verify: impl FnOnce(&TransportZrokProof, &dyn Fn() -> bool) -> Result<(), HostedZrokProofError>,
    ) -> Result<(), HostedZrokVerificationError> {
        // Once any part of the owner check has failed, never resurrect this
        // attempt on a later true result. The caller's generation check must
        // likewise notice an A->B->A route or scope change.
        let cancelled = AtomicBool::new(false);
        let store = Arc::clone(&self.store);
        let listener_live = Arc::clone(&self.listener_live);
        let current: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
            if !cancelled.load(Ordering::Acquire)
                && listener_live.load(Ordering::Acquire)
                && store.grant_current()
                && still_current()
                && listener_live.load(Ordering::Acquire)
            {
                !cancelled.load(Ordering::Acquire)
            } else {
                cancelled.store(true, Ordering::Release);
                false
            }
        });
        if !current() {
            return Err(HostedZrokVerificationError::Proof(
                HostedZrokProofError::Cancelled,
            ));
        }
        let (local, pending) = self
            .zrok_begin_with_owner(Some(Arc::clone(&current)))
            .map_err(HostedZrokVerificationError::Admission)?;
        let proof = TransportZrokProof::new(self.route.issuer(), &local.path, &local.response);
        let verified = match proof {
            Ok(proof) => verify(&proof, current.as_ref()),
            Err(_) => Err(HostedZrokProofError::Invalid),
        };
        let admitted = verified.is_ok() && current();
        let completion = pending
            .gate
            .lock()
            .map_err(|_| GatewayError::Zrok(ZrokAdmissionError::NotListening))
            .and_then(|gate| {
                gate.prepare_complete_attempt(&pending.authority)
                    .map_err(GatewayError::Zrok)
            })
            .and_then(|prepared| {
                self.finish_zrok_proof(pending.gate, prepared, admitted, current.as_ref())
            });
        verified.map_err(HostedZrokVerificationError::Proof)?;
        if !admitted {
            return Err(HostedZrokVerificationError::Proof(
                HostedZrokProofError::Cancelled,
            ));
        }
        completion.map_err(HostedZrokVerificationError::Admission)
    }

    /// Begins the local challenge seam; completion is not remote proof.
    pub fn zrok_begin_proof(&self) -> Result<ZrokProof, GatewayError> {
        let (proof, mut pending) = self.zrok_begin_with_owner(None)?;
        // Legacy caller completes the current local challenge later.
        pending.armed = false;
        Ok(proof)
    }

    fn zrok_begin_with_owner(
        &self,
        owner: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    ) -> Result<(ZrokProof, PendingZrokAttempt<'_>), GatewayError> {
        let Some(zrok) = &self.zrok else {
            return Err(GatewayError::NotZrok);
        };
        let mut path_bytes = [0_u8; 24];
        random_bytes(&mut path_bytes).map_err(|_| GatewayError::Crypto)?;
        let mut response_bytes = [0_u8; 32];
        random_bytes(&mut response_bytes).map_err(|_| GatewayError::Crypto)?;
        let path = format!(
            "{}{}",
            comgu_tunnel::ZROK_PROOF_PREFIX,
            base64url_encode(&path_bytes)
        );
        let response = base64url_encode(&response_bytes);
        let hosted = owner.is_some();
        let mut prepared = zrok
            .lock()
            .map_err(|_| GatewayError::Zrok(ZrokAdmissionError::NotListening))?
            .prepare_begin_proof(&path, &response, owner)
            .map_err(GatewayError::Zrok)?;
        // The disk-backed grant/owner callback must not hold the gate, and
        // the prepared vacancy cannot survive a Stop/off-on/competing start.
        if !self.listener_live.load(Ordering::Acquire) || !self.store.grant_current() {
            return Err(GatewayError::Zrok(ZrokAdmissionError::NotCurrent));
        }
        if !prepared.is_current() {
            return Err(GatewayError::Zrok(ZrokAdmissionError::NotListening));
        }
        let authority = zrok
            .lock()
            .map_err(|_| GatewayError::Zrok(ZrokAdmissionError::NotListening))?
            .commit_begin_proof(prepared)
            .map_err(GatewayError::Zrok)?;
        let pending = PendingZrokAttempt {
            gate: zrok,
            authority,
            armed: true,
        };
        // If owner authority changed between validation and commit, cancel
        // this exact nonce before returning it to the caller. Hosted owner
        // callbacks already check the PairingGrant; the local seam needs
        // its separate store check.
        if !self.listener_live.load(Ordering::Acquire)
            || !pending.authority.is_current()
            || (!hosted && !self.store.grant_current())
        {
            return Err(GatewayError::Zrok(ZrokAdmissionError::NotCurrent));
        }
        Ok((ZrokProof { path, response }, pending))
    }

    pub fn zrok_complete_proof(&self, still_current: bool) -> Result<(), GatewayError> {
        let Some(zrok) = &self.zrok else {
            return Err(GatewayError::NotZrok);
        };
        let prepared = zrok
            .lock()
            .map_err(|_| GatewayError::Zrok(ZrokAdmissionError::NotListening))?
            .prepare_complete_proof()
            .map_err(GatewayError::Zrok)?;
        self.finish_zrok_proof(
            zrok,
            prepared,
            still_current && self.store.grant_current(),
            &|| self.store.grant_current(),
        )
    }

    fn finish_zrok_proof(
        &self,
        gate: &Mutex<ZrokAdmission>,
        mut prepared: ZrokFinishPrepared,
        still_current: bool,
        owner_current: &dyn Fn() -> bool,
    ) -> Result<(), GatewayError> {
        let _ = prepared.is_current(still_current && self.listener_live.load(Ordering::Acquire));
        let authority = gate
            .lock()
            .map_err(|_| GatewayError::Zrok(ZrokAdmissionError::NotListening))?
            .commit_finish_proof(prepared)
            .map_err(GatewayError::Zrok)?;
        let mut committed = CommittedZrokAttempt {
            gate,
            authority,
            armed: true,
        };
        // The owner must still hold the proof after commit. Do not check
        // publication here: hosted durable route intent is committed by
        // the owner only after this method succeeds.
        if !self.listener_live.load(Ordering::Acquire) || !owner_current() {
            return Err(GatewayError::Zrok(ZrokAdmissionError::NotCurrent));
        }
        let latest = gate
            .lock()
            .map_err(|_| GatewayError::Zrok(ZrokAdmissionError::NotListening))?
            .forward_authority();
        if !latest.is_some_and(|latest| committed.authority.same_generation(&latest))
            || !self.listener_live.load(Ordering::Acquire)
        {
            return Err(GatewayError::Zrok(ZrokAdmissionError::NotCurrent));
        }
        committed.armed = false;
        Ok(())
    }

    /// Clone only the structural proof generation under the admission lock.
    /// Readiness and current owner/publication callbacks must be evaluated
    /// outside the mutex; this receipt is not an OAuth or Desktop grant.
    #[must_use]
    pub fn zrok_forward_authority(&self) -> Option<ZrokForwardAuthority> {
        self.zrok.as_ref().and_then(|zrok| {
            zrok.lock()
                .ok()
                .and_then(|admission| admission.forward_authority())
        })
    }

    #[must_use]
    pub fn zrok_ready(&self) -> bool {
        self.store.grant_current()
            && self
                .zrok_forward_authority()
                .is_some_and(|authority| authority.is_current())
    }

    pub fn stop(mut self) {
        self.shutdown_inner();
        self.stopped = true;
    }

    fn shutdown_inner(&mut self) {
        self.listener_live.store(false, Ordering::Release);
        self.store.clear_pair_details();
        if let Some(sender) = self.shutdown.take() {
            let _ = sender.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for RunningGateway {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

async fn serve(
    listener: TcpListener,
    context: Arc<GatewayContext>,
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
        if tasks.len() >= MAX_IN_FLIGHT_CONNECTIONS {
            // Let the bounded socket backlog apply backpressure. Poll stop
            // even when every accepted connection is waiting on local I/O.
            let _ = tokio::time::timeout(ACCEPT_POLL, tasks.join_next()).await;
            continue;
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

async fn handle_connection(mut stream: TcpStream, context: Arc<GatewayContext>) {
    let _ = stream.set_nodelay(true);
    let head_result = tokio::time::timeout(
        HEADER_TIMEOUT,
        http::read_head(&mut stream, http::HEAD_LIMIT),
    )
    .await;
    let (head_bytes, leftover) = match head_result {
        Ok(Ok(pair)) => pair,
        Ok(Err(HeadError::TooLarge)) => {
            let response = Response::json_error(431, "headers_too_large");
            let _ = http::write_response(&mut stream, &response).await;
            return;
        }
        Ok(Err(_)) => return,
        Err(_) => {
            let response = Response::json_error(408, "timeout");
            let _ = http::write_response(&mut stream, &response).await;
            return;
        }
    };
    let head = match http::parse_head(&head_bytes) {
        Ok(head) => head,
        Err(_) => {
            let response = Response::json_error(400, "invalid_request");
            let _ = http::write_response(&mut stream, &response).await;
            return;
        }
    };
    let path_only = head.target.split('?').next().unwrap_or("");
    let limit = if path_only == "/mcp" {
        http::MCP_BODY_LIMIT
    } else {
        http::OAUTH_BODY_LIMIT
    };
    let body_result = tokio::time::timeout(
        REQUEST_TIMEOUT,
        http::read_body(&mut stream, leftover, &head.headers, limit),
    )
    .await;
    let body = match body_result {
        Ok(Ok(body)) => body,
        Ok(Err(BodyError::TooLarge)) => {
            let response = if path_only == "/mcp" {
                Response::json_error(413, "payload_too_large")
            } else {
                Response::json_error(400, "invalid_request")
            };
            let _ = http::write_response(&mut stream, &response).await;
            return;
        }
        Ok(Err(_)) => {
            let response = Response::json_error(400, "invalid_request");
            let _ = http::write_response(&mut stream, &response).await;
            return;
        }
        Err(_) => {
            let response = Response::json_error(408, "timeout");
            let _ = http::write_response(&mut stream, &response).await;
            return;
        }
    };
    let response = handle_request(context, head, body).await;
    let _ = http::write_response(&mut stream, &response).await;
}

fn not_found() -> Response {
    Response::json_error(404, "not_found")
}

fn media_type(value: &str) -> &str {
    value.split(';').next().unwrap_or("").trim()
}

fn parse_form_params(input: &str) -> Result<Vec<(String, String)>, Rejection> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (key, value) in url::form_urlencoded::parse(input.as_bytes()) {
        let key = key.into_owned();
        if !seen.insert(key.clone()) {
            return Err(Rejection::DuplicateParameter);
        }
        out.push((key, value.into_owned()));
    }
    Ok(out)
}

fn param<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn auth_request_from(params: &[(String, String)]) -> AuthRequest {
    AuthRequest {
        response_type: param(params, "response_type").unwrap_or("").to_owned(),
        client_id: param(params, "client_id").unwrap_or("").to_owned(),
        redirect_uri: param(params, "redirect_uri").unwrap_or("").to_owned(),
        code_challenge: param(params, "code_challenge").unwrap_or("").to_owned(),
        code_challenge_method: param(params, "code_challenge_method")
            .unwrap_or("")
            .to_owned(),
        state: param(params, "state").unwrap_or("").to_owned(),
        resource: param(params, "resource").map(str::to_owned),
    }
}

fn log_reject(context: &GatewayContext, phase: &str, rejection: Rejection) {
    context.log.record(
        phase,
        &[
            ("accepted", json!(false)),
            ("reason", json!(rejection.reason())),
        ],
    );
}

fn log_failure(context: &GatewayContext, phase: &str, failure: Failure) {
    context.log.record(
        phase,
        &[
            ("accepted", json!(false)),
            ("reason", json!(failure.reason())),
        ],
    );
}

// Local route validation, OAuth state reads/writes and proof predicates all
// run off the async socket workers. Admission is awaited before forwarding;
// the proxy still enforces live authorization at each dispatch/result boundary.
async fn handle_request(
    context: Arc<GatewayContext>,
    head: RequestHead,
    body: Vec<u8>,
) -> Response {
    let proxy = Arc::clone(&context.proxy);
    // Bind pairing writes to the epoch at ingress, before blocking queue,
    // hosted proof work or other transactions can delay this request.
    let admitted_epoch = context.revoke_epoch.load(Ordering::Acquire);
    let admitted_pairing_epoch = context.store.current_pairing_epoch();
    match tokio::task::spawn_blocking(move || {
        prepare_request(
            &context,
            &head,
            body,
            admitted_epoch,
            admitted_pairing_epoch,
        )
    })
    .await
    {
        Ok(Ok((request, authority))) => {
            let tailscale = authority.tailscale.clone();
            let response = proxy.forward_authenticated(request, authority).await;
            if let Some(gate) = tailscale
                && !tokio::task::spawn_blocking(move || gate.active())
                    .await
                    .unwrap_or(false)
            {
                return not_found();
            }
            proxy_response(response)
        }
        Ok(Err(response)) => response,
        Err(_) => Response::json_error(500, "admission_failed"),
    }
}

fn zrok_not_found() -> Response {
    Response::empty(404)
        .with_header("Cache-Control", "no-store")
        .with_header("X-Content-Type-Options", "nosniff")
}

fn prepare_request(
    context: &GatewayContext,
    head: &RequestHead,
    body: Vec<u8>,
    admitted_epoch: u64,
    admitted_pairing_epoch: u64,
) -> Result<(ProxyRequest, AuthenticatedProxyAuthority), Response> {
    let info = &context.info;
    if info.guarded_host().is_some() || context.tailscale.is_some() {
        let hosts = head.headers.all("host");
        let host = hosts.first().map(|value| value.to_ascii_lowercase());
        let local = format!("127.0.0.1:{}", context.port);
        let host_ok = hosts.len() == 1
            && host.as_deref().is_some_and(|value| {
                if context.tailscale.is_some() {
                    info.public_origin()
                        .strip_prefix("https://")
                        .is_some_and(|origin| {
                            value == origin
                                || (info.is_mounted() && value == format!("{origin}:443"))
                        })
                        || value == local
                } else {
                    info.guarded_host().is_some_and(|guarded| {
                        value == guarded || value == format!("{guarded}:443")
                    }) || (info.is_mounted() && value == local)
                }
            });
        if !host_ok {
            return Err(Response::json_error(403, "invalid_host"));
        }
        if head.headers.count("authorization") > 1 || head.headers.count("origin") > 1 {
            return Err(Response::json_error(403, "invalid_headers"));
        }
        let endpoint = head.target.split('?').next().unwrap_or("");
        if (endpoint == "/mcp" || endpoint == "/token") && head.headers.count("origin") > 0 {
            return Err(Response::json_error(403, "browser_origin"));
        }
    }
    if !head.target.starts_with('/')
        || head.target.starts_with("//")
        || head.target.len() > MAX_TARGET_BYTES
    {
        return Err(not_found());
    }
    let Ok(base) = Url::parse(info.issuer()) else {
        return Err(not_found());
    };
    let Ok(url) = base.join(&head.target) else {
        return Err(not_found());
    };
    let raw_path = head.target.split('?').next().unwrap_or("");
    if url.origin().ascii_serialization() != info.public_origin()
        || url.path() != raw_path
        || head.target.contains('#')
    {
        return Err(not_found());
    }
    if let Some(gate) = &context.tailscale
        && let Some(response) = gate.intercept(head, !body.is_empty())
    {
        return Err(response);
    }
    let path = url.path().to_owned();
    let query = url.query().map(str::to_owned);
    let mut route_authority = None;
    let mut authentication = None;
    if let Some(zrok) = &context.zrok {
        let request = ZrokRequest {
            method: &head.method,
            // The one-time challenge is bound to the exact request target,
            // including *absence* of a query, not a normalized URL path.
            path: &head.target,
            has_authorization: head.headers.count("authorization") > 0,
            has_cookie: head.headers.count("cookie") > 0,
            has_origin: head.headers.count("origin") > 0,
        };
        // Capture the exact request/generation without disk I/O under the
        // admission mutex. A slow proof cannot serialize other requests or
        // prevent the owner withdrawing the generation.
        let prepared = zrok
            .lock()
            .ok()
            .and_then(|gate| gate.prepare_serve(&request));
        let Some(mut prepared) = prepared else {
            return Err(zrok_not_found());
        };
        // MCP bearer validation itself checks the current PairingGrant.
        // Run it before evaluating the route proof, once both structural
        // admission and its exact request are known. Withhold auth errors
        // until the hosted route has independently passed its proof.
        if path == "/mcp" {
            authentication = Some(authenticate_mcp(context, head));
        }
        let grant_checked = authentication
            .as_ref()
            .is_some_and(|auth| auth.status == VerifyStatus::Valid);
        if (!grant_checked && !context.store.grant_current()) || !prepared.is_current() {
            return Err(zrok_not_found());
        }
        route_authority = prepared.forward_authority();
        let challenge_authority = prepared.challenge_authority();
        let decision = zrok.lock().map_or(ZrokServeDecision::NotFound, |mut gate| {
            gate.commit_serve(prepared)
        });
        match decision {
            ZrokServeDecision::ChallengeServed { response } => {
                // Rare one-time challenge: do not disclose the stored value
                // if the owner withdrew proof while we committed its use.
                if challenge_authority
                    .as_ref()
                    .is_none_or(|authority| !authority.is_current())
                {
                    return Err(zrok_not_found());
                }
                return Err(Response::text(200, response)
                    .with_header("Cache-Control", "no-store")
                    .with_header("X-Content-Type-Options", "nosniff")
                    .with_header("Referrer-Policy", "no-referrer"));
            }
            ZrokServeDecision::NotFound => return Err(zrok_not_found()),
            ZrokServeDecision::Forward => {
                // Publication may be withdrawn before structural commit.
                // This check only checks publication and generation, not a
                // duplicate disk proof. The Core still checks full authority
                // before any native command/HTTP write and result disclosure.
                if route_authority
                    .as_ref()
                    .is_none_or(|authority| !authority.publication_is_current())
                {
                    return Err(zrok_not_found());
                }
            }
        }
    }
    // Non-MCP OAuth and metadata do not enter the guarded Core proxy.
    // Revalidate their proof after structural commit, outside the mutex.
    if path != "/mcp"
        && route_authority
            .as_ref()
            .is_some_and(|proof| !proof.is_current())
    {
        return Err(zrok_not_found());
    }
    let phase = match (head.method.as_str(), path.as_str()) {
        ("GET", "/authorize")
        | ("POST", "/authorize")
        | ("POST", "/register")
        | ("POST", "/token") => {
            format!("{} {}", head.method, path)
        }
        _ => "unknown".to_owned(),
    };
    if head.method == "GET" && query.is_none() && info.resource_paths().contains(&path.as_str()) {
        return Err(Response::json(
            200,
            &json!({
                "resource": info.resource(),
                "authorization_servers": [info.issuer()],
                "scopes_supported": ["mcp"],
                "bearer_methods_supported": ["header"],
            }),
        ));
    }
    if head.method == "GET"
        && query.is_none()
        && info.authorization_server_paths().contains(&path.as_str())
    {
        let mut metadata = json!({
            "issuer": info.issuer(),
            "authorization_endpoint": format!("{}/authorize", info.issuer()),
            "token_endpoint": format!("{}/token", info.issuer()),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": info.methods(),
            "scopes_supported": ["mcp"],
        });
        if !info.confidential() {
            metadata["registration_endpoint"] = json!(format!("{}/register", info.issuer()));
        }
        return Err(Response::json(200, &metadata));
    }
    if head.method == "POST" && path == "/register" && query.is_none() {
        if info.confidential() {
            return Err(not_found());
        }
        return Err(pairing_response(
            context,
            admitted_pairing_epoch,
            true,
            false,
            || handle_register(context, head, &body, &phase, admitted_pairing_epoch),
        ));
    }
    if head.method == "GET" && path == "/authorize" {
        return Err(pairing_response(
            context,
            admitted_pairing_epoch,
            true,
            false,
            || handle_authorize_get(context, query.as_deref(), &phase, admitted_pairing_epoch),
        ));
    }
    if head.method == "POST" && path == "/authorize" && query.is_none() {
        return Err(pairing_response(
            context,
            admitted_pairing_epoch,
            true,
            false,
            || handle_authorize_post(context, head, &body, &phase, admitted_pairing_epoch),
        ));
    }
    if head.method == "POST" && path == "/token" && query.is_none() {
        return Err(pairing_response(
            context,
            admitted_epoch,
            false,
            true,
            || handle_token(context, head, &body, &phase, admitted_epoch),
        ));
    }
    if path == "/mcp" {
        return prepare_mcp(
            context,
            head,
            body,
            route_authority,
            authentication.unwrap_or_else(|| authenticate_mcp(context, head)),
        );
    }
    Err(not_found())
}

// The store performs the actual serialized transaction. If revocation is
// announced while a response is being prepared, withhold credentials, codes
// and consent content rather than return success from a retired pairing.
fn pairing_response(
    context: &GatewayContext,
    epoch: u64,
    pairing: bool,
    token: bool,
    response: impl FnOnce() -> Response,
) -> Response {
    let rejected = || {
        Response::json_error(
            400,
            if token {
                "invalid_grant"
            } else {
                "invalid_request"
            },
        )
    };
    let current = || {
        if pairing {
            context.store.pairing_epoch_current(epoch)
        } else {
            context.store.epoch_current(epoch)
        }
    };
    if !current()
        || context
            .tailscale
            .as_ref()
            .is_some_and(|gate| !gate.active())
    {
        return rejected();
    }
    let response = response();
    if !current()
        || context
            .tailscale
            .as_ref()
            .is_some_and(|gate| !gate.active())
    {
        return rejected();
    }
    response
}

fn handle_register(
    context: &GatewayContext,
    head: &RequestHead,
    body: &[u8],
    phase: &str,
    admitted_pairing_epoch: u64,
) -> Response {
    let content_type = head.headers.get("content-type").unwrap_or("");
    if !media_type(content_type).eq_ignore_ascii_case("application/json") {
        log_reject(context, phase, Rejection::MetadataInvalid);
        return Response::json_error(400, "invalid_request");
    }
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        log_reject(context, phase, Rejection::MetadataInvalid);
        return Response::json_error(400, "invalid_request");
    };
    let redirects_valid = value
        .get("redirect_uris")
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().all(Value::is_string));
    let redirects: Vec<String> = if redirects_valid {
        value
            .get("redirect_uris")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let auth_method = value
        .get("token_endpoint_auth_method")
        .and_then(Value::as_str)
        .unwrap_or("client_secret_basic");
    context.log.record(
        phase,
        &[
            ("redirectCount", json!(redirects.len().min(10))),
            (
                "allowedCount",
                json!(
                    redirects
                        .iter()
                        .take(10)
                        .filter(|value| google_callback(value))
                        .count()
                ),
            ),
            (
                "authMethodSupported",
                json!(context.info.supports_method(auth_method)),
            ),
        ],
    );
    if !redirects_valid
        || redirects.is_empty()
        || redirects.len() > 10
        || !context.info.supports_method(auth_method)
    {
        log_reject(context, phase, Rejection::MetadataInvalid);
        return Response::json_error(400, "invalid_request");
    }
    match context
        .store
        .register_at_epoch(&redirects, auth_method, admitted_pairing_epoch)
    {
        Ok(client) => {
            context.log.record(phase, &[("accepted", json!(true))]);
            let mut response = json!({
                "client_id": client.client_id,
                "redirect_uris": redirects,
                "token_endpoint_auth_method": client.auth_method,
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"],
            });
            if !client.client_secret.is_empty() {
                response["client_secret"] = json!(client.client_secret);
                response["client_secret_expires_at"] = json!(0);
            }
            Response::json(201, &response)
        }
        Err(failure) => {
            log_failure(context, phase, failure);
            Response::json_error(400, "invalid_request")
        }
    }
}

fn handle_authorize_get(
    context: &GatewayContext,
    query: Option<&str>,
    phase: &str,
    admitted_pairing_epoch: u64,
) -> Response {
    let Some(query) = query else {
        log_reject(context, phase, Rejection::AuthorizationInvalid);
        return Response::json_error(400, "invalid_request");
    };
    let params = match parse_form_params(query) {
        Ok(params) => params,
        Err(rejection) => {
            log_reject(context, phase, rejection);
            return Response::json_error(400, "invalid_request");
        }
    };
    let request = auth_request_from(&params);
    let checks = match context.store.inspect_authorization(&request) {
        Ok(checks) => checks,
        Err(error) => {
            log_failure(context, phase, Failure::State(error));
            return Response::json_error(400, "invalid_request");
        }
    };
    context.log.record(
        phase,
        &[
            ("hasClient", json!(!request.client_id.is_empty())),
            ("hasState", json!(!request.state.is_empty())),
            ("hasChallenge", json!(!request.code_challenge.is_empty())),
            (
                "callbackAllowed",
                json!(google_callback(&request.redirect_uri)),
            ),
            ("hasResource", json!(request.resource.is_some())),
            ("pkceS256", json!(request.code_challenge_method == "S256")),
            ("responseCode", json!(request.response_type == "code")),
            ("windowActive", json!(checks.window_active)),
            ("clientMatches", json!(checks.client_matches)),
            ("callbackMatches", json!(checks.callback_matches)),
            ("pkceShape", json!(checks.pkce_shape)),
            (
                "resourceMatches",
                json!(request.resource.is_some() && checks.resource_matches),
            ),
            ("stateValid", json!(checks.state_valid)),
        ],
    );
    let rejection = if request.response_type != "code" {
        Some(Rejection::ResponseTypeInvalid)
    } else if !google_callback(&request.redirect_uri) {
        Some(Rejection::CallbackNotAllowed)
    } else if !checks.window_active {
        Some(Rejection::WindowInactive)
    } else if !checks.client_matches {
        Some(Rejection::ClientMismatch)
    } else if !checks.callback_matches {
        Some(Rejection::CallbackMismatch)
    } else if !checks.pkce_shape {
        Some(Rejection::PkceShape)
    } else if !checks.resource_matches {
        Some(Rejection::ResourceMismatch)
    } else if !checks.state_valid {
        Some(Rejection::StateInvalid)
    } else {
        None
    };
    if let Some(rejection) = rejection {
        context
            .store
            .note_authorize_rejection(admitted_pairing_epoch, rejection);
        log_reject(context, phase, rejection);
        return Response::json_error(400, "invalid_request");
    }
    let now = (context.clock)();
    let confirmation = make_confirmation(&context.form_key, &request, now);
    context.log.record(phase, &[("accepted", json!(true))]);
    Response::html(
        200,
        approval_form(&context.info, &request, &confirmation, false),
        FORM_POLICY,
    )
}

fn handle_authorize_post(
    context: &GatewayContext,
    head: &RequestHead,
    body: &[u8],
    phase: &str,
    admitted_pairing_epoch: u64,
) -> Response {
    let origins = head.headers.all("origin");
    let origin_mode = match origins.first() {
        None => "absent",
        Some(value) if *value == "null" => "null",
        Some(value) if *value == context.info.public_origin() => "same",
        Some(_) => "other",
    };
    context
        .log
        .record(phase, &[("originMode", json!(origin_mode))]);
    let origin_ok = origins.len() <= 1
        && if context.info.is_zrok() || context.tailscale.is_some() {
            origins.len() == 1 && origins[0] == context.info.public_origin()
        } else {
            origins.is_empty() || origins[0] == context.info.public_origin() || origins[0] == "null"
        };
    if !origin_ok {
        log_reject(context, phase, Rejection::OriginInvalid);
        return Response::json_error(400, "invalid_request");
    }
    let Ok(body_text) = std::str::from_utf8(body) else {
        log_reject(context, phase, Rejection::InvalidRequest);
        return Response::json_error(400, "invalid_request");
    };
    let params = match parse_form_params(body_text) {
        Ok(params) => params,
        Err(rejection) => {
            log_reject(context, phase, rejection);
            return Response::json_error(400, "invalid_request");
        }
    };
    let request = auth_request_from(&params);
    let now = (context.clock)();
    let confirmation_present = param(&params, "confirmation").is_some();
    let confirmation_valid = verify_confirmation(
        &context.form_key,
        &request,
        param(&params, "confirmation"),
        now,
    );
    let checks = match context.store.inspect_authorization(&request) {
        Ok(checks) => checks,
        Err(error) => {
            log_failure(context, phase, Failure::State(error));
            return Response::json_error(400, "invalid_request");
        }
    };
    context.log.record(
        phase,
        &[
            ("hasClient", json!(!request.client_id.is_empty())),
            ("hasState", json!(!request.state.is_empty())),
            ("hasChallenge", json!(!request.code_challenge.is_empty())),
            (
                "callbackAllowed",
                json!(google_callback(&request.redirect_uri)),
            ),
            (
                "hasPin",
                json!(param(&params, "pin").is_some_and(|pin| !pin.is_empty())),
            ),
            ("confirmationPresent", json!(confirmation_present)),
            ("confirmationValid", json!(confirmation_valid)),
            ("responseCode", json!(request.response_type == "code")),
            ("windowActive", json!(checks.window_active)),
            ("clientMatches", json!(checks.client_matches)),
            ("callbackMatches", json!(checks.callback_matches)),
            ("pkceShape", json!(checks.pkce_shape)),
            (
                "resourceMatches",
                json!(request.resource.is_some() && checks.resource_matches),
            ),
            ("stateValid", json!(checks.state_valid)),
        ],
    );
    if !confirmation_valid
        || request.response_type != "code"
        || !google_callback(&request.redirect_uri)
    {
        let rejection = if !confirmation_valid {
            Rejection::ConfirmationInvalid
        } else if request.response_type != "code" {
            Rejection::ResponseTypeInvalid
        } else {
            Rejection::CallbackNotAllowed
        };
        log_reject(context, phase, rejection);
        return Response::json_error(400, "invalid_request");
    }
    let pin = param(&params, "pin").unwrap_or("");
    match context
        .store
        .authorize_at_epoch(&request, pin, admitted_pairing_epoch)
    {
        Ok(code) => {
            context.log.record(phase, &[("accepted", json!(true))]);
            let Ok(mut next) = Url::parse(&request.redirect_uri) else {
                return Response::json_error(400, "invalid_request");
            };
            next.query_pairs_mut()
                .append_pair("code", &code)
                .append_pair("state", &request.state);
            Response::html(200, approved_page(next.as_str()), APPROVED_POLICY)
        }
        Err(failure) => {
            if let Failure::Rejected(reason) = failure {
                context
                    .store
                    .note_authorize_rejection(admitted_pairing_epoch, reason);
            }
            log_failure(context, phase, failure);
            if context.pin_style == PinStyle::Grouped
                && matches!(
                    failure,
                    Failure::Rejected(Rejection::PinInvalid | Rejection::PinLocked)
                )
            {
                let confirmation = make_confirmation(&context.form_key, &request, now);
                return Response::html(
                    400,
                    approval_form(&context.info, &request, &confirmation, true),
                    FORM_POLICY,
                );
            }
            Response::json_error(400, "invalid_request")
        }
    }
}

fn valid_basic_header(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() > 6
        && bytes[..6].eq_ignore_ascii_case(b"Basic ")
        && bytes[6..]
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='))
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[index + 1] as char).to_digit(16)?;
            let lo = (bytes[index + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn token_log(
    context: &GatewayContext,
    phase: &str,
    fields: &[(&str, Value)],
    accepted: bool,
    reason: Option<&str>,
) {
    let mut all: Vec<(&str, Value)> = fields.to_vec();
    all.push(("accepted", json!(accepted)));
    if let Some(reason) = reason {
        all.push(("reason", json!(reason)));
    }
    context.log.record(phase, &all);
}

fn token_failure(
    context: &GatewayContext,
    phase: &str,
    fields: &[(&str, Value)],
    failure: Failure,
) -> Response {
    token_log(context, phase, fields, false, Some(failure.reason()));
    match failure {
        Failure::Rejected(Rejection::AuthInvalid) => Response::json_error(401, "invalid_client"),
        Failure::Rejected(Rejection::GrantUnsupported) => {
            Response::json_error(400, "unsupported_grant_type")
        }
        Failure::Rejected(_) => Response::json_error(400, "invalid_grant"),
        Failure::State(_) => Response::json_error(400, "invalid_request"),
    }
}

fn handle_token(
    context: &GatewayContext,
    head: &RequestHead,
    body: &[u8],
    phase: &str,
    admitted_epoch: u64,
) -> Response {
    let Ok(body_text) = std::str::from_utf8(body) else {
        log_reject(context, phase, Rejection::InvalidRequest);
        return Response::json_error(400, "invalid_request");
    };
    let params = match parse_form_params(body_text) {
        Ok(params) => params,
        Err(rejection) => {
            log_reject(context, phase, rejection);
            return Response::json_error(400, "invalid_request");
        }
    };
    let grant_code = param(&params, "grant_type") == Some("authorization_code");
    let grant_refresh = param(&params, "grant_type") == Some("refresh_token");
    let fields: Vec<(&str, Value)> = vec![
        ("codeGrant", json!(grant_code)),
        ("refreshGrant", json!(grant_refresh)),
        (
            "hasVerifier",
            json!(param(&params, "code_verifier").is_some()),
        ),
        ("hasClient", json!(param(&params, "client_id").is_some())),
        ("basic", json!(head.headers.get("authorization").is_some())),
    ];
    let mut mode = if param(&params, "client_secret").is_some() {
        "client_secret_post"
    } else {
        "none"
    };
    let mut client = param(&params, "client_id").unwrap_or("").to_owned();
    let mut secret = param(&params, "client_secret").unwrap_or("").to_owned();
    if let Some(authorization) = head.headers.get("authorization") {
        if param(&params, "client_secret").is_some()
            || param(&params, "client_id").is_some()
            || !valid_basic_header(authorization)
        {
            token_log(
                context,
                phase,
                &fields,
                false,
                Some(Rejection::AuthInvalid.reason()),
            );
            return Response::json_error(401, "invalid_client");
        }
        let Some(decoded) = base64_standard_decode(authorization[6..].trim()) else {
            token_log(
                context,
                phase,
                &fields,
                false,
                Some(Rejection::AuthInvalid.reason()),
            );
            return Response::json_error(401, "invalid_client");
        };
        let Ok(text) = String::from_utf8(decoded) else {
            token_log(
                context,
                phase,
                &fields,
                false,
                Some(Rejection::AuthInvalid.reason()),
            );
            return Response::json_error(401, "invalid_client");
        };
        let Some((raw_client, raw_secret)) = text.split_once(':') else {
            token_log(
                context,
                phase,
                &fields,
                false,
                Some(Rejection::AuthInvalid.reason()),
            );
            return Response::json_error(401, "invalid_client");
        };
        if raw_client.is_empty() {
            token_log(
                context,
                phase,
                &fields,
                false,
                Some(Rejection::AuthInvalid.reason()),
            );
            return Response::json_error(401, "invalid_client");
        }
        let (Some(decoded_client), Some(decoded_secret)) =
            (percent_decode(raw_client), percent_decode(raw_secret))
        else {
            token_log(
                context,
                phase,
                &fields,
                false,
                Some(Rejection::AuthInvalid.reason()),
            );
            return Response::json_error(401, "invalid_client");
        };
        client = decoded_client;
        secret = decoded_secret;
        mode = "client_secret_basic";
    }
    if !context.info.supports_method(mode) || (context.info.is_zrok() && secret.is_empty()) {
        token_log(
            context,
            phase,
            &fields,
            false,
            Some(Rejection::AuthInvalid.reason()),
        );
        return Response::json_error(401, "invalid_client");
    }
    if grant_code {
        let request = ExchangeRequest {
            client_id: client,
            client_secret: secret,
            auth_method: mode.to_owned(),
            code: param(&params, "code").unwrap_or("").to_owned(),
            verifier: param(&params, "code_verifier").unwrap_or("").to_owned(),
            redirect_uri: param(&params, "redirect_uri").unwrap_or("").to_owned(),
            resource: param(&params, "resource").map(str::to_owned),
        };
        return match context.store.exchange_at_epoch(&request, admitted_epoch) {
            Ok(tokens) => {
                token_log(context, phase, &fields, true, None);
                Response::json(200, &serde_json::to_value(&tokens).unwrap_or(Value::Null))
            }
            Err(failure) => token_failure(context, phase, &fields, failure),
        };
    }
    if grant_refresh {
        let request = RefreshRequest {
            client_id: client,
            client_secret: secret,
            auth_method: mode.to_owned(),
            token: param(&params, "refresh_token").unwrap_or("").to_owned(),
            resource: param(&params, "resource").map(str::to_owned),
        };
        return match context.store.refresh_at_epoch(&request, admitted_epoch) {
            Ok(tokens) => {
                token_log(context, phase, &fields, true, None);
                Response::json(200, &serde_json::to_value(&tokens).unwrap_or(Value::Null))
            }
            Err(failure) => token_failure(context, phase, &fields, failure),
        };
    }
    token_log(
        context,
        phase,
        &fields,
        false,
        Some(Rejection::GrantUnsupported.reason()),
    );
    Response::json_error(400, "unsupported_grant_type")
}

fn parse_bearer(value: &str) -> Option<&str> {
    let bytes = value.as_bytes();
    if bytes.len() <= 7 || !bytes[..7].eq_ignore_ascii_case(b"Bearer ") {
        return None;
    }
    let token = &value[7..];
    if (43..=256).contains(&token.len())
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        Some(token)
    } else {
        None
    }
}

struct McpAuthentication {
    admitted_epoch: u64,
    status: VerifyStatus,
    principal: Option<String>,
    access_digest: Option<String>,
}

fn authenticate_mcp(context: &GatewayContext, head: &RequestHead) -> McpAuthentication {
    let admitted_epoch = context.revoke_epoch.load(Ordering::Acquire);
    let digest = head
        .headers
        .get("authorization")
        .and_then(parse_bearer)
        .map(|token| digest_b64(token.as_bytes()));
    let (status, principal) = match digest.as_deref() {
        Some(digest) => context
            .store
            .authenticate_digest(Some(digest))
            .unwrap_or((VerifyStatus::Invalid, None)),
        None => (VerifyStatus::Invalid, None),
    };
    McpAuthentication {
        admitted_epoch,
        status,
        principal,
        access_digest: digest,
    }
}

fn prepare_mcp(
    context: &GatewayContext,
    head: &RequestHead,
    body: Vec<u8>,
    route_authority: Option<ZrokForwardAuthority>,
    authentication: McpAuthentication,
) -> Result<(ProxyRequest, AuthenticatedProxyAuthority), Response> {
    let McpAuthentication {
        admitted_epoch,
        status,
        principal,
        access_digest,
    } = authentication;
    let authorization = head.headers.get("authorization");
    if status != VerifyStatus::Valid
        || admitted_epoch & 1 != 0
        || context.revoke_epoch.load(Ordering::Acquire) != admitted_epoch
        || !context.listener_live.load(Ordering::Acquire)
    {
        if authorization.is_some() {
            let reason = match status {
                VerifyStatus::AccessExpired => "accessExpired",
                VerifyStatus::RefreshExpired => "refreshExpired",
                _ => "invalidToken",
            };
            context.log.record(
                "POST /mcp",
                &[("accepted", json!(false)), ("reason", json!(reason))],
            );
        }
        let challenge = format!(
            "Bearer resource_metadata=\"{}\", error=\"invalid_token\"",
            context.info.resource_metadata_url()
        );
        return Err(
            Response::json_error(401, "invalid_token").with_header("WWW-Authenticate", challenge)
        );
    }
    let (Some(principal), Some(access_digest)) = (principal, access_digest) else {
        return Err(Response::json_error(401, "invalid_token"));
    };
    if head.method != "POST" {
        return Err(Response::empty(405).with_header("Allow", "POST"));
    }
    let content_type = head.headers.get("content-type").unwrap_or("");
    if !media_type(content_type).eq_ignore_ascii_case("application/json") {
        return Err(Response::json_error(415, "unsupported_media_type"));
    }
    if serde_json::from_slice::<Value>(&body).is_err() {
        return Err(Response::json_error(400, "invalid_body"));
    }
    let headers: Vec<(String, String)> = head
        .headers
        .entries()
        .iter()
        .filter(|(name, _)| name != "authorization" && name != "cookie")
        .cloned()
        .collect();
    // The hosted proof was checked after token validation in prepare_request.
    // Its receipt remains attached to every later live dispatch/result check.
    if context.zrok.is_some() && route_authority.is_none() {
        return Err(Response::json_error(401, "invalid_token"));
    }
    let authority = AuthenticatedProxyAuthority {
        principal: principal.clone(),
        access_digest,
        store: Arc::clone(&context.store),
        listener_live: Arc::clone(&context.listener_live),
        revoke_epoch: Arc::clone(&context.revoke_epoch),
        admitted_epoch,
        retired: Arc::new(AtomicBool::new(false)),
        lifetime_retired: Arc::new(AtomicBool::new(false)),
        tailscale: context.tailscale.clone(),
        zrok: route_authority,
    };
    let request = ProxyRequest {
        method: head.method.clone(),
        path: "/mcp".to_owned(),
        headers,
        body,
        principal,
    };
    Ok((request, authority))
}

fn proxy_response(response: ProxyResponse) -> Response {
    let mut out = Response {
        status: response.status,
        headers: Vec::new(),
        body: response.body,
    };
    if let Some(content_type) = response.content_type {
        out.headers.push(("Content-Type".to_owned(), content_type));
    }
    for (name, value) in response.headers {
        if !out
            .headers
            .iter()
            .any(|(existing, _)| existing.eq_ignore_ascii_case(&name))
        {
            out.headers.push((name, value));
        }
    }
    out
}

fn confirmation_mac(key: &[u8; 32], request: &AuthRequest, expires: &str) -> String {
    let payload = serde_json::to_string(&[
        expires,
        request.response_type.as_str(),
        request.client_id.as_str(),
        request.redirect_uri.as_str(),
        request.code_challenge.as_str(),
        request.code_challenge_method.as_str(),
        request.state.as_str(),
        request.resource.as_deref().unwrap_or(""),
    ])
    .unwrap_or_default();
    base64url_encode(&hmac_sha256(key, payload.as_bytes()))
}

fn make_confirmation(key: &[u8; 32], request: &AuthRequest, now: u64) -> String {
    let expires = (now + CONFIRMATION_TTL_MS).to_string();
    format!("{expires}.{}", confirmation_mac(key, request, &expires))
}

fn verify_confirmation(
    key: &[u8; 32],
    request: &AuthRequest,
    value: Option<&str>,
    now: u64,
) -> bool {
    let Some(value) = value else {
        return false;
    };
    let Some((expires, mac)) = value.split_once('.') else {
        return false;
    };
    if expires.len() != 13 || !expires.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let Ok(expires_at) = expires.parse::<u64>() else {
        return false;
    };
    if now >= expires_at {
        return false;
    }
    let expected = confirmation_mac(key, request, expires);
    ct_eq(mac.as_bytes(), expected.as_bytes())
}

fn escape_html(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn approval_form(
    info: &RouteInfo,
    request: &AuthRequest,
    confirmation: &str,
    retry: bool,
) -> String {
    let mut hidden = String::new();
    let fields = [
        ("response_type", Some(request.response_type.as_str())),
        ("client_id", Some(request.client_id.as_str())),
        ("redirect_uri", Some(request.redirect_uri.as_str())),
        ("code_challenge", Some(request.code_challenge.as_str())),
        (
            "code_challenge_method",
            Some(request.code_challenge_method.as_str()),
        ),
        ("state", Some(request.state.as_str())),
        ("resource", request.resource.as_deref()),
    ];
    for (name, value) in fields {
        if let Some(value) = value {
            hidden.push_str(&format!(
                "<input type=\"hidden\" name=\"{name}\" value=\"{}\">",
                escape_html(value)
            ));
        }
    }
    let hint = if retry {
        "<p role=\"alert\">ComGu could not approve this request. Paste the Pairing code, not the Client Secret. If the code expired, start again in Setup.</p>"
    } else {
        ""
    };
    format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>ComGu pairing</title><h1>Connect Gemini to your approved ComGu workspace</h1><p>Gemini can use only the workspace tools you enabled. Reading permission allows Gemini to read text and view supported image files inside the folders you shared for reading. Edit permission allows updates to existing files in explicitly Edit-shared folders, using only available workspace tools. It does not grant creation, moves or deletion. Other folders and chat sessions stay private. Desktop access requires separate owner approval.</p>{hint}<p>Enter the pairing code shown in ComGu on your Windows computer.</p><form method=\"post\" action=\"{}\">{hidden}<input type=\"hidden\" name=\"confirmation\" value=\"{}\"><label>Pairing code <input type=\"password\" name=\"pin\" autocomplete=\"off\" required></label><button>Approve once</button></form></html>",
        escape_html(&info.form_action()),
        escape_html(confirmation)
    )
}

fn approved_page(next_href: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>ComGu approved</title><h1>ComGu approval accepted</h1><p>Return to Gemini to complete the connection. Do not submit the pairing code again.</p><p><a id=\"continue\" href=\"{}\" rel=\"noreferrer\">Continue to Gemini</a></p></html>",
        escape_html(next_href)
    )
}

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
pub(crate) mod authority_fixture;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_owner_records_keep_oauth_closed_until_intent_and_resume_after_reproof() {
        // Same real fixed port sequentially: historical one-shot + opt-in v2.
        for persistent in [false, true] {
            check_typed_owner_resume(persistent);
        }
    }

    fn check_typed_owner_resume(persistent: bool) {
        use super::authority_fixture as fixture;
        use crate::{HostedOwnerRecord as Record, HostedOwnerRecords};

        // Synthetic typed storage for protocol dispatch only. The real
        // Windows native record implementation has its own NTFS fixtures.
        #[derive(Default)]
        struct Records {
            data: Mutex<[Option<Vec<u8>>; 4]>,
            refuse_resume: AtomicBool,
        }
        impl fmt::Debug for Records {
            fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("SyntheticOwnerRecords")
            }
        }
        fn index(record: Record) -> usize {
            match record {
                Record::Pairing => 0,
                Record::Route => 1,
                Record::Resume => 2,
                Record::Log => 3,
            }
        }
        impl HostedOwnerRecords for Records {
            fn read(&self, record: Record) -> Result<Option<Vec<u8>>, StateError> {
                Ok(self.data.lock().unwrap()[index(record)].clone())
            }
            fn replace(&self, record: Record, bytes: &[u8]) -> Result<(), StateError> {
                if record == Record::Resume && self.refuse_resume.load(Ordering::Acquire) {
                    return Err(StateError::Io);
                }
                self.data.lock().unwrap()[index(record)] = Some(bytes.to_vec());
                Ok(())
            }
            fn append_log(&self, line: &[u8]) -> Result<(), StateError> {
                self.data.lock().unwrap()[index(Record::Log)]
                    .get_or_insert_with(Vec::new)
                    .extend_from_slice(line);
                Ok(())
            }
        }
        let records = Arc::new(Records::default());
        let publication = Arc::new(AtomicBool::new(false));
        let dir = fixture::TempDir::new("typed-owner-records");
        let clock = fixture::TestClock::new(1_700_000_000_000);
        let proxy = fixture::StubProxy::new();
        assert!(matches!(
            RunningGateway::start_owner_zrok_with_records(
                GatewayConfig::new(
                    RouteSpec::Zrok2 {
                        issuer: fixture::ZROK_ISSUER.into()
                    },
                    0,
                    dir.path()
                ),
                proxy.clone().into_proxy(),
                Arc::new(|| true),
                records.clone()
            ),
            Err(GatewayError::InvalidRoute)
        ));
        // The production typed constructor accepts only the fixed zrok port,
        // not a generic manual/Tailscale route or ephemeral listener.
        assert!(matches!(
            RunningGateway::start_owner_zrok_with_records(
                GatewayConfig::new(
                    RouteSpec::Manual {
                        issuer: fixture::MANUAL_ISSUER.into()
                    },
                    ZROK_LOOPBACK_PORT,
                    dir.path()
                ),
                proxy.clone().into_proxy(),
                Arc::new(|| true),
                records.clone()
            ),
            Err(GatewayError::InvalidRoute)
        ));
        let start = || {
            let gate = publication.clone();
            // Actual production fixed-loopback constructor, synthetic typed
            // storage only. No external DNS, share, or live provider.
            RunningGateway::start_owner_zrok_with_records(
                GatewayConfig::new(
                    RouteSpec::Zrok2 {
                        issuer: fixture::ZROK_ISSUER.into(),
                    },
                    ZROK_LOOPBACK_PORT,
                    dir.path(),
                )
                .with_clock(clock.clock()),
                proxy.clone().into_proxy(),
                Arc::new(move || gate.load(Ordering::Acquire)),
                records.clone(),
            )
            .unwrap()
        };
        let prove = |gateway: &RunningGateway, client: &fixture::TestClient| {
            let challenge = gateway.zrok_begin_proof().unwrap();
            let response = client.get_with(&challenge.path, fixture::ZROK_HEADERS);
            assert_eq!(response.status, 200);
            assert_eq!(response.text(), challenge.response);
            gateway.zrok_complete_proof(true).unwrap();
        };
        let gateway = start();
        assert_eq!(gateway.port(), ZROK_LOOPBACK_PORT);
        let client = fixture::TestClient::new(gateway.port());
        prove(&gateway, &client);
        records.refuse_resume.store(true, Ordering::Release);
        assert!(gateway.connect_zrok("docs", "test-scope", 3).is_err());
        assert!(records.read(Record::Route).unwrap().is_some());
        assert!(records.read(Record::Resume).unwrap().is_none());
        assert!(!gateway.zrok_ready());
        assert_eq!(
            client
                .get_with(
                    "/.well-known/oauth-authorization-server",
                    fixture::ZROK_HEADERS
                )
                .status,
            404
        );
        records.refuse_resume.store(false, Ordering::Release);
        gateway
            .connect_zrok_with_startup_proof("docs", "test-scope", 3, persistent)
            .unwrap();
        let consent = records.read(Record::Resume).unwrap().unwrap();
        assert!(
            matches!(crate::issuer::parse_zrok_resume(&consent).unwrap(),
            ZrokResumeIntent::Active(record) if record.startup_proof() == persistent)
        );
        publication.store(true, Ordering::Release);
        assert!(gateway.zrok_ready());
        let armed = gateway.arm_manual().unwrap();
        let credentials = armed.client.unwrap();
        let paired_at = clock.now();
        let tokens = fixture::authorize_and_exchange(
            &client,
            fixture::ZROK_ISSUER,
            &credentials.client_id,
            &credentials.client_secret,
            &armed.pin,
            "client_secret_basic",
            fixture::ZROK_HEADERS,
            fixture::ZROK_ORIGIN,
        );
        assert_eq!(
            client
                .mcp(
                    Some(&tokens.access),
                    &fixture::mcp_rpc(1, "tools/list"),
                    fixture::ZROK_HEADERS
                )
                .status,
            200
        );
        // Exact durable record required by the v4 refresh regression: no
        // plaintext token/secret or missing token object after successful exchange.
        let paired = records.read(Record::Pairing).unwrap().unwrap();
        let document: Value = serde_json::from_slice(&paired).unwrap();
        assert_eq!(document["version"], 2);
        assert!(document.get("paired").is_none());
        assert_eq!(document["issuer"], fixture::ZROK_ISSUER);
        assert_eq!(document["routeKind"], RouteKind::Zrok2.as_str());
        assert_eq!(document["clients"][0]["id"], credentials.client_id);
        assert_eq!(
            document["clients"][0]["secret"],
            crate::crypto::digest_b64(credentials.client_secret.as_bytes())
        );
        assert_eq!(document["tokens"][0]["clientId"], credentials.client_id);
        assert_eq!(
            document["tokens"][0]["access"],
            crate::crypto::digest_b64(tokens.access.as_bytes())
        );
        assert_eq!(
            document["tokens"][0]["refresh"],
            crate::crypto::digest_b64(tokens.refresh.as_bytes())
        );
        assert_eq!(
            document["tokens"][0]["accessUntil"],
            clock.now() + crate::ACCESS_TTL_MS
        );
        assert_eq!(
            document["tokens"][0]["refreshUntil"],
            clock.now() + crate::REFRESH_TTL_MS
        );
        assert_eq!(document["tokens"][0]["pairedAt"], clock.now());
        assert_eq!(document["tokens"][0]["lastUsed"], clock.now());
        for secret in [&tokens.access, &tokens.refresh, &credentials.client_secret] {
            assert!(!String::from_utf8_lossy(&paired).contains(secret));
        }
        publication.store(false, Ordering::Release);
        gateway.stop();
        clock.advance(crate::ACCESS_TTL_MS + 1);

        let mut restarted = start();
        assert_eq!(restarted.port(), ZROK_LOOPBACK_PORT);
        assert_eq!(restarted.route().issuer(), fixture::ZROK_ISSUER);
        let client = fixture::TestClient::new(restarted.port());
        let status = restarted.status().unwrap();
        assert!(status.paired && status.has_tokens && status.resumable && status.refresh_active);
        assert!(!status.access_active);
        assert_eq!(records.read(Record::Pairing).unwrap().unwrap(), paired);
        assert_eq!(
            client
                .mcp(
                    Some(&tokens.access),
                    &fixture::mcp_rpc(2, "tools/list"),
                    fixture::ZROK_HEADERS
                )
                .status,
            404
        );
        let refresh = |secret: &str, token: &str, resource: Option<&str>| {
            fixture::refresh(
                &client,
                &credentials.client_id,
                secret,
                token,
                "client_secret_basic",
                resource,
                fixture::ZROK_HEADERS,
            )
        };
        let resource = format!("{}/mcp", fixture::ZROK_ISSUER);
        assert_eq!(
            refresh(&credentials.client_secret, &tokens.refresh, Some(&resource)).status,
            404
        );
        prove(&restarted, &client);
        // Preapproved mode performs no disk write on restart. Ensure
        // publication/refresh still work when *every* intent write is refused.
        if persistent {
            records.refuse_resume.store(true, Ordering::Release);
        } else {
            restarted.connect_zrok("docs", "test-scope", 3).unwrap();
        }
        assert_eq!(records.read(Record::Resume).unwrap().unwrap(), consent);
        assert!(!restarted.zrok_ready());
        publication.store(true, Ordering::Release);
        assert_eq!(
            client
                .mcp(
                    Some(&tokens.access),
                    &fixture::mcp_rpc(3, "tools/list"),
                    fixture::ZROK_HEADERS
                )
                .status,
            401
        );
        for refused in [
            refresh(&credentials.client_secret, &"x".repeat(43), Some(&resource)),
            refresh(&"q".repeat(43), &tokens.refresh, Some(&resource)),
            refresh(
                &credentials.client_secret,
                &tokens.refresh,
                Some("https://other.shares.zrok.io/mcp"),
            ),
        ] {
            assert!(refused.status >= 400);
            assert!(!String::from_utf8_lossy(&refused.body).contains(&tokens.refresh));
            assert!(!String::from_utf8_lossy(&refused.body).contains(&credentials.client_secret));
        }
        assert_eq!(records.read(Record::Pairing).unwrap().unwrap(), paired);
        let rotated = refresh(&credentials.client_secret, &tokens.refresh, Some(&resource));
        assert_eq!(rotated.status, 200);
        let rotated = rotated.json();
        let access = rotated["access_token"].as_str().unwrap();
        let refresh_token = rotated["refresh_token"].as_str().unwrap();
        assert!(access != tokens.access && refresh_token != tokens.refresh);
        assert_eq!(
            refresh(&credentials.client_secret, &tokens.refresh, Some(&resource)).status,
            400
        );
        for method in ["tools/list", "tools/call"] {
            let mut rpc = fixture::mcp_rpc(4, method);
            if method == "tools/call" {
                rpc["params"] = json!({"name":"synthetic", "arguments": {}});
            }
            let response = client.mcp(Some(access), &rpc, fixture::ZROK_HEADERS);
            assert_eq!(response.status, 200);
            assert_eq!(
                response.json()["result"]["content"][0]["text"],
                format!("stub:{method}")
            );
        }
        let saved = records.read(Record::Pairing).unwrap().unwrap();
        let document: Value = serde_json::from_slice(&saved).unwrap();
        assert_eq!(document["version"], 2);
        assert_eq!(document["clients"][0]["id"], credentials.client_id);
        assert_eq!(document["tokens"][0]["clientId"], credentials.client_id);
        assert_eq!(
            document["tokens"][0]["access"],
            crate::crypto::digest_b64(access.as_bytes())
        );
        assert_eq!(
            document["tokens"][0]["refresh"],
            crate::crypto::digest_b64(refresh_token.as_bytes())
        );
        assert_eq!(
            document["tokens"][0]["accessUntil"],
            clock.now() + crate::ACCESS_TTL_MS
        );
        assert_eq!(
            document["tokens"][0]["refreshUntil"],
            clock.now() + crate::REFRESH_TTL_MS
        );
        assert_eq!(document["tokens"][0]["pairedAt"], paired_at);
        assert_eq!(document["tokens"][0]["lastUsed"], clock.now());
        assert!(restarted.can_resume().unwrap());
        clock.advance(crate::REFRESH_TTL_MS + 1);
        let expired = refresh(&credentials.client_secret, refresh_token, Some(&resource));
        assert_eq!(expired.status, 400);
        assert_eq!(expired.json()["error"], "invalid_grant");
        assert_eq!(records.read(Record::Pairing).unwrap().unwrap(), saved);
        let log = records.read(Record::Log).unwrap().unwrap();
        assert!(String::from_utf8_lossy(&log).contains("refreshExpired"));
        for secret in [
            &tokens.access[..],
            &tokens.refresh[..],
            access,
            refresh_token,
            &credentials.client_secret[..],
        ] {
            assert!(!String::from_utf8_lossy(&saved).contains(secret));
            assert!(!String::from_utf8_lossy(&log).contains(secret));
            assert!(!String::from_utf8_lossy(&expired.body).contains(secret));
        }
        publication.store(false, Ordering::Release);
        records.refuse_resume.store(false, Ordering::Release);
        restarted.stop_zrok().unwrap();
        assert!(matches!(
            crate::issuer::parse_zrok_resume(&records.read(Record::Resume).unwrap().unwrap())
                .unwrap(),
            ZrokResumeIntent::Stopped
        ));
        // No generic path, ACL marker, or pairing/log file ever created by
        // the gateway when the typed owner backend is selected.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn monitored_zrok_job_lifetime_survives_access_refresh_but_not_route_withdrawal() {
        use super::authority_fixture as fixture;
        struct FixedGrantProxy {
            grant: PairingGrant,
            proxy: fixture::StubProxy,
        }
        impl McpProxy for FixedGrantProxy {
            fn pairing_grant(&self) -> PairingGrant {
                self.grant.clone()
            }
            fn forward(&self, request: ProxyRequest) -> BoxFuture<'static, ProxyResponse> {
                self.proxy.forward(request)
            }
            fn forward_authenticated(
                &self,
                request: ProxyRequest,
                authority: AuthenticatedProxyAuthority,
            ) -> BoxFuture<'static, ProxyResponse> {
                self.proxy.forward_authenticated(request, authority)
            }
        }
        let dir = fixture::TempDir::new("zrok-command-lifetime");
        let clock = fixture::TestClock::new(1_700_000_000_000);
        let proxy = fixture::StubProxy::new();
        let grant = PairingGrant::new([31; 32], || true);
        let gateway = RunningGateway::start(
            GatewayConfig::new(
                RouteSpec::Zrok2 {
                    issuer: fixture::ZROK_ISSUER.into(),
                },
                0,
                dir.path(),
            )
            .with_clock(clock.clock()),
            Arc::new(FixedGrantProxy {
                grant: grant.clone(),
                proxy: proxy.clone(),
            }),
        )
        .unwrap();
        let client = fixture::TestClient::new(gateway.port());
        let proof = gateway.zrok_begin_proof().unwrap();
        assert_eq!(
            client.get_with(&proof.path, fixture::ZROK_HEADERS).status,
            200
        );
        gateway.zrok_complete_proof(true).unwrap();
        let armed = gateway.arm_manual().unwrap();
        let creds = armed.client.unwrap();
        let tokens = fixture::authorize_and_exchange(
            &client,
            fixture::ZROK_ISSUER,
            &creds.client_id,
            &creds.client_secret,
            &armed.pin,
            "client_secret_basic",
            fixture::ZROK_HEADERS,
            fixture::ZROK_ORIGIN,
        );
        assert_eq!(
            client
                .mcp(
                    Some(&tokens.access),
                    &fixture::mcp_rpc(1, "tools/list"),
                    fixture::ZROK_HEADERS
                )
                .status,
            200
        );
        let admitted = proxy.authorities().pop().unwrap();
        assert!(admitted.lifetime_current_for(&grant));
        clock.advance(crate::state::ACCESS_TTL_MS + 1);
        assert!(!admitted.is_current_for(&grant));
        assert!(admitted.lifetime_current_for(&grant));
        let new = fixture::refresh(
            &client,
            &creds.client_id,
            &creds.client_secret,
            &tokens.refresh,
            "client_secret_basic",
            None,
            fixture::ZROK_HEADERS,
        );
        assert_eq!(new.status, 200);
        assert!(admitted.lifetime_current_for(&grant));
        let access = new.json()["access_token"].as_str().unwrap().to_owned();
        {
            let mut gate = gateway.zrok.as_ref().unwrap().lock().unwrap();
            assert!(
                admitted.lifetime_current_for(&grant),
                "normal lock contention does not revoke"
            );
            gate.set_live(false);
            gate.set_live(true);
        }
        assert!(!admitted.lifetime_current_for(&grant));
        assert_eq!(
            client
                .mcp(
                    Some(&access),
                    &fixture::mcp_rpc(2, "tools/list"),
                    fixture::ZROK_HEADERS
                )
                .status,
            200
        );
        let fresh = proxy.authorities().pop().unwrap();
        assert!(fresh.lifetime_current_for(&grant));
        assert!(!admitted.lifetime_current_for(&grant));
        gateway.stop();
        assert!(!fresh.lifetime_current_for(&grant));
    }

    #[test]
    fn authenticated_zrok_authority_survives_mutex_contention_but_not_actual_proof_retirement() {
        use super::authority_fixture as fixture;
        let dir = fixture::TempDir::new("zrok-receipt-contention");
        let clock = fixture::TestClock::new(1_700_000_000_000);
        let proxy = fixture::StubProxy::new();
        let gateway = RunningGateway::start(
            GatewayConfig::new(
                RouteSpec::Zrok2 {
                    issuer: fixture::ZROK_ISSUER.into(),
                },
                0,
                dir.path(),
            )
            .with_clock(clock.clock()),
            proxy.clone().into_proxy(),
        )
        .unwrap();
        let client = fixture::TestClient::new(gateway.port());
        let proof = gateway.zrok_begin_proof().unwrap();
        let served = client.get_with(&proof.path, fixture::ZROK_HEADERS);
        assert_eq!(served.status, 200);
        assert_eq!(served.text(), proof.response);
        gateway.zrok_complete_proof(true).unwrap();
        let armed = gateway.arm_manual().unwrap();
        let credentials = armed.client.unwrap();
        let tokens = fixture::authorize_and_exchange(
            &client,
            fixture::ZROK_ISSUER,
            &credentials.client_id,
            &credentials.client_secret,
            &armed.pin,
            "client_secret_basic",
            fixture::ZROK_HEADERS,
            fixture::ZROK_ORIGIN,
        );
        assert_eq!(
            client
                .mcp(
                    Some(&tokens.access),
                    &fixture::mcp_rpc(1, "tools/list"),
                    fixture::ZROK_HEADERS
                )
                .status,
            200
        );
        let admitted = proxy.authorities().pop().unwrap();
        // Deliberately hold the same admission mutex while a valid proof is
        // rechecked. The former try_lock() path retired it permanently here.
        {
            let mut unrelated_admission = gateway.zrok.as_ref().unwrap().lock().unwrap();
            assert!(
                admitted.is_current(),
                "normal ingress lock contention is not revocation"
            );
            unrelated_admission.set_live(false);
            unrelated_admission.set_live(true);
            assert!(
                !admitted.is_current(),
                "actual retired generation cannot resurrect"
            );
        }
        assert!(!admitted.is_current());
        assert_eq!(
            client
                .mcp(
                    Some(&tokens.access),
                    &fixture::mcp_rpc(2, "tools/list"),
                    fixture::ZROK_HEADERS
                )
                .status,
            200
        );
        let new = proxy.authorities().pop().unwrap();
        assert!(new.is_current() && !new.same_session(&admitted));
        gateway.stop();
        assert!(!new.is_current());
    }

    #[test]
    fn owner_revoke_cannot_be_overwritten_by_admitted_exchange_or_refresh() {
        use super::authority_fixture as fixture;
        use std::sync::{Condvar, mpsc};
        use std::time::Instant;

        struct PausedGrantProxy {
            grant: PairingGrant,
            proxy: fixture::StubProxy,
        }
        impl McpProxy for PausedGrantProxy {
            fn pairing_grant(&self) -> PairingGrant {
                self.grant.clone()
            }
            fn forward(&self, request: ProxyRequest) -> BoxFuture<'static, ProxyResponse> {
                self.proxy.forward(request)
            }
        }

        for refresh in [false, true] {
            let dir = fixture::TempDir::new("revoke-token-transaction");
            let clock = fixture::TestClock::new(1_700_000_000_000);
            let pause = Arc::new(AtomicBool::new(false));
            let release = Arc::new((Mutex::new(false), Condvar::new()));
            let (entered_tx, entered_rx) = mpsc::channel();
            let (callback_pause, callback_release) = (pause.clone(), release.clone());
            let grant = PairingGrant::new([9; 32], move || {
                if callback_pause.load(Ordering::Acquire) {
                    let _ = entered_tx.send(());
                    let (lock, ready) = &*callback_release;
                    let guard = lock.lock().unwrap();
                    let _ = ready
                        .wait_timeout_while(guard, Duration::from_secs(8), |done| !*done)
                        .unwrap();
                }
                true
            });
            let gateway = RunningGateway::start(
                GatewayConfig::new(
                    RouteSpec::Manual {
                        issuer: fixture::MANUAL_ISSUER.into(),
                    },
                    0,
                    dir.path(),
                )
                .with_clock(clock.clock()),
                Arc::new(PausedGrantProxy {
                    grant,
                    proxy: fixture::StubProxy::new(),
                }),
            )
            .unwrap();
            let port = gateway.port();
            let client = fixture::TestClient::new(port);
            let armed = gateway.arm_manual().unwrap();
            let credentials = armed.client.unwrap();
            let (verifier, challenge) = fixture::pkce();
            let code = gateway
                .store()
                .authorize(
                    &AuthRequest {
                        response_type: "code".into(),
                        client_id: credentials.client_id.clone(),
                        redirect_uri: fixture::REDIRECT.into(),
                        code_challenge: challenge,
                        code_challenge_method: "S256".into(),
                        state: "state-fixture-1234567890".into(),
                        resource: None,
                    },
                    &armed.pin,
                )
                .unwrap();
            let old_tokens = refresh.then(|| {
                gateway
                    .store()
                    .exchange(&ExchangeRequest {
                        client_id: credentials.client_id.clone(),
                        client_secret: credentials.client_secret.clone(),
                        auth_method: "client_secret_basic".into(),
                        code: code.clone(),
                        verifier: verifier.clone(),
                        redirect_uri: fixture::REDIRECT.into(),
                        resource: None,
                    })
                    .unwrap()
            });
            let refresh_token = old_tokens
                .as_ref()
                .map(|tokens| tokens.refresh_token.clone());
            let token_request = || {
                let basic = format!(
                    "Basic {}",
                    crate::crypto::base64_standard_encode(
                        format!("{}:{}", credentials.client_id, credentials.client_secret)
                            .as_bytes()
                    )
                );
                let headers = [("Authorization", basic.as_str())];
                if let Some(token) = refresh_token.as_deref() {
                    client.post_form(
                        "/token",
                        &[("grant_type", "refresh_token"), ("refresh_token", token)],
                        &headers,
                    )
                } else {
                    client.post_form(
                        "/token",
                        &[
                            ("grant_type", "authorization_code"),
                            ("code", code.as_str()),
                            ("redirect_uri", fixture::REDIRECT),
                            ("code_verifier", verifier.as_str()),
                        ],
                        &headers,
                    )
                }
            };

            // The mutation's live grant callback runs after old code/token
            // state has been loaded and validated, immediately before save.
            // Announce owner revoke while that callback is paused.
            pause.store(true, Ordering::Release);
            let epoch = gateway.store().revocation_epoch();
            let (revoked_tx, revoked_rx) = mpsc::channel();
            let (entered, odd, premature, response) = std::thread::scope(|scope| {
                let worker = scope.spawn(token_request);
                let entered = entered_rx.recv_timeout(Duration::from_secs(2)).is_ok();
                let owner = &gateway;
                let revoke = scope.spawn(move || {
                    // Exercise both the actual RunningGateway owner seam
                    // and its public PairingStore mutation entry point.
                    let result = if refresh {
                        owner.revoke()
                    } else {
                        owner.store().revoke().map_err(GatewayError::State)
                    };
                    let _ = revoked_tx.send(result);
                });
                let deadline = Instant::now() + Duration::from_secs(2);
                while epoch.load(Ordering::Acquire) & 1 == 0 && Instant::now() < deadline {
                    std::thread::yield_now();
                }
                let odd = epoch.load(Ordering::Acquire) & 1 == 1;
                let premature = revoked_rx.try_recv().ok();
                pause.store(false, Ordering::Release);
                *release.0.lock().unwrap() = true;
                release.1.notify_all();
                let response = worker.join().unwrap();
                revoke.join().unwrap();
                if premature.is_none() {
                    revoked_rx
                        .recv_timeout(Duration::from_secs(2))
                        .unwrap()
                        .unwrap();
                }
                (entered, odd, premature.is_some(), response)
            });
            assert!(
                entered,
                "token transaction reached its pre-save grant check"
            );
            assert!(
                odd,
                "owner revoke must announce while the old transaction waits"
            );
            assert!(
                !premature,
                "revoke cannot finish before the old writer has retired"
            );
            assert_eq!(response.status, 400, "{}", response.text());
            assert_eq!(response.json()["error"], "invalid_grant");
            assert!(response.json().get("access_token").is_none());
            assert!(response.json().get("refresh_token").is_none());
            assert!(!gateway.status().unwrap().paired);
            assert!(!gateway.status().unwrap().has_tokens);
            assert_eq!(token_request().status, 400);
            if let Some(tokens) = old_tokens {
                assert_eq!(
                    client
                        .mcp(
                            Some(&tokens.access_token),
                            &fixture::mcp_rpc(1, "tools/list"),
                            &[]
                        )
                        .status,
                    401
                );
            }

            // New intentional owner approval still works. A delayed old
            // request must never resurrect its authorization code or token.
            let fresh = gateway.arm_manual().unwrap();
            let fresh_client = fresh.client.unwrap();
            let new_tokens = fixture::authorize_and_exchange(
                &client,
                fixture::MANUAL_ISSUER,
                &fresh_client.client_id,
                &fresh_client.client_secret,
                &fresh.pin,
                "client_secret_basic",
                &[],
                &[],
            );
            assert_eq!(
                client
                    .mcp(
                        Some(&new_tokens.access),
                        &fixture::mcp_rpc(2, "tools/list"),
                        &[]
                    )
                    .status,
                200
            );
            assert_eq!(token_request().status, 400);
        }
    }

    #[test]
    fn slow_hosted_ingress_proof_does_not_occupy_socket_workers_or_hold_admission() {
        use super::authority_fixture as fixture;
        use std::sync::{Condvar, mpsc};

        let dir = fixture::TempDir::new("zrok-slow-ingress");
        let clock = fixture::TestClock::new(1_700_000_000_000);
        let proxy = fixture::StubProxy::new();
        let gateway = RunningGateway::start(
            GatewayConfig::new(
                RouteSpec::Zrok2 {
                    issuer: fixture::ZROK_ISSUER.into(),
                },
                0,
                dir.path(),
            )
            .with_clock(clock.clock()),
            proxy.clone().into_proxy(),
        )
        .unwrap();
        let port = gateway.port();
        let client = fixture::TestClient::new(port);
        let pause = Arc::new(AtomicBool::new(false));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let (entered_tx, entered_rx) = mpsc::channel();
        let (callback_pause, callback_release) = (pause.clone(), release.clone());
        gateway
            .verify_zrok_attempt(
                move || {
                    if callback_pause.load(Ordering::Acquire) {
                        let _ = entered_tx.send(());
                        let (lock, ready) = &*callback_release;
                        let guard = lock.lock().unwrap();
                        let _ = ready
                            .wait_timeout_while(guard, Duration::from_secs(8), |done| !*done)
                            .unwrap();
                    }
                    true
                },
                |proof, _| {
                    let response = client.get_with(proof.path(), fixture::ZROK_HEADERS);
                    assert_eq!(response.status, 200);
                    assert_eq!(response.text(), proof.response());
                    Ok(())
                },
            )
            .unwrap();
        let armed = gateway.arm_manual().unwrap();
        let credentials = armed.client.unwrap();
        let tokens = fixture::authorize_and_exchange(
            &client,
            fixture::ZROK_ISSUER,
            &credentials.client_id,
            &credentials.client_secret,
            &armed.pin,
            "client_secret_basic",
            fixture::ZROK_HEADERS,
            fixture::ZROK_ORIGIN,
        );
        pause.store(true, Ordering::Release);
        let workers: Vec<_> = (1..=2)
            .map(|id| {
                let access = tokens.access.clone();
                std::thread::spawn(move || {
                    fixture::TestClient::new(port).mcp(
                        Some(&access),
                        &fixture::mcp_rpc(id, "tools/list"),
                        fixture::ZROK_HEADERS,
                    )
                })
            })
            .collect();
        // Both requests deliberately pause inside the real retained owner
        // proof. The old ingress mutex permits only one callback to enter;
        // two blocking callbacks on Tokio's two socket workers also prevent
        // an unrelated invalid Host request from receiving its refusal.
        let both_paused = (0..2).all(|_| entered_rx.recv_timeout(Duration::from_secs(2)).is_ok());
        let (fast_tx, fast_rx) = mpsc::channel();
        let fast = std::thread::spawn(move || {
            let response =
                fixture::TestClient::new(port).get("/.well-known/oauth-authorization-server");
            let _ = fast_tx.send(response.status);
        });
        let invalid_host = fast_rx.recv_timeout(Duration::from_secs(2)).ok();
        let withdrawn = gateway
            .zrok
            .as_ref()
            .unwrap()
            .try_lock()
            .is_ok_and(|mut gate| {
                gate.set_live(false);
                gate.set_live(true);
                true
            });
        pause.store(false, Ordering::Release);
        // Release on all test outcomes before joining/asserting.
        *release.0.lock().unwrap() = true;
        release.1.notify_all();
        let statuses: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap().status)
            .collect();
        fast.join().unwrap();
        assert!(both_paused, "proof callbacks must execute independently");
        assert_eq!(
            invalid_host,
            Some(403),
            "socket workers must stay responsive"
        );
        assert!(withdrawn, "owner must acquire gate while proofs are paused");
        assert_eq!(statuses, vec![404, 404]);
        assert!(
            proxy.requests().is_empty(),
            "retired generation never forwarded"
        );
        // Any new request must get a fresh generation; valid scope can
        // operate normally and an old paused request never resurrects.
        assert_eq!(
            client
                .mcp(
                    Some(&tokens.access),
                    &fixture::mcp_rpc(3, "tools/list"),
                    fixture::ZROK_HEADERS
                )
                .status,
            200
        );
        assert_eq!(proxy.requests().len(), 1);
    }

    #[test]
    fn owner_proof_begin_and_finish_never_hold_admission_during_callbacks() {
        use super::authority_fixture as fixture;
        use std::sync::atomic::AtomicUsize;

        let dir = fixture::TempDir::new("zrok-admin-owner-offlock");
        let gateway = RunningGateway::start(
            GatewayConfig::new(
                RouteSpec::Zrok2 {
                    issuer: fixture::ZROK_ISSUER.into(),
                },
                0,
                dir.path(),
            ),
            fixture::StubProxy::new().into_proxy(),
        )
        .unwrap();
        let gate = Arc::downgrade(gateway.zrok.as_ref().unwrap());
        let held = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&held);
        let client = fixture::TestClient::new(gateway.port());
        gateway
            .verify_zrok_attempt(
                move || {
                    let gate = gate.upgrade().unwrap();
                    if gate.try_lock().is_err() {
                        seen.fetch_add(1, Ordering::Relaxed);
                    }
                    true
                },
                |proof, _| {
                    let served = client.get_with(proof.path(), fixture::ZROK_HEADERS);
                    assert_eq!(served.status, 200);
                    assert_eq!(served.text(), proof.response());
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(
            held.load(Ordering::Relaxed),
            0,
            "owner proof callback held admission"
        );
        assert!(gateway.zrok_ready());
    }

    #[test]
    fn local_proof_completion_checks_store_grant_outside_admission() {
        use super::authority_fixture as fixture;
        use std::sync::{Weak, atomic::AtomicUsize};

        struct Proxy(PairingGrant);
        impl McpProxy for Proxy {
            fn pairing_grant(&self) -> PairingGrant {
                self.0.clone()
            }
            fn forward(&self, _: ProxyRequest) -> BoxFuture<'static, ProxyResponse> {
                Box::pin(async { ProxyResponse::text(200, "synthetic") })
            }
        }
        let dir = fixture::TempDir::new("zrok-admin-grant-offlock");
        let gate: Arc<Mutex<Option<Weak<Mutex<ZrokAdmission>>>>> = Arc::new(Mutex::new(None));
        let callback_gate = Arc::clone(&gate);
        let held = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&held);
        let gateway = RunningGateway::start(
            GatewayConfig::new(
                RouteSpec::Zrok2 {
                    issuer: fixture::ZROK_ISSUER.into(),
                },
                0,
                dir.path(),
            ),
            Arc::new(Proxy(PairingGrant::new([8; 32], move || {
                if let Some(gate) = callback_gate
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(Weak::upgrade)
                    && gate.try_lock().is_err()
                {
                    seen.fetch_add(1, Ordering::Relaxed);
                }
                true
            }))),
        )
        .unwrap();
        *gate.lock().unwrap() = Some(Arc::downgrade(gateway.zrok.as_ref().unwrap()));
        let proof = gateway.zrok_begin_proof().unwrap();
        let client = fixture::TestClient::new(gateway.port());
        assert_eq!(
            client.get_with(&proof.path, fixture::ZROK_HEADERS).status,
            200
        );
        gateway.zrok_complete_proof(true).unwrap();
        assert_eq!(
            held.load(Ordering::Relaxed),
            0,
            "store grant callback held admission"
        );
        assert!(gateway.zrok_ready());
    }

    #[test]
    fn hosted_owner_attempt_requires_exact_served_challenge_and_current_scope() {
        use std::io::{Read, Write};

        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        struct Proxy(PairingGrant);
        impl McpProxy for Proxy {
            fn pairing_grant(&self) -> PairingGrant {
                self.0.clone()
            }
            fn forward(&self, _: ProxyRequest) -> BoxFuture<'static, ProxyResponse> {
                Box::pin(async { ProxyResponse::text(200, "synthetic") })
            }
        }

        const ISSUER: &str = "https://owner.shares.zrok.io";
        let mut nonce = [0_u8; 16];
        random_bytes(&mut nonce).unwrap();
        let fixture = Fixture(std::env::temp_dir().join(format!(
            "comgu-zrok-hosted-test-{}",
            base64url_encode(&nonce)
        )));
        std::fs::create_dir(&fixture.0).unwrap();
        let active = Arc::new(AtomicBool::new(true));
        let grant_active = active.clone();
        let gateway = RunningGateway::start(
            GatewayConfig::new(
                RouteSpec::Zrok2 {
                    issuer: ISSUER.to_owned(),
                },
                0,
                &fixture.0,
            ),
            Arc::new(Proxy(PairingGrant::new([8; 32], move || {
                grant_active.load(Ordering::Acquire)
            }))),
        )
        .unwrap();
        let local_get = |path: &str| {
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", gateway.port())).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            write!(
                stream,
                "GET {path} HTTP/1.1\r\nHost: owner.shares.zrok.io\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            response
        };
        let discover = "/.well-known/oauth-authorization-server";
        // Product hosted path refuses an ephemeral test listener without DNS.
        assert_eq!(
            gateway.zrok_verify_hosted(|| true),
            Err(HostedZrokVerificationError::Admission(
                GatewayError::InvalidPort
            ))
        );
        assert!(local_get(discover).starts_with("HTTP/1.1 404"));
        // A reported successful outbound check alone is not proof the bound
        // listener actually served its current one-time challenge.
        assert_eq!(
            gateway.verify_zrok_attempt(|| true, |_, _| Ok(())),
            Err(HostedZrokVerificationError::Admission(GatewayError::Zrok(
                ZrokAdmissionError::ProofNotServed
            )))
        );

        let served = |proof: &TransportZrokProof| {
            assert!(local_get(&format!("{}?other=1", proof.path())).starts_with("HTTP/1.1 404"));
            let response = local_get(proof.path());
            assert!(response.starts_with("HTTP/1.1 200"));
            assert_eq!(response.split_once("\r\n\r\n").unwrap().1, proof.response());
            assert!(local_get(proof.path()).starts_with("HTTP/1.1 404"));
        };
        // The remote proof can fail, e.g. TLS or provider access warning,
        // even if an inbound request consumed the local challenge.
        assert_eq!(
            gateway.verify_zrok_attempt(
                || true,
                |proof, _| {
                    served(proof);
                    Err(HostedZrokProofError::Access)
                }
            ),
            Err(HostedZrokVerificationError::Proof(
                HostedZrokProofError::Access
            ))
        );
        assert!(!gateway.zrok_ready());
        assert!(local_get(discover).starts_with("HTTP/1.1 404"));

        let intent = Arc::new(AtomicBool::new(true));
        let observed = intent.clone();
        assert_eq!(
            gateway.verify_zrok_attempt(
                move || observed.load(Ordering::Acquire),
                |proof, current| {
                    served(proof);
                    intent.store(false, Ordering::Release);
                    assert!(!current());
                    intent.store(true, Ordering::Release);
                    assert!(!current(), "cancelled proof cannot resurrect");
                    Ok(())
                }
            ),
            Err(HostedZrokVerificationError::Proof(
                HostedZrokProofError::Cancelled
            ))
        );
        assert!(!gateway.zrok_ready());

        // Positive synthetic protocol only, never a real hosted HTTPS check.
        let route_active = Arc::new(AtomicBool::new(true));
        let route_observed = route_active.clone();
        gateway
            .verify_zrok_attempt(
                move || route_observed.load(Ordering::Acquire),
                |proof, current| {
                    served(proof);
                    assert!(current());
                    assert_eq!(
                        gateway.zrok_complete_proof(true),
                        Err(GatewayError::Zrok(ZrokAdmissionError::NotCurrent)),
                        "legacy local completion cannot unlock hosted attempt"
                    );
                    Ok(())
                },
            )
            .unwrap();
        assert!(gateway.zrok_ready());
        assert!(local_get(discover).starts_with("HTTP/1.1 200"));
        // Route intent and workspace authority are live, not just a stored proof.
        route_active.store(false, Ordering::Release);
        assert!(!gateway.zrok_ready());
        assert!(local_get(discover).starts_with("HTTP/1.1 404"));
        route_active.store(true, Ordering::Release);
        assert!(!gateway.zrok_ready(), "stale owner intent cannot resurrect");
        active.store(false, Ordering::Release);
        assert!(!gateway.zrok_ready());
        assert!(local_get(discover).starts_with("HTTP/1.1 404"));
    }

    #[test]
    fn bearer_parser_is_strict() {
        let token = "A".repeat(43);
        assert_eq!(
            parse_bearer(&format!("Bearer {token}")),
            Some(token.as_str())
        );
        assert_eq!(
            parse_bearer(&format!("bearer {token}")),
            Some(token.as_str())
        );
        assert_eq!(parse_bearer(&format!("Bearer {}", "A".repeat(42))), None);
        assert_eq!(parse_bearer(&format!("Bearer {token} extra")), None);
        assert_eq!(parse_bearer("Basic abc"), None);
    }

    #[test]
    fn basic_header_and_percent_decode() {
        assert!(valid_basic_header("Basic dXNlcjpwYXNz"));
        assert!(!valid_basic_header("Basic"));
        assert!(!valid_basic_header("Basic abc def"));
        assert_eq!(percent_decode("a%20b%2Fc"), Some("a b/c".to_owned()));
        assert_eq!(percent_decode("bad%2"), None);
    }

    #[test]
    fn confirmation_binds_fields_and_expiry() {
        let key = [7_u8; 32];
        let request = AuthRequest {
            response_type: "code".to_owned(),
            client_id: "client".to_owned(),
            redirect_uri: "https://oauth-redirect.googleusercontent.com/r/test".to_owned(),
            code_challenge: "A".repeat(43),
            code_challenge_method: "S256".to_owned(),
            state: "state".to_owned(),
            resource: Some("https://bridge.example.test/mcp".to_owned()),
        };
        let now = 1_700_000_000_000;
        let confirmation = make_confirmation(&key, &request, now);
        assert!(verify_confirmation(
            &key,
            &request,
            Some(&confirmation),
            now
        ));
        assert!(!verify_confirmation(
            &key,
            &request,
            Some(&confirmation),
            now + 120_001
        ));
        let mut changed = request.clone();
        changed.state = "other".to_owned();
        assert!(!verify_confirmation(
            &key,
            &changed,
            Some(&confirmation),
            now
        ));
        assert!(!verify_confirmation(&key, &request, None, now));
    }

    #[test]
    fn html_escaping_covers_attributes() {
        assert_eq!(
            escape_html("<a href=\"x\" data='y'>&"),
            "&lt;a href=&quot;x&quot; data=&#39;y&#39;&gt;&amp;"
        );
    }
}
