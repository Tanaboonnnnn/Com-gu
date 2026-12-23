//! V4A patch parser, ported from `parser.ts` and `streaming-parser.ts`.

use crate::error::PatchError;
use crate::hunk::{
    ADD_FILE_MARKER, BEGIN_PATCH_MARKER, CHANGE_CONTEXT_MARKER, DELETE_FILE_MARKER,
    EMPTY_CHANGE_CONTEXT_MARKER, END_PATCH_MARKER, EOF_MARKER, Hunk, MOVE_TO_MARKER,
    UPDATE_FILE_MARKER, UpdateFileChunk,
};

const ENVIRONMENT_ID_MARKER: &str = "*** Environment ID:";
const INVALID_HUNK_HEADER_SUFFIX: &str = "is not a valid hunk header. Valid hunk headers: '*** Add File: {path}', '*** Delete File: {path}', '*** Update File: {path}'";
const UNEXPECTED_LINE_SUFFIX: &str =
    "Every line should start with ' ' (context line), '+' (added line), or '-' (removed line)";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedPatch {
    pub hunks: Vec<Hunk>,
    pub environment_id: Option<String>,
}

pub fn parse_patch(patch: &str) -> Result<ParsedPatch, PatchError> {
    let trimmed = patch.trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
    let lines = rust_lines(trimmed);
    let patch_lines = check_patch_boundaries_lenient(lines)?;
    let joined = patch_lines.join("\n");
    let mut parser = StreamingPatchParser::new();
    parser.push_delta(&joined)?;
    let hunks = parser.finish()?;
    Ok(ParsedPatch {
        hunks,
        environment_id: parser.environment_id,
    })
}

/// Rust `str::lines`: split on LF, drop a preceding CR, optional final terminator.
fn rust_lines(value: &str) -> Vec<String> {
    let mut parts: Vec<&str> = value.split('\n').collect();
    if parts.last() == Some(&"") {
        parts.pop();
    }
    parts
        .into_iter()
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
        .collect()
}

fn check_patch_boundaries_lenient(original_lines: Vec<String>) -> Result<Vec<String>, PatchError> {
    let first = original_lines.first().map(String::as_str);
    let last = original_lines.last().map(String::as_str);
    match check_start_and_end_lines_strict(first, last) {
        Ok(()) => Ok(original_lines),
        Err(original_error) => {
            if original_lines.len() >= 2 {
                let first = first.unwrap_or("");
                let last = last.unwrap_or("");
                if matches!(first, "<<EOF" | "<<'EOF'" | "<<\"EOF\"")
                    && last.ends_with("EOF")
                    && original_lines.len() >= 4
                {
                    let inner = original_lines[1..original_lines.len() - 1].to_vec();
                    check_start_and_end_lines_strict(
                        inner.first().map(String::as_str),
                        inner.last().map(String::as_str),
                    )?;
                    return Ok(inner);
                }
            }
            Err(original_error)
        }
    }
}

fn check_start_and_end_lines_strict(
    first_line: Option<&str>,
    last_line: Option<&str>,
) -> Result<(), PatchError> {
    let first = first_line.map(str::trim);
    let last = last_line.map(str::trim);
    if first == Some(BEGIN_PATCH_MARKER) && last == Some(END_PATCH_MARKER) {
        return Ok(());
    }
    if first_line.is_some() && first != Some(BEGIN_PATCH_MARKER) {
        return Err(PatchError::invalid_patch(
            "The first line of the patch must be '*** Begin Patch'",
        ));
    }
    Err(PatchError::invalid_patch(
        "The last line of the patch must be '*** End Patch'",
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParserMode {
    NotStarted,
    StartedPatch,
    AddFile,
    DeleteFile,
    UpdateFile { hunk_line_number: usize },
    EndedPatch,
}

struct StreamingPatchParser {
    line_buffer: String,
    mode: ParserMode,
    hunks: Vec<Hunk>,
    environment_id: Option<String>,
    line_number: usize,
}

impl StreamingPatchParser {
    fn new() -> Self {
        Self {
            line_buffer: String::new(),
            mode: ParserMode::NotStarted,
            hunks: Vec::new(),
            environment_id: None,
            line_number: 0,
        }
    }

    fn push_delta(&mut self, delta: &str) -> Result<(), PatchError> {
        for ch in delta.chars() {
            if ch == '\n' {
                let mut line = std::mem::take(&mut self.line_buffer);
                if line.ends_with('\r') {
                    line.pop();
                }
                self.line_number += 1;
                self.process_line(&line)?;
            } else {
                self.line_buffer.push(ch);
            }
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<Vec<Hunk>, PatchError> {
        if !self.line_buffer.is_empty() {
            let line = std::mem::take(&mut self.line_buffer);
            self.line_number += 1;
            if line.trim() == END_PATCH_MARKER {
                self.ensure_update_hunk_is_not_empty(line.trim())?;
                self.mode = ParserMode::EndedPatch;
            } else {
                self.process_line(&line)?;
            }
        }
        if self.mode != ParserMode::EndedPatch {
            return Err(PatchError::invalid_patch(
                "The last line of the patch must be '*** End Patch'",
            ));
        }
        Ok(std::mem::take(&mut self.hunks))
    }

    fn ensure_update_hunk_is_not_empty(&self, line: &str) -> Result<(), PatchError> {
        let Some(Hunk::UpdateFile { path, chunks, .. }) = self.hunks.last() else {
            return Ok(());
        };
        if chunks.is_empty() {
            if let ParserMode::UpdateFile { hunk_line_number } = self.mode {
                return Err(PatchError::invalid_hunk(
                    format!("Update file hunk for path '{path}' is empty"),
                    hunk_line_number,
                ));
            }
            return Ok(());
        }
        if let Some(last_chunk) = chunks.last() {
            if last_chunk.old_lines.is_empty() && last_chunk.new_lines.is_empty() {
                if line == END_PATCH_MARKER {
                    return Err(PatchError::invalid_hunk(
                        "Update hunk does not contain any lines",
                        self.line_number,
                    ));
                }
                return Err(PatchError::invalid_hunk(
                    format!(
                        "Unexpected line found in update hunk: '{line}'. {UNEXPECTED_LINE_SUFFIX}"
                    ),
                    self.line_number,
                ));
            }
        }
        Ok(())
    }

    fn handle_hunk_headers_and_end_patch(&mut self, trimmed: &str) -> Result<bool, PatchError> {
        if self.mode == ParserMode::StartedPatch && trimmed.starts_with(ENVIRONMENT_ID_MARKER) {
            if self.environment_id.is_some() {
                return Err(PatchError::invalid_patch(
                    "apply_patch environment_id cannot be specified more than once",
                ));
            }
            let environment_id = trimmed[ENVIRONMENT_ID_MARKER.len()..].trim();
            if environment_id.is_empty() {
                return Err(PatchError::invalid_patch(
                    "apply_patch environment_id cannot be empty",
                ));
            }
            self.environment_id = Some(environment_id.to_owned());
            return Ok(true);
        }
        if trimmed == END_PATCH_MARKER {
            self.ensure_update_hunk_is_not_empty(trimmed)?;
            self.mode = ParserMode::EndedPatch;
            return Ok(true);
        }
        if let Some(path) = trimmed.strip_prefix(ADD_FILE_MARKER) {
            self.ensure_update_hunk_is_not_empty(trimmed)?;
            self.hunks.push(Hunk::AddFile {
                path: path.to_owned(),
                contents: String::new(),
            });
            self.mode = ParserMode::AddFile;
            return Ok(true);
        }
        if let Some(path) = trimmed.strip_prefix(DELETE_FILE_MARKER) {
            self.ensure_update_hunk_is_not_empty(trimmed)?;
            self.hunks.push(Hunk::DeleteFile {
                path: path.to_owned(),
            });
            self.mode = ParserMode::DeleteFile;
            return Ok(true);
        }
        if let Some(path) = trimmed.strip_prefix(UPDATE_FILE_MARKER) {
            self.ensure_update_hunk_is_not_empty(trimmed)?;
            self.hunks.push(Hunk::UpdateFile {
                path: path.to_owned(),
                move_path: None,
                chunks: Vec::new(),
            });
            self.mode = ParserMode::UpdateFile {
                hunk_line_number: self.line_number,
            };
            return Ok(true);
        }
        Ok(false)
    }

    fn process_line(&mut self, line: &str) -> Result<(), PatchError> {
        let trimmed = line.trim();
        match self.mode {
            ParserMode::NotStarted => {
                if trimmed == BEGIN_PATCH_MARKER {
                    self.mode = ParserMode::StartedPatch;
                    return Ok(());
                }
                Err(PatchError::invalid_patch(
                    "The first line of the patch must be '*** Begin Patch'",
                ))
            }
            ParserMode::StartedPatch => {
                if self.handle_hunk_headers_and_end_patch(trimmed)? {
                    return Ok(());
                }
                Err(PatchError::invalid_hunk(
                    format!("'{trimmed}' {INVALID_HUNK_HEADER_SUFFIX}"),
                    self.line_number,
                ))
            }
            ParserMode::AddFile => {
                if self.handle_hunk_headers_and_end_patch(trimmed)? {
                    return Ok(());
                }
                if let Some(rest) = line.strip_prefix('+') {
                    if let Some(Hunk::AddFile { contents, .. }) = self.hunks.last_mut() {
                        contents.push_str(rest);
                        contents.push('\n');
                        return Ok(());
                    }
                }
                Err(PatchError::invalid_hunk(
                    format!("'{trimmed}' {INVALID_HUNK_HEADER_SUFFIX}"),
                    self.line_number,
                ))
            }
            ParserMode::DeleteFile => {
                if self.handle_hunk_headers_and_end_patch(trimmed)? {
                    return Ok(());
                }
                Err(PatchError::invalid_hunk(
                    format!("'{trimmed}' {INVALID_HUNK_HEADER_SUFFIX}"),
                    self.line_number,
                ))
            }
            ParserMode::UpdateFile { hunk_line_number } => {
                let update_line = line.trim_end();
                if self.handle_hunk_headers_and_end_patch(update_line)? {
                    return Ok(());
                }
                self.process_update_file_line(line, update_line, hunk_line_number)
            }
            ParserMode::EndedPatch => {
                if trimmed.is_empty() {
                    return Ok(());
                }
                Err(PatchError::invalid_patch(
                    "The last line of the patch must be '*** End Patch'",
                ))
            }
        }
    }

    fn process_update_file_line(
        &mut self,
        line: &str,
        update_line: &str,
        hunk_line_number: usize,
    ) -> Result<(), PatchError> {
        let Some(Hunk::UpdateFile {
            move_path, chunks, ..
        }) = self.hunks.last_mut()
        else {
            return Err(PatchError::invalid_hunk(
                format!("Unexpected line found in update hunk: '{line}'. {UNEXPECTED_LINE_SUFFIX}"),
                self.line_number,
            ));
        };
        let is_blank_chunk = |chunk: Option<&UpdateFileChunk>| {
            chunk.is_some_and(|c| c.old_lines.is_empty() && c.new_lines.is_empty())
        };

        if chunks.last().is_some_and(|chunk| chunk.is_end_of_file) {
            if update_line.is_empty() {
                return Ok(());
            }
            if update_line != EMPTY_CHANGE_CONTEXT_MARKER
                && !update_line.starts_with(CHANGE_CONTEXT_MARKER)
            {
                return Err(PatchError::invalid_hunk(
                    format!(
                        "Expected update hunk to start with a @@ context marker, got: '{line}'"
                    ),
                    self.line_number,
                ));
            }
        }

        if chunks.is_empty() && move_path.is_none() && update_line.starts_with(MOVE_TO_MARKER) {
            *move_path = Some(update_line[MOVE_TO_MARKER.len()..].to_owned());
            self.mode = ParserMode::UpdateFile { hunk_line_number };
            return Ok(());
        }

        if (update_line == EMPTY_CHANGE_CONTEXT_MARKER
            || update_line.starts_with(CHANGE_CONTEXT_MARKER))
            && is_blank_chunk(chunks.last())
        {
            return Err(PatchError::invalid_hunk(
                format!("Unexpected line found in update hunk: '{line}'. {UNEXPECTED_LINE_SUFFIX}"),
                self.line_number,
            ));
        }

        if update_line == EMPTY_CHANGE_CONTEXT_MARKER {
            chunks.push(UpdateFileChunk::new());
            self.mode = ParserMode::UpdateFile { hunk_line_number };
            return Ok(());
        }

        if let Some(context) = update_line.strip_prefix(CHANGE_CONTEXT_MARKER) {
            let mut chunk = UpdateFileChunk::new();
            chunk.change_context = Some(context.to_owned());
            chunks.push(chunk);
            self.mode = ParserMode::UpdateFile { hunk_line_number };
            return Ok(());
        }

        if update_line == EOF_MARKER {
            if is_blank_chunk(chunks.last()) {
                return Err(PatchError::invalid_hunk(
                    "Update hunk does not contain any lines",
                    self.line_number,
                ));
            }
            if let Some(last_chunk) = chunks.last_mut() {
                last_chunk.is_end_of_file = true;
            }
            self.mode = ParserMode::UpdateFile { hunk_line_number };
            return Ok(());
        }

        if line.is_empty() {
            if chunks.is_empty() {
                chunks.push(UpdateFileChunk::new());
            }
            if let Some(last_chunk) = chunks.last_mut() {
                last_chunk.push_context_line(String::new());
            }
            self.mode = ParserMode::UpdateFile { hunk_line_number };
            return Ok(());
        }

        if let Some(rest) = line.strip_prefix(' ') {
            if chunks.is_empty() {
                chunks.push(UpdateFileChunk::new());
            }
            if let Some(last_chunk) = chunks.last_mut() {
                last_chunk.push_context_line(rest.to_owned());
            }
            self.mode = ParserMode::UpdateFile { hunk_line_number };
            return Ok(());
        }

        if let Some(rest) = line.strip_prefix('+') {
            if chunks.is_empty() {
                chunks.push(UpdateFileChunk::new());
            }
            if let Some(last_chunk) = chunks.last_mut() {
                last_chunk.new_lines.push(rest.to_owned());
            }
            self.mode = ParserMode::UpdateFile { hunk_line_number };
            return Ok(());
        }

        if let Some(rest) = line.strip_prefix('-') {
            if chunks.is_empty() {
                chunks.push(UpdateFileChunk::new());
            }
            if let Some(last_chunk) = chunks.last_mut() {
                last_chunk.old_lines.push(rest.to_owned());
            }
            self.mode = ParserMode::UpdateFile { hunk_line_number };
            return Ok(());
        }

        if let Some(last_chunk) = chunks.last() {
            if !last_chunk.old_lines.is_empty() || !last_chunk.new_lines.is_empty() {
                return Err(PatchError::invalid_hunk(
                    format!(
                        "Expected update hunk to start with a @@ context marker, got: '{line}'"
                    ),
                    self.line_number,
                ));
            }
        }
        Err(PatchError::invalid_hunk(
            format!("Unexpected line found in update hunk: '{line}'. {UNEXPECTED_LINE_SUFFIX}"),
            self.line_number,
        ))
    }
}
