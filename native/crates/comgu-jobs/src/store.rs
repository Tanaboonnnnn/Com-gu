//! SQLite-backed durable job store.
//!
//! Every transition is a single immediate transaction with a compare-and-set
//! on the predecessor row. A proven rollback publishes nothing; an ambiguous
//! commit poisons the store until it is reopened. The store never dispatches
//! handlers and never replays a job.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::path::Path;
use std::time::Duration;

use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Row, Transaction, TransactionBehavior, limits::Limit,
    params, params_from_iter, types::ValueRef,
};

use crate::model::{
    CancelOutcome, EffectClass, Heartbeat, InvalidRequest, JobCompletion, JobError, JobRecord,
    JobState, MAX_ATTEMPTS, MAX_DETAIL_BYTES, MAX_ID_BYTES, MAX_IDEMPOTENCY_KEY_BYTES, MAX_JOBS,
    MAX_KIND_BYTES, MAX_LEASE_MS, MAX_LIST, MAX_OUTCOME_CODE_BYTES, MAX_PAYLOAD_BYTES,
    MAX_TIMEOUT_MS, OUTCOME_CANCELLED, OUTCOME_RECONCILED_APPLIED, OUTCOME_RECONCILED_NOT_APPLIED,
    OUTCOME_SUCCEEDED, ReconcileEvidence, RecoveryReport, SubmitRequest, SubmitResult,
    bound_detail, sanitize_code, valid_id, valid_outcome_code,
};

pub(crate) const DB_NAME: &str = "v5-jobs.sqlite3";
pub(crate) const APP_ID: i64 = 0x4347_4A35;
pub(crate) const FORMAT: i64 = 1;
pub(crate) const SQLITE_ROW_BYTES: i32 = 128 * 1024;
const MAX_RECOVERY_BATCH: usize = 1024;

const CREATE_JOBS: &str = "CREATE TABLE jobs(
    id TEXT NOT NULL PRIMARY KEY,
    seq INTEGER NOT NULL UNIQUE CHECK(seq >= 1),
    idempotency_key TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL,
    payload BLOB NOT NULL,
    effect INTEGER NOT NULL CHECK(effect IN (0, 1)),
    state INTEGER NOT NULL CHECK(state BETWEEN 0 AND 6),
    attempt INTEGER NOT NULL CHECK(attempt >= 0 AND attempt <= max_attempts),
    max_attempts INTEGER NOT NULL CHECK(max_attempts BETWEEN 1 AND 8),
    timeout_ms INTEGER NOT NULL CHECK(timeout_ms BETWEEN 1 AND 86400000),
    created_at INTEGER NOT NULL CHECK(created_at >= 0),
    updated_at INTEGER NOT NULL CHECK(updated_at >= 0),
    started_at INTEGER CHECK(started_at IS NULL OR started_at >= 0),
    finished_at INTEGER CHECK(finished_at IS NULL OR finished_at >= 0),
    deadline_at INTEGER CHECK(deadline_at IS NULL OR deadline_at >= 0),
    heartbeat_at INTEGER CHECK(heartbeat_at IS NULL OR heartbeat_at >= 0),
    lease_expires_at INTEGER CHECK(lease_expires_at IS NULL OR lease_expires_at >= 0),
    cancel_requested INTEGER NOT NULL CHECK(cancel_requested IN (0, 1)),
    outcome_code TEXT,
    outcome_detail TEXT,
    reconciled INTEGER NOT NULL CHECK(reconciled IN (0, 1))
) STRICT";
const CREATE_META: &str = "CREATE TABLE job_meta(
    key TEXT NOT NULL PRIMARY KEY,
    value INTEGER NOT NULL
) STRICT";
const CREATE_INDEX: &str = "CREATE INDEX jobs_state_created ON jobs(state, created_at, seq)";

pub(crate) const COLUMNS: &str = "id, seq, idempotency_key, kind, payload, effect, state, attempt, \
    max_attempts, timeout_ms, created_at, updated_at, started_at, finished_at, deadline_at, \
    heartbeat_at, lease_expires_at, cancel_requested, outcome_code, outcome_detail, reconciled";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    CreateNew,
    OpenExisting,
}

pub struct JobStore {
    connection: Connection,
    uncertain: bool,
}

impl JobStore {
    /// Only an existing, private profile under the caller's exclusive owner
    /// lease is allowed. Supply the canonical, already authorized directory.
    /// Existing-mode open may recover SQLite's own hot journal and is not
    /// read-only discovery. This is not a sandbox or a profile path selector.
    pub fn open(approved_profile: &Path, mode: Mode) -> Result<Self, JobError> {
        let directory =
            fs::symlink_metadata(approved_profile).map_err(|_| JobError::Unavailable)?;
        if !approved_profile.is_absolute() || !directory.is_dir() {
            return Err(JobError::Unavailable);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if directory.mode() & 0o077 != 0 {
                return Err(JobError::Unavailable);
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
            options.open(&path).map_err(|_| JobError::Unavailable)?;
        }
        let metadata = fs::symlink_metadata(&path).map_err(|_| JobError::Unavailable)?;
        if !metadata.is_file() {
            return Err(JobError::Unavailable);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() != 1 || metadata.mode() & 0o077 != 0 {
                return Err(JobError::Unavailable);
            }
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE;
        let mut connection =
            Connection::open_with_flags(&path, flags).map_err(|_| JobError::Unavailable)?;
        connection
            .set_limit(Limit::SQLITE_LIMIT_LENGTH, SQLITE_ROW_BYTES)
            .map_err(|_| JobError::Unavailable)?;
        connection
            .busy_timeout(Duration::from_millis(100))
            .map_err(|_| JobError::Unavailable)?;
        connection
            .pragma_update(None, "trusted_schema", false)
            .map_err(|_| JobError::Unavailable)?;
        if mode == Mode::OpenExisting {
            let app: i64 = connection
                .pragma_query_value(None, "application_id", |r| r.get(0))
                .map_err(|_| JobError::WrongFormat)?;
            let version: i64 = connection
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .map_err(|_| JobError::WrongFormat)?;
            if app != APP_ID || version != FORMAT {
                return Err(JobError::WrongFormat);
            }
        }
        let journal: String = connection
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .map_err(|_| JobError::Unavailable)?;
        if !journal.eq_ignore_ascii_case("delete") {
            return Err(JobError::WrongFormat);
        }
        connection
            .pragma_update(None, "synchronous", "EXTRA")
            .map_err(|_| JobError::Unavailable)?;
        if mode == Mode::CreateNew {
            let tx = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| JobError::Unavailable)?;
            tx.execute_batch(CREATE_JOBS)
                .map_err(|_| JobError::Unavailable)?;
            tx.execute_batch(CREATE_META)
                .map_err(|_| JobError::Unavailable)?;
            tx.execute_batch(CREATE_INDEX)
                .map_err(|_| JobError::Unavailable)?;
            tx.execute(
                "INSERT INTO job_meta(key, value) VALUES ('next_seq', 1)",
                [],
            )
            .map_err(|_| JobError::Unavailable)?;
            tx.pragma_update(None, "application_id", APP_ID)
                .map_err(|_| JobError::Unavailable)?;
            tx.pragma_update(None, "user_version", FORMAT)
                .map_err(|_| JobError::Unavailable)?;
            tx.commit().map_err(|_| JobError::Unavailable)?;
        }
        check_schema(&connection)?;
        Ok(Self {
            connection,
            uncertain: false,
        })
    }

    pub fn is_available(&self) -> bool {
        !self.uncertain
    }

    /// Submit a job once per idempotency key. An identical duplicate returns
    /// the existing job with `created == false`; a different spec conflicts.
    pub fn submit(&mut self, request: &SubmitRequest, now: u64) -> Result<SubmitResult, JobError> {
        self.ensure_available()?;
        request.validate().map_err(JobError::InvalidRequest)?;
        let now_i = timestamp_i64(now)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| JobError::NotWritten)?;
        let result = (|| -> Result<SubmitResult, JobError> {
            let existing = tx
                .query_row(
                    &format!("SELECT {COLUMNS} FROM main.jobs WHERE idempotency_key = ?1"),
                    [&request.idempotency_key],
                    decode_job,
                )
                .optional()
                .map_err(|_| JobError::WrongFormat)?;
            if let Some(job) = existing {
                if job.kind == request.kind
                    && job.payload == request.payload
                    && job.effect == request.effect
                    && job.timeout_ms == request.timeout_ms
                    && job.max_attempts == request.max_attempts
                {
                    return Ok(SubmitResult {
                        job,
                        created: false,
                    });
                }
                return Err(JobError::Conflict);
            }
            let seq: i64 = tx
                .query_row(
                    "SELECT value FROM main.job_meta WHERE key = 'next_seq'",
                    [],
                    |row| row.get(0),
                )
                .map_err(|_| JobError::WrongFormat)?;
            if !(1..=MAX_JOBS as i64).contains(&seq) {
                return Err(JobError::CapacityExceeded);
            }
            let id = format!("job-{seq}");
            tx.execute(
                "UPDATE main.job_meta SET value = value + 1 WHERE key = 'next_seq'",
                [],
            )
            .map_err(|_| JobError::NotWritten)?;
            tx.execute(
                "INSERT INTO main.jobs(id, seq, idempotency_key, kind, payload, effect, state, \
                 attempt, max_attempts, timeout_ms, created_at, updated_at, started_at, \
                 finished_at, deadline_at, heartbeat_at, lease_expires_at, cancel_requested, \
                 outcome_code, outcome_detail, reconciled) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 0, ?7, ?8, ?9, ?9, NULL, NULL, NULL, NULL, \
                 NULL, 0, NULL, NULL, 0)",
                params![
                    id,
                    seq,
                    request.idempotency_key,
                    request.kind,
                    request.payload,
                    request.effect.code(),
                    request.max_attempts as i64,
                    request.timeout_ms as i64,
                    now_i,
                ],
            )
            .map_err(|_| JobError::NotWritten)?;
            let job = read_job(&tx, &id)?;
            Ok(SubmitResult { job, created: true })
        })();
        match result {
            Ok(value) => commit_tx(tx, &mut self.uncertain, value),
            Err(error) => rollback_tx(tx, &mut self.uncertain, error),
        }
    }

    /// Read-only compatibility check for an exact pre-redaction submission.
    /// It cannot insert a job, register a launch, or change an existing state.
    pub(crate) fn existing_receipt(
        &self,
        request: &SubmitRequest,
    ) -> Result<Option<JobRecord>, JobError> {
        self.ensure_available()?;
        request.validate().map_err(JobError::InvalidRequest)?;
        let found = self
            .connection
            .query_row(
                &format!("SELECT {COLUMNS} FROM main.jobs WHERE idempotency_key = ?1"),
                [&request.idempotency_key],
                decode_job,
            )
            .optional()
            .map_err(|_| JobError::WrongFormat)?;
        Ok(found.filter(|j| {
            j.kind == request.kind
                && j.payload == request.payload
                && j.effect == request.effect
                && j.timeout_ms == request.timeout_ms
                && j.max_attempts == request.max_attempts
        }))
    }

    pub fn get(&self, id: &str) -> Result<Option<JobRecord>, JobError> {
        self.ensure_available()?;
        if !valid_id(id) {
            return Ok(None);
        }
        self.connection
            .query_row(
                &format!("SELECT {COLUMNS} FROM main.jobs WHERE id = ?1"),
                [id],
                decode_job,
            )
            .optional()
            .map_err(|_| JobError::WrongFormat)
    }

    pub fn list(&self, limit: usize) -> Result<Vec<JobRecord>, JobError> {
        self.ensure_available()?;
        let limit = limit.clamp(1, MAX_LIST) as i64;
        let mut statement = self
            .connection
            .prepare(&format!(
                "SELECT {COLUMNS} FROM main.jobs ORDER BY created_at DESC, seq DESC LIMIT ?1"
            ))
            .map_err(|_| JobError::WrongFormat)?;
        let mut cursor = statement
            .query([limit])
            .map_err(|_| JobError::WrongFormat)?;
        let mut jobs = Vec::new();
        while let Some(row) = cursor.next().map_err(|_| JobError::WrongFormat)? {
            jobs.push(decode_job(row).map_err(|_| JobError::WrongFormat)?);
        }
        Ok(jobs)
    }

    /// Claim the oldest queued job whose kind has a registered handler.
    /// The claim increments the attempt and sets a fresh lease and deadline.
    pub fn claim_next(
        &mut self,
        now: u64,
        lease_ms: u64,
        kinds: &BTreeSet<String>,
    ) -> Result<Option<JobRecord>, JobError> {
        self.ensure_available()?;
        if kinds.is_empty() {
            return Ok(None);
        }
        if !(1..=MAX_LEASE_MS).contains(&lease_ms) {
            return Err(JobError::InvalidRequest(InvalidRequest::Config));
        }
        let now_i = timestamp_i64(now)?;
        let lease_i = i64::try_from(lease_ms).map_err(|_| JobError::InvalidClock)?;
        let lease_expires = now_i.checked_add(lease_i).ok_or(JobError::InvalidClock)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| JobError::NotWritten)?;
        let result = (|| -> Result<Option<JobRecord>, JobError> {
            let placeholders = (0..kinds.len())
                .map(|index| format!("?{}", index + 1))
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!(
                "SELECT {COLUMNS} FROM main.jobs WHERE state = 0 AND kind IN ({placeholders}) \
                 ORDER BY created_at ASC, seq ASC LIMIT 1"
            );
            let candidate = tx
                .query_row(&sql, params_from_iter(kinds.iter()), decode_job)
                .optional()
                .map_err(|_| JobError::WrongFormat)?;
            let Some(job) = candidate else {
                return Ok(None);
            };
            let timeout_i = i64::try_from(job.timeout_ms).map_err(|_| JobError::WrongFormat)?;
            let deadline = now_i.checked_add(timeout_i).ok_or(JobError::InvalidClock)?;
            let attempt = job.attempt.checked_add(1).ok_or(JobError::WrongFormat)?;
            if attempt > job.max_attempts {
                return Err(JobError::WrongFormat);
            }
            let changed = tx
                .execute(
                    "UPDATE main.jobs SET state = 1, attempt = ?1, started_at = ?2, \
                     deadline_at = ?3, heartbeat_at = ?2, lease_expires_at = ?4, updated_at = ?2 \
                     WHERE id = ?5 AND state = 0 AND attempt = ?6",
                    params![
                        attempt as i64,
                        now_i,
                        deadline,
                        lease_expires,
                        job.id,
                        job.attempt as i64,
                    ],
                )
                .map_err(|_| JobError::NotWritten)?;
            if changed != 1 {
                return Ok(None);
            }
            read_job(&tx, &job.id).map(Some)
        })();
        match result {
            Ok(value) => commit_tx(tx, &mut self.uncertain, value),
            Err(error) => rollback_tx(tx, &mut self.uncertain, error),
        }
    }

    /// Extend the lease of a running attempt and report a pending cancel request.
    pub fn heartbeat(
        &mut self,
        id: &str,
        attempt: u32,
        now: u64,
        lease_ms: u64,
    ) -> Result<Heartbeat, JobError> {
        self.ensure_available()?;
        if !(1..=MAX_LEASE_MS).contains(&lease_ms) {
            return Err(JobError::InvalidRequest(InvalidRequest::Config));
        }
        let now_i = timestamp_i64(now)?;
        let lease_i = i64::try_from(lease_ms).map_err(|_| JobError::InvalidClock)?;
        let lease_expires = now_i.checked_add(lease_i).ok_or(JobError::InvalidClock)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| JobError::NotWritten)?;
        let result = (|| -> Result<Heartbeat, JobError> {
            let changed = tx
                .execute(
                    "UPDATE main.jobs SET heartbeat_at = ?1, lease_expires_at = ?2 \
                     WHERE id = ?3 AND state = 1 AND attempt = ?4",
                    params![now_i, lease_expires, id, attempt as i64],
                )
                .map_err(|_| JobError::NotWritten)?;
            if changed != 1 {
                return Ok(Heartbeat::Lost);
            }
            let cancel: i64 = tx
                .query_row(
                    "SELECT cancel_requested FROM main.jobs WHERE id = ?1",
                    [id],
                    |row| row.get(0),
                )
                .map_err(|_| JobError::WrongFormat)?;
            Ok(if cancel == 1 {
                Heartbeat::CancelRequested
            } else {
                Heartbeat::Extended
            })
        })();
        match result {
            Ok(value) => commit_tx(tx, &mut self.uncertain, value),
            Err(error) => rollback_tx(tx, &mut self.uncertain, error),
        }
    }

    /// Settle a running attempt with the handler's completion.
    pub fn settle(
        &mut self,
        id: &str,
        attempt: u32,
        completion: &JobCompletion,
        now: u64,
    ) -> Result<JobRecord, JobError> {
        self.ensure_available()?;
        let now_i = timestamp_i64(now)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| JobError::NotWritten)?;
        let result = (|| -> Result<JobRecord, JobError> {
            let current = tx
                .query_row(
                    &format!("SELECT {COLUMNS} FROM main.jobs WHERE id = ?1"),
                    [id],
                    decode_job,
                )
                .optional()
                .map_err(|_| JobError::WrongFormat)?;
            let Some(current) = current else {
                return Err(JobError::NotFound);
            };
            if current.state != JobState::Running || current.attempt != attempt {
                return Err(JobError::StaleAttempt);
            }
            let (state, code, detail) = match completion {
                JobCompletion::Succeeded { detail } => (
                    JobState::Succeeded,
                    OUTCOME_SUCCEEDED.to_owned(),
                    bound_detail(detail),
                ),
                JobCompletion::Failed { code, detail } => {
                    (JobState::Failed, sanitize_code(code), bound_detail(detail))
                }
                JobCompletion::Cancelled { detail } => (
                    JobState::Cancelled,
                    OUTCOME_CANCELLED.to_owned(),
                    bound_detail(detail),
                ),
            };
            let changed = tx
                .execute(
                    "UPDATE main.jobs SET state = ?1, finished_at = ?2, updated_at = ?2, \
                     outcome_code = ?3, outcome_detail = ?4 \
                     WHERE id = ?5 AND state = 1 AND attempt = ?6",
                    params![state.code(), now_i, code, detail, id, attempt as i64],
                )
                .map_err(|_| JobError::NotWritten)?;
            if changed != 1 {
                return Err(JobError::StaleAttempt);
            }
            read_job(&tx, id)
        })();
        match result {
            Ok(value) => commit_tx(tx, &mut self.uncertain, value),
            Err(error) => rollback_tx(tx, &mut self.uncertain, error),
        }
    }

    /// Request cancellation. Queued jobs cancel immediately; running jobs
    /// record the request and settle when the handler returns.
    pub fn request_cancel(&mut self, id: &str, now: u64) -> Result<CancelOutcome, JobError> {
        self.ensure_available()?;
        let now_i = timestamp_i64(now)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| JobError::NotWritten)?;
        let result = (|| -> Result<CancelOutcome, JobError> {
            let current = tx
                .query_row(
                    &format!("SELECT {COLUMNS} FROM main.jobs WHERE id = ?1"),
                    [id],
                    decode_job,
                )
                .optional()
                .map_err(|_| JobError::WrongFormat)?;
            let Some(current) = current else {
                return Err(JobError::NotFound);
            };
            match current.state {
                JobState::Queued => {
                    let changed = tx
                        .execute(
                            "UPDATE main.jobs SET state = 4, finished_at = ?1, updated_at = ?1, \
                             outcome_code = 'cancelled', outcome_detail = 'cancelled before start' \
                             WHERE id = ?2 AND state = 0",
                            params![now_i, id],
                        )
                        .map_err(|_| JobError::NotWritten)?;
                    if changed != 1 {
                        return Err(JobError::StaleAttempt);
                    }
                    Ok(CancelOutcome::Cancelled(read_job(&tx, id)?))
                }
                JobState::Running => {
                    if current.cancel_requested {
                        return Ok(CancelOutcome::Requested(current));
                    }
                    let changed = tx
                        .execute(
                            "UPDATE main.jobs SET cancel_requested = 1, updated_at = ?1 \
                             WHERE id = ?2 AND state = 1 AND attempt = ?3",
                            params![now_i, id, current.attempt as i64],
                        )
                        .map_err(|_| JobError::NotWritten)?;
                    if changed != 1 {
                        return Err(JobError::StaleAttempt);
                    }
                    Ok(CancelOutcome::Requested(read_job(&tx, id)?))
                }
                JobState::Interrupted => Ok(CancelOutcome::NeedsReconciliation(current)),
                _ => Ok(CancelOutcome::AlreadyTerminal(current)),
            }
        })();
        match result {
            Ok(value) => commit_tx(tx, &mut self.uncertain, value),
            Err(error) => rollback_tx(tx, &mut self.uncertain, error),
        }
    }

    /// Whether any durable job is still in the running state.
    pub fn has_running(&self) -> Result<bool, JobError> {
        self.ensure_available()?;
        self.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM main.jobs WHERE state = 1)",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map(|present| present != 0)
            .map_err(|_| JobError::WrongFormat)
    }

    /// Move running jobs whose deadline has passed to `TIMED_OUT`.
    pub fn expire_timeouts(&mut self, now: u64) -> Result<Vec<JobRecord>, JobError> {
        self.ensure_available()?;
        let now_i = timestamp_i64(now)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| JobError::NotWritten)?;
        let result = (|| -> Result<Vec<JobRecord>, JobError> {
            let mut statement = tx
                .prepare(&format!(
                    "SELECT {COLUMNS} FROM main.jobs WHERE state = 1 AND deadline_at IS NOT NULL \
                     AND deadline_at <= ?1 ORDER BY deadline_at ASC, seq ASC LIMIT ?2"
                ))
                .map_err(|_| JobError::WrongFormat)?;
            let mut cursor = statement
                .query(params![now_i, MAX_RECOVERY_BATCH as i64])
                .map_err(|_| JobError::WrongFormat)?;
            let mut due = Vec::new();
            while let Some(row) = cursor.next().map_err(|_| JobError::WrongFormat)? {
                due.push(decode_job(row).map_err(|_| JobError::WrongFormat)?);
            }
            drop(cursor);
            drop(statement);
            let mut expired = Vec::with_capacity(due.len());
            for job in due {
                let changed = tx
                    .execute(
                        "UPDATE main.jobs SET state = 5, finished_at = ?1, updated_at = ?1, \
                         outcome_code = 'timed_out', outcome_detail = 'job exceeded its deadline' \
                         WHERE id = ?2 AND state = 1 AND attempt = ?3",
                        params![now_i, job.id, job.attempt as i64],
                    )
                    .map_err(|_| JobError::NotWritten)?;
                if changed == 1 {
                    expired.push(read_job(&tx, &job.id)?);
                }
            }
            Ok(expired)
        })();
        match result {
            Ok(value) => commit_tx(tx, &mut self.uncertain, value),
            Err(error) => rollback_tx(tx, &mut self.uncertain, error),
        }
    }

    /// Startup handoff under the exclusive profile lease. Consumes the store
    /// so recovery cannot run against a live runtime.
    ///
    /// Running side-effecting jobs become `INTERRUPTED` and are never replayed.
    /// Running read-only jobs with attempts left are re-queued; a pending
    /// cancel request cancels them instead. Terminal rows are unchanged.
    pub fn recover(mut self, now: u64) -> Result<(Self, RecoveryReport), JobError> {
        self.ensure_available()?;
        let now_i = timestamp_i64(now)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| JobError::NotWritten)?;
        let result = (|| -> Result<RecoveryReport, JobError> {
            let mut statement = tx
                .prepare(&format!(
                    "SELECT {COLUMNS} FROM main.jobs WHERE state = 1 ORDER BY seq ASC LIMIT ?1"
                ))
                .map_err(|_| JobError::WrongFormat)?;
            let mut cursor = statement
                .query([(MAX_JOBS + 1) as i64])
                .map_err(|_| JobError::WrongFormat)?;
            let mut running = Vec::new();
            while let Some(row) = cursor.next().map_err(|_| JobError::WrongFormat)? {
                if running.len() == MAX_JOBS {
                    return Err(JobError::WrongFormat);
                }
                running.push(decode_job(row).map_err(|_| JobError::WrongFormat)?);
            }
            drop(cursor);
            drop(statement);
            let mut report = RecoveryReport::default();
            for job in running {
                match job.effect {
                    EffectClass::SideEffecting => {
                        let changed = tx
                            .execute(
                                "UPDATE main.jobs SET state = 6, finished_at = ?1, updated_at = ?1, \
                                 outcome_code = 'interrupted', outcome_detail = 'previous attempt \
                                 outcome unknown; reconcile evidence before any retry', \
                                 reconciled = 0 WHERE id = ?2 AND state = 1 AND attempt = ?3",
                                params![now_i, job.id, job.attempt as i64],
                            )
                            .map_err(|_| JobError::NotWritten)?;
                        if changed == 1 {
                            report.interrupted.push(read_job(&tx, &job.id)?);
                        }
                    }
                    EffectClass::ReadOnly => {
                        if job.cancel_requested {
                            let changed = tx
                                .execute(
                                    "UPDATE main.jobs SET state = 4, finished_at = ?1, \
                                     updated_at = ?1, outcome_code = 'cancelled', \
                                     outcome_detail = 'cancelled before recovery', \
                                     cancel_requested = 0 WHERE id = ?2 AND state = 1 AND attempt = ?3",
                                    params![now_i, job.id, job.attempt as i64],
                                )
                                .map_err(|_| JobError::NotWritten)?;
                            if changed == 1 {
                                report.cancelled.push(read_job(&tx, &job.id)?);
                            }
                        } else if job.attempt < job.max_attempts {
                            let changed = tx
                                .execute(
                                    "UPDATE main.jobs SET state = 0, updated_at = ?1, \
                                     started_at = NULL, deadline_at = NULL, heartbeat_at = NULL, \
                                     lease_expires_at = NULL, cancel_requested = 0 \
                                     WHERE id = ?2 AND state = 1 AND attempt = ?3",
                                    params![now_i, job.id, job.attempt as i64],
                                )
                                .map_err(|_| JobError::NotWritten)?;
                            if changed == 1 {
                                report.requeued.push(read_job(&tx, &job.id)?);
                            }
                        } else {
                            let changed = tx
                                .execute(
                                    "UPDATE main.jobs SET state = 6, finished_at = ?1, \
                                     updated_at = ?1, outcome_code = 'interrupted', \
                                     outcome_detail = 'read-only job exhausted attempts during \
                                     recovery', reconciled = 0 \
                                     WHERE id = ?2 AND state = 1 AND attempt = ?3",
                                    params![now_i, job.id, job.attempt as i64],
                                )
                                .map_err(|_| JobError::NotWritten)?;
                            if changed == 1 {
                                report.interrupted.push(read_job(&tx, &job.id)?);
                            }
                        }
                    }
                }
            }
            Ok(report)
        })();
        match result {
            Ok(report) => {
                commit_tx(tx, &mut self.uncertain, ())?;
                Ok((self, report))
            }
            Err(error) => rollback_tx(tx, &mut self.uncertain, error),
        }
    }

    /// Resolve an interrupted job with external evidence. Inconclusive
    /// evidence is refused; there is no transition back to queued or running.
    pub fn reconcile(
        &mut self,
        id: &str,
        evidence: &ReconcileEvidence,
        now: u64,
    ) -> Result<JobRecord, JobError> {
        self.ensure_available()?;
        let now_i = timestamp_i64(now)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| JobError::NotWritten)?;
        let result = (|| -> Result<JobRecord, JobError> {
            let current = tx
                .query_row(
                    &format!("SELECT {COLUMNS} FROM main.jobs WHERE id = ?1"),
                    [id],
                    decode_job,
                )
                .optional()
                .map_err(|_| JobError::WrongFormat)?;
            let Some(current) = current else {
                return Err(JobError::NotFound);
            };
            let (state, code, detail) = match evidence {
                ReconcileEvidence::Applied { detail } => (
                    JobState::Succeeded,
                    OUTCOME_RECONCILED_APPLIED,
                    bound_detail(detail),
                ),
                ReconcileEvidence::NotApplied { detail } => (
                    JobState::Failed,
                    OUTCOME_RECONCILED_NOT_APPLIED,
                    bound_detail(detail),
                ),
                ReconcileEvidence::Unknown { .. } => {
                    return if current.state == JobState::Interrupted {
                        Err(JobError::InconclusiveEvidence)
                    } else {
                        Err(JobError::InvalidState {
                            current: current.state,
                        })
                    };
                }
            };
            match current.state {
                JobState::Interrupted => {
                    let changed = tx
                        .execute(
                            "UPDATE main.jobs SET state = ?1, finished_at = ?2, updated_at = ?2, \
                             outcome_code = ?3, outcome_detail = ?4, reconciled = 1 \
                             WHERE id = ?5 AND state = 6 AND attempt = ?6",
                            params![
                                state.code(),
                                now_i,
                                code,
                                detail,
                                id,
                                current.attempt as i64,
                            ],
                        )
                        .map_err(|_| JobError::NotWritten)?;
                    if changed != 1 {
                        return Err(JobError::StaleAttempt);
                    }
                    read_job(&tx, id)
                }
                JobState::Succeeded
                    if current.reconciled
                        && matches!(evidence, ReconcileEvidence::Applied { .. }) =>
                {
                    Ok(current)
                }
                JobState::Failed
                    if current.reconciled
                        && matches!(evidence, ReconcileEvidence::NotApplied { .. }) =>
                {
                    Ok(current)
                }
                other => Err(JobError::InvalidState { current: other }),
            }
        })();
        match result {
            Ok(value) => commit_tx(tx, &mut self.uncertain, value),
            Err(error) => rollback_tx(tx, &mut self.uncertain, error),
        }
    }

    /// Move a running attempt to `INTERRUPTED` because its outcome is unknown.
    pub(crate) fn interrupt(
        &mut self,
        id: &str,
        attempt: u32,
        code: &str,
        detail: &str,
        now: u64,
    ) -> Result<JobRecord, JobError> {
        self.ensure_available()?;
        let now_i = timestamp_i64(now)?;
        let code = sanitize_code(code);
        let detail = bound_detail(detail);
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| JobError::NotWritten)?;
        let result = (|| -> Result<JobRecord, JobError> {
            let changed = tx
                .execute(
                    "UPDATE main.jobs SET state = 6, finished_at = ?1, updated_at = ?1, \
                     outcome_code = ?2, outcome_detail = ?3, reconciled = 0 \
                     WHERE id = ?4 AND state = 1 AND attempt = ?5",
                    params![now_i, code, detail, id, attempt as i64],
                )
                .map_err(|_| JobError::NotWritten)?;
            if changed != 1 {
                return Err(JobError::StaleAttempt);
            }
            read_job(&tx, id)
        })();
        match result {
            Ok(value) => commit_tx(tx, &mut self.uncertain, value),
            Err(error) => rollback_tx(tx, &mut self.uncertain, error),
        }
    }

    /// Return a running attempt to the queue after its handler ran (read-only
    /// recovery or a bounded shutdown). The attempt count is preserved.
    pub(crate) fn requeue(
        &mut self,
        id: &str,
        attempt: u32,
        now: u64,
    ) -> Result<JobRecord, JobError> {
        self.ensure_available()?;
        let now_i = timestamp_i64(now)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| JobError::NotWritten)?;
        let result = (|| -> Result<JobRecord, JobError> {
            let changed = tx
                .execute(
                    "UPDATE main.jobs SET state = 0, updated_at = ?1, started_at = NULL, \
                     deadline_at = NULL, heartbeat_at = NULL, lease_expires_at = NULL, \
                     cancel_requested = 0 WHERE id = ?2 AND state = 1 AND attempt = ?3",
                    params![now_i, id, attempt as i64],
                )
                .map_err(|_| JobError::NotWritten)?;
            if changed != 1 {
                return Err(JobError::StaleAttempt);
            }
            read_job(&tx, id)
        })();
        match result {
            Ok(value) => commit_tx(tx, &mut self.uncertain, value),
            Err(error) => rollback_tx(tx, &mut self.uncertain, error),
        }
    }

    /// Release a claim whose handler never started. The attempt counter is
    /// restored because no work was attempted.
    pub(crate) fn release_unstarted(
        &mut self,
        id: &str,
        attempt: u32,
        now: u64,
    ) -> Result<JobRecord, JobError> {
        self.ensure_available()?;
        let now_i = timestamp_i64(now)?;
        let previous = attempt.checked_sub(1).ok_or(JobError::StaleAttempt)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| JobError::NotWritten)?;
        let result = (|| -> Result<JobRecord, JobError> {
            let changed = tx
                .execute(
                    "UPDATE main.jobs SET state = 0, attempt = ?1, updated_at = ?2, \
                     started_at = NULL, deadline_at = NULL, heartbeat_at = NULL, \
                     lease_expires_at = NULL, cancel_requested = 0 \
                     WHERE id = ?3 AND state = 1 AND attempt = ?4",
                    params![previous as i64, now_i, id, attempt as i64],
                )
                .map_err(|_| JobError::NotWritten)?;
            if changed != 1 {
                return Err(JobError::StaleAttempt);
            }
            read_job(&tx, id)
        })();
        match result {
            Ok(value) => commit_tx(tx, &mut self.uncertain, value),
            Err(error) => rollback_tx(tx, &mut self.uncertain, error),
        }
    }

    #[cfg(test)]
    pub(crate) fn connection(&self) -> &Connection {
        &self.connection
    }

    fn ensure_available(&self) -> Result<(), JobError> {
        if self.uncertain {
            Err(JobError::Unavailable)
        } else {
            Ok(())
        }
    }
}

fn commit_tx<T>(tx: Transaction<'_>, uncertain: &mut bool, value: T) -> Result<T, JobError> {
    match tx.commit() {
        Ok(()) => Ok(value),
        Err(_) => {
            *uncertain = true;
            Err(JobError::UnknownCommit)
        }
    }
}

fn rollback_tx<T>(
    tx: Transaction<'_>,
    uncertain: &mut bool,
    error: JobError,
) -> Result<T, JobError> {
    match tx.rollback() {
        Ok(()) => Err(error),
        Err(_) => {
            *uncertain = true;
            Err(JobError::UnknownCommit)
        }
    }
}

fn read_job(connection: &Connection, id: &str) -> Result<JobRecord, JobError> {
    connection
        .query_row(
            &format!("SELECT {COLUMNS} FROM main.jobs WHERE id = ?1"),
            [id],
            decode_job,
        )
        .map_err(|_| JobError::WrongFormat)
}

fn timestamp_i64(now: u64) -> Result<i64, JobError> {
    i64::try_from(now).map_err(|_| JobError::InvalidClock)
}

pub(crate) fn check_schema(connection: &Connection) -> Result<(), JobError> {
    let count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM main.sqlite_schema WHERE sql IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .map_err(|_| JobError::WrongFormat)?;
    if count != 3 {
        return Err(JobError::WrongFormat);
    }
    for expected in [CREATE_JOBS, CREATE_META, CREATE_INDEX] {
        let found: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM main.sqlite_schema WHERE sql = ?1",
                [expected],
                |row| row.get(0),
            )
            .map_err(|_| JobError::WrongFormat)?;
        if found != 1 {
            return Err(JobError::WrongFormat);
        }
    }
    let next: Option<i64> = connection
        .query_row(
            "SELECT value FROM main.job_meta WHERE key = 'next_seq'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| JobError::WrongFormat)?;
    if !matches!(next, Some(value) if value >= 1) {
        return Err(JobError::WrongFormat);
    }
    Ok(())
}

fn check_sidecars(profile: &Path, mode: Mode) -> Result<(), JobError> {
    for suffix in ["-journal", "-wal", "-shm"] {
        match fs::symlink_metadata(profile.join(format!("{DB_NAME}{suffix}"))) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Ok(meta) if mode == Mode::OpenExisting && suffix == "-journal" && meta.is_file() => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
                        return Err(JobError::Unavailable);
                    }
                }
            }
            _ => return Err(JobError::Unavailable),
        }
    }
    Ok(())
}

pub(crate) fn decode_job(row: &Row<'_>) -> rusqlite::Result<JobRecord> {
    let invalid = || rusqlite::Error::InvalidQuery;
    let text = |index: usize, max: usize| -> rusqlite::Result<String> {
        match row.get_ref(index)? {
            ValueRef::Text(bytes) if !bytes.is_empty() && bytes.len() <= max => {
                let value = std::str::from_utf8(bytes).map_err(|_| invalid())?;
                if value.chars().any(char::is_control) {
                    return Err(invalid());
                }
                Ok(value.to_owned())
            }
            _ => Err(invalid()),
        }
    };
    let optional_text = |index: usize, max: usize| -> rusqlite::Result<Option<String>> {
        match row.get_ref(index)? {
            ValueRef::Null => Ok(None),
            ValueRef::Text(bytes) if bytes.len() <= max => {
                let value = std::str::from_utf8(bytes).map_err(|_| invalid())?;
                if value.chars().any(char::is_control) {
                    return Err(invalid());
                }
                Ok(Some(value.to_owned()))
            }
            _ => Err(invalid()),
        }
    };
    let integer = |index: usize| -> rusqlite::Result<i64> { row.get(index) };
    let timestamp = |index: usize| -> rusqlite::Result<u64> {
        let value = row.get::<_, i64>(index)?;
        u64::try_from(value).map_err(|_| invalid())
    };
    let optional_timestamp = |index: usize| -> rusqlite::Result<Option<u64>> {
        match row.get_ref(index)? {
            ValueRef::Null => Ok(None),
            ValueRef::Integer(value) => u64::try_from(value).map(Some).map_err(|_| invalid()),
            _ => Err(invalid()),
        }
    };
    let flag = |index: usize| -> rusqlite::Result<bool> {
        match row.get::<_, i64>(index)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(invalid()),
        }
    };

    let id = text(0, MAX_ID_BYTES)?;
    let seq = u64::try_from(integer(1)?).map_err(|_| invalid())?;
    if seq == 0 || id != format!("job-{seq}") {
        return Err(invalid());
    }
    let idempotency_key = text(2, MAX_IDEMPOTENCY_KEY_BYTES)?;
    let kind = text(3, MAX_KIND_BYTES)?;
    let payload = match row.get_ref(4)? {
        ValueRef::Blob(bytes) if bytes.len() <= MAX_PAYLOAD_BYTES => bytes.to_vec(),
        _ => return Err(invalid()),
    };
    let effect = EffectClass::from_code(integer(5)?).ok_or_else(invalid)?;
    let state = JobState::from_code(integer(6)?).ok_or_else(invalid)?;
    let attempt = u32::try_from(integer(7)?).map_err(|_| invalid())?;
    let max_attempts = u32::try_from(integer(8)?).map_err(|_| invalid())?;
    if !(1..=MAX_ATTEMPTS).contains(&max_attempts) || attempt > max_attempts {
        return Err(invalid());
    }
    let timeout_ms = u64::try_from(integer(9)?).map_err(|_| invalid())?;
    if !(1..=MAX_TIMEOUT_MS).contains(&timeout_ms) {
        return Err(invalid());
    }
    let created_at = timestamp(10)?;
    let updated_at = timestamp(11)?;
    let started_at = optional_timestamp(12)?;
    let finished_at = optional_timestamp(13)?;
    let deadline_at = optional_timestamp(14)?;
    let heartbeat_at = optional_timestamp(15)?;
    let lease_expires_at = optional_timestamp(16)?;
    let cancel_requested = flag(17)?;
    let outcome_code = optional_text(18, MAX_OUTCOME_CODE_BYTES)?;
    if outcome_code
        .as_deref()
        .is_some_and(|code| !valid_outcome_code(code))
    {
        return Err(invalid());
    }
    let outcome_detail = optional_text(19, MAX_DETAIL_BYTES)?;
    let reconciled = flag(20)?;

    match state {
        JobState::Queued => {
            if started_at.is_some()
                || finished_at.is_some()
                || deadline_at.is_some()
                || heartbeat_at.is_some()
                || lease_expires_at.is_some()
                || cancel_requested
                || outcome_code.is_some()
                || outcome_detail.is_some()
                || reconciled
            {
                return Err(invalid());
            }
        }
        JobState::Running => {
            if started_at.is_none()
                || finished_at.is_some()
                || deadline_at.is_none()
                || heartbeat_at.is_none()
                || lease_expires_at.is_none()
                || outcome_code.is_some()
                || outcome_detail.is_some()
                || reconciled
            {
                return Err(invalid());
            }
        }
        JobState::Succeeded
        | JobState::Failed
        | JobState::Cancelled
        | JobState::TimedOut
        | JobState::Interrupted => {
            if finished_at.is_none() || outcome_code.is_none() || outcome_detail.is_none() {
                return Err(invalid());
            }
            if reconciled && !matches!(state, JobState::Succeeded | JobState::Failed) {
                return Err(invalid());
            }
        }
    }

    Ok(JobRecord {
        id,
        seq,
        idempotency_key,
        kind,
        payload,
        effect,
        state,
        attempt,
        max_attempts,
        timeout_ms,
        created_at,
        updated_at,
        started_at,
        finished_at,
        deadline_at,
        heartbeat_at,
        lease_expires_at,
        cancel_requested,
        outcome_code,
        outcome_detail,
        reconciled,
    })
}

#[cfg(test)]
mod tests;
