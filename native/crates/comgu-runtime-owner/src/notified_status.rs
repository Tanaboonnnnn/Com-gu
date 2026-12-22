//! Linux-only anonymous completion notification for an existing native owner.
//!
//! This is not peer admission, a new status wire, or a listener. The caller
//! owns any reactor registration and applies its existing absolute deadline.

use super::{Health, HostError, LEASE_ONLY_HEALTH, Request, Slot, StatusHost};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fd::{AsFd, BorrowedFd, OwnedFd},
    io,
    pipe::{PipeFlags, pipe_with},
};
use std::{
    os::fd::{AsRawFd, RawFd},
    sync::{Arc, mpsc},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotificationError {
    Host(HostError),
    SignalUnavailable,
    InvalidSignal,
    AlreadyConsumed,
}

/// One bounded observation and a read-only pipe end for local notification.
/// Keep this ticket alive while registered. Even after a reply is consumed,
/// its credit is retained until drop, just like ownership of the read end.
pub struct StatusNotification {
    read_end: OwnedFd,
    reply: Option<mpsc::Receiver<Health>>,
    _caller_credit: Arc<Slot>,
}

pub(super) struct NotifiedHealthReply {
    // On discard, drop the sender first and close the writer before releasing
    // the credit. Field order supplies the same guarantee as normal finish.
    reply: mpsc::SyncSender<Health>,
    _write_end: OwnedFd,
    _worker_credit: Arc<Slot>,
}

impl NotifiedHealthReply {
    pub(super) fn finish(self) {
        // Queue the snapshot before Drop closes the sole writer. No write,
        // SIGPIPE or callback can result from signalling the reader.
        let _ = self.reply.try_send(LEASE_ONLY_HEALTH);
    }
}

impl StatusHost {
    /// Use only after the caller independently confirmed the local peer.
    /// A notification is not readiness or authorization. The lease worker
    /// never receives a reactor, caller waker, read end, or executable callback.
    pub fn try_notified_health(&self) -> Result<StatusNotification, NotificationError> {
        self.try_health_with_pipe(|| pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK))
    }

    // The factory is private and runs on the requesting side, never the owner.
    // Reserve first so fd allocation is bounded even when callers race.
    fn try_health_with_pipe(
        &self,
        make_pipe: impl FnOnce() -> io::Result<(OwnedFd, OwnedFd)>,
    ) -> Result<StatusNotification, NotificationError> {
        let (sender, slot) = self.reserve_slot().map_err(NotificationError::Host)?;
        let pipe = make_pipe().map_err(|_| NotificationError::SignalUnavailable)?;
        let (read_end, write_end) = pipe;
        let (send, reply) = mpsc::sync_channel(1);
        let work = Request::NotifiedHealth(NotifiedHealthReply {
            reply: send,
            _write_end: write_end,
            _worker_credit: Arc::clone(&slot),
        });
        Self::send_reserved(sender, work).map_err(NotificationError::Host)?;
        Ok(StatusNotification {
            read_end,
            reply: Some(reply),
            _caller_credit: slot,
        })
    }
}

impl StatusNotification {
    /// After reactor delivery, check the pipe with zero timeout. Pending
    /// readiness is not a status reply. HUP without a queued value closes
    /// the operation, and an invalid or consumed notification never revives.
    pub fn try_receive(&mut self) -> Result<Option<Health>, NotificationError> {
        if self.reply.is_none() {
            return Err(NotificationError::AlreadyConsumed);
        }
        let signal = writer_closed(&self.read_end);
        if signal == Ok(false) {
            return Ok(None);
        }
        let reply = self
            .reply
            .take()
            .ok_or(NotificationError::AlreadyConsumed)?;
        signal?;
        match reply.try_recv() {
            Ok(health) => Ok(Some(health)),
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(NotificationError::Host(HostError::Closed))
            }
            Err(mpsc::TryRecvError::Empty) => Err(NotificationError::InvalidSignal),
        }
    }
}

impl AsFd for StatusNotification {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.read_end.as_fd()
    }
}

impl AsRawFd for StatusNotification {
    fn as_raw_fd(&self) -> RawFd {
        self.read_end.as_raw_fd()
    }
}

fn writer_closed(read_end: &OwnedFd) -> Result<bool, NotificationError> {
    let mut fds = [PollFd::new(read_end, PollFlags::IN)];
    let zero = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    if poll(&mut fds, Some(&zero)).map_err(|_| NotificationError::SignalUnavailable)? == 0 {
        return Ok(false);
    }
    if fds[0].revents() != PollFlags::HUP {
        // This pipe never carries bytes. Unexpected events cannot validate a
        // payload, even if a mailbox result happens to exist.
        return Err(NotificationError::InvalidSignal);
    }
    Ok(true)
}

#[cfg(test)]
mod tests;
