//! Self-update commands for the ComGu 5 desktop shell.
//!
//! The webview only sees bounded update state. Network access, checksum
//! verification and installer launch stay in this Rust process, and nothing
//! downloads or installs without an explicit `update_install` call.

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};

use comgu_updater::{
    CheckOutcome, InstallOutcome, MAX_RELEASE_BYTES, Platform, RELEASES_URL, ReleaseOffer,
    Transport, UpdateError, UpdateStatus, UreqTransport, Version, download_and_verify,
    install_command, interpret_exit, select_release, spawn_failure,
};

const PROGRESS_STEP: u64 = 256 * 1024;

#[derive(Clone, Default)]
pub struct UpdateState {
    inner: Arc<Mutex<Inner>>,
}

#[derive(Default)]
struct Inner {
    status: Option<UpdateStatus>,
    offer: Option<ReleaseOffer>,
    busy: bool,
    startup_checked: bool,
}

impl UpdateState {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn current_version() -> Version {
        Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Version {
            major: 5,
            minor: 0,
            patch: 0,
        })
    }

    fn snapshot(&self) -> UpdateStatus {
        self.lock()
            .status
            .clone()
            .unwrap_or_else(|| UpdateStatus::idle(Self::current_version()))
    }

    /// One non-blocking metadata query on an installed owner launch. A manual
    /// check that already started satisfies the startup query. No downloads,
    /// staging, installation, or public connector configuration here.
    pub(crate) fn check_at_startup(&self) {
        self.check_inner(true);
    }

    fn check(&self) -> UpdateStatus {
        self.check_inner(false)
    }

    fn check_inner(&self, startup: bool) -> UpdateStatus {
        let current = Self::current_version();
        {
            let mut inner = self.lock();
            if inner.busy || (startup && inner.startup_checked) {
                return inner
                    .status
                    .clone()
                    .unwrap_or_else(|| UpdateStatus::idle(current));
            }
            inner.startup_checked = true;
            inner.busy = true;
            inner.offer = None;
            inner.status = Some(UpdateStatus::checking(current));
        }
        let transport = UreqTransport::new();
        let result = transport
            .get_bytes(RELEASES_URL, MAX_RELEASE_BYTES)
            .map_err(map_transport)
            .and_then(|bytes| {
                let text = std::str::from_utf8(&bytes).map_err(|_| UpdateError::InvalidRelease)?;
                select_release(text, current, Platform::current())
            });
        let mut inner = self.lock();
        inner.busy = false;
        let status = match result {
            Ok(CheckOutcome::UpToDate { latest }) => UpdateStatus::up_to_date(current, latest),
            Ok(CheckOutcome::Available(offer)) => {
                let status = UpdateStatus::available(current, &offer);
                inner.offer = Some(offer);
                status
            }
            Err(error) => UpdateStatus::error(current, error.to_string()),
        };
        inner.status = Some(status.clone());
        status
    }

    fn install(&self) -> UpdateStatus {
        let current = Self::current_version();
        let offer = {
            let mut inner = self.lock();
            if inner.busy {
                return inner
                    .status
                    .clone()
                    .unwrap_or_else(|| UpdateStatus::idle(current));
            }
            let Some(offer) = inner.offer.clone() else {
                let status = UpdateStatus::error(current, UpdateError::NotAvailable.to_string());
                inner.status = Some(status.clone());
                return status;
            };
            inner.busy = true;
            inner.offer = None;
            inner.status = Some(UpdateStatus::downloading(current, &offer, 0, None));
            offer
        };
        let transport = UreqTransport::new();
        let staging = staging_root();
        let state = self.clone();
        let progress_offer = offer.clone();
        let mut reported = 0_u64;
        let staged = download_and_verify(&transport, &offer, &staging, &mut |downloaded, total| {
            if downloaded == 0
                || downloaded.saturating_sub(reported) >= PROGRESS_STEP
                || Some(downloaded) == total
            {
                reported = downloaded;
                let mut inner = state.lock();
                inner.status = Some(UpdateStatus::downloading(
                    current,
                    &progress_offer,
                    downloaded,
                    total,
                ));
            }
        });
        let staged = match staged {
            Ok(staged) => staged,
            Err(error) => {
                let mut inner = self.lock();
                inner.busy = false;
                let status = UpdateStatus::error(current, error.to_string());
                inner.status = Some(status.clone());
                return status;
            }
        };
        {
            let mut inner = self.lock();
            inner.status = Some(UpdateStatus::installing(current, &offer));
        }
        let command = install_command(&staged.path);
        let outcome = Command::new(&command.program).args(&command.args).status();
        let _ = std::fs::remove_file(&staged.path);
        let mut inner = self.lock();
        inner.busy = false;
        let status = match outcome {
            Ok(exit) => match interpret_exit(exit.code().unwrap_or(-1)) {
                InstallOutcome::Installed {
                    restart_required,
                    reboot_required,
                } => {
                    let message = if reboot_required {
                        format!("Restart Windows to finish installing {}.", offer.version)
                    } else {
                        format!("Restart ComGu to use {}.", offer.version)
                    };
                    UpdateStatus::installed(current, &offer, restart_required, message)
                }
                InstallOutcome::Cancelled => {
                    UpdateStatus::error(current, UpdateError::Cancelled.to_string())
                }
                InstallOutcome::Busy => UpdateStatus::error(current, UpdateError::Busy.to_string()),
                InstallOutcome::Failed(code) => {
                    UpdateStatus::error(current, UpdateError::InstallFailed(code).to_string())
                }
            },
            Err(_) => UpdateStatus::error(current, spawn_failure().to_string()),
        };
        inner.status = Some(status.clone());
        status
    }
}

fn staging_root() -> PathBuf {
    std::env::temp_dir().join("comgu5-updates")
}

fn map_transport(error: comgu_updater::TransportError) -> UpdateError {
    match error {
        comgu_updater::TransportError::Network => UpdateError::Network,
        comgu_updater::TransportError::Status(code) => UpdateError::HttpStatus(code),
        comgu_updater::TransportError::TooLarge => UpdateError::TooLarge,
        comgu_updater::TransportError::Aborted => UpdateError::Staging,
    }
}

#[tauri::command]
pub async fn update_status(state: tauri::State<'_, UpdateState>) -> Result<UpdateStatus, String> {
    Ok(state.snapshot())
}

#[tauri::command]
pub async fn update_check(state: tauri::State<'_, UpdateState>) -> Result<UpdateStatus, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.check())
        .await
        .map_err(|_| "Update check failed.".to_owned())
}

#[tauri::command]
pub async fn update_install(state: tauri::State<'_, UpdateState>) -> Result<UpdateStatus, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.install())
        .await
        .map_err(|_| "Update install failed.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use comgu_updater::UpdatePhase;

    #[test]
    fn initial_status_is_idle_at_the_package_version() {
        let state = UpdateState::default();
        let status = state.snapshot();
        assert_eq!(status.state, UpdatePhase::Idle);
        assert_eq!(status.current_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(status.latest_version, None);
        assert_eq!(status.downloaded_bytes, 0);
        assert!(!status.restart_required);
    }

    #[test]
    fn install_without_a_checked_offer_never_downloads_or_runs_an_installer() {
        let state = UpdateState::default();
        let status = state.install();
        assert_eq!(status.state, UpdatePhase::Error);
        assert_eq!(
            status.message.as_deref(),
            Some("Check for an update first.")
        );
        assert!(!state.lock().busy);
    }

    #[test]
    fn busy_state_refuses_concurrent_check_and_install() {
        let state = UpdateState::default();
        {
            let mut inner = state.lock();
            inner.busy = true;
            inner.status = Some(UpdateStatus::checking(version()));
        }
        assert_eq!(state.check().state, UpdatePhase::Checking);
        assert_eq!(state.install().state, UpdatePhase::Checking);
    }

    fn version() -> Version {
        Version::parse(env!("CARGO_PKG_VERSION")).unwrap()
    }
}
