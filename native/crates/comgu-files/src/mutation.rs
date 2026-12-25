//! Same-process claim across complete ComGu file-edit transactions and owner
//! Settings::edit. Both hosted desktop owners edit settings in their in-process
//! Core; the standalone Core's exclusive profile lease precludes a second
//! supported settings writer. Not a lock against arbitrary external editors.

use std::sync::{Mutex, MutexGuard};

static MUTATION: Mutex<()> = Mutex::new(());

/// Block until all earlier in-process mutations finish. A panic while owning
/// the claim fails closed rather than treating a partially completed edit as
/// safely recoverable.
pub fn claim_mutation() -> Option<MutexGuard<'static, ()>> {
    MUTATION.lock().ok()
}
