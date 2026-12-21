#![forbid(unsafe_code)]
#![cfg(target_os = "linux")]
//! One-owner, bounded full UTF-8 text projection over a previously approved
//! Linux directory descriptor. No MCP/IPC integration, root opening or probes.

use std::{error::Error, fmt, path::Path};

use comgu_approved_read::{ApprovedRoot, ReadError};

pub const DEFAULT_MAX_BYTES: usize = 256 * 1024;
pub const MAX_BYTES: usize = 512 * 1024;
const MAX_VIRTUAL_PATH_BYTES: usize = 4096;
const IMAGE_EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFailure {
    InvalidAlias,
    InvalidLimit,
    PathDenied,
    NotFound,
    AccessDenied,
    NotRegular,
    TooLarge,
    UnsupportedText,
    Unavailable,
    ReadFailed,
}

impl fmt::Display for ReadFailure {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::InvalidAlias => "invalid approved root alias",
            Self::InvalidLimit => "invalid text budget",
            Self::PathDenied => "request is not a supported path in the approved root",
            Self::NotFound => "file not found",
            Self::AccessDenied => "file access denied",
            Self::NotRegular => "only single-link regular files are supported",
            Self::TooLarge => "full text exceeds read budget",
            Self::UnsupportedText => "file is outside the supported UTF-8 text subset",
            Self::Unavailable => "approved-root read is unavailable",
            Self::ReadFailed => "file read failed",
        })
    }
}

impl Error for ReadFailure {}

impl From<ReadError> for ReadFailure {
    fn from(error: ReadError) -> Self {
        match error {
            ReadError::InvalidRoot | ReadError::Unavailable => Self::Unavailable,
            ReadError::InvalidRelativePath => Self::PathDenied,
            ReadError::InvalidLimit => Self::InvalidLimit,
            ReadError::NotFound => Self::NotFound,
            ReadError::Denied => Self::AccessDenied,
            ReadError::NotSingleLinkRegular => Self::NotRegular,
            ReadError::TooLarge => Self::TooLarge,
            ReadError::ReadFailed => Self::ReadFailed,
        }
    }
}

/// Holds the already-vetted descriptor capability and its config alias. It
/// does not create or re-open roots and is not a caller/scope decision.
pub struct BoundTextRoot {
    approved: ApprovedRoot,
    alias: String,
}

pub struct TextSection {
    /// Configured virtual alias plus the already validated literal suffix.
    /// Never the descriptor's native path or contents inferred from metadata.
    pub virtual_path: String,
    pub numbered_text: String,
    pub file_bytes: usize,
    pub charged_text_bytes: usize,
    pub first_line: usize,
    pub last_line: usize,
    pub total_lines: usize,
}

impl fmt::Debug for TextSection {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("TextSection([redacted])")
    }
}

impl BoundTextRoot {
    /// Only trusted owner code that has already determined authorization
    /// may associate a configured alias and existing approved descriptor.
    pub fn new(approved: ApprovedRoot, alias: &str) -> Result<Self, ReadFailure> {
        if !valid_alias(alias) {
            return Err(ReadFailure::InvalidAlias);
        }
        Ok(Self {
            approved,
            alias: alias.to_owned(),
        })
    }

    /// One full read, no range/default working directory/glob/native-path
    /// inference. Charges both pre-numbering and numbered bytes; returns no
    /// data on any overflow, type error or unsupported text. The owner must
    /// still check the current granted operation/scope at request and delivery.
    pub fn read_full(
        &self,
        virtual_path: &str,
        max_bytes: Option<usize>,
    ) -> Result<TextSection, ReadFailure> {
        let max = max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
        if !(1..=MAX_BYTES).contains(&max) {
            return Err(ReadFailure::InvalidLimit);
        }
        let relative = self.relative_to_bound_root(virtual_path)?;
        if Path::new(relative)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                IMAGE_EXTENSIONS
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(ext))
            })
        {
            return Err(ReadFailure::UnsupportedText);
        }
        // Only the reviewed descriptor-relative primitive may touch the
        // filesystem. File/identity checks and the byte cap remain its own.
        let bytes = self.approved.read_bounded(relative, max)?;
        let raw = std::str::from_utf8(&bytes).map_err(|_| ReadFailure::UnsupportedText)?;
        let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        if text.starts_with('\u{feff}')
            || text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err(ReadFailure::UnsupportedText);
        }

        let mut numbered = String::new();
        let mut charged = 0;
        let mut lines = 0;
        for line in text.split_terminator('\n') {
            lines += 1;
            // The pinned UTF-8 backend strips one trailing CR on each
            // logical row, including an unterminated row at EOF.
            let line = line.strip_suffix('\r').unwrap_or(line);
            charged += line.len() + 1;
            let prefix = format!("{lines}\t");
            let separator = usize::from(lines > 1);
            if charged > max || numbered.len() + separator + prefix.len() + line.len() > max {
                return Err(ReadFailure::TooLarge);
            }
            if separator > 0 {
                numbered.push('\n');
            }
            numbered.push_str(&prefix);
            numbered.push_str(line);
        }
        Ok(TextSection {
            virtual_path: format!("/{}/{relative}", self.alias),
            numbered_text: numbered,
            file_bytes: bytes.len(),
            charged_text_bytes: charged,
            first_line: 1,
            last_line: lines,
            total_lines: lines,
        })
    }

    fn relative_to_bound_root<'a>(&self, virtual_path: &'a str) -> Result<&'a str, ReadFailure> {
        if virtual_path.len() > MAX_VIRTUAL_PATH_BYTES
            || virtual_path
                .chars()
                .any(|c| c.is_control() || matches!(c, '\\' | '*' | '?'))
        {
            return Err(ReadFailure::PathDenied);
        }
        let (alias, relative) = virtual_path
            .strip_prefix('/')
            .and_then(|path| path.split_once('/'))
            .ok_or(ReadFailure::PathDenied)?;
        if !alias.eq_ignore_ascii_case(&self.alias)
            || relative
                .split('/')
                .any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(ReadFailure::PathDenied);
        }
        Ok(relative)
    }
}

fn valid_alias(alias: &str) -> bool {
    if !(1..=32).contains(&alias.len()) || alias == "skills" {
        return false;
    }
    let a = alias.as_bytes();
    let alnum = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    alnum(a[0])
        && a.iter()
            .copied()
            .all(|b| alnum(b) || matches!(b, b'.' | b'_' | b'-'))
}
