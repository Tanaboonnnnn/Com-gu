//! Pure native window/session policy. OS calls and Core lifecycle stay separate.
pub(crate) fn hide_on_close(
    opted_in: Result<bool, ()>,
    tray_reachable: bool,
    quitting: bool,
) -> bool {
    opted_in == Ok(true) && tray_reachable && !quitting
}

/// Electron's original constants are outer-window DIPs. Tauri resizes the
/// client area in physical pixels: remove the measured native frame first.
/// Keep the monitor's absolute (possibly negative) physical origin intact.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct HomeBounds {
    pub origin: (i32, i32),
    pub size: (u32, u32),
    pub minimum: (u32, u32),
}

pub(crate) fn home_bounds(
    origin: (i32, i32),
    area: (u32, u32),
    scale: f64,
    frame: (u32, u32),
) -> Option<HomeBounds> {
    if !scale.is_finite() || scale <= 0.0 || area.0 == 0 || area.1 == 0 {
        return None;
    }
    let axis = |start: i32, extent: u32, border: u32, preferred: f64, minimum: f64| {
        let physical = |dip: f64| (dip * scale).round().max(1.0) as u32;
        let outer = physical(preferred).min(extent);
        let center = i64::from(start) + i64::from((extent - outer).div_ceil(2));
        (
            i32::try_from(center).unwrap_or(i32::MAX),
            outer.saturating_sub(border).max(1),
            physical(minimum).min(outer).saturating_sub(border).max(1),
        )
    };
    let x = axis(origin.0, area.0, frame.0, 1080.0, 640.0);
    let y = axis(origin.1, area.1, frame.1, 700.0, 480.0);
    Some(HomeBounds {
        origin: (x.0, y.0),
        size: (x.1, y.1),
        minimum: (x.2, y.2),
    })
}

/// Capture an explicit choice at launch; only a still-current consent and
/// an owned Core may schedule the one metadata query. No IO at all when off.
pub(crate) struct StartupUpdate(pub(crate) bool);

impl StartupUpdate {
    pub(crate) fn when_owned(
        &mut self,
        owned: bool,
        consent: impl FnOnce() -> Result<bool, ()>,
        request: impl FnOnce(),
    ) {
        if self.0 && owned {
            self.0 = false;
            if consent() == Ok(true) {
                request();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_update_never_contacts_network_when_off_or_revoked_and_is_once_only() {
        use std::cell::Cell;
        let calls = Cell::new(0);
        let send = || calls.set(calls.get() + 1);
        let mut off = StartupUpdate(false);
        off.when_owned(true, || panic!("fresh install must not probe"), send);
        for persisted in [Ok(false), Err(())] {
            let mut revoked = StartupUpdate(true);
            revoked.when_owned(true, || persisted, send);
        }
        let mut allowed = StartupUpdate(true);
        allowed.when_owned(false, || panic!("not owned"), send);
        assert_eq!(calls.get(), 0);
        allowed.when_owned(true, || Ok(true), send);
        allowed.when_owned(true, || Ok(true), send);
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn outer_bounds_respect_frame_dpi_taskbar_and_negative_monitor_origin() {
        let bounds = home_bounds((-1920, 0), (1920, 1040), 1.25, (20, 48)).unwrap();
        assert_eq!(
            bounds,
            HomeBounds {
                origin: (-1635, 83),
                size: (1330, 827),
                minimum: (780, 552),
            }
        );
        let tiny = home_bounds((0, 24), (540, 345), 1.5, (12, 30)).unwrap();
        assert_eq!(tiny.origin, (0, 24));
        assert_eq!(tiny.size, (528, 315));
        assert_eq!(tiny.minimum, tiny.size);
        assert!(home_bounds((0, 0), (0, 0), 1.0, (0, 0)).is_none());
        assert!(home_bounds((0, 0), (3, 3), f64::NAN, (0, 0)).is_none());
    }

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
