#![forbid(unsafe_code)]
//! Native Core backend for the loopback Core MCP server.
//!
//! [`NativeCoreBackend`] implements [`comgu_mcp_server::CoreBackend`] and
//! connects the server's `read`, `view_image`, `find` and `apply_patch` tools
//! to the approved-root [`comgu_files::FileEngine`], runs `exec_command` and
//! `write_stdin` over an optional wired [`comgu_exec::ExecManager`], and
//! exposes job submission/status over the durable [`comgu_jobs::JobRuntime`].
//! Tools whose engines are not present in this native build return an explicit
//! `TOOL_UNAVAILABLE` error instead of a synthetic result. The backend opens no
//! listener, reads no profile and performs no network I/O.

mod args;
mod find;
mod format;
mod jobs;
mod read;

pub use args::{
    ApplyPatchArgs, FindArgs, FindMode, MAX_EXCLUDE_BYTES, MAX_EXCLUDES, MAX_INCLUDE_BYTES,
    MAX_PATH_ARG_BYTES, MAX_QUERY_BYTES, MAX_READ_PATHS, MAX_RESULTS, ReadArgs, ViewImageArgs,
    parse_apply_patch_args, parse_find_args, parse_read_args, parse_view_image_args,
};
pub use format::{format_bytes, format_file_info, format_iso_ms};

use std::sync::Arc;

use comgu_exec::ExecManager;
use comgu_files::{ApprovedRoots, FileEngine};
use comgu_jobs::JobRuntime;
use comgu_mcp_server::tools::disabled_message;
use comgu_mcp_server::{
    BoxFuture, CoreBackend, CoreTool, LiveContext, ToolCall, ToolContent, ToolOutcome,
};
use serde_json::Value;

/// Core backend wired to the approved-root File engine, the optional durable
/// job runtime and the optional terminal process manager.
#[derive(Clone)]
pub struct NativeCoreBackend {
    files: Arc<FileEngine<Arc<ApprovedRoots>>>,
    jobs: Option<Arc<JobRuntime>>,
    exec: Option<Arc<ExecManager>>,
}

impl NativeCoreBackend {
    pub fn new(roots: Arc<ApprovedRoots>) -> Self {
        Self {
            files: Arc::new(FileEngine::new(roots)),
            jobs: None,
            exec: None,
        }
    }

    pub fn with_jobs(mut self, runtime: Arc<JobRuntime>) -> Self {
        self.jobs = Some(runtime);
        self
    }

    /// Wires the terminal process manager. Without it `exec_command` and
    /// `write_stdin` fail closed with `TOOL_UNAVAILABLE`.
    pub fn with_exec(mut self, exec: Arc<ExecManager>) -> Self {
        self.exec = Some(exec);
        self
    }

    pub fn files(&self) -> &FileEngine<Arc<ApprovedRoots>> {
        &self.files
    }

    pub fn job_runtime(&self) -> Result<&Arc<JobRuntime>, comgu_jobs::JobError> {
        self.jobs.as_ref().ok_or(comgu_jobs::JobError::Unavailable)
    }

    pub fn exec_manager(&self) -> Option<&Arc<ExecManager>> {
        self.exec.as_ref()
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
            CoreTool::ViewImage => self.view_image_tool(call.arguments, call.live).await,
            CoreTool::Find => self.find_tool(call.arguments, call.live).await,
            CoreTool::ApplyPatch => self.apply_patch_tool(call.arguments, call.live).await,
            CoreTool::ExecCommand | CoreTool::WriteStdin => {
                self.exec_tool(call.tool, call.arguments, call.live).await
            }
        }
    }

    async fn exec_tool(&self, tool: CoreTool, arguments: &Value, live: LiveContext) -> ToolOutcome {
        let Some(exec) = self.exec.as_ref() else {
            return ToolOutcome::error(unavailable_message(tool));
        };
        if !live.capabilities.command {
            return ToolOutcome::error(disabled_message(tool));
        }
        let exec = Arc::clone(exec);
        let arguments = arguments.clone();
        let result = tokio::task::spawn_blocking(move || match tool {
            CoreTool::ExecCommand => exec.exec_command(&arguments),
            _ => exec.write_stdin(&arguments),
        })
        .await;
        match result {
            Ok(Ok(response)) => ToolOutcome {
                content: vec![ToolContent::Text(response.text)],
                is_error: false,
                structured_content: Some(response.structured),
            },
            Ok(Err(message)) => ToolOutcome::error(message),
            Err(_) => ToolOutcome::error(format!(
                "{} failed: the process engine task did not complete",
                tool.name()
            )),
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

    async fn view_image_tool(&self, arguments: &Value, live: LiveContext) -> ToolOutcome {
        let args = match parse_view_image_args(arguments) {
            Ok(args) => args,
            Err(message) => return ToolOutcome::error(message),
        };
        if !live.capabilities.read {
            return ToolOutcome::error(disabled_message(CoreTool::ViewImage));
        }
        let engine = Arc::clone(&self.files);
        match tokio::task::spawn_blocking(move || comgu_image::view_image(&engine, &args.path))
            .await
        {
            Ok(Ok(image)) => ToolOutcome {
                content: vec![ToolContent::Image {
                    data: image.base64,
                    mime_type: image.mime_type.to_owned(),
                }],
                is_error: false,
                structured_content: None,
            },
            Ok(Err(message)) => ToolOutcome::error(message),
            Err(_) => {
                ToolOutcome::error("view_image failed: the image engine task did not complete")
            }
        }
    }

    async fn apply_patch_tool(&self, arguments: &Value, live: LiveContext) -> ToolOutcome {
        let args = match parse_apply_patch_args(arguments) {
            Ok(args) => args,
            Err(message) => return ToolOutcome::error(message),
        };
        if !live.capabilities.create
            && !live.capabilities.edit
            && !live.capabilities.move_file
            && !live.capabilities.delete_file
        {
            return ToolOutcome::error(disabled_message(CoreTool::ApplyPatch));
        }
        let capabilities = comgu_patch::Capabilities {
            create: live.capabilities.create,
            edit: live.capabilities.edit,
            move_file: live.capabilities.move_file,
            delete_file: live.capabilities.delete_file,
        };
        let engine = Arc::clone(&self.files);
        match tokio::task::spawn_blocking(move || {
            comgu_patch::apply_patch(&engine, &args.patch, capabilities)
        })
        .await
        {
            Ok(result) => {
                if result.is_error {
                    ToolOutcome::error(result.text)
                } else {
                    ToolOutcome::text(result.text)
                }
            }
            Err(_) => {
                ToolOutcome::error("apply_patch failed: the patch engine task did not complete")
            }
        }
    }
}

/// Honest refusal for a Core tool whose engine is not present in this native
/// build. The server's live guard still answers `TOOL_DISABLED` first when
/// the permission is off.
pub fn unavailable_message(tool: CoreTool) -> String {
    let reason = match tool {
        CoreTool::ViewImage => "no image decoding engine is wired",
        CoreTool::ApplyPatch => "no patch engine is wired",
        CoreTool::ExecCommand | CoreTool::WriteStdin => "no process engine is wired",
        CoreTool::Read | CoreTool::Find => "no engine is wired",
    };
    format!(
        "TOOL_UNAVAILABLE: {} is not available in this native Core build: {reason}.",
        tool.name()
    )
}
