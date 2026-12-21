//! Only synthetic private directories. This module never unlinks a lock.
use super::*;

use comgu_profile::LeaseError;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering},
};
use std::time::Instant;
use std::{fs, path::PathBuf};

fn temp_profile() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    let root = ROOT.get_or_init(|| {
        let root = PathBuf::from(
            std::env::var_os("COMGU_RUNTIME_OWNER_FIXTURE_ROOT")
                .expect("provide a fresh private COMGU_RUNTIME_OWNER_FIXTURE_ROOT"),
        );
        assert!(root.is_absolute(), "fixture root must be absolute");
        let stat = fs::symlink_metadata(&root).unwrap();
        assert!(
            stat.is_dir()
                && stat.mode() & 0o7777 == 0o700
                && stat.uid() == rustix::process::geteuid().as_raw(),
            "fixture root must be private and owned"
        );
        assert_eq!(fs::canonicalize(&root).unwrap(), root);
        assert!(
            fs::read_dir(&root).unwrap().next().is_none(),
            "fixture root must start empty"
        );
        root
    });
    let name = root.join(format!(
        "workspace-owner-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::DirBuilder::new().mode(0o700).create(&name).unwrap();
    name
}

fn leased(profile: &std::path::Path, n: usize) -> StatusHost {
    StatusHost::start(
        ProfileLease::try_acquire(profile).unwrap(),
        MailboxCapacity::new(n).unwrap(),
    )
    .unwrap()
}

fn worker_finished(host: &DrainingStatusHost) {
    let start = Instant::now();
    while !host.worker.as_ref().unwrap().is_finished() {
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "fixed bounded status worker stalled"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
#[ignore = "real ProfileLease fixture: provide private COMGU_RUNTIME_OWNER_FIXTURE_ROOT and run --ignored"]
fn accepted_snapshots_drain_but_live_lease_stays_owned_after_worker_exits_until_join() {
    let profile = temp_profile();
    let host = leased(&profile, 2);
    let first = host.try_health().unwrap();
    let second = host.try_health().unwrap();
    assert!(matches!(host.try_health(), Err(HostError::Overloaded)));
    let draining = host.begin_shutdown();
    worker_finished(&draining);
    assert_eq!(
        ProfileLease::try_acquire(&profile).unwrap_err(),
        LeaseError::Busy
    );
    for receipt in [first, second] {
        assert_eq!(
            receipt.wait(Duration::from_secs(1)).unwrap(),
            Health {
                lease: LeaseState::Held,
                storage: StorageState::NotOpened
            }
        );
    }
    assert_eq!(
        ProfileLease::try_acquire(&profile).unwrap_err(),
        LeaseError::Busy
    );
    draining.join().unwrap();
    assert!(ProfileLease::try_acquire(&profile).is_ok());
    assert!(profile.join(".v5-profile.lock").is_file());
}

#[test]
#[ignore = "real ProfileLease fixture: provide private COMGU_RUNTIME_OWNER_FIXTURE_ROOT and run --ignored"]
fn abandoned_read_ticket_and_drainer_drop_do_not_detach_or_leave_owned_lease() {
    let profile = temp_profile();
    let host = leased(&profile, 1);
    let outstanding = host.try_health().unwrap();
    let draining = host.begin_shutdown();
    drop(outstanding);
    worker_finished(&draining);
    assert_eq!(
        ProfileLease::try_acquire(&profile).unwrap_err(),
        LeaseError::Busy
    );
    drop(draining);
    assert!(ProfileLease::try_acquire(&profile).is_ok());
    assert!(profile.join(".v5-profile.lock").is_file());
}

#[test]
#[ignore = "real ProfileLease fixture: provide private COMGU_RUNTIME_OWNER_FIXTURE_ROOT and run --ignored"]
fn direct_shutdown_and_drop_have_same_lease_release_boundary() {
    let profile = temp_profile();
    let direct = leased(&profile, 1);
    assert_eq!(
        ProfileLease::try_acquire(&profile).unwrap_err(),
        LeaseError::Busy
    );
    direct.shutdown().unwrap();
    let second = leased(&profile, 1);
    assert_eq!(
        second
            .try_health()
            .unwrap()
            .wait(Duration::from_secs(1))
            .unwrap()
            .storage,
        StorageState::NotOpened
    );
    drop(second);
    assert!(ProfileLease::try_acquire(&profile).is_ok());
}

#[test]
#[ignore = "real ProfileLease fixture: provide private COMGU_RUNTIME_OWNER_FIXTURE_ROOT and run --ignored"]
fn bounded_read_contract_returns_typed_invalid_timeout_and_consumer_frees_slot() {
    let profile = temp_profile();
    let host = leased(&profile, 1);
    assert!(matches!(
        MailboxCapacity::new(0),
        Err(HostError::InvalidCapacity)
    ));
    assert!(matches!(
        MailboxCapacity::new(65),
        Err(HostError::InvalidCapacity)
    ));
    let ticket = host.try_health().unwrap();
    assert!(matches!(host.try_health(), Err(HostError::Overloaded)));
    assert_eq!(
        ticket.wait(Duration::from_secs(1)).unwrap().lease,
        LeaseState::Held
    );
    assert!(matches!(
        host.try_health().unwrap().wait(Duration::from_secs(61)),
        Err(HostError::InvalidTimeout)
    ));
    host.begin_shutdown().join().unwrap();
    assert!(ProfileLease::try_acquire(&profile).is_ok());
}
