//! Pure native window/session policy. OS calls and Core lifecycle stay separate.
pub(crate) fn hide_on_close(
    opted_in: Result<bool, ()>,
    tray_reachable: bool,
    quitting: bool,
) -> bool {
    opted_in == Ok(true) && tray_reachable && !quitting
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_core_only_when_user_opted_in_and_tray_can_reopen() {
        assert!(hide_on_close(Ok(true), true, false));
        assert!(!hide_on_close(Ok(false), true, false));
        assert!(!hide_on_close(Ok(true), false, false));
        assert!(!hide_on_close(Ok(true), true, true));
    }

    #[test]
    fn current_external_revoke_and_unavailable_marker_never_hide() {
        assert!(hide_on_close(Ok(true), true, false));
        assert!(!hide_on_close(Ok(false), true, false));
        assert!(!hide_on_close(Err(()), true, false));
    }

    #[test]
    fn fresh_and_unsupported_install_never_hides() {
        for available in [false, true] {
            assert!(!hide_on_close(Ok(false), available, false));
        }
    }
}
