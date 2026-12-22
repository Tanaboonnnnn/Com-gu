use super::*;
use rustix::io::Errno;

fn memory_queue(capacity: usize) -> (StatusHost, mpsc::Receiver<Request>) {
    let (sender, receiver) = mpsc::sync_channel(capacity);
    let host = StatusHost {
        sender: Some(sender),
        worker: None,
        credits: Arc::new(crate::Credits {
            remaining: std::sync::atomic::AtomicUsize::new(capacity),
            capacity,
        }),
    };
    (host, receiver)
}

fn take_notified(queue: &mpsc::Receiver<Request>) -> NotifiedHealthReply {
    let Request::NotifiedHealth(reply) = queue.try_recv().unwrap() else {
        panic!("expected the notified status request");
    };
    reply
}

#[test]
fn queued_snapshot_is_hidden_until_the_writer_closes_and_consumed_once() {
    let (host, queue) = memory_queue(1);
    let mut ticket = host.try_notified_health().unwrap();
    assert_eq!(ticket.try_receive(), Ok(None));
    assert!(matches!(host.try_health(), Err(HostError::Overloaded)));
    let work = take_notified(&queue);
    work.reply.try_send(LEASE_ONLY_HEALTH).unwrap();

    assert_eq!(ticket.try_receive(), Ok(None));
    drop(work);
    assert_eq!(ticket.try_receive(), Ok(Some(LEASE_ONLY_HEALTH)));
    assert_eq!(
        ticket.try_receive(),
        Err(NotificationError::AlreadyConsumed)
    );

    // The completed read end still belongs to this ticket, and therefore
    // still occupies the same credit until the ticket is actually dropped.
    assert!(matches!(host.try_health(), Err(HostError::Overloaded)));
    drop(ticket);
    assert!(host.try_health().is_ok());
}

#[test]
fn abandoned_reader_does_not_endanger_the_worker_or_release_its_credit_early() {
    let (host, queue) = memory_queue(1);
    let ticket = host.try_notified_health().unwrap();
    drop(ticket);
    assert!(matches!(host.try_health(), Err(HostError::Overloaded)));
    take_notified(&queue).finish();
    assert!(host.try_health().is_ok());
}

#[test]
fn discarded_worker_reply_closes_without_claiming_health() {
    let (host, queue) = memory_queue(1);
    let mut ticket = host.try_notified_health().unwrap();
    assert_eq!(ticket.try_receive(), Ok(None));
    drop(queue);

    let expected = NotificationError::Host(HostError::Closed);
    assert_eq!(ticket.try_receive(), Err(expected));
    assert_eq!(
        ticket.try_receive(),
        Err(NotificationError::AlreadyConsumed)
    );
    drop(ticket);
    let no_worker = host.try_notified_health();
    let closed = NotificationError::Host(HostError::Closed);
    assert!(matches!(no_worker, Err(error) if error == closed));
}

#[test]
fn eof_without_a_snapshot_cannot_turn_into_late_health() {
    let (host, queue) = memory_queue(1);
    let mut ticket = host.try_notified_health().unwrap();
    let NotifiedHealthReply {
        reply,
        _write_end: write_end,
        _worker_credit: _credit,
    } = take_notified(&queue);
    // Simulate an invalid internal ordering without any bytes in the pipe.
    drop(write_end);
    assert_eq!(ticket.try_receive(), Err(NotificationError::InvalidSignal));
    assert!(reply.try_send(LEASE_ONLY_HEALTH).is_err());
    assert_eq!(
        ticket.try_receive(),
        Err(NotificationError::AlreadyConsumed)
    );
}

#[test]
fn synchronous_and_notified_snapshots_drain_after_admission_cutoff() {
    let (host, queue) = memory_queue(2);
    let sync_ticket = host.try_health().unwrap();
    let mut notified = host.try_notified_health().unwrap();
    let drainer = host.begin_shutdown();
    assert_eq!(notified.try_receive(), Ok(None));

    let Request::Health(reply) = queue.try_recv().unwrap() else {
        panic!("expected the synchronous status request");
    };
    reply.finish(LEASE_ONLY_HEALTH);
    take_notified(&queue).finish();
    let at_end = queue.try_recv();
    assert!(matches!(at_end, Err(mpsc::TryRecvError::Disconnected)));
    assert_eq!(
        sync_ticket.wait(std::time::Duration::from_millis(10)),
        Ok(LEASE_ONLY_HEALTH)
    );
    assert_eq!(notified.try_receive(), Ok(Some(LEASE_ONLY_HEALTH)));
    assert_eq!(drainer.join(), Ok(()));
}

#[test]
fn no_allocation_before_credit_and_descriptor_failure_returns_the_reservation() {
    let (host, queue) = memory_queue(1);
    let sync_ticket = host.try_health().unwrap();
    let full = host.try_health_with_pipe(|| panic!("full mailbox must not allocate fds"));
    let overloaded = NotificationError::Host(HostError::Overloaded);
    assert!(matches!(full, Err(error) if error == overloaded));

    let Request::Health(reply) = queue.try_recv().unwrap() else {
        panic!("expected the synchronous status request");
    };
    reply.finish(LEASE_ONLY_HEALTH);
    drop(sync_ticket);

    let allocation = host.try_health_with_pipe(|| Err(Errno::MFILE));
    assert!(matches!(
        allocation,
        Err(NotificationError::SignalUnavailable)
    ));
    let after_failure = queue.try_recv();
    assert!(matches!(after_failure, Err(mpsc::TryRecvError::Empty)));
    assert!(host.try_health().is_ok());
}
