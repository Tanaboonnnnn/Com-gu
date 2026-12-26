//! In-process Core host for the single-app Linux desktop.
//!
//! Runs the same lifecycle as the `comgu5-core` entry on a background thread:
//! admit the explicit v5-only profile, acquire the single-instance profile
//! lease, load the bounded settings, admit existing `native-state-v5` state or
//! bootstrap fresh state for a new user, start the in-process Core runtime,
//! bind the private mode-0600 control socket and serve the authenticated
//! local-control loop until an authenticated `shutdown` stops it. The Tauri
//! commands keep talking to the same socket and wire contract.

use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, Settings};
use comgu_linux_location::{admit_profile, create_fresh_profile_state, effective_uid};
use comgu_profile::ProfileLease;
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const SOCKET_NAME: &str = "control.sock";
pub(crate) const SHUTDOWN_WAIT: Duration = Duration::from_secs(5);

struct Finished {
    done: Mutex<bool>,
    ready: Condvar,
    started: AtomicBool,
    ever_owned: AtomicBool,
    stop_attempted: AtomicBool,
    shutdown_completed: AtomicBool,
    hosted_zrok: Mutex<Option<comgu_core_runtime::HostedZrokOwner>>,
    hosted_tailscale: Mutex<Option<comgu_core_runtime::HostedTailscaleOwner>>,
    manual_origin: Mutex<Option<comgu_core_runtime::SharedOriginAccess>>,
    cloudflared: Mutex<Option<comgu_core_runtime::CloudflaredAccess>>,
    observations: Mutex<Option<comgu_core_runtime::OwnerObservations>>,
    owner_session: Arc<()>,
    desktop_backend_available: AtomicBool,
}

impl Finished {
    fn new() -> Self {
        Self {
            done: Mutex::new(false),
            ready: Condvar::new(),
            started: AtomicBool::new(false),
            ever_owned: AtomicBool::new(false),
            stop_attempted: AtomicBool::new(false),
            shutdown_completed: AtomicBool::new(false),
            hosted_zrok: Mutex::new(None),
            hosted_tailscale: Mutex::new(None),
            manual_origin: Mutex::new(None),
            cloudflared: Mutex::new(None),
            observations: Mutex::new(None),
            owner_session: Arc::new(()),
            desktop_backend_available: AtomicBool::new(false),
        }
    }

    fn mark_started(&self) {
        self.ever_owned.store(true, Ordering::Release);
        self.started.store(true, Ordering::Release);
        let _done = self
            .done
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.ready.notify_all();
    }

    fn started(&self) -> bool {
        self.started.load(Ordering::Acquire)
    }

    fn can_request_stop(&self) -> bool {
        !self.stop_attempted.load(Ordering::Acquire)
    }

    fn begin_stop_write(&self) -> bool {
        // Only reserve at the first possible write. A previous write may
        // have reached the Core despite an ambiguous reply; never repeat it.
        !self.stop_attempted.swap(true, Ordering::AcqRel)
    }

    fn shutdown_confirmed(&self) -> bool {
        self.wait(Duration::ZERO)
            && (!self.ever_owned.load(Ordering::Acquire)
                || self.shutdown_completed.load(Ordering::Acquire))
    }

    fn mark(&self) {
        self.started.store(false, Ordering::Release);
        // Never retain this runtime's in-process owner authority after its
        // hosted lifetime ends. A replacement gets a fresh session marker.
        if let Ok(mut feed) = self.observations.lock() {
            *feed = None;
        }
        if let Ok(mut owner) = self.hosted_zrok.lock() {
            *owner = None;
        }
        if let Ok(mut owner) = self.hosted_tailscale.lock() {
            *owner = None;
        }
        if let Ok(mut origin) = self.manual_origin.lock() {
            *origin = None;
        }
        if let Ok(mut worker) = self.cloudflared.lock() {
            *worker = None;
        }
        let mut done = self
            .done
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *done = true;
        self.ready.notify_all();
    }

    fn wait_started(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut done = self
            .done
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while !*done && !self.started.load(Ordering::Acquire) {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            let (guard, result) = self
                .ready
                .wait_timeout(done, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            done = guard;
            if result.timed_out() && !*done && !self.started.load(Ordering::Acquire) {
                return false;
            }
        }
        true
    }

    fn wait(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut done = self
            .done
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while !*done {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            let (guard, result) = self
                .ready
                .wait_timeout(done, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            done = guard;
            if result.timed_out() && !*done {
                return false;
            }
        }
        true
    }
}

pub(crate) struct CoreHost {
    profile: PathBuf,
    finished: Arc<Finished>,
    thread: Option<JoinHandle<()>>,
}

impl CoreHost {
    pub fn serving(&self) -> bool {
        self.finished.started()
    }

    /// Only reports that the owned runtime admitted the lazy CUA adapter;
    /// this does not start the driver or claim screen/input was tested.
    pub(crate) fn desktop_backend_available(&self) -> bool {
        self.serving()
            && self
                .finished
                .desktop_backend_available
                .load(Ordering::Acquire)
    }

    pub(crate) fn owner_marker(&self) -> Option<Arc<()>> {
        self.serving()
            .then(|| Arc::clone(&self.finished.owner_session))
    }

    pub(crate) fn hosted_zrok_owner(
        &self,
    ) -> Option<(Arc<()>, comgu_core_runtime::HostedZrokOwner)> {
        if !self.serving() {
            return None;
        }
        let owner = self.finished.hosted_zrok.lock().ok()?.as_ref()?.clone();
        if !self.serving() {
            return None;
        }
        Some((Arc::clone(&self.finished.owner_session), owner))
    }

    pub(crate) fn hosted_tailscale_owner(
        &self,
    ) -> Option<(Arc<()>, comgu_core_runtime::HostedTailscaleOwner)> {
        if !self.serving() {
            return None;
        }
        let owner = self
            .finished
            .hosted_tailscale
            .lock()
            .ok()?
            .as_ref()?
            .clone();
        if !self.serving() {
            return None;
        }
        Some((Arc::clone(&self.finished.owner_session), owner))
    }

    pub(crate) fn owner_observations(&self) -> Option<comgu_core_runtime::OwnerObservations> {
        if !self.serving() {
            return None;
        }
        let feed = self.finished.observations.lock().ok()?.as_ref()?.clone();
        self.serving().then_some(feed)
    }

    pub(crate) fn manual_origin_access(&self) -> Option<comgu_core_runtime::SharedOriginAccess> {
        if !self.serving() {
            return None;
        }
        let access = self.finished.manual_origin.lock().ok()?.as_ref()?.clone();
        self.serving().then_some(access)
    }

    pub(crate) fn cloudflared_access(&self) -> Option<comgu_core_runtime::CloudflaredAccess> {
        if !self.serving() {
            return None;
        }
        let access = self.finished.cloudflared.lock().ok()?.as_ref()?.clone();
        self.serving().then_some(access)
    }

    pub fn finished(&self) -> bool {
        self.finished.wait(Duration::ZERO)
    }

    pub fn wait_ready(&self) -> bool {
        self.finished.wait_started(SHUTDOWN_WAIT) && self.serving()
    }

    pub fn stop_and_wait(&self) -> Result<(), String> {
        if !self.serving() {
            return Err("Host no longer active.".into());
        }
        let mut send_error = None;
        if self.finished.can_request_stop()
            && let Err(error) = crate::activity::stop(&self.profile, || {
                self.finished.started() && self.finished.begin_stop_write()
            })
        {
            if self.finished.can_request_stop() {
                return Err(error); // definitely never reached the write boundary
            }
            send_error = Some(error); // ambiguous; reconcile from actual host completion
        }
        if !self.finished.wait(SHUTDOWN_WAIT) {
            return Err(send_error.unwrap_or_else(|| "Core is still stopping.".into()));
        }
        if !self.finished.shutdown_completed.load(Ordering::Acquire) {
            return Err("Core stopped, but clean shutdown could not be confirmed. Check local core.log before restarting.".into());
        }
        Ok(())
    }

    pub(crate) fn spawn(
        profile: PathBuf,
        approval: Option<comgu_core_runtime::CloudflaredStartApproval>,
    ) -> Self {
        let finished = Arc::new(Finished::new());
        let thread_profile = profile.clone();
        let thread_finished = Arc::clone(&finished);
        let thread = thread::Builder::new()
            .name("comgu-core-host".into())
            .spawn(move || {
                if run_profile(&thread_profile, &thread_finished, approval).is_ok() {
                    thread_finished
                        .shutdown_completed
                        .store(true, Ordering::Release);
                }
                thread_finished.mark();
            });
        if thread.is_err() {
            finished.mark();
        }
        Self {
            profile,
            finished,
            thread: thread.ok(),
        }
    }

    /// Ask the in-process Core to stop over the authenticated local-control
    /// socket and wait a bounded time for its reverse-order shutdown. Only a
    /// host that reached the serving state sends the authenticated stop, so a
    /// host that failed to start never stops an externally owned Core.
    pub(crate) fn shutdown(&mut self) -> bool {
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        if !self.finished.wait(Duration::ZERO) && !self.finished.started() {
            // A still-starting host may acquire ownership. Wait for its
            // readiness or terminal refusal; never stop an external owner.
            let _ = self.finished.wait_started(SHUTDOWN_WAIT);
        }
        if !self.finished.wait(Duration::ZERO)
            && self.finished.started()
            && self.finished.can_request_stop()
        {
            // One request to the serving owned Core. Even if the reply is
            // uncertain, wait for the actual completion instead of repeating.
            let _ = crate::activity::stop(&self.profile, || {
                Instant::now() < deadline
                    && self.finished.started()
                    && self.finished.begin_stop_write()
            });
        }
        let finished = self
            .finished
            .wait(deadline.saturating_duration_since(Instant::now()));
        let joined = finished
            && self
                .thread
                .take()
                .is_none_or(|thread| thread.join().is_ok());
        joined && self.finished.shutdown_confirmed()
    }
}

fn run_profile(
    profile: &Path,
    finished: &Finished,
    approval: Option<comgu_core_runtime::CloudflaredStartApproval>,
) -> Result<(), ()> {
    let admitted = admit_profile(profile).map_err(|_| ())?;
    let lease = ProfileLease::try_acquire(admitted.path()).map_err(|_| ())?;
    let settings = Settings::load(admitted.path()).map_err(|_| ())?;
    state_admitted(&lease, admitted.path())?;
    let mut config = CoreRuntimeConfig::new(admitted.path())
        .with_settings(settings)
        .with_capabilities(comgu_core_runtime::desktop_capabilities())
        .with_cloudflared_start_approval(approval);
    if let Some(backend) = comgu_core_runtime::cua_desktop_backend() {
        config = config.with_desktop_backend(backend);
        finished
            .desktop_backend_available
            .store(true, Ordering::Release);
    }
    let runtime = CoreRuntime::start(config, lease).map_err(|_| ())?;
    finished.ever_owned.store(true, Ordering::Release);
    let Ok(listener) = bind_private_socket(admitted.path()) else {
        // The runtime held ownership even though control never listened.
        // Its shutdown must still be confirmed before an app can exit cleanly.
        if runtime.shutdown().completed() {
            finished.shutdown_completed.store(true, Ordering::Release);
        }
        return Err(());
    };
    if let Ok(mut owner) = finished.hosted_zrok.lock() {
        *owner = runtime.hosted_zrok_owner();
    }
    if let Ok(mut owner) = finished.hosted_tailscale.lock() {
        *owner = runtime.hosted_tailscale_owner();
    }
    if let Ok(mut feed) = finished.observations.lock() {
        *feed = Some(runtime.log().observations().clone());
    }
    if let Ok(mut origin) = finished.manual_origin.lock() {
        *origin = runtime.manual_origin_access();
    }
    if let Ok(mut worker) = finished.cloudflared.lock() {
        *worker = runtime.cloudflared_access();
    }
    finished.mark_started();
    let served = runtime.serve_control_unix(&listener);
    drop(listener);
    let socket_removed = remove_own_socket(admitted.path()).is_ok();
    let report = runtime.shutdown();
    if served && socket_removed && report.completed() {
        Ok(())
    } else {
        Err(())
    }
}

fn state_admitted(lease: &ProfileLease, profile: &Path) -> Result<(), ()> {
    match lease.open_existing_native_state() {
        Ok(Some(_)) => Ok(()),
        Ok(None) => {
            create_fresh_profile_state(profile).map_err(|_| ())?;
            match lease.open_existing_native_state() {
                Ok(Some(_)) => Ok(()),
                _ => Err(()),
            }
        }
        Err(_) => Err(()),
    }
}

fn bind_private_socket(profile: &Path) -> Result<UnixListener, ()> {
    let owner = effective_uid().ok_or(())?;
    let path = profile.join(SOCKET_NAME);
    match fs::symlink_metadata(&path) {
        Ok(_) => return Err(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(()),
    }
    let listener = UnixListener::bind(&path).map_err(|_| ())?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(|_| ())?;
    let stat = fs::symlink_metadata(&path).map_err(|_| ())?;
    if !stat.file_type().is_socket()
        || stat.uid() != owner
        || stat.mode() & 0o7777 != 0o600
        || stat.nlink() != 1
    {
        let _ = fs::remove_file(&path);
        return Err(());
    }
    listener.set_nonblocking(true).map_err(|_| ())?;
    Ok(listener)
}

fn remove_own_socket(profile: &Path) -> Result<(), ()> {
    let owner = effective_uid().ok_or(())?;
    let path = profile.join(SOCKET_NAME);
    let stat = fs::symlink_metadata(&path).map_err(|_| ())?;
    if !stat.file_type().is_socket()
        || stat.uid() != owner
        || stat.mode() & 0o7777 != 0o600
        || stat.nlink() != 1
    {
        return Err(());
    }
    fs::remove_file(&path).map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use comgu_local_control::status_client::{
        StatusReply, decode_status_reply, write_status_request,
    };
    use comgu_local_control::transport;
    use std::io::{Read, Write};
    use std::os::unix::fs::DirBuilderExt;
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;
    use std::time::Instant;

    const TOKEN_NAME: &str = "control.token";
    const ROUTES_NAME: &str = "mcp-routes.json";
    const JOB_STORE_NAME: &str = "v5-jobs.sqlite3";
    const LOG_NAME: &str = "core.log";
    const STATE_NAME: &str = "native-state-v5";
    const IO_TIMEOUT: Duration = Duration::from_secs(2);
    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const WRONG: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let base = std::env::temp_dir().join(format!(
                "comgu5-desktop-host-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().mode(0o700).create(&base).unwrap();
            let base = base.canonicalize().unwrap();
            let profile = base.join("comgu5");
            fs::DirBuilder::new().mode(0o700).create(&profile).unwrap();
            Self(profile)
        }

        fn with_existing_state() -> Self {
            let scratch = Self::new();
            fs::DirBuilder::new()
                .mode(0o700)
                .create(scratch.0.join(STATE_NAME))
                .unwrap();
            scratch
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    fn write_token(profile: &Path, contents: &str, mode: u32) {
        let path = profile.join(TOKEN_NAME);
        fs::write(&path, contents).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn exchange(profile: &Path, frame: &[u8]) -> Vec<u8> {
        let mut stream = UnixStream::connect(profile.join(SOCKET_NAME)).unwrap();
        stream.set_read_timeout(Some(IO_TIMEOUT)).unwrap();
        stream.write_all(frame).unwrap();
        let mut reply = Vec::new();
        stream.take(257).read_to_end(&mut reply).unwrap();
        reply
    }

    fn shutdown_frame() -> Vec<u8> {
        format!("{{\"token\":\"{TOKEN}\",\"method\":\"shutdown\"}}\n").into_bytes()
    }

    fn wait_for_host(host: &CoreHost) {
        // bind(2) creates the socket path before listen(2) accepts connections.
        // Wait for this owner's post-listen signal, including on restarts.
        assert!(host.wait_ready(), "owned Core did not start serving");
    }

    #[test]
    fn socket_binding_refuses_existing_paths_and_removes_only_its_own_socket() {
        let scratch = Scratch::new();
        let listener = bind_private_socket(&scratch.0).unwrap();
        let stat = fs::symlink_metadata(scratch.0.join(SOCKET_NAME)).unwrap();
        assert!(stat.file_type().is_socket());
        assert_eq!(stat.mode() & 0o7777, 0o600);
        assert!(bind_private_socket(&scratch.0).is_err());
        drop(listener);
        remove_own_socket(&scratch.0).unwrap();
        assert!(!scratch.0.join(SOCKET_NAME).exists());
        fs::write(scratch.0.join(SOCKET_NAME), b"not a socket").unwrap();
        assert!(bind_private_socket(&scratch.0).is_err());
        assert!(remove_own_socket(&scratch.0).is_err());
    }

    #[test]
    fn missing_state_bootstraps_fresh_profile_state_and_serves() {
        let scratch = Scratch::new();
        let profile = scratch.0.clone();
        let mut host = CoreHost::spawn(profile, None);
        wait_for_host(&host);
        let token = fs::read_to_string(scratch.0.join(TOKEN_NAME)).unwrap();
        let shutdown = format!(
            "{{\"token\":\"{}\",\"method\":\"shutdown\"}}\n",
            token.trim()
        );
        assert_eq!(
            decode_status_reply(&exchange(&scratch.0, shutdown.as_bytes())),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert!(host.shutdown());
        let state = fs::symlink_metadata(scratch.0.join(STATE_NAME)).unwrap();
        assert!(state.is_dir());
        assert_eq!(state.permissions().mode() & 0o7777, 0o700);
        let settings = fs::symlink_metadata(scratch.0.join("settings.json")).unwrap();
        assert!(settings.is_file());
        assert_eq!(settings.permissions().mode() & 0o7777, 0o600);
        assert_eq!(Settings::load(&scratch.0), Ok(Settings::default()));
        assert!(scratch.0.join(TOKEN_NAME).exists());
        assert!(scratch.0.join(ROUTES_NAME).exists());
        assert!(scratch.0.join(JOB_STORE_NAME).exists());
        assert!(scratch.0.join(LOG_NAME).exists());
        assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
    }

    #[test]
    fn unsafe_existing_state_refuses_without_creating_or_replacing() {
        let scratch = Scratch::new();
        let other = scratch.0.parent().unwrap().join("other");
        fs::DirBuilder::new().mode(0o700).create(&other).unwrap();
        std::os::unix::fs::symlink(&other, scratch.0.join(STATE_NAME)).unwrap();
        assert!(run_profile(&scratch.0, &Finished::new(), None).is_err());
        assert!(
            fs::symlink_metadata(scratch.0.join(STATE_NAME))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(!scratch.0.join(TOKEN_NAME).exists());
        assert!(!scratch.0.join(ROUTES_NAME).exists());
        assert!(!scratch.0.join(JOB_STORE_NAME).exists());
        assert!(!scratch.0.join(LOG_NAME).exists());
        assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
    }

    #[test]
    fn invalid_settings_on_fresh_profile_refuse_without_creating_state() {
        let scratch = Scratch::new();
        fs::write(
            scratch.0.join("settings.json"),
            b"{\"version\":1,\"extra\":true}",
        )
        .unwrap();
        assert!(run_profile(&scratch.0, &Finished::new(), None).is_err());
        assert!(!scratch.0.join(STATE_NAME).exists());
        assert!(!scratch.0.join(TOKEN_NAME).exists());
        assert!(!scratch.0.join(ROUTES_NAME).exists());
        assert!(!scratch.0.join(JOB_STORE_NAME).exists());
        assert!(!scratch.0.join(LOG_NAME).exists());
        assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
    }

    #[test]
    fn close_does_not_repeat_a_previously_attempted_stop() {
        let finished = Finished::new();
        // Looking for a usable transport is not a write attempt.
        assert!(finished.can_request_stop());
        assert!(finished.can_request_stop());
        assert!(finished.begin_stop_write());
        assert!(!finished.can_request_stop());
        assert!(!finished.begin_stop_write());
    }

    #[test]
    fn finished_without_cleanup_confirmation_is_not_successful_shutdown() {
        let unowned = Finished::new();
        assert!(!unowned.shutdown_confirmed());
        unowned.mark();
        assert!(unowned.shutdown_confirmed());
        let finished = Finished::new();
        finished.mark_started();
        assert!(!finished.shutdown_confirmed());
        finished.mark();
        assert!(!finished.shutdown_confirmed());
        let confirmed = Finished::new();
        confirmed.mark_started();
        confirmed.shutdown_completed.store(true, Ordering::Release);
        confirmed.mark();
        assert!(confirmed.shutdown_confirmed());
    }

    #[test]
    fn wait_started_wakes_on_start_or_finish_and_is_bounded() {
        let finished = Arc::new(Finished::new());
        assert!(!finished.wait_started(Duration::from_millis(10)));
        let waiter = Arc::clone(&finished);
        let handle = thread::spawn(move || waiter.wait_started(Duration::from_secs(5)));
        finished.mark_started();
        assert!(handle.join().expect("join"));
        let finished = Finished::new();
        finished.mark();
        assert!(finished.wait_started(Duration::from_millis(10)));
    }

    #[test]
    fn lifecycle_serializes_start_stop_restart_and_refuses_client_control() {
        let scratch = Scratch::with_existing_state();
        write_token(&scratch.0, &format!("{TOKEN}\n"), 0o600);
        let path = scratch.0.clone();
        let owner = crate::lifecycle::Lifecycle::new(true, move |approval| {
            CoreHost::spawn(path.clone(), approval)
        });
        let client = crate::lifecycle::Lifecycle::new(false, |_| panic!("client launched a host"));
        owner.change(false, true).unwrap();
        assert_eq!(owner.controls(), (true, false));
        assert!(owner.change(false, true).is_err());
        assert!(client.change(true, false).is_err());
        assert!(client.change(false, true).is_err());
        assert!(client.close());
        assert!(ProfileLease::try_acquire(&scratch.0).is_err());
        owner.change(true, true).unwrap();
        assert_eq!(owner.controls(), (true, false));
        owner.change(true, false).unwrap();
        assert_eq!(owner.controls(), (false, true));
        assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
    }

    #[test]
    fn shutdown_after_a_failed_start_does_not_stop_a_later_core() {
        let scratch = Scratch::with_existing_state();
        write_token(&scratch.0, &format!("{TOKEN}\n"), 0o600);
        fs::write(
            scratch.0.join("settings.json"),
            b"{\"version\":1,\"extra\":true}",
        )
        .unwrap();
        let mut failed = CoreHost::spawn(scratch.0.clone(), None);
        assert!(
            failed.finished.wait(Duration::from_secs(10)),
            "failed host did not finish"
        );
        fs::remove_file(scratch.0.join("settings.json")).unwrap();
        let mut host = CoreHost::spawn(scratch.0.clone(), None);
        wait_for_host(&host);
        assert!(failed.shutdown());
        let mut status = Vec::new();
        write_status_request(TOKEN, &mut status).unwrap();
        assert_eq!(
            decode_status_reply(&exchange(&scratch.0, &status)),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert!(host.shutdown());
        assert!(!scratch.0.join(SOCKET_NAME).exists());
        assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
    }

    #[test]
    fn shutdown_does_not_stop_an_externally_owned_core() {
        let scratch = Scratch::with_existing_state();
        write_token(&scratch.0, &format!("{TOKEN}\n"), 0o600);
        let mut host = CoreHost::spawn(scratch.0.clone(), None);
        wait_for_host(&host);
        let mut second = CoreHost::spawn(scratch.0.clone(), None);
        assert!(second.shutdown());
        let mut status = Vec::new();
        write_status_request(TOKEN, &mut status).unwrap();
        assert_eq!(
            decode_status_reply(&exchange(&scratch.0, &status)),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert!(host.shutdown());
        assert!(!scratch.0.join(SOCKET_NAME).exists());
        assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
    }

    #[test]
    fn host_serves_the_real_runtime_and_stops_bounded() {
        let scratch = Scratch::with_existing_state();
        write_token(&scratch.0, &format!("{TOKEN}\n"), 0o600);
        let mut host = CoreHost::spawn(scratch.0.clone(), None);
        wait_for_host(&host);

        let mut status = Vec::new();
        write_status_request(TOKEN, &mut status).unwrap();
        assert_eq!(
            decode_status_reply(&exchange(&scratch.0, &status)),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        let wrong = format!("{{\"token\":\"{WRONG}\",\"method\":\"status\"}}\n");
        assert_eq!(
            decode_status_reply(&exchange(&scratch.0, wrong.as_bytes())),
            Ok(StatusReply::Refused)
        );
        let list = transport::request_activity_list(&scratch.0, TOKEN).unwrap();
        assert!(list.running.is_empty());
        assert!(list.history.is_empty());
        assert!(ProfileLease::try_acquire(&scratch.0).is_err());

        assert!(host.shutdown());
        assert!(!scratch.0.join(SOCKET_NAME).exists());
        assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
        let routes = fs::symlink_metadata(scratch.0.join(ROUTES_NAME)).unwrap();
        assert_eq!(routes.permissions().mode() & 0o7777, 0o600);
        let log = fs::read_to_string(scratch.0.join(LOG_NAME)).unwrap();
        assert!(log.contains("core_started"), "{log}");
        assert!(log.contains("core_stopped"), "{log}");
        assert!(!log.contains(TOKEN), "log leaked the control token");
        assert!(scratch.0.join(JOB_STORE_NAME).exists());
    }

    #[test]
    fn closing_a_completed_host_does_not_stop_a_successor_owner() {
        let scratch = Scratch::with_existing_state();
        write_token(&scratch.0, &format!("{TOKEN}\n"), 0o600);
        let mut prior = CoreHost::spawn(scratch.0.clone(), None);
        wait_for_host(&prior);
        prior.stop_and_wait().unwrap();
        assert!(prior.finished());
        let mut successor = CoreHost::spawn(scratch.0.clone(), None);
        wait_for_host(&successor);
        assert!(prior.shutdown());
        let mut status = Vec::new();
        write_status_request(TOKEN, &mut status).unwrap();
        assert_eq!(
            decode_status_reply(&exchange(&scratch.0, &status)),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert!(successor.shutdown());
        assert!(!scratch.0.join(SOCKET_NAME).exists());
        assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
    }

    #[test]
    fn shutdown_without_a_running_core_is_bounded() {
        let scratch = Scratch::with_existing_state();
        write_token(&scratch.0, &format!("{TOKEN}\n"), 0o600);
        let mut host = CoreHost::spawn(scratch.0.clone(), None);
        wait_for_host(&host);
        assert_eq!(
            decode_status_reply(&exchange(&scratch.0, &shutdown_frame())),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while ProfileLease::try_acquire(&scratch.0).is_err() {
            assert!(Instant::now() < deadline, "lease was not released");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(host.shutdown());
        assert!(!scratch.0.join(SOCKET_NAME).exists());
    }
}
