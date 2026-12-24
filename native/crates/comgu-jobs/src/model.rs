//! Durable job model: states, requests, outcomes, and bounds.
//!
//! This is the general Core job runtime, separate from app Durable Run
//! projections, terminal handles and Gemini job receipts.

use std::fmt;

pub const MAX_ID_BYTES: usize = 64;
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = 512;
pub const MAX_KIND_BYTES: usize = 128;
pub const MAX_PAYLOAD_BYTES: usize = 64 * 1024;
pub const MAX_DETAIL_BYTES: usize = 4096;
pub const MAX_OUTCOME_CODE_BYTES: usize = 64;
pub const MAX_TIMEOUT_MS: u64 = 24 * 60 * 60 * 1000;
pub const MAX_ATTEMPTS: u32 = 8;
pub const MAX_JOBS: usize = 100_000;
pub const MAX_LIST: usize = 1000;
pub const MAX_CONCURRENT: usize = 64;
pub const MAX_LEASE_MS: u64 = 3_600_000;
pub const MAX_POLL_MS: u64 = 60_000;
pub const MAX_SHUTDOWN_GRACE_MS: u64 = 60_000;

pub const OUTCOME_SUCCEEDED: &str = "succeeded";
pub const OUTCOME_FAILED: &str = "failed";
pub const OUTCOME_CANCELLED: &str = "cancelled";
pub const OUTCOME_TIMED_OUT: &str = "timed_out";
pub const OUTCOME_INTERRUPTED: &str = "interrupted";
pub const OUTCOME_RECONCILED_APPLIED: &str = "reconciled_applied";
pub const OUTCOME_RECONCILED_NOT_APPLIED: &str = "reconciled_not_applied";
pub const OUTCOME_HANDLER_PANICKED: &str = "handler_panicked";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JobState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    TimedOut,
    Interrupted,
}

impl JobState {
    pub const ALL: [Self; 7] = [
        Self::Queued,
        Self::Running,
        Self::Succeeded,
        Self::Failed,
        Self::Cancelled,
        Self::TimedOut,
        Self::Interrupted,
    ];

    pub fn code(self) -> i64 {
        match self {
            Self::Queued => 0,
            Self::Running => 1,
            Self::Succeeded => 2,
            Self::Failed => 3,
            Self::Cancelled => 4,
            Self::TimedOut => 5,
            Self::Interrupted => 6,
        }
    }

    pub fn from_code(code: i64) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.code() == code)
    }

    /// Terminal states never transition again, including on recovery.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::TimedOut
        )
    }

    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
            Self::Interrupted => "interrupted",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffectClass {
    /// Replaying the handler cannot change durable state.
    ReadOnly,
    /// Replaying an unknown outcome could duplicate a side effect.
    SideEffecting,
}

impl EffectClass {
    pub fn code(self) -> i64 {
        match self {
            Self::ReadOnly => 0,
            Self::SideEffecting => 1,
        }
    }

    pub fn from_code(code: i64) -> Option<Self> {
        match code {
            0 => Some(Self::ReadOnly),
            1 => Some(Self::SideEffecting),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidRequest {
    IdempotencyKey,
    Kind,
    PayloadTooLarge,
    Timeout,
    MaxAttempts,
    Config,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmitRequest {
    pub idempotency_key: String,
    pub kind: String,
    pub payload: Vec<u8>,
    pub effect: EffectClass,
    pub timeout_ms: u64,
    pub max_attempts: u32,
}

impl SubmitRequest {
    pub fn new(
        idempotency_key: impl Into<String>,
        kind: impl Into<String>,
        effect: EffectClass,
    ) -> Self {
        Self {
            idempotency_key: idempotency_key.into(),
            kind: kind.into(),
            payload: Vec::new(),
            effect,
            timeout_ms: 60_000,
            max_attempts: 1,
        }
    }

    pub fn with_payload(mut self, payload: impl Into<Vec<u8>>) -> Self {
        self.payload = payload.into();
        self
    }

    pub fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = timeout_ms;
        self
    }

    pub fn with_max_attempts(mut self, max_attempts: u32) -> Self {
        self.max_attempts = max_attempts;
        self
    }

    pub fn validate(&self) -> Result<(), InvalidRequest> {
        if !valid_key(&self.idempotency_key, MAX_IDEMPOTENCY_KEY_BYTES) {
            return Err(InvalidRequest::IdempotencyKey);
        }
        if !valid_kind(&self.kind) {
            return Err(InvalidRequest::Kind);
        }
        if self.payload.len() > MAX_PAYLOAD_BYTES {
            return Err(InvalidRequest::PayloadTooLarge);
        }
        if !(1..=MAX_TIMEOUT_MS).contains(&self.timeout_ms) {
            return Err(InvalidRequest::Timeout);
        }
        if !(1..=MAX_ATTEMPTS).contains(&self.max_attempts) {
            return Err(InvalidRequest::MaxAttempts);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRecord {
    pub id: String,
    pub seq: u64,
    pub idempotency_key: String,
    pub kind: String,
    pub payload: Vec<u8>,
    pub effect: EffectClass,
    pub state: JobState,
    pub attempt: u32,
    pub max_attempts: u32,
    pub timeout_ms: u64,
    pub created_at: u64,
    pub updated_at: u64,
    pub started_at: Option<u64>,
    pub finished_at: Option<u64>,
    pub deadline_at: Option<u64>,
    pub heartbeat_at: Option<u64>,
    pub lease_expires_at: Option<u64>,
    pub cancel_requested: bool,
    pub outcome_code: Option<String>,
    pub outcome_detail: Option<String>,
    pub reconciled: bool,
}

impl JobRecord {
    pub fn is_terminal(&self) -> bool {
        self.state.is_terminal()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmitResult {
    pub job: JobRecord,
    /// False when an identical request with the same idempotency key already existed.
    pub created: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelOutcome {
    /// A queued job was cancelled before any handler ran.
    Cancelled(JobRecord),
    /// A running job was asked to stop; it settles when the handler returns.
    Requested(JobRecord),
    /// The job already reached a terminal state; nothing changed.
    AlreadyTerminal(JobRecord),
    /// An interrupted job requires reconciliation evidence, not cancellation.
    NeedsReconciliation(JobRecord),
}

impl CancelOutcome {
    pub fn record(&self) -> &JobRecord {
        match self {
            Self::Cancelled(job)
            | Self::Requested(job)
            | Self::AlreadyTerminal(job)
            | Self::NeedsReconciliation(job) => job,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconcileEvidence {
    /// External evidence proves the side effect was applied.
    Applied { detail: String },
    /// External evidence proves the side effect was not applied.
    NotApplied { detail: String },
    /// Evidence is inconclusive; reconciliation is refused and the job stays interrupted.
    Unknown { detail: String },
}

impl ReconcileEvidence {
    pub fn applied(detail: impl Into<String>) -> Self {
        Self::Applied {
            detail: detail.into(),
        }
    }

    pub fn not_applied(detail: impl Into<String>) -> Self {
        Self::NotApplied {
            detail: detail.into(),
        }
    }

    pub fn unknown(detail: impl Into<String>) -> Self {
        Self::Unknown {
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heartbeat {
    Extended,
    CancelRequested,
    Lost,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    pub interrupted: Vec<JobRecord>,
    pub requeued: Vec<JobRecord>,
    pub cancelled: Vec<JobRecord>,
}

impl RecoveryReport {
    pub fn is_empty(&self) -> bool {
        self.interrupted.is_empty() && self.requeued.is_empty() && self.cancelled.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobCompletion {
    Succeeded { detail: String },
    Failed { code: String, detail: String },
    Cancelled { detail: String },
}

impl JobCompletion {
    pub fn succeeded(detail: impl Into<String>) -> Self {
        Self::Succeeded {
            detail: detail.into(),
        }
    }

    pub fn failed(code: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::Failed {
            code: code.into(),
            detail: detail.into(),
        }
    }

    pub fn cancelled(detail: impl Into<String>) -> Self {
        Self::Cancelled {
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobError {
    InvalidRequest(InvalidRequest),
    NotFound,
    Conflict,
    CapacityExceeded,
    InvalidState { current: JobState },
    StaleAttempt,
    InconclusiveEvidence,
    InvalidClock,
    Unavailable,
    NotWritten,
    UnknownCommit,
    WrongFormat,
}

impl fmt::Display for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest(reason) => write!(f, "invalid job request: {reason:?}"),
            Self::NotFound => write!(f, "job not found"),
            Self::Conflict => write!(f, "idempotency key conflicts with an existing job"),
            Self::CapacityExceeded => write!(f, "job store capacity exceeded"),
            Self::InvalidState { current } => write!(f, "job is in state {}", current.as_str()),
            Self::StaleAttempt => write!(f, "job attempt is no longer current"),
            Self::InconclusiveEvidence => write!(f, "reconciliation evidence is inconclusive"),
            Self::InvalidClock => write!(f, "clock value is out of range"),
            Self::Unavailable => write!(f, "job store is unavailable"),
            Self::NotWritten => write!(f, "job transition was not written"),
            Self::UnknownCommit => write!(f, "job transition commit outcome is unknown"),
            Self::WrongFormat => write!(f, "job store format is invalid"),
        }
    }
}

impl std::error::Error for JobError {}

pub(crate) fn valid_id(value: &str) -> bool {
    valid_key(value, MAX_ID_BYTES)
}

pub(crate) fn valid_key(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

pub(crate) fn valid_kind(value: &str) -> bool {
    valid_key(value, MAX_KIND_BYTES)
}

pub(crate) fn valid_outcome_code(value: &str) -> bool {
    valid_key(value, MAX_OUTCOME_CODE_BYTES)
}

pub(crate) fn bound_detail(detail: &str) -> String {
    if detail.len() <= MAX_DETAIL_BYTES {
        return detail.to_owned();
    }
    let mut end = MAX_DETAIL_BYTES;
    while !detail.is_char_boundary(end) {
        end -= 1;
    }
    detail[..end].to_owned()
}

pub(crate) fn sanitize_code(code: &str) -> String {
    if valid_outcome_code(code) {
        code.to_owned()
    } else {
        OUTCOME_FAILED.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_codes_round_trip_and_classify_terminal_states() {
        for state in JobState::ALL {
            assert_eq!(JobState::from_code(state.code()), Some(state));
            assert_eq!(
                state.is_terminal(),
                matches!(
                    state,
                    JobState::Succeeded
                        | JobState::Failed
                        | JobState::Cancelled
                        | JobState::TimedOut
                )
            );
            assert_eq!(
                state.is_active(),
                matches!(state, JobState::Queued | JobState::Running)
            );
        }
        assert_eq!(JobState::from_code(-1), None);
        assert_eq!(JobState::from_code(7), None);
        assert_eq!(EffectClass::from_code(0), Some(EffectClass::ReadOnly));
        assert_eq!(EffectClass::from_code(1), Some(EffectClass::SideEffecting));
        assert_eq!(EffectClass::from_code(2), None);
    }

    #[test]
    fn submit_request_validation_enforces_bounds() {
        let valid = SubmitRequest::new("key-1", "connector.sync", EffectClass::SideEffecting);
        assert_eq!(valid.validate(), Ok(()));
        assert_eq!(valid.timeout_ms, 60_000);
        assert_eq!(valid.max_attempts, 1);

        let cases = [
            (
                SubmitRequest::new("", "kind", EffectClass::ReadOnly),
                InvalidRequest::IdempotencyKey,
            ),
            (
                SubmitRequest::new("bad\nkey", "kind", EffectClass::ReadOnly),
                InvalidRequest::IdempotencyKey,
            ),
            (
                SubmitRequest::new(
                    "k".repeat(MAX_IDEMPOTENCY_KEY_BYTES + 1),
                    "kind",
                    EffectClass::ReadOnly,
                ),
                InvalidRequest::IdempotencyKey,
            ),
            (
                SubmitRequest::new("key", "", EffectClass::ReadOnly),
                InvalidRequest::Kind,
            ),
            (
                SubmitRequest::new("key", "bad\u{7f}kind", EffectClass::ReadOnly),
                InvalidRequest::Kind,
            ),
            (
                SubmitRequest::new("key", "k".repeat(MAX_KIND_BYTES + 1), EffectClass::ReadOnly),
                InvalidRequest::Kind,
            ),
            (
                SubmitRequest::new("key", "kind", EffectClass::ReadOnly).with_payload(vec![
                    0;
                    MAX_PAYLOAD_BYTES
                        + 1
                ]),
                InvalidRequest::PayloadTooLarge,
            ),
            (
                SubmitRequest::new("key", "kind", EffectClass::ReadOnly).with_timeout_ms(0),
                InvalidRequest::Timeout,
            ),
            (
                SubmitRequest::new("key", "kind", EffectClass::ReadOnly)
                    .with_timeout_ms(MAX_TIMEOUT_MS + 1),
                InvalidRequest::Timeout,
            ),
            (
                SubmitRequest::new("key", "kind", EffectClass::ReadOnly).with_max_attempts(0),
                InvalidRequest::MaxAttempts,
            ),
            (
                SubmitRequest::new("key", "kind", EffectClass::ReadOnly)
                    .with_max_attempts(MAX_ATTEMPTS + 1),
                InvalidRequest::MaxAttempts,
            ),
        ];
        for (request, expected) in cases {
            assert_eq!(request.validate(), Err(expected));
        }
        let boundary = SubmitRequest::new(
            "k".repeat(MAX_IDEMPOTENCY_KEY_BYTES),
            "k".repeat(MAX_KIND_BYTES),
            EffectClass::ReadOnly,
        )
        .with_payload(vec![0; MAX_PAYLOAD_BYTES])
        .with_timeout_ms(MAX_TIMEOUT_MS)
        .with_max_attempts(MAX_ATTEMPTS);
        assert_eq!(boundary.validate(), Ok(()));
    }

    #[test]
    fn detail_and_outcome_code_bounds_keep_valid_utf8() {
        let long = "é".repeat(MAX_DETAIL_BYTES);
        let bounded = bound_detail(&long);
        assert!(bounded.len() <= MAX_DETAIL_BYTES);
        assert!(bounded.len() >= MAX_DETAIL_BYTES - 1);
        assert!(bounded.chars().all(|c| c == 'é'));
        assert_eq!(bound_detail("short"), "short");
        assert_eq!(sanitize_code("provider_down"), "provider_down");
        assert_eq!(sanitize_code(""), OUTCOME_FAILED);
        assert_eq!(sanitize_code("bad code\n"), OUTCOME_FAILED);
        assert_eq!(
            sanitize_code(&"x".repeat(MAX_OUTCOME_CODE_BYTES + 1)),
            OUTCOME_FAILED
        );
    }
}
