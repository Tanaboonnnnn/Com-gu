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

use std::any::Any;
use std::sync::Arc;

use comgu_exec::ExecManager;
use comgu_files::{ApprovedRoots, FileEngine, OWNER_AUTHORITY_REVOKED, OwnerAuthority};
use comgu_jobs::JobRuntime;
use comgu_mcp_server::tools::{disabled_message, withheld_core_outcome};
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
    authority: Option<OwnerAuthority>,
}

impl NativeCoreBackend {
    pub fn new(roots: Arc<ApprovedRoots>) -> Self {
        Self {
            files: Arc::new(FileEngine::new(roots)),
            jobs: None,
            exec: None,
            authority: None,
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

    /// Runtime-owned current grant, not a request-supplied capability. A
    /// queued blocking task must still validate it before any work starts.
    pub fn with_owner_authority(mut self, authority: OwnerAuthority) -> Self {
        self.authority = Some(authority);
        self
    }

    fn owner_current(&self) -> bool {
        self.authority.as_ref().is_none_or(|authority| authority())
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

/// One Core tool's parse -> live guard -> blocking execution seam.
///
/// [`NativeCoreBackend::run_tool`] owns the shared flow: parse the arguments,
/// check engine availability and the live guard, run the blocking work and map
/// a join failure to the tool's fixed error text.
trait ToolHandler: Sync {
    fn tool(&self) -> CoreTool;

    /// Engine label for the join-error text:
    /// `{tool} failed: the {engine} engine task did not complete`.
    fn engine(&self) -> &'static str;

    fn parse(&self, arguments: &Value) -> Result<Box<dyn Any + Send>, String>;

    /// Engine presence guard. Process tools refuse with `TOOL_UNAVAILABLE`
    /// before the live guard, matching the previous dispatch order.
    fn available(&self, _backend: &NativeCoreBackend) -> Result<(), String> {
        Ok(())
    }

    /// Operation-time live guard; returns the exact `TOOL_DISABLED` text.
    fn check(&self, live: &LiveContext) -> Result<(), String>;

    /// Blocking execution over the backend; `Err` becomes `ToolOutcome::error`.
    fn run(
        &self,
        backend: &NativeCoreBackend,
        args: Box<dyn Any + Send>,
        live: LiveContext,
    ) -> Result<ToolOutcome, String>;
}

struct ReadHandler;

impl ToolHandler for ReadHandler {
    fn tool(&self) -> CoreTool {
        CoreTool::Read
    }

    fn engine(&self) -> &'static str {
        "file"
    }

    fn parse(&self, arguments: &Value) -> Result<Box<dyn Any + Send>, String> {
        Ok(Box::new(parse_read_args(arguments)?))
    }

    fn check(&self, live: &LiveContext) -> Result<(), String> {
        if live.capabilities.read || live.capabilities.browse || live.capabilities.metadata {
            Ok(())
        } else {
            Err(disabled_message(CoreTool::Read))
        }
    }

    fn run(
        &self,
        backend: &NativeCoreBackend,
        args: Box<dyn Any + Send>,
        live: LiveContext,
    ) -> Result<ToolOutcome, String> {
        let args = *args.downcast::<ReadArgs>().expect("read arguments");
        Ok(read::execute_read(&backend.files, &args, live))
    }
}

struct ViewImageHandler;

impl ToolHandler for ViewImageHandler {
    fn tool(&self) -> CoreTool {
        CoreTool::ViewImage
    }

    fn engine(&self) -> &'static str {
        "image"
    }

    fn parse(&self, arguments: &Value) -> Result<Box<dyn Any + Send>, String> {
        Ok(Box::new(parse_view_image_args(arguments)?))
    }

    fn check(&self, live: &LiveContext) -> Result<(), String> {
        if live.capabilities.read {
            Ok(())
        } else {
            Err(disabled_message(CoreTool::ViewImage))
        }
    }

    fn run(
        &self,
        backend: &NativeCoreBackend,
        args: Box<dyn Any + Send>,
        _live: LiveContext,
    ) -> Result<ToolOutcome, String> {
        let args = *args
            .downcast::<ViewImageArgs>()
            .expect("view_image arguments");
        comgu_image::view_image(&backend.files, &args.path).map(|image| ToolOutcome {
            content: vec![ToolContent::Image {
                data: image.base64,
                mime_type: image.mime_type.to_owned(),
            }],
            is_error: false,
            structured_content: None,
        })
    }
}

struct FindHandler;

impl ToolHandler for FindHandler {
    fn tool(&self) -> CoreTool {
        CoreTool::Find
    }

    fn engine(&self) -> &'static str {
        "file"
    }

    fn parse(&self, arguments: &Value) -> Result<Box<dyn Any + Send>, String> {
        Ok(Box::new(parse_find_args(arguments)?))
    }

    fn check(&self, live: &LiveContext) -> Result<(), String> {
        if live.capabilities.search {
            Ok(())
        } else {
            Err(disabled_message(CoreTool::Find))
        }
    }

    fn run(
        &self,
        backend: &NativeCoreBackend,
        args: Box<dyn Any + Send>,
        _live: LiveContext,
    ) -> Result<ToolOutcome, String> {
        let args = *args.downcast::<FindArgs>().expect("find arguments");
        Ok(find::execute_find(&backend.files, &args))
    }
}

struct ApplyPatchHandler;

impl ToolHandler for ApplyPatchHandler {
    fn tool(&self) -> CoreTool {
        CoreTool::ApplyPatch
    }

    fn engine(&self) -> &'static str {
        "patch"
    }

    fn parse(&self, arguments: &Value) -> Result<Box<dyn Any + Send>, String> {
        Ok(Box::new(parse_apply_patch_args(arguments)?))
    }

    fn check(&self, live: &LiveContext) -> Result<(), String> {
        if live.capabilities.create
            || live.capabilities.edit
            || live.capabilities.move_file
            || live.capabilities.delete_file
        {
            Ok(())
        } else {
            Err(disabled_message(CoreTool::ApplyPatch))
        }
    }

    fn run(
        &self,
        backend: &NativeCoreBackend,
        args: Box<dyn Any + Send>,
        live: LiveContext,
    ) -> Result<ToolOutcome, String> {
        let args = *args
            .downcast::<ApplyPatchArgs>()
            .expect("apply_patch arguments");
        let capabilities = comgu_patch::Capabilities {
            create: live.capabilities.create,
            edit: live.capabilities.edit,
            move_file: live.capabilities.move_file,
            delete_file: live.capabilities.delete_file,
        };
        let result =
            comgu_patch::apply_patch_authorized(&backend.files, &args.patch, capabilities, &|| {
                backend.owner_current()
            });
        Ok(if result.is_error {
            ToolOutcome::error(result.text)
        } else {
            ToolOutcome {
                content: vec![ToolContent::Text(result.text)],
                is_error: false,
                structured_content: Some(serde_json::json!({"status": "updated"})),
            }
        })
    }
}

struct ExecHandler {
    kind: CoreTool,
}

impl ToolHandler for ExecHandler {
    fn tool(&self) -> CoreTool {
        self.kind
    }

    fn engine(&self) -> &'static str {
        "process"
    }

    fn parse(&self, arguments: &Value) -> Result<Box<dyn Any + Send>, String> {
        Ok(Box::new(arguments.clone()))
    }

    fn available(&self, backend: &NativeCoreBackend) -> Result<(), String> {
        if backend.exec_manager().is_some() {
            Ok(())
        } else {
            Err(unavailable_message(self.kind))
        }
    }

    fn check(&self, live: &LiveContext) -> Result<(), String> {
        if live.capabilities.command {
            Ok(())
        } else {
            Err(disabled_message(self.kind))
        }
    }

    fn run(
        &self,
        backend: &NativeCoreBackend,
        args: Box<dyn Any + Send>,
        _live: LiveContext,
    ) -> Result<ToolOutcome, String> {
        let arguments = *args.downcast::<Value>().expect("exec arguments");
        let Some(exec) = backend.exec_manager() else {
            return Err(unavailable_message(self.kind));
        };
        let response = match self.kind {
            CoreTool::ExecCommand => exec.exec_command(&arguments),
            _ => exec.write_stdin(&arguments),
        }?;
        Ok(ToolOutcome {
            content: vec![ToolContent::Text(response.text)],
            is_error: false,
            structured_content: Some(response.structured),
        })
    }
}

const EXEC_COMMAND: ExecHandler = ExecHandler {
    kind: CoreTool::ExecCommand,
};
const WRITE_STDIN: ExecHandler = ExecHandler {
    kind: CoreTool::WriteStdin,
};

const HANDLERS: [&dyn ToolHandler; 6] = [
    &ReadHandler,
    &ViewImageHandler,
    &FindHandler,
    &ApplyPatchHandler,
    &EXEC_COMMAND,
    &WRITE_STDIN,
];

impl NativeCoreBackend {
    async fn dispatch(&self, call: ToolCall<'_>) -> ToolOutcome {
        let handler = HANDLERS
            .into_iter()
            .find(|handler| handler.tool() == call.tool)
            .expect("every Core tool has a handler");
        self.run_tool(handler, call.arguments, call.live).await
    }

    async fn run_tool(
        &self,
        handler: &'static dyn ToolHandler,
        arguments: &Value,
        live: LiveContext,
    ) -> ToolOutcome {
        let args = match handler.parse(arguments) {
            Ok(args) => args,
            Err(message) => return ToolOutcome::error(message),
        };
        if let Err(message) = handler.available(self) {
            return ToolOutcome::error(message);
        }
        if let Err(message) = handler.check(&live) {
            return ToolOutcome::error(message);
        }
        let backend = self.clone();
        match tokio::task::spawn_blocking(move || {
            if !backend.owner_current() {
                return ToolOutcome::error(OWNER_AUTHORITY_REVOKED);
            }
            let outcome = handler
                .run(&backend, args, live)
                .unwrap_or_else(ToolOutcome::error);
            if backend.owner_current() {
                outcome
            } else {
                withheld_core_outcome(handler.tool(), &outcome)
            }
        })
        .await
        {
            Ok(outcome) => outcome,
            Err(_) => ToolOutcome::error(format!(
                "{} failed: the {} engine task did not complete",
                handler.tool().name(),
                handler.engine()
            )),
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

#[cfg(test)]
mod tests {
    use super::*;
    use comgu_mcp_server::EffectiveCapabilities;
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    const TINY_PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let base = match std::env::var_os("COMGU_TEST_TMP") {
                Some(dir) if !dir.is_empty() => PathBuf::from(dir),
                _ => std::env::temp_dir(),
            };
            let path = base.join(format!(
                "comgu-core-backend-unit-{label}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tiny_png() -> Vec<u8> {
        vec![
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x04, 0x00, 0x00,
            0x00, 0xb5, 0x1c, 0x0c, 0x02, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78,
            0xda, 0x63, 0x64, 0xf8, 0x0f, 0x00, 0x01, 0x05, 0x01, 0x01, 0x27, 0x18, 0xe3, 0x66,
            0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ]
    }

    fn fixture(label: &str) -> (Scratch, NativeCoreBackend) {
        let scratch = Scratch::new(label);
        let root = scratch.0.join("project");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.txt"), b"alpha\nbeta\ngamma\n").unwrap();
        std::fs::write(root.join("pic.png"), tiny_png()).unwrap();
        let roots = Arc::new(ApprovedRoots::new());
        roots.add_root("project", &root).unwrap();
        let backend = NativeCoreBackend::new(roots);
        (scratch, backend)
    }

    fn all_on() -> LiveContext {
        LiveContext {
            capabilities: EffectiveCapabilities {
                browse: true,
                search: true,
                read: true,
                metadata: true,
                create: true,
                edit: true,
                move_file: true,
                delete_file: true,
                command: true,
                screen: true,
                control: true,
                clipboard_read: true,
                clipboard_write: true,
            },
        }
    }

    fn text(outcome: &ToolOutcome) -> &str {
        match &outcome.content[0] {
            ToolContent::Text(text) => text,
            other => panic!("expected text content, got {other:?}"),
        }
    }

    fn parse_error(handler: &dyn ToolHandler, arguments: &Value) -> String {
        match handler.parse(arguments) {
            Ok(_) => panic!("expected parse error for {}", handler.tool().name()),
            Err(message) => message,
        }
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime")
            .block_on(future)
    }

    struct PanickingHandler;

    impl ToolHandler for PanickingHandler {
        fn tool(&self) -> CoreTool {
            CoreTool::Find
        }

        fn engine(&self) -> &'static str {
            "file"
        }

        fn parse(&self, arguments: &Value) -> Result<Box<dyn Any + Send>, String> {
            FindHandler.parse(arguments)
        }

        fn check(&self, live: &LiveContext) -> Result<(), String> {
            FindHandler.check(live)
        }

        fn run(
            &self,
            _backend: &NativeCoreBackend,
            _args: Box<dyn Any + Send>,
            _live: LiveContext,
        ) -> Result<ToolOutcome, String> {
            panic!("synthetic handler panic");
        }
    }

    #[test]
    fn handler_table_covers_every_core_tool_once() {
        assert_eq!(HANDLERS.len(), CoreTool::ALL.len());
        for (index, tool) in CoreTool::ALL.into_iter().enumerate() {
            assert_eq!(HANDLERS[index].tool(), tool);
        }
        for tool in CoreTool::ALL {
            assert_eq!(
                HANDLERS
                    .into_iter()
                    .filter(|handler| handler.tool() == tool)
                    .count(),
                1,
                "{}",
                tool.name()
            );
        }
    }

    #[test]
    fn parse_errors_and_valid_arguments_hit_handlers_directly() {
        let cases: [(&dyn ToolHandler, Value, &str); 4] = [
            (
                &ReadHandler,
                json!({}),
                "Invalid arguments for read: paths is required",
            ),
            (
                &ViewImageHandler,
                json!({}),
                "Invalid arguments for view_image: path is required",
            ),
            (
                &FindHandler,
                json!({}),
                "Invalid arguments for find: query is required",
            ),
            (
                &ApplyPatchHandler,
                json!({}),
                "Invalid arguments for apply_patch: patch is required",
            ),
        ];
        for (handler, arguments, expected) in cases {
            assert_eq!(
                parse_error(handler, &arguments),
                expected,
                "{}",
                handler.tool().name()
            );
        }
        assert!(
            ReadHandler
                .parse(&json!({ "paths": ["/project/a.txt"] }))
                .is_ok()
        );
        assert!(
            ViewImageHandler
                .parse(&json!({ "path": "/project/pic.png" }))
                .is_ok()
        );
        assert!(FindHandler.parse(&json!({ "query": "beta" })).is_ok());
        assert!(
            ApplyPatchHandler
                .parse(&json!({ "patch": "*** Begin Patch\n*** End Patch" }))
                .is_ok()
        );
        let exec_arguments = json!({ "cmd": "echo hi" });
        let parsed = EXEC_COMMAND.parse(&exec_arguments).expect("exec parse");
        let Ok(parsed) = parsed.downcast::<Value>() else {
            panic!("raw arguments");
        };
        assert_eq!(*parsed, exec_arguments);
        let parsed = WRITE_STDIN
            .parse(&json!({ "session_id": 1 }))
            .expect("stdin parse");
        let Ok(parsed) = parsed.downcast::<Value>() else {
            panic!("raw arguments");
        };
        assert_eq!(*parsed, json!({ "session_id": 1 }));
    }

    #[test]
    fn check_guards_match_the_live_capabilities() {
        let off = LiveContext::default();
        for handler in HANDLERS {
            assert_eq!(
                handler.check(&off).expect_err("disabled"),
                disabled_message(handler.tool()),
                "{}",
                handler.tool().name()
            );
        }
        for capabilities in [
            EffectiveCapabilities {
                read: true,
                ..Default::default()
            },
            EffectiveCapabilities {
                browse: true,
                ..Default::default()
            },
            EffectiveCapabilities {
                metadata: true,
                ..Default::default()
            },
        ] {
            assert!(ReadHandler.check(&LiveContext { capabilities }).is_ok());
        }
        let search_only = LiveContext {
            capabilities: EffectiveCapabilities {
                search: true,
                ..Default::default()
            },
        };
        assert!(FindHandler.check(&search_only).is_ok());
        assert!(ReadHandler.check(&search_only).is_err());
        assert!(ViewImageHandler.check(&search_only).is_err());
        assert!(ApplyPatchHandler.check(&search_only).is_err());
        assert!(EXEC_COMMAND.check(&search_only).is_err());
        assert!(WRITE_STDIN.check(&search_only).is_err());
        assert!(
            ViewImageHandler
                .check(&LiveContext {
                    capabilities: EffectiveCapabilities {
                        read: true,
                        ..Default::default()
                    },
                })
                .is_ok()
        );
        for capabilities in [
            EffectiveCapabilities {
                create: true,
                ..Default::default()
            },
            EffectiveCapabilities {
                edit: true,
                ..Default::default()
            },
            EffectiveCapabilities {
                move_file: true,
                ..Default::default()
            },
            EffectiveCapabilities {
                delete_file: true,
                ..Default::default()
            },
        ] {
            assert!(
                ApplyPatchHandler
                    .check(&LiveContext { capabilities })
                    .is_ok()
            );
        }
        let command = LiveContext {
            capabilities: EffectiveCapabilities {
                command: true,
                ..Default::default()
            },
        };
        assert!(EXEC_COMMAND.check(&command).is_ok());
        assert!(WRITE_STDIN.check(&command).is_ok());
    }

    #[test]
    fn available_guards_process_tools_without_an_exec_manager() {
        let (_scratch, backend) = fixture("available");
        for handler in [&EXEC_COMMAND as &dyn ToolHandler, &WRITE_STDIN] {
            assert_eq!(
                handler.available(&backend).expect_err("unavailable"),
                unavailable_message(handler.tool())
            );
        }
        for handler in [
            &ReadHandler as &dyn ToolHandler,
            &ViewImageHandler,
            &FindHandler,
            &ApplyPatchHandler,
        ] {
            assert!(handler.available(&backend).is_ok());
        }
    }

    #[test]
    fn run_handlers_execute_directly() {
        let (scratch, backend) = fixture("run");
        let live = all_on();

        let args = ReadHandler
            .parse(&json!({ "paths": ["/project/a.txt"] }))
            .expect("read args");
        let outcome = ReadHandler.run(&backend, args, live).expect("read run");
        assert!(!outcome.is_error);
        assert!(text(&outcome).contains("\n1\talpha\n2\tbeta\n3\tgamma"));
        assert_eq!(outcome.structured_content, None);

        let args = FindHandler
            .parse(&json!({ "query": "beta", "mode": "content" }))
            .expect("find args");
        let outcome = FindHandler.run(&backend, args, live).expect("find run");
        assert!(!outcome.is_error);
        assert!(
            text(&outcome).contains("/project/a.txt:2: beta"),
            "{}",
            text(&outcome)
        );

        let args = ViewImageHandler
            .parse(&json!({ "path": "/project/pic.png" }))
            .expect("view_image args");
        let outcome = ViewImageHandler
            .run(&backend, args, live)
            .expect("view_image run");
        assert!(!outcome.is_error);
        assert_eq!(
            outcome.content,
            vec![ToolContent::Image {
                data: TINY_PNG_BASE64.to_owned(),
                mime_type: "image/png".to_owned(),
            }]
        );
        assert_eq!(outcome.structured_content, None);

        let args = ViewImageHandler
            .parse(&json!({ "path": "/project/missing.png" }))
            .expect("view_image args");
        let error = ViewImageHandler
            .run(&backend, args, live)
            .expect_err("missing image");
        assert!(
            error.starts_with("unable to locate image at `/project/missing.png`: "),
            "{error}"
        );

        let args = ApplyPatchHandler
            .parse(&json!({
                "patch": "*** Begin Patch\n*** Add File: /project/new.txt\n+hello\n*** End Patch"
            }))
            .expect("apply_patch args");
        let outcome = ApplyPatchHandler
            .run(&backend, args, live)
            .expect("apply_patch run");
        assert!(!outcome.is_error);
        assert!(
            text(&outcome).contains("A /project/new.txt"),
            "{}",
            text(&outcome)
        );
        assert_eq!(
            std::fs::read_to_string(scratch.0.join("project/new.txt")).unwrap(),
            "hello\n"
        );

        let args = ApplyPatchHandler
            .parse(&json!({ "patch": "not a patch" }))
            .expect("apply_patch args");
        let outcome = ApplyPatchHandler
            .run(&backend, args, live)
            .expect("apply_patch run");
        assert!(outcome.is_error);
        assert!(
            text(&outcome).starts_with("apply_patch verification failed: invalid patch: "),
            "{}",
            text(&outcome)
        );

        let args = EXEC_COMMAND
            .parse(&json!({ "cmd": "echo hi" }))
            .expect("exec args");
        assert_eq!(
            EXEC_COMMAND.run(&backend, args, live).expect_err("no exec"),
            unavailable_message(CoreTool::ExecCommand)
        );
    }

    #[test]
    fn revoked_owner_withholds_actual_read_find_and_image_results_and_preserves_confirmed_patch() {
        for (handler, args) in [
            (
                &ReadHandler as &dyn ToolHandler,
                json!({"paths":["/project/a.txt"]}),
            ),
            (
                &FindHandler as &dyn ToolHandler,
                json!({"query":"beta","mode":"content"}),
            ),
            (
                &ViewImageHandler as &dyn ToolHandler,
                json!({"path":"/project/pic.png"}),
            ),
        ] {
            let (_scratch, backend) = fixture("owner-result");
            let checks = AtomicU64::new(0);
            let backend = backend
                .with_owner_authority(Arc::new(move || checks.fetch_add(1, Ordering::AcqRel) == 0));
            let outcome = block_on(backend.run_tool(handler, &args, all_on()));
            assert!(outcome.is_error);
            assert_eq!(
                text(&outcome),
                "TOOL_DISABLED: Core owner authorization unavailable or revoked before result delivery."
            );
            assert_eq!(outcome.structured_content, None);
        }
        let (scratch, backend) = fixture("owner-confirmed-edit");
        let checks = AtomicU64::new(0);
        // Positive admission, pre-claim and inside-claim checks. Only after
        // real commit does the synthetic owner guard become false.
        let backend = backend
            .with_owner_authority(Arc::new(move || checks.fetch_add(1, Ordering::AcqRel) < 3));
        let outcome = block_on(backend.run_tool(&ApplyPatchHandler, &json!({"patch":"*** Begin Patch\n*** Add File: /project/ordinary.txt\n+ordinary\n*** End Patch"}), all_on()));
        assert!(!outcome.is_error);
        assert!(text(&outcome).contains("do not replay automatically"));
        assert!(!text(&outcome).contains("/project/ordinary.txt"));
        assert_eq!(
            std::fs::read(scratch.0.join("project/ordinary.txt")).unwrap(),
            b"ordinary\n"
        );
    }

    #[test]
    fn run_tool_owns_parse_guards_blocking_and_join_error() {
        let (_scratch, backend) = fixture("run-tool");
        let search_live = LiveContext {
            capabilities: EffectiveCapabilities {
                search: true,
                ..Default::default()
            },
        };

        let outcome = block_on(backend.run_tool(&PanickingHandler, &json!({}), search_live));
        assert!(outcome.is_error);
        assert_eq!(
            text(&outcome),
            "Invalid arguments for find: query is required"
        );

        let outcome = block_on(backend.run_tool(
            &PanickingHandler,
            &json!({ "query": "beta" }),
            LiveContext::default(),
        ));
        assert!(outcome.is_error);
        assert_eq!(text(&outcome), disabled_message(CoreTool::Find));

        let outcome =
            block_on(backend.run_tool(&PanickingHandler, &json!({ "query": "beta" }), search_live));
        assert!(outcome.is_error);
        assert_eq!(
            text(&outcome),
            "find failed: the file engine task did not complete"
        );

        let outcome = block_on(backend.run_tool(
            &EXEC_COMMAND,
            &json!({ "cmd": "echo hi" }),
            LiveContext::default(),
        ));
        assert!(outcome.is_error);
        assert_eq!(text(&outcome), unavailable_message(CoreTool::ExecCommand));

        let outcome = block_on(backend.run_tool(
            &ReadHandler,
            &json!({ "paths": ["/project/a.txt"] }),
            LiveContext {
                capabilities: EffectiveCapabilities {
                    read: true,
                    ..Default::default()
                },
            },
        ));
        assert!(!outcome.is_error);
        assert!(text(&outcome).contains("\n1\talpha\n2\tbeta\n3\tgamma"));
    }
}
