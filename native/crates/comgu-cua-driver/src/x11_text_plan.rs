//! Pure X11 keyboard-mapping lookup and non-ASCII typing plan.
//!
//! Kept free of X11 I/O so the keycode lookup, spare-keycode selection,
//! ASCII/non-ASCII boundary pacing and remap-settle rules are unit-tested on
//! every host, not only on Linux.

/// First valid X11 keycode (X reserves 0..=7; keycode 8 is evdev
/// `KEY_RESERVED` and is never borrowed as a spare).
pub const MIN_KEYCODE: u8 = 8;

/// Keycode a virtual keyboard taps to warm up; never borrowed as a spare.
pub const WARM_UP_X_KEYCODE: u8 = 248;

/// Unicode keysyms are the codepoint with this bit set (X11 keysym encoding).
const UNICODE_KEYSYM_BASE: u32 = 0x0100_0000;

/// Base inter-key delay used when paced typing is active.
pub const KEY_DELAY_MS: u64 = 10;

/// Minimum time to wait after a `ChangeKeyboardMapping` remap before sending
/// the first key bound to it.
pub const SPARE_BIND_SETTLE_MS: u64 = 50;

/// How long a borrowed keycode stays bound after the last key on it, so a
/// client that looks the keymap up asynchronously still sees the symbol.
pub const SPARE_KEYCODE_IDLE_MS: u64 = 150;

/// Minimum quiet gap at a transition between plain in-map ASCII keys and
/// non-ASCII (or borrowed-keycode) keys, so an input method cannot reorder a
/// non-ASCII commit ahead of an in-flight ASCII key.
pub const NON_ASCII_BOUNDARY_SETTLE_MS: u64 = 100;

/// Keysym for a typed character: Latin-1 keysyms are the codepoint,
/// everything above is the Unicode keysym; `\n` and `\r` become Return and
/// `\t` becomes Tab.
#[must_use]
pub fn keysym_for_char(ch: char) -> u32 {
    match ch {
        '\n' | '\r' => 0xff0d,
        '\t' => 0xff09,
        c if (c as u32) < 0x100 => c as u32,
        c => UNICODE_KEYSYM_BASE | c as u32,
    }
}

/// Whether `keycode` may be borrowed: every keysym slot is NoSymbol (0), and
/// it is neither the reserved keycode 8 nor the warm-up keycode.
#[must_use]
pub fn is_spare_keycode(keycode: usize, keysyms: &[u32]) -> bool {
    keycode > usize::from(MIN_KEYCODE)
        && keycode != usize::from(WARM_UP_X_KEYCODE)
        && keysyms.iter().all(|&sym| sym == 0)
}

/// Find the keycode that emits `keysym` in column 0 (unshifted) or column 1
/// (Shift). Higher columns (AltGr / secondary groups) are ignored because
/// key-event typing only drives Shift.
#[must_use]
pub fn lookup_keycode_shift(
    first_keycode: u8,
    per: u8,
    keysyms: &[u32],
    keysym: u32,
) -> Option<(u8, bool)> {
    let per = usize::from(per);
    if per == 0 {
        return None;
    }
    let mut shifted = None;
    for (row, syms) in keysyms.chunks_exact(per).enumerate() {
        let keycode = u16::from(first_keycode).checked_add(row as u16)?;
        if keycode > u16::from(u8::MAX) {
            break;
        }
        let keycode = keycode as u8;
        if syms.first() == Some(&keysym) {
            return Some((keycode, false));
        }
        if per > 1 && shifted.is_none() && syms.get(1) == Some(&keysym) {
            shifted = Some((keycode, true));
        }
    }
    shifted
}

/// All borrowable spare keycodes in ascending order.
#[must_use]
pub fn available_spare_keycodes(first_keycode: u8, per: u8, keysyms: &[u32]) -> Vec<u8> {
    let per = usize::from(per);
    if per == 0 {
        return Vec::new();
    }
    keysyms
        .chunks_exact(per)
        .enumerate()
        .filter_map(|(row, syms)| {
            let keycode = usize::from(first_keycode).checked_add(row)?;
            if is_spare_keycode(keycode, syms) {
                u8::try_from(keycode).ok()
            } else {
                None
            }
        })
        .collect()
}

/// Choose one spare keycode, preferring the highest available.
#[must_use]
pub fn select_spare_keycode(spares: &[u8]) -> Option<u8> {
    spares.iter().copied().max()
}

/// One resolved character in original text order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlannedKey {
    pub ch: char,
    pub keysym: u32,
    /// Existing keycode and Shift requirement, or `None` when the keysym must
    /// be bound to a borrowed spare keycode.
    pub in_map: Option<(u8, bool)>,
    /// True when the character is non-ASCII or uses a borrowed keycode.
    pub extended: bool,
    /// True when this key crosses between plain in-map ASCII and extended.
    pub boundary_before: bool,
}

/// Plan the keys for `text` against the current keyboard mapping. `\r` is
/// skipped (matching the existing typing behaviour); every other character is
/// resolved to an existing keycode or marked for a borrowed spare keycode.
#[must_use]
pub fn plan_text(text: &str, first_keycode: u8, per: u8, keysyms: &[u32]) -> Vec<PlannedKey> {
    let mut plan: Vec<PlannedKey> = Vec::new();
    let mut previous_extended: Option<bool> = None;
    for ch in text.chars() {
        if ch == '\r' {
            continue;
        }
        let keysym = keysym_for_char(ch);
        let in_map = lookup_keycode_shift(first_keycode, per, keysyms, keysym);
        let extended = in_map.is_none() || !ch.is_ascii();
        let boundary_before = previous_extended.is_some_and(|previous| previous != extended);
        plan.push(PlannedKey {
            ch,
            keysym,
            in_map,
            extended,
            boundary_before,
        });
        previous_extended = Some(extended);
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn us_layout() -> (u8, u8, Vec<u32>) {
        // Minimal US-like mapping: keycode 8 is reserved, 9..=12 hold a/b/c/d,
        // 13..=15 are spare, 16..=18 hold e/g/r, 248 is the warm-up keycode.
        let first = 8u8;
        let per = 4u8;
        let mut keysyms = vec![0u32; 256 * usize::from(per)];
        let set = |keysyms: &mut Vec<u32>, keycode: usize, col0: u32, col1: u32| {
            let base = (keycode - usize::from(first)) * usize::from(per);
            keysyms[base] = col0;
            keysyms[base + 1] = col1;
        };
        set(&mut keysyms, 9, 0x61, 0x41); // a / A
        set(&mut keysyms, 10, 0x62, 0x42); // b / B
        set(&mut keysyms, 11, 0x63, 0x43); // c / C
        set(&mut keysyms, 12, 0x64, 0x44); // d / D
        set(&mut keysyms, 16, 0x65, 0x45); // e / E
        set(&mut keysyms, 17, 0x67, 0x47); // g / G
        set(&mut keysyms, 18, 0x72, 0x52); // r / R
        set(&mut keysyms, 36, 0xff0d, 0xff0d); // Return
        set(&mut keysyms, 37, 0xff09, 0xff09); // Tab
        set(&mut keysyms, 50, 0xffe1, 0xffe1); // Shift_L
        (first, per, keysyms)
    }

    #[test]
    fn keysyms_follow_x11_convention() {
        assert_eq!(keysym_for_char('a'), 0x61);
        assert_eq!(keysym_for_char('\n'), 0xff0d);
        assert_eq!(keysym_for_char('\t'), 0xff09);
        assert_eq!(keysym_for_char('\u{00e9}'), 0xe9);
        assert_eq!(keysym_for_char('\u{20ac}'), 0x0100_20ac);
    }

    #[test]
    fn lookup_prefers_unshifted_and_falls_back_to_shift() {
        let (first, per, keysyms) = us_layout();
        assert_eq!(
            lookup_keycode_shift(first, per, &keysyms, 0x61),
            Some((9, false))
        );
        assert_eq!(
            lookup_keycode_shift(first, per, &keysyms, 0x41),
            Some((9, true))
        );
        assert_eq!(
            lookup_keycode_shift(first, per, &keysyms, 0xff0d),
            Some((36, false))
        );
        assert_eq!(lookup_keycode_shift(first, per, &keysyms, 0x20ac), None);
    }

    #[test]
    fn spare_selection_skips_reserved_warm_up_and_used_keycodes() {
        let (first, per, keysyms) = us_layout();
        let spares = available_spare_keycodes(first, per, &keysyms);
        assert!(!spares.contains(&8));
        assert!(!spares.contains(&248));
        assert!(!spares.contains(&9));
        assert!(spares.contains(&13));
        assert_eq!(select_spare_keycode(&spares), Some(255));
        assert_eq!(select_spare_keycode(&[]), None);
    }

    #[test]
    fn plan_uses_in_map_ascii_and_borrows_only_missing_keysyms() {
        let (first, per, keysyms) = us_layout();
        let plan = plan_text("aB\u{00e9}\n", first, per, &keysyms);
        assert_eq!(plan.len(), 4);
        assert_eq!(plan[0].in_map, Some((9, false)));
        assert!(!plan[0].extended);
        assert!(!plan[0].boundary_before);
        assert_eq!(plan[1].in_map, Some((10, true)));
        assert!(!plan[1].extended);
        assert!(!plan[1].boundary_before);
        assert_eq!(plan[2].in_map, None);
        assert!(plan[2].extended);
        assert!(plan[2].boundary_before);
        assert_eq!(plan[3].in_map, Some((36, false)));
        assert!(plan[3].boundary_before);
    }

    #[test]
    fn plan_marks_boundaries_between_ascii_and_non_ascii_runs() {
        let (first, per, keysyms) = us_layout();
        let plan = plan_text("Gr\u{00f6}\u{00df}e", first, per, &keysyms);
        let flags: Vec<bool> = plan.iter().map(|key| key.boundary_before).collect();
        assert_eq!(flags, vec![false, false, true, false, true]);
        assert!(plan[2].extended && plan[3].extended);
        assert!(!plan[4].extended);
        assert!(plan_text("ab\r\n", first, per, &keysyms).len() == 3);
    }
}
