//! Ordered Gemini receipt mutations inside an already admitted owner transaction.
//! This module does not open a database, initialize a schema or authorize access.

use std::collections::BTreeSet;

use comgu_gemini_receipt_rules::{
    Change, ExitCode, Fingerprint, JobId, MAX_RECEIPTS, Millis, ReceiptKey, RequestKey, ScopeKey,
    StoredReceipt, WireState,
};
use rusqlite::{
    Connection, Row, ToSql, Transaction, limits::Limit, params_from_iter, types::ValueRef,
};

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

// An admitted owner must limit SQLite's encoded rows/values before scanning.
// The fixed-size valid receipt encoding fits with ample headroom.
const MAX_SNAPSHOT_ROW_BYTES: i32 = 4096;
const SELECT_SNAPSHOT: &str =
    "SELECT id, scope, request_key, fingerprint, state, code, created, updated
     FROM main.gemini_receipts_v5 LIMIT ?1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReceiptSnapshotError {
    NoOuterTransaction,
    UnboundedConnection,
    ReadFailed,
    TooManyRows,
    InvalidRow,
    DuplicateIdentity,
}

/// Decode a bounded Gemini v5 snapshot within an already-admitted owner
/// transaction. The same owner/storage/schema assumptions as staging apply.
/// The caller must first cap the connection's SQLite length limit at 4096
/// bytes. This function checks it without altering the connection.
///
/// A snapshot is just data. It does not open storage, repair rows, authorize
/// a caller, attest old-runner quiescence, or apply or acknowledge recovery.
/// The recovery owner must check quiescence and stage changes against this
/// snapshot in the same transaction before separately verifying durability.
pub fn load_receipt_snapshot(
    transaction: &Transaction<'_>,
) -> Result<Vec<StoredReceipt>, ReceiptSnapshotError> {
    if transaction.is_autocommit() {
        return Err(ReceiptSnapshotError::NoOuterTransaction);
    }
    let length_limit = transaction
        .limit(Limit::SQLITE_LIMIT_LENGTH)
        .map_err(|_| ReceiptSnapshotError::ReadFailed)?;
    if !(1..=MAX_SNAPSHOT_ROW_BYTES).contains(&length_limit) {
        return Err(ReceiptSnapshotError::UnboundedConnection);
    }

    // Fetch one extra row to distinguish overflow from a valid full snapshot.
    // Do not ask SQLite to sort or materialize an unbounded source.
    let mut statement = transaction
        .prepare(SELECT_SNAPSHOT)
        .map_err(|_| ReceiptSnapshotError::ReadFailed)?;
    let mut cursor = statement
        .query([(MAX_RECEIPTS + 1) as i64])
        .map_err(|_| ReceiptSnapshotError::ReadFailed)?;
    let mut rows = Vec::new();
    let mut ids = BTreeSet::new();
    while let Some(row) = cursor
        .next()
        .map_err(|_| ReceiptSnapshotError::ReadFailed)?
    {
        if rows.len() == MAX_RECEIPTS {
            return Err(ReceiptSnapshotError::TooManyRows);
        }
        let receipt = decode_receipt(row)?;
        if !ids.insert(receipt.id()) {
            return Err(ReceiptSnapshotError::DuplicateIdentity);
        }
        rows.push(receipt);
    }
    rows.sort_unstable_by_key(|row| row.key());
    if rows.windows(2).any(|pair| pair[0].key() == pair[1].key()) {
        return Err(ReceiptSnapshotError::DuplicateIdentity);
    }
    Ok(rows)
}

fn decode_receipt(row: &Row<'_>) -> Result<StoredReceipt, ReceiptSnapshotError> {
    use ReceiptSnapshotError::InvalidRow;

    let get = |column: usize| row.get_ref(column).map_err(|_| InvalidRow);
    let id = JobId::from_bytes(fixed_blob(get(0)?)?);
    let key = ReceiptKey {
        scope: ScopeKey::from_bridge(fixed_blob(get(1)?)?),
        request: RequestKey::from_bridge(fixed_blob(get(2)?)?),
    };
    let fingerprint = Fingerprint::from_bridge(fixed_blob(get(3)?)?);
    let ValueRef::Text(state) = get(4)? else {
        return Err(InvalidRow);
    };
    let state = WireState::ALL
        .into_iter()
        .find(|value| state == value.wire().as_bytes())
        .ok_or(InvalidRow)?;
    let code = match get(5)? {
        ValueRef::Null => None,
        ValueRef::Integer(number) => Some(ExitCode::new(number).ok_or(InvalidRow)?),
        _ => return Err(InvalidRow),
    };
    let created = millis(get(6)?)?;
    let updated = millis(get(7)?)?;
    StoredReceipt::for_recovery(key, id, fingerprint, state, code, created, updated)
        .map_err(|_| InvalidRow)
}

fn fixed_blob<const N: usize>(raw: ValueRef<'_>) -> Result<[u8; N], ReceiptSnapshotError> {
    let ValueRef::Blob(blob) = raw else {
        return Err(ReceiptSnapshotError::InvalidRow);
    };
    blob.try_into()
        .map_err(|_| ReceiptSnapshotError::InvalidRow)
}

fn millis(raw: ValueRef<'_>) -> Result<Millis, ReceiptSnapshotError> {
    let ValueRef::Integer(number) = raw else {
        return Err(ReceiptSnapshotError::InvalidRow);
    };
    u64::try_from(number)
        .ok()
        .and_then(Millis::new)
        .ok_or(ReceiptSnapshotError::InvalidRow)
}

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

    fn limited(db: &Connection) {
        db.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_SNAPSHOT_ROW_BYTES)
            .unwrap();
    }

    fn loose_database() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE main.gemini_receipts_v5(
                id, scope, request_key, fingerprint, state, code, created, updated
            );",
        )
        .unwrap();
        db
    }

    #[test]
    fn snapshot_orders_exact_rows_without_recovering_active_work() {
        let mut db = database();
        limited(&db);
        let seed = receipt(1, 1, 3);
        let running = StoredReceipt::for_recovery(
            seed.key(),
            seed.id(),
            seed.fingerprint(),
            WireState::Running,
            None,
            Millis::new(10).unwrap(),
            Millis::new(40).unwrap(),
        )
        .unwrap();
        let seed = receipt(2, 9, 3);
        let failed = StoredReceipt::for_recovery(
            seed.key(),
            seed.id(),
            seed.fingerprint(),
            WireState::Failed,
            ExitCode::new(-9),
            Millis::new(20).unwrap(),
            Millis::new(41).unwrap(),
        )
        .unwrap();
        let mut tx = db.transaction().unwrap();
        stage_receipt_changes(&mut tx, &[insert(failed), insert(running)]).unwrap();
        assert_eq!(load_receipt_snapshot(&tx).unwrap(), vec![running, failed]);
        tx.rollback().unwrap();
        assert_eq!(count(&db), 0);
    }

    #[test]
    fn snapshot_requires_current_transaction_and_preconfigured_value_limit() {
        let mut db = database();
        db.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_SNAPSHOT_ROW_BYTES + 1)
            .unwrap();
        let tx = db.transaction().unwrap();
        assert_eq!(
            load_receipt_snapshot(&tx),
            Err(ReceiptSnapshotError::UnboundedConnection)
        );
        tx.rollback().unwrap();

        limited(&db);
        let tx = db.transaction().unwrap();
        assert!(load_receipt_snapshot(&tx).unwrap().is_empty());
        tx.execute_batch("ROLLBACK").unwrap();
        assert_eq!(
            load_receipt_snapshot(&tx),
            Err(ReceiptSnapshotError::NoOuterTransaction)
        );
    }

    #[test]
    fn snapshot_rejects_coercions_bad_widths_states_and_integer_invariants() {
        let mut db = loose_database();
        limited(&db);
        for assignment in [
            "id = CAST(id AS TEXT)",
            "id = zeroblob(15)",
            "scope = zeroblob(31)",
            "request_key = NULL",
            "fingerprint = zeroblob(33)",
            "state = CAST(state AS BLOB)",
            "state = CAST(x'ff' AS TEXT)",
            "state = 'cancelled '",
            "code = '0'",
            "code = 0.5",
            "code = 9007199254740992",
            "created = -1",
            "updated = '20'",
            "updated = 9007199254740991",
            "state = 'succeeded', code = NULL",
            "state = 'running', code = 0",
        ] {
            let mut tx = db.transaction().unwrap();
            stage_receipt_changes(&mut tx, &[insert(receipt(1, 1, 1))]).unwrap();
            tx.execute_batch(&format!("UPDATE main.gemini_receipts_v5 SET {assignment}"))
                .unwrap();
            assert_eq!(
                load_receipt_snapshot(&tx),
                Err(ReceiptSnapshotError::InvalidRow),
                "accepted {assignment}"
            );
            tx.rollback().unwrap();
        }
    }

    #[test]
    fn snapshot_refuses_duplicate_job_id_or_scoped_request_key() {
        let mut db = loose_database();
        limited(&db);
        for (id, request) in [("id", "zeroblob(32)"), ("zeroblob(16)", "request_key")] {
            let mut tx = db.transaction().unwrap();
            stage_receipt_changes(&mut tx, &[insert(receipt(1, 1, 1))]).unwrap();
            tx.execute_batch(&format!(
                "INSERT INTO main.gemini_receipts_v5
                 SELECT {id}, scope, {request}, fingerprint, state, code, created, updated
                 FROM main.gemini_receipts_v5"
            ))
            .unwrap();
            assert_eq!(
                load_receipt_snapshot(&tx),
                Err(ReceiptSnapshotError::DuplicateIdentity)
            );
            tx.rollback().unwrap();
        }
    }

    #[test]
    fn snapshot_reads_at_most_one_row_past_the_bound() {
        let mut db = database();
        limited(&db);
        let tx = db.transaction().unwrap();
        let overflow = (MAX_RECEIPTS + 1) as i64;
        tx.execute(
            "WITH RECURSIVE ids(n) AS (
                VALUES(1) UNION ALL SELECT n + 1 FROM ids WHERE n < ?1
             )
             INSERT INTO main.gemini_receipts_v5
             SELECT CAST(printf('%016x', n) AS BLOB), zeroblob(32),
                 CAST(printf('%032x', n) AS BLOB), zeroblob(32), 'queued', NULL, 1, 1
             FROM ids",
            [overflow],
        )
        .unwrap();
        assert_eq!(
            load_receipt_snapshot(&tx),
            Err(ReceiptSnapshotError::TooManyRows)
        );
        tx.execute(
            "DELETE FROM main.gemini_receipts_v5 WHERE id = CAST(printf('%016x', ?1) AS BLOB)",
            [overflow],
        )
        .unwrap();
        assert_eq!(load_receipt_snapshot(&tx).unwrap().len(), MAX_RECEIPTS);
    }

    #[test]
    fn snapshot_rejects_a_blob_inserted_before_the_length_limit() {
        let mut db = loose_database();
        db.execute(
            "INSERT INTO main.gemini_receipts_v5
             VALUES(zeroblob(?1), zeroblob(32), zeroblob(32), zeroblob(32), 'queued', NULL, 1, 1)",
            [MAX_SNAPSHOT_ROW_BYTES + 1],
        )
        .unwrap();
        limited(&db);
        let tx = db.transaction().unwrap();
        assert!(matches!(
            load_receipt_snapshot(&tx),
            Err(ReceiptSnapshotError::ReadFailed | ReceiptSnapshotError::InvalidRow)
        ));
    }
}
