//! Local/in-process, read-only projection of selected v4 Core discovery.
//!
//! This is not a listener, route, authentication boundary, readiness check,
//! permission grant, tool implementation or product capability advertisement.
//! Requests must already be bounded and shape-validated by their caller. The
//! owning adapter must provide an independently derived, effective read-only
//! catalog at startup. This module cannot load one from a profile or a request.

use super::{DrainingStatusHost, HostError, MailboxCapacity, Request as Work, StatusHost, Ticket};
use comgu_core_mcp_envelope::{
    Body, Decision, Era, Id, Method, Rejection, Reply, Request, negotiate,
};
use comgu_mcp_discovery_cache::{DesktopPlacement, EffectiveCapabilities, ExposureCache, Surface};
use comgu_profile::ProfileLease;
use std::time::Duration;

/// Explicit owner-supplied catalog bits, not authorization. These cannot be
/// set in an individual query. No command, GUI, write, or clipboard bit can
/// be represented. Selection deserves future independent policy verification.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ReadOnlyCatalog {
    pub browse: bool,
    pub read: bool,
    pub metadata: bool,
    pub search: bool,
}

impl ReadOnlyCatalog {
    fn project(self) -> EffectiveCapabilities {
        EffectiveCapabilities {
            browse: self.browse,
            read: self.read,
            metadata: self.metadata,
            search: self.search,
            ..EffectiveCapabilities::default()
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum DiscoveryObservation {
    Initialized { version: &'static str },
    ToolNames { era: Era, names: Vec<&'static str> },
}

/// Historical worker snapshot. Previously observed names do not prove a
/// tool is implemented, stays enabled, or would be allowed to run.
pub struct DiscoveryAnswer<'request> {
    pub id: Id<'request>,
    pub observation: DiscoveryObservation,
}

pub enum Submission<'request> {
    Pending(DiscoveryTicket<'request>),
    /// Negotiation rejection, no work or cache construction was admitted.
    Rejected {
        id: Option<Id<'request>>,
        reason: Rejection,
    },
    /// Not one of the two local discovery request kinds. Do not infer a
    /// wire reply, definitely not a fallback or permission to execute.
    OutsideScope,
}

/// Same bounded queue and receipt budget as health observations. The
/// request ID stays with the caller; the worker never keeps caller strings.
pub struct DiscoveryTicket<'request> {
    id: Id<'request>,
    reply: Ticket<DiscoveryObservation>,
}

impl<'request> DiscoveryTicket<'request> {
    /// Wait off the UI/event thread. Timeout discards only this observation.
    pub fn wait(self, timeout: Duration) -> Result<DiscoveryAnswer<'request>, HostError> {
        Ok(DiscoveryAnswer {
            id: self.id,
            observation: self.reply.wait(timeout)?,
        })
    }
}

/// Explicit opt-in over the same leased owner worker, not a second runtime.
pub struct CoreDiscoveryHost(StatusHost);

impl CoreDiscoveryHost {
    pub fn start(
        lease: ProfileLease,
        capacity: MailboxCapacity,
        catalog: ReadOnlyCatalog,
    ) -> Result<Self, HostError> {
        StatusHost::start_worker(
            lease,
            capacity,
            Some(WorkerCatalog::new(catalog)),
            #[cfg(all(test, target_os = "linux"))]
            None,
        )
        .map(Self)
    }

    /// Access to the observing side of the very same lifecycle/mailbox.
    #[must_use]
    pub fn status(&self) -> &StatusHost {
        &self.0
    }

    /// Only a shaped request for initialize or tools/list is considered.
    /// This checks negotiation, not trust or scope, and cannot dispatch tools.
    pub fn try_request<'request>(
        &self,
        request: Request<'request>,
    ) -> Result<Submission<'request>, HostError> {
        if !matches!(
            request.body,
            Body::Request {
                method: Method::Initialize(_) | Method::ListTools,
                ..
            }
        ) {
            return Ok(Submission::OutsideScope);
        }
        match negotiate(request) {
            Decision::Reply { id, reply } => {
                let selection = match reply {
                    Reply::Initialized { version } => Selection::Initialize(version),
                    Reply::ListTools(era) => Selection::List(era),
                    _ => return Ok(Submission::OutsideScope),
                };
                let reply = self
                    .0
                    .try_queue(|reply| Work::CoreDiscovery(selection, reply))?;
                Ok(Submission::Pending(DiscoveryTicket { id, reply }))
            }
            Decision::Reject { id, reason } => Ok(Submission::Rejected { id, reason }),
            Decision::NoBody202 | Decision::OutsideSlice => Ok(Submission::OutsideScope),
        }
    }

    /// Stops both health and discovery admission. Accepted tickets can only
    /// deliver historical observations; the lease stays held until join.
    ///
    /// ```compile_fail
    /// use comgu_runtime_owner::core_discovery::CoreDiscoveryHost;
    /// fn no_request_after_shutdown(host: CoreDiscoveryHost) {
    ///     let _ = host.begin_shutdown().try_request(todo!());
    /// }
    /// ```
    #[must_use = "join the drainer off any event/UI thread; dropping also joins"]
    pub fn begin_shutdown(self) -> DrainingStatusHost {
        self.0.begin_shutdown()
    }
}

pub(super) enum Selection {
    Initialize(&'static str),
    List(Era),
}

/// Cache lives only inside the opted-in worker. It belongs to this scope
/// lifetime; a future listener with its own lifetime needs its own cache.
pub(super) struct WorkerCatalog {
    cache: ExposureCache,
    projection: EffectiveCapabilities,
}

impl WorkerCatalog {
    fn new(catalog: ReadOnlyCatalog) -> Self {
        Self {
            cache: ExposureCache::new(DesktopPlacement::Disabled),
            projection: catalog.project(),
        }
    }

    pub(super) fn observe(&mut self, selection: Selection) -> DiscoveryObservation {
        // Legacy factory semantics: successful initialize also seeds the
        // cache. Rejected and unselected requests never reach this method.
        let snapshot = self.cache.build_for_request(Surface::Core, self.projection);
        match selection {
            Selection::Initialize(version) => DiscoveryObservation::Initialized { version },
            Selection::List(era) => DiscoveryObservation::ToolNames {
                era,
                // Four read-only booleans can advertise only read,
                // view_image, and find. The snapshot/guard object stays private.
                names: snapshot.tools().map(|tool| tool.name()).collect(),
            },
        }
    }
}
