#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

#[path = "support/arrival.rs"]
mod arrival;

use arrival::{Arrival, Effect, Generation, Mapping, Origin, Owner, Reach, RouteId, Snapshot};
use comgu_core_mcp_admission::{Purpose, Surface};
use comgu_local_control::Method;
use comgu_profile::{LeaseError, ProfileLease};
use std::fs::{self, DirBuilder};
use std::num::NonZeroU64;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture(PathBuf);
impl Fixture {
    fn create() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = fixture_anchor().join(format!(
            "comgu-arrival-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
    fn lease(&self) -> Result<ProfileLease, LeaseError> {
        ProfileLease::try_acquire(&self.0)
    }
}
// Only the explicitly authorised external disposable harness can own
// teardown. This test deliberately never unlinks the profile lock or folder.
fn fixture_anchor() -> &'static PathBuf {
    static ANCHOR: OnceLock<PathBuf> = OnceLock::new();
    ANCHOR.get_or_init(|| {
        let anchor = PathBuf::from(
            std::env::var_os("COMGU_ARRIVAL_FIXTURE_ROOT")
                .expect("set COMGU_ARRIVAL_FIXTURE_ROOT to a fresh private disposable directory"),
        );
        assert!(anchor.is_absolute(), "fixture root must be absolute");
        let info = fs::symlink_metadata(&anchor).expect("fixture root metadata");
        assert!(
            info.is_dir()
                && info.mode() & 0o7777 == 0o700
                && info.uid() == rustix::process::geteuid().as_raw(),
            "fixture root must be an owned, private mode-0700 directory"
        );
        assert_eq!(
            fs::canonicalize(&anchor).expect("canonical fixture root"),
            anchor,
            "fixture root must already be canonical"
        );
        assert!(
            fs::read_dir(&anchor)
                .expect("read fixture root")
                .next()
                .is_none(),
            "fixture root must be empty at startup"
        );
        anchor
    })
}

fn id(n: u64) -> RouteId {
    RouteId(NonZeroU64::new(n).unwrap())
}
fn mapping() -> Mapping {
    Mapping::checked(id(140), Some(id(270))).unwrap()
}
fn current(owner: &Owner) -> Snapshot {
    owner.status(Method::Status).expect("status summary")
}
fn normal(id: RouteId, surface: Surface) -> Arrival {
    Arrival::Admitted {
        route: id,
        surface,
        purpose: Purpose::Mcp,
        origin: Origin::Ordinary,
    }
}
fn no_stamp(owner: &mut Owner, generation: &Generation, event: Arrival) {
    assert_eq!(owner.observe(generation, event), Effect::Ignored);
}

#[test]
fn current_arrival_separates_each_surface_and_does_not_assert_provider_or_tool_success() {
    let fixture = Fixture::create();
    let mut owner = Owner::new(fixture.lease().unwrap(), mapping());
    let local = owner.begin_observing().unwrap();
    assert_eq!(
        current(&owner),
        Snapshot::Observing {
            core: Reach::Unseen,
            desktop: Reach::Unseen,
            any: false
        }
    );
    assert_eq!(
        owner.observe(&local, normal(id(140), Surface::Core)),
        Effect::Observed
    );
    assert_eq!(
        current(&owner),
        Snapshot::Observing {
            core: Reach::Seen,
            desktop: Reach::Unseen,
            any: true
        }
    );
    assert_eq!(
        owner.observe(&local, normal(id(270), Surface::Desktop)),
        Effect::Observed
    );
    assert_eq!(
        current(&owner),
        Snapshot::Observing {
            core: Reach::Seen,
            desktop: Reach::Seen,
            any: true
        }
    );
}

#[test]
fn metadata_probes_gemini_and_unapproved_or_wrong_surface_never_stamp_public_arrival() {
    let fixture = Fixture::create();
    let mut owner = Owner::new(fixture.lease().unwrap(), mapping());
    let local = owner.begin_observing().unwrap();
    no_stamp(&mut owner, &local, Arrival::NotAdmitted);
    for (purpose, origin) in [
        (Purpose::ProtectedResourceMetadata, Origin::Ordinary),
        (Purpose::Mcp, Origin::SelfTest),
        (Purpose::Mcp, Origin::TunnelProbe),
        (Purpose::Mcp, Origin::GeminiWorkspace),
    ] {
        for (route, surface) in [(id(140), Surface::Core), (id(270), Surface::Desktop)] {
            no_stamp(
                &mut owner,
                &local,
                Arrival::Admitted {
                    route,
                    surface,
                    purpose,
                    origin,
                },
            );
        }
    }
    no_stamp(&mut owner, &local, normal(id(270), Surface::Core));
    no_stamp(&mut owner, &local, normal(id(140), Surface::Desktop));
    no_stamp(&mut owner, &local, normal(id(999), Surface::Core));
    assert_eq!(
        current(&owner),
        Snapshot::Observing {
            core: Reach::Unseen,
            desktop: Reach::Unseen,
            any: false
        }
    );
}

#[test]
fn stop_reconnect_keeps_ids_but_invalidates_arrival_and_late_observations() {
    let fixture = Fixture::create();
    let mut owner = Owner::new(fixture.lease().unwrap(), mapping());
    let first = owner.begin_observing().unwrap();
    assert!(
        owner.begin_observing().is_none(),
        "cannot replace a running observation generation"
    );
    assert_eq!(
        owner.observe(&first, normal(id(270), Surface::Desktop)),
        Effect::Observed
    );
    assert_eq!(
        current(&owner),
        Snapshot::Observing {
            core: Reach::Unseen,
            desktop: Reach::Seen,
            any: true
        }
    );
    assert_eq!(
        owner.observe(&first, normal(id(140), Surface::Core)),
        Effect::Observed
    );
    assert_eq!(
        current(&owner),
        Snapshot::Observing {
            core: Reach::Seen,
            desktop: Reach::Seen,
            any: true
        }
    );
    owner.stop_observing();
    assert_eq!(current(&owner), Snapshot::Stopped);
    assert_eq!(fixture.lease().unwrap_err(), LeaseError::Busy);
    no_stamp(&mut owner, &first, normal(id(140), Surface::Core));
    let second = owner.begin_observing().unwrap();
    no_stamp(&mut owner, &first, normal(id(140), Surface::Core));
    assert_eq!(
        current(&owner),
        Snapshot::Observing {
            core: Reach::Unseen,
            desktop: Reach::Unseen,
            any: false
        }
    );
    assert_eq!(
        owner.observe(&second, normal(id(140), Surface::Core)),
        Effect::Observed
    );
    assert_eq!(
        current(&owner),
        Snapshot::Observing {
            core: Reach::Seen,
            desktop: Reach::Unseen,
            any: true
        }
    );
    assert!(!format!("{:?}", current(&owner)).contains("140"));
}

#[test]
fn newly_leased_owner_cannot_receive_old_events_and_status_cannot_dispatch_control() {
    let fixture = Fixture::create();
    assert!(Mapping::checked(id(140), Some(id(140))).is_none());
    let same_config = Mapping::checked(id(140), None).unwrap();
    let old = {
        let mut owner = Owner::new(fixture.lease().unwrap(), same_config);
        let first = owner.begin_observing().unwrap();
        assert_eq!(
            owner.observe(&first, normal(id(140), Surface::Core)),
            Effect::Observed
        );
        first
    };
    let mut owner = Owner::new(fixture.lease().unwrap(), same_config);
    let fresh = owner.begin_observing().unwrap();
    no_stamp(&mut owner, &old, normal(id(140), Surface::Core));
    no_stamp(&mut owner, &fresh, normal(id(270), Surface::Desktop));
    let untouched = Snapshot::Observing {
        core: Reach::Unseen,
        desktop: Reach::NotConfigured,
        any: false,
    };
    for op in [
        Method::Connect,
        Method::Disconnect,
        Method::Shutdown,
        Method::Reload,
    ] {
        assert_eq!(owner.status(op), None);
        assert_eq!(current(&owner), untouched);
    }
    assert_eq!(
        owner.observe(&fresh, normal(id(140), Surface::Core)),
        Effect::Observed
    );
    assert_eq!(
        current(&owner),
        Snapshot::Observing {
            core: Reach::Seen,
            desktop: Reach::NotConfigured,
            any: true
        }
    );
}
