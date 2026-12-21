#![cfg(target_os = "linux")]

mod support;
use comgu_local_control::Challenge;
use comgu_profile::{LeaseError, ProfileLease};
use comgu_status_composition::{ExchangeFailure, serve_once};
use std::time::Duration;
use support::{Fixture, KEY, WRONG, frame};
use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

const HELD: &str = "{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\"}}\n";
const DENIED: &str = "{\"ok\":false,\"error\":\"Control request denied\"}\n";

#[tokio::test]
async fn status_reply_comes_from_live_lease_and_only_once() {
    let f = Fixture::new();
    let h = f.host();
    assert!(matches!(
        ProfileLease::try_acquire(f.path()),
        Err(LeaseError::Busy)
    ));
    let (mut client, server) = duplex(512);
    client
        .write_all((frame(KEY, "status") + &frame(KEY, "status")).as_bytes())
        .await
        .unwrap();
    let challenge = Challenge::from_verified_profile(KEY).unwrap();
    serve_once(server, &challenge, &h).await.unwrap();
    let mut result = String::new();
    client.take(256).read_to_string(&mut result).await.unwrap();
    assert_eq!(result, HELD);
    assert!(matches!(
        ProfileLease::try_acquire(f.path()),
        Err(LeaseError::Busy)
    ));
    h.shutdown().unwrap();
    assert!(ProfileLease::try_acquire(f.path()).is_ok());
}

#[tokio::test]
async fn wrong_challenge_and_shutdown_request_stay_denied_without_contacting_host() {
    let f = Fixture::new();
    let h = f.host();
    // Hold the only mailbox slot, so a real status submission would fail.
    let ticket = h.try_health().unwrap();
    let challenge = Challenge::from_verified_profile(KEY).unwrap();
    for input in [frame(WRONG, "status"), frame(KEY, "shutdown")] {
        let (mut client, server) = duplex(512);
        client.write_all(input.as_bytes()).await.unwrap();
        serve_once(server, &challenge, &h).await.unwrap();
        let mut result = String::new();
        client.take(256).read_to_string(&mut result).await.unwrap();
        assert_eq!(result, DENIED);
    }
    let (mut client, server) = duplex(512);
    client
        .write_all(frame(KEY, "status").as_bytes())
        .await
        .unwrap();
    assert_eq!(
        serve_once(server, &challenge, &h).await,
        Err(ExchangeFailure::StatusUnavailable)
    );
    drop(ticket);
    h.shutdown().unwrap();
}

#[tokio::test(start_paused = true)]
async fn partial_input_cannot_extend_absolute_receive_budget() {
    let f = Fixture::new();
    let h = f.host();
    let (mut client, server) = duplex(64);
    let challenge = Challenge::from_verified_profile(KEY).unwrap();
    let feed = async {
        client.write_all(b"{").await.unwrap();
        tokio::time::sleep(Duration::from_millis(1400)).await;
        client.write_all(b" ").await.unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    let owner = async {
        let start = tokio::time::Instant::now();
        let result = serve_once(server, &challenge, &h).await;
        (result, start.elapsed())
    };
    let ((), (result, elapsed)) = tokio::join!(feed, owner);
    assert_eq!(result, Err(ExchangeFailure::ReadDeadline));
    assert_eq!(elapsed, comgu_status_composition::TOTAL_BUDGET);
    h.shutdown().unwrap();
}

#[tokio::test(start_paused = true)]
async fn slow_write_does_not_get_fresh_budget_after_read() {
    let f = Fixture::new();
    let h = f.host();
    let (mut client, server) = duplex(32);
    let challenge = Challenge::from_verified_profile(KEY).unwrap();
    let traffic = async {
        // Spend most of the budget before completing an authenticated request.
        client.write_all(b" ").await.unwrap();
        tokio::time::sleep(Duration::from_millis(1400)).await;
        client
            .write_all(frame(KEY, "status").as_bytes())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    let owner = async {
        let start = tokio::time::Instant::now();
        let result = serve_once(server, &challenge, &h).await;
        (result, start.elapsed())
    };
    let ((), (result, elapsed)) = tokio::join!(traffic, owner);
    assert_eq!(result, Err(ExchangeFailure::WriteDeadline));
    assert_eq!(elapsed, comgu_status_composition::TOTAL_BUDGET);
    h.shutdown().unwrap();
}

mod native_fixture {
    use super::*;
    use rustix::fs::{self, AtFlags, FileType, Mode};
    use rustix::io::Errno;
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use support::{Identity, SOCKET, id, same_uid};
    use tokio::net::{UnixListener, UnixStream};
    use tokio::time::timeout;

    const ACCEPT: Duration = Duration::from_secs(2);
    const CLIENT: Duration = Duration::from_secs(4);
    struct Bound {
        listener: UnixListener,
        identity: Identity,
    }

    fn stat(f: &Fixture) -> Result<rustix::fs::Stat, Errno> {
        fs::statat(f.fd(), SOCKET, AtFlags::SYMLINK_NOFOLLOW)
    }
    fn is_owned_socket(s: &rustix::fs::Stat) -> bool {
        same_uid(s) && FileType::from_raw_mode(s.st_mode) == FileType::Socket && s.st_nlink == 1
    }
    fn bind(f: &Fixture) -> std::io::Result<Bound> {
        if !f.same_inode() {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        // Inherited reference binds a pathname. This is confined to a new
        // private fixture; it is not an authorized namespace selector.
        let socket = f.path().join(SOCKET);
        if socket.as_os_str().as_encoded_bytes().len() >= 108 {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        match stat(f) {
            Ok(_) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AddrInUse,
                    "fixture pathname already occupied",
                ));
            }
            Err(Errno::NOENT) => (),
            Err(e) => return Err(e.into()),
        }
        let listener = UnixListener::bind(socket).map_err(|e| {
            std::io::Error::new(
                e.kind(),
                format!("AF_UNIX pathname bind errno {:?}", e.raw_os_error()),
            )
        })?;
        let old = stat(f)?;
        if !is_owned_socket(&old) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let created = id(old);
        let protect = fs::chmodat(
            f.fd(),
            SOCKET,
            Mode::RUSR | Mode::WUSR,
            AtFlags::SYMLINK_NOFOLLOW,
        );
        if let Err(error) = protect {
            drop(listener);
            let _ = remove_owned_socket(f, created);
            let os_error = std::io::Error::from(error);
            return Err(std::io::Error::new(
                os_error.kind(),
                format!(
                    "directory-relative no-follow socket chmod errno {:?}",
                    os_error.raw_os_error()
                ),
            ));
        }
        let access = stat(f)?;
        if !f.same_inode()
            || !is_owned_socket(&access)
            || id(access) != created
            || access.st_mode & 0o7777 != 0o600
        {
            drop(listener);
            let _ = remove_owned_socket(f, created);
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        Ok(Bound {
            listener,
            identity: created,
        })
    }
    fn remove_owned_socket(f: &Fixture, expected: Identity) -> Result<(), Errno> {
        let current = stat(f)?;
        if !f.same_inode() || !is_owned_socket(&current) || id(current) != expected {
            return Err(Errno::INVAL);
        }
        fs::unlinkat(f.fd(), SOCKET, AtFlags::empty())
    }

    async fn native(input: String) -> String {
        let f = Fixture::new();
        let h = f.host();
        let Bound { listener, identity } = bind(&f).expect("private Unix fixture bind and chmod");
        let address = f.path().join(SOCKET);
        assert_eq!(stat(&f).unwrap().st_mode & 0o7777, 0o600);
        assert!(matches!(
            ProfileLease::try_acquire(f.path()),
            Err(LeaseError::Busy)
        ));
        let challenge = Challenge::from_verified_profile(KEY).unwrap();
        let server = async {
            let (stream, _address) = timeout(ACCEPT, listener.accept())
                .await
                .expect("fixture accept deadline")
                .expect("fixture accept");
            drop(listener); // exactly one accept, never a daemon or repeat listener
            assert_eq!(
                stream.peer_cred().expect("Linux peer credentials").uid(),
                rustix::process::geteuid().as_raw()
            );
            serve_once(stream, &challenge, &h).await
        };
        let client = async {
            timeout(CLIENT, async {
                let mut stream = UnixStream::connect(&address)
                    .await
                    .expect("fixture connect");
                assert_eq!(
                    stream.peer_cred().expect("fixture server uid").uid(),
                    rustix::process::geteuid().as_raw()
                );
                stream.write_all(input.as_bytes()).await.unwrap();
                let mut value = String::new();
                stream.take(256).read_to_string(&mut value).await.unwrap();
                value
            })
            .await
            .expect("fixture client deadline")
        };
        let (served, response) = tokio::join!(server, client);
        remove_owned_socket(&f, identity).expect("verified fixture socket cleanup");
        assert!(matches!(stat(&f), Err(Errno::NOENT)));
        assert!(matches!(
            ProfileLease::try_acquire(f.path()),
            Err(LeaseError::Busy)
        ));
        h.shutdown().unwrap(); // not reached by any privileged wire request
        assert!(ProfileLease::try_acquire(f.path()).is_ok());
        served.unwrap();
        response
    }

    #[tokio::test]
    #[ignore = "explicit Linux unnamed kernel socketpair; it does not prove pathname binding"]
    async fn os_peer_uid_and_status_on_an_unnamed_socket_pair() {
        let f = Fixture::new();
        let h = f.host();
        let (mut client, server) = UnixStream::pair().expect("AF_UNIX unnamed pair");
        let uid = rustix::process::geteuid().as_raw();
        assert_eq!(client.peer_cred().unwrap().uid(), uid);
        assert_eq!(server.peer_cred().unwrap().uid(), uid);
        let challenge = Challenge::from_verified_profile(KEY).unwrap();
        let input = frame(KEY, "status");
        let (status, read) = tokio::join!(serve_once(server, &challenge, &h), async {
            timeout(CLIENT, async {
                client.write_all(input.as_bytes()).await.unwrap();
                let mut result = String::new();
                client.take(256).read_to_string(&mut result).await.unwrap();
                result
            })
            .await
            .expect("socketpair response deadline")
        });
        status.unwrap();
        assert_eq!(read, HELD);
        assert!(matches!(
            ProfileLease::try_acquire(f.path()),
            Err(LeaseError::Busy)
        ));
        h.shutdown().unwrap();
        assert!(ProfileLease::try_acquire(f.path()).is_ok());
    }

    #[tokio::test]
    #[ignore = "explicit native Linux only; disposable private fixture, no services"]
    async fn owned_path_peer_and_exact_challenge_get_one_status_then_local_shutdown() {
        let request = frame(KEY, "status") + &frame(KEY, "status");
        assert_eq!(native(request).await, HELD);
    }

    #[tokio::test]
    #[ignore = "explicit native Linux only; no real credentials"]
    async fn same_uid_with_wrong_fixture_challenge_is_denied() {
        assert_eq!(native(frame(WRONG, "status")).await, DENIED);
    }

    #[tokio::test]
    #[ignore = "explicit native Linux only; no stale endpoint is deleted"]
    async fn bind_does_not_remove_occupied_fixture_path() {
        let f = Fixture::new();
        let h = f.host();
        let address = f.path().join(SOCKET);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&address)
            .unwrap();
        file.write_all(b"inert fixture sentinel").unwrap();
        let before = id(stat(&f).unwrap());
        let Err(error) = bind(&f) else {
            panic!("fixture path must not be replaced");
        };
        assert_eq!(error.kind(), std::io::ErrorKind::AddrInUse);
        assert_eq!(error.to_string(), "fixture pathname already occupied");
        let after = stat(&f).unwrap();
        assert_eq!(id(after), before);
        assert_eq!(
            FileType::from_raw_mode(after.st_mode),
            FileType::RegularFile
        );
        assert_eq!(std::fs::read(&address).unwrap(), b"inert fixture sentinel");
        fs::unlinkat(f.fd(), SOCKET, AtFlags::empty()).unwrap(); // only the sentinel created above
        h.shutdown().unwrap();
    }
}
