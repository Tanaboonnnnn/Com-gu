//! `read` tool execution over the approved-root File engine.
//!
//! One requested path produces one section, matching the v4.1.7 `readOne`
//! shapes: a directory is listed one level deep (needs Browse), a text file
//! comes back as numbered lines with a header (needs Read), metadata-only
//! answers when Read is off, and anything else is refused with the engine's
//! path-free message. Images and binaries are not decoded here; the engine
//! refuses them explicitly.

use std::sync::Arc;

use comgu_files::{
    ApprovedRoots, DEFAULT_LIST_ENTRIES, DEFAULT_MAX_BYTES, EntryKind, ErrorKind, FileEngine,
    FileMetadata, ListRequest, MAX_BYTES, ReadRequest, ReadResult,
};
use comgu_mcp_server::{LiveContext, ToolOutcome};

use crate::args::ReadArgs;
use crate::format::{format_bytes, format_file_info, format_iso_ms};

pub(crate) struct Section {
    pub(crate) text: String,
    pub(crate) bytes: usize,
}

pub(crate) fn execute_read(
    engine: &FileEngine<Arc<ApprovedRoots>>,
    args: &ReadArgs,
    live: LiveContext,
) -> ToolOutcome {
    let ranged = args.start_line.is_some() || args.end_line.is_some();
    let mut sections: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    if args.paths.len() > 1 && ranged {
        notes.push(format!(
            "(start_line/end_line applied to each of the {} files this call resolved to; every header states the lines actually returned)",
            args.paths.len()
        ));
    }
    let mut remaining = MAX_BYTES;
    let mut failures = 0usize;
    for target in &args.paths {
        if remaining == 0 {
            sections
                .push("(output cap reached; read the remaining paths in another call)".to_owned());
            break;
        }
        let max_bytes = args.max_bytes.unwrap_or(DEFAULT_MAX_BYTES).min(remaining);
        match read_one(
            engine,
            target,
            args.start_line,
            args.end_line,
            max_bytes,
            live,
        ) {
            Ok(section) => {
                remaining = remaining.saturating_sub(section.bytes);
                sections.push(section.text);
            }
            Err(message) => {
                failures += 1;
                sections.push(format!("--- {target} — ERROR ---\n{message}"));
            }
        }
    }
    let mut text = sections.join("\n\n");
    if !notes.is_empty() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&notes.join("\n\n"));
    }
    if !args.paths.is_empty() && failures == args.paths.len() {
        return ToolOutcome::error(if text.is_empty() {
            "Nothing could be read.".to_owned()
        } else {
            text
        });
    }
    if text.is_empty() {
        return ToolOutcome::text("Nothing to read.");
    }
    ToolOutcome::text(text)
}

fn read_one(
    engine: &FileEngine<Arc<ApprovedRoots>>,
    target: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
    max_bytes: usize,
    live: LiveContext,
) -> Result<Section, String> {
    if live.capabilities.read {
        match engine.read(ReadRequest {
            path: target.to_owned(),
            start_line,
            end_line,
            max_bytes: Some(max_bytes),
        }) {
            Ok(read) => return Ok(render_read(read)),
            Err(error) if error.kind() == ErrorKind::NotRegular => {}
            Err(error) => return Err(error.message().to_owned()),
        }
    }
    let meta = engine
        .metadata(target)
        .map_err(|error| error.message().to_owned())?;
    match meta.kind {
        EntryKind::Directory => read_directory(engine, target, &meta, live),
        EntryKind::File => read_file(engine, target, &meta, start_line, end_line, max_bytes, live),
        EntryKind::Other => {
            let text = format!(
                "--- {} ---\n{}\nNot a regular file, so there is nothing to read.",
                meta.virtual_path,
                format_file_info(&meta)
            );
            let bytes = text.len();
            Ok(Section { text, bytes })
        }
    }
}

fn read_directory(
    engine: &FileEngine<Arc<ApprovedRoots>>,
    target: &str,
    meta: &FileMetadata,
    live: LiveContext,
) -> Result<Section, String> {
    if !live.capabilities.browse {
        let text = format!(
            "--- {} ---\nTOOL_DISABLED: listing folders needs the Browse folders permission.",
            meta.virtual_path
        );
        return Ok(Section { text, bytes: 0 });
    }
    let listing = engine
        .list(ListRequest::new(target))
        .map_err(|error| error.message().to_owned())?;
    if listing.entries.is_empty() {
        let text = format!("--- {} — empty folder ---", listing.virtual_path);
        let bytes = text.len();
        return Ok(Section { text, bytes });
    }
    let body = listing
        .entries
        .iter()
        .map(|entry| {
            let kind = match entry.kind {
                EntryKind::Directory => "d",
                EntryKind::File => "f",
                EntryKind::Other => "?",
            };
            let size = entry
                .bytes
                .map(|bytes| format!("  {}", format_bytes(bytes)))
                .unwrap_or_default();
            let name = entry
                .virtual_path
                .strip_prefix(&listing.virtual_path)
                .and_then(|rest| rest.strip_prefix('/'))
                .unwrap_or(&entry.name);
            format!("{kind} {name}{size}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let note = if listing.truncated {
        format!(
            "\n(stopped at {DEFAULT_LIST_ENTRIES} entries — read a subfolder, or use a glob such as {}/**/*.ts)",
            listing.virtual_path
        )
    } else {
        String::new()
    };
    let count = listing.entries.len();
    let text = format!(
        "--- {} — {count} entr{}, one level ---\n{body}{note}",
        listing.virtual_path,
        if count == 1 { "y" } else { "ies" }
    );
    let bytes = text.len();
    Ok(Section { text, bytes })
}

fn read_file(
    engine: &FileEngine<Arc<ApprovedRoots>>,
    target: &str,
    meta: &FileMetadata,
    start_line: Option<usize>,
    end_line: Option<usize>,
    max_bytes: usize,
    live: LiveContext,
) -> Result<Section, String> {
    if !live.capabilities.read {
        let text = format!(
            "--- {} ---\n{}\n(file contents need the Read files permission)",
            meta.virtual_path,
            format_file_info(meta)
        );
        let bytes = text.len();
        return Ok(Section { text, bytes });
    }
    let read = engine
        .read(ReadRequest {
            path: target.to_owned(),
            start_line,
            end_line,
            max_bytes: Some(max_bytes),
        })
        .map_err(|error| error.message().to_owned())?;
    Ok(render_read(read))
}

fn render_read(read: ReadResult) -> Section {
    let range = if read.last_line < read.first_line {
        format!("no lines in that range; the file has {}", read.total_lines)
    } else {
        format!(
            "lines {}-{} of {}",
            read.first_line, read.last_line, read.total_lines
        )
    };
    let header = format!(
        "--- {} — {range}, {}, modified {} ---",
        read.virtual_path,
        format_bytes(read.file_bytes as u64),
        format_iso_ms(read.metadata.modified_ms)
    );
    let note = if read.has_more {
        format!(
            "\n(more lines follow — continue from line {})",
            read.last_line + 1
        )
    } else {
        String::new()
    };
    let body_len = if read.numbered_text.is_empty() && read.last_line < read.first_line {
        0
    } else {
        1 + read.numbered_text.len()
    };
    let mut text = String::with_capacity(header.len() + body_len + note.len());
    text.push_str(&header);
    if body_len > 0 {
        text.push('\n');
        text.push_str(&read.numbered_text);
    }
    text.push_str(&note);
    let bytes = text.len();
    Section { text, bytes }
}
