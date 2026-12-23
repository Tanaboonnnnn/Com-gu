//! ComGu v5 Core MCP server over loopback.
//!
//! One listener bound to `127.0.0.1` on an ephemeral port serves the Core and
//! Desktop tokenized paths with the v4.1.7 admission order: exact raw path
//! credential (`comgu-core-mcp-admission`), loopback Host, loopback Origin
//! when present, bounded body reading for `Content-Length` and chunked
//! requests, JSON media checks, then JSON-RPC negotiation
//! (`comgu-core-mcp-envelope`) and monotonic discovery exposure
//! (`comgu-mcp-discovery-cache`).
//!
//! The server owns transport, registration, live guards and dispatch framing.
//! Tool execution stays behind [`CoreBackend`]; the server calls it only after
//! the tool is registered for this listener and the live guard passes.
#![forbid(unsafe_code)]

pub mod descriptors;
pub mod http;
pub mod request_id;
pub mod server;
pub mod strict_json;
pub mod tools;

pub use comgu_mcp_discovery_cache::{CoreFeatures, EffectiveCapabilities};
pub use request_id::normalize_request_id;
pub use server::{McpServer, McpServerConfig, RunningServer, ServerError};
pub use tools::{
    BoxFuture, CoreBackend, CoreTool, LiveContext, ToolCall, ToolContent, ToolOutcome,
};
