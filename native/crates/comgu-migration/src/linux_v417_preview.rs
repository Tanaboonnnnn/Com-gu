//! Internal Linux standalone-CLI handoff for v4.1.7 display preferences.
//!
//! A trusted local setup action must already approve the supplied app-data fd.
//! This is not a path picker, command, default profile, import, or startup API.

use super::{
    Assessment, ExistingProfile, InertEvidence, LegacyInput, PairingEvidence,
    PresentationPreferences, RecoveryReason, RouteEvidence, assess,
};
use comgu_approved_read::legacy_config::{
    ExistingV417Input, V417SourceError, with_v417_linux_cli_config,
};
use std::os::fd::OwnedFd;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinuxV417DisplayPreview {
    /// No source directory observed; never sufficient evidence of fresh install.
    NoSourceObserved,
    ExistingNeedsRecovery(RecoveryReason),
    Preferences(PresentationPreferences),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreviewError {
    Source(V417SourceError),
    UnverifiedAssessment,
}

/// Preview display preferences only after source and config checks succeed.
/// The supplied directory fd needs preexisting, local approval specifically
/// for reading v4 config. No path, raw data, roots, credentials, connectors,
/// or capability grants are returned or acted on.
pub fn preview_linux_v417_display(
    approved_app_data: OwnedFd,
) -> Result<LinuxV417DisplayPreview, PreviewError> {
    use LinuxV417DisplayPreview::{ExistingNeedsRecovery, NoSourceObserved};

    let input = with_v417_linux_cli_config(approved_app_data, assess_display)
        .map_err(PreviewError::Source)?;
    match input {
        ExistingV417Input::NoDirectoryObserved => Ok(NoSourceObserved),
        ExistingV417Input::ExistingWithoutConfig => {
            Ok(ExistingNeedsRecovery(RecoveryReason::MissingExistingConfig))
        }
        ExistingV417Input::Projected(preview) => preview,
    }
}

fn assess_display(bytes: &[u8]) -> Result<LinuxV417DisplayPreview, PreviewError> {
    use LinuxV417DisplayPreview::{ExistingNeedsRecovery, Preferences};

    // These artifacts are deliberately not inspected in this pass. Treat them
    // as unavailable to the assessment, not absent or authorized to start.
    let inert = InertEvidence {
        tailscale: RouteEvidence::Unreadable,
        zrok: RouteEvidence::Unreadable,
        gemini_pairing: PairingEvidence::Unreadable,
    };
    let input = LegacyInput::Existing(ExistingProfile {
        config_json: Some(bytes),
        inert,
    });
    match assess(input) {
        Assessment::Projection(value) => Ok(Preferences(value.presentation)),
        Assessment::ExistingProfileNeedsRecovery { reason, .. } => {
            Ok(ExistingNeedsRecovery(reason))
        }
        Assessment::NoLegacyEvidence => Err(PreviewError::UnverifiedAssessment),
    }
}
