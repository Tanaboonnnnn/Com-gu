//! Ordered Gemini receipt mutations inside an already admitted owner transaction.
//! This module does not open a database, initialize a schema or authorize access.

use comgu_gemini_receipt_rules::{Change, MAX_RECEIPTS, StoredReceipt};
use rusqlite::{Connection, ToSql, Transaction, params_from_iter};

const INSERT: &str = "INSERT INTO main.gemini_receipts_v5
    (id, scope, request_key, fingerprint, state, code, created, updated)
    SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8
    WHERE NOT EXISTS (
        SELECT 1 FROM main.gemini_receipts_v5
        WHERE id = ?1 OR (scope = ?2 AND request_key = ?3)
    )";

macro_rules! full_predecessor {
    () => {
        "id = ?1 AND scope = ?2 AND request_key = ?3 AND fingerprint = ?4
         AND state = ?5 AND code IS ?6 AND created = ?7 AND updated = ?8"
    };
}

const REMOVE: &str = concat!(
    "DELETE FROM main.gemini_receipts_v5 WHERE ",
    full_predecessor!()
);
const UPDATE: &str = concat!(
    "UPDATE main.gemini_receipts_v5 SET state = ?9, code = ?10, updated = ?11 WHERE ",
    full_predecessor!()
);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReceiptBatchError {
    /// SQLite had no active outer transaction. No batch was started.
    NoOuterTransaction,
    /// The batch exceeded its bound, or its nested writes were rolled back.
    Rejected,
    /// A transaction boundary failed; discard the outer transaction and reconcile.
    Uncertain,
}

/// Stage an exact ordered receipt batch in the caller's still-active transaction.
///
/// The trusted storage owner must already have admitted the v5 database and its
/// schema/sidecars, with no schema triggers or virtual table and an exclusive
/// owner lease. This is not an admission check and does not support opening or
/// migrating a legacy database. The v5 row contract is fixed-size BLOB keys/ID,
/// the exact wire-state TEXT spelling and bounded INTEGER/null values, with a
/// unique ID and a separate unique (scope, request_key) index.
///
/// Success only releases an inner savepoint. The caller must separately commit
/// the outer transaction and bind that verified result to the exact owner and
/// plan. On any error, do not commit or acknowledge the plan. In particular,
/// unspecified rollback/release outcomes are not permission to retry a write.
pub fn stage_receipt_changes(
    transaction: &mut Transaction<'_>,
    changes: &[Change],
) -> Result<(), ReceiptBatchError> {
    // A SAVEPOINT on an autocommit connection could unexpectedly be the
    // transaction itself. Reject a stale wrapper before calling SQLite RELEASE.
    if transaction.is_autocommit() {
        return Err(ReceiptBatchError::NoOuterTransaction);
    }
    // A single plan can prune up to MAX_RECEIPTS rows and then insert one.
    if changes.len() > MAX_RECEIPTS + 1 {
        return Err(ReceiptBatchError::Rejected);
    }
    let savepoint = transaction
        .savepoint()
        .map_err(|_| ReceiptBatchError::Uncertain)?;
    if changes
        .iter()
        .any(|change| !apply_change(&savepoint, *change))
    {
        // The pinned rusqlite default finishes with ROLLBACK TO plus RELEASE;
        // unlike Drop, it reports a failure of either transaction step.
        savepoint
            .finish()
            .map_err(|_| ReceiptBatchError::Uncertain)?;
        return Err(ReceiptBatchError::Rejected);
    }
    savepoint.commit().map_err(|_| ReceiptBatchError::Uncertain)
}

struct Columns {
    id: [u8; 16],
    scope: [u8; 32],
    request: [u8; 32],
    fingerprint: [u8; 32],
    state: &'static str,
    code: Option<i64>,
    created: i64,
    updated: i64,
}

impl Columns {
    fn from_receipt(receipt: StoredReceipt) -> Self {
        let key = receipt.key();
        let view = receipt.view();
        // StoredReceipt bounds both timestamps to the JS-safe integer range.
        Self {
            id: receipt.id().bytes(),
            scope: key.scope.storage_bytes(),
            request: key.request.storage_bytes(),
            fingerprint: receipt.fingerprint().storage_bytes(),
            state: view.state.wire(),
            code: view.exit_code.map(|code| code.get()),
            created: view.created_at.get() as i64,
            updated: view.updated_at.get() as i64,
        }
    }

    fn params(&self) -> [&dyn ToSql; 8] {
        [
            &self.id,
            &self.scope,
            &self.request,
            &self.fingerprint,
            &self.state,
            &self.code,
            &self.created,
            &self.updated,
        ]
    }
}

fn apply_change(connection: &Connection, change: Change) -> bool {
    let changed = match change {
        Change::Upsert {
            before: None,
            after,
        } => connection.execute(INSERT, Columns::from_receipt(after).params()),
        Change::Upsert {
            before: Some(before),
            after,
        } => {
            let before = Columns::from_receipt(before);
            let after = Columns::from_receipt(after);
            if before.id != after.id
                || before.scope != after.scope
                || before.request != after.request
                || before.fingerprint != after.fingerprint
                || before.created != after.created
            {
                return false;
            }
            let new_values: [&dyn ToSql; 3] = [&after.state, &after.code, &after.updated];
            connection.execute(
                UPDATE,
                params_from_iter(before.params().into_iter().chain(new_values)),
            )
        }
        Change::Remove { before } => {
            connection.execute(REMOVE, Columns::from_receipt(before).params())
        }
    };
    changed.is_ok_and(|rows| rows == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use comgu_gemini_receipt_rules::{
        ExitCode, Fingerprint, JobId, Millis, ReceiptKey, RequestKey, ScopeKey, WireState,
    };
    use rusqlite::OptionalExtension;

    fn database() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE main.gemini_receipts_v5(
                id BLOB NOT NULL PRIMARY KEY CHECK(length(id) = 16),
                scope BLOB NOT NULL CHECK(length(scope) = 32),
                request_key BLOB NOT NULL CHECK(length(request_key) = 32),
                fingerprint BLOB NOT NULL CHECK(length(fingerprint) = 32),
                state TEXT NOT NULL,
                code INTEGER,
                created INTEGER NOT NULL,
                updated INTEGER NOT NULL,
                UNIQUE(scope, request_key)
            ) STRICT;",
        )
        .unwrap();
        db
    }

    fn receipt(id: u8, scope: u8, request: u8) -> StoredReceipt {
        StoredReceipt::for_recovery(
            ReceiptKey {
                scope: ScopeKey::from_bridge([scope; 32]),
                request: RequestKey::from_bridge([request; 32]),
            },
            JobId::from_bytes([id; 16]),
            Fingerprint::from_bridge([1; 32]),
            WireState::Cancelled,
            None,
            Millis::new(10).unwrap(),
            Millis::new(20).unwrap(),
        )
        .unwrap()
    }

    fn insert(after: StoredReceipt) -> Change {
        Change::Upsert {
            before: None,
            after,
        }
    }

    fn count(db: &Connection) -> i64 {
        let sql = "SELECT count(*) FROM main.gemini_receipts_v5";
        db.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn state(db: &Connection, id: JobId) -> Option<(String, Option<i64>, i64)> {
        db.query_row(
            "SELECT state, code, updated FROM main.gemini_receipts_v5 WHERE id = ?1",
            [id.bytes()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .unwrap()
    }

    #[test]
    fn ordered_rows_are_staged_without_committing_the_outer_transaction() {
        let mut db = database();
        let first = receipt(1, 2, 3);
        let replacement = StoredReceipt::for_recovery(
            first.key(),
            first.id(),
            first.fingerprint(),
            WireState::Failed,
            ExitCode::new(-9),
            first.view().created_at,
            Millis::new(30).unwrap(),
        )
        .unwrap();
        let last = receipt(4, 2, 3);
        let mut tx = db.transaction().unwrap();
        stage_receipt_changes(
            &mut tx,
            &[
                insert(first),
                Change::Upsert {
                    before: Some(first),
                    after: replacement,
                },
            ],
        )
        .unwrap();
        assert_eq!(
            state(&tx, first.id()),
            Some(("failed".into(), Some(-9), 30))
        );
        stage_receipt_changes(
            &mut tx,
            &[
                Change::Remove {
                    before: replacement,
                },
                insert(last),
            ],
        )
        .unwrap();
        assert_eq!(state(&tx, first.id()), None);
        assert_eq!(state(&tx, last.id()), Some(("cancelled".into(), None, 20)));
        assert!(!tx.is_autocommit());
        tx.rollback().unwrap();
        assert_eq!(count(&db), 0);
    }

    #[test]
    fn either_unique_conflict_rolls_back_the_earlier_batch_deletion() {
        let mut db = database();
        let victim = receipt(1, 1, 1);
        let retained = receipt(2, 1, 2);
        let mut tx = db.transaction().unwrap();
        stage_receipt_changes(&mut tx, &[insert(victim), insert(retained)]).unwrap();
        for duplicate in [receipt(2, 9, 9), receipt(9, 1, 2)] {
            assert_eq!(
                stage_receipt_changes(
                    &mut tx,
                    &[Change::Remove { before: victim }, insert(duplicate)],
                ),
                Err(ReceiptBatchError::Rejected)
            );
            assert_eq!(count(&tx), 2);
            assert_eq!(
                state(&tx, victim.id()),
                Some(("cancelled".into(), None, 20))
            );
            assert_eq!(
                state(&tx, retained.id()),
                Some(("cancelled".into(), None, 20))
            );
        }
    }

    #[test]
    fn every_predecessor_field_including_null_must_match() {
        let mut db = database();
        let old = receipt(1, 2, 3);
        let mut tx = db.transaction().unwrap();
        stage_receipt_changes(&mut tx, &[insert(old)]).unwrap();
        let variant = |fingerprint, state, code, created, updated| {
            StoredReceipt::for_recovery(
                old.key(),
                old.id(),
                Fingerprint::from_bridge([fingerprint; 32]),
                state,
                code,
                Millis::new(created).unwrap(),
                Millis::new(updated).unwrap(),
            )
            .unwrap()
        };
        for stale in [
            receipt(9, 2, 3),
            receipt(1, 9, 3),
            receipt(1, 2, 9),
            variant(9, WireState::Cancelled, None, 10, 20),
            variant(1, WireState::Blocked, None, 10, 20),
            variant(1, WireState::Cancelled, ExitCode::new(0), 10, 20),
            variant(1, WireState::Cancelled, None, 11, 20),
            variant(1, WireState::Cancelled, None, 10, 21),
        ] {
            assert_eq!(
                stage_receipt_changes(&mut tx, &[Change::Remove { before: stale }]),
                Err(ReceiptBatchError::Rejected)
            );
            assert_eq!(count(&tx), 1);
        }
        let changed = variant(1, WireState::Cancelled, None, 10, 21);
        assert_eq!(
            stage_receipt_changes(
                &mut tx,
                &[Change::Upsert {
                    before: Some(changed),
                    after: old,
                }],
            ),
            Err(ReceiptBatchError::Rejected)
        );
        assert_eq!(state(&tx, old.id()), Some(("cancelled".into(), None, 20)));
    }

    #[test]
    fn refuses_to_modify_identity_and_will_not_start_an_outer_transaction() {
        let mut db = database();
        let old = receipt(1, 2, 3);
        let mut tx = db.transaction().unwrap();
        stage_receipt_changes(&mut tx, &[insert(old)]).unwrap();
        assert_eq!(
            stage_receipt_changes(
                &mut tx,
                &[Change::Upsert {
                    before: Some(old),
                    after: receipt(1, 2, 9),
                }],
            ),
            Err(ReceiptBatchError::Rejected)
        );
        assert_eq!(count(&tx), 1);
        tx.execute_batch("ROLLBACK").unwrap();
        assert_eq!(
            stage_receipt_changes(&mut tx, &[insert(old)]),
            Err(ReceiptBatchError::NoOuterTransaction)
        );
        assert_eq!(count(&tx), 0);
    }

    #[test]
    fn failed_savepoint_cleanup_is_not_a_proven_rollback() {
        let mut db = database();
        db.execute_batch(
            "CREATE TRIGGER synthetic_abort BEFORE UPDATE ON gemini_receipts_v5
             BEGIN SELECT RAISE(ROLLBACK, 'synthetic outer rollback'); END;",
        )
        .unwrap();
        let old = receipt(1, 2, 3);
        let mut tx = db.transaction().unwrap();
        stage_receipt_changes(&mut tx, &[insert(old)]).unwrap();
        let update = Change::Upsert {
            before: Some(old),
            after: old,
        };
        assert_eq!(
            stage_receipt_changes(&mut tx, &[insert(receipt(2, 2, 4)), update]),
            Err(ReceiptBatchError::Uncertain)
        );
        assert!(tx.is_autocommit());
        assert_eq!(count(&tx), 0);
    }
}
