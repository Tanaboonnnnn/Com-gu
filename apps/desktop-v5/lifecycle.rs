//! The host handle belongs to this window's process. A successful status
//! request alone never grants permission to stop an external Core.
use crate::core_host::CoreHost;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub(crate) struct Lifecycle {
    slot: Arc<Mutex<Option<CoreHost>>>,
    launch: Option<Arc<dyn Fn() -> CoreHost + Send + Sync>>,
}

impl Lifecycle {
    pub fn new(hosted: bool, launch: impl Fn() -> CoreHost + Send + Sync + 'static) -> Self {
        Self {
            slot: Arc::default(),
            launch: hosted.then(|| Arc::new(launch) as _),
        }
    }

    pub fn launch_initial(&self) {
        if let Some(launch) = &self.launch {
            let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            slot.get_or_insert_with(|| launch());
        }
    }

    pub fn controls(&self) -> (bool, bool) {
        let Ok(slot) = self.slot.try_lock() else {
            return (false, false);
        };
        let owned = slot.as_ref().is_some_and(CoreHost::serving);
        let idle = slot.as_ref().is_none_or(CoreHost::finished);
        (owned, idle && self.launch.is_some())
    }

    pub(crate) fn change(&self, stop: bool, start: bool) -> Result<(), String> {
        let launch = self.launch.as_ref().ok_or("Client-only window.")?;
        let mut slot = self.slot.try_lock().map_err(|_| "Core is busy.")?;
        if stop {
            let host = slot
                .as_ref()
                .filter(|h| h.serving())
                .ok_or("Core is not owned by this window.")?;
            host.stop_and_wait()?;
            *slot = None;
        }
        if start {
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

    pub fn close(&self) {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(host) = slot.take() {
            host.shutdown();
        }
    }
}

use crate::activity::ActivityState;
use comgu_core_runtime::{Settings, SettingsEdit};
use tauri::State;

impl Lifecycle {
    fn apply(&self, state: &ActivityState, edit: SettingsEdit) -> Result<(), String> {
        let launch = self.launch.as_ref().ok_or("Client-only window.")?;
        let mut slot = self.slot.try_lock().map_err(|_| "Core is busy.")?;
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
        if !slot.insert(launch()).wait_ready() {
            return Err("Saved, but Core startup could not be confirmed. Check Status.".into());
        }
        Ok(())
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
    tauri::async_runtime::spawn_blocking(move || {
        let settings = Settings::load(&profile).map_err(|e| e.to_string())?;
        let roots: Vec<_> = settings
            .approved_roots
            .iter()
            .map(|r| {
                serde_json::json!({
                    "alias":r.alias, "path":r.path, "chatgpt":r.chatgpt, "gemini":r.gemini
                })
            })
            .collect();
        // Report only local readiness and the enable bit (never an issuer,
        // API key, executable path, route token, proof value or saved JSON).
        let provider = |name: &str, enabled: bool| {
            serde_json::json!({"enabled": enabled, "saved_ready": settings.saved_provider_ready(name)})
        };
        Ok(serde_json::json!({
            "roots":roots, "disabled":settings.disabled_permissions,
            "saved_providers":{
                "oai_tunnel":provider("openai_tunnel", settings.connections.openai_tunnel),
                "tailscale":provider("tailscale", settings.connections.tailscale),
                "zrok2":provider("zrok2", settings.connections.zrok2)
            }
        }))
    })
    .await
    .map_err(|_| "Could not read folders.".to_owned())?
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
            SettingsEdit::Share {
                alias,
                chatgpt,
                gemini,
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
