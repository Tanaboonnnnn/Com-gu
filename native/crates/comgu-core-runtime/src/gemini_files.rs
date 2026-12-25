//! A Gemini workspace selection is a routing decision, not a path hint. The
//! selected file engine contains just one approved root, even when a client
//! supplies multiple paths/globs or searches without a path.

use crate::{ApprovedRoot, RuntimeError};
use comgu_core_backend::{NativeCoreBackend, parse_read_args};
use comgu_files::ApprovedRoots;
use comgu_mcp_server::{
    BoxFuture, CoreBackend, CoreTool, EffectiveCapabilities, ToolCall, ToolOutcome,
};
use serde_json::Value;
use std::sync::Arc;

pub(crate) struct GeminiFiles {
    aliases: Vec<String>,
    engines: Vec<NativeCoreBackend>,
    #[cfg(all(test, windows))]
    editor: Option<Arc<crate::gemini_edit_backend::GeminiWorkspaceEditor>>,
}

impl GeminiFiles {
    pub(crate) fn from_settings(settings: &[ApprovedRoot]) -> Result<Self, RuntimeError> {
        let scope = ApprovedRoots::new();
        for grant in settings
            .iter()
            .filter(|grant| matches!(grant.gemini.as_str(), "read" | "edit"))
        {
            scope
                .add_root(&grant.alias, &grant.path)
                .map_err(|_| RuntimeError::ApprovedRoot)?;
        }
        let (aliases, engines) = scope
            .into_individual()
            .map_err(|_| RuntimeError::ApprovedRoot)?
            .into_iter()
            .map(|(alias, roots)| (alias, NativeCoreBackend::new(Arc::new(roots))))
            .unzip();
        Ok(Self {
            aliases,
            engines,
            #[cfg(all(test, windows))]
            editor: None,
        })
    }

    #[cfg(all(test, windows))]
    pub(crate) fn with_editor(
        mut self,
        editor: Option<Arc<crate::gemini_edit_backend::GeminiWorkspaceEditor>>,
    ) -> Self {
        self.editor = editor;
        self
    }

    pub(crate) fn capabilities(&self, host: EffectiveCapabilities) -> EffectiveCapabilities {
        EffectiveCapabilities {
            read: !self.aliases.is_empty() && host.read,
            search: !self.aliases.is_empty() && host.search,
            edit: host.read
                && host.edit
                && self
                    .gemini_edit_workspaces()
                    .is_some_and(|aliases| !aliases.is_empty()),
            ..EffectiveCapabilities::default()
        }
    }
}

/// Supply the chosen workspace as a relative path's base, never normalize
/// away components before the native authority validates them. Absolute virtual
/// and native paths keep their original spelling and the same single-root guard.
fn scope_path(alias: &str, path: &str) -> String {
    let path = path.trim();
    let bytes = path.as_bytes();
    let drive_absolute = cfg!(windows)
        && bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    if path.starts_with('/') || (cfg!(windows) && path.starts_with('\\')) || drive_absolute {
        path.to_owned()
    } else if path.is_empty() {
        format!("/{alias}")
    } else {
        format!("/{alias}/{path}")
    }
}

impl CoreBackend for GeminiFiles {
    fn gemini_read_workspaces(&self) -> Option<&[String]> {
        Some(&self.aliases)
    }

    #[cfg(all(test, windows))]
    fn gemini_edit_workspaces(&self) -> Option<&[String]> {
        self.editor.as_ref().map(|editor| editor.edit_aliases())
    }

    #[cfg(all(test, windows))]
    fn call_gemini_patch<'a>(
        &'a self,
        arguments: &'a Value,
        live: comgu_mcp_server::LiveContext,
    ) -> BoxFuture<'a, ToolOutcome> {
        Box::pin(async move {
            let Some(editor) = self.editor.clone() else {
                return ToolOutcome::error("TOOL_DISABLED: workspace editing is not available.");
            };
            let args = arguments.clone();
            match tokio::task::spawn_blocking(move || editor.patch(&args, live.capabilities)).await
            {
                Ok(outcome) => outcome,
                Err(_) => {
                    ToolOutcome::error("PATCH_UNCONFIRMED: inspect the file before retrying.")
                }
            }
        })
    }

    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
        Box::pin(async move {
            if !matches!(call.tool, CoreTool::Read | CoreTool::Find) {
                return ToolOutcome::error("TOOL_DISABLED: unsupported Gemini file tool.");
            }
            let Some(mut input) = call.arguments.as_object().cloned() else {
                return ToolOutcome::error("Invalid arguments: expected an object.");
            };
            let selection = match input.remove("workspace") {
                None if self.aliases.len() == 1 => Some(0),
                Some(Value::String(name)) => self.aliases.iter().position(|alias| alias == &name),
                _ => None,
            };
            let Some(index) = selection else {
                return ToolOutcome::error(
                    "WORKSPACE_REQUIRED: choose one enabled folder from the workspace field in tools/list.",
                );
            };
            let alias = &self.aliases[index];
            if call.tool == CoreTool::Read {
                if !call.live.capabilities.read {
                    return ToolOutcome::error("TOOL_DISABLED: reading is not enabled.");
                }
                let mut args = match parse_read_args(&Value::Object(input)) {
                    Ok(args) => args,
                    Err(message) => return ToolOutcome::error(message),
                };
                for path in &mut args.paths {
                    *path = scope_path(alias, path);
                }
                let engine = self.engines[index].clone();
                return match tokio::task::spawn_blocking(move || {
                    crate::gemini_read::execute(engine.files(), &args)
                })
                .await
                {
                    Ok(outcome) => outcome,
                    Err(_) => {
                        ToolOutcome::error("read failed: the file engine task did not complete")
                    }
                };
            }
            if let Some(Value::String(path)) = input.get_mut("path") {
                *path = scope_path(alias, path);
            }
            let arguments = Value::Object(input);
            self.engines[index]
                .call(ToolCall {
                    arguments: &arguments,
                    ..call
                })
                .await
        })
    }
}
