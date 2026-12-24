//! Only synthetic private directories. This module never unlinks a lock.
use super::*;

use comgu_gemini_receipt_rules as receipt;
use comgu_profile::LeaseError;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering},
};
use std::time::Instant;
use std::{fs, path::PathBuf};

pub(super) fn temp_profile() -> PathBuf {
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

use crate::core_discovery::{CoreDiscoveryHost, DiscoveryObservation, ReadOnlyCatalog, Submission};
use comgu_core_mcp_envelope::{
    Body, Claim, Era, Id, InitParams, LEGACY_DEFAULT, MODERN_VERSION, Method, Rejection, Request,
};

fn discovery_host(
    profile: &std::path::Path,
    capacity: usize,
    catalog: ReadOnlyCatalog,
) -> CoreDiscoveryHost {
    CoreDiscoveryHost::start(
        ProfileLease::try_acquire(profile).unwrap(),
        MailboxCapacity::new(capacity).unwrap(),
        catalog,
    )
    .unwrap()
}

fn legacy(method: Method<'_>) -> Request<'_> {
    Request {
        body: Body::Request {
            id: Id::Integer(7),
            method,
        },
        claim: Claim::Absent,
        protocol_header: None,
        method_header: None,
    }
}

fn modern_list(method_header: &str) -> Request<'_> {
    Request {
        body: Body::Request {
            id: Id::String("local-request"),
            method: Method::ListTools,
        },
        claim: Claim::Version(MODERN_VERSION),
        protocol_header: Some(MODERN_VERSION),
        method_header: Some(method_header),
    }
}

fn pending(submitted: Submission<'_>) -> crate::core_discovery::DiscoveryTicket<'_> {
    let Submission::Pending(ticket) = submitted else {
        panic!("supported query did not reach the leased worker");
    };
    ticket
}

const READ_SEARCH: ReadOnlyCatalog = ReadOnlyCatalog {
    browse: true,
    read: true,
    metadata: true,
    search: true,
};

#[test]
#[ignore = "real ProfileLease fixture: provide private COMGU_RUNTIME_OWNER_FIXTURE_ROOT and run --ignored"]
fn leased_discovery_uses_legacy_negotiation_and_the_captured_core_name_order() {
    let profile = temp_profile();
    let host = discovery_host(&profile, 2, READ_SEARCH);
    let initialized = pending(
        host.try_request(legacy(Method::Initialize(InitParams::Valid {
            requested_version: "2030-01-01",
        })))
        .unwrap(),
    )
    .wait(Duration::from_secs(1))
    .unwrap();
    assert_eq!(initialized.id, Id::Integer(7));
    assert_eq!(
        initialized.observation,
        DiscoveryObservation::Initialized {
            version: "2025-11-25"
        }
    );
    let listed = pending(host.try_request(legacy(Method::ListTools)).unwrap())
        .wait(Duration::from_secs(1))
        .unwrap();
    assert_eq!(listed.id, Id::Integer(7));
    assert_eq!(
        listed.observation,
        DiscoveryObservation::ToolNames {
            era: Era::Legacy(LEGACY_DEFAULT),
            names: vec!["read", "view_image", "find"],
        }
    );
    host.begin_shutdown().join().unwrap();
}

#[test]
#[ignore = "real ProfileLease fixture: provide private COMGU_RUNTIME_OWNER_FIXTURE_ROOT and run --ignored"]
fn owner_shares_bounded_credits_across_health_and_discovery() {
    let profile = temp_profile();
    let host = discovery_host(&profile, 1, READ_SEARCH);
    let status = host.status().try_health().unwrap();
    assert!(matches!(
        host.try_request(legacy(Method::ListTools)),
        Err(HostError::Overloaded)
    ));
    assert_eq!(
        status.wait(Duration::from_secs(1)).unwrap().lease,
        LeaseState::Held
    );
    let n = pending(host.try_request(modern_list("tools/list")).unwrap());
    assert!(matches!(
        host.status().try_health(),
        Err(HostError::Overloaded)
    ));
    assert!(matches!(
        host.try_request(modern_list("ping")).unwrap(),
        Submission::Rejected {
            id: Some(Id::String("local-request")),
            reason: Rejection::HeaderMismatch
        }
    ));
    assert!(matches!(
        host.try_request(legacy(Method::OutsideSlice)).unwrap(),
        Submission::OutsideScope
    ));
    let listed = n.wait(Duration::from_secs(1)).unwrap();
    assert_eq!(listed.id, Id::String("local-request"));
    assert_eq!(
        listed.observation,
        DiscoveryObservation::ToolNames {
            era: Era::Modern,
            names: vec!["read", "view_image", "find"],
        }
    );
    host.status()
        .try_health()
        .unwrap()
        .wait(Duration::from_secs(1))
        .unwrap();
    host.begin_shutdown().join().unwrap();
}

#[test]
#[ignore = "real ProfileLease fixture: provide private COMGU_RUNTIME_OWNER_FIXTURE_ROOT and run --ignored"]
fn accepted_catalog_ticket_drains_with_lease_and_fresh_owner_does_not_inherit_names() {
    let profile = temp_profile();
    let host = discovery_host(&profile, 1, READ_SEARCH);
    let ticket = pending(host.try_request(legacy(Method::ListTools)).unwrap());
    let draining = host.begin_shutdown();
    worker_finished(&draining);
    assert_eq!(
        ProfileLease::try_acquire(&profile).unwrap_err(),
        LeaseError::Busy
    );
    assert_eq!(
        ticket.wait(Duration::from_secs(1)).unwrap().observation,
        DiscoveryObservation::ToolNames {
            era: Era::Legacy(LEGACY_DEFAULT),
            names: vec!["read", "view_image", "find"],
        }
    );
    assert_eq!(
        ProfileLease::try_acquire(&profile).unwrap_err(),
        LeaseError::Busy
    );
    draining.join().unwrap();
    let host = discovery_host(
        &profile,
        1,
        ReadOnlyCatalog {
            metadata: true,
            ..ReadOnlyCatalog::default()
        },
    );
    assert_eq!(
        pending(host.try_request(legacy(Method::ListTools)).unwrap())
            .wait(Duration::from_secs(1))
            .unwrap()
            .observation,
        DiscoveryObservation::ToolNames {
            era: Era::Legacy(LEGACY_DEFAULT),
            names: vec!["read"],
        }
    );
    host.begin_shutdown().join().unwrap();
    assert!(profile.join(".v5-profile.lock").is_file());
}

fn job_fixture_lease(profile: &std::path::Path, count: usize, epoch: u64) -> StatusHost {
    let key = receipt::ReceiptKey {
        scope: receipt::ScopeKey::from_bridge([1; 32]),
        request: receipt::RequestKey::from_bridge([2; 32]),
    };
    let row = receipt::StoredReceipt::for_recovery(
        key,
        receipt::JobId::from_bytes([3; 16]),
        receipt::Fingerprint::from_bridge([4; 32]),
        receipt::WireState::Cancelled,
        None,
        receipt::Millis::new(1).unwrap(),
        receipt::Millis::new(2).unwrap(),
    )
    .unwrap();
    let registry = receipt::Recovery::prepare(
        receipt::OwnerEpoch::new(epoch).unwrap(),
        vec![row],
        1,
        receipt::Millis::new(3).unwrap(),
        receipt::PriorOwnerWork::VerifiedQuiescent,
    )
    .unwrap()
    .confirm(receipt::Commit::Confirmed)
    .unwrap();
    StatusHost::start_worker(
        ProfileLease::try_acquire(profile).unwrap(),
        MailboxCapacity::new(count).unwrap(),
        None,
        Some(registry),
    )
    .unwrap()
}

fn job_plan(
    host: &StatusHost,
    access: receipt::Access,
    cursor: receipt::LogCursorInput,
) -> Result<Ticket<Result<receipt::LogPagePlan, receipt::Error>>, HostError> {
    host.try_queue(|reply| super::Request::FixtureLogPage {
        access,
        id: receipt::JobId::from_bytes([3; 16]),
        cursor,
        reply,
    })
}

fn fixture_access(scope: u8, op: receipt::Operation) -> receipt::Access {
    receipt::Access::new(receipt::ScopeKey::from_bridge([scope; 32]), op, true)
}

#[test]
#[ignore = "private synthetic lease fixture; run explicitly with COMGU_RUNTIME_OWNER_FIXTURE_ROOT"]
fn owned_fixture_cursor_and_health_share_credits_and_drain_before_lease_release() {
    let profile = temp_profile();
    let host = job_fixture_lease(&profile, 2, 1);
    let wait = Duration::from_secs(3);
    let health = host.try_health().unwrap();
    let log = job_plan(
        &host,
        fixture_access(1, receipt::Operation::Logs),
        receipt::LogCursorInput::Integer(2),
    )
    .unwrap();
    assert!(matches!(host.try_health(), Err(HostError::Overloaded)));

    let drainer = host.begin_shutdown();
    worker_finished(&drainer);
    assert!(matches!(
        ProfileLease::try_acquire(&profile),
        Err(LeaseError::Busy)
    ));
    assert_eq!(health.wait(wait).unwrap().storage, StorageState::NotOpened);
    let planned = log.wait(wait).unwrap().unwrap();
    assert_eq!(planned.cursor, 2);
    assert_eq!(planned.next_cursor, 9);
    assert!(planned.truncated);
    assert!(!planned.logs_lost);
    assert_eq!(
        planned.window_slice,
        Some(receipt::LogPageSlice {
            offset: 0,
            count: 2
        })
    );
    drainer.join().unwrap();
    assert!(ProfileLease::try_acquire(&profile).is_ok());
}

#[test]
#[ignore = "private synthetic lease fixture; run explicitly with COMGU_RUNTIME_OWNER_FIXTURE_ROOT"]
fn owned_fixture_checks_scope_before_cursor_and_default_owner_has_no_job_data() {
    let profile = temp_profile();
    let host = job_fixture_lease(&profile, 1, 1);
    let wait = Duration::from_secs(3);
    let invalid = receipt::LogCursorInput::Integer(-1);
    for (scope, op, expected) in [
        (1, receipt::Operation::Status, receipt::Error::Denied),
        (2, receipt::Operation::Logs, receipt::Error::NotFound),
        (1, receipt::Operation::Logs, receipt::Error::BadLogCursor),
    ] {
        let result = job_plan(&host, fixture_access(scope, op), invalid)
            .unwrap()
            .wait(wait)
            .unwrap();
        assert_eq!(result, Err(expected));
    }
    host.shutdown().unwrap();
    let plain = leased(&profile, 1);
    let result = job_plan(
        &plain,
        fixture_access(1, receipt::Operation::Logs),
        receipt::LogCursorInput::Omitted,
    )
    .unwrap()
    .wait(wait)
    .unwrap();
    assert_eq!(result, Err(receipt::Error::Unavailable));
    assert_eq!(
        plain.try_health().unwrap().wait(wait).unwrap().storage,
        StorageState::NotOpened
    );
    plain.shutdown().unwrap();
}
