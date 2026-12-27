//! ComGu v5 MCP server over loopback.
//!
//! One listener bound to `127.0.0.1` on an ephemeral port serves the Core,
//! Desktop and Gemini combined tokenized paths with the v4.1.7 admission
//! order: exact raw path credential (`comgu-core-mcp-admission`), loopback
//! Host, loopback Origin when present, bounded body reading for
//! `Content-Length` and chunked requests, JSON media checks, then JSON-RPC
//! negotiation (`comgu-core-mcp-envelope`) and monotonic discovery exposure
//! (`comgu-mcp-discovery-cache`).
//!
//! The server owns transport, registration, live guards and dispatch framing.
//! Core tool execution stays behind [`CoreBackend`]; Desktop tool execution
//! stays behind [`DesktopBackend`], whose default seam answers
//! `TOOL_UNAVAILABLE` until the CUA adapter is wired. The server calls a
//! backend only after the tool is registered for this listener and the live
//! guard passes.
#![forbid(unsafe_code)]

pub mod descriptors;
pub mod http;
mod owner_observations;
pub use owner_observations::{OwnerEvent, OwnerFacts, OwnerObservations, OwnerSnapshot};
pub mod request_id;
pub mod server;
pub mod strict_json;
mod surface;
pub mod tools;

pub use comgu_mcp_discovery_cache::EffectiveCapabilities;
pub use request_id::normalize_request_id;
pub use server::{
    AuthenticatedGatewayHandle, McpServer, McpServerConfig, RunningServer, ServerError,
    SharedOriginAccess, SurfaceProjectionHandle,
};
pub use tools::{
    BoxFuture, CoreBackend, CoreTool, DesktopBackend, DesktopOwnerAuthority, DesktopTool,
    DesktopToolCall, LiveContext, SurfaceStateProjection, SurfaceToolState, ToolCall, ToolContent,
    ToolOutcome, UnavailableDesktopBackend,
};
