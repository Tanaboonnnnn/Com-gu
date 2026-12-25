//! The host handle belongs to this window's process. A successful status
//! request alone never grants permission to stop an external Core.
use crate::core_host::CoreHost;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

const OPEN: u8 = 0;
const CLOSING: u8 = 1;
const CLOSED: u8 = 2;
const CLOSE_FAILED: u8 = 3;
// A save/restart can hold the slot through both shutdown and readiness,
// plus settings/transport I/O. Windows synchronous I/O can still stall;
// retain a bounded close deadline rather than dropping an owned host.
const CLOSE_COORDINATION_WAIT: Duration =
    Duration::from_secs(2 * crate::core_host::SHUTDOWN_WAIT.as_secs() + 5);
const CANDIDATE_ELIGIBILITY_TTL: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub(crate) struct Lifecycle {
    slot: Arc<Mutex<Option<CoreHost>>>,
    launch: Option<
        Arc<dyn Fn(Option<comgu_core_runtime::CloudflaredStartApproval>) -> CoreHost + Send + Sync>,
    >,
    close_state: Arc<AtomicU8>,
    // Serializes native consent/dialogs and one explicit hosted zrok action.
    // The ordinary Core slot is not held while waiting for user input.
    hosted_zrok_action: Arc<AtomicBool>,
    gemini_desktop_action: Arc<AtomicBool>,
    picker_action: Arc<AtomicBool>,
    candidate_eligibility: Arc<Mutex<Option<CandidateEligibility>>>,
}

impl Lifecycle {
    pub fn new(
        hosted: bool,
        launch: impl Fn(Option<comgu_core_runtime::CloudflaredStartApproval>) -> CoreHost
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            slot: Arc::default(),
            launch: hosted.then(|| Arc::new(launch) as _),
            close_state: Arc::new(AtomicU8::new(OPEN)),
            hosted_zrok_action: Arc::new(AtomicBool::new(false)),
            gemini_desktop_action: Arc::new(AtomicBool::new(false)),
            picker_action: Arc::new(AtomicBool::new(false)),
            candidate_eligibility: Arc::default(),
        }
    }

    fn is_open(&self) -> bool {
        self.close_state.load(Ordering::Acquire) == OPEN
    }

    fn require_open(&self) -> Result<(), String> {
        if self.is_open() {
            Ok(())
        } else {
            Err("Desktop is closing.".into())
        }
    }

    pub fn launch_initial(&self) {
        if let Some(launch) = &self.launch {
            let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            if self.is_open() {
                slot.get_or_insert_with(|| launch(None));
            }
        }
    }

    pub fn controls(&self) -> (bool, bool) {
        let (owned, can_start, _) = self.controls_with_busy();
        (owned, can_start)
    }

    // Busy does not mean a different Core owns the profile. It also never
    // conveys owner authority: both control booleans remain false.
    pub(crate) fn controls_with_busy(&self) -> (bool, bool, bool) {
        let slot = match self.slot.try_lock() {
            Ok(slot) => slot,
            Err(TryLockError::WouldBlock) => return (false, false, self.is_open()),
            Err(TryLockError::Poisoned(_)) => return (false, false, false),
        };
        if !self.is_open() {
            return (false, false, false);
        }
        let owned = slot.as_ref().is_some_and(CoreHost::serving);
        let idle = slot.as_ref().is_none_or(CoreHost::finished);
        (owned, idle && self.launch.is_some(), false)
    }

    pub(crate) fn change(&self, stop: bool, start: bool) -> Result<(), String> {
        let launch = self.launch.as_ref().ok_or("Client-only window.")?;
        let mut slot = self.slot.try_lock().map_err(|_| "Core is busy.")?;
        self.require_open()?;
        if stop {
            let host = slot
                .as_ref()
                .filter(|h| h.serving())
                .ok_or("Core is not owned by this window.")?;
            host.stop_and_wait()?;
            *slot = None;
        }
        if start {
            // Closing may have begun while an existing stop was in flight.
            self.require_open()?;
            if slot.as_ref().is_some_and(|host| !host.finished()) {
                return Err("Core is already active.".into());
            }
            let host = slot.insert(launch(None));
            if !host.wait_ready() {
                return Err("Core startup could not be confirmed. Check Status.".into());
            }
        }
        Ok(())
    }

    pub async fn request(&self, stop: bool, start: bool) -> Result<(), String> {
        let lifecycle = self.clone();
        tauri::async_runtime::spawn_blocking(move || lifecycle.change(stop, start))
            .await
            .map_err(|_| "Core lifecycle request failed.".to_owned())?
    }

    pub fn close(&self) -> bool {
        self.close_with_timeout(CLOSE_COORDINATION_WAIT)
    }

    fn close_with_timeout(&self, wait: Duration) -> bool {
        if let Err(previous) =
            self.close_state
                .compare_exchange(OPEN, CLOSING, Ordering::AcqRel, Ordering::Acquire)
        {
            return previous == CLOSED;
        }
        // An in-flight settings edit or stop may hold the slot while an
        // OS transport waits. Do not acquire that mutex without a deadline,
        // remove an active host, or start a competing stop on timeout.
        let deadline = Instant::now() + wait;
        let closed = loop {
            match self.slot.try_lock() {
                Ok(mut slot) => {
                    let clean = slot.as_mut().is_none_or(CoreHost::shutdown);
                    if clean {
                        *slot = None;
                    }
                    break clean;
                }
                Err(TryLockError::Poisoned(_)) => break false,
                Err(TryLockError::WouldBlock) => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break false;
                    }
                    thread::sleep(remaining.min(Duration::from_millis(10)));
                }
            }
        };
        self.close_state.store(
            if closed { CLOSED } else { CLOSE_FAILED },
            Ordering::Release,
        );
        closed
    }
}

use crate::activity::ActivityState;
use comgu_core_runtime::{
    ApprovedRoot, HostedZrokOwner, HostedZrokOwnerError, Settings, SettingsEdit,
};
use tauri::State;

// A native confirmation belongs to the exact admitted profile and Core
// incarnation seen before the dialog, not just any subsequently owned Core.
struct OwnerIdentity {
    profile: PathBuf,
    marker: Arc<()>,
    desktop_available: bool,
}

impl OwnerIdentity {
    fn matches(&self, profile: &Path, marker: &Arc<()>) -> bool {
        self.profile.as_path() == profile && Arc::ptr_eq(&self.marker, marker)
    }
}

// UI hints only: no held handles, secrets or native authority are cached.
// A candidate can be changed only through ShareQualified, which repeats
// actual qualification under the settings mutation claim. Already-enabled
// Edit roots are checked live, so saved-but-unavailable status is accurate.
struct CandidateEligibility {
    marker: Arc<()>,
    roots: Vec<ApprovedRoot>,
    allowed: Vec<bool>,
    expires: Instant,
}

impl CandidateEligibility {
    fn valid_for(&self, owner: &OwnerIdentity, roots: &[ApprovedRoot], now: Instant) -> bool {
        Arc::ptr_eq(&self.marker, &owner.marker) && self.roots == roots && now < self.expires
    }
}

impl Lifecycle {
    fn candidate_eligibility(
        &self,
        owner: &OwnerIdentity,
        settings: &Settings,
    ) -> std::collections::BTreeMap<String, bool> {
        let ceiling = comgu_core_runtime::desktop_capabilities();
        let caps = settings.restrict(ceiling);
        let Ok(mut cache) = self.candidate_eligibility.try_lock() else {
            return Default::default(); // concurrent lookup: fail closed, no extra handles
        };
        if !cfg!(any(windows, target_os = "linux")) || !caps.read || !caps.edit {
            *cache = None;
            return Default::default();
        }
        let roots: Vec<_> = settings
            .approved_roots
            .iter()
            .filter(|root| root.gemini != "edit")
            .cloned()
            .collect();
        if !cache
            .as_ref()
            .is_some_and(|entry| entry.valid_for(owner, &roots, Instant::now()))
        {
            let allowed = roots
                .iter()
                .map(|root| settings.gemini_edit_available(&root.alias, ceiling))
                .collect();
            *cache = Some(CandidateEligibility {
                marker: Arc::clone(&owner.marker),
                roots,
                allowed,
                expires: Instant::now() + CANDIDATE_ELIGIBILITY_TTL,
            });
        }
        cache
            .as_ref()
            .into_iter()
            .flat_map(|entry| entry.roots.iter().zip(&entry.allowed))
            .map(|(root, allowed)| (root.alias.clone(), *allowed))
            .collect()
    }

    fn begin_picker_action(&self) -> Result<OwnerAction, String> {
        self.require_open()?;
        if self.picker_action.swap(true, Ordering::AcqRel) {
            return Err("A native picker is already open.".into());
        }
        Ok(OwnerAction(Arc::clone(&self.picker_action)))
    }

    fn owner_identity(&self, state: &ActivityState) -> Result<OwnerIdentity, String> {
        self.require_open()?;
        let slot = self.slot.try_lock().map_err(|_| "Core is busy.")?;
        let host = slot.as_ref().ok_or("Start the local Core first.")?;
        let marker = host.owner_marker().ok_or("Start the local Core first.")?;
        let profile = state.current_profile().ok_or("No profile admitted.")?;
        Ok(OwnerIdentity {
            profile,
            marker,
            desktop_available: host.desktop_backend_available(),
        })
    }

    fn owner_current(&self, state: &ActivityState, expected: &OwnerIdentity) -> bool {
        self.owner_identity(state)
            .is_ok_and(|current| expected.matches(&current.profile, &current.marker))
    }

    fn manual_origin_access(
        &self,
        state: &ActivityState,
        owner: &OwnerIdentity,
    ) -> Option<comgu_core_runtime::SharedOriginAccess> {
        if !self.is_open() {
            return None;
        }
        let slot = self.slot.try_lock().ok()?;
        let host = slot.as_ref()?;
        let profile = state.current_profile()?;
        if !host
            .owner_marker()
            .is_some_and(|marker| owner.matches(&profile, &marker))
        {
            return None;
        }
        host.manual_origin_access()
    }

    fn cloudflared_access(
        &self,
        state: &ActivityState,
        owner: &OwnerIdentity,
    ) -> Option<comgu_core_runtime::CloudflaredAccess> {
        if !self.is_open() {
            return None;
        }
        let slot = self.slot.try_lock().ok()?;
        let host = slot.as_ref()?;
        let profile = state.current_profile()?;
        if !host
            .owner_marker()
            .is_some_and(|marker| owner.matches(&profile, &marker))
        {
            return None;
        }
        host.cloudflared_access()
    }

    fn apply(&self, state: &ActivityState, edit: SettingsEdit) -> Result<(), String> {
        self.apply_for_owner(state, edit, None)
    }

    fn apply_for_owner(
        &self,
        state: &ActivityState,
        edit: SettingsEdit,
        expected: Option<&OwnerIdentity>,
    ) -> Result<(), String> {
        self.apply_for_owner_selected(state, edit, expected, None)
    }

    fn apply_for_owner_selected(
        &self,
        state: &ActivityState,
        edit: SettingsEdit,
        expected: Option<&OwnerIdentity>,
        selection: Option<comgu_core_runtime::CloudflaredSelection>,
    ) -> Result<(), String> {
        let launch = self.launch.as_ref().ok_or("Client-only window.")?;
        let mut slot = self.slot.try_lock().map_err(|_| "Core is busy.")?;
        self.require_open()?;
        let host = slot
            .as_ref()
            .filter(|h| h.serving())
            .ok_or("Start the local Core first.")?;
        let profile = state.current_profile().ok_or("No profile admitted.")?;
        if let Some(expected) = expected
            && !host
                .owner_marker()
                .is_some_and(|marker| expected.matches(&profile, &marker))
        {
            return Err("Core changed. Approve the permission again.".into());
        }
        if matches!(
            &edit,
            SettingsEdit::ManualOrigin(Some(_)) | SettingsEdit::ConfigureCloudflared { .. }
        ) && expected.is_none()
        {
            return Err("Manual origin native owner consent missing.".into());
        }
        if matches!(&edit, SettingsEdit::GeminiDesktopEnabled(true))
            && (expected.is_none() || !host.desktop_backend_available())
        {
            return Err("Gemini Desktop backend unavailable or native consent missing.".into());
        }
        if matches!(&edit, SettingsEdit::GeminiCommand { enabled: true, .. }) && expected.is_none()
        {
            return Err("Gemini project command native owner consent missing.".into());
        }
        self.require_open()?;
        if matches!(&edit, SettingsEdit::ConfigureCloudflared { .. }) {
            let admitted = selection
                .as_ref()
                .ok_or("Held native Cloudflared selection required.")?;
            if !matches!(&edit,SettingsEdit::ConfigureCloudflared{port,binary}
                if *port==admitted.port() && binary==admitted.path())
            {
                return Err("Cloudflared owner selection changed.".into());
            }
        }
        Settings::edit(&profile, edit).map_err(|e| e.to_string())?;
        let approval = if let Some(selection) = selection {
            Some(Settings::load(&profile).map_err(|e|e.to_string())?
                .owner_cloudflared_start_approval(&profile,selection)
                .ok_or("Saved, but the exact held Cloudflared owner selection could not be admitted.")?)
        } else {
            None
        };
        // Drain existing sessions before acknowledging any change. The new
        // runtime rebuilds roots, grants and discovery caches from disk.
        host.stop_and_wait().map_err(
            |_| "Saved, but Core shutdown or provider cleanup could not be confirmed. Check local core.log before restarting.",
        )?;
        if !self.is_open() {
            *slot = None; // Prior Core has already confirmed its shutdown.
            return Err("Saved. Desktop is closing; Core was not restarted.".into());
        }
        if !slot.insert(launch(approval)).wait_ready() {
            return Err("Saved, but Core startup could not be confirmed. Check Status.".into());
        }
        Ok(())
    }

    fn save_disabled_provider(
        &self,
        state: &ActivityState,
        edit: SettingsEdit,
        expected: Option<&OwnerIdentity>,
    ) -> Result<(), String> {
        // Recheck the original in-process Core owner after the native picker.
        // Saving a disabled configuration has no live transport effect and
        // must not restart unrelated jobs/providers.
        let _launch = self.launch.as_ref().ok_or("Client-only window.")?;
        let slot = self.slot.try_lock().map_err(|_| "Core is busy.")?;
        self.require_open()?;
        let host = slot
            .as_ref()
            .filter(|h| h.serving())
            .ok_or("Start the local Core first.")?;
        let profile = state.current_profile().ok_or("No profile admitted.")?;
        if let Some(expected) = expected
            && !host
                .owner_marker()
                .is_some_and(|marker| expected.matches(&profile, &marker))
        {
            return Err("Core changed. Approve the permission again.".into());
        }
        let runtime = crate::activity::settings_summary_for(&profile)?;
        let provider_enabled = match &edit {
            SettingsEdit::ConfigureOpenAiCore { .. } => runtime.connections.openai_tunnel,
            SettingsEdit::ConfigureTailscaleObserver { .. } => runtime.connections.tailscale,
            _ => return Err("Not a disabled provider setup.".into()),
        };
        if provider_enabled {
            return Err("Disable the active provider before replacing its configuration.".into());
        }
        self.require_open()?;
        Settings::edit(&profile, edit).map_err(|e| e.to_string())
    }

    fn begin_gemini_desktop_action(&self) -> Result<OwnerAction, String> {
        self.require_open()?;
        if self.gemini_desktop_action.swap(true, Ordering::AcqRel) {
            return Err("Gemini permission action already in progress.".into());
        }
        Ok(OwnerAction(Arc::clone(&self.gemini_desktop_action)))
    }

    fn begin_hosted_zrok_action(&self) -> Result<OwnerAction, String> {
        self.require_open()?;
        if self.hosted_zrok_action.swap(true, Ordering::AcqRel) {
            return Err("Hosted zrok2 owner action already in progress.".into());
        }
        Ok(OwnerAction(Arc::clone(&self.hosted_zrok_action)))
    }

    fn hosted_zrok_session(&self) -> Result<(Arc<()>, HostedZrokOwner), String> {
        self.require_open()?;
        let slot = self.slot.try_lock().map_err(|_| "Core is busy.")?;
        slot.as_ref()
            .and_then(CoreHost::hosted_zrok_owner)
            .ok_or_else(|| "Hosted zrok2 setup is not available for this owned Core.".to_owned())
    }

    fn hosted_zrok_current(&self, marker: &Arc<()>, require_proof: bool) -> bool {
        self.hosted_zrok_session().is_ok_and(|(session, owner)| {
            Arc::ptr_eq(marker, &session) && (!require_proof || owner.status().proof_ready)
        })
    }

    fn with_hosted_zrok<T>(
        &self,
        marker: &Arc<()>,
        operation: impl FnOnce(HostedZrokOwner) -> Result<T, HostedZrokOwnerError>,
    ) -> Result<T, String> {
        // Keep the owned in-process host fixed only during the actual
        // bounded operation, never through native confirmation/dialogs.
        self.require_open()?;
        let slot = self.slot.try_lock().map_err(|_| "Core is busy.")?;
        let (session, owner) = slot
            .as_ref()
            .and_then(CoreHost::hosted_zrok_owner)
            .ok_or("Hosted zrok2 setup is not available for this owned Core.")?;
        if !Arc::ptr_eq(marker, &session) {
            return Err("Core changed. Approve the route again.".into());
        }
        self.require_open()?;
        let result = operation(owner).map_err(hosted_zrok_error)?;
        self.require_open()?;
        Ok(result)
    }

    async fn save(&self, state: &ActivityState, edit: SettingsEdit) -> Result<(), String> {
        let lifecycle = self.clone();
        let state = state.clone();
        tauri::async_runtime::spawn_blocking(move || lifecycle.apply(&state, edit))
            .await
            .map_err(|_| "Settings update failed.".to_owned())?
    }
}

struct OwnerAction(Arc<AtomicBool>);

impl Drop for OwnerAction {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

// Errors cross into the renderer only as a fixed diagnostic, never a URL,
// OAuth secret, proof response or third-party transport error.
fn hosted_zrok_error(error: HostedZrokOwnerError) -> String {
    // The runtime's Display matches only fixed redacted enum diagnostics
    // (including TLS/access/interstitial distinctions), not nested errors.
    error.to_string()
}

#[derive(Clone, Copy)]
enum OwnerDialogKind {
    Confirm,
    Details,
}

fn show_native_owner_dialog(
    window: &tauri::WebviewWindow,
    title: &str,
    description: &str,
    kind: OwnerDialogKind,
) -> bool {
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::*;
        let Ok(parent) = window.gtk_window() else {
            return false;
        };
        let confirm = matches!(kind, OwnerDialogKind::Confirm);
        let dialog = gtk::MessageDialog::new(
            Some(&parent),
            gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
            if confirm {
                gtk::MessageType::Question
            } else {
                gtk::MessageType::Info
            },
            if confirm {
                gtk::ButtonsType::YesNo
            } else {
                gtk::ButtonsType::Ok
            },
            description,
        );
        dialog.set_title(title);
        dialog.set_default_response(if confirm {
            gtk::ResponseType::No
        } else {
            gtk::ResponseType::Ok
        });
        // Owner may select/copy native details manually; never write to the
        // clipboard automatically or return credentials across renderer IPC.
        if !confirm && let Ok(area) = dialog.message_area().downcast::<gtk::Box>() {
            for child in area.children() {
                if let Ok(label) = child.downcast::<gtk::Label>() {
                    label.set_selectable(true);
                }
            }
        }
        let result = dialog.run();
        dialog.close();
        result
            == if confirm {
                gtk::ResponseType::Yes
            } else {
                gtk::ResponseType::Ok
            }
    }
    #[cfg(windows)]
    {
        let confirm = matches!(kind, OwnerDialogKind::Confirm);
        let result = rfd::MessageDialog::new()
            .set_parent(window)
            .set_title(title)
            .set_description(description)
            .set_level(if confirm {
                rfd::MessageLevel::Warning
            } else {
                rfd::MessageLevel::Info
            })
            .set_buttons(if confirm {
                rfd::MessageButtons::YesNo
            } else {
                rfd::MessageButtons::Ok
            })
            .show();
        result
            == if confirm {
                rfd::MessageDialogResult::Yes
            } else {
                rfd::MessageDialogResult::Ok
            }
    }
}

async fn hosted_zrok_dialog(
    window: tauri::WebviewWindow,
    lifecycle: Lifecycle,
    marker: Arc<()>,
    title: &'static str,
    description: String,
    kind: OwnerDialogKind,
    require_proof: bool,
) -> Result<bool, String> {
    native_owner_dialog(window, title, description, kind, move || {
        lifecycle.hosted_zrok_current(&marker, require_proof)
    })
    .await
}

async fn native_owner_dialog(
    window: tauri::WebviewWindow,
    title: &'static str,
    description: String,
    kind: OwnerDialogKind,
    still_current: impl FnOnce() -> bool + Send + 'static,
) -> Result<bool, String> {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let dialog_window = window.clone();
    let active = Arc::new(AtomicBool::new(true));
    let dialog_active = Arc::clone(&active);
    // GTK widgets must be created on the main thread. The async command
    // awaits from a blocking worker so the real Core/proof never blocks it.
    window
        .run_on_main_thread(move || {
            let accepted = dialog_active.load(Ordering::Acquire)
                && still_current()
                && show_native_owner_dialog(&dialog_window, title, &description, kind);
            let _ = sender.send(accepted);
        })
        .map_err(|_| "Native owner dialog unavailable.".to_owned())?;
    tauri::async_runtime::spawn_blocking(move || {
        let result = receiver
            .recv_timeout(Duration::from_secs(120))
            .map_err(|_| "Native owner dialog was not completed.".to_owned());
        active.store(false, Ordering::Release);
        result
    })
    .await
    .map_err(|_| "Native owner dialog failed.".to_owned())?
}

#[tauri::command]
pub async fn folder_list(
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
) -> Result<serde_json::Value, String> {
    if !lifecycle.controls().0 {
        return Err("Local Core required.".into());
    }
    let profile = state.current_profile().ok_or("No profile admitted.")?;
    let lifecycle = lifecycle.inner().clone();
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if !lifecycle.controls().0 || state.current_profile().as_ref() != Some(&profile) {
            return Err("Local Core required.".into());
        }
        let owner = lifecycle.owner_identity(&state)?;
        if owner.profile != profile {
            return Err("Local Core changed.".into());
        }
        let settings = Settings::load(&profile).map_err(|e| e.to_string())?;
        let host_ceiling = comgu_core_runtime::desktop_capabilities();
        let candidates = lifecycle.candidate_eligibility(&owner, &settings);
        let roots: Vec<_> = settings
            .approved_roots
            .iter()
            .map(|r| {
                serde_json::json!({
                    "alias":r.alias, "path":r.path, "chatgpt":r.chatgpt, "gemini":r.gemini,
                    "gemini_edit_available": if r.gemini == "edit" {
                        settings.gemini_edit_available(&r.alias, host_ceiling)
                    } else { candidates.get(&r.alias).copied().unwrap_or(false) },
                    "gemini_command": r.gemini_command,
                    "gemini_command_available": settings.gemini_command_available(&r.alias, host_ceiling),
                    "gemini_command_active": r.gemini_command && settings.gemini_command_active_for(&r.alias, host_ceiling)
                })
            })
            .collect();
        // Report only local readiness and the enable bit (never an issuer,
        // API key, executable path, route token, proof value or saved JSON).
        let provider = |name: &str, enabled: bool| {
            serde_json::json!({"enabled": enabled, "saved_ready": settings.saved_provider_ready(name)})
        };
        let mut openai = provider("openai_tunnel", settings.connections.openai_tunnel);
        openai["desktop_saved"] = serde_json::json!(settings.openai_desktop_saved());
        openai["desktop_invalid"] = serde_json::json!(settings.openai_desktop_invalid());
        let hosted_zrok = lifecycle.hosted_zrok_session().ok().and_then(|(marker, owner)| {
            let status = owner.status();
            // No saved URL, proof path/response, PIN or OAuth client returned.
            // Recheck the in-process incarnation after the status snapshot.
            lifecycle.hosted_zrok_current(&marker, false).then(|| {
                serde_json::json!({"available":status.available, "saved_ready":status.saved_ready,
                    "proof_ready":status.proof_ready, "paired":status.paired, "resumable":status.resumable})
            })
        });
        let cloudflared_configured = settings.cloudflared_configured();
        let cloudflared = lifecycle.cloudflared_access(&state, &owner).map(|access| access.status());
        let cloudflared_state = match cloudflared {
            Some(comgu_core_runtime::CloudflaredState::Starting) => "starting",
            Some(comgu_core_runtime::CloudflaredState::Ready) => "ready",
            Some(comgu_core_runtime::CloudflaredState::Unavailable) => "unavailable",
            Some(comgu_core_runtime::CloudflaredState::Stopped) => "stopped",
            Some(comgu_core_runtime::CloudflaredState::CleanupUnconfirmed) => "cleanup_unconfirmed",
            None if cloudflared_configured => "stopped",
            None => "not_configured",
        };
        let manual_origin = serde_json::json!({
            "cloudflared_configured":cloudflared_configured,
            "cloudflared_setup_available":settings.cloudflared_setup_available(&profile),
            "cloudflared_state":cloudflared_state,
            "setup_available": settings.manual_origin_setup_available(&profile),
            "local_port": settings.manual_origin_port(),
            "ready": lifecycle.manual_origin_access(&state, &owner).is_some_and(|access| access.is_current())
        });
        if !lifecycle.owner_current(&state, &owner) {
            return Err("Local Core required.".into());
        }
        Ok(serde_json::json!({
            "roots":roots, "disabled":settings.disabled_permissions,
            "gemini_edit_backend_supported": cfg!(any(windows, target_os = "linux")),
            "gemini_desktop_enabled":settings.gemini_desktop_enabled,
            "gemini_desktop_available":owner.desktop_available,
            "hosted_zrok":hosted_zrok,
            "manual_origin":manual_origin,
            "openai_setup_available":settings.openai_setup_available(&profile),
            "tailscale_setup_available":settings.tailscale_setup_available(&profile),
            "saved_providers":{
                "oai_tunnel":openai,
                "tailscale":provider("tailscale", settings.connections.tailscale),
                "zrok2":provider("zrok2", settings.connections.zrok2)
            }
        }))
    })
    .await
    .map_err(|_| "Could not read folders.".to_owned())?
}

#[derive(Clone, Copy)]
enum PickerKind {
    Folder,
    OpenAiExecutable,
    CloudflaredExecutable,
}

fn show_native_picker(
    window: &tauri::WebviewWindow,
    kind: PickerKind,
) -> Result<Option<PathBuf>, String> {
    let (title, accept) = match kind {
        PickerKind::Folder => ("Share folder with ChatGPT", "Share"),
        PickerKind::OpenAiExecutable => {
            ("Select trusted OpenAI tunnel-client executable", "Select")
        }
        PickerKind::CloudflaredExecutable => {
            ("Select trusted installed Cloudflared executable", "Select")
        }
    };
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::*;
        let parent = window.gtk_window().map_err(|_| "Window unavailable.")?;
        let action = match kind {
            PickerKind::Folder => gtk::FileChooserAction::SelectFolder,
            PickerKind::OpenAiExecutable | PickerKind::CloudflaredExecutable => {
                gtk::FileChooserAction::Open
            }
        };
        let picker = gtk::FileChooserNative::new(
            Some(title),
            Some(&parent),
            action,
            Some(accept),
            Some("Cancel"),
        );
        Ok(if picker.run() == gtk::ResponseType::Accept {
            picker.filename()
        } else {
            None
        })
    }
    #[cfg(windows)]
    {
        let _ = accept;
        let picker = rfd::FileDialog::new().set_parent(window).set_title(title);
        Ok(match kind {
            PickerKind::Folder => picker.pick_folder(),
            PickerKind::OpenAiExecutable | PickerKind::CloudflaredExecutable => {
                picker.add_filter("Executable", &["exe"]).pick_file()
            }
        })
    }
}

async fn native_picker(
    window: tauri::WebviewWindow,
    lifecycle: Lifecycle,
    state: ActivityState,
    owner: Arc<OwnerIdentity>,
    action: Arc<OwnerAction>,
    kind: PickerKind,
) -> Result<Option<PathBuf>, String> {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let dialog_window = window.clone();
    let active = Arc::new(AtomicBool::new(true));
    let dialog_active = Arc::clone(&active);
    window
        .run_on_main_thread(move || {
            // Retain the picker claim even if its async caller times out
            // before the native modal itself is dismissed.
            let _action = action;
            let result = if dialog_active.load(Ordering::Acquire)
                && lifecycle.owner_current(&state, &owner)
            {
                show_native_picker(&dialog_window, kind)
            } else {
                Err("Local Core changed before selection.".into())
            };
            let _ = sender.send(result);
        })
        .map_err(|_| "Native picker unavailable.".to_owned())?;
    tauri::async_runtime::spawn_blocking(move || {
        let result = receiver
            .recv_timeout(Duration::from_secs(120))
            .map_err(|_| "Native picker was not completed.".to_owned());
        active.store(false, Ordering::Release);
        result?
    })
    .await
    .map_err(|_| "Native picker failed.".to_owned())?
}

// A fixed port enables a FILTERED local listener only, never a provider or
// public service. IPC supplies intent; the trusted native owner confirms it.
#[tauri::command]
pub async fn configure_manual_origin(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    local_port: Option<u16>,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let state = state.inner().clone();
    let _action = lifecycle.begin_picker_action()?;
    let owner = Arc::new(lifecycle.owner_identity(&state)?);
    if let Some(port) = local_port {
        if port < 1024 {
            return Err("Choose a local port from 1024 to 65535.".into());
        }
        let check_lifecycle = lifecycle.clone();
        let check_state = state.clone();
        let check_owner = Arc::clone(&owner);
        if !native_owner_dialog(
            window,
            "Enable manual local MCP origin",
            format!("Bind a separate filtered Core/Desktop origin at 127.0.0.1:{port}? It uses the existing secret paths and owner permissions. Gemini is excluded. Core will restart and stop any currently owned Cloudflared worker. This does NOT start Cloudflared, publish a service or verify any external route. You manage the external HTTPS proxy yourself. Previously authorized paths remain credentials; never share them publicly."),
            OwnerDialogKind::Confirm,
            move || check_lifecycle.owner_current(&check_state, &check_owner)
        ).await? {
            return Ok(false);
        }
    }
    tauri::async_runtime::spawn_blocking(move || {
        lifecycle.apply_for_owner(&state, SettingsEdit::ManualOrigin(local_port), Some(&owner))?;
        Ok(true)
    })
    .await
    .map_err(|_| "Manual origin setup failed.".to_owned())?
}

// Credentials never enter ordinary renderer/IPC/history responses. Show
// the exact current local target in a native owner dialog on explicit action.
#[tauri::command]
pub async fn show_manual_origin(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let state = state.inner().clone();
    let _action = lifecycle.begin_picker_action()?;
    let owner = Arc::new(lifecycle.owner_identity(&state)?);
    let access = lifecycle
        .manual_origin_access(&state, &owner)
        .ok_or("Manual local origin is not listening.")?;
    let (core, desktop) = tauri::async_runtime::spawn_blocking(move || {
        access
            .local_urls()
            .ok_or("Manual local origin is no longer admitted.")
    })
    .await
    .map_err(|_| "Manual origin details unavailable.".to_owned())??;
    let origin = core
        .split_once("/mcp/core/")
        .map(|(origin, _)| origin)
        .ok_or("Manual origin details unavailable.")?;
    let host = origin
        .strip_prefix("http://")
        .ok_or("Manual origin details unavailable.")?;
    let desktop = desktop
        .as_deref()
        .unwrap_or("Unavailable: Desktop backend/grants not active at startup.");
    let description = format!(
        "Local filtered origin: {origin}\nCore MCP URL (secret): {core}\nDesktop MCP URL (secret): {desktop}\n\nFor your own HTTPS reverse proxy preserve the exact path and send Host: {host}. Do not forward ComGu's primary or Gemini port. If you already installed a trusted Cloudflared helper, you may manage it yourself using:\ncloudflared tunnel --no-autoupdate --url {origin} --http-host-header {host}\nReplace only the local origin in the secret Core/Desktop URL with your HTTPS origin. Remote reachability is NOT verified. ComGu does not start/stop this external proxy. Keep these URLs private."
    );
    native_owner_dialog(
        window,
        "Manual local MCP origin and private URLs",
        description,
        OwnerDialogKind::Details,
        move || lifecycle.owner_current(&state, &owner),
    )
    .await
}

// Unlike manual mode this publishes through a real explicitly approved
// Quick Tunnel child. No automatic binary download, path supplied by JS,
// credential or named-account provisioning. Native owner may select it only
// when existing Core public provider configuration does not conflict.
#[tauri::command]
pub async fn configure_cloudflared_origin(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    local_port: u16,
) -> Result<bool, String> {
    if local_port < 1024 {
        return Err("Choose a local port from 1024 to 65535.".into());
    }
    let lifecycle = lifecycle.inner().clone();
    let state = state.inner().clone();
    let action = Arc::new(lifecycle.begin_picker_action()?);
    let owner = Arc::new(lifecycle.owner_identity(&state)?);
    let profile = owner.profile.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if !Settings::load(&profile).map_err(|e|e.to_string())?.cloudflared_setup_available(&profile) {
            return Err("Private owner setup unavailable, or disable the existing Core public provider first.".to_owned());
        }
        Ok(())
    }).await.map_err(|_|"Could not check Cloudflared setup.".to_owned())??;
    let Some(binary) = native_picker(
        window.clone(),
        lifecycle.clone(),
        state.clone(),
        Arc::clone(&owner),
        Arc::clone(&action),
        PickerKind::CloudflaredExecutable,
    )
    .await?
    else {
        return Ok(false);
    };
    let profile = owner.profile.clone();
    let selection = tauri::async_runtime::spawn_blocking(move || {
        Settings::load(&profile)
            .map_err(|e| e.to_string())?
            .select_cloudflared_helper(&profile, local_port, &binary)
            .ok_or(
                "Selected trusted local Cloudflared executable could not be held safely."
                    .to_owned(),
            )
    })
    .await
    .map_err(|_| "Could not hold Cloudflared executable selection.".to_owned())??;
    let check_lifecycle = lifecycle.clone();
    let check_state = state.clone();
    let check_owner = Arc::clone(&owner);
    let description = format!(
        "Start the Cloudflared Quick Tunnel executable you selected at {} using ONLY ComGu’s filtered Core/Desktop origin 127.0.0.1:{local_port}? This creates a temporary public HTTPS origin, protected by existing secret MCP paths and owner permissions. Gemini cannot traverse this origin. Core restarts for this one approved generation. A later restart never publishes a new Quick Tunnel without a fresh native confirmation. Quick Tunnel URLs may change, have no uptime guarantee, and do not support SSE. Modern JSON MCP may work; legacy SSE and live connector interoperability are not verified. No API key or named Cloudflare service is provisioned.",
        selection.path().display()
    );
    if !native_owner_dialog(
        window,
        "Allow Cloudflared Quick Tunnel?",
        description,
        OwnerDialogKind::Confirm,
        move || check_lifecycle.owner_current(&check_state, &check_owner),
    )
    .await?
    {
        return Ok(false);
    }
    tauri::async_runtime::spawn_blocking(move || {
        let binary = selection.path().to_path_buf();
        lifecycle.apply_for_owner_selected(
            &state,
            SettingsEdit::ConfigureCloudflared {
                port: local_port,
                binary,
            },
            Some(&owner),
            Some(selection),
        )?;
        Ok(true)
    })
    .await
    .map_err(|_| "Cloudflared owner setup failed.".to_owned())?
}

#[tauri::command]
pub async fn show_cloudflared_origin(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let state = state.inner().clone();
    let _action = lifecycle.begin_picker_action()?;
    let owner = Arc::new(lifecycle.owner_identity(&state)?);
    let access = lifecycle
        .cloudflared_access(&state, &owner)
        .ok_or("Cloudflared helper is not available.")?;
    let check_access = access.clone();
    let (core, desktop) = tauri::async_runtime::spawn_blocking(move || {
        access
            .public_urls()
            .ok_or("Cloudflared has not reported current readiness.")
    })
    .await
    .map_err(|_| "Cloudflared details unavailable.".to_owned())??;
    let desktop = desktop.map_or_else(|| "Unavailable at startup".to_owned(), |url| url.as_str());
    native_owner_dialog(window, "Current private Cloudflared MCP URLs",
        format!("Core MCP URL (secret): {}\nDesktop MCP URL (secret): {desktop}\n\nThe local helper reports a ready Quick Tunnel. External request and account connection have NOT been verified. Quick Tunnels do not support SSE, have no uptime guarantee, and URLs may change on restart; keep them private.",core.as_str()),
        OwnerDialogKind::Details, move || lifecycle.owner_current(&state,&owner)
            && check_access.status()==comgu_core_runtime::CloudflaredState::Ready).await
}

// The key is write-only. The frontend cannot provide an executable path;
// the owner must select the trusted helper in the native file picker.
#[tauri::command]
pub async fn configure_openai_core(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    tunnel_id: String,
    desktop_tunnel_id: Option<String>,
    api_key: String,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let state = state.inner().clone();
    let action = Arc::new(lifecycle.begin_picker_action()?);
    let owner = Arc::new(lifecycle.owner_identity(&state)?);
    let profile = owner.profile.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if !Settings::load(&profile).map_err(|e| e.to_string())?.openai_setup_available(&profile) {
            return Err("Verified private credential storage is unavailable, or the provider must be disabled first.".to_owned());
        }
        Ok(())
    }).await.map_err(|_| "Could not check provider setup.".to_owned())??;
    Settings::validate_openai_credentials(&tunnel_id, &api_key).map_err(|e| e.to_string())?;
    let desktop_tunnel_id = desktop_tunnel_id.filter(|id| !id.is_empty());
    Settings::validate_openai_desktop_id(&tunnel_id, desktop_tunnel_id.as_deref())
        .map_err(|e| e.to_string())?;
    let Some(binary) = native_picker(
        window,
        lifecycle.clone(),
        state.clone(),
        Arc::clone(&owner),
        Arc::clone(&action),
        PickerKind::OpenAiExecutable,
    )
    .await?
    else {
        return Ok(false);
    };
    tauri::async_runtime::spawn_blocking(move || {
        lifecycle.save_disabled_provider(
            &state,
            SettingsEdit::ConfigureOpenAiCore {
                tunnel_id,
                desktop_tunnel_id,
                api_key,
                binary,
            },
            Some(&owner),
        )?;
        Ok(true)
    })
    .await
    .map_err(|_| "Could not save provider setup.".to_owned())?
}

// Save a local observation target through the same owner/profile lease.
// Neither this command nor configuration validation contacts Tailscale.
#[tauri::command]
pub async fn configure_tailscale_observer(
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    issuer: String,
    selected_root: String,
    local_port: u16,
) -> Result<(), String> {
    let lifecycle = lifecycle.inner().clone();
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        lifecycle.save_disabled_provider(
            &state,
            SettingsEdit::ConfigureTailscaleObserver {
                issuer,
                selected_root,
                local_port,
            },
            None,
        )
    })
    .await
    .map_err(|_| "Could not save local observation target.".to_owned())?
}

// The only command that can trigger the hosted public proof requires a
// fresh explicit native consent for this exact reserved issuer/root.
// No externally supplied proof path, credentials, target port or API host.
#[tauri::command]
pub async fn connect_hosted_zrok(
    window: tauri::WebviewWindow,
    lifecycle: State<'_, Lifecycle>,
    issuer: String,
    selected_root: String,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let _action = lifecycle.begin_hosted_zrok_action()?;
    let (marker, owner) = lifecycle.hosted_zrok_session()?;
    let validate_issuer = issuer.clone();
    let validate_root = selected_root.clone();
    tauri::async_runtime::spawn_blocking(move || {
        owner
            .validate_request(&validate_issuer, &validate_root)
            .map_err(hosted_zrok_error)
    })
    .await
    .map_err(|_| "Could not validate reserved route.".to_owned())??;
    let description = format!(
        "Reserved issuer: {issuer}\nApproved Gemini root: /{selected_root}\n\nPermit one anonymous HTTPS proof of this existing share on this Core? ComGu will start its gated local OAuth listener at 127.0.0.1:43829. This does not create, change or release the hosted share, use provider credentials, or authorize a Gemini account. OAuth pairing is a separate action."
    );
    if !hosted_zrok_dialog(
        window,
        lifecycle.clone(),
        Arc::clone(&marker),
        "Verify existing zrok2 Reserved Name",
        description,
        OwnerDialogKind::Confirm,
        false,
    )
    .await?
    {
        return Ok(false);
    }
    tauri::async_runtime::spawn_blocking(move || {
        let closing = Arc::clone(&lifecycle.close_state);
        lifecycle.with_hosted_zrok(&marker, move |owner| {
            owner.connect(&issuer, &selected_root, move || {
                closing.load(Ordering::Acquire) == OPEN
            })
        })?;
        Ok(true)
    })
    .await
    .map_err(|_| "Hosted route verification could not complete.".to_owned())?
}

#[tauri::command]
pub async fn stop_hosted_zrok(
    window: tauri::WebviewWindow,
    lifecycle: State<'_, Lifecycle>,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let _action = lifecycle.begin_hosted_zrok_action()?;
    let (marker, _) = lifecycle.hosted_zrok_session()?;
    if !hosted_zrok_dialog(window, lifecycle.clone(), Arc::clone(&marker),
        "Stop hosted zrok2 Gemini route",
        "Stop ComGu's local OAuth listener and persist its stopped intent? This does not stop or release your external zrok share.".into(),
        OwnerDialogKind::Confirm, false).await? {
        return Ok(false);
    }
    tauri::async_runtime::spawn_blocking(move || {
        lifecycle.with_hosted_zrok(&marker, |owner| owner.stop())?;
        Ok(true)
    })
    .await
    .map_err(|_| "Hosted zrok2 stop could not complete.".to_owned())?
}

#[tauri::command]
pub async fn show_hosted_zrok_url(
    window: tauri::WebviewWindow,
    lifecycle: State<'_, Lifecycle>,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let _action = lifecycle.begin_hosted_zrok_action()?;
    let (marker, _) = lifecycle.hosted_zrok_session()?;
    let worker_lifecycle = lifecycle.clone();
    let worker_marker = Arc::clone(&marker);
    let connection = tauri::async_runtime::spawn_blocking(move || {
        worker_lifecycle.with_hosted_zrok(&worker_marker, |owner| owner.connection_details())
    })
    .await
    .map_err(|_| "Verified connection details unavailable.".to_owned())??;
    let description = format!(
        "Gemini MCP URL: {}\n\nCurrent route proof succeeded. Gemini OAuth pairing remains a separate step. This URL is available only while the current proof and grant remain valid.",
        connection.mcp_url
    );
    hosted_zrok_dialog(
        window,
        lifecycle,
        marker,
        "Verified Gemini MCP URL",
        description,
        OwnerDialogKind::Details,
        true,
    )
    .await
}

#[tauri::command]
pub async fn arm_hosted_zrok_pairing(
    window: tauri::WebviewWindow,
    lifecycle: State<'_, Lifecycle>,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let _action = lifecycle.begin_hosted_zrok_action()?;
    let (marker, _) = lifecycle.hosted_zrok_session()?;
    if !hosted_zrok_dialog(window.clone(), lifecycle.clone(), Arc::clone(&marker),
        "Create Gemini OAuth pairing",
        "Create a local five-minute pairing window for the currently verified route? Credentials will be revealed once in a native dialog. This is not external zrok account authentication.".into(),
        OwnerDialogKind::Confirm, true).await? {
        return Ok(false);
    }
    let worker_lifecycle = lifecycle.clone();
    let worker_marker = Arc::clone(&marker);
    let pairing = tauri::async_runtime::spawn_blocking(move || {
        worker_lifecycle.with_hosted_zrok(&worker_marker, |owner| owner.arm_pairing())
    })
    .await
    .map_err(|_| "Gemini pairing credentials unavailable.".to_owned())??;
    // Secret strings remain in native memory; no serde, renderer roundtrip,
    // log, status snapshot, telemetry or implicit clipboard write.
    let description = format!(
        "Gemini MCP URL: {}\nOAuth client ID: {}\nOAuth client secret: {}\nApproval PIN: {}\n\nThe initial pairing window is five minutes. Keep these private.",
        pairing.mcp_url, pairing.client_id, pairing.client_secret, pairing.pin,
    );
    hosted_zrok_dialog(
        window,
        lifecycle,
        marker,
        "Gemini OAuth pairing (one-time details)",
        description,
        OwnerDialogKind::Details,
        true,
    )
    .await
}

#[tauri::command]
pub async fn set_provider_enabled(
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    name: String,
    enabled: bool,
) -> Result<(), String> {
    // Existing owner Lifecycle serializes the settings edit and drains the
    // old runtime before a new one can start. This command accepts no secrets.
    lifecycle
        .save(&state, SettingsEdit::ProviderEnabled { name, enabled })
        .await
}

#[tauri::command]
pub async fn set_permission(
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    name: String,
    enabled: bool,
) -> Result<(), String> {
    lifecycle
        .save(&state, SettingsEdit::Permission { name, enabled })
        .await
}

#[tauri::command]
pub async fn set_read_only(
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    enabled: bool,
) -> Result<(), String> {
    lifecycle
        .save(&state, SettingsEdit::ReadOnly(enabled))
        .await
}

// A renderer boolean expresses intent only. Enabling requires fresh native
// consent from the owner of the same live Core and profile. Disabling does
// not require another elevated-risk confirmation; it revokes the grant.
#[tauri::command]
pub async fn set_gemini_desktop(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    enabled: bool,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let state = state.inner().clone();
    let _action = lifecycle.begin_gemini_desktop_action()?;
    let owner = Arc::new(lifecycle.owner_identity(&state)?);
    if enabled {
        if !owner.desktop_available {
            return Err("Gemini Desktop backend unavailable.".into());
        }
        let check_lifecycle = lifecycle.clone();
        let check_state = state.clone();
        let check_owner = Arc::clone(&owner);
        if !native_owner_dialog(window, "Allow Gemini Full Desktop? / อนุญาต Gemini ควบคุมเดสก์ท็อป?",
            "Allow an authorized Gemini OAuth client to view and control the entire active desktop, including switching windows, foreground mouse/keyboard and reading or writing the clipboard, within the current local permissions? No background input. This is a separate grant, not a ChatGPT permission. It can expose private on-screen or clipboard data and change other apps. Changing it restarts Core and may require pairing Gemini again. You can revoke it in ComGu at any time.\n\nอนุญาตให้ Gemini ที่ผ่าน OAuth ดูและควบคุมเดสก์ท็อปทั้งหมด รวมถึงสลับหน้าต่าง ใช้เมาส์หรือแป้นพิมพ์บนหน้าต่างเบื้องหน้า และอ่านหรือเขียนคลิปบอร์ด ภายใต้สิทธิ์ในเครื่องปัจจุบันหรือไม่? ไม่อนุญาตการควบคุมเบื้องหลัง เป็นสิทธิ์แยกจาก ChatGPT อาจเห็นข้อมูลส่วนตัวบนหน้าจอหรือคลิปบอร์ดและเปลี่ยนแปลงแอปอื่นได้ การเปลี่ยนสิทธิ์จะรีสตาร์ต Core และอาจต้องจับคู่ Gemini ใหม่ สามารถถอนสิทธิ์ใน ComGu ได้ทุกเมื่อ".into(),
            OwnerDialogKind::Confirm, move || check_lifecycle.owner_current(&check_state, &check_owner)).await? {
            return Ok(false);
        }
    }
    tauri::async_runtime::spawn_blocking(move || {
        lifecycle.apply_for_owner(
            &state,
            SettingsEdit::GeminiDesktopEnabled(enabled),
            Some(&owner),
        )?;
        Ok(true)
    })
    .await
    .map_err(|_| "Gemini Desktop permission update failed.".to_owned())?
}

// Like Full Desktop, project commands are independently owner-approved;
// the renderer supplies only an alias and requested boolean. The selected
// root, host ceiling, and owner incarnation are resolved locally.
#[tauri::command]
pub async fn set_gemini_command(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    alias: String,
    enabled: bool,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let state = state.inner().clone();
    // Share the native Gemini-consent action guard with Full Desktop.
    let _action = lifecycle.begin_gemini_desktop_action()?;
    let owner = Arc::new(lifecycle.owner_identity(&state)?);
    let host_ceiling = comgu_core_runtime::desktop_capabilities();
    let selection = if enabled {
        let check_owner = Arc::clone(&owner);
        let check_alias = alias.clone();
        let selection = tauri::async_runtime::spawn_blocking(move || {
            let settings = Settings::load(&check_owner.profile)
                .map_err(|_| "ComGu settings refused.".to_owned())?;
            settings
                .gemini_command_selection(&check_alias, host_ceiling)
                .ok_or_else(|| {
                    "Gemini project workspace or command backend unavailable.".to_owned()
                })
        })
        .await
        .map_err(|_| "Could not check the selected workspace.".to_owned())??;

        let check_lifecycle = lifecycle.clone();
        let check_state = state.clone();
        let check_owner = Arc::clone(&owner);
        let description = format!(
            "Workspace: /{alias} ({})\n\nAllow an authorized Gemini OAuth client to read, write and execute commands within the existing ChatGPT Core confinement for this selected workspace? This is an independent grant, not inherited from Edit. Windows does not confine all reads or network access; Linux does not separately confine GUI or IPC. Commands may modify data or have other side effects. Changing this restarts Core and may require pairing Gemini again. You can revoke this grant at any time.\n\nอนุญาตให้ Gemini ที่ผ่าน OAuth อ่าน เขียน และรันคำสั่งภายใต้การจำกัดสิทธิ์เดิมของ ChatGPT Core สำหรับโฟลเดอร์ที่เลือกนี้หรือไม่? เป็นสิทธิ์แยก ไม่ได้รับจากสิทธิ์แก้ไขโดยอัตโนมัติ Windows ไม่จำกัดการอ่านหรือเครือข่ายทั้งหมด ส่วน Linux ไม่จำกัด GUI หรือ IPC แยกต่างหาก คำสั่งอาจเปลี่ยนแปลงข้อมูลหรือมีผลข้างเคียง การเปลี่ยนสิทธิ์จะรีสตาร์ต Core และอาจต้องจับคู่ Gemini ใหม่ สามารถถอนสิทธิ์ได้ทุกเมื่อ",
            selection.path().display()
        );
        if !native_owner_dialog(
            window,
            "Allow Gemini project commands? / อนุญาตคำสั่งโปรเจกต์ Gemini?",
            description,
            OwnerDialogKind::Confirm,
            move || check_lifecycle.owner_current(&check_state, &check_owner),
        )
        .await?
        {
            return Ok(false);
        }
        Some(selection)
    } else {
        None
    };
    // Re-check the same owner. Settings::edit compares the opaque native
    // receipt (including the selected physical workspace and material grant)
    // against actual persisted settings under its mutation claim, not just
    // the original alias. Revoke carries no receipt and cannot widen rights.
    tauri::async_runtime::spawn_blocking(move || {
        lifecycle.apply_for_owner(
            &state,
            SettingsEdit::GeminiCommand {
                alias,
                enabled,
                host_ceiling,
                selection,
            },
            Some(&owner),
        )?;
        Ok(true)
    })
    .await
    .map_err(|_| "Gemini project command permission update failed.".to_owned())?
}

#[tauri::command]
pub async fn folder_share(
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    alias: String,
    chatgpt: bool,
    gemini: String,
) -> Result<(), String> {
    lifecycle
        .save(
            &state,
            // Requalify any new edit promotion under the Settings mutation
            // claim, against the actual persisted root. UI eligibility is
            // only an indication, never authority for writing.
            SettingsEdit::ShareQualified {
                alias,
                chatgpt,
                gemini,
                host_ceiling: comgu_core_runtime::desktop_capabilities(),
            },
        )
        .await
}

#[tauri::command]
pub async fn folder_remove(
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    alias: String,
) -> Result<(), String> {
    lifecycle.save(&state, SettingsEdit::Remove(alias)).await
}

#[tauri::command]
pub async fn folder_rename(
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    alias: String,
    replacement: String,
) -> Result<(), String> {
    lifecycle
        .save(&state, SettingsEdit::Rename { alias, replacement })
        .await
}

// Only the native picker supplies a path. The webview cannot grant arbitrary
// filesystem locations by posting a string. The picker runs on the main
// thread; all filesystem and Core lifecycle work is on a blocking worker.
#[tauri::command]
pub async fn folder_add(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let state = state.inner().clone();
    let action = Arc::new(lifecycle.begin_picker_action()?);
    let owner = Arc::new(lifecycle.owner_identity(&state)?);
    let Some(path) = native_picker(
        window,
        lifecycle.clone(),
        state.clone(),
        Arc::clone(&owner),
        Arc::clone(&action),
        PickerKind::Folder,
    )
    .await?
    else {
        return Ok(false);
    };
    tauri::async_runtime::spawn_blocking(move || {
        lifecycle.apply_for_owner(&state, SettingsEdit::Add(path), Some(&owner))?;
        Ok(true)
    })
    .await
    .map_err(|_| "Could not add folder.".to_owned())?
}

#[cfg(test)]
mod close_tests {
    use super::*;

    #[test]
    fn close_times_out_without_taking_a_contested_slot_or_relaunching() {
        let lifecycle = Lifecycle::new(true, |_| panic!("closing Desktop must not launch Core"));
        let guard = lifecycle.slot.lock().unwrap();
        let start = Instant::now();
        assert!(!lifecycle.close_with_timeout(Duration::from_millis(40)));
        assert!(start.elapsed() < Duration::from_secs(1));
        // A caller does not infer success from an earlier failed close.
        assert!(!lifecycle.close_with_timeout(Duration::ZERO));
        assert!(!lifecycle.is_open());
        drop(guard);
        assert_eq!(lifecycle.controls(), (false, false));
        assert!(lifecycle.change(false, true).is_err());
        lifecycle.launch_initial();
        assert!(!lifecycle.close_with_timeout(Duration::ZERO));
    }

    #[test]
    fn hosted_zrok_actions_serialize_and_never_admit_client_only_or_closed_host() {
        let lifecycle = Lifecycle::new(false, |_| {
            panic!("client-only Desktop must not launch Core")
        });
        assert!(lifecycle.hosted_zrok_session().is_err());
        let active = lifecycle.begin_hosted_zrok_action().unwrap();
        assert!(lifecycle.begin_hosted_zrok_action().is_err());
        drop(active);
        assert!(lifecycle.begin_hosted_zrok_action().is_ok());
        assert!(lifecycle.close_with_timeout(Duration::ZERO));
        assert!(lifecycle.hosted_zrok_session().is_err());
        assert!(lifecycle.begin_hosted_zrok_action().is_err());
    }

    #[test]
    fn gemini_desktop_owner_consent_refuses_client_only_and_changed_incarnation() {
        let state = ActivityState::new(Some(PathBuf::from("fixture-comgu5")));
        let lifecycle = Lifecycle::new(false, |_| {
            panic!("client-only Desktop must not launch Core")
        });
        assert!(lifecycle.owner_identity(&state).is_err());
        let active = lifecycle.begin_gemini_desktop_action().unwrap();
        assert!(lifecycle.begin_gemini_desktop_action().is_err());
        drop(active);
        let expected = OwnerIdentity {
            profile: PathBuf::from("fixture-comgu5"),
            marker: Arc::new(()),
            desktop_available: true,
        };
        assert!(expected.matches(&expected.profile, &expected.marker));
        assert!(!expected.matches(&expected.profile, &Arc::new(())));
        assert!(!expected.matches(&PathBuf::from("other-comgu5"), &expected.marker));
        assert!(!lifecycle.owner_current(&state, &expected));
        assert!(
            lifecycle
                .apply_for_owner(
                    &state,
                    SettingsEdit::GeminiDesktopEnabled(true),
                    Some(&expected)
                )
                .is_err()
        );
        assert!(lifecycle.close_with_timeout(Duration::ZERO));
        assert!(lifecycle.begin_gemini_desktop_action().is_err());
    }

    #[test]
    fn close_waits_for_inflight_slot_and_busy_never_grants_controls() {
        let lifecycle = Lifecycle::new(true, |_| panic!("closing Desktop must not launch Core"));
        let worker = lifecycle.clone();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let (release, released) = std::sync::mpsc::sync_channel(1);
        let handle = thread::spawn(move || {
            let _guard = worker.slot.lock().unwrap();
            sender.send(()).unwrap();
            released.recv().unwrap();
            thread::sleep(Duration::from_millis(20));
        });
        receiver.recv().unwrap();
        assert_eq!(lifecycle.controls_with_busy(), (false, false, true));
        assert!(CLOSE_COORDINATION_WAIT > 2 * crate::core_host::SHUTDOWN_WAIT);
        release.send(()).unwrap();
        assert!(lifecycle.close_with_timeout(Duration::from_secs(2)));
        handle.join().unwrap();
        assert_eq!(lifecycle.controls_with_busy(), (false, false, false));
    }

    #[test]
    fn edit_candidate_hint_expires_and_is_bound_to_exact_owner_and_roots() {
        let owner = OwnerIdentity {
            profile: PathBuf::from("fixture-comgu5"),
            marker: Arc::new(()),
            desktop_available: false,
        };
        let root = ApprovedRoot {
            alias: "project".into(),
            path: PathBuf::from("fixture-root"),
            chatgpt: true,
            gemini: "read".into(),
            gemini_command: false,
            gemini_command_identity: None,
        };
        let now = Instant::now();
        let entry = CandidateEligibility {
            marker: Arc::clone(&owner.marker),
            roots: vec![root.clone()],
            allowed: vec![true],
            expires: now + CANDIDATE_ELIGIBILITY_TTL,
        };
        assert!(entry.valid_for(&owner, std::slice::from_ref(&root), now));
        assert!(!entry.valid_for(
            &owner,
            std::slice::from_ref(&root),
            now + CANDIDATE_ELIGIBILITY_TTL
        ));
        let different = ApprovedRoot {
            path: PathBuf::from("replacement"),
            ..root.clone()
        };
        assert!(!entry.valid_for(&owner, &[different], now));
        let new_owner = OwnerIdentity {
            marker: Arc::new(()),
            ..owner
        };
        assert!(!entry.valid_for(&new_owner, &[root], now));
    }

    #[test]
    fn native_picker_claim_remains_until_all_holders_release() {
        let lifecycle =
            Lifecycle::new(false, |_| panic!("client-only window must not launch Core"));
        let action = Arc::new(lifecycle.begin_picker_action().unwrap());
        let dialog = Arc::clone(&action);
        drop(action);
        assert!(lifecycle.begin_picker_action().is_err());
        drop(dialog);
        assert!(lifecycle.begin_picker_action().is_ok());
    }

    #[test]
    fn no_owned_core_closes_once_and_cannot_later_launch() {
        let lifecycle = Lifecycle::new(true, |_| panic!("closed Desktop must not launch Core"));
        assert!(lifecycle.close_with_timeout(Duration::ZERO));
        assert!(lifecycle.close_with_timeout(Duration::ZERO));
        assert_eq!(lifecycle.controls(), (false, false));
        assert!(lifecycle.change(false, true).is_err());
        lifecycle.launch_initial();
    }
}
