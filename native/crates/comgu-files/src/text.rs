//! Bounded UTF-8 text projection matching the approved-read text formatter.

use std::path::Path;

use crate::error::{ErrorKind, FileError, unsupported_text};

pub const DEFAULT_MAX_BYTES: usize = 256 * 1024;
pub const MAX_BYTES: usize = 512 * 1024;
pub const MAX_LINE_NUMBER: usize = 100_000_000;
const IMAGE_EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

pub(crate) struct TextProjection {
    pub(crate) numbered_text: String,
    pub(crate) charged_text_bytes: usize,
    pub(crate) first_line: usize,
    pub(crate) last_line: usize,
    pub(crate) total_lines: usize,
    pub(crate) has_more: bool,
}

pub(crate) fn validate_range(
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<(usize, Option<usize>), FileError> {
    let start = start_line.unwrap_or(1);
    if !(1..=MAX_LINE_NUMBER).contains(&start)
        || end_line.is_some_and(|end| !(start..=MAX_LINE_NUMBER).contains(&end))
    {
        return Err(FileError::new(
            ErrorKind::InvalidRange,
            "invalid text line range",
        ));
    }
    Ok((start, end_line))
}

pub(crate) fn validate_limit(max_bytes: Option<usize>) -> Result<usize, FileError> {
    let max = max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
    if !(1..=MAX_BYTES).contains(&max) {
        return Err(FileError::new(
            ErrorKind::InvalidLimit,
            "invalid text budget",
        ));
    }
    Ok(max)
}

pub(crate) fn is_image_extension(relative: &str) -> bool {
    Path::new(relative)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            IMAGE_EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        })
}

pub(crate) fn project_text(
    bytes: &[u8],
    start: usize,
    end: Option<usize>,
    max: usize,
) -> Result<TextProjection, FileError> {
    let raw = std::str::from_utf8(bytes).map_err(|_| unsupported_text())?;
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    if text.starts_with('\u{feff}')
        || text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return Err(unsupported_text());
    }

    let mut numbered = String::with_capacity(text.len().min(max) + 16);
    let mut charged = 0usize;
    let mut lines = 0usize;
    let mut last = start - 1;
    for line in text.split_terminator('\n') {
        lines += 1;
        if lines < start || end.is_some_and(|limit| lines > limit) {
            continue;
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        charged += line.len() + 1;
        let shown = if last < start {
            line.strip_prefix('\u{feff}').unwrap_or(line)
        } else {
            line
        };
        let prefix_len = decimal_len(lines) + 1;
        let separator = usize::from(last >= start);
        if charged > max || numbered.len() + separator + prefix_len + shown.len() > max {
            return Err(FileError::new(
                ErrorKind::TooLarge,
                "full text exceeds read budget",
            ));
        }
        if separator > 0 {
            numbered.push('\n');
        }
        push_usize(&mut numbered, lines);
        numbered.push('\t');
        numbered.push_str(shown);
        last = lines;
    }
    Ok(TextProjection {
        numbered_text: numbered,
        charged_text_bytes: charged,
        first_line: start,
        last_line: last,
        total_lines: lines,
        has_more: last < lines,
    })
}

fn decimal_len(mut value: usize) -> usize {
    let mut digits = 1;
    while value >= 10 {
        value /= 10;
        digits += 1;
    }
    digits
}

fn push_usize(out: &mut String, mut value: usize) {
    let mut buffer = [0u8; 20];
    let mut index = buffer.len();
    loop {
        index -= 1;
        buffer[index] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    if let Ok(text) = std::str::from_utf8(&buffer[index..]) {
        out.push_str(text);
    }
}
