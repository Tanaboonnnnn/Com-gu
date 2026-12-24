#![forbid(unsafe_code)]
#![cfg(target_os = "linux")]
//! Compatibility shim used only by the independent golden/reference suites.

pub use comgu_approved_read::text::{
    BoundTextRoot, DEFAULT_MAX_BYTES, MAX_BYTES, RangedTextSection, ReadFailure, TextSection,
};
