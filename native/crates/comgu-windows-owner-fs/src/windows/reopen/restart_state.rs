//! Read the fixed local-defaults leaf under the same acquired profile lock.
//! Ordinary reopen does not write. A separate affirmative Configure action may
//! save the fixed disabled v5 record. A separate Core action may prepare one
//! dormant key; it does not start MCP, use legacy files or grant providers.

mod local_activation;
mod placement;

pub use local_activation::{
    ApprovedDisabledConnectorDefaults, ApprovedLocalWorkspacePreview, ApprovedPrepareLocalCoreMcp,
    ApprovedVerifyLocalCoreMcp, ApprovedWorkspaceInspection, ConnectorSaveNotice,
    LocalWorkspaceIntent, LocalWorkspacePreviewOffer, LocalWorkspaceResult, PrepareCoreMcpNotice,
    VerifyCoreMcpNotice,
};
pub use local_activation::{
    HomeCoreObservation, LocalCoreActivationError, LocalCoreDefaults, LocalCoreHomeAttempt,
    LocalCoreHomeOffer, LocalCoreStop, run_own_local_core_activation, run_own_local_core_hosted,
    run_own_local_core_start_or_setup, run_own_local_core_with_home,
    run_own_local_core_with_preview,
};
pub(in crate::windows) use local_activation::{
    InstalledFreshOrigin, WorkspacePaintAuthority, WorkspaceReadBinding,
};
pub use placement::{HeldLocalHomeCorePeer, qualify_local_home_core_peer};

use self::{local_activation::require_current_console, placement::HeldProgramPlacement};
use super::{
    ExistingExpectation, ExistingProfileProbe, ReopenInternalError, lock_existing_profile,
};
use crate::{
    FirstRunRefusal,
    policy::{EstablishedIdentity, Role},
    windows::{
        CompletedLocalWorkspaceRead, HeldLocalWorkspaceQualification, HeldProductProfile,
        RetainedProfileAnchor,
        foreground_evidence::{Subject, folder},
        fresh_setup::{
            LocalVolumeName, held_existing_read_anchor, local_parts, query_local_volume,
            refuse_observed_offline, same_subject,
        },
        observe,
        setup_state::{
            DisabledConnectorWriteError, PrepareLocalMcpError, PreparedLocalCoreMcp,
            VerifiedDisabledConnectorDefaults, VerifiedLocalCoreMcp, VerifyLocalMcpError,
            open_verified_local_defaults, prepare_local_core_mcp, save_disabled_connector_defaults,
            verify_local_core_mcp,
        },
        verify_local_ntfs,
    },
};
use std::{fs::File, sync::Arc};
use windows_sys::Win32::UI::Shell::FOLDERID_LocalAppData;

/// A genuine installed-v5 local existing-start scope, approved before any read.
///
/// Only the owned native local Core window can issue this capability. The
/// retained program placement corroborates the expected location but is not
/// executable attestation. There is no DTO, path, or generic constructor.
pub struct ApprovedInstalledV5DefaultsRead {
    owner: Subject,
    local: Box<[u16]>,
    volume: LocalVolumeName,
    program: HeldProgramPlacement,
}

impl ApprovedInstalledV5DefaultsRead {
    fn revalidate(&self) -> Result<(), FirstRunRefusal> {
        require_current_console(&self.owner)?;
        same_subject(&self.owner)?;
        let current = folder(&FOLDERID_LocalAppData).map_err(|_| FirstRunRefusal::Unavailable)?;
        if current != self.local {
            return Err(FirstRunRefusal::Unsafe);
        }
        let (drive, _) = local_parts(&current)?;
        if query_local_volume(drive)? != self.volume {
            return Err(FirstRunRefusal::Unsafe);
        }
        self.program.revalidate()?;
        same_subject(&self.owner)?;
        require_current_console(&self.owner)
    }
}

/// Exact own-v5 initial defaults observed under the same authorized live lock.
/// This does not launch, issue consent, or prove that providers are ready.
pub struct HeldExistingLocalDefaults {
    _verified: File,
    _guard: HeldProductProfile,
    identity: EstablishedIdentity,
}

impl HeldExistingLocalDefaults {
    pub fn hosted_zrok_records(
        &self,
    ) -> Result<crate::windows::HeldZrokRecordStore, FirstRunRefusal> {
        crate::windows::private_settings::zrok_record_store(&self._guard)
    }

    pub fn hosted_tailscale_records(
        &self,
    ) -> Result<crate::windows::HeldTailscaleRecordStore, FirstRunRefusal> {
        crate::windows::private_settings::tailscale_record_store(&self._guard)
    }

    pub fn inspect_local_workspace(
        &self,
        permit: ApprovedWorkspaceInspection,
    ) -> Result<(HeldLocalWorkspaceQualification, LocalWorkspacePreviewOffer), FirstRunRefusal>
    {
        crate::windows::workspace_preview::inspect(&self._guard, permit)
    }

    pub fn preview_local_workspace(
        &self,
        qualified: HeldLocalWorkspaceQualification,
        permit: ApprovedLocalWorkspacePreview,
    ) -> Result<CompletedLocalWorkspaceRead, FirstRunRefusal> {
        crate::windows::workspace_preview::read(&self._guard, qualified, permit)
    }

    pub fn verify_local_core_mcp(
        &self,
        permit: ApprovedVerifyLocalCoreMcp,
    ) -> Result<VerifiedLocalCoreMcp<'_>, VerifyLocalMcpError> {
        verify_local_core_mcp(&self._guard, permit)
    }

    pub(in crate::windows) fn arm_core_mcp(&mut self, activation: Arc<()>) {
        debug_assert!(self._guard.core_mcp_activation.is_none());
        self._guard.core_mcp_activation = Some(activation);
    }

    pub fn prepare_local_core_mcp(
        &self,
        permit: ApprovedPrepareLocalCoreMcp,
    ) -> Result<PreparedLocalCoreMcp, PrepareLocalMcpError> {
        prepare_local_core_mcp(&self._guard, permit)
    }

    /// A distinct, verified local Configure decision is required even with
    /// a successfully read local-defaults record and its original live lock.
    pub fn save_disabled_connector_defaults(
        &self,
        permit: ApprovedDisabledConnectorDefaults,
    ) -> Result<VerifiedDisabledConnectorDefaults, DisabledConnectorWriteError> {
        save_disabled_connector_defaults(&self._guard, permit)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExistingLocalDefaultsError {
    /// The current process/account/folder scope could not be revalidated.
    Admission(FirstRunRefusal),
    /// The already existing authorized profile could not be qualified/locked.
    Profile(ReopenInternalError),
    /// No final record exists; this does not authorize initialization or repair.
    DefaultsMissing,
    /// The final record or its retained context could not be verified.
    DefaultsUnverified(FirstRunRefusal),
}

/// Validate the fixed own-v5 record only, with no prompt/create/fallback.
/// Move the same acquired lock; never drop and reopen after verification.
pub fn read_existing_local_defaults(
    approval: ApprovedInstalledV5DefaultsRead,
) -> Result<HeldExistingLocalDefaults, ExistingLocalDefaultsError> {
    match probe_own_local_defaults(&Arc::new(approval), MissingRootUse::ReportMissing)? {
        OwnLocalDefaultsProbe::Existing(defaults) => Ok(*defaults),
        OwnLocalDefaultsProbe::RootAbsent(_) => Err(ExistingLocalDefaultsError::Profile(
            ReopenInternalError::Missing,
        )),
    }
}

enum OwnLocalDefaultsProbe {
    Existing(Box<HeldExistingLocalDefaults>),
    RootAbsent(Box<AbsentOwnProfile>),
}

enum MissingRootUse {
    ReportMissing,
    RetainForSetup,
}

// A positive missing-first-child observation, not consent or a create right.
// The live read-only state parent and actual program placement stay retained.
struct AbsentOwnProfile {
    approval: Arc<ApprovedInstalledV5DefaultsRead>,
    anchor: RetainedProfileAnchor,
}

impl AbsentOwnProfile {
    fn revalidate(
        &self,
        owner: &Subject,
        local: &[u16],
        volume: &LocalVolumeName,
    ) -> Result<(), FirstRunRefusal> {
        let approval = &self.approval;
        let same_owner = approval.owner.same_observation(owner);
        if !same_owner.map_err(|_| FirstRunRefusal::Unsafe)?
            || approval.local.as_ref() != local
            || &approval.volume != volume
            || !approval.program.matches_parent(&self.anchor)
        {
            return Err(FirstRunRefusal::Unsafe);
        }
        refuse_observed_offline(&self.anchor.directory)?;
        verify_local_ntfs(&self.anchor.directory)?;
        if observe(&self.anchor.directory, Role::Directory)? != self.anchor.information {
            return Err(FirstRunRefusal::Unsafe);
        }
        approval.revalidate()
    }

    fn matches_parent(&self, parent: &RetainedProfileAnchor) -> bool {
        parent.information == self.anchor.information
            && self.approval.program.matches_parent(parent)
    }
}

fn probe_own_local_defaults(
    approval: &Arc<ApprovedInstalledV5DefaultsRead>,
    missing_root: MissingRootUse,
) -> Result<OwnLocalDefaultsProbe, ExistingLocalDefaultsError> {
    use ExistingLocalDefaultsError::{Admission, DefaultsMissing, DefaultsUnverified, Profile};
    approval.revalidate().map_err(Admission)?;
    let account = approval
        .owner
        .copy_account()
        .map_err(|_| Admission(FirstRunRefusal::Unsafe))?;
    let anchor =
        held_existing_read_anchor(&approval.local, &approval.volume, account).map_err(Admission)?;
    approval.revalidate().map_err(Admission)?;
    if !approval.program.matches_parent(&anchor) {
        return Err(Admission(FirstRunRefusal::Unsafe));
    }
    let probe = lock_existing_profile(anchor, ExistingExpectation::LocalDefaultsRead);
    let locked = match probe.map_err(Profile)? {
        ExistingProfileProbe::Locked(locked) => locked,
        ExistingProfileProbe::RootAbsent(anchor) => {
            if matches!(missing_root, MissingRootUse::ReportMissing) {
                return Err(Profile(ReopenInternalError::Missing));
            }
            approval.revalidate().map_err(Admission)?;
            if !approval.program.matches_parent(&anchor) {
                return Err(Admission(FirstRunRefusal::Unsafe));
            }
            return Ok(OwnLocalDefaultsProbe::RootAbsent(Box::new(
                AbsentOwnProfile {
                    approval: Arc::clone(approval),
                    anchor,
                },
            )));
        }
    };
    approval.revalidate().map_err(Admission)?;
    let verified = open_verified_local_defaults(&locked.guard, locked.identity)
        .map_err(DefaultsUnverified)?
        .ok_or(DefaultsMissing)?;
    approval.revalidate().map_err(Admission)?;
    let held = HeldExistingLocalDefaults {
        _verified: verified,
        _guard: locked.guard,
        identity: locked.identity,
    };
    Ok(OwnLocalDefaultsProbe::Existing(Box::new(held)))
}
