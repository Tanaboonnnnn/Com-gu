//! Bounded read-only Activity wire types and reply codec.
//!
//! This module is self-contained (serde/serde_json only) so the desktop
//! clients can include the exact same wire contract and decoder.

use serde::{Deserialize, Serialize};

pub const ACTIVITY_REPLY_LIMIT: usize = 256 * 1024;
pub const ACTIVITY_PAGE_LIMIT: usize = 100;
pub const ACTIVITY_PREVIEW_BYTES: usize = 160;
pub const ACTIVITY_COMMAND_LIMIT: usize = 32 * 1024;
pub const ACTIVITY_OUTPUT_LIMIT: usize = 4096;
pub const MAX_ERROR_BYTES: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityJobSummary {
    pub id: String,
    pub kind: String,
    pub state: String,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome_code: Option<String>,
    pub preview: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityListData {
    pub running: Vec<ActivityJobSummary>,
    pub history: Vec<ActivityJobSummary>,
    pub limit: usize,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityOutputSource {
    LivePty,
    RecordedSummary,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ActivityExecution {
    pub command: String,
    pub cwd: Option<String>,
    pub combined_output: Option<String>,
    pub output_source: ActivityOutputSource,
    pub exit_code: Option<i32>,
    pub output_truncated: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityCaptureReason {
    CredentialUnavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityJobDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_withheld_reason: Option<ActivityCaptureReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<ActivityExecution>,
    pub id: String,
    pub kind: String,
    pub state: String,
    pub command: String,
    #[serde(default)]
    pub command_truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome_code: Option<String>,
    pub output: String,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityError {
    Denied,
    NotFound,
    Unavailable,
    Invalid,
}

impl ActivityError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Denied => "Control request denied",
            Self::NotFound => "job not found",
            Self::Unavailable => "activity unavailable",
            Self::Invalid => "invalid request",
        }
    }

    pub fn from_message(message: &str) -> Option<Self> {
        match message {
            "Control request denied" => Some(Self::Denied),
            "job not found" => Some(Self::NotFound),
            "activity unavailable" => Some(Self::Unavailable),
            "invalid request" => Some(Self::Invalid),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityDecodeError {
    TooLarge,
    Truncated,
    TrailingData,
    InvalidReply,
    Refused(ActivityError),
}

#[derive(Serialize)]
struct OkEnvelope<'a, T: Serialize> {
    ok: bool,
    data: &'a T,
}

#[derive(Serialize)]
struct ErrorEnvelope<'a> {
    ok: bool,
    error: &'a str,
}

#[derive(Deserialize)]
struct RawEnvelope {
    ok: bool,
    #[serde(default)]
    data: Option<serde_json::Value>,
    #[serde(default)]
    error: Option<String>,
}

enum Envelope {
    Data(serde_json::Value),
    Refused(ActivityError),
}

pub fn encode_list_reply(data: &ActivityListData) -> Vec<u8> {
    encode_ok(data)
}

pub fn encode_detail_reply(data: &ActivityJobDetail) -> Vec<u8> {
    encode_ok(data)
}

pub fn encode_error_reply(error: ActivityError) -> Vec<u8> {
    let envelope = ErrorEnvelope {
        ok: false,
        error: error.message(),
    };
    let mut bytes = serde_json::to_vec(&envelope)
        .unwrap_or_else(|_| b"{\"ok\":false,\"error\":\"activity unavailable\"}".to_vec());
    bytes.push(b'\n');
    bytes
}

fn encode_ok<T: Serialize>(data: &T) -> Vec<u8> {
    let envelope = OkEnvelope { ok: true, data };
    let Ok(mut bytes) = serde_json::to_vec(&envelope) else {
        return encode_error_reply(ActivityError::Unavailable);
    };
    bytes.push(b'\n');
    if bytes.len() > ACTIVITY_REPLY_LIMIT {
        return encode_error_reply(ActivityError::Unavailable);
    }
    bytes
}

pub fn decode_list_reply(reply: &[u8]) -> Result<ActivityListData, ActivityDecodeError> {
    match decode_envelope(reply)? {
        Envelope::Data(value) => {
            let data: ActivityListData =
                serde_json::from_value(value).map_err(|_| ActivityDecodeError::InvalidReply)?;
            if data.limit == 0
                || data.limit > ACTIVITY_PAGE_LIMIT
                || data.running.len() + data.history.len() > ACTIVITY_PAGE_LIMIT
                || !data.running.iter().chain(&data.history).all(valid_summary)
            {
                return Err(ActivityDecodeError::InvalidReply);
            }
            Ok(data)
        }
        Envelope::Refused(error) => Err(ActivityDecodeError::Refused(error)),
    }
}

pub fn decode_detail_reply(reply: &[u8]) -> Result<ActivityJobDetail, ActivityDecodeError> {
    match decode_envelope(reply)? {
        Envelope::Data(value) => {
            let data: ActivityJobDetail =
                serde_json::from_value(value).map_err(|_| ActivityDecodeError::InvalidReply)?;
            if !valid_job_id(&data.id)
                || data.kind.is_empty()
                || data.kind.len() > 128
                || !valid_state(&data.state)
                || data.execution.as_ref().is_some_and(|e| {
                    e.command.len() > ACTIVITY_COMMAND_LIMIT
                        || e.cwd
                            .as_ref()
                            .is_some_and(|c| c.len() > ACTIVITY_COMMAND_LIMIT)
                        || e.combined_output
                            .as_ref()
                            .is_some_and(|o| o.len() > ACTIVITY_OUTPUT_LIMIT)
                        || (e.output_source == ActivityOutputSource::Unavailable
                            && e.combined_output.is_some())
                })
                || data.command.len() > ACTIVITY_COMMAND_LIMIT
                || data.output.len() > ACTIVITY_OUTPUT_LIMIT
                || data
                    .outcome_code
                    .as_deref()
                    .is_some_and(|code| code.is_empty() || code.len() > 64)
            {
                return Err(ActivityDecodeError::InvalidReply);
            }
            Ok(data)
        }
        Envelope::Refused(error) => Err(ActivityDecodeError::Refused(error)),
    }
}

fn decode_envelope(reply: &[u8]) -> Result<Envelope, ActivityDecodeError> {
    if reply.len() > ACTIVITY_REPLY_LIMIT {
        return Err(ActivityDecodeError::TooLarge);
    }
    let newline = reply
        .iter()
        .position(|byte| *byte == b'\n')
        .ok_or(ActivityDecodeError::Truncated)?;
    if newline + 1 != reply.len() {
        return Err(ActivityDecodeError::TrailingData);
    }
    let parsed: RawEnvelope =
        serde_json::from_slice(&reply[..newline]).map_err(|_| ActivityDecodeError::InvalidReply)?;
    if parsed.ok {
        if parsed.error.is_some() {
            return Err(ActivityDecodeError::InvalidReply);
        }
        let data = parsed.data.ok_or(ActivityDecodeError::InvalidReply)?;
        Ok(Envelope::Data(data))
    } else {
        if parsed.data.is_some() {
            return Err(ActivityDecodeError::InvalidReply);
        }
        let message = parsed.error.ok_or(ActivityDecodeError::InvalidReply)?;
        if message.len() > MAX_ERROR_BYTES {
            return Err(ActivityDecodeError::InvalidReply);
        }
        let error =
            ActivityError::from_message(&message).ok_or(ActivityDecodeError::InvalidReply)?;
        Ok(Envelope::Refused(error))
    }
}

fn valid_summary(summary: &ActivityJobSummary) -> bool {
    valid_job_id(&summary.id)
        && !summary.kind.is_empty()
        && summary.kind.len() <= 128
        && valid_state(&summary.state)
        && summary.preview.len() <= ACTIVITY_PREVIEW_BYTES * 4
        && summary
            .outcome_code
            .as_deref()
            .is_none_or(|code| !code.is_empty() && code.len() <= 64)
}

pub fn valid_job_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn valid_state(state: &str) -> bool {
    matches!(
        state,
        "queued" | "running" | "succeeded" | "failed" | "cancelled" | "timed_out" | "interrupted"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(id: &str, state: &str) -> ActivityJobSummary {
        ActivityJobSummary {
            id: id.to_owned(),
            kind: "exec".to_owned(),
            state: state.to_owned(),
            created_at: 1_000,
            started_at: Some(1_100),
            finished_at: None,
            outcome_code: None,
            preview: "echo hello".to_owned(),
        }
    }

    fn list() -> ActivityListData {
        ActivityListData {
            running: vec![summary("job-2", "running")],
            history: vec![summary("job-1", "succeeded")],
            limit: ACTIVITY_PAGE_LIMIT,
            truncated: false,
        }
    }

    fn detail() -> ActivityJobDetail {
        ActivityJobDetail {
            capture_withheld_reason: None,
            execution: None,
            id: "job-1".to_owned(),
            kind: "exec".to_owned(),
            state: "succeeded".to_owned(),
            command: "echo hello".to_owned(),
            command_truncated: false,
            outcome_code: Some("succeeded".to_owned()),
            output: "hello".to_owned(),
            created_at: 1_000,
            started_at: Some(1_100),
            finished_at: Some(1_200),
        }
    }

    #[test]
    fn list_and_detail_round_trip_through_the_bounded_envelope() {
        let encoded = encode_list_reply(&list());
        assert!(encoded.ends_with(b"\n"));
        assert_eq!(decode_list_reply(&encoded), Ok(list()));
        let encoded = encode_detail_reply(&detail());
        assert_eq!(decode_detail_reply(&encoded), Ok(detail()));
    }

    #[test]
    fn refusals_are_fixed_messages_and_unknown_errors_are_invalid() {
        for error in [
            ActivityError::Denied,
            ActivityError::NotFound,
            ActivityError::Unavailable,
            ActivityError::Invalid,
        ] {
            let encoded = encode_error_reply(error);
            assert_eq!(
                decode_list_reply(&encoded),
                Err(ActivityDecodeError::Refused(error))
            );
            assert_eq!(
                decode_detail_reply(&encoded),
                Err(ActivityDecodeError::Refused(error))
            );
        }
        let unknown = b"{\"ok\":false,\"error\":\"some other reply\"}\n";
        assert_eq!(
            decode_list_reply(unknown),
            Err(ActivityDecodeError::InvalidReply)
        );
    }

    #[test]
    fn malformed_truncated_trailing_and_oversized_replies_are_refused() {
        let encoded = encode_list_reply(&list());
        assert_eq!(
            decode_list_reply(&encoded[..encoded.len() - 1]),
            Err(ActivityDecodeError::Truncated)
        );
        let mut trailing = encoded.clone();
        trailing.extend_from_slice(b"x");
        assert_eq!(
            decode_list_reply(&trailing),
            Err(ActivityDecodeError::TrailingData)
        );
        assert_eq!(
            decode_list_reply(&vec![b' '; ACTIVITY_REPLY_LIMIT + 1]),
            Err(ActivityDecodeError::TooLarge)
        );
        assert_eq!(
            decode_list_reply(b"{\"ok\":true,\"data\":{\"running\":[],\"history\":[],\"limit\":0,\"truncated\":false}}\n"),
            Err(ActivityDecodeError::InvalidReply)
        );
        assert_eq!(
            decode_detail_reply(b"{\"ok\":true,\"data\":{\"id\":\"bad id\",\"kind\":\"exec\",\"state\":\"running\",\"command\":\"x\",\"output\":\"\",\"created_at\":1}}\n"),
            Err(ActivityDecodeError::InvalidReply)
        );
    }

    #[test]
    fn job_ids_are_bounded_safe_tokens() {
        for good in ["job-1", "job-123", "job_a.b"] {
            assert!(valid_job_id(good), "{good}");
        }
        for bad in ["", "job 1", "job/1", "job\n1", &"a".repeat(65)] {
            assert!(!valid_job_id(bad), "{bad:?}");
        }
    }
}
