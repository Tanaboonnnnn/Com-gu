//! Test-only loopback mock providers for the ComGu v5 tunnel adapters.
//!
//! This crate is a workspace member with `publish = false` and is never wired
//! into production Core. It provides:
//!
//! - `TailscaleMock`: LocalAPI HTTP server on loopback TCP or a temp Unix
//!   socket (`/localapi/v0/status`, `/serve-config`, `/prefs`).
//! - `ZrokMock`: zrok2 reserve/share/status/delete API plus the public proof
//!   path on loopback TCP.
//! - `OpenAiControlMock`: registration, poll, status JSON, Prometheus metrics
//!   and log lines for the mock `tunnel-client` child.
//! - `mock-tunnel-client` binary: a small child process that speaks the real
//!   launch-plan argv/env, writes its health URL file, serves `/readyz`,
//!   `/metrics` and `/api/status`, prints realistic log lines and exits on
//!   request.
//!
//! Every listener binds `127.0.0.1:0` or a caller-supplied temp Unix socket.
//! Dummy credentials are test-only values and are never written to disk.
#![forbid(unsafe_code)]

pub mod http;
pub mod openai;
pub mod tailscale;
pub mod zrok;

pub use http::{HttpServer, Request, Response};
pub use openai::{DUMMY_OPENAI_API_KEY, DUMMY_TUNNEL_ID, OpenAiControlMock, now_ms};
pub use tailscale::{
    DUMMY_TAILSCALE_KEY, TailscaleMock, dedicated_serve_config, foreground_shared_serve_config,
    private_shared_serve_config, shared_serve_config,
};
pub use zrok::{DUMMY_ZROK_TOKEN, PROOF_PREFIX, RESERVED_NAME, ZrokMock};
