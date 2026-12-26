//! Held filesystem kernel for an explicit private Windows v5 first run.
//!
//! One native foreground decision can authorize the fresh fixed v5 folder,
//! its lock, and fixed local defaults. No caller path or legacy profile is
//! accepted. Reopening still requires separately authorized established state.
//! These operations do not authorize providers, startup, or installation changes.
#![deny(unsafe_code)]

#[cfg(any(test, windows))]
mod policy;

#[cfg(any(windows, test))]
mod workspace_edit_contract;

#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;

#[cfg(windows)]
pub use windows::{
    ApprovedDisabledConnectorDefaults, ApprovedLocalWorkspacePreview, ApprovedPrepareLocalCoreMcp,
    ApprovedVerifyLocalCoreMcp, ApprovedWorkspaceInspection, ConnectorSaveNotice,
    LocalWorkspaceIntent, LocalWorkspacePreviewOffer, LocalWorkspaceResult, PrepareCoreMcpNotice,
    VerifyCoreMcpNotice,
};
#[cfg(windows)]
pub use windows::{
    ApprovedInstalledV5DefaultsRead, ExistingLocalDefaultsError, HeldExistingLocalDefaults,
    HomeCoreObservation, LocalCoreActivationError, LocalCoreDefaults, LocalCoreHomeAttempt,
    LocalCoreHomeOffer, LocalCoreStop, installed_profile_path, read_existing_local_defaults,
    run_own_local_core_activation, run_own_local_core_hosted, run_own_local_core_start_or_setup,
    run_own_local_core_with_home, run_own_local_core_with_preview,
};
#[cfg(windows)]
pub use windows::{
    CompletedLocalWorkspaceRead, DisabledConnectorOutcome, DisabledConnectorWriteError,
    HeldLocalHomeCorePeer, HeldLocalWorkspaceQualification, LocalWorkspacePreview,
    LocalWorkspacePublishHold, PrepareLocalMcpError, PreparedLocalCoreMcp,
    VerifiedDisabledConnectorDefaults, VerifiedLocalCoreMcp, VerifyLocalMcpError,
    qualify_local_home_core_peer,
};
#[cfg(windows)]
pub use windows::{
    HeldEditRoot, HeldTailscaleRecordStore, HeldZrokRecordStore, HostedTailscaleRecord,
    HostedZrokRecord, VerifiedWorkspaceEdit, WorkspaceEditAuthority, WorkspaceEditFailure,
    open_provider_secret, private_settings_profile_is_installed, private_settings_setup_available,
    read_private_settings, seal_provider_secret, workspace_directory_identity,
    write_private_settings,
};

#[cfg(windows)]
pub use windows::{
    AdmittedExistingInternalProfile, AdmittedInternalParent, ApprovedForegroundEvidenceRead,
    ApprovedForegroundFreshLocalDefaults, ApprovedForegroundFreshSetup,
    CommittedFreshLocalDefaults, ConfirmedFreshLocalDefaultsError, ForegroundFolderEvidence,
    ForegroundFolderRefusal, FreshLocalDefaultsError, FreshSetupApprovalError,
    HeldInternalExisting, HeldInternalFirstRun, ReopenInternalError, confirm_fresh_internal_setup,
    confirm_fresh_local_defaults_setup, create_confirmed_internal_first_run,
    initialize_confirmed_fresh_local_defaults, observe_foreground_folders, reopen_internal_profile,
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
