#![forbid(unsafe_code)]
//! Production durable job runtime for the native Core.
//!
//! Separate from app Durable Run projections, terminal handles and Gemini job
//! receipts. Jobs move through QUEUED -> RUNNING -> SUCCEEDED / FAILED /
//! CANCELLED / TIMED_OUT / INTERRUPTED with stable IDs, idempotency keys,
//! atomic compare-and-set transitions, bounded concurrency, cancellation,
//! deadlines, heartbeats and crash recovery that reconciles evidence instead
//! of replaying side-effecting work.

pub mod activity;
pub mod model;
pub mod presentation;
pub mod runtime;
pub mod store;

#[cfg(test)]
mod test_support;

pub use activity::{
    ACTIVITY_PAGE_LIMIT, ACTIVITY_PREVIEW_BYTES, ActivityList, ActivityReader, ActivitySummary,
};
pub use model::{
    CancelOutcome, EffectClass, Heartbeat, InvalidRequest, JobCompletion, JobError, JobRecord,
    JobState, ReconcileEvidence, RecoveryReport, SubmitRequest, SubmitResult,
};
pub use runtime::{
    CancelSignal, Clock, HandlerRegistry, JobContext, JobHandler, JobRuntime, RuntimeConfig,
    TickReport, system_clock,
};
pub use store::{JobStore, Mode};
