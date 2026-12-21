#![cfg(target_os = "linux")]

use comgu_local_control::Challenge;
use comgu_local_stream::{Readiness, serve_status_once};
use comgu_profile::ProfileLease;
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    time::timeout,
};

const TEST_SECRET: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

struct FixtureProfile(PathBuf);

impl FixtureProfile {
    fn create() -> Self {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "cg-v5-uds-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        Self(directory)
    }
}

impl Drop for FixtureProfile {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

async fn exchange(presented_secret: &str) -> String {
    let profile = FixtureProfile::create();
    let lease = ProfileLease::try_acquire(&profile.0).expect("fixture profile lease");
    let address = profile.0.join("status.sock");
    let listener = UnixListener::bind(&address).expect("native Unix fixture unavailable");
    let mut owner = tokio::spawn(async move {
        let (stream, _) = timeout(Duration::from_secs(2), listener.accept())
            .await
            .expect("local accept timed out")
            .expect("local accept failed");
        assert_eq!(
            stream.peer_cred().expect("local peer information").uid(),
            rustix::process::geteuid().as_raw()
        );
        drop(listener);
        let challenge = Challenge::from_verified_profile(TEST_SECRET).unwrap();
        serve_status_once(stream, &challenge, Readiness::Ready)
            .await
            .expect("native status exchange failed");
        drop(lease);
    });

    let mut client = timeout(Duration::from_secs(2), UnixStream::connect(address))
        .await
        .expect("local client connect timed out")
        .expect("local client connect failed");
    let frame = format!("{{\"token\":\"{presented_secret}\",\"method\":\"status\"}}\n");
    timeout(Duration::from_secs(2), client.write_all(frame.as_bytes()))
        .await
        .expect("local fixture write timed out")
        .expect("local fixture write failed");
    let mut encoded = String::new();
    let outcome = timeout(
        Duration::from_secs(2),
        client.take(256).read_to_string(&mut encoded),
    )
    .await;
    match timeout(Duration::from_secs(2), &mut owner).await {
        Ok(result) => result.expect("local fixture owner failed"),
        Err(_) => {
            owner.abort();
            let _ = owner.await;
            panic!("local fixture owner did not exit");
        }
    }
    outcome
        .expect("local reply timed out")
        .expect("local reply failed");
    encoded
}

#[tokio::test]
#[ignore = "explicit Linux native fixture; may be unavailable in a constrained development host"]
async fn same_uid_and_correct_fixture_key_get_one_status() {
    let reply = exchange(TEST_SECRET).await;
    assert_eq!(
        reply,
        "{\"ok\":true,\"data\":{\"runtime\":\"running\",\"mode\":\"cli\"}}\n"
    );
}

#[tokio::test]
#[ignore = "explicit Linux native fixture; no actual profiles or credentials"]
async fn same_uid_is_not_enough_without_the_fixture_key() {
    let wrong = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let reply = exchange(wrong).await;
    assert_eq!(
        reply,
        "{\"ok\":false,\"error\":\"Control request denied\"}\n"
    );
}
