//! Shared coordinate and frame helpers.
//!
//! Kept free of platform types so the AX frame filter and the
//! `coordinate_space` mapping are unit-tested on every host.

use crate::payload::CoordinateSpace;

/// Reject non-finite or non-positive accessibility frames before they are
/// serialized into a window-state result.
#[must_use]
pub fn finite_ax_frame(x: f64, y: f64, width: f64, height: f64) -> Option<(f64, f64, f64, f64)> {
    if !x.is_finite()
        || !y.is_finite()
        || !width.is_finite()
        || !height.is_finite()
        || width <= 0.0
        || height <= 0.0
    {
        return None;
    }
    Some((x, y, width, height))
}

/// Geometry of the last screenshot delivered for one session and target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureGeometry {
    pub origin_x: i32,
    pub origin_y: i32,
    pub source_width: u32,
    pub source_height: u32,
}

impl CaptureGeometry {
    /// Map a point read from an image of `space` dimensions into the driver's
    /// native coordinate space. Desktop targets add the capture origin;
    /// window targets stay window-local.
    #[must_use]
    pub fn map_point(&self, desktop: bool, x: f64, y: f64, space: CoordinateSpace) -> (f64, f64) {
        let mapped_x = x * f64::from(self.source_width) / space.width;
        let mapped_y = y * f64::from(self.source_height) / space.height;
        if desktop {
            (
                f64::from(self.origin_x) + mapped_x,
                f64::from(self.origin_y) + mapped_y,
            )
        } else {
            (mapped_x, mapped_y)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finite_ax_frame_rejects_non_finite_and_empty_frames() {
        assert_eq!(
            finite_ax_frame(-1440.0, -200.0, 120.0, 32.0),
            Some((-1440.0, -200.0, 120.0, 32.0))
        );
        for (x, y, w, h) in [
            (f64::NAN, 0.0, 10.0, 10.0),
            (0.0, f64::INFINITY, 10.0, 10.0),
            (0.0, 0.0, f64::NAN, 10.0),
            (0.0, 0.0, 10.0, f64::NEG_INFINITY),
            (0.0, 0.0, 0.0, 10.0),
            (0.0, 0.0, 10.0, -1.0),
        ] {
            assert_eq!(finite_ax_frame(x, y, w, h), None, "{x},{y},{w},{h}");
        }
    }

    #[test]
    fn coordinate_space_maps_desktop_and_window_points() {
        let desktop = CaptureGeometry {
            origin_x: -1920,
            origin_y: 0,
            source_width: 3840,
            source_height: 2160,
        };
        let space = CoordinateSpace {
            width: 1920.0,
            height: 1080.0,
        };
        assert_eq!(
            desktop.map_point(true, 100.0, 50.0, space),
            (-1720.0, 100.0)
        );
        assert_eq!(desktop.map_point(false, 100.0, 50.0, space), (200.0, 100.0));

        let window = CaptureGeometry {
            origin_x: 120,
            origin_y: 120,
            source_width: 800,
            source_height: 600,
        };
        let rescaled = CoordinateSpace {
            width: 400.0,
            height: 300.0,
        };
        assert_eq!(
            window.map_point(false, 100.0, 50.0, rescaled),
            (200.0, 100.0)
        );
        assert_eq!(
            window.map_point(true, 100.0, 50.0, rescaled),
            (320.0, 220.0)
        );
    }
}
