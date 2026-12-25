//! Pure bounded input and known-write-state checks for the dormant Windows edit
//! candidate and host wrapper. Built by Windows and existing workspace tests;
//! no platform I/O or authority.
pub(super) const MAX_BYTES: usize = 512 * 1024;

pub(super) fn plain_text(bytes: &[u8]) -> bool {
    bytes.len() <= MAX_BYTES
        && std::str::from_utf8(bytes).is_ok_and(|s| {
            !s.chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        })
}

pub(super) fn components(path: &str) -> Option<Vec<Vec<u16>>> {
    if path.encode_utf16().count() > 1023 {
        return None;
    }
    let mut names = Vec::new();
    for part in path.split('/') {
        if names.len() == 32
            || part.is_empty()
            || part.ends_with([' ', '.'])
            || part.chars().any(|c| {
                c.is_control() || matches!(c, '"' | '*' | '\\' | ':' | '<' | '>' | '?' | '|')
            })
        {
            return None;
        }
        let stem = part.split('.').next()?.to_ascii_uppercase();
        if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$")
            || ["COM", "LPT"].iter().any(|prefix| {
                stem.strip_prefix(prefix).is_some_and(|tail| {
                    tail.len() == 1 && tail.as_bytes()[0].is_ascii_digit()
                        || matches!(tail, "¹" | "²" | "³")
                })
            })
        {
            return None;
        }
        let wide: Vec<_> = part.encode_utf16().collect();
        if wide.len() > 255 {
            return None;
        }
        names.push(wide);
    }
    (!names.is_empty()).then_some(names)
}

pub(super) enum WriteFailure {
    Unknown,
    Prefix(usize),
    TruncateUnknown,
    FullAfter,
}
impl WriteFailure {
    pub(super) fn matches_known(&self, before: &[u8], after: &[u8], current: &[u8]) -> bool {
        let prefix = |n: usize| {
            n <= after.len()
                && current.len() == n.max(before.len())
                && current[..n] == after[..n]
                && current[n..] == before[n.min(before.len())..]
        };
        match self {
            Self::Unknown => false,
            Self::Prefix(n) => prefix(*n),
            Self::TruncateUnknown => prefix(after.len()) || current == after,
            Self::FullAfter => current == after,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn literal_components_and_known_partial_writes_are_bounded() {
        assert!(components("nested/note.txt").is_some());
        for bad in [
            "../note.txt",
            "a//b",
            "a/../b",
            "x:y",
            "a/b.",
            "a/b ",
            "COM1.log",
            "LPT¹.txt",
            r"a\b",
            "/absolute",
            "a/\0",
        ] {
            assert!(components(bad).is_none(), "{bad:?}");
        }
        assert!(WriteFailure::Prefix(2).matches_known(b"abcd", b"WXYZ", b"WXcd"));
        assert!(!WriteFailure::Prefix(2).matches_known(b"abcd", b"WXYZ", b"WXYd"));
        assert!(!WriteFailure::Unknown.matches_known(b"abcd", b"WXYZ", b"WXYZ"));
    }

    #[test]
    fn strict_text_and_every_failure_stage() {
        assert!(plain_text("ภาษาไทย text\r\n".as_bytes()));
        assert!(!plain_text(b"binary\0"));
        assert!(!plain_text(&[0xff]));
        assert!(!plain_text(&vec![b'a'; MAX_BYTES + 1]));
        assert!(WriteFailure::TruncateUnknown.matches_known(b"long-tail", b"short", b"shorttail"));
        assert!(WriteFailure::TruncateUnknown.matches_known(b"long-tail", b"short", b"short"));
        assert!(!WriteFailure::TruncateUnknown.matches_known(b"long-tail", b"short", b"shortTAIL"));
        assert!(WriteFailure::FullAfter.matches_known(b"long", b"new", b"new"));
        assert!(!WriteFailure::FullAfter.matches_known(b"long", b"new", b"newg"));
    }
}
