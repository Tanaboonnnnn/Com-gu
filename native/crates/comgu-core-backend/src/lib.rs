#![forbid(unsafe_code)]
//! Native Core backend for the loopback Core MCP server.
//!
//! [`NativeCoreBackend`] implements [`comgu_mcp_server::CoreBackend`] and
//! connects the server's `read` and `find` tools to the approved-root
//! [`comgu_files::FileEngine`], and exposes job submission/status over the
//! durable [`comgu_jobs::JobRuntime`]. Tools whose engines are not present in
//! this native build return an explicit `TOOL_UNAVAILABLE` error instead of a
//! synthetic result. The backend opens no listener, reads no profile and
//! performs no network I/O.

mod args;
mod find;
mod format;
mod jobs;
mod read;

pub use args::{
    FindArgs, FindMode, MAX_EXCLUDE_BYTES, MAX_EXCLUDES, MAX_INCLUDE_BYTES, MAX_PATH_ARG_BYTES,
    MAX_QUERY_BYTES, MAX_READ_PATHS, MAX_RESULTS, ReadArgs, parse_find_args, parse_read_args,
};
pub use format::{format_bytes, format_file_info, format_iso_ms};

use std::sync::Arc;

use comgu_files::{ApprovedRoots, FileEngine};
use comgu_jobs::JobRuntime;
use comgu_mcp_server::tools::disabled_message;
use comgu_mcp_server::{BoxFuture, CoreBackend, CoreTool, LiveContext, ToolCall, ToolOutcome};
use serde_json::Value;

/// Core backend wired to the approved-root File engine and, optionally, the
/// durable job runtime.
#[derive(Clone)]
pub struct NativeCoreBackend {
    files: Arc<FileEngine<Arc<ApprovedRoots>>>,
    jobs: Option<Arc<JobRuntime>>,
}

impl NativeCoreBackend {
    pub fn new(roots: Arc<ApprovedRoots>) -> Self {
        Self {
            files: Arc::new(FileEngine::new(roots)),
            jobs: None,
        }
    }

    pub fn with_jobs(mut self, runtime: Arc<JobRuntime>) -> Self {
        self.jobs = Some(runtime);
        self
    }

    pub fn files(&self) -> &FileEngine<Arc<ApprovedRoots>> {
        &self.files
    }

    pub fn job_runtime(&self) -> Result<&Arc<JobRuntime>, comgu_jobs::JobError> {
        self.jobs.as_ref().ok_or(comgu_jobs::JobError::Unavailable)
    }
}

impl CoreBackend for NativeCoreBackend {
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
        Box::pin(async move { self.dispatch(call).await })
    }
}

impl NativeCoreBackend {
    async fn dispatch(&self, call: ToolCall<'_>) -> ToolOutcome {
        match call.tool {
            CoreTool::Read => self.read_tool(call.arguments, call.live).await,
            CoreTool::Find => self.find_tool(call.arguments, call.live).await,
            other => ToolOutcome::error(unavailable_message(other)),
        }
    }

    async fn read_tool(&self, arguments: &Value, live: LiveContext) -> ToolOutcome {
        let args = match parse_read_args(arguments) {
            Ok(args) => args,
            Err(message) => return ToolOutcome::error(message),
        };
        if !(live.capabilities.read || live.capabilities.browse || live.capabilities.metadata) {
            return ToolOutcome::error(disabled_message(CoreTool::Read));
        }
        let engine = Arc::clone(&self.files);
        match tokio::task::spawn_blocking(move || read::execute_read(&engine, &args, live)).await {
            Ok(outcome) => outcome,
            Err(_) => ToolOutcome::error("read failed: the file engine task did not complete"),
        }
    }

    async fn find_tool(&self, arguments: &Value, live: LiveContext) -> ToolOutcome {
        let args = match parse_find_args(arguments) {
            Ok(args) => args,
            Err(message) => return ToolOutcome::error(message),
        };
        if !live.capabilities.search {
            return ToolOutcome::error(disabled_message(CoreTool::Find));
        }
        let engine = Arc::clone(&self.files);
        match tokio::task::spawn_blocking(move || find::execute_find(&engine, &args)).await {
            Ok(outcome) => outcome,
            Err(_) => ToolOutcome::error("find failed: the file engine task did not complete"),
        }
    }
}

/// Honest refusal for a Core tool whose engine is not present in this native
/// build. The server's live guard still answers `TOOL_DISABLED` /
/// `FEATURE_DISABLED` first when the permission or feature is off.
pub fn unavailable_message(tool: CoreTool) -> String {
    let reason = match tool {
        CoreTool::ViewImage => "no image decoding engine is wired",
        CoreTool::ApplyPatch => "no patch engine is wired",
        CoreTool::ExecCommand | CoreTool::WriteStdin => "no process engine is wired",
        CoreTool::Session => "no session store is wired",
        CoreTool::Agents => "no multi-agent runtime is wired",
        CoreTool::Read | CoreTool::Find => "no engine is wired",
    };
    format!(
        "TOOL_UNAVAILABLE: {} is not available in this native Core build: {reason}.",
        tool.name()
    )
}
