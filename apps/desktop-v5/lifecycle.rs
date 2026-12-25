//! The host handle belongs to this window's process. A successful status
//! request alone never grants permission to stop an external Core.
use crate::core_host::CoreHost;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

const OPEN: u8 = 0;
const CLOSING: u8 = 1;
const CLOSED: u8 = 2;
const CLOSE_FAILED: u8 = 3;
const CLOSE_COORDINATION_WAIT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(crate) struct Lifecycle {
    slot: Arc<Mutex<Option<CoreHost>>>,
    launch: Option<Arc<dyn Fn() -> CoreHost + Send + Sync>>,
    close_state: Arc<AtomicU8>,
}

impl Lifecycle {
    pub fn new(hosted: bool, launch: impl Fn() -> CoreHost + Send + Sync + 'static) -> Self {
        Self {
            slot: Arc::default(),
            launch: hosted.then(|| Arc::new(launch) as _),
            close_state: Arc::new(AtomicU8::new(OPEN)),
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
                slot.get_or_insert_with(|| launch());
            }
        }
    }

    pub fn controls(&self) -> (bool, bool) {
        let Ok(slot) = self.slot.try_lock() else {
            return (false, false);
        };
        if !self.is_open() {
            return (false, false);
        }
        let owned = slot.as_ref().is_some_and(CoreHost::serving);
        let idle = slot.as_ref().is_none_or(CoreHost::finished);
        (owned, idle && self.launch.is_some())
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
            let host = slot.insert(launch());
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
        if let Err(previous) = self.close_state.compare_exchange(
            OPEN,
            CLOSING,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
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
use comgu_core_runtime::{Settings, SettingsEdit};
use tauri::State;

impl Lifecycle {
    fn apply(&self, state: &ActivityState, edit: SettingsEdit) -> Result<(), String> {
        let launch = self.launch.as_ref().ok_or("Client-only window.")?;
        let mut slot = self.slot.try_lock().map_err(|_| "Core is busy.")?;
        self.require_open()?;
        let host = slot
            .as_ref()
            .filter(|h| h.serving())
            .ok_or("Start the local Core first.")?;
        let profile = state.current_profile().ok_or("No profile admitted.")?;
        Settings::edit(&profile, edit).map_err(|e| e.to_string())?;
        // Drain existing sessions before acknowledging any change. The new
        // runtime rebuilds roots, grants and discovery caches from disk.
        host.stop_and_wait().map_err(
            |_| "Saved, but Core shutdown or provider cleanup could not be confirmed. Check local core.log before restarting.",
        )?;
        if !self.is_open() {
            *slot = None; // Prior Core has already confirmed its shutdown.
            return Err("Saved. Desktop is closing; Core was not restarted.".into());
        }
        if !slot.insert(launch()).wait_ready() {
            return Err("Saved, but Core startup could not be confirmed. Check Status.".into());
        }
        Ok(())
    }

    fn save_disabled_provider(
        &self,
        state: &ActivityState,
        edit: SettingsEdit,
    ) -> Result<(), String> {
        // Recheck the original in-process Core owner after the native picker.
        // Saving a disabled configuration has no live transport effect and
        // must not restart unrelated jobs/providers.
        let _launch = self.launch.as_ref().ok_or("Client-only window.")?;
        let slot = self.slot.try_lock().map_err(|_| "Core is busy.")?;
        self.require_open()?;
        let _host = slot
            .as_ref()
            .filter(|h| h.serving())
            .ok_or("Start the local Core first.")?;
        let profile = state.current_profile().ok_or("No profile admitted.")?;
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

    async fn save(&self, state: &ActivityState, edit: SettingsEdit) -> Result<(), String> {
        let lifecycle = self.clone();
        let state = state.clone();
        tauri::async_runtime::spawn_blocking(move || lifecycle.apply(&state, edit))
            .await
            .map_err(|_| "Settings update failed.".to_owned())?
    }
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
        let settings = Settings::load(&profile).map_err(|e| e.to_string())?;
        let host_ceiling = comgu_core_runtime::desktop_capabilities();
        let roots: Vec<_> = settings
            .approved_roots
            .iter()
            .map(|r| {
                serde_json::json!({
                    "alias":r.alias, "path":r.path, "chatgpt":r.chatgpt, "gemini":r.gemini,
                    "gemini_edit_available": settings.gemini_edit_available(&r.alias, host_ceiling)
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
        if !lifecycle.controls().0 || state.current_profile().as_ref() != Some(&profile) {
            return Err("Local Core required.".into());
        }
        Ok(serde_json::json!({
            "roots":roots, "disabled":settings.disabled_permissions,
            "gemini_edit_backend_supported": cfg!(windows),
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

// The key is write-only. The frontend cannot provide an executable path;
// the owner must select the trusted helper in the native file picker.
#[tauri::command]
pub fn configure_openai_core(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    tunnel_id: String,
    desktop_tunnel_id: Option<String>,
    api_key: String,
) -> Result<bool, String> {
    if !lifecycle.controls().0 {
        return Err("Start the local Core first.".into());
    }
    let profile = state.current_profile().ok_or("No profile admitted.")?;
    if !Settings::load(&profile)
        .map_err(|e| e.to_string())?
        .openai_setup_available(&profile)
    {
        return Err("Verified private credential storage is unavailable, or the provider must be disabled first.".to_owned());
    }
    Settings::validate_openai_credentials(&tunnel_id, &api_key).map_err(|e| e.to_string())?;
    let desktop_tunnel_id = desktop_tunnel_id.filter(|id| !id.is_empty());
    Settings::validate_openai_desktop_id(&tunnel_id, desktop_tunnel_id.as_deref())
        .map_err(|e| e.to_string())?;
    #[cfg(target_os = "linux")]
    let selection = {
        use gtk::prelude::*;
        let parent = window.gtk_window().map_err(|_| "Window unavailable.")?;
        let picker = gtk::FileChooserNative::new(
            Some("Select trusted OpenAI tunnel-client executable"),
            Some(&parent),
            gtk::FileChooserAction::Open,
            Some("Select"),
            Some("Cancel"),
        );
        if picker.run() == gtk::ResponseType::Accept {
            picker.filename()
        } else {
            None
        }
    };
    #[cfg(windows)]
    let selection = rfd::FileDialog::new()
        .set_parent(&window)
        .set_title("Select trusted OpenAI tunnel-client executable")
        .add_filter("Executable", &["exe"])
        .pick_file();
    let Some(binary) = selection else {
        return Ok(false);
    };
    lifecycle.save_disabled_provider(
        &state,
        SettingsEdit::ConfigureOpenAiCore {
            tunnel_id,
            desktop_tunnel_id,
            api_key,
            binary,
        },
    )?;
    Ok(true)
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
        )
    })
    .await
    .map_err(|_| "Could not save local observation target.".to_owned())?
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
// filesystem locations by posting a string.
#[tauri::command]
pub fn folder_add(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
) -> Result<bool, String> {
    if !lifecycle.controls().0 {
        return Err("Start the local Core first.".into());
    }
    #[cfg(target_os = "linux")]
    let selection = {
        use gtk::prelude::*;
        let parent = window.gtk_window().map_err(|_| "Window unavailable.")?;
        let picker = gtk::FileChooserNative::new(
            Some("Share folder with ChatGPT"),
            Some(&parent),
            gtk::FileChooserAction::SelectFolder,
            Some("Share"),
            Some("Cancel"),
        );
        if picker.run() == gtk::ResponseType::Accept {
            picker.filename()
        } else {
            None
        }
    };
    #[cfg(windows)]
    let selection = rfd::FileDialog::new()
        .set_parent(&window)
        .set_title("Share folder with ChatGPT")
        .pick_folder();
    let Some(path) = selection else {
        return Ok(false);
    };
    lifecycle.apply(&state, SettingsEdit::Add(path))?;
    Ok(true)
}


#[cfg(test)]
mod close_tests {
    use super::*;

    #[test]
    fn close_times_out_without_taking_a_contested_slot_or_relaunching() {
        let lifecycle = Lifecycle::new(true, || panic!("closing Desktop must not launch Core"));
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
    fn no_owned_core_closes_once_and_cannot_later_launch() {
        let lifecycle = Lifecycle::new(true, || panic!("closed Desktop must not launch Core"));
        assert!(lifecycle.close_with_timeout(Duration::ZERO));
        assert!(lifecycle.close_with_timeout(Duration::ZERO));
        assert_eq!(lifecycle.controls(), (false, false));
        assert!(lifecycle.change(false, true).is_err());
        lifecycle.launch_initial();
    }
}
