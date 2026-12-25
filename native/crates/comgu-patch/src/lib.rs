#![forbid(unsafe_code)]
//! Codex V4A `apply_patch` engine over the approved-root File engine.
//!
//! Ports the parser, matcher, update derivation and sequential runtime from the
//! v4.1.7 `src/main/codex/apply-patch/*` implementation, and the model-facing
//! capability gates and result text from `src/main/mcp/tools-core.ts`. Every
//! path is resolved through [`comgu_files::FileEngine`]; this crate never touches
//! the filesystem directly and never repeats root or path policy. Errors are
//! path-free: they name only virtual paths or static reasons.
//!
//! Shell interception of `apply_patch` inside `exec_command` is out of scope for
//! this crate.

mod error;
mod hunk;
mod parser;
mod runtime;
mod seek;
mod text_file;
mod update;

pub use error::{PatchError, PatchErrorKind};
pub use hunk::{Hunk, UpdateFileChunk};
pub use parser::{ParsedPatch, parse_patch};
pub use runtime::{
    AppliedChange, Capabilities, ChangeKind, MAX_PATCH_BYTES, MAX_PATCH_SOURCE_BYTES, PatchResult,
    apply_patch, apply_patch_authorized,
};
