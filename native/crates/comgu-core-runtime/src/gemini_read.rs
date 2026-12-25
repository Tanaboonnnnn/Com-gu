//! The v4 Gemini workspace read is intentionally narrower than ChatGPT read:
//! regular UTF-8 or BOM-marked UTF-16 text only, no image decoding or directory listings, raw edit
//! digest when the entire bounded file is available, and a 48 KiB text page.

use comgu_core_backend::{ReadArgs, format_bytes, format_iso_ms};
use comgu_files::{
    ApprovedRoots, EntryKind, ErrorKind, FileEngine, GLOB_SCAN_LIMIT, GlobTruncation,
    MAX_GLOB_MATCHES, ReadBytesRequest, has_glob, is_image_extension,
};
use comgu_gemini_gateway::crypto::digest_hex;
use comgu_mcp_server::ToolOutcome;
use std::borrow::Cow;
use std::fmt::Write;
use std::sync::Arc;

pub(crate) const PAGE_BYTES: usize = 48 * 1024;
// The native binary-file reader has a broader 16 MiB ceiling. Keep the
// Gemini read adapter's deliberately narrower raw-file limit explicit.
// v4 could stream ranges beyond 512 KiB without an edit digest; that has not
// been restored here. Never emit a digest over only a prefix.
const MAX_WORKSPACE_FILE_BYTES: usize = 512 * 1024;
const MAX_TARGETS: usize = 40;
// Keep room for the end-of-call pagination note and separators. The whole
// returned text (including headers/digests, errors and glob notes) fits PAGE_BYTES.
const END_NOTE: &str = "\n\n(output cap reached; read the remaining paths in another call)";

pub(crate) fn execute(engine: &FileEngine<Arc<ApprovedRoots>>, args: &ReadArgs) -> ToolOutcome {
    let start = args.start_line.unwrap_or(1);
    if args.end_line.is_some_and(|end| end < start) {
        return ToolOutcome::error("invalid text line range");
    }
    let mut targets = Vec::new();
    let mut notes = Vec::new();
    for requested in &args.paths {
        if targets.len() >= MAX_TARGETS {
            notes.push(format!("(stopped expanding at {MAX_TARGETS} paths)"));
            break;
        }
        if !has_glob(requested) {
            targets.push(requested.clone());
            continue;
        }
        let expanded = match engine.expand_glob(requested) {
            Ok(expanded) => expanded,
            Err(error) => return ToolOutcome::error(error.message()),
        };
        if expanded.matches.is_empty() {
            notes.push(match expanded.truncated {
                Some(GlobTruncation::Scan) => format!(
                    "{requested}: glob scan stopped after {GLOB_SCAN_LIMIT} entries before finding a match; narrow the pattern or start from a deeper folder"
                ),
                _ => format!("{requested}: no matches"),
            });
            continue;
        }
        targets.extend(
            expanded
                .matches
                .into_iter()
                .take(MAX_TARGETS - targets.len()),
        );
        match expanded.truncated {
            Some(GlobTruncation::Matches) => notes.push(format!(
                "{requested}: more than {MAX_GLOB_MATCHES} matches, narrow the pattern"
            )),
            Some(GlobTruncation::Scan) => notes.push(format!(
                "{requested}: glob scan stopped after {GLOB_SCAN_LIMIT} entries; more matches may exist, narrow the pattern or start from a deeper folder"
            )),
            None => {}
        }
    }
    if targets.len() > 1 && (args.start_line.is_some() || args.end_line.is_some()) {
        notes.push(format!(
            "(start_line/end_line applied to each of the {} files this call resolved to; every header states the lines actually returned)",
            targets.len()
        ));
    }

    let mut text = String::new();
    let mut successes = 0;
    let mut clipped = false;
    for target in &targets {
        let room =
            (PAGE_BYTES - END_NOTE.len()).saturating_sub(text.len() + separator_bytes(&text));
        // A file header, digest and at least one line need time/space. Do not
        // read further paths with almost no remaining output budget.
        if room < 256 {
            clipped = true;
            break;
        }
        let section = match read_one(engine, target, start, args.end_line, args.max_bytes, room) {
            Ok(section) => {
                successes += 1;
                section
            }
            Err(message) => format!("--- {target} — ERROR ---\n{message}"),
        };
        if !append(&mut text, &section) {
            clipped = true;
            break;
        }
    }
    for note in notes {
        if !append(&mut text, &note) {
            clipped = true;
            break;
        }
    }
    if clipped {
        text.push_str(END_NOTE);
    }
    if text.is_empty() {
        text.push_str("Nothing to read.");
    }
    if successes == 0 && !targets.is_empty() {
        ToolOutcome::error(text)
    } else {
        ToolOutcome::text(text)
    }
}

fn separator_bytes(text: &str) -> usize {
    if text.is_empty() { 0 } else { 2 }
}

fn append(text: &mut String, section: &str) -> bool {
    if text.len() + separator_bytes(text) + section.len() + END_NOTE.len() > PAGE_BYTES {
        return false;
    }
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(section);
    true
}

/// Decode only valid Unicode; never allow a lossy decoder to hide malformed
/// bytes or an incomplete code unit. UTF-16 requires an explicit BOM as in v4.
fn decode_text(bytes: &[u8]) -> Result<Cow<'_, str>, String> {
    let refused = || "This workspace connector reads text only.".to_owned();
    if let Some(payload) = bytes
        .strip_prefix(&[0xff, 0xfe])
        .or_else(|| bytes.strip_prefix(&[0xfe, 0xff]))
    {
        let chunks = payload.chunks_exact(2);
        if !chunks.remainder().is_empty() {
            return Err(refused());
        }
        let little_endian = bytes[0] == 0xff;
        let units: Vec<u16> = chunks
            .map(|chunk| {
                let pair = [chunk[0], chunk[1]];
                if little_endian {
                    u16::from_le_bytes(pair)
                } else {
                    u16::from_be_bytes(pair)
                }
            })
            .collect();
        return String::from_utf16(&units)
            .map(Cow::Owned)
            .map_err(|_| refused());
    }
    let raw = std::str::from_utf8(bytes).map_err(|_| refused())?;
    Ok(Cow::Borrowed(raw.strip_prefix('\u{feff}').unwrap_or(raw)))
}

fn read_one(
    engine: &FileEngine<Arc<ApprovedRoots>>,
    target: &str,
    start: usize,
    end: Option<usize>,
    max_bytes: Option<usize>,
    room: usize,
) -> Result<String, String> {
    let metadata = engine
        .metadata(target)
        .map_err(|error| error.message().to_owned())?;
    match metadata.kind {
        EntryKind::Directory => {
            return Err(
                "This workspace reads text files, not directories. Use find if enabled.".into(),
            );
        }
        EntryKind::Other => {
            return Err("This workspace connector reads regular text files only.".into());
        }
        EntryKind::File => {}
    }
    if is_image_extension(&metadata.virtual_path) {
        return Err("This workspace connector reads text only.".into());
    }
    // Use FileEngine's canonical path and opened-handle checks; impose our
    // smaller raw-file bound on the actual read, not only on preflight metadata.
    let file = engine
        .read_bytes(ReadBytesRequest::new(target, MAX_WORKSPACE_FILE_BYTES))
        .map_err(|error| {
            if error.kind() == ErrorKind::TooLarge {
                "This workspace connector refuses files larger than 512 KiB.".to_owned()
            } else {
                error.message().to_owned()
            }
        })?;
    if is_image_extension(&file.virtual_path) {
        return Err("This workspace connector reads text only.".into());
    }
    let plain = decode_text(&file.bytes)?;
    if plain.starts_with('\u{feff}')
        || plain
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return Err("This workspace connector reads text only.".into());
    }

    let digest = digest_hex(&file.bytes);
    let total_lines = plain.split_terminator('\n').count();
    let size = format_bytes(file.bytes.len() as u64);
    let modified = format_iso_ms(file.metadata.modified_ms);
    let header = |last| {
        let range = if last < start {
            format!("no lines in that range; the file has {total_lines}")
        } else {
            format!("lines {start}-{last} of {total_lines}")
        };
        format!(
            "--- {} — {range}, {size}, modified {modified} ---\nsha256: {digest}",
            file.virtual_path
        )
    };
    // The body is charged for its actual numbered UTF-8 text. Reserve a
    // conservative fixed margin for changing line numbers and paging text.
    let header_bytes = header(total_lines.max(start))
        .len()
        .max(header(start - 1).len());
    let body_room = room
        .checked_sub(header_bytes + 96)
        .ok_or_else(|| "Response budget is too small for this file header.".to_owned())?;
    let budget = max_bytes.unwrap_or(PAGE_BYTES).min(body_room);
    let mut body = String::new();
    let mut last = start - 1;
    let mut truncated = false;
    for (index, line) in plain.split_terminator('\n').enumerate() {
        let number = index + 1;
        if number < start {
            continue;
        }
        if end.is_some_and(|end| number > end) {
            break;
        }
        let rendered = format!("{}\t{}", number, line.strip_suffix('\r').unwrap_or(line));
        if body.len() + rendered.len() + 1 > budget {
            if last < start {
                return Err(format!(
                    "Line {number} exceeds this read's {budget}-byte budget. The workspace limit is 48 KiB. Use shorter lines or a different range."
                ));
            }
            truncated = true;
            break;
        }
        body.push('\n');
        body.push_str(&rendered);
        last = number;
    }
    let mut result = header(last);
    result.push_str(&body);
    if truncated {
        let _ = write!(
            result,
            "\n(output cap reached; continue with start_line={})",
            last + 1
        );
    } else if last >= start && last < total_lines {
        let _ = write!(
            result,
            "\n(more lines follow — continue from line {})",
            last + 1
        );
    }
    Ok(result)
}
