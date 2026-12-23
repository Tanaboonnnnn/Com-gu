//! Connector observations scoped to the actual Windows status worker's lease.

use super::JobReply;
use comgu_profile::{
    ApprovedDisabledConnectorDefaults, ApprovedPrepareLocalCoreMcp, ApprovedVerifyLocalCoreMcp,
    DisabledConnectorOutcome, DisabledConnectorWriteError, PrepareLocalMcpError,
    PreparedLocalCoreMcp, ProfileLease, VerifiedDisabledConnectorDefaults, VerifiedLocalCoreMcp,
    VerifyLocalMcpError,
};

/// Borrows exactly one worker lease. None of the operations can supply another
/// lease, and the retained facts cannot move out with the joined worker lease.
pub(super) struct LocalCoreConnectorOwner<'lease> {
    lease: &'lease ProfileLease,
    records: ConnectorRecords<VerifiedDisabledConnectorDefaults, PreparedLocalCoreMcp>,
}

impl<'lease> LocalCoreConnectorOwner<'lease> {
    pub(super) fn new(lease: &'lease ProfileLease) -> Self {
        Self {
            lease,
            records: ConnectorRecords::new(),
        }
    }

    pub(super) fn save_disabled(
        &mut self,
        permit: ApprovedDisabledConnectorDefaults,
        reply: JobReply<Result<DisabledConnectorOutcome, DisabledConnectorWriteError>>,
    ) {
        let record = self.lease.save_disabled_connector_defaults(permit);
        let outcome = VerifiedDisabledConnectorDefaults::outcome;
        let result = self.records.retain_disabled(record, outcome);
        reply.finish(result);
    }

    pub(super) fn prepare(
        &mut self,
        permit: ApprovedPrepareLocalCoreMcp,
        reply: JobReply<Result<(), PrepareLocalMcpError>>,
    ) {
        let lease = self.lease;
        let result = self
            .records
            .prepare_once(|| lease.prepare_local_core_mcp(permit));
        reply.finish(result);
    }

    pub(super) fn verify(
        &self,
        permit: ApprovedVerifyLocalCoreMcp,
        reply: JobReply<Result<(), VerifyLocalMcpError>>,
    ) {
        finish_verification(
            self.lease.verify_local_core_mcp(permit),
            VerifiedLocalCoreMcp::completion,
            |result| reply.finish(result),
        );
    }
}

// Different facts: a retained disabled record or this owner's successful Prepare
// neither verifies a key for a later request nor reports a usable connection.
struct ConnectorRecords<D, P> {
    disabled: Option<D>,
    prepared: Option<P>,
}

impl<D, P> ConnectorRecords<D, P> {
    fn new() -> Self {
        Self {
            disabled: None,
            prepared: None,
        }
    }

    fn retain_disabled<E, O>(
        &mut self,
        record: Result<D, E>,
        outcome: impl FnOnce(&D) -> O,
    ) -> Result<O, E> {
        let record = record?;
        let observed = outcome(&record);
        drop(self.disabled.replace(record));
        Ok(observed)
    }

    fn prepare_once(
        &mut self,
        prepare: impl FnOnce() -> Result<P, PrepareLocalMcpError>,
    ) -> Result<(), PrepareLocalMcpError> {
        if self.prepared.is_some() {
            return Err(PrepareLocalMcpError::Occupied);
        }
        self.prepared = Some(prepare()?);
        Ok(())
    }
}

// The opaque observation (including its existing retained handles) lives
// through the bounded reply, not through any later request or shutdown.
fn finish_verification<W>(
    observed: Result<W, VerifyLocalMcpError>,
    completion: impl FnOnce(&W) -> Result<(), VerifyLocalMcpError>,
    reply: impl FnOnce(Result<(), VerifyLocalMcpError>),
) {
    match observed {
        Ok(observed) => reply(completion(&observed)),
        Err(error) => reply(Err(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use comgu_profile::FirstRunRefusal;
    use std::cell::Cell;

    #[test]
    fn save_refusal_preserves_disabled_record_without_occupying_prepare() {
        let mut records = ConnectorRecords::<u8, u8>::new();
        assert_eq!(
            records.retain_disabled(Ok::<_, FirstRunRefusal>(3), |record| *record),
            Ok(3)
        );
        assert_eq!(
            records.retain_disabled(Err(FirstRunRefusal::Unsafe), |record| *record),
            Err(FirstRunRefusal::Unsafe)
        );
        assert_eq!(records.disabled, Some(3));
        assert_eq!(records.prepare_once(|| Ok(5)), Ok(()));
    }

    #[test]
    fn only_successful_prepare_blocks_another_attempt_in_the_same_owner() {
        let mut records = ConnectorRecords::<u8, u8>::new();
        let error = PrepareLocalMcpError::PublicationUnknown(FirstRunRefusal::Unavailable);
        assert_eq!(records.prepare_once(|| Err(error)), Err(error));
        assert_eq!(records.prepare_once(|| Ok(7)), Ok(()));
        assert_eq!(
            records.prepare_once(|| panic!("duplicate must not call the backend")),
            Err(PrepareLocalMcpError::Occupied)
        );
        assert_eq!(records.prepared, Some(7));
    }

    struct DropProbe<'a>(&'a Cell<bool>);

    impl Drop for DropProbe<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    #[test]
    fn verify_keeps_the_observation_through_the_reply_but_never_caches_it() {
        let error = VerifyLocalMcpError::NotVerified(FirstRunRefusal::Unsafe);
        for expected in [Ok(()), Err(error)] {
            let released = Cell::new(false);
            finish_verification(
                Ok(DropProbe(&released)),
                |_| expected,
                |result| {
                    assert_eq!(result, expected);
                    assert!(!released.get());
                },
            );
            assert!(released.get());
        }
        finish_verification(
            Err::<DropProbe<'_>, _>(error),
            |_| panic!("a refusal has no completion proof"),
            |result| assert_eq!(result, Err(error)),
        );
    }

    #[test]
    fn retirement_drops_both_facts_and_the_next_owner_starts_empty() {
        let disabled_released = Cell::new(false);
        let prepared_released = Cell::new(false);
        let mut records = ConnectorRecords::new();
        let disabled = DropProbe(&disabled_released);
        assert_eq!(
            records.retain_disabled(Ok::<_, FirstRunRefusal>(disabled), |_| ()),
            Ok(())
        );
        assert_eq!(
            records.prepare_once(|| Ok(DropProbe(&prepared_released))),
            Ok(())
        );
        assert!(!disabled_released.get());
        assert!(!prepared_released.get());
        drop(records);
        assert!(disabled_released.get());
        assert!(prepared_released.get());

        let mut next = ConnectorRecords::<u8, u8>::new();
        assert!(next.disabled.is_none());
        assert_eq!(next.prepare_once(|| Ok(9)), Ok(()));
    }
}
