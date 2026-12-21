#![forbid(unsafe_code)]

//! Status-only internal host. It accepts an already acquired lease by value,
//! reopens no path, and has no storage, listener, I/O request, or worker callback API.

use comgu_profile::ProfileLease;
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
    NotOpened,
}

/// Point-in-time internal observation, never proof that an old ticket is fresh.
/// Not a permission object or a report of how many records exist on disk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Health {
    pub lease: LeaseState,
    pub storage: StorageState,
}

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

struct Request {
    reply: SyncSender<Health>,
    worker_credit: Arc<Slot>,
}

pub struct StatusTicket {
    reply: Receiver<Health>,
    _caller_credit: Arc<Slot>,
}
impl StatusTicket {
    /// A bounded blocking wait for trusted internal callers, not a UI-thread API.
    /// Timeout only discards this snapshot request; it calls no native operation.
    pub fn wait(self, timeout: Duration) -> Result<Health, HostError> {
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

pub struct StatusHost {
    sender: Option<SyncSender<Request>>,
    worker: Option<JoinHandle<ProfileLease>>,
    credits: Arc<Credits>,
}
impl StatusHost {
    /// Does not select or authorize a profile. Transfers the actual ProfileLease
    /// to the only worker; callers lose ownership of the value. No path or data
    /// handle is accepted or opened after handoff.
    pub fn start(lease: ProfileLease, capacity: MailboxCapacity) -> Result<Self, HostError> {
        let (sender, receiver) = mpsc::sync_channel::<Request>(capacity.0);
        let credits = Arc::new(Credits {
            remaining: AtomicUsize::new(capacity.0),
            capacity: capacity.0,
        });
        let worker = thread::Builder::new()
            .name("comgu-status-fixture".into())
            .spawn(move || {
                let owner = lease;
                while let Ok(Request {
                    reply,
                    worker_credit,
                }) = receiver.recv()
                {
                    let observed = Health {
                        lease: LeaseState::Held,
                        storage: StorageState::NotOpened,
                    };
                    // The current observation is complete. The caller's half of
                    // the credit remains until its result is consumed or dropped.
                    drop(worker_credit);
                    let _ = reply.try_send(observed);
                }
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
        let sender = self.sender.as_ref().ok_or(HostError::Closed)?;
        let slot = Credits::take(&self.credits)?;
        let (send, reply) = mpsc::sync_channel(1);
        sender
            .try_send(Request {
                reply: send,
                worker_credit: Arc::clone(&slot),
            })
            .map_err(|error| match error {
                TrySendError::Full(_) => HostError::Overloaded,
                TrySendError::Disconnected(_) => HostError::Closed,
            })?;
        Ok(StatusTicket {
            reply,
            _caller_credit: slot,
        })
    }

    fn close(&mut self) -> Result<(), HostError> {
        drop(self.sender.take());
        if let Some(worker) = self.worker.take() {
            let owner = worker.join().map_err(|_| HostError::WorkerUnavailable)?;
            drop(owner);
        }
        Ok(())
    }

    /// Drain the bounded status queue, join, then release the returned lease.
    /// A panicking worker instead unwinds its owned lease. Blocks on the worker;
    /// do not call on a UI thread.
    pub fn shutdown(mut self) -> Result<(), HostError> {
        self.close()
    }
}
impl Drop for StatusHost {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod shutdown_order {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    use std::path::Path;
    use std::time::Instant;

    #[test]
    fn finished_worker_retains_lease_until_successful_join() {
        let base = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/fixture-cases"));
        let fixture = base.join(format!("join-order-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&fixture).unwrap();
        let identity = fs::symlink_metadata(&fixture).unwrap();
        let lease = ProfileLease::try_acquire(&fixture).unwrap();
        let lock_identity = fs::symlink_metadata(fixture.join(".v5-profile.lock")).unwrap();
        let mut host = StatusHost::start(lease, MailboxCapacity::new(1).unwrap()).unwrap();
        drop(host.sender.take());
        let start = Instant::now();
        while !host.worker.as_ref().unwrap().is_finished() {
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(1));
        }
        let blocked = matches!(
            ProfileLease::try_acquire(&fixture),
            Err(comgu_profile::LeaseError::Busy)
        );
        host.shutdown().unwrap();
        assert!(ProfileLease::try_acquire(&fixture).is_ok());
        let now = fs::symlink_metadata(&fixture).unwrap();
        assert_eq!((now.dev(), now.ino()), (identity.dev(), identity.ino()));
        let lock = fs::symlink_metadata(fixture.join(".v5-profile.lock")).unwrap();
        assert!(lock.is_file() && lock.nlink() == 1);
        assert_eq!(
            (lock.dev(), lock.ino()),
            (lock_identity.dev(), lock_identity.ino())
        );
        assert_eq!(fs::read_dir(&fixture).unwrap().count(), 1);
        fs::remove_file(fixture.join(".v5-profile.lock")).unwrap();
        fs::remove_dir(fixture).unwrap();
        assert!(
            blocked,
            "the finished but unjoined worker released the lease"
        );
    }
}
