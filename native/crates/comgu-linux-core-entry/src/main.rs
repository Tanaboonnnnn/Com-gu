#![forbid(unsafe_code)]

use std::process::ExitCode;

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
fn main() -> ExitCode {
    ExitCode::FAILURE
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn main() -> ExitCode {
    linux::run()
}

#[cfg(any(all(target_os = "linux", target_arch = "x86_64"), test))]
fn parse_args(args: &[std::ffi::OsString]) -> Result<std::path::PathBuf, ()> {
    use std::ffi::OsStr;
    use std::path::PathBuf;
    if args.len() != 2 || args[0] != OsStr::new("--profile") {
        return Err(());
    }
    let path = PathBuf::from(&args[1]);
    if path.as_os_str().is_empty() {
        return Err(());
    }
    Ok(path)
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod linux {
    use super::parse_args;
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, Settings};
    use comgu_linux_location::{
        admit_profile_or_create, create_fresh_profile_state, effective_uid,
    };
    use comgu_profile::ProfileLease;
    use std::ffi::OsString;
    use std::fs;
    use std::io::Write;
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::UnixListener;
    use std::path::Path;
    use std::process::ExitCode;

    const SOCKET_NAME: &str = "control.sock";

    pub(super) fn run() -> ExitCode {
        let args: Vec<OsString> = std::env::args_os().skip(1).collect();
        run_args(&args)
    }

    fn run_args(args: &[OsString]) -> ExitCode {
        let Ok(profile) = parse_args(args) else {
            return ExitCode::from(2);
        };
        run_profile(&profile)
    }

    fn run_profile(profile: &Path) -> ExitCode {
        let Ok(admitted) = admit_profile_or_create(profile) else {
            return ExitCode::from(78);
        };
        let Ok(lease) = ProfileLease::try_acquire(admitted.path()) else {
            return ExitCode::from(78);
        };
        let settings = match Settings::load(admitted.path()) {
            Ok(settings) => settings,
            Err(_) => return ExitCode::from(78),
        };
        let state = match state_admitted(&lease, admitted.path()) {
            Ok(state) => state,
            Err(()) => return ExitCode::from(78),
        };
        let mut config = CoreRuntimeConfig::new(admitted.path())
            .with_settings(settings)
            .with_capabilities(comgu_core_runtime::desktop_capabilities());
        if let Some(backend) = comgu_core_runtime::cua_desktop_backend() {
            config = config.with_desktop_backend(backend);
        }
        let runtime = match CoreRuntime::start(config, lease) {
            Ok(runtime) => runtime,
            Err(_) => return ExitCode::from(78),
        };
        let Ok(listener) = bind_private_socket(admitted.path()) else {
            runtime.shutdown();
            return ExitCode::from(78);
        };
        announce(&format!(
            "COMGU5_CORE_READY profile=admitted state={} lease=held",
            state.as_str()
        ));
        let served = runtime.serve_control_unix(&listener);
        drop(listener);
        let _ = remove_own_socket(admitted.path());
        let report = runtime.shutdown();
        if served && report.completed() {
            announce("COMGU5_CORE_STOPPED lease=released");
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }

    #[derive(Clone, Copy)]
    enum StateAdmission {
        Existing,
        Fresh,
    }

    impl StateAdmission {
        fn as_str(self) -> &'static str {
            match self {
                Self::Existing => "existing",
                Self::Fresh => "fresh",
            }
        }
    }

    fn state_admitted(lease: &ProfileLease, profile: &Path) -> Result<StateAdmission, ()> {
        match lease.open_existing_native_state() {
            Ok(Some(_)) => Ok(StateAdmission::Existing),
            Ok(None) => {
                create_fresh_profile_state(profile).map_err(|_| ())?;
                match lease.open_existing_native_state() {
                    Ok(Some(_)) => Ok(StateAdmission::Fresh),
                    _ => Err(()),
                }
            }
            Err(_) => Err(()),
        }
    }

    fn announce(line: &str) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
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
        use comgu_core_runtime::RuntimeError;
        use comgu_local_control::status_client::{
            StatusReply, decode_status_reply, write_status_request,
        };
        use comgu_local_control::transport;
        use std::io::Read;
        use std::os::unix::fs::{DirBuilderExt, symlink};
        use std::os::unix::net::UnixStream;
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::thread;
        use std::time::{Duration, Instant};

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
                    "comgu5-core-test-{}-{}",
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
        fn invalid_arguments_exit_with_usage_code() {
            assert_eq!(run_args(&[]), ExitCode::from(2));
            assert_eq!(run_args(&[OsString::from("--profile")]), ExitCode::from(2));
            assert_eq!(
                run_args(&[OsString::from("--profile"), OsString::from("")]),
                ExitCode::from(2)
            );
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
            let server = thread::spawn(move || run_profile(&profile));
            wait_for_socket(&scratch.0);
            let token = fs::read_to_string(scratch.0.join(TOKEN_NAME)).unwrap();
            let token = token.trim();
            let mut status = Vec::new();
            write_status_request(token, &mut status).unwrap();
            assert_eq!(
                decode_status_reply(&exchange(&scratch.0, &status)),
                Ok(StatusReply::LeaseHeldStorageNotOpened)
            );
            let shutdown = format!("{{\"token\":\"{token}\",\"method\":\"shutdown\"}}\n");
            assert_eq!(
                decode_status_reply(&exchange(&scratch.0, shutdown.as_bytes())),
                Ok(StatusReply::LeaseHeldStorageNotOpened)
            );
            assert_eq!(server.join().unwrap(), ExitCode::SUCCESS);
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
        fn missing_profile_directory_is_created_privately_and_bootstrapped() {
            let scratch = Scratch::new();
            let profile = scratch.0.parent().unwrap().join("fresh").join("comgu5");
            let server_profile = profile.clone();
            let server = thread::spawn(move || run_profile(&server_profile));
            wait_for_socket(&profile);
            let token = fs::read_to_string(profile.join(TOKEN_NAME)).unwrap();
            let shutdown = format!(
                "{{\"token\":\"{}\",\"method\":\"shutdown\"}}\n",
                token.trim()
            );
            assert_eq!(
                decode_status_reply(&exchange(&profile, shutdown.as_bytes())),
                Ok(StatusReply::LeaseHeldStorageNotOpened)
            );
            assert_eq!(server.join().unwrap(), ExitCode::SUCCESS);
            let meta = fs::symlink_metadata(&profile).unwrap();
            assert!(meta.is_dir());
            assert_eq!(meta.permissions().mode() & 0o7777, 0o700);
            assert!(profile.join(STATE_NAME).is_dir());
            assert_eq!(Settings::load(&profile), Ok(Settings::default()));
        }

        #[test]
        fn existing_valid_settings_are_preserved_on_fresh_bootstrap() {
            let scratch = Scratch::new();
            let root = scratch.0.parent().unwrap().join("project");
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            let root = fs::canonicalize(&root).unwrap();
            let settings = format!(
                "{{\"version\":1,\"approved_roots\":[{{\"alias\":\"project\",\"path\":\"{}\"}}],\"connections\":{{\"gemini_gateway\":false,\"tailscale\":false,\"zrok2\":false,\"openai_tunnel\":false}},\"read_only\":false}}",
                root.to_string_lossy()
            );
            fs::write(scratch.0.join("settings.json"), &settings).unwrap();
            let profile = scratch.0.clone();
            let server = thread::spawn(move || run_profile(&profile));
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
            assert_eq!(server.join().unwrap(), ExitCode::SUCCESS);
            assert_eq!(
                fs::read_to_string(scratch.0.join("settings.json")).unwrap(),
                settings
            );
            assert!(scratch.0.join(STATE_NAME).is_dir());
        }

        #[test]
        fn unsafe_existing_state_refuses_without_creating_or_replacing() {
            let scratch = Scratch::new();
            let other = scratch.0.parent().unwrap().join("other");
            fs::DirBuilder::new().mode(0o700).create(&other).unwrap();
            symlink(&other, scratch.0.join(STATE_NAME)).unwrap();
            assert_eq!(run_profile(&scratch.0), ExitCode::from(78));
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
            fs::remove_file(scratch.0.join(STATE_NAME)).unwrap();
            fs::write(scratch.0.join(STATE_NAME), b"not a directory").unwrap();
            assert_eq!(run_profile(&scratch.0), ExitCode::from(78));
            assert_eq!(
                fs::read(scratch.0.join(STATE_NAME)).unwrap(),
                b"not a directory"
            );
            assert!(!scratch.0.join(TOKEN_NAME).exists());
            fs::remove_file(scratch.0.join(STATE_NAME)).unwrap();
            fs::DirBuilder::new()
                .mode(0o700)
                .create(scratch.0.join(STATE_NAME))
                .unwrap();
            fs::set_permissions(
                scratch.0.join(STATE_NAME),
                fs::Permissions::from_mode(0o750),
            )
            .unwrap();
            assert_eq!(run_profile(&scratch.0), ExitCode::from(78));
            assert_eq!(
                fs::symlink_metadata(scratch.0.join(STATE_NAME))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o7777,
                0o750
            );
            assert!(!scratch.0.join(TOKEN_NAME).exists());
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
            assert_eq!(run_profile(&scratch.0), ExitCode::from(78));
            assert!(!scratch.0.join(STATE_NAME).exists());
            assert!(!scratch.0.join(TOKEN_NAME).exists());
            assert!(!scratch.0.join(ROUTES_NAME).exists());
            assert!(!scratch.0.join(JOB_STORE_NAME).exists());
            assert!(!scratch.0.join(LOG_NAME).exists());
            assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
        }

        #[test]
        fn profile_admission_refuses_legacy_unsafe_and_relative_locations() {
            let scratch = Scratch::with_existing_state();
            let other = scratch.0.parent().unwrap().join("other");
            fs::DirBuilder::new().mode(0o700).create(&other).unwrap();
            assert_eq!(run_profile(&other), ExitCode::from(78));
            assert_eq!(
                run_profile(Path::new("relative/comgu5")),
                ExitCode::from(78)
            );
            fs::set_permissions(&scratch.0, fs::Permissions::from_mode(0o750)).unwrap();
            assert_eq!(run_profile(&scratch.0), ExitCode::from(78));
            fs::set_permissions(&scratch.0, fs::Permissions::from_mode(0o700)).unwrap();
            let legacy = scratch.0.parent().unwrap().join("comgu");
            fs::DirBuilder::new().mode(0o700).create(&legacy).unwrap();
            assert_eq!(run_profile(&legacy), ExitCode::from(78));
        }

        #[test]
        fn busy_lease_and_existing_socket_path_refuse_without_disturbing_state() {
            let scratch = Scratch::with_existing_state();
            write_token(&scratch.0, &format!("{TOKEN}\n"), 0o600);
            let lease = ProfileLease::try_acquire(&scratch.0).unwrap();
            assert_eq!(run_profile(&scratch.0), ExitCode::from(78));
            drop(lease);

            fs::write(scratch.0.join(SOCKET_NAME), b"not a socket").unwrap();
            assert_eq!(run_profile(&scratch.0), ExitCode::from(78));
            assert_eq!(
                fs::read(scratch.0.join(SOCKET_NAME)).unwrap(),
                b"not a socket"
            );
            assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
        }

        #[test]
        fn runtime_creates_a_missing_private_token_and_refuses_an_unsafe_one() {
            let scratch = Scratch::with_existing_state();
            let lease = ProfileLease::try_acquire(&scratch.0).unwrap();
            let runtime = CoreRuntime::start(CoreRuntimeConfig::new(&scratch.0), lease).unwrap();
            assert!(runtime.control_token_valid());
            let meta = fs::symlink_metadata(scratch.0.join(TOKEN_NAME)).unwrap();
            assert_eq!(meta.permissions().mode() & 0o7777, 0o600);
            assert!(runtime.shutdown().completed());

            fs::set_permissions(
                scratch.0.join(TOKEN_NAME),
                fs::Permissions::from_mode(0o644),
            )
            .unwrap();
            let lease = ProfileLease::try_acquire(&scratch.0).unwrap();
            assert_eq!(
                CoreRuntime::start(CoreRuntimeConfig::new(&scratch.0), lease).err(),
                Some(RuntimeError::ControlToken)
            );
            assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
        }

        #[test]
        fn run_profile_serves_the_real_runtime_and_stops_bounded() {
            let scratch = Scratch::with_existing_state();
            write_token(&scratch.0, &format!("{TOKEN}\n"), 0o600);
            let profile = scratch.0.clone();
            let server = thread::spawn(move || run_profile(&profile));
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
            let connect = format!("{{\"token\":\"{TOKEN}\",\"method\":\"connect\"}}\n");
            assert_eq!(
                decode_status_reply(&exchange(&scratch.0, connect.as_bytes())),
                Ok(StatusReply::Refused)
            );
            let list = transport::request_activity_list(&scratch.0, TOKEN).unwrap();
            assert!(list.running.is_empty());
            assert!(list.history.is_empty());
            assert!(ProfileLease::try_acquire(&scratch.0).is_err());

            assert_eq!(
                decode_status_reply(&exchange(&scratch.0, &shutdown_frame())),
                Ok(StatusReply::LeaseHeldStorageNotOpened)
            );
            assert_eq!(server.join().unwrap(), ExitCode::SUCCESS);
            assert!(!scratch.0.join(SOCKET_NAME).exists());
            assert!(ProfileLease::try_acquire(&scratch.0).is_ok());

            let routes = fs::symlink_metadata(scratch.0.join(ROUTES_NAME)).unwrap();
            assert_eq!(routes.permissions().mode() & 0o7777, 0o600);
            let log = fs::read_to_string(scratch.0.join(LOG_NAME)).unwrap();
            assert!(log.contains("core_started"), "{log}");
            assert!(log.contains("core_stopped"), "{log}");
            assert!(!log.contains(TOKEN), "log leaked the control token");
            assert!(scratch.0.join(JOB_STORE_NAME).exists());

            let profile = scratch.0.clone();
            let server = thread::spawn(move || run_profile(&profile));
            wait_for_socket(&scratch.0);
            assert_eq!(
                decode_status_reply(&exchange(&scratch.0, &shutdown_frame())),
                Ok(StatusReply::LeaseHeldStorageNotOpened)
            );
            assert_eq!(server.join().unwrap(), ExitCode::SUCCESS);
            assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
            let log = fs::read_to_string(scratch.0.join(LOG_NAME)).unwrap();
            assert_eq!(log.matches("core_started").count(), 2, "{log}");
        }

        #[test]
        fn invalid_settings_refuse_startup_without_creating_state() {
            let scratch = Scratch::with_existing_state();
            fs::write(
                scratch.0.join("settings.json"),
                b"{\"version\":1,\"extra\":true}",
            )
            .unwrap();
            assert_eq!(run_profile(&scratch.0), ExitCode::from(78));
            assert!(!scratch.0.join(TOKEN_NAME).exists());
            assert!(!scratch.0.join(ROUTES_NAME).exists());
            assert!(!scratch.0.join(JOB_STORE_NAME).exists());
            assert!(!scratch.0.join(LOG_NAME).exists());
            assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
        }

        #[test]
        fn settings_roots_are_loaded_and_reported() {
            use comgu_local_control::transport::request_settings_summary;
            let scratch = Scratch::with_existing_state();
            write_token(&scratch.0, &format!("{TOKEN}\n"), 0o600);
            let root = scratch.0.parent().unwrap().join("project");
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            fs::write(root.join("a.txt"), b"alpha\n").unwrap();
            let root = fs::canonicalize(&root).unwrap();
            let settings = format!(
                "{{\"version\":1,\"approved_roots\":[{{\"alias\":\"project\",\"path\":\"{}\"}}],\"connections\":{{\"gemini_gateway\":false,\"tailscale\":false,\"zrok2\":false,\"openai_tunnel\":false}},\"read_only\":false}}",
                root.to_string_lossy()
            );
            fs::write(scratch.0.join("settings.json"), settings).unwrap();
            let profile = scratch.0.clone();
            let server = thread::spawn(move || run_profile(&profile));
            wait_for_socket(&scratch.0);
            let summary = request_settings_summary(&scratch.0, TOKEN).unwrap();
            assert_eq!(summary.approved_roots.len(), 1);
            assert_eq!(summary.approved_roots[0].alias, "project");
            assert_eq!(summary.approved_roots[0].path, root.to_string_lossy());
            assert!(!summary.read_only);
            assert!(!summary.connections.gemini_gateway);
            assert_eq!(
                decode_status_reply(&exchange(&scratch.0, &shutdown_frame())),
                Ok(StatusReply::LeaseHeldStorageNotOpened)
            );
            assert_eq!(server.join().unwrap(), ExitCode::SUCCESS);
            assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_args;
    use std::ffi::OsString;
    use std::path::PathBuf;

    fn args(items: &[&str]) -> Vec<OsString> {
        items.iter().map(|item| OsString::from(*item)).collect()
    }

    #[test]
    fn only_one_explicit_profile_argument_is_admitted() {
        assert_eq!(
            parse_args(&args(&["--profile", "/home/user/.local/share/comgu5"])),
            Ok(PathBuf::from("/home/user/.local/share/comgu5"))
        );
        for bad in [
            &[][..],
            &["--profile"][..],
            &["--profile", ""][..],
            &["--profile", "/a/comgu5", "--extra"][..],
            &["--other", "/a/comgu5"][..],
        ] {
            assert_eq!(parse_args(&args(bad)), Err(()), "{bad:?}");
        }
    }
}
