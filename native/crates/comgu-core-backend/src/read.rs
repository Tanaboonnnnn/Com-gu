//! `read` tool execution over the approved-root File engine.
//!
//! One requested path produces one section, matching the v4.1.7 `readOne`
//! shapes: a directory is listed one level deep (needs Browse), a text file
//! comes back as numbered lines with a header (needs Read), metadata-only
//! answers when Read is off, a PNG/JPEG/GIF/WebP comes back as an image content
//! block through the same validated loader `view_image` uses, and anything else
//! is refused with the engine's path-free message. Glob patterns are expanded
//! inside their approved root before reading, bounded on both the walk and the
//! number of matches.

use std::sync::Arc;

use comgu_files::{
    ApprovedRoots, DEFAULT_LIST_ENTRIES, DEFAULT_MAX_BYTES, EntryKind, FileEngine, FileMetadata,
    GLOB_SCAN_LIMIT, GlobTruncation, ListRequest, MAX_BYTES, MAX_GLOB_MATCHES, ReadRequest,
    ReadResult, has_glob, is_image_extension,
};
use comgu_mcp_server::{LiveContext, ToolContent, ToolOutcome};

use crate::args::ReadArgs;
use crate::format::{format_bytes, format_file_info, format_iso_ms};

/// Files a single `read` call may touch after every path and glob is expanded.
const MAX_READ_TARGETS: usize = 40;

pub(crate) struct Section {
    pub(crate) text: String,
    pub(crate) bytes: usize,
    pub(crate) image: Option<ToolContent>,
}

pub(crate) fn execute_read(
    engine: &FileEngine<Arc<ApprovedRoots>>,
    args: &ReadArgs,
    live: LiveContext,
) -> ToolOutcome {
    let mut targets: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    for requested in &args.paths {
        if targets.len() >= MAX_READ_TARGETS {
            notes.push(format!("(stopped expanding at {MAX_READ_TARGETS} paths)"));
            break;
        }
        if !has_glob(requested) {
            targets.push(requested.clone());
            continue;
        }
        let expanded = match engine.expand_glob(requested) {
            Ok(expanded) => expanded,
            Err(error) => return ToolOutcome::error(error.message().to_owned()),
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
        let room = MAX_READ_TARGETS - targets.len();
        targets.extend(expanded.matches.iter().take(room).cloned());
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
    let ranged = args.start_line.is_some() || args.end_line.is_some();
    if targets.len() > 1 && ranged {
        notes.push(format!(
            "(start_line/end_line applied to each of the {} files this call resolved to; every header states the lines actually returned)",
            targets.len()
        ));
    }
    let mut remaining = MAX_BYTES;
    let mut failures = 0usize;
    let mut sections: Vec<String> = Vec::new();
    let mut images: Vec<ToolContent> = Vec::new();
    for target in &targets {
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
            remaining,
            live,
        ) {
            Ok(section) => {
                remaining = remaining.saturating_sub(section.bytes);
                sections.push(section.text);
                if let Some(image) = section.image {
                    images.push(image);
                }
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
    if !targets.is_empty() && failures == targets.len() {
        return ToolOutcome::error(if text.is_empty() {
            "Nothing could be read.".to_owned()
        } else {
            text
        });
    }
    if images.is_empty() {
        return ToolOutcome::text(if text.is_empty() {
            "Nothing to read.".to_owned()
        } else {
            text
        });
    }
    let mut content = vec![ToolContent::Text(text)];
    content.extend(images);
    ToolOutcome {
        content,
        is_error: false,
        structured_content: None,
    }
}

fn read_one(
    engine: &FileEngine<Arc<ApprovedRoots>>,
    target: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
    max_bytes: usize,
    aggregate_bytes: usize,
    live: LiveContext,
) -> Result<Section, String> {
    let meta = engine
        .metadata(target)
        .map_err(|error| error.message().to_owned())?;
    match meta.kind {
        EntryKind::Directory => read_directory(engine, target, &meta, live),
        EntryKind::File => {
            if !live.capabilities.read {
                let text = format!(
                    "--- {} ---\n{}\n(file contents need the Read files permission)",
                    meta.virtual_path,
                    format_file_info(&meta)
                );
                let bytes = text.len();
                return Ok(Section {
                    text,
                    bytes,
                    image: None,
                });
            }
            if is_image_extension(&meta.virtual_path) {
                return read_image(engine, target, aggregate_bytes);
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
        EntryKind::Other => {
            let text = format!(
                "--- {} ---\n{}\nNot a regular file, so there is nothing to read.",
                meta.virtual_path,
                format_file_info(&meta)
            );
            let bytes = text.len();
            Ok(Section {
                text,
                bytes,
                image: None,
            })
        }
    }
}

fn read_image(
    engine: &FileEngine<Arc<ApprovedRoots>>,
    target: &str,
    aggregate_bytes: usize,
) -> Result<Section, String> {
    let image = comgu_image::view_image(engine, target)?;
    let text = format!(
        "--- {} — {} {} ---",
        image.virtual_path,
        format_bytes(image.bytes as u64),
        image.mime_type
    );
    let response_bytes = text.len() + image.base64.len();
    if response_bytes > aggregate_bytes {
        return Err(format!(
            "Image response would exceed read's {} aggregate output cap; use view_image for this file.",
            format_bytes(MAX_BYTES as u64)
        ));
    }
    Ok(Section {
        text,
        bytes: response_bytes,
        image: Some(ToolContent::Image {
            data: image.base64,
            mime_type: image.mime_type.to_owned(),
        }),
    })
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
        return Ok(Section {
            text,
            bytes: 0,
            image: None,
        });
    }
    let listing = engine
        .list(ListRequest::new(target))
        .map_err(|error| error.message().to_owned())?;
    if listing.entries.is_empty() {
        let text = format!("--- {} — empty folder ---", listing.virtual_path);
        let bytes = text.len();
        return Ok(Section {
            text,
            bytes,
            image: None,
        });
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
    Ok(Section {
        text,
        bytes,
        image: None,
    })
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
    Section {
        text,
        bytes,
        image: None,
    }
}
