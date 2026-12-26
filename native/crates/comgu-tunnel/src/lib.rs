//! ComGu v5 tunnel and connection provider adapters (master plan Phase 10).
//!
//! Pure provider models for the existing v4.1.7 connection contracts:
//!
//! - OpenAI Secure MCP Tunnel: separate Core and optional Desktop tunnel IDs,
//!   API key only in the child environment, proof-before-connected health.
//! - Cloudflared quick tunnel: whole-origin publication with a sibling Desktop
//!   path on the same public URL.
//! - Manual routing: local server only, no public URL.
//! - Tailscale Serve: private versus published mappings, dedicated 8443/10000
//!   and shared `/comgu` 443, bounded Serve JSON observation.
//! - zrok2: reserved `.shares.zrok.io` origin, fixed loopback port, separate
//!   route/resume intent, explicit Stop, one-time route proof.
//!
//! Pure planning is separate from explicit transport operations. The hosted
//! zrok verifier makes only a caller-authorized anonymous HTTPS request to
//! an already configured Reserved Name; it neither creates shares nor grants
//! access. Every adapter fails closed when a required right cannot be proven.
//! Debug output never contains credentials, tunnel IDs, route paths, issuer
//! hosts or executable paths.
#![forbid(unsafe_code)]

pub mod cloudflared;
pub mod connection;
pub mod issuer;
pub mod openai;
mod refusal;
pub mod serve;
mod strict;
pub mod tailscale;
pub mod tailscale_verify;
pub mod target;
pub mod transport;
pub mod zrok;
mod zrok_hosted;

pub use cloudflared::{
    CLOUDFLARED, CLOUDFLARED_STARTUP_TIMEOUT_MS, CloudflaredError, CloudflaredHandle,
    CloudflaredLaunchPlan, CloudflaredState, CloudflaredWorker, plan_cloudflared_tunnel,
};
pub use connection::{
    AvailableBinaries, ConnectionInputs, ConnectionPlan, ConnectionState, CorePlan, CoreTransport,
    DesktopFailure, DesktopNotPublished, DesktopPlan, DesktopRights, LocalEndpoint,
    LocalServerPlan, Platform, SettingsChange, SettingsChangeInputs, SurfaceProjection,
    SurfaceState, TunnelKind, TunnelSettings, core_transport, desktop_uses_core, plan_connection,
    plan_settings_change, same_core_transport, surface_state_for_connection,
};
pub use issuer::{Issuer, IssuerKind, SHARED_MOUNTS, ZROK_LOOPBACK_PORT, classify_issuer};
pub use openai::{
    ClientStatus, NO_OUTAGE, OFFLINE_RECHECK_MS, OPENAI_DISCOVERY_HEADER,
    OPENAI_HEALTH_LISTEN_ADDR, OPENAI_TUNNEL_CLIENT, OpenAiApiKey, OpenAiHealth, OpenAiLaunchPlan,
    OpenAiLineEvent, OpenAiObservation, OpenAiReport, OpenAiShown, OpenAiState, POLL_FRESH_MS,
    PollHealth, READY_TIMEOUT_MS, RECOVERY_QUIET_MS, SurfaceLabel, TunnelHealth, TunnelId,
    UNREACHABLE_CONFIRM_MS, UnreachableRun, WATCH_INTERVAL_MS, ago, backoff_ms,
    classify_openai_line, describe_network_error, is_unreachable_error, outage_confirmed,
    outage_recovered, parse_client_status, parse_poll_health, plan_openai_tunnel, read_metric,
};
pub use refusal::{Refusal, RouteCredentialState};
pub use serve::{
    BoundServe, MAX_SERVE_INPUT_BYTES, MAX_SERVE_MAP_ENTRIES, ServeParseFailure, observe_serve,
};
pub use tailscale::{
    Handler, LocalListener, Node, PublicMapping, RouteConflict, Serve, SharedPolicy,
    TailscaleRoute, TailscaleRouteError, TailscaleStatus, classify_tailscale,
};
pub use target::{LocatedBinary, LoopbackTarget, PublicUrl, TargetError, sibling_public_url};
pub use transport::{
    LocalApiClient, LocalApiEndpoint, LocalApiError, LocalApiStatus, LoopbackHttpBase,
    OpenAiHealthClient, OpenAiProcess, TailscalePrefs, TransportError, ZrokApiClient, ZrokApiError,
    ZrokProof, ZrokProofError, ZrokReservation, ZrokShare, verify_zrok_proof_loopback,
};
pub use zrok::{
    PairObservation, ProofObservation, ZROK_PROOF_PREFIX, ZrokAdmission, ZrokAdmissionError,
    ZrokBeginPrepared, ZrokChallengeAuthority, ZrokFinishPrepared, ZrokForwardAuthority,
    ZrokIntent, ZrokRecordError, ZrokRequest, ZrokResumeIntent, ZrokResumeRecord, ZrokRoute,
    ZrokSavedRoute, ZrokScope, ZrokServeDecision, ZrokServePrepared, ZrokStatus, ZrokStopPlan,
    classify_zrok_resume, plan_zrok_stop,
};

pub use zrok_hosted::{HostedZrokProofError, verify_zrok_proof_hosted};
