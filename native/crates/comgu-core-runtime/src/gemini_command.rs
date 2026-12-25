//! Authenticated Gemini terminal adapter. It adds ownership and durable
//! receipts to the ordinary single-workspace native Core process manager,
//! never a second shell implementation or a raw MCP route.
use crate::{EffectiveCapabilities, Settings};
use comgu_exec::{ScopedExecOwner, ScopedExecRecorder, ScopedExecReply};
use comgu_files::{ApprovedRoots, OwnerAuthority, RootAuthority};
use comgu_gemini_gateway::{PairingGrant, crypto};
use comgu_jobs::JobRuntime;
use comgu_mcp_server::{
    CoreTool, ToolContent, ToolOutcome,
    server::{GeminiCommandAuthority, GeminiCommandBackend},
};
use comgu_profile::ProfileLease;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

const MAX_OWNERS: usize = 64;
const REFUSED: &str = "TOOL_DISABLED: scoped Gemini command authorization unavailable or revoked.";
const LIMITS: &str = if cfg!(windows) {
    "Native Core confinement: Windows restricts writes; reads and network access are not isolated by the restricted token."
} else {
    "Native Core confinement: Linux filesystem and network policy applies; GUI and local IPC are not independently isolated."
};

struct Workspace {
    alias: String,
    identity: Vec<u8>,
    roots: Arc<ApprovedRoots>,
}
struct Owner {
    current: OwnerAuthority,
    terminal: Arc<ScopedExecOwner>,
}

pub(crate) struct GeminiCommandService {
    workspaces: Vec<Workspace>,
    grant: PairingGrant,
    stopped: Arc<AtomicBool>,
    owners: Mutex<HashMap<[u8; 32], Owner>>,
    lease: Arc<ProfileLease>,
    jobs: Arc<JobRuntime>,
    recorder: ScopedExecRecorder,
}
impl GeminiCommandService {
    pub(crate) fn new(
        settings: &Settings,
        host: EffectiveCapabilities,
        grant: PairingGrant,
        lease: Arc<ProfileLease>,
        jobs: Arc<JobRuntime>,
        recorder: ScopedExecRecorder,
    ) -> Option<Self> {
        if !grant.is_current() {
            return None;
        }
        let workspaces: Vec<_> = settings
            .gemini_command_roots(host)
            .into_iter()
            .map(|(alias, identity)| {
                let root = settings
                    .approved_roots
                    .iter()
                    .find(|root| root.alias == alias)?;
                let roots = ApprovedRoots::new();
                roots.add_root(&alias, &root.path).ok()?;
                // The registry canonicalizes independently. Never retain a
                // different physical directory observed during registration.
                let snapshot = roots.snapshot();
                if snapshot.root_path(&alias) != Some(root.path.as_path())
                    || settings.gemini_command_selection(&alias, host)?.identity()
                        != identity.as_slice()
                {
                    return None;
                }
                Some(Workspace {
                    alias,
                    identity,
                    roots: Arc::new(roots),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        if workspaces.is_empty() || !grant.is_current() {
            return None;
        }
        Some(Self {
            workspaces,
            grant,
            stopped: Arc::new(AtomicBool::new(false)),
            owners: Mutex::new(HashMap::new()),
            lease,
            jobs,
            recorder,
        })
    }
    fn current(&self) -> bool {
        !self.stopped.load(Ordering::Acquire) && self.grant.is_current()
    }
    fn workspace(&self, alias: Option<&str>) -> Result<&Workspace, String> {
        match alias {
            Some(alias) => self
                .workspaces
                .iter()
                .find(|workspace| workspace.alias == alias)
                .ok_or_else(|| "Gemini command workspace unavailable".into()),
            None if self.workspaces.len() == 1 => Ok(&self.workspaces[0]),
            None => Err("Select one explicitly approved command workspace.".into()),
        }
    }

    fn owner(
        &self,
        workspace: &Workspace,
        authority: &GeminiCommandAuthority,
    ) -> Result<Arc<ScopedExecOwner>, String> {
        let request = authority.request_current();
        if !self.current() || !request() {
            return Err(REFUSED.into());
        }
        let principal = authority.principal();
        // No access token, listener, transient connection or raw client id is
        // persisted. Fresh access tokens for the same paired principal can
        // recover receipts when (and only when) the exact grant still matches.
        let material = serde_json::to_vec(&(
            "comgu:scoped-native-command-owner:v1",
            principal,
            self.grant.digest(),
            &workspace.alias,
            &workspace.identity,
        ))
        .map_err(|_| REFUSED.to_owned())?;
        let scope = crypto::sha256(&material);
        let mut owners = self.owners.lock().map_err(|_| REFUSED.to_owned())?;
        // Retired runtime owners never get their old native session ids back,
        // even if a fresh route for the same principal becomes available.
        let retired = owners
            .iter()
            .filter_map(|(key, owner)| (!(owner.current)()).then_some(*key))
            .collect::<Vec<_>>();
        let stale = retired
            .into_iter()
            .filter_map(|key| owners.remove(&key))
            .collect::<Vec<_>>();
        // Release the mutex while retiring native processes; no unrelated
        // owner spends a lengthy shutdown inside a shared map lock.
        drop(owners);
        for owner in stale {
            owner.terminal.shutdown();
        }
        let mut owners = self.owners.lock().map_err(|_| REFUSED.to_owned())?;
        if !self.current() || !request() {
            return Err(REFUSED.into());
        }
        if let Some(owner) = owners.get(&scope) {
            return if (owner.current)() {
                Ok(Arc::clone(&owner.terminal))
            } else {
                Err(REFUSED.into())
            };
        }
        if owners.len() >= MAX_OWNERS {
            return Err("Scoped command owner capacity reached; no command started.".into());
        }
        let lifetime = authority.lifetime_current();
        let grant = self.grant.clone();
        let stopped = Arc::clone(&self.stopped);
        let owner_current: OwnerAuthority =
            Arc::new(move || !stopped.load(Ordering::Acquire) && grant.is_current() && lifetime());
        let terminal = Arc::new(ScopedExecOwner::new(
            scope,
            Arc::clone(&workspace.roots),
            Arc::clone(&self.lease),
            Arc::clone(&self.jobs),
            self.recorder.clone(),
            Arc::clone(&owner_current),
        )?);
        owners.insert(
            scope,
            Owner {
                current: owner_current,
                terminal: Arc::clone(&terminal),
            },
        );
        Ok(terminal)
    }

    fn run(
        &self,
        tool: CoreTool,
        args: &Value,
        authority: &GeminiCommandAuthority,
    ) -> Result<ScopedExecReply, String> {
        let request = authority.request_current();
        if !self.current() || !request() {
            return Err(REFUSED.into());
        }
        let mut args = args
            .as_object()
            .ok_or("Arguments must be an object.")?
            .clone();
        let alias = take_optional_string(&mut args, "workspace")?;
        let workspace = self.workspace(alias.as_deref())?;
        let request_id = take_optional_string(&mut args, "request_id")?;
        // Strict bounded opaque identifier, never a shell/path or bearer.
        let key = request_id
            .as_deref()
            .map(|id| {
                if !valid_id(id) {
                    return Err("Invalid request_id.");
                }
                Ok(crypto::sha256(id.as_bytes()))
            })
            .transpose()?;
        let job_id = if tool == CoreTool::WriteStdin {
            let job_id = take_optional_string(&mut args, "job_id")?;
            if job_id.as_deref().is_some_and(|id| {
                !valid_id(id)
                    || id
                        .strip_prefix("job-")
                        .and_then(|v| v.parse::<u64>().ok())
                        .is_none()
            }) {
                return Err("Invalid job_id.".into());
            }
            job_id
        } else {
            None
        };
        let args = Value::Object(args);
        let fingerprint =
            crypto::sha256(&serde_json::to_vec(&args).map_err(|_| "Arguments unavailable")?);
        match tool {
            CoreTool::ExecCommand => {
                let key =
                    key.ok_or("exec_command requires request_id for a durable job receipt.")?;
                // Validate before creating a manager or allocating a job.
                comgu_exec::parse_exec_command_args(&args)?;
                let owner = self.owner(workspace, authority)?;
                owner.exec_command(&args, key, fingerprint, request)
            }
            CoreTool::WriteStdin => {
                let owner = self.owner(workspace, authority)?;
                owner.write_stdin(
                    job_id.as_deref(),
                    &args,
                    key.map(|key| (key, fingerprint)),
                    request,
                )
            }
            _ => Err(REFUSED.into()),
        }
    }
    pub(crate) fn shutdown(&self) {
        self.stopped.store(true, Ordering::Release);
        let owners = self
            .owners
            .lock()
            .map(|mut owners| owners.drain().map(|(_, owner)| owner).collect::<Vec<_>>())
            .unwrap_or_default();
        for owner in owners {
            owner.terminal.shutdown();
        }
    }
}
impl Drop for GeminiCommandService {
    fn drop(&mut self) {
        self.shutdown();
    }
}
impl GeminiCommandBackend for GeminiCommandService {
    fn command_workspaces(&self) -> Vec<String> {
        if !self.current() {
            return Vec::new();
        }
        self.workspaces
            .iter()
            .map(|workspace| workspace.alias.clone())
            .collect()
    }
    fn call(&self, tool: CoreTool, args: &Value, authority: GeminiCommandAuthority) -> ToolOutcome {
        match self.run(tool, args, &authority) {
            Ok(mut result) => {
                // Never reinterpret an admitted effect as safe to repeat.
                if !self.current() || !(authority.request_current())() {
                    return ToolOutcome::error(
                        "Scoped authorization changed after admission; effects may have occurred. Do not replay; inspect local Activity.",
                    );
                }
                let data = &mut result.response.structured;
                // Durable receipt/status is not a second execution. Retain
                // the existing GPT required output fields (same zero elapsed
                // semantics as its status query) with the actual bounded
                // persisted summary, not a fabricated execution duration.
                if data.get("wall_time_seconds").is_none() {
                    data["wall_time_seconds"] = json!(0);
                }
                if data.get("output").is_none() {
                    data["output"] = json!(data["detail"].as_str().unwrap_or(""));
                }
                data["confinement_limitations"] = json!(LIMITS);
                ToolOutcome {
                    content: vec![ToolContent::Text(format!(
                        "{}\n{LIMITS}",
                        result.response.text
                    ))],
                    is_error: result.is_error,
                    structured_content: Some(result.response.structured),
                }
            }
            Err(error) => ToolOutcome::error(error),
        }
    }
}
fn take_optional_string(
    map: &mut serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<String>, String> {
    map.remove(key)
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("Invalid {key}."))
        })
        .transpose()
}
fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opaque_request_ids_are_bounded_and_do_not_accept_paths_or_control_chars() {
        assert!(valid_id("fresh-2027:step_1"));
        assert!(!valid_id(""));
        assert!(!valid_id("a/b"));
        assert!(!valid_id("space here"));
        assert!(!valid_id(&"x".repeat(129)));
    }
}
