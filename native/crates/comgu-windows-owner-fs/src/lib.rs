//! Held filesystem kernel for a future explicit Windows internal first run.
//!
//! This crate does not select or authorize a directory, expose path authority,
//! open an existing profile, start a runtime, or change a Windows installation.
//! There is deliberately no production issuer for the parent capability yet.
#![deny(unsafe_code)]

#[cfg(any(test, windows))]
mod policy;

#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;

#[cfg(windows)]
pub use windows::{
    AdmittedExistingInternalProfile, AdmittedInternalParent, ApprovedForegroundEvidenceRead,
    ForegroundFolderEvidence, ForegroundFolderRefusal, HeldInternalExisting, HeldInternalFirstRun,
    ReopenInternalError, create_internal_first_run, observe_foreground_folders,
    reopen_internal_profile,
};

/// No refusal exposes a path, SID, or raw operating system status.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FirstRunRefusal {
    /// The fixed name is occupied; nothing was adopted or removed.
    Occupied,
    /// The supplied capability or observed object was not qualified.
    Unsafe,
    /// Creation, completion, or observation could not be established.
    Unavailable,
    /// The kernel reported that an exclusive lock would block.
    Busy,
}

/// The point of refusal determines what can safely be inferred about disk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FirstRunError {
    /// Rejected before mutation, or an exact creation-only name collision.
    NoNewRoot(FirstRunRefusal),
    /// A create may have taken effect. Nothing is reopened, retried or removed.
    MayHaveLeftInertObjects(FirstRunRefusal),
}
