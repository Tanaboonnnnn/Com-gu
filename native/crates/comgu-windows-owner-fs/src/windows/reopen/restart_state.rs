//! Read the fixed local-defaults leaf under the same acquired profile lock.
//! No legacy input, recovery, writes, credentials, readiness or provider capability.

use super::{ExistingExpectation, ReopenInternalError, lock_existing_profile};
use crate::{
    FirstRunRefusal,
    windows::{
        HeldProductProfile,
        foreground_evidence::{Subject, folder},
        fresh_setup::{
            LocalVolumeName, held_existing_read_anchor, local_parts, query_local_volume,
            same_subject,
        },
        setup_state::open_verified_local_defaults,
    },
};
use std::fs::File;
use windows_sys::Win32::UI::Shell::FOLDERID_LocalAppData;

/// A genuine installed-v5 local existing-start scope, approved before any read.
///
/// Fields are private and there is no current issuer. A future installed owner
/// must bind this scope to its genuine same-account start, not a settings
/// marker, filename, unverified launcher, fresh grant or caller-supplied path.
pub struct ApprovedInstalledV5DefaultsRead {
    owner: Subject,
    local: Box<[u16]>,
    volume: LocalVolumeName,
}

impl ApprovedInstalledV5DefaultsRead {
    fn revalidate(&self) -> Result<(), FirstRunRefusal> {
        same_subject(&self.owner)?;
        let current = folder(&FOLDERID_LocalAppData).map_err(|_| FirstRunRefusal::Unavailable)?;
        if current != self.local {
            return Err(FirstRunRefusal::Unsafe);
        }
        let (drive, _) = local_parts(&current)?;
        if query_local_volume(drive)? != self.volume {
            return Err(FirstRunRefusal::Unsafe);
        }
        same_subject(&self.owner)
    }
}

/// Exact own-v5 initial defaults observed under the same authorized live lock.
/// This does not launch, issue consent, or prove that providers are ready.
pub struct HeldExistingLocalDefaults {
    _verified: File,
    _guard: HeldProductProfile,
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
    use ExistingLocalDefaultsError::{Admission, DefaultsMissing, DefaultsUnverified, Profile};
    approval.revalidate().map_err(Admission)?;
    let account = approval
        .owner
        .copy_account()
        .map_err(|_| Admission(FirstRunRefusal::Unsafe))?;
    let anchor =
        held_existing_read_anchor(&approval.local, &approval.volume, account).map_err(Admission)?;
    approval.revalidate().map_err(Admission)?;
    let locked =
        lock_existing_profile(anchor, ExistingExpectation::LocalDefaultsRead).map_err(Profile)?;
    approval.revalidate().map_err(Admission)?;
    let verified = open_verified_local_defaults(&locked.guard, locked.identity)
        .map_err(DefaultsUnverified)?
        .ok_or(DefaultsMissing)?;
    approval.revalidate().map_err(Admission)?;
    Ok(HeldExistingLocalDefaults {
        _verified: verified,
        _guard: locked.guard,
    })
}
