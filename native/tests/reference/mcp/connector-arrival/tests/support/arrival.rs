//! Synthetic developer-only observation owner. No path/credential,
//! listener, provider, command, permission, or visibility claims.
use comgu_core_mcp_admission::{Purpose, Surface};
use comgu_local_control::Method;
use comgu_profile::ProfileLease;
use std::{num::NonZeroU64, sync::Arc};

/// Only a synthetic configuration identity. It cannot represent a URL or
/// bearer string and it is absent from the exported status snapshot.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct RouteId(pub(super) NonZeroU64);

#[derive(Clone, Copy)]
pub(super) struct Mapping {
    core: RouteId,
    desktop: Option<RouteId>,
}

impl Mapping {
    pub(super) fn checked(core: RouteId, desktop: Option<RouteId>) -> Option<Self> {
        (desktop != Some(core)).then_some(Self { core, desktop })
    }

    fn id(self, surface: Surface) -> Option<RouteId> {
        match surface {
            Surface::Core => Some(self.core),
            Surface::Desktop => self.desktop,
            Surface::Gemini => None,
        }
    }
}

/// Classified by a trusted host, never deserialized from client traffic.
/// Ordinary describes an arrival, not the remote client's identity.
#[derive(Clone, Copy)]
pub(super) enum Origin {
    Ordinary,
    SelfTest,
    TunnelProbe,
    GeminiWorkspace,
}

pub(super) enum Arrival {
    Admitted {
        route: RouteId,
        surface: Surface,
        purpose: Purpose,
        origin: Origin,
    },
    NotAdmitted,
}

/// Volatile owner-issued marker with no serializable identity. Keeping a stale
/// marker keeps its allocation alive, but never retains observation authority.
pub(super) struct Generation(Arc<()>);

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum Reach {
    Seen,
    Unseen,
    NotConfigured,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum Snapshot {
    Stopped,
    Observing {
        core: Reach,
        desktop: Reach,
        any: bool,
    },
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum Effect {
    Ignored,
    Observed,
}

struct Active {
    generation: Generation,
    core: bool,
    desktop: bool,
}

pub(super) struct Owner {
    _profile_lease: ProfileLease,
    configured: Mapping,
    active: Option<Active>,
}

impl Owner {
    pub(super) fn new(lease: ProfileLease, configured: Mapping) -> Self {
        Self {
            _profile_lease: lease,
            configured,
            active: None,
        }
    }

    /// Marks the existing local fixture observation epoch. Does not start,
    /// request or own an endpoint/provider and has no public control caller.
    pub(super) fn begin_observing(&mut self) -> Option<Generation> {
        if self.active.is_some() {
            return None;
        }
        let tag = Arc::new(());
        self.active = Some(Active {
            generation: Generation(tag.clone()),
            core: false,
            desktop: false,
        });
        Some(Generation(tag))
    }

    pub(super) fn stop_observing(&mut self) {
        self.active = None;
    }

    pub(super) fn observe(&mut self, generation: &Generation, fact: Arrival) -> Effect {
        let Some(active) = self.active.as_mut() else {
            return Effect::Ignored;
        };
        let Arrival::Admitted {
            route,
            surface,
            purpose: Purpose::Mcp,
            origin: Origin::Ordinary,
        } = fact
        else {
            return Effect::Ignored;
        };
        if !Arc::ptr_eq(&active.generation.0, &generation.0)
            || self.configured.id(surface) != Some(route)
        {
            return Effect::Ignored;
        }
        match surface {
            Surface::Core => active.core = true,
            Surface::Desktop => active.desktop = true,
            Surface::Gemini => return Effect::Ignored,
        }
        Effect::Observed
    }

    /// Read-only internal projection. The local operation type is **not**
    /// authentication; a real caller must already hold Status authority.
    pub(super) fn status(&self, operation: Method) -> Option<Snapshot> {
        fn reach(configured: bool, seen: bool) -> Reach {
            match (configured, seen) {
                (false, _) => Reach::NotConfigured,
                (true, false) => Reach::Unseen,
                (true, true) => Reach::Seen,
            }
        }
        if operation != Method::Status {
            return None;
        }
        Some(match self.active.as_ref() {
            None => Snapshot::Stopped,
            Some(active) => Snapshot::Observing {
                core: reach(true, active.core),
                desktop: reach(self.configured.desktop.is_some(), active.desktop),
                any: active.core || active.desktop,
            },
        })
    }
}
