//! Pure planning and bounds helpers for the Windows backend.
//!
//! Kept free of Win32 types so the dimension, cursor-placement and drag-path
//! rules are unit-tested on every host, not only on Windows.

/// Maximum uncompressed 32-bpp BGRA capture buffer size (1 GiB). Stays below
/// `i32::MAX` and 32-bit `isize::MAX` so `BITMAPINFOHEADER::biSizeImage`,
/// signed pixel math and buffer allocation cannot overflow.
pub const MAX_CAPTURE_BYTES: u32 = 1 << 30;

/// Tightly packed 32-bpp BGRA byte length for positive `(w, h)` dimensions,
/// or `None` on non-positive inputs, arithmetic overflow, or sizes above
/// [`MAX_CAPTURE_BYTES`].
#[must_use]
pub fn checked_bgra_byte_len(w: i32, h: i32) -> Option<u32> {
    let w = u32::try_from(w).ok().filter(|&value| value > 0)?;
    let h = u32::try_from(h).ok().filter(|&value| value > 0)?;
    let bytes = w.checked_mul(h)?.checked_mul(4)?;
    (bytes <= MAX_CAPTURE_BYTES).then_some(bytes)
}

/// Logical `(width, height)` that `PrintWindow` renders into for a
/// DPI-virtualized window (`window_dpi` differs from the monitor's effective
/// DPI) when called from a per-monitor-aware thread. Returns `None` when no
/// rescale is needed, inputs are invalid, or the resulting buffer would
/// overflow or exceed [`MAX_CAPTURE_BYTES`].
#[must_use]
pub fn scale_logical_dims(
    w: i32,
    h: i32,
    window_dpi: u32,
    monitor_dpi: (u32, u32),
) -> Option<(i32, i32)> {
    let (mon_x, mon_y) = monitor_dpi;
    if w <= 0
        || h <= 0
        || window_dpi == 0
        || mon_x == 0
        || mon_y == 0
        || (window_dpi == mon_x && window_dpi == mon_y)
    {
        return None;
    }
    let scale = |value: i32, denominator: u32| -> Option<i32> {
        let numerator = u64::from(value as u32)
            .checked_mul(u64::from(window_dpi))?
            .checked_add(u64::from(denominator) / 2)?;
        i32::try_from((numerator / u64::from(denominator)).max(1)).ok()
    };
    let (logical_w, logical_h) = (scale(w, mon_x)?, scale(h, mon_y)?);
    checked_bgra_byte_len(logical_w, logical_h)?;
    (logical_w != w || logical_h != h).then_some((logical_w, logical_h))
}

/// Whether a valid cursor clip rectangle excludes `(x, y)`. An unavailable or
/// degenerate clip preserves the existing path.
#[must_use]
pub fn cursor_clip_excludes_point(clip: Option<(i32, i32, i32, i32)>, x: i32, y: i32) -> bool {
    let Some((left, top, right, bottom)) = clip else {
        return false;
    };
    if left >= right || top >= bottom {
        return false;
    }
    x < left || x >= right || y < top || y >= bottom
}

/// Whether the cursor read-back exactly matches the requested window-click
/// point. A missing or displaced pointer must refuse before any button event.
#[must_use]
pub fn cursor_placement_matches(expected: (i32, i32), actual: Option<(i32, i32)>) -> bool {
    actual == Some(expected)
}

/// Screen points a foreground drag moves through after the button press.
///
/// Returns `steps` evenly spaced points from `from` (exclusive) to `to`
/// (inclusive). When the first point is still inside the system drag rectangle
/// (`threshold`) and a lead point just past that rectangle lies strictly
/// before `to`, starts with that lead point and appends only subsequent evenly
/// spaced points strictly past it (skipping consecutive duplicates), so drag
/// recognition starts on the first move without jogging backward or repeating
/// points, while still ending at `to`. A drag too short to leave the rectangle
/// gets no lead point.
#[must_use]
pub fn drag_path(
    from: (i32, i32),
    to: (i32, i32),
    steps: usize,
    threshold: (i32, i32),
) -> Vec<(i32, i32)> {
    let steps = steps.max(1);
    let dx = f64::from(to.0) - f64::from(from.0);
    let dy = f64::from(to.1) - f64::from(from.1);
    let at = |t: f64| -> (i32, i32) {
        (
            (f64::from(from.0) + dx * t).round() as i32,
            (f64::from(from.1) + dy * t).round() as i32,
        )
    };
    let outside = |(x, y): (i32, i32)| -> bool {
        (f64::from(x) - f64::from(from.0)).abs() > f64::from(threshold.0)
            || (f64::from(y) - f64::from(from.1)).abs() > f64::from(threshold.1)
    };
    let lead = if outside(at(1.0 / steps as f64)) {
        None
    } else {
        let fraction = [(dx, threshold.0), (dy, threshold.1)]
            .into_iter()
            .filter(|(delta, _)| *delta != 0.0)
            .map(|(delta, limit)| (f64::from(limit) + 1.0) / delta.abs())
            .fold(f64::INFINITY, f64::min);
        (fraction < 1.0).then_some(fraction)
    };
    let mut path = Vec::with_capacity(steps + 1);
    if let Some(lead) = lead {
        path.push(at(lead));
        for index in 1..=steps {
            let t = index as f64 / steps as f64;
            if t > lead {
                let point = at(t);
                if path.last().copied() != Some(point) {
                    path.push(point);
                }
            }
        }
    } else {
        path.extend((1..=steps).map(|index| at(index as f64 / steps as f64)));
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_byte_len_accepts_valid_and_boundary_sizes() {
        assert_eq!(checked_bgra_byte_len(1, 1), Some(4));
        assert_eq!(checked_bgra_byte_len(1920, 1080), Some(1920 * 1080 * 4));
        assert_eq!(
            checked_bgra_byte_len(16_384, 16_384),
            Some(MAX_CAPTURE_BYTES)
        );
    }

    #[test]
    fn bgra_byte_len_rejects_non_positive_and_overflow() {
        for (w, h) in [
            (0, 1),
            (1, 0),
            (-1, 100),
            (100, -1),
            (i32::MIN, 1),
            (16_385, 16_384),
            (20_000, 20_000),
            (32_768, 32_768),
            (65_536, 65_537),
            (i32::MAX, 2),
        ] {
            assert_eq!(checked_bgra_byte_len(w, h), None, "{w}x{h}");
        }
    }

    #[test]
    fn logical_dims_scale_for_mismatched_dpi_within_bounds() {
        assert_eq!(
            scale_logical_dims(1100, 575, 96, (120, 120)),
            Some((880, 460))
        );
        assert_eq!(
            scale_logical_dims(800, 600, 144, (96, 96)),
            Some((1200, 900))
        );
        assert_eq!(
            scale_logical_dims(16_384, 16_384, 96, (192, 192)),
            Some((8_192, 8_192))
        );
        assert_eq!(
            scale_logical_dims(8_192, 8_192, 192, (96, 96)),
            Some((16_384, 16_384))
        );
        assert_eq!(scale_logical_dims(1080, 564, 120, (120, 120)), None);
        assert_eq!(scale_logical_dims(1, 1, 96, (384, 384)), None);
        assert_eq!(scale_logical_dims(0, 100, 96, (120, 120)), None);
        assert_eq!(scale_logical_dims(100, 100, 0, (120, 120)), None);
        assert_eq!(scale_logical_dims(100, 100, 96, (0, 120)), None);
    }

    #[test]
    fn logical_dims_reject_overflowing_upscales() {
        assert_eq!(scale_logical_dims(20_000, 20_000, 144, (96, 96)), None);
        assert_eq!(scale_logical_dims(16_384, 16_384, 288, (96, 96)), None);
        assert_eq!(scale_logical_dims(8_193, 8_192, 192, (96, 96)), None);
        assert_eq!(scale_logical_dims(65_536, 65_537, 144, (96, 96)), None);
        assert_eq!(scale_logical_dims(i32::MAX, 575, 192, (96, 96)), None);
        assert_eq!(scale_logical_dims(i32::MAX, 1, u32::MAX, (1, 1)), None);
    }

    #[test]
    fn cursor_clip_refuses_points_outside_a_valid_clip() {
        let clip = Some((-100, 20, 50, 120));
        assert!(!cursor_clip_excludes_point(clip, -100, 20));
        assert!(!cursor_clip_excludes_point(clip, 49, 119));
        assert!(cursor_clip_excludes_point(clip, -101, 20));
        assert!(cursor_clip_excludes_point(clip, 50, 20));
        assert!(cursor_clip_excludes_point(clip, 0, 120));
        assert!(!cursor_clip_excludes_point(Some((10, 20, 10, 30)), 1, 2));
        assert!(!cursor_clip_excludes_point(None, 1, 2));
    }

    #[test]
    fn cursor_placement_requires_an_exact_read_back() {
        assert!(cursor_placement_matches((-240, 80), Some((-240, 80))));
        assert!(!cursor_placement_matches((-240, 80), Some((-239, 80))));
        assert!(!cursor_placement_matches((-240, 80), Some((-240, 79))));
        assert!(!cursor_placement_matches((-240, 80), None));
    }

    #[test]
    fn drag_path_leaves_the_drag_rectangle_on_the_first_move() {
        assert_eq!(
            drag_path((0, 0), (100, 0), 4, (4, 4)),
            vec![(25, 0), (50, 0), (75, 0), (100, 0)]
        );
        let path = drag_path((-200, 10), (-100, 60), 50, (4, 4));
        assert_eq!(path.len(), 49);
        assert_eq!(path[0], (-195, 13));
        assert_eq!(path[1], (-194, 13));
        assert_eq!(*path.last().unwrap(), (-100, 60));
        assert!((path[0].0 + 200).abs() > 4 || (path[0].1 - 10).abs() > 4);
        for pair in path.windows(2) {
            assert!(
                pair[1].0 >= pair[0].0 && pair[1].1 >= pair[0].1 && pair[1] != pair[0],
                "path jogged backward or repeated a point: {pair:?}"
            );
        }
    }

    #[test]
    fn drag_path_lead_point_never_duplicates_a_step() {
        let exact = drag_path((0, 0), (100, 0), 40, (4, 4));
        assert_eq!(exact[0], (5, 0));
        assert_eq!(exact[1], (8, 0));
        assert_eq!(*exact.last().unwrap(), (100, 0));
        assert!(exact.windows(2).all(|pair| pair[0] != pair[1]));

        let rounded = drag_path((0, 0), (10, 0), 50, (4, 4));
        assert_eq!(
            rounded,
            vec![(5, 0), (6, 0), (7, 0), (8, 0), (9, 0), (10, 0)]
        );
    }

    #[test]
    fn drag_path_handles_extreme_coordinates_and_short_drags() {
        let path = drag_path((i32::MIN, 0), (i32::MAX, 0), 4, (i32::MAX, i32::MAX));
        assert_eq!(path[0], (0, 0));
        assert_eq!(*path.last().unwrap(), (i32::MAX, 0));
        assert!(path.windows(2).all(|pair| pair[1].0 > pair[0].0));

        assert_eq!(
            drag_path((5, 5), (8, 5), 3, (4, 4)),
            vec![(6, 5), (7, 5), (8, 5)]
        );
        assert_eq!(drag_path((5, 5), (5, 5), 2, (4, 4)), vec![(5, 5), (5, 5)]);
        assert_eq!(drag_path((0, 0), (0, -30), 0, (4, 4)), vec![(0, -30)]);
    }
}
