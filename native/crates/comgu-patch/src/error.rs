//! Path-free failure classes for the Codex V4A patch engine.
//!
//! Messages are the model-visible strings, ported from `codex-rs/apply-patch` and
//! the v4.1.7 `src/main/codex/apply-patch/errors.ts` port. They name only virtual
//! paths or static reasons, never a physical approved-root path.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchErrorKind {
    Parse,
    Io,
    ComputeReplacements,
    Path,
    InvalidInput,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchError {
    kind: PatchErrorKind,
    message: String,
}

impl PatchError {
    pub(crate) fn new(kind: PatchErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    #[must_use]
    pub fn kind(&self) -> PatchErrorKind {
        self.kind
    }

    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    pub(crate) fn invalid_patch(detail: impl Into<String>) -> Self {
        Self::new(
            PatchErrorKind::Parse,
            format!("invalid patch: {}", detail.into()),
        )
    }

    pub(crate) fn invalid_hunk(detail: impl Into<String>, line_number: usize) -> Self {
        Self::new(
            PatchErrorKind::Parse,
            format!("invalid hunk at line {line_number}, {}", detail.into()),
        )
    }

    pub(crate) fn io(context: impl AsRef<str>, source: impl AsRef<str>) -> Self {
        Self::new(
            PatchErrorKind::Io,
            format!("{}: {}", context.as_ref(), source.as_ref()),
        )
    }

    pub(crate) fn compute(message: impl Into<String>) -> Self {
        Self::new(PatchErrorKind::ComputeReplacements, message)
    }

    pub(crate) fn invalid_input(message: impl Into<String>) -> Self {
        Self::new(PatchErrorKind::InvalidInput, message)
    }
}

impl fmt::Display for PatchError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.message)
    }
}

impl std::error::Error for PatchError {}
