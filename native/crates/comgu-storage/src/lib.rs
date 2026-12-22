#![forbid(unsafe_code)]
//! SQLite adapters for native state, not yet wired to a service.

pub mod gemini_receipt_sql;

use std::fs::{self, OpenOptions};
use std::path::Path;
use std::time::Duration;

use comgu_core::durable_run::State;
use comgu_core::run_store::{
    Error as RunStoreError, MAX_PERSISTED_IDENTITY_BYTES, RunRecord, RunStore, RunUpdate,
    SaveError, SnapshotSink,
};
use rusqlite::{
    Connection, OpenFlags, TransactionBehavior, limits::Limit, params, types::ValueRef,
};

const DB_NAME: &str = "v5-run-projection.sqlite3";
const APP_ID: i64 = 0x4347_5635;
const FORMAT: i64 = 1;
const MAX_ROWS: usize = 100_000;
const MAX_SNAPSHOT_TEXT_BYTES: usize = 8 * 1024 * 1024;
const SQLITE_ROW_BYTES: i32 = 65_536;
const CREATE_PROJECTION: &str = "CREATE TABLE run_projection(
                    id TEXT NOT NULL PRIMARY KEY,
                    owner TEXT NOT NULL,
                    position INTEGER NOT NULL UNIQUE,
                    state INTEGER NOT NULL CHECK(state BETWEEN 0 AND 5),
                    updated_at INTEGER NOT NULL CHECK(updated_at >= 0),
                    lease_expires_at INTEGER NOT NULL CHECK(lease_expires_at >= 0)
                ) STRICT;";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    CreateNew,
    OpenExisting,
}

#[derive(Debug)]
pub enum StorageError {
    Unavailable,
    WrongFormat,
}

#[derive(Debug)]
pub enum RecoveryError {
    NotExisting,
    Snapshot(StorageError),
    Store(RunStoreError),
}

pub struct SqliteProjection {
    connection: Connection,
    mode: Mode,
    // Set only by the consuming existing-store handoff, never by open/save.
    adopted: Option<AdoptedBaseline>,
}

#[derive(Clone, Copy)]
struct AdoptedBaseline {
    version: i64,
    sparse: bool,
}

impl SqliteProjection {
    /// Only an existing, private profile under the caller's exclusive lock is allowed.
    /// Supply the canonical, already authorized directory. SQLite no-follow
    /// intentionally refuses paths with symlink components.
    /// Existing-mode open may recover SQLite's own hot journal and therefore
    /// is not read-only discovery. The caller must already establish that this
    /// is v5-owned state. This is not a sandbox or a profile path selector.
    pub fn open(approved_profile: &Path, mode: Mode) -> Result<Self, StorageError> {
        let directory =
            fs::symlink_metadata(approved_profile).map_err(|_| StorageError::Unavailable)?;
        if !approved_profile.is_absolute() || !directory.is_dir() {
            return Err(StorageError::Unavailable);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if directory.mode() & 0o077 != 0 {
                return Err(StorageError::Unavailable);
            }
        }
        let path = approved_profile.join(DB_NAME);
        check_sidecars(approved_profile, mode)?;
        if mode == Mode::CreateNew {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options.open(&path).map_err(|_| StorageError::Unavailable)?;
        }
        let metadata = fs::symlink_metadata(&path).map_err(|_| StorageError::Unavailable)?;
        if !metadata.is_file() {
            return Err(StorageError::Unavailable);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() != 1 || metadata.mode() & 0o077 != 0 {
                return Err(StorageError::Unavailable);
            }
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE;
        let mut connection =
            Connection::open_with_flags(&path, flags).map_err(|_| StorageError::Unavailable)?;
        connection
            .set_limit(Limit::SQLITE_LIMIT_LENGTH, SQLITE_ROW_BYTES)
            .map_err(|_| StorageError::Unavailable)?;
        connection
            .busy_timeout(Duration::from_millis(100))
            .map_err(|_| StorageError::Unavailable)?;
        connection
            .pragma_update(None, "trusted_schema", false)
            .map_err(|_| StorageError::Unavailable)?;
        if mode == Mode::OpenExisting {
            let app: i64 = connection
                .pragma_query_value(None, "application_id", |r| r.get(0))
                .map_err(|_| StorageError::WrongFormat)?;
            let version: i64 = connection
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .map_err(|_| StorageError::WrongFormat)?;
            if app != APP_ID || version != FORMAT {
                return Err(StorageError::WrongFormat);
            }
        }
        let journal: String = connection
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .map_err(|_| StorageError::Unavailable)?;
        if !journal.eq_ignore_ascii_case("delete") {
            return Err(StorageError::WrongFormat);
        }
        connection
            .pragma_update(None, "synchronous", "EXTRA")
            .map_err(|_| StorageError::Unavailable)?;
        if mode == Mode::CreateNew {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| StorageError::Unavailable)?;
            tx.execute_batch(CREATE_PROJECTION)
                .map_err(|_| StorageError::Unavailable)?;
            tx.pragma_update(None, "application_id", APP_ID)
                .map_err(|_| StorageError::Unavailable)?;
            tx.pragma_update(None, "user_version", FORMAT)
                .map_err(|_| StorageError::Unavailable)?;
            tx.commit().map_err(|_| StorageError::Unavailable)?;
        }
        Ok(Self {
            connection,
            mode,
            adopted: None,
        })
    }

    /// Consume an already opened existing v5 projection under the caller's
    /// still-held exclusive owner authorization. This performs no new profile
    /// or path selection. The earlier `open` is not read-only discovery; it
    /// may have performed SQLite journal recovery.
    ///
    /// Read from and recover into the same connection. No store is returned
    /// until any changed due lease projection has been saved. An identical
    /// committed projection at the supplied observation time needs no save
    /// here. A reported unknown save is not evidence of rollback; never
    /// automatically retry it.
    /// This does not observe a live process, dispatch work, or replay effects.
    pub fn recover_existing(self, recover_at: u64) -> Result<RunStore<Self>, RecoveryError> {
        let (records, sink) = self.into_existing_baseline()?;
        let mut store = RunStore::from_snapshot(records, sink).map_err(RecoveryError::Store)?;
        store
            .recover_leases(recover_at)
            .map_err(RecoveryError::Store)?;
        Ok(store)
    }

    fn into_existing_baseline(mut self) -> Result<(Vec<RunRecord>, Self), RecoveryError> {
        if self.mode != Mode::OpenExisting {
            return Err(RecoveryError::NotExisting);
        }
        let ((records, sparse), version) = inspect_stable_baseline(&self.connection, || {
            let (records, canonical_order) = self.load_with_order()?;
            let exact_schema = canonical_schema(&self.connection)?;
            Ok((records, canonical_order && exact_schema))
        })
        .map_err(RecoveryError::Snapshot)?;
        // A known noncanonical layout keeps the full-snapshot write path,
        // but neither read failures nor concurrent changes get that fallback.
        self.adopted = Some(AdoptedBaseline { version, sparse });
        Ok((records, self))
    }

    pub fn load(&self) -> Result<Vec<RunRecord>, StorageError> {
        self.load_with_order().map(|(records, _)| records)
    }

    fn load_with_order(&self) -> Result<(Vec<RunRecord>, bool), StorageError> {
        let mut canonical_order = true;
        let mut rows = self
            .connection
            .prepare(
                "SELECT id, owner, state, updated_at, lease_expires_at, position
             FROM run_projection ORDER BY position LIMIT ?1",
            )
            .map_err(|_| StorageError::WrongFormat)?;
        let mut cursor = rows
            .query([(MAX_ROWS + 1) as i64])
            .map_err(|_| StorageError::WrongFormat)?;
        let mut result = Vec::new();
        let mut bytes = 0;
        while let Some(row) = cursor.next().map_err(|_| StorageError::WrongFormat)? {
            if result.len() == MAX_ROWS {
                return Err(StorageError::WrongFormat);
            }
            let idx = result.len() as i64;
            canonical_order &= matches!(row.get_ref(5), Ok(ValueRef::Integer(n)) if n == idx);
            let id = bounded_text(row, 0)?;
            let owner = bounded_text(row, 1)?;
            bytes = add_row_bytes(bytes, id, owner).ok_or(StorageError::WrongFormat)?;
            let state = match row
                .get::<_, i64>(2)
                .map_err(|_| StorageError::WrongFormat)?
            {
                0 => State::Running,
                1 => State::Waiting,
                2 => State::Suspended,
                3 => State::NeedsReconciliation,
                4 => State::Completed,
                5 => State::Cancelled,
                _ => return Err(StorageError::WrongFormat),
            };
            result.push(RunRecord {
                id: id.to_owned(),
                owner: owner.to_owned(),
                state,
                updated_at: timestamp(row, 3)?,
                lease_expires_at: timestamp(row, 4)?,
            });
        }
        Ok((result, canonical_order))
    }
}

fn data_version(connection: &Connection) -> rusqlite::Result<i64> {
    let sql = "PRAGMA main.data_version";
    connection.query_row(sql, [], |row| row.get(0))
}

fn version_matches(connection: &Connection, expected: i64) -> bool {
    data_version(connection).is_ok_and(|current| current == expected)
}

fn inspect_stable_baseline<T>(
    connection: &Connection,
    inspect: impl FnOnce() -> Result<T, StorageError>,
) -> Result<(T, i64), StorageError> {
    // Sample outside the scans, on the same connection. A concurrent commit
    // during either observation invalidates the handoff even on a no-op reopen.
    let version = data_version(connection).map_err(|_| StorageError::Unavailable)?;
    let value = inspect()?;
    if !version_matches(connection, version) {
        return Err(StorageError::Unavailable);
    }
    Ok((value, version))
}

fn canonical_schema(connection: &Connection) -> Result<bool, StorageError> {
    // Exclude auxiliary triggers, views, explicit indexes and extra tables.
    // Missing/unknown layouts keep the legacy path rather than assuming parity.
    connection
        .query_row(
            "SELECT COUNT(*) = 1 AND
             COUNT(CASE WHEN type = 'table' AND name = 'run_projection' AND sql = ?1
                        THEN 1 END) = 1 FROM main.sqlite_schema WHERE sql IS NOT NULL",
            [CREATE_PROJECTION.trim_end_matches(';')],
            |row| row.get::<_, bool>(0),
        )
        .map_err(|_| StorageError::WrongFormat)
}

fn state_code(state: State) -> i64 {
    match state {
        State::Running => 0,
        State::Waiting => 1,
        State::Suspended => 2,
        State::NeedsReconciliation => 3,
        State::Completed => 4,
        State::Cancelled => 5,
    }
}

fn check_sidecars(profile: &Path, mode: Mode) -> Result<(), StorageError> {
    for suffix in ["-journal", "-wal", "-shm"] {
        match fs::symlink_metadata(profile.join(format!("{DB_NAME}{suffix}"))) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Ok(meta) if mode == Mode::OpenExisting && suffix == "-journal" && meta.is_file() => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
                        return Err(StorageError::Unavailable);
                    }
                }
            }
            _ => return Err(StorageError::Unavailable),
        }
    }
    Ok(())
}

fn bounded_text<'a>(row: &'a rusqlite::Row<'_>, index: usize) -> Result<&'a str, StorageError> {
    match row.get_ref(index).map_err(|_| StorageError::WrongFormat)? {
        ValueRef::Text(bytes)
            if !bytes.is_empty() && bytes.len() <= MAX_PERSISTED_IDENTITY_BYTES =>
        {
            std::str::from_utf8(bytes).map_err(|_| StorageError::WrongFormat)
        }
        _ => Err(StorageError::WrongFormat),
    }
}

fn add_row_bytes(current: usize, id: &str, owner: &str) -> Option<usize> {
    if !valid_field(id) || !valid_field(owner) {
        return None;
    }
    let size = current.checked_add(id.len())?.checked_add(owner.len())?;
    (size <= MAX_SNAPSHOT_TEXT_BYTES).then_some(size)
}

fn timestamp(row: &rusqlite::Row<'_>, index: usize) -> Result<u64, StorageError> {
    let signed = row
        .get::<_, i64>(index)
        .map_err(|_| StorageError::WrongFormat)?;
    u64::try_from(signed).map_err(|_| StorageError::WrongFormat)
}

fn valid_field(field: &str) -> bool {
    !field.is_empty() && field.len() <= MAX_PERSISTED_IDENTITY_BYTES
}

impl SnapshotSink for SqliteProjection {
    fn save(&mut self, records: &[RunRecord]) -> Result<(), SaveError> {
        if records.len() > MAX_ROWS
            || records
                .iter()
                .try_fold(0, |bytes, r| {
                    i64::try_from(r.updated_at).ok()?;
                    i64::try_from(r.lease_expires_at).ok()?;
                    add_row_bytes(bytes, &r.id, &r.owner)
                })
                .is_none()
        {
            return Err(SaveError::NotWritten);
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| SaveError::NotWritten)?;
        if self
            .adopted
            .is_some_and(|baseline| !version_matches(&tx, baseline.version))
        {
            // Neither rollback outcome reestablishes the adopted in-memory view.
            let _ = tx.rollback();
            return Err(SaveError::Unknown);
        }
        let write = (|| -> rusqlite::Result<()> {
            tx.execute("DELETE FROM run_projection", [])?;
            let mut insert = tx.prepare(
                "INSERT INTO run_projection(id, owner, position, state, updated_at, lease_expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (position, row) in records.iter().enumerate() {
                let state = state_code(row.state);
                insert.execute(params![
                    row.id,
                    row.owner,
                    position as i64,
                    state,
                    row.updated_at as i64,
                    row.lease_expires_at as i64
                ])?;
            }
            Ok(())
        })();
        if write.is_err() {
            return match tx.rollback() {
                Ok(()) => Err(SaveError::NotWritten),
                Err(_) => Err(SaveError::Unknown),
            };
        }
        tx.commit().map_err(|_| SaveError::Unknown)
    }

    fn try_save_updates(
        &mut self,
        before: &[RunRecord],
        updates: &[RunUpdate],
    ) -> Option<Result<(), SaveError>> {
        let baseline = self.adopted.filter(|baseline| baseline.sparse)?;
        let version = baseline.version;
        Some(write_updates(
            &mut self.connection,
            version,
            before,
            updates,
        ))
    }
}

fn write_updates(
    connection: &mut Connection,
    version: i64,
    before: &[RunRecord],
    updates: &[RunUpdate],
) -> Result<(), SaveError> {
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| SaveError::NotWritten)?;
    let write = (|| {
        // The exclusive owner should be the only writer. Refuse to publish a
        // cached projection if an external commit changed even a different row.
        if !version_matches(&tx, version) {
            return Err(SaveError::Unknown);
        }
        let mut command = tx
            .prepare(
                "UPDATE main.run_projection
                 SET state = ?1, updated_at = ?2, lease_expires_at = ?3
                 WHERE id = ?4 AND owner = ?5 AND position = ?6 AND state = ?7
                 AND updated_at = ?8 AND lease_expires_at = ?9",
            )
            .map_err(|_| SaveError::NotWritten)?;
        for update in updates {
            let (position, state, updated, expiry) = update.parts();
            let old = before.get(position).ok_or(SaveError::Unknown)?;
            let changed = command
                .execute(params![
                    state_code(state),
                    i64::try_from(updated).map_err(|_| SaveError::NotWritten)?,
                    i64::try_from(expiry).map_err(|_| SaveError::NotWritten)?,
                    old.id,
                    old.owner,
                    position as i64,
                    state_code(old.state),
                    old.updated_at as i64,
                    old.lease_expires_at as i64
                ])
                .map_err(|_| SaveError::NotWritten)?;
            if changed != 1 {
                // The predecessor is not the one from this store. Even proven
                // rollback of this transaction does not reestablish that view.
                return Err(SaveError::Unknown);
            }
        }
        Ok(())
    })();
    if let Err(error) = write {
        return match tx.rollback() {
            Ok(()) => Err(error),
            Err(_) => Err(SaveError::Unknown),
        };
    }
    tx.commit().map_err(|_| SaveError::Unknown)
}

#[cfg(test)]
mod tests {
    use super::*;
    use comgu_core::{durable_run::Event, run_store::HistoricalRunStatus};
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    struct TempProfile(PathBuf);
    impl TempProfile {
        fn new() -> Self {
            Self::new_under(&std::env::temp_dir())
        }

        fn new_under(base: &Path) -> Self {
            // The OS-supplied temp root can itself be a symlink (macOS /var).
            // Canonicalize this fixture input before constructing the private
            // profile, not an untrusted database path inside the adapter.
            #[cfg(unix)]
            let base = base.canonicalize().unwrap();
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let p = base.join(format!(
                "comgu-native-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            let builder = fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };
            builder.create(&p).unwrap();
            Self(p)
        }
    }

    impl Drop for TempProfile {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn row(id: &str, state: State) -> RunRecord {
        RunRecord {
            id: id.into(),
            owner: "fixture-owner".into(),
            state,
            updated_at: 3,
            lease_expires_at: 18,
        }
    }

    #[test]
    fn existing_delta_changes_one_then_two_of_sixty_four_and_keeps_order_on_reopen() {
        use std::cell::Cell;

        struct Measured<'a> {
            sink: SqliteProjection,
            written: &'a Cell<i64>,
        }
        impl SnapshotSink for Measured<'_> {
            fn save(&mut self, _: &[RunRecord]) -> Result<(), SaveError> {
                panic!("canonical existing rows must not use full replacement");
            }

            fn try_save_updates(
                &mut self,
                before: &[RunRecord],
                updates: &[RunUpdate],
            ) -> Option<Result<(), SaveError>> {
                let result = self.sink.try_save_updates(before, updates);
                self.written.set(
                    self.sink
                        .connection
                        .query_row("SELECT total_changes()", [], |row| row.get(0))
                        .unwrap(),
                );
                result
            }
        }

        let scratch = TempProfile::new();
        let mut expected: Vec<_> = (0..64)
            .map(|i| row(&format!("run-{i}"), State::Completed))
            .collect();
        expected[0].state = State::Running;
        expected[1].state = State::Waiting;
        expected[2].state = State::Suspended;
        let mut seed = SqliteProjection::open(&scratch.0, Mode::CreateNew).unwrap();
        seed.save(&expected).unwrap();
        drop(seed);
        let (records, sink) = SqliteProjection::open(&scratch.0, Mode::OpenExisting)
            .unwrap()
            .into_existing_baseline()
            .unwrap();
        let written = Cell::new(0);
        let measured = Measured {
            sink,
            written: &written,
        };
        let mut store = RunStore::from_snapshot(records, measured).unwrap();
        let wrong_owner = store.advance("run-0", "wrong", Event::Cancel, 5, 1);
        assert!(wrong_owner.is_err());
        assert_eq!(written.get(), 0);
        store
            .advance("run-0", "fixture-owner", Event::Cancel, 5, 1)
            .unwrap();
        assert_eq!(written.get(), 1);
        store.recover_leases(18).unwrap();
        assert_eq!(written.get(), 3);
        store.recover_leases(18).unwrap();
        assert_eq!(written.get(), 3);
        expected[0].state = State::Cancelled;
        expected[0].updated_at = 5;
        expected[0].lease_expires_at = 6;
        for record in &mut expected[1..=2] {
            record.state = State::Suspended;
            record.updated_at = 18;
        }
        drop(store);
        let check = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        assert_eq!(check.load().unwrap(), expected);
    }

    #[test]
    fn conflicting_second_predecessor_rolls_back_first_row_and_quarantines_store() {
        let scratch = TempProfile::new();
        let mut seed = SqliteProjection::open(&scratch.0, Mode::CreateNew).unwrap();
        let original = [row("first", State::Running), row("second", State::Waiting)];
        seed.save(&original).unwrap();
        drop(seed);
        let (records, sink) = SqliteProjection::open(&scratch.0, Mode::OpenExisting)
            .unwrap()
            .into_existing_baseline()
            .unwrap();
        // Same-connection test disturbance isolates the predecessor check
        // from the separate external-commit check.
        let revise_second = "UPDATE run_projection SET updated_at=4 WHERE id='second'";
        sink.connection.execute(revise_second, []).unwrap();
        let mut store = RunStore::from_snapshot(records, sink).unwrap();
        assert_eq!(
            store.recover_leases(18),
            Err(RunStoreError::Save(SaveError::Unknown))
        );
        assert_eq!(store.observe("first"), Err(RunStoreError::Unavailable));
        assert_eq!(store.recover_leases(18), Err(RunStoreError::Unavailable));
        drop(store);
        let check = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        let mut expected = original;
        expected[1].updated_at = 4;
        assert_eq!(check.load().unwrap(), expected);
    }

    #[test]
    fn external_commit_on_an_untouched_row_refuses_stale_publication() {
        let scratch = TempProfile::new();
        let mut seed = SqliteProjection::open(&scratch.0, Mode::CreateNew).unwrap();
        let before = [
            row("active", State::Running),
            row("other", State::Completed),
        ];
        seed.save(&before).unwrap();
        drop(seed);
        let existing = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        let mut store = existing.recover_existing(0).unwrap();
        let other = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        let revise_other = "UPDATE run_projection SET updated_at=4 WHERE id='other'";
        other.connection.execute(revise_other, []).unwrap();
        assert_eq!(
            store.advance("active", "fixture-owner", Event::Wait, 5, 9),
            Err(RunStoreError::Save(SaveError::Unknown))
        );
        assert_eq!(store.observe("other"), Err(RunStoreError::Unavailable));
        assert_eq!(other.load().unwrap()[0], before[0]);
    }

    #[test]
    fn baseline_rejects_a_commit_during_inspection_and_preserves_read_refusal() {
        let scratch = TempProfile::new();
        let mut seed = SqliteProjection::open(&scratch.0, Mode::CreateNew).unwrap();
        let completed = row("completed", State::Completed);
        seed.save(std::slice::from_ref(&completed)).unwrap();
        drop(seed);
        let reader = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        let writer = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();

        let version = data_version(&reader.connection).unwrap();
        let result = inspect_stable_baseline(&reader.connection, || {
            let (records, ordered) = reader.load_with_order()?;
            assert!(ordered);
            assert!(canonical_schema(&reader.connection)?);
            assert_eq!(records, [completed]);
            // The read and schema inspection succeeded, and no lease is due,
            // but a change before the handoff still prohibits adoption.
            writer
                .connection
                .execute("UPDATE run_projection SET updated_at=4", [])
                .unwrap();
            Ok(records)
        });
        assert!(matches!(result, Err(StorageError::Unavailable)));
        assert!(!version_matches(&reader.connection, version));

        let refused = inspect_stable_baseline(&reader.connection, || {
            reader
                .connection
                .prepare("SELECT * FROM nonexisting_projection")
                .map(|_| ())
                .map_err(|_| StorageError::WrongFormat)
        });
        assert!(matches!(refused, Err(StorageError::WrongFormat)));
    }

    #[test]
    fn adopted_noncanonical_fallback_refuses_drift_without_overwriting_rows() {
        let scratch = TempProfile::new();
        let mut seed = SqliteProjection::open(&scratch.0, Mode::CreateNew).unwrap();
        let mut expected = [
            row("active", State::Running),
            row("other", State::Completed),
        ];
        seed.save(&expected).unwrap();
        let gap = "UPDATE run_projection SET position=9 WHERE position=1";
        seed.connection.execute(gap, []).unwrap();
        drop(seed);
        let existing = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        let (records, sink) = existing.into_existing_baseline().unwrap();
        assert!(!sink.adopted.unwrap().sparse);
        let mut store = RunStore::from_snapshot(records, sink).unwrap();

        let other = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        let revise_other = "UPDATE run_projection SET updated_at=4 WHERE id='other'";
        other.connection.execute(revise_other, []).unwrap();
        let external_version = data_version(&other.connection).unwrap();
        assert_eq!(
            store.advance("active", "fixture-owner", Event::Wait, 5, 9),
            Err(RunStoreError::Save(SaveError::Unknown))
        );
        assert_eq!(store.observe("active"), Err(RunStoreError::Unavailable));
        assert!(version_matches(&other.connection, external_version));
        let current_position = "SELECT position FROM run_projection WHERE id='other'";
        let position: i64 = other
            .connection
            .query_row(current_position, [], |row| row.get(0))
            .unwrap();
        assert_eq!(position, 9);
        expected[1].updated_at = 4;
        assert_eq!(other.load().unwrap(), expected);
    }

    #[test]
    fn unadopted_existing_and_noncanonical_order_keep_snapshot_replacement() {
        let scratch = TempProfile::new();
        let before = row("initial", State::Running);
        let mut seed = SqliteProjection::open(&scratch.0, Mode::CreateNew).unwrap();
        seed.save(std::slice::from_ref(&before)).unwrap();
        drop(seed);
        let untouched = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        // Merely opening a file does not mean a supplied snapshot matches it.
        let replacement_rows = vec![row("replacement", State::Running)];
        let mut replacement = RunStore::from_snapshot(replacement_rows, untouched).unwrap();
        replacement
            .advance("replacement", "fixture-owner", Event::Wait, 5, 5)
            .unwrap();
        drop(replacement);
        let gapped = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        gapped
            .connection
            .execute("UPDATE run_projection SET position=9", [])
            .unwrap();
        let mut store = gapped.recover_existing(10).unwrap();
        assert_eq!(store.observe("initial"), Ok(None));
        assert_eq!(
            store.observe("replacement").unwrap().unwrap().state,
            State::Suspended
        );
        store.recover_leases(11).unwrap();
        drop(store);
        let check = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        let position: i64 = check
            .connection
            .query_row("SELECT position FROM run_projection", [], |row| row.get(0))
            .unwrap();
        assert_eq!(position, 0);
    }

    #[test]
    fn handoff_commits_existing_expired_leases_before_returning_a_store() {
        let scratch = TempProfile::new();
        let mut create = SqliteProjection::open(&scratch.0, Mode::CreateNew).unwrap();
        let mut future = row("future", State::Running);
        future.lease_expires_at = 19;
        let before = [
            row("expired", State::Running),
            row("waiting", State::Waiting),
            row("already-suspended", State::Suspended),
            row("unproven-mutation", State::NeedsReconciliation),
            row("terminal", State::Completed),
            row("cancelled", State::Cancelled),
            future,
        ];
        create.save(&before).unwrap();
        drop(create);

        let existing = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        let recovered = existing.recover_existing(18).unwrap();
        for name in ["expired", "waiting", "already-suspended"] {
            assert_eq!(
                recovered.observe_historical_status(name, "fixture-owner"),
                Ok(Some(HistoricalRunStatus::RecordedSuspended))
            );
            assert_eq!(recovered.observe(name).unwrap().unwrap().updated_at, 18);
        }
        assert_eq!(
            recovered.observe_historical_status("unproven-mutation", "fixture-owner"),
            Ok(Some(HistoricalRunStatus::RecordedNeedsReconciliation))
        );
        assert_eq!(
            recovered.observe_historical_status("future", "fixture-owner"),
            Ok(Some(HistoricalRunStatus::ActiveUnverified))
        );
        drop(recovered);

        let check = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        let mut expected = before;
        for row in &mut expected[..3] {
            row.state = State::Suspended;
            row.updated_at = 18;
        }
        assert_eq!(check.load().unwrap(), expected);
    }

    #[test]
    fn recovery_write_refusal_returns_no_store_and_leaves_committed_snapshot_unchanged() {
        let scratch = TempProfile::new();
        let mut create = SqliteProjection::open(&scratch.0, Mode::CreateNew).unwrap();
        let before = row("expired", State::Running);
        create.save(std::slice::from_ref(&before)).unwrap();
        drop(create);

        let existing = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        // Benign per-connection write refusal on the private synthetic database.
        existing
            .connection
            .pragma_update(None, "query_only", true)
            .unwrap();
        assert!(matches!(
            existing.recover_existing(18),
            Err(RecoveryError::Store(RunStoreError::Save(
                SaveError::NotWritten
            )))
        ));
        let check = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        assert_eq!(check.load().unwrap(), [before]);
    }

    #[test]
    fn existing_snapshot_without_due_leases_does_not_need_a_recovery_write() {
        let scratch = TempProfile::new();
        let mut create = SqliteProjection::open(&scratch.0, Mode::CreateNew).unwrap();
        let mut unproven = row("unproven-mutation", State::NeedsReconciliation);
        unproven.lease_expires_at = 10;
        let before = [row("not-yet-due", State::Waiting), unproven];
        create.save(&before).unwrap();
        drop(create);

        let existing = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        existing
            .connection
            .pragma_update(None, "query_only", true)
            .unwrap();
        let recovered = existing.recover_existing(17).unwrap();
        for row in &before {
            assert_eq!(recovered.observe(&row.id).unwrap(), Some(row));
        }
    }

    #[test]
    fn identical_committed_recovery_reopens_without_requiring_a_save() {
        let scratch = TempProfile::new();
        let mut create = SqliteProjection::open(&scratch.0, Mode::CreateNew).unwrap();
        let mut expected = row("recovered", State::Running);
        create.save(std::slice::from_ref(&expected)).unwrap();
        drop(create);

        let existing = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        drop(existing.recover_existing(18).unwrap());
        expected.state = State::Suspended;
        expected.updated_at = 18;

        let existing = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        assert_eq!(existing.load().unwrap(), [expected.clone()]);
        existing
            .connection
            .pragma_update(None, "query_only", true)
            .unwrap();
        let recovered = existing.recover_existing(18).unwrap();
        assert_eq!(recovered.observe(&expected.id).unwrap(), Some(&expected));
        drop(recovered);

        let existing = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        assert_eq!(existing.load().unwrap(), [expected]);
    }

    #[test]
    fn recovery_handoff_does_not_admit_create_new_mode() {
        let scratch = TempProfile::new();
        let mut create = SqliteProjection::open(&scratch.0, Mode::CreateNew).unwrap();
        let before = row("not-open-existing", State::Waiting);
        create.save(std::slice::from_ref(&before)).unwrap();
        assert!(matches!(
            create.recover_existing(18),
            Err(RecoveryError::NotExisting)
        ));
        let check = SqliteProjection::open(&scratch.0, Mode::OpenExisting).unwrap();
        assert_eq!(check.load().unwrap(), [before]);
    }

    #[test]
    fn committed_order_and_state_survive_database_reopen() {
        let root = TempProfile::new();
        let mut db = SqliteProjection::open(&root.0, Mode::CreateNew).unwrap();
        assert!(db.load().unwrap().is_empty());
        let before = vec![row("b", State::Running), row("a", State::Waiting)];
        db.save(&before).unwrap();
        let mut store = RunStore::from_snapshot(db.load().unwrap(), db).unwrap();
        assert_eq!(
            store.observe_historical_status("b", "fixture-owner"),
            Ok(Some(HistoricalRunStatus::ActiveUnverified))
        );
        assert_eq!(store.observe_historical_status("b", "other"), Ok(None));
        store
            .advance("b", "fixture-owner", Event::Cancel, 4, 12)
            .unwrap();
        drop(store);
        let reader = SqliteProjection::open(&root.0, Mode::OpenExisting).unwrap();
        let after = reader.load().unwrap();
        assert_eq!(
            after.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["b", "a"]
        );
        assert_eq!(after[0].state, State::Cancelled);
        assert_eq!(after[0].updated_at, 4);
        assert_eq!(after[1], before[1]);
        let reopened = RunStore::from_snapshot(after, reader).unwrap();
        assert_eq!(
            reopened.observe_historical_status("b", "fixture-owner"),
            Ok(Some(HistoricalRunStatus::RecordedCancelled))
        );
        assert_eq!(
            reopened.observe_historical_status("a", "fixture-owner"),
            Ok(Some(HistoricalRunStatus::ActiveUnverified))
        );
        assert_eq!(reopened.observe_historical_status("b", "other"), Ok(None));
        assert_eq!(
            reopened.observe_historical_status("missing", "fixture-owner"),
            Ok(None)
        );
    }

    #[test]
    fn duplicate_or_out_of_range_replacement_does_not_destroy_last_snapshot() {
        let root = TempProfile::new();
        let mut db = SqliteProjection::open(&root.0, Mode::CreateNew).unwrap();
        let record = row("old", State::Waiting);
        db.save(std::slice::from_ref(&record)).unwrap();
        assert_eq!(
            db.save(&[record.clone(), record.clone()]),
            Err(SaveError::NotWritten)
        );
        assert_eq!(db.load().unwrap().as_slice(), std::slice::from_ref(&record));
        let mut large = record.clone();
        large.updated_at = u64::MAX;
        assert_eq!(db.save(&[large]), Err(SaveError::NotWritten));
        assert_eq!(db.load().unwrap(), [record]);
    }

    #[test]
    fn existing_or_unknown_data_is_never_initialized_in_place() {
        let root = TempProfile::new();
        let path = root.0.join(DB_NAME);
        assert!(SqliteProjection::open(&root.0, Mode::OpenExisting).is_err());
        assert!(!path.exists());
        let original = b"unknown durable file; do not rewrite";
        fs::write(&path, original).unwrap();
        assert!(SqliteProjection::open(&root.0, Mode::CreateNew).is_err());
        assert!(SqliteProjection::open(&root.0, Mode::OpenExisting).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[test]
    #[cfg(unix)]
    fn refuses_symlink_database_without_touching_its_target() {
        let root = TempProfile::new();
        let other = TempProfile::new();
        let target = other.0.join("outside");
        fs::write(&target, b"unchanged").unwrap();
        std::os::unix::fs::symlink(&target, root.0.join(DB_NAME)).unwrap();
        assert!(SqliteProjection::open(&root.0, Mode::CreateNew).is_err());
        assert!(SqliteProjection::open(&root.0, Mode::OpenExisting).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"unchanged");
    }
    #[test]
    fn stale_sidecars_block_new_database_creation() {
        let root = TempProfile::new();
        let sidecar = root.0.join(format!("{DB_NAME}-journal"));
        fs::write(&sidecar, b"inert").unwrap();
        assert!(SqliteProjection::open(&root.0, Mode::CreateNew).is_err());
        assert!(!root.0.join(DB_NAME).exists());
        assert_eq!(fs::read(sidecar).unwrap(), b"inert");
    }

    #[test]
    fn limits_whole_snapshot_before_deleting_last_proven_state() {
        let root = TempProfile::new();
        let mut db = SqliteProjection::open(&root.0, Mode::CreateNew).unwrap();
        let original = row("original", State::Waiting);
        db.save(std::slice::from_ref(&original)).unwrap();
        // Each cell is valid on its own; the combined byte burden is not.
        let oversize: Vec<_> = (0..300)
            .map(|i| {
                let mut record = row(&format!("{}-{i}", "x".repeat(15_500)), State::Running);
                record.owner = "y".repeat(15_500);
                record
            })
            .collect();
        assert_eq!(db.save(&oversize), Err(SaveError::NotWritten));
        assert_eq!(db.load().unwrap(), [original]);
    }
    #[test]
    #[cfg(unix)]
    fn tests_create_private_profiles_from_the_canonical_temp_root() {
        let parent = TempProfile::new();
        let real = parent.0.join("real");
        let alias = parent.0.join("alias");
        fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let profile = TempProfile::new_under(&alias);
        assert_eq!(profile.0.parent().unwrap(), real.canonicalize().unwrap());
        assert!(SqliteProjection::open(&profile.0, Mode::CreateNew).is_ok());
        let aliased_profile = alias.join(profile.0.file_name().unwrap());
        assert!(SqliteProjection::open(&aliased_profile, Mode::OpenExisting).is_err());
    }
    #[cfg(target_os = "linux")]
    const CRASH_MARKER: &str = ".comgu-storage-crash-fixture";
    #[cfg(target_os = "linux")]
    const CRASH_MARKER_BYTES: &[u8] = b"synthetic v5 rollback fixture";

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "invoked only as an owned subprocess by the synthetic journal test"]
    fn crash_fixture_child() {
        use std::io::Write;
        let Ok(name) = std::env::var("COMGU_STORAGE_FIXTURE_NAME") else {
            return;
        };
        let fields: Vec<_> = name.split('-').collect();
        assert!(
            fields.len() == 5
                && fields[..3] == ["comgu", "native", "test"]
                && fields[3..].iter().all(|x| !x.is_empty()
                    && x.len() <= 20
                    && x.bytes().all(|b| b.is_ascii_digit()))
        );
        let root = std::env::temp_dir().canonicalize().unwrap().join(name);
        let marker = root.join(CRASH_MARKER);
        let meta = fs::symlink_metadata(&marker).unwrap();
        assert!(meta.is_file() && meta.len() == CRASH_MARKER_BYTES.len() as u64);
        assert_eq!(fs::read(marker).unwrap(), CRASH_MARKER_BYTES);

        let mut db = SqliteProjection::open(&root, Mode::OpenExisting).unwrap();
        // Spread writes over several pages while retaining the live transaction.
        db.connection.pragma_update(None, "cache_size", 4).unwrap();
        let tx = db
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        tx.execute("DELETE FROM run_projection", []).unwrap();
        let owner = "fixture-owner-".repeat(400);
        for n in 0..32 {
            tx.execute(
                "INSERT INTO run_projection
                 (id, owner, position, state, updated_at, lease_expires_at) VALUES (?1, ?2, ?3, 0, 1, 20)",
                params![format!("uncommitted-{n}"), owner, n],
            ).unwrap();
        }
        let journal = root.join(format!("{DB_NAME}-journal"));
        assert!(fs::symlink_metadata(journal).unwrap().len() > 512);
        println!("COMGU_FIXTURE_UNCOMMITTED_JOURNAL");
        std::io::stdout().flush().unwrap();
        std::thread::sleep(Duration::from_secs(10));
        // If the parent did not stop this process the fallback is still rollback.
        tx.rollback().unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn abrupt_process_loss_restores_last_committed_snapshot() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        use std::sync::mpsc;

        let root = TempProfile::new();
        fs::write(root.0.join(CRASH_MARKER), CRASH_MARKER_BYTES).unwrap();
        let before = row("committed", State::Waiting);
        let mut db = SqliteProjection::open(&root.0, Mode::CreateNew).unwrap();
        db.save(std::slice::from_ref(&before)).unwrap();
        drop(db);

        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::crash_fixture_child",
                "--ignored",
                "--nocapture",
            ])
            .env("COMGU_STORAGE_FIXTURE_NAME", root.0.file_name().unwrap())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, ready) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            let staged = BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
                .any(|line| line.contains("COMGU_FIXTURE_UNCOMMITTED_JOURNAL"));
            let _ = send.send(staged);
        });
        let staged = ready.recv_timeout(Duration::from_secs(4)) == Ok(true);
        let kill = child.kill();
        let exit = child.wait();
        reader.join().unwrap();
        assert!(staged, "test child did not prove uncommitted journal state");
        kill.unwrap();
        assert!(!exit.unwrap().success());

        let reopened = SqliteProjection::open(&root.0, Mode::OpenExisting).unwrap();
        assert_eq!(reopened.load().unwrap(), [before]);
    }
}
