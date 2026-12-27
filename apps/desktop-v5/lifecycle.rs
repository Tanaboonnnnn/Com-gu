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
    // Initial window events may arrive more than once. An explicit Start
    // also consumes this one-shot so Stop cannot be undone by a later focus.
    initial_started: Arc<AtomicBool>,
    #[cfg(target_os = "windows")]
    initial_focus_queued: Arc<AtomicBool>,
    // Serializes native consent/dialogs and one explicit hosted zrok action.
    // The ordinary Core slot is not held while waiting for user input.
    hosted_zrok_action: Arc<AtomicBool>,
    gemini_desktop_action: Arc<AtomicBool>,
    picker_action: Arc<AtomicBool>,
    candidate_eligibility: Arc<Mutex<Option<CandidateEligibility>>>,
    activity_views: Arc<Mutex<ActivityViews>>,
    checks_active: Arc<AtomicBool>,
}

fn claim_initial_start(started: &AtomicBool) -> bool {
    started
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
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
            initial_started: Arc::new(AtomicBool::new(false)),
            #[cfg(target_os = "windows")]
            initial_focus_queued: Arc::new(AtomicBool::new(false)),
            hosted_zrok_action: Arc::new(AtomicBool::new(false)),
            gemini_desktop_action: Arc::new(AtomicBool::new(false)),
            picker_action: Arc::new(AtomicBool::new(false)),
            candidate_eligibility: Arc::default(),
            activity_views: Arc::default(),
            checks_active: Arc::default(),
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

    fn launch_initial_in_slot(&self, slot: &mut Option<CoreHost>) {
        if let Some(launch) = &self.launch
            && self.is_open()
            && claim_initial_start(&self.initial_started)
        {
            slot.get_or_insert_with(|| launch(None));
        }
    }

    pub fn launch_initial(&self) {
        if self.initial_started.load(Ordering::Acquire) || self.launch.is_none() {
            return;
        }
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        self.launch_initial_in_slot(&mut slot);
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn launch_initial_on_focus(&self) {
        // A native focus callback must never block behind a concurrent
        // owner Start or settings change waiting for user consent.
        if self.initial_started.load(Ordering::Acquire) || !self.is_open() {
            return;
        }
        if let Ok(mut slot) = self.slot.try_lock() {
            self.launch_initial_in_slot(&mut slot);
        } else if claim_initial_start(&self.initial_focus_queued) {
            // A concurrent status read must not discard the sole real focus
            // event. Queue at most one nonblocking fallback. The shared start
            // path rechecks close/explicit Start under the slot; the native
            // owner worker still requires its own *current* actual foreground
            // before Setup, so an earlier focus cannot authorize anything.
            let lifecycle = self.clone();
            drop(tauri::async_runtime::spawn_blocking(move || {
                lifecycle.launch_initial();
            }));
        }
    }

    pub fn controls(&self) -> (bool, bool) {
        let (owned, can_start, _) = self.controls_with_busy();
        (owned, can_start)
    }

    pub(crate) fn can_hide_to_tray(&self) -> bool {
        self.controls().0
            && !self.hosted_zrok_action.load(Ordering::Acquire)
            && !self.gemini_desktop_action.load(Ordering::Acquire)
            && !self.picker_action.load(Ordering::Acquire)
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
            self.initial_started.store(true, Ordering::Release);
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
    equivalent: Vec<bool>,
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
    ) -> std::collections::BTreeMap<String, (bool, bool)> {
        let ceiling = comgu_core_runtime::desktop_capabilities();
        let Ok(mut cache) = self.candidate_eligibility.try_lock() else {
            return Default::default(); // concurrent lookup: fail closed, no extra handles
        };
        if !cfg!(any(windows, target_os = "linux")) || settings.read_only {
            *cache = None;
            return Default::default();
        }
        let roots = settings.approved_roots.clone();
        if !cache
            .as_ref()
            .is_some_and(|entry| entry.valid_for(owner, &roots, Instant::now()))
        {
            let allowed = roots
                .iter()
                .map(|root| {
                    root.gemini != "edit" && settings.gemini_edit_available(&root.alias, ceiling)
                })
                .collect();
            // A positive hint cannot issue the native one-use receipt.
            let equivalent = roots
                .iter()
                .map(|root| settings.gemini_equivalent_available(&root.alias, ceiling))
                .collect();
            *cache = Some(CandidateEligibility {
                marker: Arc::clone(&owner.marker),
                roots,
                allowed,
                equivalent,
                expires: Instant::now() + CANDIDATE_ELIGIBILITY_TTL,
            });
        }
        cache
            .as_ref()
            .into_iter()
            .flat_map(|entry| {
                entry
                    .roots
                    .iter()
                    .zip(entry.allowed.iter().zip(&entry.equivalent))
            })
            .map(|(root, (allowed, equivalent))| (root.alias.clone(), (*allowed, *equivalent)))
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
        if matches!(&edit, SettingsEdit::ConfigureAndEnableOpenAiCore { .. }) && expected.is_none()
        {
            return Err("OpenAI native publication consent missing.".into());
        }
        if matches!(&edit, SettingsEdit::GeminiDesktopEnabled(true))
            && (expected.is_none() || !host.desktop_backend_available())
        {
            return Err("Gemini Desktop backend unavailable or native consent missing.".into());
        }
        if matches!(&edit, SettingsEdit::AddGeminiReadOnly(_)) && expected.is_none() {
            return Err("Gemini folder picker native owner selection missing.".into());
        }
        if matches!(&edit, SettingsEdit::GeminiCommand { enabled: true, .. }) && expected.is_none()
        {
            return Err("Gemini project command native owner consent missing.".into());
        }
        if let SettingsEdit::GeminiShared { desktop, .. } = &edit
            && (expected.is_none() || (*desktop && !host.desktop_backend_available()))
        {
            return Err(
                "Gemini shared permission native consent or Desktop backend unavailable.".into(),
            );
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
            SettingsEdit::ConfigureOpenAiCore { .. } | SettingsEdit::ForgetOpenAiCredential => {
                if expected.is_none() {
                    return Err("OpenAI native owner consent missing.".into());
                }
                runtime.connections.openai_tunnel
            }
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

    fn hosted_tailscale_session(
        &self,
    ) -> Result<(Arc<()>, comgu_core_runtime::HostedTailscaleOwner), String> {
        self.require_open()?;
        let slot = self.slot.try_lock().map_err(|_| "Core is busy.")?;
        slot.as_ref()
            .and_then(CoreHost::hosted_tailscale_owner)
            .ok_or_else(|| "Hosted Tailscale setup is unavailable for this owned Core.".to_owned())
    }

    fn hosted_tailscale_current(&self, marker: &Arc<()>, require_proof: bool) -> bool {
        self.hosted_tailscale_session()
            .is_ok_and(|(session, owner)| {
                Arc::ptr_eq(marker, &session) && (!require_proof || owner.status().proof_ready)
            })
    }

    fn with_hosted_tailscale<T>(
        &self,
        marker: &Arc<()>,
        operation: impl FnOnce(comgu_core_runtime::HostedTailscaleOwner) -> Result<T, String>,
    ) -> Result<T, String> {
        let (session, owner) = self.hosted_tailscale_session()?;
        if !Arc::ptr_eq(marker, &session) {
            return Err("Core changed. Approve the route again.".into());
        }
        // No lifecycle slot is held during bounded native route operations;
        // the owner's revocation callback and held-profile lease pin scope.
        let result = operation(owner)?;
        if !self.hosted_tailscale_current(marker, false) {
            return Err("Core changed. Approve the route again.".into());
        }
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

#[path = "owner_diagnostics.rs"]
pub(crate) mod owner_diagnostics;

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

/// Connector registration names shown/copied by the setup UI. These are
/// explicitly distinct from the legacy MCP wire server_name/IDs.
const CORE_COPY_NAME: &str = "ComGu Core";
const CORE_COPY_DESCRIPTION: &str = "Read, search, view images and edit files in locally shared workspaces, and run commands in a real terminal within current ComGu permissions. Use for project files, patches, builds, tests and long-running terminal sessions.";
const DESKTOP_COPY_NAME: &str = "ComGu Desktop";
const DESKTOP_COPY_DESCRIPTION: &str = "View and control the active desktop using screenshots, window inspection, foreground mouse and keyboard actions, and clipboard access. Only tools and actions permitted by the current separate ComGu Desktop grants are available.";
const GEMINI_COPY_NAME: &str = "ComGu Gemini";
const GEMINI_COPY_DESCRIPTION: &str = "One authenticated Gemini MCP connector for owner-approved workspace files and separately enabled project commands or Desktop automation. Use only the tools available under the current Gemini OAuth pairing and local ComGu permissions.";

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ConnectionCopyField {
    CoreName,
    CoreDescription,
    DesktopName,
    DesktopDescription,
    GeminiName,
    GeminiDescription,
    ManualCoreUrl,
    ManualDesktopUrl,
    CloudflaredCoreUrl,
    CloudflaredDesktopUrl,
    GeminiUrl,
}

impl ConnectionCopyField {
    fn is_url(self) -> bool {
        matches!(
            self,
            Self::ManualCoreUrl
                | Self::ManualDesktopUrl
                | Self::CloudflaredCoreUrl
                | Self::CloudflaredDesktopUrl
                | Self::GeminiUrl
        )
    }
    fn is_desktop(self) -> bool {
        matches!(
            self,
            Self::DesktopName
                | Self::DesktopDescription
                | Self::ManualDesktopUrl
                | Self::CloudflaredDesktopUrl
        )
    }
    fn metadata(self, desktop: bool) -> Option<&'static str> {
        if self.is_desktop() && !desktop {
            return None;
        }
        match self {
            Self::CoreName => Some(CORE_COPY_NAME),
            Self::CoreDescription => Some(CORE_COPY_DESCRIPTION),
            Self::DesktopName => Some(DESKTOP_COPY_NAME),
            Self::DesktopDescription => Some(DESKTOP_COPY_DESCRIPTION),
            Self::GeminiName => Some(GEMINI_COPY_NAME),
            Self::GeminiDescription => Some(GEMINI_COPY_DESCRIPTION),
            _ => None,
        }
    }
}

fn connector_copy_projection(desktop: bool) -> serde_json::Value {
    let entry = |name, description| serde_json::json!({"name":name,"description":description});
    serde_json::json!({
        "core":entry(CORE_COPY_NAME,CORE_COPY_DESCRIPTION),
        "desktop":desktop.then(||entry(DESKTOP_COPY_NAME,DESKTOP_COPY_DESCRIPTION)),
        "gemini":entry(GEMINI_COPY_NAME,GEMINI_COPY_DESCRIPTION)
    })
}

fn desktop_url_allowed(settings: &Settings, owner: &OwnerIdentity) -> bool {
    let caps = settings.restrict(comgu_core_runtime::desktop_capabilities());
    owner.desktop_available
        && (caps.screen || caps.control || caps.clipboard_read || caps.clipboard_write)
}

fn connection_copy_value(
    lifecycle: &Lifecycle,
    state: &ActivityState,
    owner: &OwnerIdentity,
    field: ConnectionCopyField,
) -> Result<String, String> {
    const UNAVAILABLE: &str = "That current connector copy field is unavailable.";
    if !lifecycle.owner_current(state, owner) {
        return Err(UNAVAILABLE.into());
    }
    if let Some(value) = field.metadata(owner.desktop_available) {
        return Ok(value.to_owned());
    }
    let settings = Settings::load(&owner.profile).map_err(|_| UNAVAILABLE.to_owned())?;
    if field.is_desktop() && !desktop_url_allowed(&settings, owner) {
        return Err(UNAVAILABLE.into());
    }
    let result = match field {
        ConnectionCopyField::ManualCoreUrl | ConnectionCopyField::ManualDesktopUrl
            if !settings.cloudflared_configured() =>
        {
            let (core, desktop) = lifecycle
                .manual_origin_access(state, owner)
                .and_then(|access| access.local_urls())
                .ok_or(UNAVAILABLE)?;
            if field.is_desktop() {
                desktop
            } else {
                Some(core)
            }
        }
        ConnectionCopyField::CloudflaredCoreUrl | ConnectionCopyField::CloudflaredDesktopUrl
            if settings.cloudflared_configured() =>
        {
            let (core, desktop) = lifecycle
                .cloudflared_access(state, owner)
                .and_then(|access| access.public_urls())
                .ok_or(UNAVAILABLE)?;
            if field.is_desktop() {
                desktop.map(|url| url.as_str())
            } else {
                Some(core.as_str())
            }
        }
        ConnectionCopyField::GeminiUrl => lifecycle
            .with_hosted_zrok(&owner.marker, |host| host.connection_details())
            .ok()
            .map(|details| details.mcp_url),
        _ => None,
    }
    .ok_or(UNAVAILABLE)?;
    if !lifecycle.owner_current(state, owner) {
        return Err(UNAVAILABLE.into());
    }
    Ok(result)
}

/// Schedule a bounded write on the native UI thread. No write can occur if
/// the request times out before dispatch; an unconfirmed late callback
/// never claims success, returns secret text or retries a native write.
async fn native_copy_value(
    window: tauri::WebviewWindow,
    value: String,
    still_current: impl FnOnce() -> bool + Send + 'static,
) -> Result<(), String> {
    native_copy_payload(
        window,
        crate::native_clipboard::ClipboardValue::Field(value),
        still_current,
    )
    .await
}

async fn native_copy_payload(
    window: tauri::WebviewWindow,
    value: crate::native_clipboard::ClipboardValue,
    still_current: impl FnOnce() -> bool + Send + 'static,
) -> Result<(), String> {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let dialog_window = window.clone();
    // 0 pending, 1 dispatched, 2 retired/timeout. Claim the one native
    // write immediately before dispatch. A timeout can retire a queued
    // request but cannot fabricate certainty about an admitted write.
    let active = Arc::new(AtomicU8::new(0));
    let pending = Arc::clone(&active);
    window
        .run_on_main_thread(move || {
            if pending.load(Ordering::Acquire) != 0
                || !still_current()
                || pending
                    .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
            {
                let _ = sender.send(Err("Connector copy authorization changed."));
                return;
            }
            crate::native_clipboard::write(&dialog_window, value, move |result| {
                let _ = sender.send(result);
            });
        })
        .map_err(|_| "Native clipboard unavailable.".to_owned())?;
    tauri::async_runtime::spawn_blocking(move || {
        let result = receiver.recv_timeout(Duration::from_secs(5)).map_err(|_| {
            "Clipboard copy could not be confirmed; the clipboard may have changed.".to_owned()
        });
        active.store(2, Ordering::Release);
        result?.map_err(str::to_owned)
    })
    .await
    .map_err(|_| "Clipboard copy failed.".to_owned())?
}

/// Only a fixed visible field selector crosses IPC. A private route first
/// requires explicit native confirmation, then is resolved again from the
/// same current owner and compared immediately before the clipboard write.
#[tauri::command]
pub async fn copy_connection_field(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    field: ConnectionCopyField,
) -> Result<bool, String> {
    if window.label() != "home" || !window.is_focused().unwrap_or(false) {
        return Err("Use the active local ComGu window to copy.".into());
    }
    let lifecycle = lifecycle.inner().clone();
    let state = state.inner().clone();
    let _action = lifecycle.begin_picker_action()?;
    let owner = Arc::new(lifecycle.owner_identity(&state)?);
    let worker_lifecycle = lifecycle.clone();
    let worker_state = state.clone();
    let worker_owner = Arc::clone(&owner);
    let value = tauri::async_runtime::spawn_blocking(move || {
        connection_copy_value(&worker_lifecycle, &worker_state, &worker_owner, field)
    })
    .await
    .map_err(|_| "Current connector field unavailable.".to_owned())??;
    if field.is_url() {
        let check_lifecycle = lifecycle.clone();
        let check_state = state.clone();
        let check_owner = Arc::clone(&owner);
        if !native_owner_dialog(
            window.clone(),"Copy private connector URL?",
            format!("Copy this current connector URL to the local system clipboard? It may contain a bearer credential. Other applications and clipboard history may retain it. Paste it only into your intended connector setup.\n\n{value}"),
            OwnerDialogKind::Confirm,move||check_lifecycle.owner_current(&check_state,&check_owner)
        ).await? {return Ok(false);}
    }
    let exact = value.clone();
    let focus_window = window.clone();
    native_copy_value(window, value, move || {
        (field.is_url() || focus_window.is_focused().unwrap_or(false))
            && connection_copy_value(&lifecycle, &state, &owner, field)
                .is_ok_and(|current| current == exact)
    })
    .await?;
    Ok(true)
}

/// Native-owned, short-lived snapshots for explicit Copy. No arbitrary text
/// ever crosses the renderer -> clipboard boundary. At most 8 x 8 KiB.
#[derive(Default)]
struct ActivityViews {
    serial: u64,
    rows: std::collections::VecDeque<ActivityView>,
}

struct ActivityView {
    revision: String,
    id: String,
    when: Instant,
    owner: std::sync::Weak<()>,
    command: Option<String>,
    combined: Option<String>,
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityField {
    Command,
    CombinedOutput,
}

impl ActivityField {
    fn select_detail(self, detail: &crate::activity::wire::ActivityJobDetail) -> Option<&str> {
        if detail.capture_withheld_reason.is_some() {
            return None;
        }
        let exec = detail.execution.as_ref()?;
        let text = match self {
            Self::Command if !detail.command_truncated => Some(exec.command.as_str()),
            Self::CombinedOutput
                if exec.output_truncated != Some(true)
                    && exec.output_source
                        == crate::activity::wire::ActivityOutputSource::RecordedSummary =>
            {
                exec.combined_output.as_deref()
            }
            _ => None,
        }?;
        (!text.is_empty() && text.len() <= 4096 && !text.contains('\0') && text != "[redacted]")
            .then_some(text)
    }
    fn saved(self, view: &ActivityView) -> Option<&str> {
        match self {
            Self::Command => view.command.as_deref(),
            Self::CombinedOutput => view.combined.as_deref(),
        }
    }
}

#[derive(serde::Serialize)]
pub struct DesktopActivityDetail {
    #[serde(flatten)]
    detail: crate::activity::wire::ActivityJobDetail,
    #[serde(skip_serializing_if = "Option::is_none")]
    copy_revision: Option<String>,
}

pub(crate) async fn presented_activity_detail(
    state: ActivityState,
    lifecycle: Lifecycle,
    id: String,
) -> Result<DesktopActivityDetail, String> {
    let profile = state.current_profile().ok_or("Core not connected.")?;
    // An externally owned core can provide a read-only view, but not clipboard authority.
    let owner = lifecycle
        .owner_identity(&state)
        .ok()
        .filter(|o| o.profile == profile);
    let expected_profile = profile.clone();
    let detail =
        tauri::async_runtime::spawn_blocking(move || crate::activity::detail(&profile, &id))
            .await
            .map_err(|_| "Activity request failed.")??;
    let current_profile = state.current_profile().ok_or("Activity profile changed.")?;
    if expected_profile != current_profile
        || owner
            .as_ref()
            .is_some_and(|o| o.profile != current_profile || !lifecycle.owner_current(&state, o))
    {
        return Err("Activity profile changed.".into());
    }
    let mut copy_revision = None;
    if let Some(owner) = owner {
        let command = ActivityField::Command
            .select_detail(&detail)
            .map(str::to_owned);
        let combined = ActivityField::CombinedOutput
            .select_detail(&detail)
            .map(str::to_owned);
        if (command.is_some() || combined.is_some())
            && let Ok(mut views) = lifecycle.activity_views.lock()
        {
            views.rows.retain(|v| {
                v.owner.strong_count() != 0 && v.when.elapsed() < Duration::from_secs(120)
            });
            if views.rows.len() >= 8 {
                views.rows.pop_front();
            }
            views.serial = views
                .serial
                .checked_add(1)
                .ok_or("Activity copy unavailable.")?;
            let revision = views.serial.to_string();
            views.rows.push_back(ActivityView {
                revision: revision.clone(),
                id: detail.id.clone(),
                when: Instant::now(),
                owner: Arc::downgrade(&owner.marker),
                command,
                combined,
            });
            copy_revision = Some(revision);
        }
    }
    Ok(DesktopActivityDetail {
        detail,
        copy_revision,
    })
}

#[tauri::command]
pub async fn activity_copy(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    id: String,
    field: ActivityField,
    revision: String,
) -> Result<bool, String> {
    const STALE: &str = "Activity changed or is unavailable. Reopen the row to copy.";
    if !crate::activity::wire::valid_job_id(&id)
        || revision.len() > 20
        || window.label() != "home"
        || !window.is_focused().unwrap_or(false)
    {
        return Err(STALE.into());
    }
    let lifecycle = lifecycle.inner().clone();
    let state = state.inner().clone();
    let _action = lifecycle.begin_picker_action()?;
    let owner = lifecycle.owner_identity(&state)?;
    let exact = {
        let views = lifecycle
            .activity_views
            .lock()
            .map_err(|_| STALE.to_owned())?;
        let view = views
            .rows
            .iter()
            .find(|v| {
                v.id == id
                    && v.revision == revision
                    && v.when.elapsed() < Duration::from_secs(120)
                    && v.owner.ptr_eq(&Arc::downgrade(&owner.marker))
            })
            .ok_or(STALE)?;
        field.saved(view).ok_or(STALE)?.to_owned()
    };
    let profile = owner.profile.clone();
    let fresh =
        tauri::async_runtime::spawn_blocking(move || crate::activity::detail(&profile, &id))
            .await
            .map_err(|_| STALE)??;
    if field.select_detail(&fresh) != Some(exact.as_str())
        || !lifecycle.owner_current(&state, &owner)
    {
        return Err(STALE.into());
    }
    let focus = window.clone();
    native_copy_value(window, exact, move || {
        focus.is_focused().unwrap_or(false) && lifecycle.owner_current(&state, &owner)
    })
    .await?;
    Ok(true)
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

#[derive(Clone, Copy)]
enum PairCopyField {
    Url,
    ClientId,
    ClientSecret,
    Pin,
}

impl PairCopyField {
    fn label(self) -> &'static str {
        match self {
            Self::Url => "URL",
            Self::ClientId => "client ID",
            Self::ClientSecret => "client secret",
            Self::Pin => "PIN",
        }
    }
    fn value(self, pair: &comgu_core_runtime::HostedZrokPairing) -> String {
        match self {
            Self::Url => pair.mcp_url.clone(),
            Self::ClientId => pair.client_id.clone(),
            Self::ClientSecret => pair.client_secret.clone(),
            Self::Pin => pair.pin.clone(),
        }
    }
}

// Native only. Do not transport the bundle, a field value, or a replacement
// ticket through Tauri IPC. Every copy revalidates the exact held store/lease.
#[path = "pair_dialog.rs"]
mod pair_dialog;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PairDialogResult {
    Done,
    Replace,
    Expired,
}

const PAIR_FIELDS: [(&str, PairCopyField); 4] = [
    ("Copy MCP URL", PairCopyField::Url),
    ("Copy client ID", PairCopyField::ClientId),
    ("Copy client secret", PairCopyField::ClientSecret),
    ("Copy PIN", PairCopyField::Pin),
];

struct PairingCopyContext {
    lifecycle: Lifecycle,
    marker: Arc<()>,
    ticket: comgu_core_runtime::PendingPairTicket,
    // Remain exclusive even if the IPC future is cancelled while a native window is open.
    _action: Arc<OwnerAction>,
    tailscale: bool,
}

impl PairingCopyContext {
    fn observe(&self) -> comgu_core_runtime::PendingPairView {
        use comgu_core_runtime::PendingPairView as View;
        let may_wait = || self.lifecycle.is_open() && self.ticket.may_wait_for_presentation();
        if !may_wait() {
            return View::Inactive;
        }
        let answer = View::inspect(&self.lifecycle.slot, |slot| {
            let Some(host) = slot.as_ref() else {
                return View::Inactive;
            };
            if self.tailscale {
                let Some((session, owner)) = host.hosted_tailscale_owner() else {
                    return View::Inactive;
                };
                if !Arc::ptr_eq(&self.marker, &session) {
                    return View::Inactive;
                }
                owner.pending_pair_view(&self.ticket)
            } else {
                let Some((session, owner)) = host.hosted_zrok_owner() else {
                    return View::Inactive;
                };
                if !Arc::ptr_eq(&self.marker, &session) {
                    return View::Inactive;
                }
                owner.pending_pair_view(&self.ticket)
            }
        });
        if may_wait() { answer } else { View::Inactive }
    }
}

fn native_pair_owner(
    lifecycle: &Lifecycle,
    marker: &Arc<()>,
    tailscale: bool,
    replace: Option<&comgu_core_runtime::PendingPairTicket>,
) -> Result<
    (
        comgu_core_runtime::HostedZrokPairing,
        comgu_core_runtime::PendingPairTicket,
    ),
    String,
> {
    if tailscale {
        lifecycle.with_hosted_tailscale(marker, |owner| owner.owner_pair(replace))
    } else {
        lifecycle.with_hosted_zrok(marker, |owner| owner.owner_pair(replace))
    }
}

fn pairing_accounts(
    lifecycle: &Lifecycle,
    marker: &Arc<()>,
    tailscale: bool,
) -> Result<Vec<comgu_core_runtime::PairedAccount>, String> {
    if tailscale {
        lifecycle.with_hosted_tailscale(marker, |owner| owner.accounts())
    } else {
        lifecycle.with_hosted_zrok(marker, |owner| owner.accounts())
    }
}

/// A resumable OAuth record is not a pending PIN, and does not by itself
/// prove that an external client made a request.
fn pairing_is_resumable(
    lifecycle: &Lifecycle,
    marker: &Arc<()>,
    tailscale: bool,
) -> Result<bool, String> {
    if tailscale {
        lifecycle.with_hosted_tailscale(marker, |owner| {
            owner
                .connection_details()
                .map(|details| details.paired && details.resumable)
        })
    } else {
        lifecycle.with_hosted_zrok(marker, |owner| {
            owner
                .connection_details()
                .map(|details| details.paired && details.resumable)
        })
    }
}

async fn present_pairing(
    window: tauri::WebviewWindow,
    lifecycle: Lifecycle,
    marker: Arc<()>,
    action: Arc<OwnerAction>,
    tailscale: bool,
    verified_consent: bool,
    add: bool,
) -> Result<bool, String> {
    if window.label() != "home" || !window.is_focused().unwrap_or(false) {
        return Err("Open pairing from the active local ComGu window.".into());
    }
    let initial_accounts = if add {
        let check = lifecycle.clone();
        let session = marker.clone();
        tauri::async_runtime::spawn_blocking(move || pairing_accounts(&check, &session, tailscale))
            .await
            .map_err(|_| "Pairing status unavailable.".to_owned())??
    } else {
        Vec::new()
    };
    if !verified_consent {
        if add {
            let check = lifecycle.clone();
            let session = marker.clone();
            if !native_owner_dialog(window.clone(), "Add another Gemini account",
                "Start a five-minute pairing window for another Gemini account? Existing paired accounts stay connected. Up to 8 accounts can be paired; revoke an account first if all slots are in use. No clipboard writes occur unless you choose a field.".into(),
                OwnerDialogKind::Confirm, move || if tailscale { check.hosted_tailscale_current(&session, true) } else { check.hosted_zrok_current(&session, true) }).await? {
                return Ok(false);
            }
        } else {
            let check = lifecycle.clone();
            let session = marker.clone();
            let resumable = tauri::async_runtime::spawn_blocking(move || {
                pairing_is_resumable(&check, &session, tailscale)
            })
            .await
            .map_err(|_| "Pairing status unavailable.".to_owned())??;
            if resumable {
                // Do not arm, emit a secret or copy anything. Recheck the same
                // host and still-resumable pairing just before showing status.
                return native_owner_dialog(window, "Gemini is already paired",
                    "ComGu can resume the existing OAuth pairing on this verified route. No new PIN or client secret is needed. This is pairing status, not proof of a recent Gemini request.".into(),
                    OwnerDialogKind::Details,
                    move || pairing_is_resumable(&lifecycle, &marker, tailscale).unwrap_or(false)
                ).await;
            }
            let check = lifecycle.clone();
            let session = marker.clone();
            if !native_owner_dialog(window.clone(), "View Gemini pairing details",
                "Show the four fields in a native window for this verified route? If a pairing is already pending, ComGu reuses its original details and deadline. If none is pending, this starts a five-minute pairing window. No clipboard writes occur unless you choose a field.".into(),
                OwnerDialogKind::Confirm, move || if tailscale { check.hosted_tailscale_current(&session, true) } else { check.hosted_zrok_current(&session, true) }).await? {
                return Ok(false);
            }
        }
    }
    let mut replacing: Option<comgu_core_runtime::PendingPairTicket> = None;
    loop {
        let check = lifecycle.clone();
        let session = marker.clone();
        let replace = replacing.take();
        let issued = tauri::async_runtime::spawn_blocking(move || {
            // Resolve the exact prior generation before asking to replace it.
            // A missing raw bundle after a restart must never rotate silently.
            let prior = if tailscale {
                check.with_hosted_tailscale(&session, |owner| owner.pending_pair_ticket())?
            } else {
                check.with_hosted_zrok(&session, |owner| owner.pending_pair_ticket())?
            };
            match native_pair_owner(&check, &session, tailscale, replace.as_ref()) {
                Ok(bundle) => Ok(Ok(bundle)),
                Err(_) if replace.is_none() && prior.is_some() => Ok(Err(prior)),
                Err(error) => Err(error),
            }
        })
        .await
        .map_err(|_| "Native pairing unavailable.".to_owned())??;
        let old = match issued {
            Ok((pair, ticket)) => {
                let native_context = Arc::new(PairingCopyContext {
                    lifecycle: lifecycle.clone(),
                    marker: marker.clone(),
                    ticket: ticket.clone(),
                    _action: action.clone(),
                    tailscale,
                });
                let (send, recv) = std::sync::mpsc::sync_channel(1);
                let native_window = window.clone();
                window
                    .run_on_main_thread(move || {
                        let result = if native_context.observe()
                            != comgu_core_runtime::PendingPairView::Inactive
                        {
                            pair_dialog::show(&native_window, Arc::new(pair), native_context)
                        } else {
                            Ok(PairDialogResult::Expired)
                        };
                        let _ = send.send(result);
                    })
                    .map_err(|_| "Native pairing details unavailable.".to_owned())?;
                match tauri::async_runtime::spawn_blocking(move || {
                    recv.recv_timeout(Duration::from_secs(305))
                })
                .await
                .map_err(|_| "Native pairing dialog failed.".to_owned())?
                .map_err(|_| "The native pairing window is no longer available.".to_owned())??
                {
                    PairDialogResult::Done => return Ok(true),
                    PairDialogResult::Expired => {
                        if add {
                            let check = lifecycle.clone();
                            let session = marker.clone();
                            let initial = initial_accounts.clone();
                            let appeared = tauri::async_runtime::spawn_blocking(move || {
                                pairing_accounts(&check, &session, tailscale).map(|accounts| {
                                    accounts.iter().any(|account| {
                                        !initial
                                            .iter()
                                            .any(|old| old.account_id == account.account_id)
                                    })
                                })
                            })
                            .await
                            .map_err(|_| "Pairing status unavailable.".to_owned())??;
                            if appeared {
                                return Ok(true);
                            }
                            return Err("Pairing details closed because this PIN expired or is no longer current. Open pairing again if needed.".into());
                        }
                        let paired = if tailscale {
                            lifecycle.with_hosted_tailscale(&marker, |owner| {
                                owner
                                    .connection_details()
                                    .map(|info| info.paired || info.resumable)
                            })
                        } else {
                            lifecycle.with_hosted_zrok(&marker, |owner| {
                                owner
                                    .connection_details()
                                    .map(|info| info.paired || info.resumable)
                            })
                        };
                        if paired.unwrap_or(false) {
                            return Ok(true);
                        }
                        return Err("Pairing details closed because this PIN expired or is no longer current. Open pairing again if needed.".into());
                    }
                    PairDialogResult::Replace => ticket,
                }
            }
            Err(Some(ticket)) => ticket,
            Err(None) => return Err("No current five-minute pairing window.".into()),
        };
        let check = lifecycle.clone();
        let session = marker.clone();
        if !native_owner_dialog(window.clone(), "Replace current Gemini pairing?",
            "This invalidates the currently pending client ID, secret and PIN immediately. Replace them only if you are ready to update Gemini. Cancel preserves the existing details and expiry.".into(),
            OwnerDialogKind::Confirm, move || if tailscale { check.hosted_tailscale_current(&session, true) } else { check.hosted_zrok_current(&session, true) }).await? {
            return Ok(false);
        }
        // The store recomputes the full witness under its mutation lock:
        // replacement is refused after authorize, expiry, revoke or a newer arm.
        replacing = Some(old);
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
                    } else { candidates.get(&r.alias).is_some_and(|hint| hint.0) },
                    "gemini_command": r.gemini_command,
                    "gemini_command_available": settings.gemini_command_available(&r.alias, host_ceiling),
                    "gemini_command_active": r.gemini_command && settings.gemini_command_active_for(&r.alias, host_ceiling),
                    "gemini_equivalent_available": candidates.get(&r.alias).is_some_and(|hint| hint.1),
                    "gemini_equivalent_active": settings.gemini_equivalent_active_for(&r.alias, host_ceiling)
                })
            })
            .collect();
        // Report local readiness and enable bits. OpenAI needs its validated
        // non-secret tunnel IDs for owner repair, never an API key, executable
        // path, route token, proof value or saved JSON.
        let provider = |name: &str, enabled: bool| {
            serde_json::json!({"enabled": enabled, "saved_ready": settings.saved_provider_ready(name)})
        };
        let mut openai = provider("openai_tunnel", settings.connections.openai_tunnel);
        openai["desktop_saved"] = serde_json::json!(settings.openai_desktop_saved());
        openai["desktop_invalid"] = serde_json::json!(settings.openai_desktop_invalid());
        let (core_id, desktop_id) = settings.openai_setup_ids();
        let credential_state = settings.openai_credential_state();
        openai["core_id"] = serde_json::json!(core_id);
        openai["desktop_id"] = serde_json::json!(desktop_id);
        openai["credential_state"] = serde_json::json!(credential_state);
        openai["can_forget_credentials"] = serde_json::json!(
            credential_state != "missing" && settings.openai_setup_available(&profile)
        );
        let hosted_zrok = lifecycle.hosted_zrok_session().ok().and_then(|(marker, owner)| {
            let status = owner.status();
            let accounts = if status.proof_ready {
                owner.accounts().unwrap_or_default()
            } else {
                Vec::new()
            };
            // No saved URL, proof path/response, PIN, OAuth client secret or
            // token returned; paired accounts expose only a digest handle,
            // client id prefix and timestamps. Recheck the in-process
            // incarnation after the status snapshot.
            lifecycle.hosted_zrok_current(&marker, false).then(|| {
                serde_json::json!({"available":status.available, "busy":status.busy, "retry_wait":status.retry_wait, "saved_ready":status.saved_ready,"saved_route":status.saved_route,"startup_approved":status.startup_approved,
                    "proof_ready":status.proof_ready, "paired":status.paired, "resumable":status.resumable,
                    "accounts":accounts, "max_accounts":comgu_core_runtime::MAX_ACCOUNTS})
            })
        });
        let hosted_tailscale = lifecycle.hosted_tailscale_session().ok().and_then(|(marker,owner)| {
            let status=owner.status();
            let accounts = if status.proof_ready {
                owner.accounts().unwrap_or_default()
            } else {
                Vec::new()
            };
            lifecycle.hosted_tailscale_current(&marker,false).then(|| serde_json::json!({
                "available":status.available,"busy":status.busy,"retained":status.retained,"proof_ready":status.proof_ready,
                "paired":status.paired,"resumable":status.resumable,
                "accounts":accounts,"max_accounts":comgu_core_runtime::MAX_ACCOUNTS
            }))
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
        let connector_copy=connector_copy_projection(owner.desktop_available);
        let manual_ready=!cloudflared_configured && manual_origin["ready"].as_bool()==Some(true);
        let cloud_ready=cloudflared_configured && cloudflared_state=="ready";
        let desktop_ready=desktop_url_allowed(&settings,&owner);
        let gemini_ready=hosted_zrok.as_ref().is_some_and(|value| value["proof_ready"].as_bool()==Some(true));
        let connector_copy_urls=serde_json::json!({
            "manual_core_url":manual_ready,"manual_desktop_url":manual_ready&&desktop_ready,
            "cloudflared_core_url":cloud_ready,"cloudflared_desktop_url":cloud_ready&&desktop_ready,
            "gemini_url":gemini_ready
        });
        if !lifecycle.owner_current(&state, &owner) {
            return Err("Local Core required.".into());
        }
        Ok(serde_json::json!({
            "roots":roots, "disabled":settings.disabled_permissions,
            "gemini_edit_backend_supported": cfg!(any(windows, target_os = "linux")),
            "gemini_folder_add_available": cfg!(windows),
            "gemini_desktop_enabled":settings.gemini_desktop_enabled,
            "gemini_desktop_available":owner.desktop_available,
            "hosted_zrok":hosted_zrok,
            "hosted_tailscale":hosted_tailscale,
            "manual_origin":manual_origin,
            "connector_copy":connector_copy,
            "connector_copy_urls":connector_copy_urls,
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
    #[cfg(windows)]
    GeminiReadFolder,
    OpenAiExecutable,
    CloudflaredExecutable,
}

fn show_native_picker(
    window: &tauri::WebviewWindow,
    kind: PickerKind,
) -> Result<Option<PathBuf>, String> {
    let (title, accept) = match kind {
        PickerKind::Folder => ("Share folder with ChatGPT", "Share"),
        #[cfg(windows)]
        PickerKind::GeminiReadFolder => ("Approve a folder for Gemini (read and search)", "Share"),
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
            PickerKind::Folder | PickerKind::GeminiReadFolder => picker.pick_folder(),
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

// Omission is the legacy, non-publishing action. Only an explicit true
// can select the publishing edit, still dependent on native owner consent.
fn openai_setup_edit(
    connect_now: Option<bool>,
    tunnel_id: String,
    desktop_tunnel_id: Option<String>,
    api_key: String,
    binary: PathBuf,
) -> SettingsEdit {
    if connect_now == Some(true) {
        SettingsEdit::ConfigureAndEnableOpenAiCore {
            tunnel_id,
            desktop_tunnel_id,
            api_key,
            binary,
        }
    } else {
        SettingsEdit::ConfigureOpenAiCore {
            tunnel_id,
            desktop_tunnel_id,
            api_key,
            binary,
        }
    }
}

// The key is write-only. The frontend cannot provide an executable path;
// installed builds resolve their pinned bundle natively; a retained custom helper
// or development build continues to require the explicit native file picker.
#[tauri::command]
pub async fn configure_openai_core(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    tunnel_id: String,
    desktop_tunnel_id: Option<String>,
    api_key: String,
    connect_now: Option<bool>,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let state = state.inner().clone();
    let action = Arc::new(lifecycle.begin_picker_action()?);
    let owner = Arc::new(lifecycle.owner_identity(&state)?);
    let profile = owner.profile.clone();
    let bundled = tauri::async_runtime::spawn_blocking(move || {
        let settings = Settings::load(&profile).map_err(|e| e.to_string())?;
        if !settings.openai_setup_available(&profile) {
            return Err("Verified private credential storage is unavailable, or the provider must be disabled first.".to_owned());
        }
        comgu_core_runtime::installed_openai_setup_helper(
            settings.connection_settings.openai_tunnel.binary_path.as_deref()
        ).map_err(str::to_owned)
    }).await.map_err(|_| "Could not check provider setup.".to_owned())??;
    Settings::validate_openai_credentials(&tunnel_id, &api_key).map_err(|e| e.to_string())?;
    let desktop_tunnel_id = desktop_tunnel_id.filter(|id| !id.is_empty());
    Settings::validate_openai_desktop_id(&tunnel_id, desktop_tunnel_id.as_deref())
        .map_err(|e| e.to_string())?;
    let binary = if let Some(verified) = bundled {
        verified
    } else {
        let Some(selected) = native_picker(
            window.clone(),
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
        selected
    };
    let publish = connect_now == Some(true);
    let description = if publish {
        format!(
            "Save these credentials in protected local storage and enable the selected OpenAI tunnel routes?\nCore: {tunnel_id}\nDesktop: {}\nThis will contact OpenAI, publish the authorized routes and restart Core, interrupting active jobs. Connection status will require verified control-plane evidence.",
            desktop_tunnel_id.as_deref().unwrap_or("Not configured")
        )
    } else {
        "Save these tunnel credentials in protected local storage? The provider stays disabled. No tunnel or service will start, and OpenAI will not be contacted.".to_owned()
    };
    let check_lifecycle = lifecycle.clone();
    let check_state = state.clone();
    let check_owner = Arc::clone(&owner);
    if !native_owner_dialog(
        window,
        if publish {
            "Save and connect OpenAI?"
        } else {
            "Save OpenAI credentials?"
        },
        description,
        OwnerDialogKind::Confirm,
        move || check_lifecycle.owner_current(&check_state, &check_owner),
    )
    .await?
    {
        return Ok(false);
    }
    tauri::async_runtime::spawn_blocking(move || {
        let _action = action;
        let edit = openai_setup_edit(connect_now, tunnel_id, desktop_tunnel_id, api_key, binary);
        if publish {
            lifecycle.apply_for_owner(&state, edit, Some(&owner))?;
        } else {
            lifecycle.save_disabled_provider(&state, edit, Some(&owner))?;
        }
        Ok(true)
    })
    .await
    .map_err(|_| "Could not save provider setup.".to_owned())?
}

#[tauri::command]
pub async fn forget_openai_credentials(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let state = state.inner().clone();
    let action = lifecycle.begin_picker_action()?;
    let owner = Arc::new(lifecycle.owner_identity(&state)?);
    let check_lifecycle = lifecycle.clone();
    let check_state = state.clone();
    let check_owner = Arc::clone(&owner);
    if !native_owner_dialog(
        window,
        "Forget the local OpenAI API key?",
        "Remove the saved local API key while OpenAI is disabled? Tunnel IDs and other providers are retained. This does not revoke your key at OpenAI.".into(),
        OwnerDialogKind::Confirm,
        move || check_lifecycle.owner_current(&check_state, &check_owner),
    ).await? {
        return Ok(false);
    }
    tauri::async_runtime::spawn_blocking(move || {
        let _action = action;
        lifecycle.save_disabled_provider(
            &state,
            SettingsEdit::ForgetOpenAiCredential,
            Some(&owner),
        )?;
        Ok(true)
    })
    .await
    .map_err(|_| "Could not forget provider credentials.".to_owned())?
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
pub async fn connect_hosted_tailscale(
    window: tauri::WebviewWindow,
    lifecycle: State<'_, Lifecycle>,
    issuer: String,
    selected_root: String,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    // Cross-provider native owner action gate: no simultaneous pairing menus.
    let _action = lifecycle.begin_hosted_zrok_action()?;
    let (marker, owner) = lifecycle.hosted_tailscale_session()?;
    let check_issuer = issuer.clone();
    let check_root = selected_root.clone();
    let folders =
        tauri::async_runtime::spawn_blocking(move || owner.validate(&check_issuer, &check_root))
            .await
            .map_err(|_| "Could not validate Tailscale owner.".to_owned())??;
    let description = format!(
        "Tailscale public HTTPS issuer: {issuer}\nPrimary folder: /{selected_root}\nAlready enabled Gemini folders:\n{folders}\n\nPermit this Core to open one proof-gated local listener and foreground public Tailscale Funnel at the exact free route? The existing Tailscale node must match. This will not overwrite another route or change unrelated daemon configuration. Gemini OAuth pairing remains required; existing credentials for this exact scope can resume after verified proof. Other already-approved Gemini tools (including Desktop only if granted) retain their existing scope. The foreground publication ends on Stop or Core shutdown. Future startup requires fresh consent."
    );
    let check = lifecycle.clone();
    let session = Arc::clone(&marker);
    if !native_owner_dialog(
        window.clone(),
        "Verify and connect Tailscale",
        description,
        OwnerDialogKind::Confirm,
        move || check.hosted_tailscale_current(&session, false),
    )
    .await?
    {
        return Ok(false);
    }

    let worker = lifecycle.clone();
    let session = Arc::clone(&marker);
    let attempt_issuer = issuer.clone();
    let attempt_root = selected_root.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        let closing = Arc::clone(&worker.close_state);
        worker.with_hosted_tailscale(&session, move |owner| {
            owner.connect(&attempt_issuer, &attempt_root, move || {
                closing.load(Ordering::Acquire) == OPEN
            })
        })
    })
    .await
    .map_err(|_| "Tailscale verification could not complete.".to_owned())??;
    let approval = match outcome {
        comgu_core_runtime::HostedTailscaleConnect::Connected => return Ok(true),
        comgu_core_runtime::HostedTailscaleConnect::RegrantRequired(approval) => approval,
    };

    // The ticket is opaque and never leaves this native owner action. Re-read
    // the exact current scope for the second deliberate authorization. A
    // changed Core or scope cannot recycle the first confirmation.
    let worker = lifecycle.clone();
    let session = Arc::clone(&marker);
    let current_issuer = issuer.clone();
    let current_root = selected_root.clone();
    let current_scope = tauri::async_runtime::spawn_blocking(move || {
        worker.with_hosted_tailscale(&session, |owner| {
            owner.validate(&current_issuer, &current_root)
        })
    })
    .await
    .map_err(|_| "Could not verify the updated approved scope.".to_owned())??;
    if current_scope != folders {
        return Err("The local owner approval is no longer current.".into());
    }
    let notice = format!(
        "The approved Gemini rights changed for the same Tailscale public issuer and primary folder.\nIssuer: {issuer}\nPrimary folder: /{selected_root}\nCurrent approved scope:\n{current_scope}\n\nReplace the previous approval only after a new successful route proof? The old Tailscale OAuth pairing will not be reused. Authorize a fresh Gemini pairing after the new route is verified. Cancel leaves the previous saved pairing unchanged."
    );
    let check = lifecycle.clone();
    let session = Arc::clone(&marker);
    if !native_owner_dialog(
        window,
        "Confirm changed Tailscale pairing scope",
        notice,
        OwnerDialogKind::Confirm,
        move || check.hosted_tailscale_current(&session, false),
    )
    .await?
    {
        return Ok(false);
    }
    tauri::async_runtime::spawn_blocking(move || {
        let closing = Arc::clone(&lifecycle.close_state);
        lifecycle.with_hosted_tailscale(&marker, move |owner| {
            owner.regrant(
                &issuer,
                &selected_root,
                move || closing.load(Ordering::Acquire) == OPEN,
                approval,
            )
        })?;
        Ok(true)
    })
    .await
    .map_err(|_| "Tailscale re-verification could not complete.".to_owned())?
}

#[tauri::command]
pub async fn stop_hosted_tailscale(
    window: tauri::WebviewWindow,
    lifecycle: State<'_, Lifecycle>,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let _action = lifecycle.begin_hosted_zrok_action()?;
    let (marker, _) = lifecycle.hosted_tailscale_session()?;
    let check = lifecycle.clone();
    let session = Arc::clone(&marker);
    if !native_owner_dialog(window,"Stop Tailscale Gemini route","Stop only this Core’s managed Tailscale foreground publication and local listener? Saved OAuth credentials remain private.".into(),OwnerDialogKind::Confirm,move||check.hosted_tailscale_current(&session,false)).await? {return Ok(false);}
    tauri::async_runtime::spawn_blocking(move || {
        lifecycle.with_hosted_tailscale(&marker, |owner| owner.stop())?;
        Ok(true)
    })
    .await
    .map_err(|_| "Tailscale stop could not complete.".to_owned())?
}

#[tauri::command]
pub async fn show_hosted_tailscale_url(
    window: tauri::WebviewWindow,
    lifecycle: State<'_, Lifecycle>,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let _action = lifecycle.begin_hosted_zrok_action()?;
    let (marker, _) = lifecycle.hosted_tailscale_session()?;
    let worker = lifecycle.clone();
    let session = Arc::clone(&marker);
    let info = tauri::async_runtime::spawn_blocking(move || {
        worker.with_hosted_tailscale(&session, |owner| owner.connection_details())
    })
    .await
    .map_err(|_| "Tailscale URL unavailable.".to_owned())??;
    let check = lifecycle.clone();
    native_owner_dialog(
        window,
        "Verified Gemini Tailscale MCP URL",
        format!(
            "Gemini MCP URL: {}\nPublic route proof is current. OAuth pairing is a separate step.",
            info.mcp_url
        ),
        OwnerDialogKind::Details,
        move || check.hosted_tailscale_current(&marker, true),
    )
    .await
}

#[tauri::command]
pub async fn arm_hosted_tailscale_pairing(
    window: tauri::WebviewWindow,
    lifecycle: State<'_, Lifecycle>,
    add: Option<bool>,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let action = Arc::new(lifecycle.begin_hosted_zrok_action()?);
    let (marker, _) = lifecycle.hosted_tailscale_session()?;
    present_pairing(
        window,
        lifecycle,
        marker,
        action,
        true,
        false,
        add.unwrap_or(false),
    )
    .await
}

#[tauri::command]
pub async fn connect_hosted_zrok(
    window: tauri::WebviewWindow,
    lifecycle: State<'_, Lifecycle>,
    issuer: String,
    selected_root: String,
    resume_on_startup: Option<bool>,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    if window.label() != "home" || !window.is_focused().unwrap_or(false) {
        return Err("Verify from the active local ComGu window.".into());
    }
    let action = Arc::new(lifecycle.begin_hosted_zrok_action()?);
    let (marker, owner) = lifecycle.hosted_zrok_session()?;
    let saved = issuer.is_empty() && selected_root.is_empty();
    let (issuer, selected_root, folder_scope, prior_auto) =
        tauri::async_runtime::spawn_blocking(move || {
            let (issuer, root) = owner
                .resolve_request(&issuer, &selected_root)
                .map_err(hosted_zrok_error)?;
            let scope = owner
                .confirmation_scope(&issuer, &root)
                .map_err(hosted_zrok_error)?;
            Ok::<_, String>((issuer, root, scope, owner.status().startup_approved))
        })
        .await
        .map_err(|_| "Could not validate reserved route.".to_owned())??;
    let resume_on_startup = resume_on_startup.unwrap_or(saved && prior_auto);
    let persistence = if resume_on_startup {
        "Also permit fresh verification after each ComGu start for this exact share, primary folder and unchanged grants. If the share is temporarily unreachable ComGu may retry with backoff, then at most hourly, with up to 30 days of retry delays per Core launch. Only successful proof reopens OAuth for existing authorized clients. Stop revokes this permission."
    } else {
        "This verification is for this Core run only. ComGu will not automatically reopen the route next time."
    };
    let description = format!(
        "Reserved issuer: {issuer}\nPrimary Gemini folder: /{selected_root}\nAll Gemini-enabled folders and their existing grants: {folder_scope}\nSeparately approved desktop permissions remain unchanged.\n\nPermit one anonymous HTTPS proof of this existing share on this Core? ComGu will start its gated local OAuth listener at 127.0.0.1:43829. This does not create, change or release the hosted share, use provider credentials, or authorize a Gemini account. After verification, show one native set of pairing details for an unpaired route; an already paired account with unchanged grants is not re-paired. Verifying a public address does not authorize new Gemini access or a change of folder permissions.\n\n{persistence}"
    );
    if !hosted_zrok_dialog(
        window.clone(),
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
    let worker = lifecycle.clone();
    let session = marker.clone();
    let connection = tauri::async_runtime::spawn_blocking(move || {
        let closing = Arc::clone(&worker.close_state);
        worker.with_hosted_zrok(&session, move |owner| {
            owner.connect_with_startup_proof(
                &issuer,
                &selected_root,
                resume_on_startup,
                move || closing.load(Ordering::Acquire) == OPEN,
            )
        })
    })
    .await
    .map_err(|_| "Hosted route verification could not complete.".to_owned())??;
    if !connection.paired && !connection.resumable {
        // A cancelled detail dialog is not a failed route verification.
        present_pairing(window, lifecycle, marker, action, false, true, false)
            .await
            .map_err(|e| format!("Route verified. {e}"))?;
    }
    Ok(true)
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
    add: Option<bool>,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let action = Arc::new(lifecycle.begin_hosted_zrok_action()?);
    let (marker, _) = lifecycle.hosted_zrok_session()?;
    present_pairing(
        window,
        lifecycle,
        marker,
        action,
        false,
        false,
        add.unwrap_or(false),
    )
    .await
}

#[tauri::command]
pub async fn revoke_gemini_account(
    window: tauri::WebviewWindow,
    lifecycle: State<'_, Lifecycle>,
    route: String,
    account_id: String,
) -> Result<bool, String> {
    if window.label() != "home" || !window.is_focused().unwrap_or(false) {
        return Err("Revoke a Gemini account from the active local ComGu window.".into());
    }
    let lifecycle = lifecycle.inner().clone();
    let _action = lifecycle.begin_hosted_zrok_action()?;
    let tailscale = match route.as_str() {
        "zrok" => false,
        "tailscale" => true,
        _ => return Err("Choose a current Gemini connection.".into()),
    };
    let marker = if tailscale {
        lifecycle.hosted_tailscale_session()?.0
    } else {
        lifecycle.hosted_zrok_session()?.0
    };
    let check = lifecycle.clone();
    let session = Arc::clone(&marker);
    if !native_owner_dialog(
        window,
        "Revoke Gemini account",
        "Revoke this paired Gemini account? Its access and refresh tokens are removed immediately. Other paired accounts stay connected.".into(),
        OwnerDialogKind::Confirm,
        move || {
            if tailscale {
                check.hosted_tailscale_current(&session, true)
            } else {
                check.hosted_zrok_current(&session, true)
            }
        },
    )
    .await?
    {
        return Ok(false);
    }
    let worker = lifecycle.clone();
    let session = Arc::clone(&marker);
    tauri::async_runtime::spawn_blocking(move || {
        if tailscale {
            worker.with_hosted_tailscale(&session, |owner| owner.revoke_account(&account_id))
        } else {
            worker.with_hosted_zrok(&session, |owner| owner.revoke_account(&account_id))
        }
    })
    .await
    .map_err(|_| "Gemini account revoke could not complete.".to_owned())?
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

// This IPC supplies only intent for an already-approved local workspace.
// The exact scope, physical root, owner, and permission snapshot are resolved
// natively. Neither selecting Gemini/Both nor a renderer dialog is authority.
#[tauri::command]
pub async fn folder_share_equivalent(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    alias: String,
    chatgpt: bool,
) -> Result<bool, String> {
    let lifecycle = lifecycle.inner().clone();
    let state = state.inner().clone();
    let _action = lifecycle.begin_gemini_desktop_action()?;
    let owner = Arc::new(lifecycle.owner_identity(&state)?);
    let mut host_ceiling = comgu_core_runtime::desktop_capabilities();
    if !owner.desktop_available {
        // Do not represent unavailable native Desktop actions as part of
        // this approval. An independently saved Desktop grant is untouched.
        host_ceiling.screen = false;
        host_ceiling.control = false;
        host_ceiling.clipboard_read = false;
        host_ceiling.clipboard_write = false;
    }
    let check_owner = Arc::clone(&owner);
    let check_alias = alias.clone();
    let selection = tauri::async_runtime::spawn_blocking(move || {
        let settings = Settings::load(&check_owner.profile)
            .map_err(|_| "ComGu settings refused.".to_owned())?;
        settings
            .gemini_shared_selection(&check_alias, host_ceiling)
            .ok_or_else(|| {
                "Gemini shared workspace or native Core capabilities unavailable.".to_owned()
            })
    })
    .await
    .map_err(|_| "Could not check the selected workspace.".to_owned())??;
    let caps = selection.capabilities();
    let labels = |items: &[(&str, bool)]| {
        items
            .iter()
            .filter_map(|(label, enabled)| enabled.then_some(*label))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let core = labels(&[
        ("browse / ดูรายการ", caps.browse),
        ("search / ค้นหา", caps.search),
        ("read files/images / อ่านไฟล์และภาพ", caps.read),
        ("metadata / ข้อมูลไฟล์", caps.metadata),
        ("create / สร้าง", caps.create),
        ("edit / แก้ไข", caps.edit),
        ("move / ย้าย", caps.move_file),
        ("delete / ลบ", caps.delete_file),
        ("terminal commands / รันคำสั่ง", caps.command),
    ]);
    let desktop = owner.desktop_available
        && (caps.screen || caps.control || caps.clipboard_read || caps.clipboard_write);
    let gui = if desktop {
        format!(
            "Separate global Full Desktop grant (NOT limited to this folder): {}. Foreground only; may expose private screen/clipboard contents or modify other apps.
สิทธิ์เดสก์ท็อปแยกต่างหาก ครอบคลุมทั้งหน้าจอ ไม่จำกัดเฉพาะโฟลเดอร์นี้ อาจเห็นข้อมูลส่วนตัวหรือแก้ไขแอปอื่นได้ ไม่อนุญาตการควบคุมเบื้องหลัง",
            labels(&[
                ("view screen / ดูหน้าจอ", caps.screen),
                ("select windows and control foreground / เลือกและควบคุมหน้าต่างเบื้องหน้า", caps.control),
                ("read clipboard / อ่านคลิปบอร์ด", caps.clipboard_read),
                ("write clipboard / เขียนคลิปบอร์ด", caps.clipboard_write),
            ])
        )
    } else {
        "No additional Full Desktop grant (existing independent choice unchanged).
ไม่เพิ่มสิทธิ์เดสก์ท็อป คงสิทธิ์ที่อนุญาตไว้แยกต่างหาก"
            .to_owned()
    };
    let command_warning = if caps.command {
        "
Terminal confinement is the existing ChatGPT Core policy; Windows does not confine all reads/network, Linux does not separately confine GUI/IPC. Commands can change data.
การจำกัดคำสั่งเหมือน ChatGPT Core: Windows ไม่จำกัดการอ่านหรือเครือข่ายทั้งหมด Linux ไม่จำกัด GUI/IPC แยกต่างหาก คำสั่งอาจเปลี่ยนข้อมูล"
    } else {
        ""
    };
    let description = format!(
        "Approved workspace: /{alias} ({})
ChatGPT sharing after save: {}

Allow the authorized Gemini OAuth client the listed current ChatGPT Core capabilities on this workspace?
{core}{command_warning}

{gui}

Unavailable/disabled permissions are not granted; native scope and platform enforcement still apply to every tool call. Changes restart Core and may require pairing Gemini again. You can revoke these permissions in ComGu.
อนุญาตให้ Gemini ที่ผ่าน OAuth ใช้สิทธิ์ Core ตามรายการในโฟลเดอร์นี้? ไม่อนุญาตสิทธิ์ที่ปิดหรือไม่พร้อม การเปลี่ยนสิทธิ์จะรีสตาร์ต Core และอาจต้องจับคู่ Gemini ใหม่ สามารถถอนสิทธิ์ได้ใน ComGu",
        selection.path().display(),
        if chatgpt { "enabled / เปิด" } else { "disabled / ปิด" },
    );
    let check_lifecycle = lifecycle.clone();
    let check_state = state.clone();
    let check_owner = Arc::clone(&owner);
    if !native_owner_dialog(
        window,
        "Allow Gemini shared Core permissions? / อนุญาตสิทธิ์ร่วม Core ของ Gemini?",
        description,
        OwnerDialogKind::Confirm,
        move || check_lifecycle.owner_current(&check_state, &check_owner),
    )
    .await?
    {
        return Ok(false);
    }
    // The opaque receipt is compared under Settings::edit's existing
    // mutation claim, and the original owner incarnation is checked under
    // the lifecycle slot before any state changes or restart.
    tauri::async_runtime::spawn_blocking(move || {
        lifecycle.apply_for_owner(
            &state,
            SettingsEdit::GeminiShared {
                alias,
                chatgpt,
                host_ceiling,
                selection,
                desktop,
            },
            Some(&owner),
        )?;
        Ok(true)
    })
    .await
    .map_err(|_| "Gemini shared permission update failed.".to_owned())?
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

// v4's distinct native Gemini-only picker. Selecting a directory is the
// explicit owner consent to read/find; broader grants remain separate actions.
// Nothing in renderer parameters can supply a filesystem path or access mode.
#[cfg(windows)]
#[tauri::command]
pub async fn folder_add_gemini(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
) -> Result<bool, String> {
    if window.label() != "home"
        || !window.is_focused().unwrap_or(false)
        || !window
            .url()
            .is_ok_and(|url| crate::origin::is_packaged_document(url.as_str()))
    {
        return Err("Use the local ComGu window to approve a folder.".into());
    }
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
        PickerKind::GeminiReadFolder,
    )
    .await?
    else {
        return Ok(false);
    };
    tauri::async_runtime::spawn_blocking(move || {
        lifecycle.apply_for_owner(&state, SettingsEdit::AddGeminiReadOnly(path), Some(&owner))?;
        Ok(true)
    })
    .await
    .map_err(|_| "Could not add Gemini folder.".to_owned())?
}

#[cfg(test)]
mod close_tests {
    use super::*;

    #[test]
    fn older_setup_callers_and_explicit_save_never_select_publication() {
        let edit = |connect_now| {
            openai_setup_edit(
                connect_now,
                String::new(),
                None,
                String::new(),
                PathBuf::new(),
            )
        };
        for intent in [None, Some(false)] {
            assert!(matches!(
                edit(intent),
                SettingsEdit::ConfigureOpenAiCore { .. }
            ));
        }
        assert!(matches!(
            edit(Some(true)),
            SettingsEdit::ConfigureAndEnableOpenAiCore { .. }
        ));
    }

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
            gemini_full_grant: None,
        };
        let now = Instant::now();
        let entry = CandidateEligibility {
            marker: Arc::clone(&owner.marker),
            roots: vec![root.clone()],
            allowed: vec![true],
            equivalent: vec![true],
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

    #[test]
    fn connector_copy_selectors_are_bounded_and_match_canonical_visible_metadata() {
        use serde_json::{from_value, json};
        let snapshot = connector_copy_projection(true);
        for (selector, surface, key) in [
            ("core_name", "core", "name"),
            ("core_description", "core", "description"),
            ("desktop_name", "desktop", "name"),
            ("desktop_description", "desktop", "description"),
            ("gemini_name", "gemini", "name"),
            ("gemini_description", "gemini", "description"),
        ] {
            let field: ConnectionCopyField = from_value(json!(selector)).unwrap();
            assert_eq!(field.metadata(true), snapshot[surface][key].as_str());
            assert!(!field.is_url());
        }
        assert_eq!(snapshot["core"]["name"], "ComGu Core");
        assert_eq!(snapshot["desktop"]["name"], "ComGu Desktop");
        assert_eq!(snapshot["gemini"]["name"], "ComGu Gemini");
        assert!(connector_copy_projection(false)["desktop"].is_null());
        assert!(ConnectionCopyField::DesktopName.metadata(false).is_none());
        for selector in [
            "manual_core_url",
            "manual_desktop_url",
            "cloudflared_core_url",
            "cloudflared_desktop_url",
            "gemini_url",
        ] {
            let field: ConnectionCopyField = from_value(json!(selector)).unwrap();
            assert!(field.is_url());
            assert!(field.metadata(true).is_none());
        }
        for refused in [
            json!("arbitrary clipboard text"),
            json!("pin"),
            json!("client_secret"),
            json!("openai_url"),
            json!({"field":"core_name","value":"arbitrary"}),
        ] {
            assert!(from_value::<ConnectionCopyField>(refused).is_err());
        }
    }

    #[test]
    fn pairing_copy_buttons_resolve_one_exact_native_field_not_combined_credentials() {
        let fixture = comgu_core_runtime::HostedZrokPairing {
            mcp_url: "fixture-url".into(),
            client_id: "fixture-id".into(),
            client_secret: "fixture-secret".into(),
            pin: "fixture-pin".into(),
        };
        let values: Vec<_> = PAIR_FIELDS
            .iter()
            .map(|(_, field)| field.value(&fixture))
            .collect();
        assert_eq!(
            values,
            ["fixture-url", "fixture-id", "fixture-secret", "fixture-pin"]
        );
    }
}

#[cfg(test)]
mod initial_start_tests {
    use super::*;

    #[test]
    fn explicit_start_and_repeated_focus_cannot_claim_a_second_initial_start() {
        let initial = AtomicBool::new(false);
        assert!(claim_initial_start(&initial));
        assert!(!claim_initial_start(&initial));
        let manual_first = AtomicBool::new(false);
        manual_first.store(true, Ordering::Release);
        assert!(!claim_initial_start(&manual_first));
    }
}
