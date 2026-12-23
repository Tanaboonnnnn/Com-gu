//! Line-sequence matching, ported from `seek-sequence.ts` (`seek_sequence.rs`).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpdateMode {
    /// Historical behavior: normalize updated files to LF with a trailing newline.
    NormalizeToLf,
    /// Preserve existing line endings and use the file's preferred ending for new lines.
    PreserveLineEndings,
}

/// Find `pattern` within `lines` at or after `start`.
///
/// Matches are attempted with decreasing strictness: exact, trailing whitespace
/// ignored, leading and trailing whitespace ignored, then common Unicode
/// punctuation normalized to ASCII.
pub(crate) fn seek_sequence(
    lines: &[String],
    pattern: &[String],
    start: usize,
    eof: bool,
    update_mode: UpdateMode,
) -> Option<usize> {
    if pattern.is_empty() {
        return Some(start);
    }
    if pattern.len() > lines.len() {
        return None;
    }
    let search_start = if eof && lines.len() >= pattern.len() {
        let eof_start = lines.len() - pattern.len();
        match update_mode {
            UpdateMode::NormalizeToLf => eof_start,
            UpdateMode::PreserveLineEndings => eof_start.max(start),
        }
    } else {
        start
    };
    let last = lines.len() - pattern.len();
    if search_start > last {
        return None;
    }
    let scan = |matches: &dyn Fn(&str, &str) -> bool| -> Option<usize> {
        for index in search_start..=last {
            let mut ok = true;
            for offset in 0..pattern.len() {
                if !matches(&lines[index + offset], &pattern[offset]) {
                    ok = false;
                    break;
                }
            }
            if ok {
                return Some(index);
            }
        }
        None
    };
    if let Some(index) = scan(&|line, pattern_line| line == pattern_line) {
        return Some(index);
    }
    if let Some(index) = scan(&|line, pattern_line| line.trim_end() == pattern_line.trim_end()) {
        return Some(index);
    }
    if let Some(index) = scan(&|line, pattern_line| line.trim() == pattern_line.trim()) {
        return Some(index);
    }
    scan(&|line, pattern_line| normalise(line) == normalise(pattern_line))
}

fn normalise(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.trim().chars() {
        let mapped = match ch {
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}'
            | '\u{2212}' => '-',
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => '\'',
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => '"',
            '\u{00A0}' | '\u{2002}' | '\u{2003}' | '\u{2004}' | '\u{2005}' | '\u{2006}'
            | '\u{2007}' | '\u{2008}' | '\u{2009}' | '\u{200A}' | '\u{202F}' | '\u{205F}'
            | '\u{3000}' => ' ',
            other => other,
        };
        out.push(mapped);
    }
    out
}
