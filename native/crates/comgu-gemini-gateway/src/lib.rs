//! ComGu v5 native Gemini OAuth 2.1 gateway.
//!
//! Pure Rust (no Node) loopback gateway for Gemini's custom-app connection
//! over every route: Tailscale (shared HTTPS `/comgu`, dedicated 8443/10000
//! and legacy 443), zrok2 reserved `.shares.zrok.io` origins and manual
//! HTTPS issuers.
//!
//! The gateway serves:
//!
//! - `GET /.well-known/oauth-protected-resource/mcp` (and the mounted
//!   variants) with the route resource and authorization server;
//! - `GET /.well-known/oauth-authorization-server` with the authorize/token
//!   endpoints, S256 PKCE, `authorization_code` + `refresh_token` grants and
//!   the `mcp` scope;
//! - `POST /register` dynamic client registration on public routes;
//! - `GET`/`POST /authorize` pairing PIN consent with a bound confirmation;
//! - `POST /token` authorization-code exchange and refresh-token rotation;
//! - `POST /mcp` bearer validation and a proxy seam to the Core MCP server.
//!
//! Pairing state is bound to the exact issuer, route kind and approved grant. It stores
//! SHA-256 digests of tokens/secrets/PIN/codes plus expiries, and is written
//! atomically with owner-only permissions. Up to `MAX_ACCOUNTS` paired
//! accounts keep isolated per-client registrations, codes and token records;
//! schema v2 migrates a v1 single-account state in memory. Every exchange and
//! refresh persists the complete token record before returning, so
//! access-token expiry and unchanged-grant restarts need no re-pairing.
//! Rejections are recorded in a bounded `handshake-status.ndjson` with fixed
//! reason labels.
#![forbid(unsafe_code)]

// Reuse the actual synthetic OAuth fixture from crate-internal tests.
#[cfg(test)]
extern crate self as comgu_gemini_gateway;

pub mod crypto;
pub mod gateway;
pub mod http;
pub mod issuer;
mod owned_state;
pub use owned_state::{HostedOwnerRecord, HostedOwnerRecords, write as write_owner_zrok_state};
#[cfg(target_os = "linux")]
pub use owned_state::{read_tailscale_record, replace_tailscale_record};
pub mod state;
pub mod status;
#[cfg(any(unix, windows))]
mod tailscale_daemon;
pub mod tailscale_managed;
pub mod tailscale_owner;

pub use gateway::{
    BoxFuture, GatewayConfig, GatewayError, GatewayStatus, HostedZrokVerificationError, McpProxy,
    ProxyRequest, ProxyResponse, RestoreOptions, RunningGateway, ZrokProof,
};
pub use issuer::{
    RouteError, RouteInfo, RouteKind, RouteRecord, RouteRecordError, RouteSpec, google_callback,
    is_manual_issuer, valid_selected_root,
};
pub use state::{
    ACCESS_TTL_MS, Armed, AuthInspection, AuthRequest, CODE_TTL_MS, ClientCredentials, Clock,
    ExchangeRequest, Failure, MAX_ACCOUNTS, PAIR_TTL_MS, PairedAccount, PairingGrant,
    PairingStatus, PairingStore, PendingPairTicket, PinStyle, REFRESH_TTL_MS, RefreshRequest,
    RegisteredClient, Rejection, StateError, TokenResponse, VerifyStatus, system_clock,
};
pub use status::HandshakeLog;
