#![cfg(target_os = "linux")]

mod support;
use comgu_local_control::Challenge;
use comgu_profile::{LeaseError, ProfileLease};
use comgu_status_composition::{ExchangeFailure, TOTAL_BUDGET, serve_once};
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

#[test]
fn unavailable_io_driver_yields_no_status_and_cannot_stop_the_owner() {
    let f = Fixture::new();
    let h = f.host();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (mut client, server) = duplex(256);
        let challenge = Challenge::from_verified_profile(KEY).unwrap();
        client
            .write_all(frame(KEY, "status").as_bytes())
            .await
            .unwrap();
        assert_eq!(
            serve_once(server, &challenge, &h).await,
            Err(ExchangeFailure::StatusUnavailable)
        );
        let mut byte = [0_u8; 1];
        let result = tokio::time::timeout(TOTAL_BUDGET, client.read(&mut byte))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result, 0);
    });
    assert!(h.try_health().is_ok(), "registration returned the only credit");
    assert!(matches!(
        ProfileLease::try_acquire(f.path()),
        Err(LeaseError::Busy)
    ));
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
    {
        let start = tokio::time::Instant::now();
        let deadline = start + comgu_status_composition::TOTAL_BUDGET;
        let mut exchange = std::pin::pin!(serve_once(server, &challenge, &h));
        client.write_all(b" ").await.unwrap();
        tokio::select! {
            biased;
            result = &mut exchange => panic!("exchange ended before the request: {result:?}"),
            () = tokio::time::sleep(Duration::from_millis(1400)) => {}
        }
        // The real owner thread and reactor do not follow paused Tokio time.
        // Observe one reply byte with the timer running, bounded by the same
        // absolute exchange deadline, before pausing the timer again.
        tokio::time::resume();
        let first_reply_byte = tokio::time::timeout_at(deadline, async {
            client
                .write_all(frame(KEY, "status").as_bytes())
                .await
                .unwrap();
            client.read_u8().await.unwrap()
        });
        tokio::select! {
            result = &mut exchange => panic!("exchange ended before any reply: {result:?}"),
            byte = first_reply_byte => assert_eq!(byte.unwrap(), b'{'),
        }
        tokio::time::pause();
        // One byte cannot free enough room for this reply. The exact outer
        // deadline makes a fresh write-stage budget fail the assertion.
        let result = tokio::time::timeout_at(deadline, exchange).await.unwrap();
        assert_eq!(result, Err(ExchangeFailure::WriteDeadline));
    }
    h.shutdown().unwrap();
}

mod native_fixture {
    use super::*;
    use tokio::net::UnixStream;
    use tokio::time::timeout;

    const CLIENT: Duration = Duration::from_secs(4);
    const EXE: &str = env!("CARGO_BIN_EXE_status-pathname-fixture");

    fn run_child(case: &str, expected: &str) {
        use std::process::{Command, Stdio};
        use std::time::Instant;
        let mut child = Command::new(EXE)
            .arg(case)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let began = Instant::now();
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if began.elapsed() > Duration::from_secs(7) {
                let _ = child.kill(); // only the dedicated synthetic process just spawned
                let _ = child.wait();
                panic!("dedicated fixture timed out");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let output = child.wait_with_output().unwrap();
        let context = String::from_utf8_lossy(&output.stderr[..output.stderr.len().min(512)]);
        assert!(
            output.status.success(),
            "dedicated fixture failed: {context}"
        );
        assert_eq!(output.stdout, expected.as_bytes());
    }

    #[test]
    fn dedicated_process_applies_private_birth_mask_after_fixture_setup() {
        run_child("mode-check", "MODE_0600\n");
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

    #[test]
    #[ignore = "explicit native Linux only; raw named bind with exact 0600 and admitted peer"]
    fn owned_path_peer_and_exact_challenge_get_one_status_then_local_shutdown() {
        run_child("correct", HELD);
    }

    #[test]
    #[ignore = "explicit native Linux only; exact fixture challenge negative case"]
    fn same_uid_with_wrong_fixture_challenge_is_denied() {
        run_child("wrong", DENIED);
    }

    #[test]
    #[ignore = "explicit scope; existing node is never chmodded or deleted by bind"]
    fn bind_does_not_remove_occupied_fixture_path() {
        run_child("occupied", "OCCUPIED_UNCHANGED\n");
    }
}
