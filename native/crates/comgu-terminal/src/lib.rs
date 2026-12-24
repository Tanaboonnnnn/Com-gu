#![deny(unsafe_code)]

//! Native terminal sessions for the unshipped v5 Core.
//!
//! Windows sessions use ConPTY and Unix sessions use a POSIX pseudo-terminal.
//! Every engine is bound to a live profile lease and every session is bound to
//! a caller principal registered with that engine. Session ids are opaque,
//! stable and never reused; an operation with a missing or foreign owner is
//! indistinguishable from an unknown session.
//!
//! Output is retained in a bounded ring buffer with explicit omission
//! accounting, input is bounded per write, and cancellation terminates the
//! owned process tree (a Windows Job Object or a Unix process group).
//!
//! This crate is terminal transport and lifecycle ownership. By default it is
//! not OS filesystem or network confinement: a PTY, a Job Object or a process
//! group does not enforce a scoped file policy. A caller may opt a command
//! into OS-enforced confinement with [`CommandSpec::with_confinement`] and a
//! `comgu_confinement::ConfinementPolicy`; the engine then prepares and
//! applies the policy at spawn and fails closed when the backend cannot
//! enforce it.
//!
//! Commands are structured (`program` plus `argv`) with a validated working
//! directory inside approved roots and an allowlisted environment. The engine
//! never parses or synthesizes a shell command line.

mod command;
mod output;
mod owner;
mod platform;
mod session;

pub use command::{
    CommandScope, CommandSpec, EnvPolicy, MAX_ARG_BYTES, MAX_ARGS, MAX_ENV_KEY_BYTES,
    MAX_ENV_OVERRIDES, MAX_ENV_VALUE_BYTES, MAX_PATH_BYTES, MAX_ROOTS, MAX_TOTAL_ARG_BYTES,
    TerminalSize,
};
pub use output::{OutputChunk, OutputCursor};
pub use owner::{OwnerId, OwnerProof, SessionOwner};
pub use session::{
    CancelOutcome, ExitStatus, Limits, SessionId, SessionStatus, TerminalEngine, TerminalError,
};

#[cfg(test)]
mod tests;
