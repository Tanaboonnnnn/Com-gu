use comgu_profile::ProfileLease;
use std::marker::PhantomData;
use std::num::NonZeroU64;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);

/// Opaque, non-zero, process-unique identity of a proven terminal owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub struct OwnerId(NonZeroU64);

impl OwnerId {
    fn allocate() -> Self {
        let raw = NEXT_OWNER.fetch_add(1, Ordering::Relaxed);
        Self(NonZeroU64::new(raw).expect("owner id counter never wraps to zero"))
    }

    pub fn get(self) -> u64 {
        self.0.get()
    }
}

/// Proof that the caller holds the live profile lease that owns a terminal engine.
///
/// The proof borrows the lease for the engine's lifetime and cannot be
/// constructed without a `ProfileLease` (or the crate's test-only constructor).
///
/// ```compile_fail
/// use comgu_profile::ProfileLease;
/// use comgu_terminal::OwnerProof;
/// fn cannot_outlive_lease(lease: ProfileLease) {
///     let proof = OwnerProof::from_profile_lease(&lease);
///     drop(lease);
///     let _ = proof.id();
/// }
/// ```
pub struct OwnerProof<'lease> {
    id: OwnerId,
    _lease: PhantomData<&'lease ProfileLease>,
    _held: Option<Arc<ProfileLease>>,
}

impl<'lease> OwnerProof<'lease> {
    /// Binds a terminal engine to the live profile lease. The lease is not
    /// discovered, created or replaced here.
    pub fn from_profile_lease(_lease: &'lease ProfileLease) -> Self {
        Self {
            id: OwnerId::allocate(),
            _lease: PhantomData,
            _held: None,
        }
    }

    pub fn id(&self) -> OwnerId {
        self.id
    }

    #[cfg(test)]
    pub(crate) fn synthetic() -> OwnerProof<'static> {
        OwnerProof {
            id: OwnerId::allocate(),
            _lease: PhantomData,
            _held: None,
        }
    }

    /// Test-only fixture proof for crates that exercise the engine without a
    /// real profile lease. Enabled only by the `test-fixture` feature, which
    /// production builds do not turn on.
    #[cfg(feature = "test-fixture")]
    #[doc(hidden)]
    pub fn fixture() -> OwnerProof<'static> {
        OwnerProof {
            id: OwnerId::allocate(),
            _lease: PhantomData,
            _held: None,
        }
    }
}

impl OwnerProof<'static> {
    /// Binds a terminal engine to a shared live profile lease. The proof keeps
    /// the lease alive until the engine is dropped, so an owner that composes
    /// several lease-bound pieces can release the lease on shutdown.
    pub fn from_shared_profile_lease(lease: Arc<ProfileLease>) -> Self {
        Self {
            id: OwnerId::allocate(),
            _lease: PhantomData,
            _held: Some(lease),
        }
    }
}

/// Opaque handle for a caller principal registered with one engine.
///
/// A session id alone is never authority: every session operation requires
/// the same registered handle that created the session.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct SessionOwner {
    pub(crate) engine: OwnerId,
    pub(crate) slot: u64,
}
