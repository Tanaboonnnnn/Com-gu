#![deny(unsafe_code)]
//! Read-only Windows install object evidence for a future trusted installer
//! coordinator. This crate does not discover or authorize an install path.

pub mod lineage;

#[cfg(any(windows, test))]
mod program_bytes;
#[cfg(windows)]
pub use program_bytes::{ProgramByteMatch, ProgramStreamError, verify_v417_program_bytes};

#[cfg(any(windows, test))]
mod evidence;
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;
#[cfg(windows)]
pub use windows::HeldInstallObjects;

/// Path-free internal result; never expose filesystem IDs, SIDs or OS errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObservationError {
    Unavailable,
    Ineligible,
    Changed,
}
