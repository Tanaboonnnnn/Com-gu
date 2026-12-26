//! Read-only activity feed over the durable job store.
//!
//! Opens `v5-jobs.sqlite3` read-only with the same private-profile and format
//! checks as the writable store. It never creates, recovers or mutates the
//! store, and every query is bounded and index-backed.

use std::fs;
use std::path::Path;
use std::time::Duration;

use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Row, limits::Limit, params, types::ValueRef,
};

use crate::model::{
    JobError, JobRecord, JobState, MAX_ID_BYTES, MAX_KIND_BYTES, MAX_OUTCOME_CODE_BYTES, valid_id,
    valid_outcome_code,
};
use crate::store::{APP_ID, COLUMNS, DB_NAME, FORMAT, SQLITE_ROW_BYTES, check_schema, decode_job};

pub const ACTIVITY_PAGE_LIMIT: usize = 100;
pub const ACTIVITY_PREVIEW_BYTES: usize = 160;

/// One process's display-safe, non-draining PTY projection. The registry is
/// runtime-local and weak: reading Activity cannot prolong a session, read
/// stdin, replay output, or cross profiles. It never touches the MCP cursor.
pub trait OutputObserver: Send + Sync {
    fn snapshot(&self) -> Option<(String, bool)>;
}

type WeakObserver = std::sync::Weak<dyn OutputObserver>;
#[derive(Clone, Default)]
pub struct OutputRegistry(
    std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, WeakObserver>>>,
    pub(crate) crate::presentation::ActivityFilter,
);

impl OutputRegistry {
    pub fn with_filter(mut self, filter: crate::presentation::ActivityFilter) -> Self {
        self.1 = filter;
        self
    }

    pub fn filter(&self) -> crate::presentation::ActivityFilter {
        self.1.clone()
    }
    pub fn attach(&self, id: &str, observer: &std::sync::Arc<dyn OutputObserver>) {
        if let Ok(mut rows) = self.0.lock() {
            rows.retain(|_, entry| entry.strong_count() != 0);
            if rows.len() < 256 && valid_id(id) {
                rows.insert(id.to_owned(), std::sync::Arc::downgrade(observer));
            }
        }
    }
    pub fn snapshot(&self, id: &str) -> Option<(String, bool)> {
        let observer = self.0.try_lock().ok()?.get(id)?.upgrade()?;
        observer.snapshot()
    }
}

const TERMINAL_STATES: [JobState; 5] = [
    JobState::Succeeded,
    JobState::Failed,
    JobState::Cancelled,
    JobState::TimedOut,
    JobState::Interrupted,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivitySummary {
    pub id: String,
    pub seq: u64,
    pub kind: String,
    pub state: JobState,
    pub created_at: u64,
    pub started_at: Option<u64>,
    pub finished_at: Option<u64>,
    pub outcome_code: Option<String>,
    pub preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityList {
    pub running: Vec<ActivitySummary>,
    pub history: Vec<ActivitySummary>,
    pub limit: usize,
    pub truncated: bool,
}

/// A read-only view of one existing job store. The connection is opened with
/// `SQLITE_OPEN_READ_ONLY` and exposes only bounded reads.
pub struct ActivityReader {
    connection: Connection,
}

impl ActivityReader {
    /// Open the existing job store read-only. Returns `Ok(None)` when the
    /// store file does not exist yet (no job has been submitted).
    pub fn open(approved_profile: &Path) -> Result<Option<Self>, JobError> {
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
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
            if directory.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(JobError::Unavailable);
            }
        }
        for suffix in ["-wal", "-shm"] {
            match fs::symlink_metadata(approved_profile.join(format!("{DB_NAME}{suffix}"))) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(JobError::Unavailable),
            }
        }
        let path = approved_profile.join(DB_NAME);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(JobError::Unavailable),
        };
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
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(JobError::Unavailable);
            }
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE;
        let connection =
            Connection::open_with_flags(&path, flags).map_err(|_| JobError::Unavailable)?;
        connection
            .set_limit(Limit::SQLITE_LIMIT_LENGTH, SQLITE_ROW_BYTES)
            .map_err(|_| JobError::Unavailable)?;
        connection
            .busy_timeout(Duration::from_millis(500))
            .map_err(|_| JobError::Unavailable)?;
        connection
            .pragma_update(None, "trusted_schema", false)
            .map_err(|_| JobError::Unavailable)?;
        let app: i64 = connection
            .pragma_query_value(None, "application_id", |row| row.get(0))
            .map_err(|_| JobError::WrongFormat)?;
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(|_| JobError::WrongFormat)?;
        if app != APP_ID || version != FORMAT {
            return Err(JobError::WrongFormat);
        }
        let journal: String = connection
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .map_err(|_| JobError::Unavailable)?;
        if !journal.eq_ignore_ascii_case("delete") {
            return Err(JobError::WrongFormat);
        }
        check_schema(&connection)?;
        Ok(Some(Self { connection }))
    }

    /// Bounded activity page: active jobs first (RUNNING then QUEUED, newest
    /// first), then finished history newest-finished first.
    pub fn list(&self, limit: usize) -> Result<ActivityList, JobError> {
        let limit = limit.clamp(1, ACTIVITY_PAGE_LIMIT);
        let fetch = limit + 1;
        let mut running = self.summaries_for_state(JobState::Running, fetch)?;
        if running.len() < fetch {
            let queued = self.summaries_for_state(JobState::Queued, fetch - running.len())?;
            running.extend(queued);
        }
        let mut history = Vec::new();
        for state in TERMINAL_STATES {
            let mut rows = self.summaries_for_state(state, fetch)?;
            history.append(&mut rows);
        }
        history.sort_by(|left, right| {
            right
                .finished_at
                .cmp(&left.finished_at)
                .then_with(|| right.seq.cmp(&left.seq))
        });
        history.truncate(fetch);
        let running_taken = running.len().min(limit);
        let history_taken = history.len().min(limit - running_taken);
        let truncated = running.len() > running_taken || history.len() > history_taken;
        running.truncate(running_taken);
        history.truncate(history_taken);
        Ok(ActivityList {
            running,
            history,
            limit,
            truncated,
        })
    }

    /// One job by id, including its full bounded payload and outcome detail.
    pub fn detail(&self, id: &str) -> Result<Option<JobRecord>, JobError> {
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

    fn summaries_for_state(
        &self,
        state: JobState,
        limit: usize,
    ) -> Result<Vec<ActivitySummary>, JobError> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT id, seq, kind, state, created_at, started_at, finished_at, outcome_code, \
                 substr(CASE WHEN kind IN ('exec_command','scoped_exec_command') THEN \
                    CASE WHEN json_valid(CAST(payload AS TEXT)) THEN \
                        CASE WHEN json_type(CAST(payload AS TEXT),'$.command')='text' THEN \
                            CAST(json_extract(CAST(payload AS TEXT),'$.command') AS BLOB) ELSE X'' END \
                    ELSE X'' END WHEN kind='exec' THEN payload ELSE X'' END, 1, ?1) FROM main.jobs WHERE state = ?2 \
                 ORDER BY created_at DESC, seq DESC LIMIT ?3",
            )
            .map_err(|_| JobError::WrongFormat)?;
        let mut cursor = statement
            .query(params![
                (ACTIVITY_PREVIEW_BYTES + 1) as i64,
                state.code(),
                limit as i64
            ])
            .map_err(|_| JobError::WrongFormat)?;
        let mut rows = Vec::new();
        while let Some(row) = cursor.next().map_err(|_| JobError::WrongFormat)? {
            rows.push(decode_summary(row)?);
        }
        Ok(rows)
    }
}

fn decode_summary(row: &Row<'_>) -> Result<ActivitySummary, JobError> {
    let invalid = || JobError::WrongFormat;
    let text = |index: usize, max: usize| -> Result<String, JobError> {
        match row.get_ref(index).map_err(|_| invalid())? {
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
    let optional_text = |index: usize, max: usize| -> Result<Option<String>, JobError> {
        match row.get_ref(index).map_err(|_| invalid())? {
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
    let timestamp = |index: usize| -> Result<u64, JobError> {
        let value = row.get::<_, i64>(index).map_err(|_| invalid())?;
        u64::try_from(value).map_err(|_| invalid())
    };
    let optional_timestamp = |index: usize| -> Result<Option<u64>, JobError> {
        match row.get_ref(index).map_err(|_| invalid())? {
            ValueRef::Null => Ok(None),
            ValueRef::Integer(value) => u64::try_from(value).map(Some).map_err(|_| invalid()),
            _ => Err(invalid()),
        }
    };

    let id = text(0, MAX_ID_BYTES)?;
    let seq = u64::try_from(row.get::<_, i64>(1).map_err(|_| invalid())?).map_err(|_| invalid())?;
    if seq == 0 || id != format!("job-{seq}") {
        return Err(invalid());
    }
    let kind = text(2, MAX_KIND_BYTES)?;
    let state =
        JobState::from_code(row.get::<_, i64>(3).map_err(|_| invalid())?).ok_or_else(invalid)?;
    let created_at = timestamp(4)?;
    let started_at = optional_timestamp(5)?;
    let finished_at = optional_timestamp(6)?;
    let outcome_code = optional_text(7, MAX_OUTCOME_CODE_BYTES)?;
    if outcome_code
        .as_deref()
        .is_some_and(|code| !valid_outcome_code(code))
    {
        return Err(invalid());
    }
    let preview = match row.get_ref(8).map_err(|_| invalid())? {
        ValueRef::Blob(bytes) if bytes.len() <= ACTIVITY_PREVIEW_BYTES + 1 => {
            if bytes.len() > ACTIVITY_PREVIEW_BYTES
                || bytes
                    .first()
                    .is_some_and(|b| matches!(b, b'{' | b'[') && !bytes.starts_with(b"[batch "))
            {
                String::new()
            } else {
                let text = String::from_utf8_lossy(bytes);
                preview_text(crate::presentation::display(&text).as_bytes())
            }
        }
        _ => return Err(invalid()),
    };
    match state {
        JobState::Queued => {
            if started_at.is_some() || finished_at.is_some() || outcome_code.is_some() {
                return Err(invalid());
            }
        }
        JobState::Running => {
            if started_at.is_none() || finished_at.is_some() || outcome_code.is_some() {
                return Err(invalid());
            }
        }
        _ => {
            if finished_at.is_none() || outcome_code.is_none() {
                return Err(invalid());
            }
        }
    }
    Ok(ActivitySummary {
        id,
        seq,
        kind,
        state,
        created_at,
        started_at,
        finished_at,
        outcome_code,
        preview,
    })
}

fn preview_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut preview = String::new();
    for character in text.chars() {
        let character = if character.is_control() {
            ' '
        } else {
            character
        };
        if preview.len() + character.len_utf8() > ACTIVITY_PREVIEW_BYTES {
            break;
        }
        preview.push(character);
    }
    preview.trim().to_owned()
}

#[cfg(test)]
mod tests;
