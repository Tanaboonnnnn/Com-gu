#![cfg(target_os = "macos")]

use comgu_confinement::{ConfinementError, ConfinementPolicy, PreparedConfinement};

#[test]
fn macos_fails_closed() {
    let root = std::env::temp_dir();
    let policy = ConfinementPolicy::new().write_root(&root).unwrap();
    assert_eq!(
        PreparedConfinement::prepare(&policy).err(),
        Some(ConfinementError::UnsupportedPlatform)
    );
}
