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
