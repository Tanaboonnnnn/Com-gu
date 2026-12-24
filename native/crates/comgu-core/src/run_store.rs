//! Single-owner transaction boundary for app Durable Run state and clocks.
//!
//! The caller must bind the verified actor and operation evidence to the request.
//! The sink must prove durability or classify uncertainty. This module does not
//! open storage, authorize requests, decode legacy records, record operation IDs,
//! or run/replay actions.

use std::collections::BTreeSet;

use crate::durable_run::{Event, Rejection, State, expired_state, transition};

/// Existing native SQLite byte limit for each persisted run ID or owner ID.
pub const MAX_PERSISTED_IDENTITY_BYTES: usize = 16_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRecord {
    pub id: String,
    pub owner: String,
    pub state: State,
    pub updated_at: u64,
    pub lease_expires_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveError {
    /// The durable backend proves that the proposed snapshot was not published.
    NotWritten,
    /// The outcome is unknown. Stop serving until the store is reopened/reconciled.
    Unknown,
}

/// A projection-only change prepared by the store; identities and order cannot change.
#[derive(Clone, Copy)]
pub struct RunUpdate {
    position: usize,
    state: State,
    updated_at: u64,
    lease_expires_at: u64,
}

impl RunUpdate {
    /// Locate the predecessor in the store's still-unpublished baseline.
    pub fn parts(self) -> (usize, State, u64, u64) {
        (
            self.position,
            self.state,
            self.updated_at,
            self.lease_expires_at,
        )
    }

    fn apply(self, records: &mut [RunRecord]) {
        let record = &mut records[self.position];
        record.state = self.state;
        record.updated_at = self.updated_at;
        record.lease_expires_at = self.lease_expires_at;
    }
}

pub trait SnapshotSink {
    fn save(&mut self, records: &[RunRecord]) -> Result<(), SaveError>;

    /// None requests the original full snapshot path and must perform no write.
    /// Only a sink that already knows its baseline may opt in. An attempted
    /// transaction must return Some, including uncertain outcomes; never retry.
    fn try_save_updates(
        &mut self,
        _before: &[RunRecord],
        _updates: &[RunUpdate],
    ) -> Option<Result<(), SaveError>> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Unavailable,
    NotFound,
    InvalidSnapshot,
    InvalidClock,
    Rejected(Rejection),
    Save(SaveError),
}

/// Redacted observation of the last accepted app Durable Run record only.
/// Nothing here is a running process, lease readback or scheduling authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HistoricalRunStatus {
    /// The recorded state was Running or Waiting. No current liveness is known.
    ActiveUnverified,
    RecordedSuspended,
    RecordedNeedsReconciliation,
    RecordedCompleted,
    RecordedCancelled,
}

pub struct RunStore<S> {
    records: Vec<RunRecord>,
    sink: S,
    uncertain: bool,
}

impl<S: SnapshotSink> RunStore<S> {
    pub fn from_snapshot(records: Vec<RunRecord>, sink: S) -> Result<Self, Error> {
        let mut ids = BTreeSet::new();
        if records
            .iter()
            .any(|r| r.id.is_empty() || r.owner.is_empty() || !ids.insert(r.id.as_str()))
        {
            return Err(Error::InvalidSnapshot);
        }
        Ok(Self {
            records,
            sink,
            uncertain: false,
        })
    }

    pub fn observe(&self, id: &str) -> Result<Option<&RunRecord>, Error> {
        self.ensure_available()?;
        Ok(self.records.iter().find(|r| r.id == id))
    }

    /// For an already scoped internal owner of this store. The adapter must
    /// independently authenticate the actor and bind the store to its profile
    /// before supplying the exact owner ID. Matching strings do not make this
    /// authorization or establish profile ownership.
    ///
    /// Missing, wrong-owner and unpersistable selectors have the same empty
    /// result. An uncertain save disables this view just like the full view.
    /// No storage access, lease recovery or replay is triggered by this query.
    pub fn observe_historical_status(
        &self,
        id: &str,
        owner: &str,
    ) -> Result<Option<HistoricalRunStatus>, Error> {
        self.ensure_available()?;
        if [id, owner]
            .into_iter()
            .any(|value| value.is_empty() || value.len() > MAX_PERSISTED_IDENTITY_BYTES)
        {
            return Ok(None);
        }

        Ok(self
            .records
            .iter()
            .find(|record| record.id == id && record.owner == owner)
            .map(|record| match record.state {
                State::Running | State::Waiting => HistoricalRunStatus::ActiveUnverified,
                State::Suspended => HistoricalRunStatus::RecordedSuspended,
                State::NeedsReconciliation => HistoricalRunStatus::RecordedNeedsReconciliation,
                State::Completed => HistoricalRunStatus::RecordedCompleted,
                State::Cancelled => HistoricalRunStatus::RecordedCancelled,
            }))
    }

    pub fn advance(
        &mut self,
        id: &str,
        actor: &str,
        event: Event,
        now: u64,
        lease_ms: u64,
    ) -> Result<(), Error> {
        self.ensure_available()?;
        let position = self
            .records
            .iter()
            .position(|r| r.id == id)
            .ok_or(Error::NotFound)?;
        let current = &self.records[position];
        let state =
            transition(current.state, actor == current.owner, event).map_err(Error::Rejected)?;
        // Persisted timestamps use wall time. An OS clock correction must not
        // block an owner from cancelling or strand the rest of a due batch.
        let expires_at = now.checked_add(lease_ms).ok_or(Error::InvalidClock)?;
        self.publish(&[RunUpdate {
            position,
            state,
            updated_at: now,
            lease_expires_at: expires_at,
        }])
    }

    pub fn recover_leases(&mut self, now: u64) -> Result<(), Error> {
        self.ensure_available()?;
        let update = |r: &RunRecord| {
            if now < r.lease_expires_at
                || !matches!(r.state, State::Running | State::Waiting | State::Suspended)
            {
                return None;
            }
            let state = expired_state(r.state, r.lease_expires_at, now);
            (state != r.state || r.updated_at != now).then_some(state)
        };
        // No new snapshot to publish if the exact state and observation time
        // were already recorded. A different observation time still updates
        // eligible suspended rows, including after a wall-clock correction.
        let updates: Vec<_> = self
            .records
            .iter()
            .enumerate()
            .filter_map(|(position, record)| {
                Some(RunUpdate {
                    position,
                    state: update(record)?,
                    updated_at: now,
                    lease_expires_at: record.lease_expires_at,
                })
            })
            .collect();
        if updates.is_empty() {
            return Ok(());
        }
        self.publish(&updates)
    }

    fn ensure_available(&self) -> Result<(), Error> {
        if self.uncertain {
            Err(Error::Unavailable)
        } else {
            Ok(())
        }
    }

    fn publish(&mut self, updates: &[RunUpdate]) -> Result<(), Error> {
        let result = match self.sink.try_save_updates(&self.records, updates) {
            Some(result) => result,
            None => {
                let mut staged = self.records.clone();
                for update in updates {
                    update.apply(&mut staged);
                }
                self.sink.save(&staged)
            }
        };
        match result {
            Ok(()) => {
                for update in updates {
                    update.apply(&mut self.records);
                }
                Ok(())
            }
            Err(error) => {
                if error == SaveError::Unknown {
                    self.uncertain = true;
                }
                Err(Error::Save(error))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    type Receipt = (Vec<Vec<RunRecord>>, Option<SaveError>);
    #[derive(Clone, Default)]
    struct TestSink(Rc<RefCell<Receipt>>);
    impl SnapshotSink for TestSink {
        fn save(&mut self, records: &[RunRecord]) -> Result<(), SaveError> {
            let mut receipt = self.0.borrow_mut();
            if let Some(error) = receipt.1.take() {
                return Err(error);
            }
            receipt.0.push(records.to_vec());
            Ok(())
        }
    }

    fn row(state: State) -> RunRecord {
        RunRecord {
            id: "fixture-run".into(),
            owner: "owner".into(),
            state,
            updated_at: 2,
            lease_expires_at: 10,
        }
    }

    #[test]
    fn publishes_only_a_proven_snapshot_and_rejects_wrong_owner_without_io() {
        let sink = TestSink::default();
        let mut store = RunStore::from_snapshot(vec![row(State::Running)], sink.clone()).unwrap();
        assert_eq!(
            store.advance("fixture-run", "other", Event::Cancel, 3, 10),
            Err(Error::Rejected(Rejection::WrongOwner))
        );
        assert!(sink.0.borrow().0.is_empty());
        sink.0.borrow_mut().1 = Some(SaveError::NotWritten);
        assert_eq!(
            store.advance("fixture-run", "owner", Event::Wait, 3, 10),
            Err(Error::Save(SaveError::NotWritten))
        );
        assert_eq!(
            store.observe("fixture-run").unwrap(),
            Some(&row(State::Running))
        );
        store
            .advance("fixture-run", "owner", Event::Wait, 3, 10)
            .unwrap();
        let receipt = sink.0.borrow();
        let committed = &receipt.0[0][0];
        assert_eq!(
            (
                committed.state,
                committed.updated_at,
                committed.lease_expires_at
            ),
            (State::Waiting, 3, 13)
        );
        assert_eq!(store.observe("fixture-run").unwrap(), Some(committed));
    }

    #[test]
    fn historical_status_matches_exact_owner_and_never_exposes_recorded_active_as_live() {
        let mut rows = Vec::new();
        let expected = [
            (
                "working",
                State::Running,
                HistoricalRunStatus::ActiveUnverified,
            ),
            (
                "waiting",
                State::Waiting,
                HistoricalRunStatus::ActiveUnverified,
            ),
            (
                "suspended",
                State::Suspended,
                HistoricalRunStatus::RecordedSuspended,
            ),
            (
                "reconcile",
                State::NeedsReconciliation,
                HistoricalRunStatus::RecordedNeedsReconciliation,
            ),
            (
                "finished",
                State::Completed,
                HistoricalRunStatus::RecordedCompleted,
            ),
            (
                "cancelled",
                State::Cancelled,
                HistoricalRunStatus::RecordedCancelled,
            ),
        ];
        for (id, state, _) in expected {
            let mut record = row(state);
            record.id = id.into();
            rows.push(record);
        }
        let sink = TestSink::default();
        let store = RunStore::from_snapshot(rows, sink.clone()).unwrap();
        for (id, _, status) in expected {
            assert_eq!(
                store.observe_historical_status(id, "owner"),
                Ok(Some(status))
            );
            assert_eq!(store.observe_historical_status(id, "Owner"), Ok(None));
        }
        assert_eq!(
            store.observe_historical_status("unknown", "owner"),
            Ok(None)
        );
        assert_eq!(store.observe_historical_status("working", ""), Ok(None));
        assert_eq!(store.observe_historical_status("", "owner"), Ok(None));
        assert!(
            sink.0.borrow().0.is_empty(),
            "status must not write a snapshot"
        );
    }

    #[test]
    fn historical_lookup_admits_exact_persisted_byte_limit_without_trimming_or_truncation() {
        let mut boundary = row(State::Completed);
        boundary.id = "x".repeat(16_000);
        boundary.owner = "🐝".repeat(4_000);
        let mut oversized_id = row(State::Cancelled);
        oversized_id.id = format!("{}x", boundary.id);
        let mut oversized_owner = row(State::Waiting);
        oversized_owner.id = "non-persistable".into();
        oversized_owner.owner = format!("{}x", boundary.owner);
        let store = RunStore::from_snapshot(
            vec![
                boundary.clone(),
                oversized_id.clone(),
                oversized_owner.clone(),
            ],
            TestSink::default(),
        )
        .unwrap();
        assert_eq!(
            store.observe_historical_status(&boundary.id, &boundary.owner),
            Ok(Some(HistoricalRunStatus::RecordedCompleted))
        );
        assert_eq!(
            store.observe_historical_status(&oversized_id.id, &oversized_id.owner),
            Ok(None)
        );
        assert_eq!(
            store.observe_historical_status(&oversized_owner.id, &oversized_owner.owner),
            Ok(None)
        );
    }

    #[test]
    fn unknown_write_disables_observation_and_mutation_until_reopen() {
        let sink = TestSink::default();
        sink.0.borrow_mut().1 = Some(SaveError::Unknown);
        let mut store = RunStore::from_snapshot(vec![row(State::Running)], sink.clone()).unwrap();
        assert_eq!(
            store.advance("fixture-run", "owner", Event::Complete, 3, 10),
            Err(Error::Save(SaveError::Unknown))
        );
        assert_eq!(store.observe("fixture-run"), Err(Error::Unavailable));
        assert_eq!(
            store.observe_historical_status("fixture-run", "owner"),
            Err(Error::Unavailable)
        );
        assert_eq!(
            store.observe_historical_status("unknown", "other"),
            Err(Error::Unavailable)
        );
        assert_eq!(store.recover_leases(2), Err(Error::Unavailable));
        assert_eq!(store.recover_leases(11), Err(Error::Unavailable));
        assert_eq!(
            store.advance("fixture-run", "owner", Event::Complete, 4, 10),
            Err(Error::Unavailable)
        );
        assert!(sink.0.borrow().0.is_empty());
    }

    #[test]
    fn recovery_persists_expired_metadata_even_for_already_suspended_rows() {
        let sink = TestSink::default();
        let mut ambiguous = row(State::NeedsReconciliation);
        ambiguous.id = "unresolved".into();
        let mut store =
            RunStore::from_snapshot(vec![row(State::Suspended), ambiguous.clone()], sink.clone())
                .unwrap();
        store.recover_leases(15).unwrap();
        let receipt = sink.0.borrow();
        assert_eq!(receipt.0.len(), 1);
        assert_eq!(
            (
                receipt.0[0][0].state,
                receipt.0[0][0].updated_at,
                receipt.0[0][0].lease_expires_at
            ),
            (State::Suspended, 15, 10)
        );
        assert_eq!(store.observe("unresolved").unwrap(), Some(&ambiguous));
    }

    #[test]
    fn identical_recovery_observation_does_not_publish_again() {
        let sink = TestSink::default();
        let mut already_recorded = row(State::Suspended);
        already_recorded.id = "already-recorded".into();
        already_recorded.updated_at = 15;
        let original_running = row(State::Running);
        let mut store = RunStore::from_snapshot(
            vec![already_recorded.clone(), original_running.clone()],
            sink.clone(),
        )
        .unwrap();

        store.recover_leases(15).unwrap();
        let mut recovered = original_running;
        recovered.state = State::Suspended;
        recovered.updated_at = 15;
        assert_eq!(
            &sink.0.borrow().0[..],
            &[vec![already_recorded.clone(), recovered.clone()]]
        );

        store.recover_leases(15).unwrap();
        assert_eq!(sink.0.borrow().0.len(), 1);
        assert_eq!(store.observe(&recovered.id).unwrap(), Some(&recovered));
        assert_eq!(
            store.observe(&already_recorded.id).unwrap(),
            Some(&already_recorded)
        );
    }

    #[test]
    fn refuses_duplicate_or_empty_identity_and_unrepresentable_lease() {
        assert!(matches!(
            RunStore::from_snapshot(
                vec![row(State::Running), row(State::Waiting)],
                TestSink::default()
            ),
            Err(Error::InvalidSnapshot)
        ));
        let mut bad = row(State::Running);
        bad.owner.clear();
        assert!(matches!(
            RunStore::from_snapshot(vec![bad], TestSink::default()),
            Err(Error::InvalidSnapshot)
        ));
        let mut store =
            RunStore::from_snapshot(vec![row(State::Running)], TestSink::default()).unwrap();
        assert_eq!(
            store.advance("fixture-run", "owner", Event::Renew, u64::MAX, 1),
            Err(Error::InvalidClock)
        );
    }
    #[test]
    fn owner_can_cancel_after_wall_clock_rolls_back() {
        let sink = TestSink::default();
        let mut store = RunStore::from_snapshot(vec![row(State::Waiting)], sink.clone()).unwrap();
        store
            .advance("fixture-run", "owner", Event::Cancel, 1, 10)
            .unwrap();
        let receipt = sink.0.borrow();
        let completed = &receipt.0[0][0];
        assert_eq!(
            (completed.state, completed.updated_at),
            (State::Cancelled, 1)
        );
    }

    #[test]
    fn future_timestamp_after_clock_rollback_does_not_abort_mixed_expiry_batch() {
        let sink = TestSink::default();
        let mut suspended = row(State::Suspended);
        suspended.updated_at = 20;
        let mut waiting = row(State::Waiting);
        waiting.id = "other".into();
        let mut store = RunStore::from_snapshot(vec![suspended, waiting], sink.clone()).unwrap();
        store.recover_leases(15).unwrap();
        let receipt = sink.0.borrow();
        assert_eq!(receipt.0.len(), 1);
        assert_eq!(receipt.0[0].len(), 2);
        assert!(
            receipt.0[0]
                .iter()
                .all(|r| r.state == State::Suspended && r.updated_at == 15)
        );
    }
}
