#![forbid(unsafe_code)]
//! Read-only Activity feed over the authenticated local control channel.
//!
//! Maps the durable job store's read-only activity reader onto the bounded
//! `activity.list` / `activity.detail` wire replies. It never mutates the job
//! store and never exposes a path or secret.

use std::path::Path;

use comgu_jobs::JobRecord;
use comgu_jobs::activity::{ACTIVITY_PAGE_LIMIT, ActivityList, ActivityReader, ActivitySummary};
use comgu_jobs::presentation::{ActivityFilter, REDACTED};
use comgu_local_control::activity::{
    ACTIVITY_COMMAND_LIMIT, ActivityError, ActivityJobDetail, ActivityJobSummary, ActivityListData,
};
use comgu_local_control::activity::{ActivityExecution, ActivityOutputSource};
use comgu_local_control::{Method, Reply, Request};

pub fn handle(profile: &Path, request: &Request) -> Reply {
    handle_with_outputs(profile, request, None)
}

pub fn handle_with_outputs(
    profile: &Path,
    request: &Request,
    outputs: Option<&comgu_jobs::activity::OutputRegistry>,
) -> Reply {
    let filter = outputs.map(|r| r.filter()).unwrap_or_default();
    match request.method {
        Method::ActivityList => match list(profile, ACTIVITY_PAGE_LIMIT) {
            Ok(mut data) => {
                for row in data.running.iter_mut().chain(&mut data.history) {
                    row.preview = filter.display(&row.preview).into_owned();
                }
                Reply::ActivityList(data)
            }
            Err(error) => Reply::ActivityError(error),
        },
        Method::ActivityDetail => {
            let Some(id) = request.job_id.as_deref() else {
                return Reply::ActivityError(ActivityError::Invalid);
            };
            match filtered_detail(profile, id, &filter) {
                Ok(mut detail) => {
                    // Durable lookup above established the profile and job ID. Never
                    // load PTY state for old, malformed, foreign or settled rows.
                    if matches!(detail.state.as_str(), "running" | "queued")
                        && let Some(execution) = detail.execution.as_mut()
                        && let Some((txt, truncated)) = outputs.and_then(|r| r.snapshot(id))
                        && txt.len() <= comgu_local_control::activity::ACTIVITY_OUTPUT_LIMIT
                    {
                        execution.combined_output = Some(
                            if execution.command == REDACTED
                                || execution.cwd.as_deref() == Some(REDACTED)
                            {
                                REDACTED.into()
                            } else {
                                filter.display(&txt).into_owned()
                            },
                        );
                        execution.output_source = ActivityOutputSource::LivePty;
                        execution.output_truncated = Some(truncated);
                    }
                    Reply::ActivityDetail(detail)
                }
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
    filtered_detail(profile, id, &ActivityFilter::default())
}

fn filtered_detail(
    profile: &Path,
    id: &str,
    filter: &ActivityFilter,
) -> Result<ActivityJobDetail, ActivityError> {
    let reader = ActivityReader::open(profile).map_err(|_| ActivityError::Unavailable)?;
    let Some(reader) = reader else {
        return Err(ActivityError::NotFound);
    };
    let job = reader.detail(id).map_err(|_| ActivityError::Unavailable)?;
    let Some(job) = job else {
        return Err(ActivityError::NotFound);
    };
    Ok(map_detail(&job, filter))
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

fn map_detail(job: &JobRecord, filter: &ActivityFilter) -> ActivityJobDetail {
    let is_exec = matches!(job.kind.as_str(), "exec_command" | "scoped_exec_command");
    let mut capture_withheld = filter.capture_unavailable();
    let mut truncated = false;
    let execution = is_exec
        .then(|| {
            let payload: serde_json::Value = serde_json::from_slice(&job.payload).ok()?;
            capture_withheld |=
                payload.get("capture_withheld").and_then(|v| v.as_bool()) == Some(true);
            let raw = payload.get("command")?.as_str()?;
            let (shown, limited) = command_text(filter.display(raw).as_bytes());
            truncated =
                limited || (job.kind == "scoped_exec_command" && raw.chars().count() >= 1024);
            let command = if truncated || capture_withheld {
                REDACTED.to_owned()
            } else {
                shown
            };
            let cwd = payload.get("cwd").and_then(|v| v.as_str()).map(|v| {
                if capture_withheld {
                    REDACTED.to_owned()
                } else {
                    command_text(filter.display(v).as_bytes()).0
                }
            });
            let receipt = job
                .outcome_detail
                .as_deref()
                .and_then(|s| s.strip_prefix("exit code: "))
                .and_then(|s| s.split_once("; output:"));
            let (exit_code, combined_output) = match receipt {
                Some((status, body)) => {
                    let output = body.strip_prefix(' ').unwrap_or(body);
                    let safe =
                        if command == REDACTED || truncated || cwd.as_deref() == Some(REDACTED) {
                            REDACTED.to_owned()
                        } else if output.contains("bytes omitted") {
                            "[bytes omitted; retained fragments withheld]".to_owned()
                        } else {
                            filter.display(output).into_owned()
                        };
                    (status.parse::<i32>().ok(), Some(safe))
                }
                None => (None, None),
            };
            let output_source = if combined_output.is_some() {
                ActivityOutputSource::RecordedSummary
            } else {
                ActivityOutputSource::Unavailable
            };
            let output_truncated = combined_output
                .as_deref()
                .and_then(|s| s.contains("bytes omitted").then_some(true));
            Some(ActivityExecution {
                command,
                cwd,
                exit_code,
                output_truncated,
                output_source,
                combined_output,
            })
        })
        .flatten();
    let (command, command_truncated) = if is_exec {
        (
            execution
                .as_ref()
                .map(|e| e.command.clone())
                .unwrap_or_default(),
            truncated,
        )
    } else if job.kind == "exec" {
        command_text(
            filter
                .display(&String::from_utf8_lossy(&job.payload))
                .as_bytes(),
        )
    } else {
        (String::new(), false)
    };
    let output = if let Some(e) = &execution
        && let Some(text) = &e.combined_output
    {
        if let Some(receipt) = job
            .outcome_detail
            .as_deref()
            .and_then(|s| s.split_once("; output:"))
        {
            let prefix = receipt.0;
            if matches!(prefix, "exit code: unknown" | "exit code: running")
                || e.exit_code.is_some()
            {
                format!("{prefix}; output: {text}").trim_end().to_owned()
            } else {
                String::new()
            }
        } else {
            String::new()
        }
    } else if command == REDACTED {
        String::from(REDACTED)
    } else if (is_exec && execution.is_none()) || (!is_exec && job.kind != "exec") {
        String::new()
    } else {
        job.outcome_detail
            .as_deref()
            .map(|v| filter.display(v).into_owned())
            .unwrap_or_default()
    };
    ActivityJobDetail {
        capture_withheld_reason: capture_withheld
            .then_some(comgu_local_control::activity::ActivityCaptureReason::CredentialUnavailable),
        execution,
        id: job.id.clone(),
        kind: job.kind.clone(),
        state: job.state.as_str().to_owned(),
        command,
        command_truncated,
        outcome_code: job.outcome_code.clone(),
        output,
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
