//! Same-process claim across complete ComGu file-edit transactions and owner
//! Settings::edit. Both hosted desktop owners edit settings in their in-process
//! Core; the standalone Core's exclusive profile lease precludes a second
//! supported settings writer. Not a lock against arbitrary external editors.

use std::sync::{Arc, Mutex, MutexGuard};

/// Immutable host-owned authority recheck, never supplied by a remote call.
pub type OwnerAuthority = Arc<dyn Fn() -> bool + Send + Sync + 'static>;

/// Refusal before any new native side effect. Do not reuse this after an
/// operation may already have committed. A false guard can mean a changed
/// owner grant or temporary inability to verify an approved root.
pub const OWNER_AUTHORITY_REVOKED: &str =
    "TOOL_DISABLED: Core owner authorization unavailable or revoked before dispatch.";

static MUTATION: Mutex<()> = Mutex::new(());

/// Block until all earlier in-process mutations finish. A panic while owning
/// the claim fails closed rather than treating a partially completed edit as
/// safely recoverable.
pub fn claim_mutation() -> Option<MutexGuard<'static, ()>> {
    MUTATION.lock().ok()
}
