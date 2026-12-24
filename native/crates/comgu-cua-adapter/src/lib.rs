//! Lazy-loaded Computer Use adapter for ComGu v5.
//!
//! The adapter starts a private sidecar driver only when an authorized,
//! capability-granted GUI request arrives, waits for the driver's readiness
//! handshake, keeps a single driver instance, checks health and detects
//! crashes, retires the driver after the 120-second idle timeout (never while
//! work is active or pending), and fails closed on any protocol, capability or
//! authorization violation. The driver is a child process reached over stdio
//! pipes only; there is no public endpoint.
//!
//! The lifecycle state machine itself lives in `comgu-cua-driver-lifecycle`;
//! this crate wires it to a real process, timers, authorization and
//! capabilities. `comgu-cua-synthetic-driver` is a test fixture binary, not a
//! production driver.

#![forbid(unsafe_code)]

pub mod adapter;
pub mod capability;
pub mod protocol;

pub use adapter::{
    AdapterConfig, AdapterError, Authorizer, CuaAdapter, CuaError, JobHandle, SidecarCommand,
};
pub use capability::{
    Capability, CapabilitySet, GrantTable, GuiRequest, GuiResponse, Operation, Refusal,
};
pub use comgu_cua_driver_lifecycle::{Cause, Config as LifecycleConfig, Phase, Rejected};
