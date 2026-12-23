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

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod linux {
    use comgu_linux_location::{admit_profile, effective_uid};
    use comgu_local_control::status_client::StatusReply;
    use comgu_local_control::{Challenge, Method, Reply, read_request};
    use comgu_profile::ProfileLease;
    use comgu_runtime_owner::{Health, LeaseState, MailboxCapacity, StatusHost, StorageState};
    use std::ffi::{OsStr, OsString};
    use std::fs::{self, File};
    use std::io::{BufReader, Read, Write};
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;
    use std::time::Duration;

    const TOKEN_NAME: &str = "control.token";
    const SOCKET_NAME: &str = "control.sock";
    const TOKEN_LEN: usize = 64;
    const IO_TIMEOUT: Duration = Duration::from_secs(2);
    const ADMISSION_TIMEOUT: Duration = Duration::from_secs(5);
    const HEALTH_TIMEOUT: Duration = Duration::from_secs(1);
    const ACCEPT_POLL: Duration = Duration::from_millis(25);

    pub(super) fn run() -> ExitCode {
        let args: Vec<OsString> = std::env::args_os().skip(1).collect();
        let Ok(profile) = parse_args(&args) else {
            return ExitCode::from(2);
        };
        let Ok(admitted) = admit_profile(&profile) else {
            return ExitCode::from(78);
        };
        let Ok(challenge) = read_token(admitted.path()) else {
            return ExitCode::from(78);
        };
        let Ok(lease) = ProfileLease::try_acquire(admitted.path()) else {
            return ExitCode::from(78);
        };
        let Ok(capacity) = MailboxCapacity::new(8) else {
            return ExitCode::from(78);
        };
        let Ok(pending) = StatusHost::prepare_existing_state(lease, capacity) else {
            return ExitCode::from(78);
        };
        let host = match pending.wait(ADMISSION_TIMEOUT) {
            Ok(host) => host,
            Err(unstarted) => {
                let (_, draining) = unstarted.into_parts();
                let _ = draining.join();
                return ExitCode::from(78);
            }
        };
        let Ok(listener) = bind_private_socket(admitted.path()) else {
            let _ = host.shutdown();
            return ExitCode::from(78);
        };
        announce("COMGU5_CORE_READY profile=admitted state=existing lease=held");
        let served = serve(&listener, &challenge, &host, admitted.path());
        drop(listener);
        let _ = remove_own_socket(admitted.path());
        let stopped = host.shutdown().is_ok();
        if served && stopped {
            announce("COMGU5_CORE_STOPPED lease=released");
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }

    fn announce(line: &str) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }

    fn parse_args(args: &[OsString]) -> Result<PathBuf, ()> {
        if args.len() != 2 || args[0] != OsStr::new("--profile") {
            return Err(());
        }
        let path = PathBuf::from(&args[1]);
        if path.as_os_str().is_empty() {
            return Err(());
        }
        Ok(path)
    }

    fn read_token(profile: &Path) -> Result<Challenge, ()> {
        use rustix::fs::{FileType, Mode, OFlags, fstat, open};

        let owner = effective_uid().ok_or(())?;
        let fd = open(
            profile.join(TOKEN_NAME),
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|_| ())?;
        let before = fstat(&fd).map_err(|_| ())?;
        if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile
            || before.st_uid != owner
            || before.st_mode & 0o7777 != 0o600
            || before.st_nlink != 1
            || !(TOKEN_LEN as i64..=TOKEN_LEN as i64 + 1).contains(&before.st_size)
        {
            return Err(());
        }
        let mut file = File::from(fd);
        let mut bytes = Vec::with_capacity(TOKEN_LEN + 1);
        std::io::Read::take(&mut file, TOKEN_LEN as u64 + 2)
            .read_to_end(&mut bytes)
            .map_err(|_| ())?;
        let after = fstat(&file).map_err(|_| ())?;
        if (
            before.st_dev,
            before.st_ino,
            before.st_size,
            before.st_mtime,
            before.st_mtime_nsec,
            before.st_ctime,
            before.st_ctime_nsec,
        ) != (
            after.st_dev,
            after.st_ino,
            after.st_size,
            after.st_mtime,
            after.st_mtime_nsec,
            after.st_ctime,
            after.st_ctime_nsec,
        ) {
            return Err(());
        }
        let text = std::str::from_utf8(&bytes).map_err(|_| ())?;
        let text = text.strip_suffix('\n').unwrap_or(text);
        if text.len() != TOKEN_LEN || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(());
        }
        Challenge::from_verified_profile(text).map_err(|_| ())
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

    fn serve(
        listener: &UnixListener,
        challenge: &Challenge,
        host: &StatusHost,
        profile: &Path,
    ) -> bool {
        let Some(owner) = effective_uid() else {
            return false;
        };
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    if handle(stream, owner, challenge, host, profile) {
                        return true;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(ACCEPT_POLL);
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
    }

    fn handle(
        stream: UnixStream,
        owner: u32,
        challenge: &Challenge,
        host: &StatusHost,
        profile: &Path,
    ) -> bool {
        let Some(peer) = comgu_linux_location::socket_peer_uid(&stream) else {
            return false;
        };
        if peer != owner {
            return false;
        }
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        let Ok(mut writer) = stream.try_clone() else {
            return false;
        };
        let mut reader = BufReader::new(stream);
        let (reply, stop) = match read_request(&mut reader, challenge) {
            Ok(request) => match request.method {
                Method::Status => (Reply::Status(status_reply(host)), false),
                Method::Shutdown => (Reply::Status(StatusReply::LeaseHeldStorageNotOpened), true),
                Method::ActivityList | Method::ActivityDetail => {
                    (comgu_activity::handle(profile, &request), false)
                }
                _ => (Reply::Status(StatusReply::Refused), false),
            },
            Err(_) => (Reply::Status(StatusReply::Refused), false),
        };
        let _ = writer.write_all(&reply.wire_bytes());
        let _ = writer.flush();
        stop
    }

    fn status_reply(host: &StatusHost) -> StatusReply {
        let Ok(ticket) = host.try_health() else {
            return StatusReply::Refused;
        };
        match ticket.wait(HEALTH_TIMEOUT) {
            Ok(Health {
                lease: LeaseState::Held,
                storage: StorageState::NotOpened,
            }) => StatusReply::LeaseHeldStorageNotOpened,
            _ => StatusReply::Refused,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use comgu_local_control::status_client::{
            StatusReply, decode_status_reply, write_status_request,
        };
        use comgu_runtime_owner::prepared_state::ExistingStateAdmission;
        use std::os::unix::fs::{DirBuilderExt, symlink};
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::thread;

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
                let profile = base.join("comgu5");
                fs::DirBuilder::new().mode(0o700).create(&profile).unwrap();
                Self(profile)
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

        #[test]
        fn token_requires_private_regular_owned_hex_file() {
            let scratch = Scratch::new();
            assert!(read_token(&scratch.0).is_err());
            write_token(&scratch.0, &format!("{TOKEN}\n"), 0o600);
            assert!(read_token(&scratch.0).is_ok());
            write_token(&scratch.0, TOKEN, 0o600);
            assert!(read_token(&scratch.0).is_ok());
            write_token(&scratch.0, &format!("{TOKEN}\n"), 0o644);
            assert!(read_token(&scratch.0).is_err());
            write_token(&scratch.0, &format!("{TOKEN}\n\n"), 0o600);
            assert!(read_token(&scratch.0).is_err());
            write_token(&scratch.0, &format!("{}\n", "z".repeat(64)), 0o600);
            assert!(read_token(&scratch.0).is_err());
            fs::remove_file(scratch.0.join(TOKEN_NAME)).unwrap();
            let other = scratch.0.join("other-token");
            fs::write(&other, format!("{TOKEN}\n")).unwrap();
            fs::set_permissions(&other, fs::Permissions::from_mode(0o600)).unwrap();
            symlink(&other, scratch.0.join(TOKEN_NAME)).unwrap();
            assert!(read_token(&scratch.0).is_err());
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

        #[test]
        fn authenticated_status_and_shutdown_hold_then_release_the_existing_state_lease() {
            let scratch = Scratch::new();
            fs::DirBuilder::new()
                .mode(0o700)
                .create(scratch.0.join("native-state-v5"))
                .unwrap();
            write_token(&scratch.0, &format!("{TOKEN}\n"), 0o600);
            let challenge = read_token(&scratch.0).unwrap();
            let lease = ProfileLease::try_acquire(&scratch.0).unwrap();
            let pending =
                StatusHost::prepare_existing_state(lease, MailboxCapacity::new(8).unwrap())
                    .unwrap();
            let Ok(host) = pending.wait(ADMISSION_TIMEOUT) else {
                panic!("existing state must activate a host");
            };
            let listener = bind_private_socket(&scratch.0).unwrap();
            let profile = scratch.0.clone();
            let server = thread::spawn(move || serve(&listener, &challenge, &host, &profile));

            let mut status = Vec::new();
            write_status_request(TOKEN, &mut status).unwrap();
            let reply = exchange(&scratch.0, &status);
            assert_eq!(
                decode_status_reply(&reply),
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
            assert!(ProfileLease::try_acquire(&scratch.0).is_err());

            assert_eq!(
                decode_status_reply(&exchange(&scratch.0, &shutdown_frame())),
                Ok(StatusReply::LeaseHeldStorageNotOpened)
            );
            assert!(server.join().unwrap());
            remove_own_socket(&scratch.0).unwrap();
            assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
        }

        #[test]
        fn missing_existing_state_refuses_without_creating_it() {
            let scratch = Scratch::new();
            write_token(&scratch.0, &format!("{TOKEN}\n"), 0o600);
            let lease = ProfileLease::try_acquire(&scratch.0).unwrap();
            let pending =
                StatusHost::prepare_existing_state(lease, MailboxCapacity::new(8).unwrap())
                    .unwrap();
            let Err(unstarted) = pending.wait(ADMISSION_TIMEOUT) else {
                panic!("missing state must not activate a host");
            };
            let (admission, draining) = unstarted.into_parts();
            assert_eq!(admission, Ok(ExistingStateAdmission::Missing));
            draining.join().unwrap();
            assert!(!scratch.0.join("native-state-v5").exists());
            assert!(ProfileLease::try_acquire(&scratch.0).is_ok());
        }
    }
}
