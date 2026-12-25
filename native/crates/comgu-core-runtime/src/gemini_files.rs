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
    legacy_aliases: Vec<String>,
    full: Vec<(String, EffectiveCapabilities)>,
    engines: Vec<NativeCoreBackend>,
    grant: Option<PairingGrant>,
    generic_edit_aliases: Vec<String>,
    #[cfg(windows)]
    legacy_edit_aliases: Vec<String>,
    #[cfg(windows)]
    editor: Option<Arc<crate::gemini_edit_backend::GeminiWorkspaceEditor>>,
}

impl GeminiFiles {
    fn from_settings(settings: &[ApprovedRoot]) -> Result<Self, RuntimeError> {
        let scope = ApprovedRoots::new();
        for grant in settings
            .iter()
            .filter(|grant| matches!(grant.gemini.as_str(), "read" | "edit" | "full"))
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
        let legacy_aliases = settings
            .iter()
            .filter(|root| matches!(root.gemini.as_str(), "read" | "edit"))
            .map(|root| root.alias.clone())
            .collect();
        Ok(Self {
            aliases,
            legacy_aliases,
            full: Vec::new(),
            engines,
            grant: None,
            generic_edit_aliases: Vec::new(),
            #[cfg(windows)]
            legacy_edit_aliases: Vec::new(),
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
        let full: Vec<_> = settings
            .approved_roots
            .iter()
            .filter_map(|root| {
                settings
                    .gemini_full_capabilities(&root.alias, host)
                    .map(|caps| (root.alias.clone(), caps))
            })
            .collect();
        let legacy = |alias: &str| !full.iter().any(|(name, _)| name == alias);

        #[cfg(windows)]
        match crate::gemini_edit_backend::GeminiWorkspaceEditor::start(
            settings, profile, host, &generic,
        ) {
            Ok(Some(editor)) => {
                files.grant = Some(editor.grant());
                files.generic_edit_aliases = generic
                    .iter()
                    .filter(|(alias, _)| legacy(alias))
                    .map(|(alias, _)| alias.clone())
                    .collect();
                files.legacy_edit_aliases = editor
                    .edit_aliases()
                    .iter()
                    .filter(|alias| legacy(alias))
                    .cloned()
                    .collect();
                files.full = full;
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
            files.generic_edit_aliases = generic
                .into_iter()
                .filter(|(alias, _)| legacy(alias))
                .map(|(alias, _)| alias)
                .collect();
            files.full = full;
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
        let mut caps = EffectiveCapabilities {
            read: !self.legacy_aliases.is_empty() && host.read,
            search: !self.legacy_aliases.is_empty() && host.search,
            edit: host.read
                && host.edit
                && (!self.generic_edit_aliases.is_empty()
                    || self
                        .gemini_edit_workspaces()
                        .is_some_and(|aliases| !aliases.is_empty())),
            ..EffectiveCapabilities::default()
        };
        for (_, full) in &self.full {
            let full = host.intersection(*full);
            caps.browse |= full.browse;
            caps.search |= full.search;
            caps.read |= full.read;
            caps.metadata |= full.metadata;
            caps.create |= full.create;
            caps.edit |= full.edit;
            caps.move_file |= full.move_file;
            caps.delete_file |= full.delete_file;
        }
        caps
    }

    fn selected<'a>(
        &'a self,
        input: &mut serde_json::Map<String, Value>,
        authenticated: bool,
    ) -> Option<&'a str> {
        let aliases = if authenticated {
            &self.aliases
        } else {
            &self.legacy_aliases
        };
        match input.remove("workspace") {
            None if aliases.len() == 1 => aliases.first().map(String::as_str),
            Some(Value::String(name)) => aliases
                .iter()
                .find(|alias| **alias == name)
                .map(String::as_str),
            _ => None,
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
        Some(&self.legacy_aliases)
    }

    fn gemini_view_image(&self) -> bool {
        self.grant.is_some() && !self.legacy_aliases.is_empty()
    }

    fn gemini_apply_patch_workspaces(&self) -> Option<&[String]> {
        (!self.generic_edit_aliases.is_empty()).then_some(self.generic_edit_aliases.as_slice())
    }

    fn gemini_full_workspaces(&self) -> &[(String, EffectiveCapabilities)] {
        &self.full
    }

    #[cfg(windows)]
    fn gemini_edit_workspaces(&self) -> Option<&[String]> {
        (!self.legacy_edit_aliases.is_empty()).then_some(self.legacy_edit_aliases.as_slice())
    }

    #[cfg(windows)]
    fn gemini_authenticated_edit_workspaces(&self) -> Option<&[String]> {
        self.editor.as_ref().map(|editor| editor.edit_aliases())
    }

    fn call_gemini_authenticated<'a>(
        &'a self,
        call: ToolCall<'a>,
        current: comgu_files::OwnerAuthority,
    ) -> BoxFuture<'a, ToolOutcome> {
        Box::pin(async move {
            let Some(mut input) = call.arguments.as_object().cloned() else {
                return ToolOutcome::error("Invalid arguments: expected an object.");
            };
            let Some(alias) = self.selected(&mut input, true) else {
                return ToolOutcome::error(
                    "WORKSPACE_REQUIRED: choose one enabled folder in tools/list.",
                );
            };
            let text_digest = if call.tool == CoreTool::Read {
                match input.remove("text_digest") {
                    None => false,
                    Some(Value::Bool(value)) => value,
                    _ => {
                        return ToolOutcome::error(
                            "Invalid arguments: text_digest must be boolean.",
                        );
                    }
                }
            } else {
                false
            };
            let Some(grant) = self.grant.clone() else {
                return ToolOutcome::error(comgu_files::OWNER_AUTHORITY_REVOKED);
            };
            let authority: comgu_files::OwnerAuthority =
                Arc::new(move || grant.is_current() && current());
            let check = Arc::clone(&authority);
            if !tokio::task::spawn_blocking(move || check())
                .await
                .unwrap_or(false)
            {
                return ToolOutcome::error(comgu_files::OWNER_AUTHORITY_REVOKED);
            }
            if let Some((_, full)) = self.full.iter().find(|(name, _)| name == alias) {
                if !matches!(
                    call.tool,
                    CoreTool::Read | CoreTool::Find | CoreTool::ViewImage | CoreTool::ApplyPatch
                ) {
                    return ToolOutcome::error(
                        "TOOL_DISABLED: unsupported equivalent workspace tool.",
                    );
                }
                let Some(index) = self.aliases.iter().position(|name| name == alias) else {
                    return ToolOutcome::error(comgu_files::OWNER_AUTHORITY_REVOKED);
                };
                if call.tool == CoreTool::Read {
                    let mut args = match parse_read_args(&Value::Object(input.clone())) {
                        Ok(args) => args,
                        Err(message) => return ToolOutcome::error(message),
                    };
                    for path in &mut args.paths {
                        *path = scope_path(alias, path);
                    }
                    if text_digest {
                        if !full.read || !call.live.capabilities.read {
                            return ToolOutcome::error(
                                "TOOL_DISABLED: exact text digest needs Read permission.",
                            );
                        }
                        let engine = self.engines[index].clone();
                        return tokio::task::spawn_blocking(move || {
                            if !authority() {
                                return ToolOutcome::error(comgu_files::OWNER_AUTHORITY_REVOKED);
                            }
                            let outcome = crate::gemini_read::execute(engine.files(), &args);
                            if authority() {
                                outcome
                            } else {
                                ToolOutcome::error(comgu_files::OWNER_AUTHORITY_REVOKED)
                            }
                        })
                        .await
                        .unwrap_or_else(|_| {
                            ToolOutcome::error("read failed: file digest unavailable")
                        });
                    }
                    input.insert("paths".into(), serde_json::json!(args.paths));
                } else if let Some(Value::String(path)) = input.get_mut("path") {
                    *path = scope_path(alias, path);
                }
                let arguments = Value::Object(input);
                let live = comgu_mcp_server::LiveContext {
                    capabilities: call.live.capabilities.intersection(*full),
                };
                return self.engines[index]
                    .clone()
                    .with_owner_authority(authority)
                    .call(ToolCall {
                        arguments: &arguments,
                        live,
                        ..call
                    })
                    .await;
            }
            // Custom legacy grant remains exactly as before; selecting a
            // different full workspace can never supply permissions to it.
            input.insert("workspace".into(), serde_json::json!(alias));
            let arguments = Value::Object(input);
            self.call_legacy(
                ToolCall {
                    arguments: &arguments,
                    ..call
                },
                Some(authority),
            )
            .await
        })
    }

    #[cfg(windows)]
    fn call_gemini_authenticated_patch<'a>(
        &'a self,
        arguments: &'a Value,
        live: comgu_mcp_server::LiveContext,
        current: comgu_files::OwnerAuthority,
    ) -> BoxFuture<'a, ToolOutcome> {
        Box::pin(async move {
            let Some(mut input) = arguments.as_object().cloned() else {
                return ToolOutcome::error("Invalid arguments: expected an object.");
            };
            let Some(alias) = self.selected(&mut input, true) else {
                return ToolOutcome::error(
                    "WORKSPACE_REQUIRED: choose one enabled folder in tools/list.",
                );
            };
            let Some(editor) = self.editor.clone() else {
                return ToolOutcome::error("TOOL_DISABLED: workspace editing unavailable.");
            };
            let caps = self
                .full
                .iter()
                .find(|(name, _)| name == alias)
                .map_or(live.capabilities, |(_, full)| {
                    live.capabilities.intersection(*full)
                });
            input.insert("workspace".into(), serde_json::json!(alias));
            match tokio::task::spawn_blocking(move || {
                editor.patch_authorized(&Value::Object(input), caps, Some(current))
            })
            .await
            {
                Ok(outcome) => outcome,
                Err(_) => {
                    ToolOutcome::error("PATCH_UNCONFIRMED: inspect the file before retrying.")
                }
            }
        })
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
            let Some(mut input) = arguments.as_object().cloned() else {
                return ToolOutcome::error("Invalid arguments: expected an object.");
            };
            let Some(alias) = self.selected(&mut input, false) else {
                return ToolOutcome::error("WORKSPACE_REQUIRED: choose a legacy shared folder.");
            };
            input.insert("workspace".into(), serde_json::json!(alias));
            let args = Value::Object(input);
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
        self.call_legacy(call, None)
    }
}

impl GeminiFiles {
    fn call_legacy<'a>(
        &'a self,
        call: ToolCall<'a>,
        session: Option<comgu_files::OwnerAuthority>,
    ) -> BoxFuture<'a, ToolOutcome> {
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
            let selection = self
                .selected(&mut input, false)
                .and_then(|alias| self.aliases.iter().position(|name| name == alias));
            let Some(index) = selection else {
                return ToolOutcome::error(
                    "WORKSPACE_REQUIRED: choose one enabled folder from the workspace field in tools/list.",
                );
            };
            let alias = &self.aliases[index];
            let Some(grant) = self.grant.clone() else {
                return ToolOutcome::error(comgu_files::OWNER_AUTHORITY_REVOKED);
            };
            let current: comgu_files::OwnerAuthority = Arc::new(move || {
                grant.is_current() && session.as_ref().is_none_or(|guard| guard())
            });
            if call.tool == CoreTool::ApplyPatch {
                if !call.live.capabilities.read
                    || !call.live.capabilities.edit
                    || !self.generic_edit_aliases.contains(alias)
                {
                    return ToolOutcome::error(
                        "TOOL_DISABLED: updates require an explicitly Edit-shared workspace and live read/edit permissions.",
                    );
                }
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
                        &|| current(),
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
                    if !current() {
                        return ToolOutcome::error(comgu_files::OWNER_AUTHORITY_REVOKED);
                    }
                    let outcome = crate::gemini_read::execute(engine.files(), &args);
                    if current() {
                        outcome
                    } else {
                        ToolOutcome::error(comgu_files::OWNER_AUTHORITY_REVOKED)
                    }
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
            // Native image and find retain exact queued/result authority;
            // the authenticated mixed-scope caller also carries its session.
            self.engines[index]
                .clone()
                .with_owner_authority(current)
                .call(ToolCall {
                    arguments: &arguments,
                    ..call
                })
                .await
        })
    }
}
