#![forbid(unsafe_code)]

//! Internal workspace lifecycle for a native owner. Status-only by default.
//!
//! The supplied profile lease was acquired by a separate trusted selector.
//! This crate never takes a path, starts a listener, or accepts an arbitrary
//! command. The opt-in Windows local Configure request consumes its sealed
//! decision for exactly one disabled connector setting record. Linux can hold the
//! admitted existing native state directory without opening its contents.
//! Opt-in Core discovery computes only catalog/negotiation observations.
//! Neither observation is permission or external readiness.

pub mod core_discovery;
#[cfg(target_os = "linux")]
pub mod notified_status;
#[cfg(target_os = "linux")]
pub mod prepared_state;

#[cfg(all(test, target_os = "linux"))]
use comgu_gemini_receipt_rules as receipt;
use comgu_profile::ProfileLease;
#[cfg(windows)]
use comgu_profile::{
    ApprovedDisabledConnectorDefaults, ApprovedPrepareLocalCoreMcp, ApprovedVerifyLocalCoreMcp,
    DisabledConnectorOutcome, DisabledConnectorWriteError, PrepareLocalMcpError,
    VerifyLocalMcpError,
};
use core_discovery::{DiscoveryObservation, Selection, WorkerCatalog};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
    mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub const MAX_CAPACITY: usize = 64;
pub const MAX_HEALTH_WAIT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostError {
    InvalidCapacity,
    InvalidTimeout,
    Overloaded,
    WorkerUnavailable,
    Closed,
    TimedOut,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MailboxCapacity(usize);
impl MailboxCapacity {
    pub fn new(size: usize) -> Result<Self, HostError> {
        if (1..=MAX_CAPACITY).contains(&size) {
            Ok(Self(size))
        } else {
            Err(HostError::InvalidCapacity)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeaseState {
    Held,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StorageState {
    /// Native runtime store, distinct from the fixed Windows local records.
    NotOpened,
}

/// Point-in-time internal observation, never proof that an old ticket is fresh.
/// Not a permission object or a report of how many records exist on disk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Health {
    pub lease: LeaseState,
    pub storage: StorageState,
}

const LEASE_ONLY_HEALTH: Health = Health {
    lease: LeaseState::Held,
    storage: StorageState::NotOpened,
};

// Charge one slot until both the worker has observed the request and the
// requester has waited for or discarded the ticket. An unread reply cannot
// grow a separate unbounded memory tier past the request capacity.
struct Credits {
    remaining: AtomicUsize,
    capacity: usize,
}
impl Credits {
    fn take(this: &Arc<Self>) -> Result<Arc<Slot>, HostError> {
        let mut seen = this.remaining.load(Ordering::Acquire);
        // Bound races rather than spinning against unbounded competing callers.
        // A contended submission can safely report backpressure before full.
        for _ in 0..4 {
            let next = seen.checked_sub(1).ok_or(HostError::Overloaded)?;
            match this
                .remaining
                .compare_exchange(seen, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return Ok(Arc::new(Slot(Arc::clone(this)))),
                Err(current) => seen = current,
            }
        }
        Err(HostError::Overloaded)
    }
}
struct Slot(Arc<Credits>);
impl Drop for Slot {
    fn drop(&mut self) {
        let previous = self.0.remaining.fetch_add(1, Ordering::Release);
        debug_assert!(previous < self.0.capacity);
    }
}

struct JobReply<T> {
    reply: SyncSender<T>,
    worker_credit: Arc<Slot>,
}

impl<T> JobReply<T> {
    fn finish(self, result: T) {
        // The worker observation is complete. The caller's part of the
        // credit remains until the result is consumed or discarded.
        drop(self.worker_credit);
        let _ = self.reply.try_send(result);
    }
}

enum Request {
    Health(JobReply<Health>),
    #[cfg(target_os = "linux")]
    NotifiedHealth(notified_status::NotifiedHealthReply),
    CoreDiscovery(Selection, JobReply<DiscoveryObservation>),
    #[cfg(windows)]
    SaveDisabledConnector {
        permit: ApprovedDisabledConnectorDefaults,
        reply: JobReply<Result<DisabledConnectorOutcome, DisabledConnectorWriteError>>,
    },
    #[cfg(windows)]
    PrepareLocalCoreMcp {
        permit: ApprovedPrepareLocalCoreMcp,
        reply: JobReply<Result<(), PrepareLocalMcpError>>,
    },
    #[cfg(windows)]
    VerifyLocalCoreMcp {
        permit: ApprovedVerifyLocalCoreMcp,
        reply: JobReply<Result<(), VerifyLocalMcpError>>,
    },
    #[cfg(all(test, target_os = "linux"))]
    FixtureLogPage {
        access: receipt::Access,
        id: receipt::JobId,
        cursor: receipt::LogCursorInput,
        reply: JobReply<Result<receipt::LogPagePlan, receipt::Error>>,
    },
}

struct Ticket<T> {
    reply: Receiver<T>,
    _caller_credit: Arc<Slot>,
}

impl<T> Ticket<T> {
    fn wait(self, timeout: Duration) -> Result<T, HostError> {
        if timeout.is_zero() || timeout > MAX_HEALTH_WAIT {
            return Err(HostError::InvalidTimeout);
        }
        self.reply
            .recv_timeout(timeout)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => HostError::TimedOut,
                RecvTimeoutError::Disconnected => HostError::Closed,
            })
    }
}

pub struct StatusTicket(Ticket<Health>);

impl StatusTicket {
    /// A bounded blocking wait for trusted internal callers, not a UI-thread API.
    /// Timeout only discards this snapshot request; it calls no native operation.
    pub fn wait(self, timeout: Duration) -> Result<Health, HostError> {
        self.0.wait(timeout)
    }
}

#[cfg(windows)]
pub struct PrepareLocalMcpTicket(Ticket<Result<(), PrepareLocalMcpError>>);

#[cfg(windows)]
impl PrepareLocalMcpTicket {
    /// Timeout is not cancellation or permission to retry a native effect.
    pub fn wait(self, timeout: Duration) -> Result<Result<(), PrepareLocalMcpError>, HostError> {
        self.0.wait(timeout)
    }
}

#[cfg(windows)]
pub struct VerifyLocalMcpTicket(Ticket<Result<(), VerifyLocalMcpError>>);

#[cfg(windows)]
impl VerifyLocalMcpTicket {
    /// Timeout is not evidence that the exact read has finished.
    pub fn wait(self, timeout: Duration) -> Result<Result<(), VerifyLocalMcpError>, HostError> {
        self.0.wait(timeout)
    }
}

#[cfg(windows)]
pub struct DisabledConnectorTicket(
    Ticket<Result<DisabledConnectorOutcome, DisabledConnectorWriteError>>,
);

#[cfg(windows)]
impl DisabledConnectorTicket {
    /// A timeout does not cancel an admitted native commit or justify a retry.
    pub fn wait(
        self,
        timeout: Duration,
    ) -> Result<Result<DisabledConnectorOutcome, DisabledConnectorWriteError>, HostError> {
        self.0.wait(timeout)
    }
}

pub struct StatusHost {
    sender: Option<SyncSender<Request>>,
    worker: Option<JoinHandle<ProfileLease>>,
    credits: Arc<Credits>,
}
impl StatusHost {
    /// Does not select or authorize a profile. Transfers the actual ProfileLease
    /// to the only worker; callers lose ownership of the value. No path or
    /// general data handle is accepted. Scoped requests retain that same lease.
    pub fn start(lease: ProfileLease, capacity: MailboxCapacity) -> Result<Self, HostError> {
        Self::start_worker(
            lease,
            capacity,
            None,
            #[cfg(all(test, target_os = "linux"))]
            None,
        )
    }

    fn start_worker(
        lease: ProfileLease,
        capacity: MailboxCapacity,
        catalog: Option<WorkerCatalog>,
        #[cfg(all(test, target_os = "linux"))] fixture: Option<receipt::Registry>,
    ) -> Result<Self, HostError> {
        Self::spawn_worker(
            lease,
            capacity,
            catalog,
            #[cfg(target_os = "linux")]
            None,
            #[cfg(all(test, target_os = "linux"))]
            fixture,
        )
    }

    fn spawn_worker(
        lease: ProfileLease,
        capacity: MailboxCapacity,
        mut catalog: Option<WorkerCatalog>,
        #[cfg(target_os = "linux")] preparation: Option<prepared_state::AdmissionSender>,
        #[cfg(all(test, target_os = "linux"))] fixture: Option<receipt::Registry>,
    ) -> Result<Self, HostError> {
        let (sender, receiver) = mpsc::sync_channel::<Request>(capacity.0);
        let credits = Arc::new(Credits {
            remaining: AtomicUsize::new(capacity.0),
            capacity: capacity.0,
        });
        let worker = thread::Builder::new()
            .name("comgu-status-owner".into())
            .spawn(move || {
                let owner = lease;
                #[cfg(windows)]
                let mut connector_record = None;
                #[cfg(windows)]
                let mut prepared_core_record = None;
                #[cfg(target_os = "linux")]
                let prepared = prepared_state::prepare_mailbox(&owner, preparation);
                #[cfg(target_os = "linux")]
                if matches!(&prepared, prepared_state::MailboxPreparation::Refused) {
                    drop(prepared);
                    return owner;
                }
                while let Ok(request) = receiver.recv() {
                    match request {
                        Request::Health(reply) => reply.finish(LEASE_ONLY_HEALTH),
                        #[cfg(target_os = "linux")]
                        Request::NotifiedHealth(reply) => reply.finish(),
                        Request::CoreDiscovery(selection, reply) => {
                            if let Some(catalog) = catalog.as_mut() {
                                reply.finish(catalog.observe(selection));
                            }
                        }
                        #[cfg(windows)]
                        Request::SaveDisabledConnector { permit, reply } => {
                            let result = owner.save_disabled_connector_defaults(permit);
                            let outcome = result.map(|record| {
                                let outcome = record.outcome();
                                connector_record = Some(record);
                                outcome
                            });
                            reply.finish(outcome);
                        }
                        #[cfg(windows)]
                        Request::PrepareLocalCoreMcp { permit, reply } => {
                            let result = if prepared_core_record.is_some() {
                                Err(PrepareLocalMcpError::Occupied)
                            } else {
                                owner.prepare_local_core_mcp(permit).map(|record| {
                                    prepared_core_record = Some(record);
                                })
                            };
                            reply.finish(result);
                        }
                        #[cfg(windows)]
                        Request::VerifyLocalCoreMcp { permit, reply } => {
                            match owner.verify_local_core_mcp(permit) {
                                Ok(observed) => reply.finish(observed.completion()),
                                Err(error) => reply.finish(Err(error)),
                            }
                        }
                        #[cfg(all(test, target_os = "linux"))]
                        Request::FixtureLogPage {
                            access,
                            id,
                            cursor,
                            reply,
                        } => {
                            // The only supplied rows and ranges are test data. Neither the
                            // health wire nor a shipped owner can submit this request.
                            let result = fixture
                                .as_ref()
                                .ok_or(receipt::Error::Unavailable)
                                .and_then(|registry| {
                                    registry.plan_log_page(
                                        access,
                                        id,
                                        || cursor,
                                        |binding| binding.retained(7, 9),
                                    )
                                });
                            reply.finish(result);
                        }
                    }
                }
                #[cfg(target_os = "linux")]
                drop(prepared);
                #[cfg(windows)]
                drop(connector_record);
                owner
            })
            .map_err(|_| HostError::WorkerUnavailable)?;
        Ok(Self {
            sender: Some(sender),
            worker: Some(worker),
            credits,
        })
    }

    /// Bounded, nonblocking status submission. No sender or arbitrary closure
    /// is exposed, so shutdown cannot wait on a detached command handler.
    pub fn try_health(&self) -> Result<StatusTicket, HostError> {
        self.try_queue(Request::Health).map(StatusTicket)
    }

    /// The actual native Core window approves this new one-shot action.
    #[cfg(windows)]
    pub fn try_prepare_local_core_mcp(
        &self,
        permit: ApprovedPrepareLocalCoreMcp,
    ) -> Result<PrepareLocalMcpTicket, HostError> {
        self.try_queue(|reply| Request::PrepareLocalCoreMcp { permit, reply })
            .map(PrepareLocalMcpTicket)
    }

    /// One affirmative native read-only verification, never credential use.
    #[cfg(windows)]
    pub fn try_verify_local_core_mcp(
        &self,
        permit: ApprovedVerifyLocalCoreMcp,
    ) -> Result<VerifyLocalMcpTicket, HostError> {
        self.try_queue(|reply| Request::VerifyLocalCoreMcp { permit, reply })
            .map(VerifyLocalMcpTicket)
    }

    /// Only the private native foreground window issues the one-shot permit.
    #[cfg(windows)]
    pub fn try_save_disabled_connector(
        &self,
        permit: ApprovedDisabledConnectorDefaults,
    ) -> Result<DisabledConnectorTicket, HostError> {
        self.try_queue(|reply| Request::SaveDisabledConnector { permit, reply })
            .map(DisabledConnectorTicket)
    }

    // Only the closed set of typed requests above can use this mailbox.
    fn try_queue<T>(
        &self,
        request: impl FnOnce(JobReply<T>) -> Request,
    ) -> Result<Ticket<T>, HostError> {
        let (sender, slot) = self.reserve_slot()?;
        let (send, reply) = mpsc::sync_channel(1);
        Self::send_reserved(
            sender,
            request(JobReply {
                reply: send,
                worker_credit: Arc::clone(&slot),
            }),
        )?;
        Ok(Ticket {
            reply,
            _caller_credit: slot,
        })
    }

    fn reserve_slot(&self) -> Result<(&SyncSender<Request>, Arc<Slot>), HostError> {
        let sender = self.sender.as_ref().ok_or(HostError::Closed)?;
        Ok((sender, Credits::take(&self.credits)?))
    }

    fn send_reserved(sender: &SyncSender<Request>, request: Request) -> Result<(), HostError> {
        sender.try_send(request).map_err(|error| match error {
            TrySendError::Full(_) => HostError::Overloaded,
            TrySendError::Disconnected(_) => HostError::Closed,
        })
    }

    /// Stop admitting new requests and take the join responsibility.
    ///
    /// Access to the live host is consumed; accepted tickets still yield
    /// bounded historical worker snapshots. This transition does not wait
    /// for the worker, but dropping the returned drainer does wait.
    ///
    /// ```compile_fail
    /// use comgu_runtime_owner::StatusHost;
    /// fn no_new_status_after_cutoff(host: StatusHost) {
    ///     let until_join = host.begin_shutdown();
    ///     let _ = until_join.try_health();
    /// }
    /// ```
    #[must_use = "join the drainer off any event/UI thread; dropping also joins"]
    pub fn begin_shutdown(mut self) -> DrainingStatusHost {
        drop(self.sender.take());
        DrainingStatusHost {
            worker: self.worker.take(),
        }
    }

    /// Drain the bounded queue, join, then release the returned lease.
    /// A panicking worker instead unwinds its own lease. Blocks, so call this
    /// only on an appropriate owner thread.
    pub fn shutdown(self) -> Result<(), HostError> {
        self.begin_shutdown().join()
    }
}

impl Drop for StatusHost {
    fn drop(&mut self) {
        drop(self.sender.take());
        let _ = join_worker(&mut self.worker);
    }
}

/// Cut-off owner state with no status admission or access to the lease,
/// mailbox, or worker. One serialized successful join releases the actual
/// lease afterward, even if the worker had already finished draining.
pub struct DrainingStatusHost {
    worker: Option<JoinHandle<ProfileLease>>,
}

impl DrainingStatusHost {
    /// Consume the drainer and join before dropping the returned lease.
    /// This is not a wall-clock deadline; run it off any event/UI thread.
    pub fn join(mut self) -> Result<(), HostError> {
        join_worker(&mut self.worker)
    }
}

impl Drop for DrainingStatusHost {
    fn drop(&mut self) {
        let _ = join_worker(&mut self.worker);
    }
}

fn join_worker(worker: &mut Option<JoinHandle<ProfileLease>>) -> Result<(), HostError> {
    if let Some(worker) = worker.take() {
        let _lease = worker.join().map_err(|_| HostError::WorkerUnavailable)?;
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
