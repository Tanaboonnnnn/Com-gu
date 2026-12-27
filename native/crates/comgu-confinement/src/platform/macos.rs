//! macOS backend: fail closed.
//!
//! The available OS mechanism is the Seatbelt sandbox (`sandbox_init(3)` and
//! `sandbox-exec(1)` profiles). This slice does not implement a Seatbelt
//! profile, so [`PreparedConfinement::prepare`] always returns
//! [`ConfinementError::UnsupportedPlatform`] and a caller must not spawn an
//! unconfined child in its place.

use crate::platform::{ConfinementError, Enforcement, Platform};
use crate::policy::ConfinementPolicy;
use std::path::Path;

pub struct PreparedConfinement {
    _private: (),
}

impl PreparedConfinement {
    pub fn prepare(_policy: &ConfinementPolicy) -> Result<Self, ConfinementError> {
        Err(ConfinementError::UnsupportedPlatform)
    }

    pub fn prepare_scoped(
        _policy: &ConfinementPolicy,
        _scope: &Path,
    ) -> Result<Self, ConfinementError> {
        Err(ConfinementError::UnsupportedPlatform)
    }

    pub fn enforcement(&self) -> Enforcement {
        Enforcement {
            platform: Platform::MacOs,
            filesystem_read: false,
            filesystem_write: false,
            network_denied: false,
            process_limit: false,
            memory_limit: false,
            privileges_stripped: false,
            ui_restricted: false,
        }
    }

    pub fn apply_in_child(&self) -> Result<(), ConfinementError> {
        Err(ConfinementError::UnsupportedPlatform)
    }
}
