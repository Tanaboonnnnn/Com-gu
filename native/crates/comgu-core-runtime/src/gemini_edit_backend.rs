//! Windows held-handle workspace edit backend. The host passes its admitted profile
//! and effective capability ceiling; only disk-matched explicit edit grants
//! become held editor roots.

use crate::gemini_patch::PatchPlan;
use crate::gemini_patch::{EditGrant, PatchArgs, PatchError};
use comgu_profile::{HeldEditRoot, WorkspaceEditAuthority, WorkspaceEditFailure};
use std::{cell::Cell, path::PathBuf};

enum EditError {
    Contract(PatchError),
    Unavailable,
    OriginalVerified,
    Unconfirmed,
}

/// Windows opens the retained no-delete-share ancestry on demand, avoiding
/// idle held directory handles. The immutable native identity must match the
/// v3 pairing binding and the live descriptor both times.
struct ApprovedEditRoot {
    path: PathBuf,
    identity: [u8; 24],
}
impl ApprovedEditRoot {
    fn from_trusted_path(path: &Path) -> Result<Self, EditError> {
        let identity: [u8; 24] = comgu_profile::workspace_directory_identity(path)
            .map_err(|_| EditError::Unavailable)?
            .try_into()
            .map_err(|_| EditError::Unavailable)?;
        let held =
            HeldEditRoot::from_trusted_path(path, &identity).map_err(|_| EditError::Unavailable)?;
        if held.identity() != identity {
            return Err(EditError::Contract(PatchError::Conflict));
        }
        Ok(Self {
            path: path.to_owned(),
            identity,
        })
    }
    fn identity(&self) -> Result<Vec<u8>, EditError> {
        Ok(self.identity.to_vec())
    }
    fn apply(&self, args: &PatchArgs, monitor: &Monitor) -> Result<Value, EditError> {
        let held = HeldEditRoot::from_trusted_path(&self.path, &self.identity)
            .map_err(|_| EditError::Unavailable)?;
        let authority = WindowsMonitor {
            monitor,
            identity: self.identity,
            validated: Cell::new(false),
        };
        let mut prepared = None;
        let verified = held
            .replace(args.relative_path(), &authority, |before| {
                let plan = PatchPlan::prepare(args, monitor.caps, before)?;
                let replacement = plan.replacement_bytes().to_vec();
                prepared = Some(plan);
                Ok::<_, PatchError>(replacement)
            })
            .map_err(|failure| match failure {
                WorkspaceEditFailure::Plan(error) => EditError::Contract(error),
                WorkspaceEditFailure::Unsafe => EditError::Contract(PatchError::UnsafeTarget),
                WorkspaceEditFailure::Disabled => EditError::Contract(PatchError::Disabled),
                WorkspaceEditFailure::Conflict => EditError::Contract(PatchError::Conflict),
                WorkspaceEditFailure::Unavailable => EditError::Unavailable,
                WorkspaceEditFailure::OriginalVerified => EditError::OriginalVerified,
                WorkspaceEditFailure::Unconfirmed => EditError::Unconfirmed,
            })?;
        // Actual verified bytes from the retained native descriptor, not a
        // hypothetical plan. The common claim still excludes grant saves.
        if !monitor.current() {
            return Err(EditError::Unconfirmed);
        }
        prepared
            .and_then(|plan| plan.candidate_result_after_byte_verification(verified.bytes()))
            .ok_or(EditError::Unconfirmed)
    }
}
struct WindowsMonitor<'a, 'b> {
    monitor: &'a Monitor<'b>,
    identity: [u8; 24],
    validated: Cell<bool>,
}
impl WorkspaceEditAuthority for WindowsMonitor<'_, '_> {
    fn revalidate(&self, root: &[u8; 24]) -> bool {
        let valid =
            root == &self.identity && self.monitor.caps.require().is_ok() && self.monitor.current();
        self.validated.set(valid);
        valid
    }
    fn still_enabled(&self) -> bool {
        // All supported owner settings changes hold the outer same-process
        // mutation claim. Windows retains the whole no-delete-share ancestry,
        // so this final check requires no I/O or waiting.
        self.validated.get()
            && self.monitor.caps.require().is_ok()
            && self
                .monitor
                .session
                .as_ref()
                .is_none_or(|current| current())
    }
}
use crate::{ApprovedRoot, EffectiveCapabilities, Settings, SettingsError};
use comgu_gemini_gateway::PairingGrant;
use comgu_mcp_server::ToolOutcome;
use serde_json::Value;
use std::path::Path;

/// Shared local preflight: use the identical native identity qualification
/// for owner availability and actual runtime editor composition. Merely being
/// an approved path, or the owner hint being true, never grants a write.
fn qualify_approved_root(
    root: &ApprovedRoot,
    live: EffectiveCapabilities,
) -> Option<ApprovedEditRoot> {
    if !live.read || !live.edit {
        return None;
    }
    ApprovedEditRoot::from_trusted_path(&root.path).ok()
}

pub(crate) fn edit_available(
    settings: &Settings,
    alias: &str,
    host: EffectiveCapabilities,
) -> bool {
    let live = settings.restrict(host);
    settings
        .approved_roots
        .iter()
        .find(|root| root.alias == alias)
        .and_then(|root| qualify_approved_root(root, live))
        .is_some()
}

struct HeldEditor {
    alias: String,
    root: ApprovedEditRoot,
}

pub(crate) struct GeminiWorkspaceEditor {
    all_aliases: Vec<String>,
    edit_aliases: Vec<String>,
    editors: Vec<HeldEditor>,
    grant: PairingGrant,
    // Private fixture instrumentation: notify only when an admitted edit
    // has reached the common transaction claim, not merely HTTP submission.
    #[cfg(test)]
    before_claim: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>>,
}

impl GeminiWorkspaceEditor {
    /// Returns no editor when there are no qualifying native handles. In that
    /// case the owner may keep its original read-find:v2 pairing. An identity/
    /// settings disagreement is an error, never an unchecked write.
    pub(crate) fn start(
        settings: &Settings,
        profile: &Path,
        host_ceiling: EffectiveCapabilities,
        generic: &[(String, Vec<u8>)],
    ) -> Result<Option<Self>, SettingsError> {
        let live = settings.restrict(host_ceiling);
        if !live.read || !live.edit {
            return Ok(None);
        }
        let all_aliases = settings
            .approved_roots
            .iter()
            .filter(|root| root.gemini != "off")
            .map(|root| root.alias.clone())
            .collect();
        let mut editors = Vec::new();
        let mut edit_aliases = Vec::new();
        let mut pin_identities = Vec::new();
        for root in settings
            .approved_roots
            .iter()
            .filter(|root| root.gemini == "edit" || root.gemini == "full")
        {
            let qualified = if root.gemini == "full" {
                let Some(caps) = settings.gemini_full_capabilities(&root.alias, host_ceiling)
                else {
                    continue;
                };
                caps
            } else {
                live
            };
            let Some(held) = qualify_approved_root(root, qualified) else {
                continue;
            };
            let Ok(identity) = held.identity() else {
                continue;
            };
            edit_aliases.push(root.alias.clone());
            pin_identities.push((root.alias.clone(), identity));
            editors.push(HeldEditor {
                alias: root.alias.clone(),
                root: held,
            });
        }
        if editors.is_empty() {
            return Ok(None);
        }
        // This compares the exact identity of each held root with the current
        // persisted edit mode, host ceiling and generation. A future relaunch
        // that can open an additional root must issue a new pairing.
        let grant = settings.live_pairing_grant_with_generic(
            profile,
            host_ceiling,
            &pin_identities,
            generic,
        )?;
        Ok(Some(Self {
            all_aliases,
            edit_aliases,
            editors,
            grant,
            #[cfg(test)]
            before_claim: std::sync::Mutex::new(None),
        }))
    }

    pub(crate) fn edit_aliases(&self) -> &[String] {
        &self.edit_aliases
    }

    pub(crate) fn grant(&self) -> PairingGrant {
        self.grant.clone()
    }

    #[cfg(test)]
    pub(crate) fn notify_next_claim(&self, signal: std::sync::mpsc::Sender<()>) {
        *self.before_claim.lock().unwrap() = Some(signal);
    }

    /// Intended to run in spawn_blocking, after the same gateway/raw-route
    /// grant has already admitted the MCP request. Whole transaction claim
    /// serializes native ChatGPT V4A and supported owner Settings::edit calls.
    pub(crate) fn patch(&self, args: &Value, live: EffectiveCapabilities) -> ToolOutcome {
        self.patch_authorized(args, live, None)
    }

    pub(crate) fn patch_authorized(
        &self,
        args: &Value,
        live: EffectiveCapabilities,
        session: Option<comgu_files::OwnerAuthority>,
    ) -> ToolOutcome {
        let Some(mut input) = args.as_object().cloned() else {
            return ToolOutcome::error(PatchError::InvalidArguments.message());
        };
        let alias = match input.remove("workspace") {
            None if self.all_aliases.len() == 1 => self.all_aliases.first(),
            Some(Value::String(ref name)) => self.all_aliases.iter().find(|alias| *alias == name),
            _ => None,
        };
        let Some(alias) = alias else {
            return ToolOutcome::error(
                "WORKSPACE_REQUIRED: choose one enabled folder from the workspace field in tools/list.",
            );
        };
        let Some(editor) = self.editors.iter().find(|editor| editor.alias == *alias) else {
            return ToolOutcome::error(PatchError::Disabled.message());
        };
        let args = match PatchArgs::parse(&Value::Object(input)) {
            Ok(args) => args,
            Err(error) => return ToolOutcome::error(error.message()),
        };
        // This is a trusted effective capability projection, not caller data.
        let caps = EditGrant {
            host_read: live.read,
            host_edit: live.edit,
            folder_edit: true,
            read_only: !live.edit,
        };
        if let Err(error) = caps.require() {
            return ToolOutcome::error(error.message());
        }
        #[cfg(test)]
        if let Some(signal) = self.before_claim.lock().unwrap().take() {
            let _ = signal.send(());
        }
        let Some(_mutation) = comgu_files::claim_mutation() else {
            return ToolOutcome::error(PatchError::Conflict.message());
        };
        let monitor = Monitor {
            grant: &self.grant,
            caps,
            session,
        };
        match editor.root.apply(&args, &monitor) {
            Ok(result) => ToolOutcome {
                content: vec![comgu_mcp_server::ToolContent::Text(result.to_string())],
                is_error: false,
                structured_content: Some(result),
            },
            Err(error) => ToolOutcome::error(match error {
                EditError::Contract(error) => error.message(),
                EditError::Unavailable => {
                    "TOOL_UNAVAILABLE: native workspace editing is not available."
                }
                EditError::OriginalVerified => "PATCH_FAILED: original content verified.",
                EditError::Unconfirmed => {
                    "PATCH_UNCONFIRMED: inspect the file and local backup before retrying."
                }
            }),
        }
    }
}

struct Monitor<'a> {
    grant: &'a PairingGrant,
    caps: EditGrant,
    session: Option<comgu_files::OwnerAuthority>,
}
impl Monitor<'_> {
    fn current(&self) -> bool {
        self.grant.is_current() && self.session.as_ref().is_none_or(|current| current())
    }
}
