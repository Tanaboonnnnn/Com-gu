#![forbid(unsafe_code)]
//! Read-only Activity feed over the authenticated local control channel.
//!
//! Maps the durable job store's read-only activity reader onto the bounded
//! `activity.list` / `activity.detail` wire replies. It never mutates the job
//! store and never exposes a path or secret.

use std::path::Path;

use comgu_jobs::JobRecord;
use comgu_jobs::activity::{ACTIVITY_PAGE_LIMIT, ActivityList, ActivityReader, ActivitySummary};
use comgu_local_control::activity::{
    ACTIVITY_COMMAND_LIMIT, ActivityError, ActivityJobDetail, ActivityJobSummary, ActivityListData,
};
use comgu_local_control::{Method, Reply, Request};

pub fn handle(profile: &Path, request: &Request) -> Reply {
    match request.method {
        Method::ActivityList => match list(profile, ACTIVITY_PAGE_LIMIT) {
            Ok(data) => Reply::ActivityList(data),
            Err(error) => Reply::ActivityError(error),
        },
        Method::ActivityDetail => {
            let Some(id) = request.job_id.as_deref() else {
                return Reply::ActivityError(ActivityError::Invalid);
            };
            match detail(profile, id) {
                Ok(detail) => Reply::ActivityDetail(detail),
                Err(error) => Reply::ActivityError(error),
            }
        }
        _ => Reply::ActivityError(ActivityError::Denied),
    }
}

pub fn list(profile: &Path, limit: usize) -> Result<ActivityListData, ActivityError> {
    let limit = limit.clamp(1, ACTIVITY_PAGE_LIMIT);
    let reader = ActivityReader::open(profile).map_err(|_| ActivityError::Unavailable)?;
    let Some(reader) = reader else {
        return Ok(ActivityListData {
            running: Vec::new(),
            history: Vec::new(),
            limit,
            truncated: false,
        });
    };
    let list = reader.list(limit).map_err(|_| ActivityError::Unavailable)?;
    Ok(map_list(list))
}

pub fn detail(profile: &Path, id: &str) -> Result<ActivityJobDetail, ActivityError> {
    let reader = ActivityReader::open(profile).map_err(|_| ActivityError::Unavailable)?;
    let Some(reader) = reader else {
        return Err(ActivityError::NotFound);
    };
    let job = reader.detail(id).map_err(|_| ActivityError::Unavailable)?;
    let Some(job) = job else {
        return Err(ActivityError::NotFound);
    };
    Ok(map_detail(&job))
}

fn map_list(list: ActivityList) -> ActivityListData {
    ActivityListData {
        running: list.running.into_iter().map(map_summary).collect(),
        history: list.history.into_iter().map(map_summary).collect(),
        limit: list.limit,
        truncated: list.truncated,
    }
}

fn map_summary(summary: ActivitySummary) -> ActivityJobSummary {
    ActivityJobSummary {
        id: summary.id,
        kind: summary.kind,
        state: summary.state.as_str().to_owned(),
        created_at: summary.created_at,
        started_at: summary.started_at,
        finished_at: summary.finished_at,
        outcome_code: summary.outcome_code,
        preview: summary.preview,
    }
}

fn map_detail(job: &JobRecord) -> ActivityJobDetail {
    let (command, command_truncated) = command_text(&job.payload);
    ActivityJobDetail {
        id: job.id.clone(),
        kind: job.kind.clone(),
        state: job.state.as_str().to_owned(),
        command,
        command_truncated,
        outcome_code: job.outcome_code.clone(),
        output: job.outcome_detail.clone().unwrap_or_default(),
        created_at: job.created_at,
        started_at: job.started_at,
        finished_at: job.finished_at,
    }
}

fn command_text(payload: &[u8]) -> (String, bool) {
    let text = String::from_utf8_lossy(payload);
    if text.len() <= ACTIVITY_COMMAND_LIMIT {
        return (text.into_owned(), false);
    }
    let mut end = ACTIVITY_COMMAND_LIMIT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), true)
}
