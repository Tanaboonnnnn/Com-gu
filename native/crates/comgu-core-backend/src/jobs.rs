//! Job submission and status over the durable job runtime.
//!
//! The v4.1.7 Core MCP tool surface has no job tool, so no MCP tool is
//! invented here. The Core host (CLI, local control or a future engine) calls
//! these methods on the backend directly. Without a wired runtime every method
//! fails closed with `JobError::Unavailable`.

use comgu_jobs::{
    CancelOutcome, JobError, JobRecord, ReconcileEvidence, SubmitRequest, SubmitResult,
};

use crate::NativeCoreBackend;

impl NativeCoreBackend {
    pub fn submit_job(&self, request: SubmitRequest) -> Result<SubmitResult, JobError> {
        self.job_runtime()?.submit(request)
    }

    pub fn job_status(&self, id: &str) -> Result<Option<JobRecord>, JobError> {
        self.job_runtime()?.get(id)
    }

    pub fn list_jobs(&self, limit: usize) -> Result<Vec<JobRecord>, JobError> {
        self.job_runtime()?.list(limit)
    }

    pub fn cancel_job(&self, id: &str) -> Result<CancelOutcome, JobError> {
        self.job_runtime()?.cancel(id)
    }

    pub fn reconcile_job(
        &self,
        id: &str,
        evidence: ReconcileEvidence,
    ) -> Result<JobRecord, JobError> {
        self.job_runtime()?.reconcile(id, evidence)
    }
}
