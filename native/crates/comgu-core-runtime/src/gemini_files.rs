//! A Gemini workspace selection is a routing decision, not a path hint. The
//! selected file engine contains just one approved root, even when a client
//! supplies multiple paths/globs or searches without a path.

use crate::{ApprovedRoot, RuntimeError, Settings};
use comgu_core_backend::{NativeCoreBackend, parse_apply_patch_args, parse_read_args};
use comgu_files::ApprovedRoots;
use comgu_gemini_gateway::PairingGrant;
use comgu_mcp_server::{
    BoxFuture, CoreBackend, CoreTool, EffectiveCapabilities, McpServer, ToolCall, ToolOutcome,
};
use serde_json::Value;
use std::{path::Path, sync::Arc};

pub(crate) struct GeminiFiles {
    aliases: Vec<String>,
    engines: Vec<NativeCoreBackend>,
    grant: Option<PairingGrant>,
    generic_edit_aliases: Vec<String>,
    #[cfg(windows)]
    editor: Option<Arc<crate::gemini_edit_backend::GeminiWorkspaceEditor>>,
}

impl GeminiFiles {
    fn from_settings(settings: &[ApprovedRoot]) -> Result<Self, RuntimeError> {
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
            grant: None,
            generic_edit_aliases: Vec::new(),
            #[cfg(windows)]
            editor: None,
        })
    }

    /// Compose the real host-owned workspace backend and the one grant used by
    /// both raw route admission and OAuth. The Core-equivalent generic V4A
    /// updates and the stricter held snippet editor are separately qualified
    /// and bound into that exact grant. A scope disagreement is terminal,
    /// not a broader or weaker fallback.
    pub(crate) fn from_profile(
        settings: &Settings,
        profile: &Path,
        host: EffectiveCapabilities,
    ) -> Result<Self, RuntimeError> {
        let mut files = Self::from_settings(&settings.approved_roots)?;
        let generic = settings.gemini_generic_edit_roots(host);
        #[cfg(windows)]
        match crate::gemini_edit_backend::GeminiWorkspaceEditor::start(
            settings, profile, host, &generic,
        ) {
            Ok(Some(editor)) => {
                files.grant = Some(editor.grant());
                files.generic_edit_aliases =
                    generic.iter().map(|(alias, _)| alias.clone()).collect();
                files.editor = Some(Arc::new(editor));
                return Ok(files);
            }
            Ok(None) => {}
            Err(_) => return Ok(files),
        }
        files.grant = if generic.is_empty() {
            settings.live_pairing_grant(profile, host, &[]).ok()
        } else {
            settings
                .live_pairing_grant_with_generic(profile, host, &[], &generic)
                .ok()
        };
        if files.grant.is_some() {
            files.generic_edit_aliases = generic.into_iter().map(|(alias, _)| alias).collect();
        }
        Ok(files)
    }

    /// The host can clone this exact grant for OAuth issuance and raw route
    /// credential rotation, but cannot provide a replacement guard.
    pub(crate) fn pairing_grant(&self) -> Option<PairingGrant> {
        self.grant.clone()
    }

    /// There is no raw-route alternate grant; the same scoped binding used
    /// for gateway issuance is the live admission guard for this backend.
    pub(crate) fn configure_server(
        self,
        server: McpServer,
        host: EffectiveCapabilities,
    ) -> McpServer {
        let grant = self.pairing_grant();
        server
            .with_gemini_backend(self.capabilities(host), self)
            .with_gemini_guard(move || grant.as_ref().is_some_and(|grant| grant.is_current()))
    }

    #[cfg(all(test, windows))]
    pub(crate) fn fixture_editor(
        &self,
    ) -> Option<Arc<crate::gemini_edit_backend::GeminiWorkspaceEditor>> {
        self.editor.clone()
    }

    pub(crate) fn capabilities(&self, host: EffectiveCapabilities) -> EffectiveCapabilities {
        EffectiveCapabilities {
            read: !self.aliases.is_empty() && host.read,
            search: !self.aliases.is_empty() && host.search,
            edit: host.read
                && host.edit
                && (!self.generic_edit_aliases.is_empty()
                    || self
                        .gemini_edit_workspaces()
                        .is_some_and(|aliases| !aliases.is_empty())),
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

    fn gemini_view_image(&self) -> bool {
        self.grant.is_some() && !self.aliases.is_empty()
    }

    fn gemini_apply_patch_workspaces(&self) -> Option<&[String]> {
        (!self.generic_edit_aliases.is_empty()).then_some(self.generic_edit_aliases.as_slice())
    }

    #[cfg(windows)]
    fn gemini_edit_workspaces(&self) -> Option<&[String]> {
        self.editor.as_ref().map(|editor| editor.edit_aliases())
    }

    #[cfg(windows)]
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
            if !matches!(
                call.tool,
                CoreTool::Read | CoreTool::Find | CoreTool::ViewImage | CoreTool::ApplyPatch
            ) {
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
            if call.tool == CoreTool::ApplyPatch {
                if !call.live.capabilities.read
                    || !call.live.capabilities.edit
                    || !self.generic_edit_aliases.contains(alias)
                {
                    return ToolOutcome::error(
                        "TOOL_DISABLED: updates require an explicitly Edit-shared workspace and live read/edit permissions.",
                    );
                }
                let Some(grant) = self.grant.clone() else {
                    return ToolOutcome::error(
                        "TOOL_DISABLED: Gemini workspace authorization unavailable.",
                    );
                };
                let args = match parse_apply_patch_args(&Value::Object(input)) {
                    Ok(args) => args,
                    Err(message) => return ToolOutcome::error(message),
                };
                let engine = self.engines[index].clone();
                return match tokio::task::spawn_blocking(move || {
                    // Same V4A parser, whole mutation claim, verified Core
                    // FileEngine and root policy. Edit sharing grants only
                    // updates to existing files; no create/move/delete.
                    let result = comgu_patch::apply_patch_authorized(
                        engine.files(),
                        &args.patch,
                        comgu_patch::Capabilities {
                            edit: true,
                            ..Default::default()
                        },
                        &|| grant.is_current(),
                    );
                    if result.is_error || result.changes.is_empty() {
                        ToolOutcome::error(format!(
                            "{} Inspect affected files before retrying; do not blindly replay.",
                            result.text
                        ))
                    } else {
                        ToolOutcome {
                            content: vec![comgu_mcp_server::ToolContent::Text(result.text)],
                            is_error: false,
                            structured_content: Some(serde_json::json!({"status":"updated"})),
                        }
                    }
                })
                .await
                {
                    Ok(outcome) => outcome,
                    Err(_) => ToolOutcome::error(
                        "PATCH_UNCONFIRMED: inspect the files before retrying. Do not replay.",
                    ),
                };
            }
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
            if call.tool == CoreTool::ViewImage {
                let Some(grant) = self.grant.clone() else {
                    return ToolOutcome::error(
                        "TOOL_DISABLED: Gemini workspace authorization unavailable.",
                    );
                };
                // Same native image handler, one approved-root engine. A
                // queued blocking read must still verify the exact owner
                // grant before reading and again before returning bytes.
                return self.engines[index]
                    .clone()
                    .with_owner_authority(Arc::new(move || grant.is_current()))
                    .call(ToolCall {
                        arguments: &arguments,
                        ..call
                    })
                    .await;
            }
            self.engines[index]
                .call(ToolCall {
                    arguments: &arguments,
                    ..call
                })
                .await
        })
    }
}
