//! In-process Core host for the single-app Linux desktop.
//!
//! Runs the same lifecycle as the `comgu5-core` entry on a background thread:
//! admit the explicit v5-only profile, acquire the single-instance profile
//! lease, load the bounded settings, admit existing `native-state-v5` state or
//! bootstrap fresh state for a new user, start the in-process Core runtime,
//! bind the private mode-0600
//! control socket and serve the authenticated local-control loop until an
//! authenticated `shutdown` stops it. The Tauri commands keep talking to the
//! same socket and wire contract.

use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, Settings};
use comgu_linux_location::{admit_profile, create_fresh_profile_state, effective_uid};
use comgu_profile::ProfileLease;
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const SOCKET_NAME: &str = "control.sock";
const SHUTDOWN_WAIT: Duration = Duration::from_secs(5);
const UNSERVED_WAIT: Duration = Duration::from_millis(500);

pub(crate) struct CoreHost {
    profile: PathBuf,
    acquired: Arc<AtomicBool>,
    finished: Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

impl CoreHost {
    pub(crate) fn spawn(profile: PathBuf) -> Self {
        let (sender, finished) = mpsc::channel();
        let acquired = Arc::new(AtomicBool::new(false));
        let thread_profile = profile.clone();
        let thread_acquired = Arc::clone(&acquired);
        let thread = thread::Builder::new()
            .name("comgu-core-host".into())
            .spawn(move || {
                let _ = run_profile(&thread_profile, &thread_acquired);
                let _ = sender.send(());
            });
        Self {
            profile,
            acquired,
            finished,
            thread: thread.ok(),
        }
    }

    /// Ask the in-process Core to stop over the authenticated local-control
    /// socket and wait a bounded time for its reverse-order shutdown. Only a
    /// host that acquired the profile lease sends the authenticated stop, so a
    /// host that failed to start never stops an externally owned Core.
    pub(crate) fn shutdown(mut self) {
        let requested =
            self.acquired.load(Ordering::Acquire) && crate::activity::stop(&self.profile).is_ok();
        let wait = if requested {
            SHUTDOWN_WAIT
        } else {
            UNSERVED_WAIT
        };
        if self.finished.recv_timeout(wait).is_ok()
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

fn run_profile(profile: &Path, acquired: &AtomicBool) -> Result<(), ()> {
    let admitted = admit_profile(profile).map_err(|_| ())?;
    let lease = ProfileLease::try_acquire(admitted.path()).map_err(|_| ())?;
    acquired.store(true, Ordering::Release);
    let settings = Settings::load(admitted.path()).map_err(|_| ())?;
    state_admitted(&lease, admitted.path())?;
    let mut config = CoreRuntimeConfig::new(admitted.path())
        .with_settings(settings)
        .with_capabilities(comgu_core_runtime::desktop_capabilities());
    if let Some(backend) = comgu_core_runtime::cua_desktop_backend() {
        config = config.with_desktop_backend(backend);
    }
    let runtime = CoreRuntime::start(config, lease).map_err(|_| ())?;
    let Ok(listener) = bind_private_socket(admitted.path()) else {
        let _ = runtime.shutdown();
        return Err(());
    };
    let served = runtime.serve_control_unix(&listener);
    drop(listener);
    let _ = remove_own_socket(admitted.path());
    let report = runtime.shutdown();
    if served && report.completed() {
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

    fn wait_for_socket(profile: &Path) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !profile.join(SOCKET_NAME).exists() {
            assert!(Instant::now() < deadline, "control socket did not appear");
            thread::sleep(Duration::from_millis(10));
        }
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
        let host = CoreHost::spawn(profile);
        wait_for_socket(&scratch.0);
        let token = fs::read_to_string(scratch.0.join(TOKEN_NAME)).unwrap();
        let shutdown = format!(
            "{{\"token\":\"{}\",\"method\":\"shutdown\"}}\n",
            token.trim()
        );
        assert_eq!(
            decode_status_reply(&exchange(&scratch.0, shutdown.as_bytes())),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        host.shutdown();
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
        assert!(run_profile(&scratch.0, &AtomicBool::new(false)).is_err());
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
        assert!(run_profile(&scratch.0, &AtomicBool::new(false)).is_err());
        assert!(!scratch.0.join(STATE_NAME).exists());
        assert!(!scratch.0.join(TOKEN_NAME).exists());
        assert!(!scratch.0.join(ROUTES_NAME).exists());
        assert!(!scratch.0.join(JOB_STORE_NAME).exists());
        assert!(!scratch.0.join(LOG_NAME).exists());
        assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
    }

    #[test]
    fn shutdown_does_not_stop_an_externally_owned_core() {
        let scratch = Scratch::with_existing_state();
        write_token(&scratch.0, &format!("{TOKEN}\n"), 0o600);
        let host = CoreHost::spawn(scratch.0.clone());
        wait_for_socket(&scratch.0);
        let second = CoreHost::spawn(scratch.0.clone());
        second.shutdown();
        let mut status = Vec::new();
        write_status_request(TOKEN, &mut status).unwrap();
        assert_eq!(
            decode_status_reply(&exchange(&scratch.0, &status)),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        host.shutdown();
        assert!(!scratch.0.join(SOCKET_NAME).exists());
        assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
    }

    #[test]
    fn host_serves_the_real_runtime_and_stops_bounded() {
        let scratch = Scratch::with_existing_state();
        write_token(&scratch.0, &format!("{TOKEN}\n"), 0o600);
        let host = CoreHost::spawn(scratch.0.clone());
        wait_for_socket(&scratch.0);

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

        host.shutdown();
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
    fn shutdown_without_a_running_core_is_bounded() {
        let scratch = Scratch::with_existing_state();
        write_token(&scratch.0, &format!("{TOKEN}\n"), 0o600);
        let host = CoreHost::spawn(scratch.0.clone());
        wait_for_socket(&scratch.0);
        assert_eq!(
            decode_status_reply(&exchange(&scratch.0, &shutdown_frame())),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while ProfileLease::try_acquire(&scratch.0).is_err() {
            assert!(Instant::now() < deadline, "lease was not released");
            thread::sleep(Duration::from_millis(10));
        }
        host.shutdown();
        assert!(!scratch.0.join(SOCKET_NAME).exists());
    }
}
