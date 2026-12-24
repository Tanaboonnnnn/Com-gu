//! Update-hunk content derivation, ported from `file-update.ts` (`file_update.rs`).

use crate::error::PatchError;
use crate::hunk::UpdateFileChunk;
use crate::seek::{UpdateMode, seek_sequence};
use crate::text_file::SourceFile;

/// Return the new file contents after applying `chunks` to `original_contents`.
pub(crate) fn derive_new_contents(
    original_contents: &str,
    path: &str,
    chunks: &[UpdateFileChunk],
    mode: UpdateMode,
) -> Result<String, PatchError> {
    match mode {
        UpdateMode::NormalizeToLf => {
            let mut original_lines: Vec<String> =
                original_contents.split('\n').map(str::to_owned).collect();
            if original_lines.last().is_some_and(|line| line.is_empty()) {
                original_lines.pop();
            }
            let replacements = compute_replacements(&original_lines, path, chunks, mode)?;
            let mut new_lines = apply_replacements(&original_lines, &replacements);
            if new_lines.last().map(String::as_str) != Some("") {
                new_lines.push(String::new());
            }
            Ok(new_lines.join("\n"))
        }
        UpdateMode::PreserveLineEndings => {
            let mut source = SourceFile::parse(original_contents);
            let original_lines = source.line_texts();
            let replacements = compute_replacements(&original_lines, path, chunks, mode)?;
            source.apply_replacements(&replacements);
            Ok(source.into_contents())
        }
    }
}

fn compute_replacements(
    original_lines: &[String],
    path: &str,
    chunks: &[UpdateFileChunk],
    mode: UpdateMode,
) -> Result<Vec<(usize, usize, Vec<String>)>, PatchError> {
    let mut replacements: Vec<(usize, usize, Vec<String>)> = Vec::new();
    let mut line_index = 0usize;

    for chunk in chunks {
        if let Some(context_line) = &chunk.change_context {
            let pattern = [context_line.clone()];
            let index = seek_sequence(original_lines, &pattern, line_index, false, mode)
                .ok_or_else(|| {
                    PatchError::compute(format!(
                        "Failed to find context '{context_line}' in {path}"
                    ))
                })?;
            line_index = index + 1;
        }

        if chunk.old_lines.is_empty() {
            let insertion_index = match mode {
                UpdateMode::NormalizeToLf => {
                    if original_lines.last().is_some_and(|line| line.is_empty()) {
                        original_lines.len() - 1
                    } else {
                        original_lines.len()
                    }
                }
                UpdateMode::PreserveLineEndings => original_lines.len(),
            };
            replacements.push((insertion_index, 0, chunk.new_lines.clone()));
            continue;
        }

        let mut pattern: Vec<String> = chunk.old_lines.clone();
        let mut new_slice: Vec<String> = chunk.new_lines.clone();
        let mut found = seek_sequence(
            original_lines,
            &pattern,
            line_index,
            chunk.is_end_of_file,
            mode,
        );
        if found.is_none() && pattern.last().is_some_and(|line| line.is_empty()) {
            pattern.pop();
            if new_slice.last().is_some_and(|line| line.is_empty()) {
                new_slice.pop();
            }
            found = seek_sequence(
                original_lines,
                &pattern,
                line_index,
                chunk.is_end_of_file,
                mode,
            );
        }
        let start_index = found.ok_or_else(|| {
            PatchError::compute(format!(
                "Failed to find expected lines in {path}:\n{}",
                chunk.old_lines.join("\n")
            ))
        })?;

        match mode {
            UpdateMode::NormalizeToLf => {
                replacements.push((start_index, pattern.len(), new_slice.clone()));
            }
            UpdateMode::PreserveLineEndings => {
                let mut old_start = 0usize;
                let mut new_start = 0usize;
                for &(old_context, new_context) in &chunk.context_line_indices {
                    if old_context >= pattern.len() || new_context >= new_slice.len() {
                        break;
                    }
                    if old_start != old_context || new_start != new_context {
                        replacements.push((
                            start_index + old_start,
                            old_context - old_start,
                            new_slice[new_start..new_context].to_vec(),
                        ));
                    }
                    old_start = old_context + 1;
                    new_start = new_context + 1;
                }
                if old_start != pattern.len() || new_start != new_slice.len() {
                    replacements.push((
                        start_index + old_start,
                        pattern.len() - old_start,
                        new_slice[new_start..].to_vec(),
                    ));
                }
            }
        }
        line_index = start_index + pattern.len();
    }

    replacements.sort_by_key(|(start, _, _)| *start);
    Ok(replacements)
}

fn apply_replacements(
    lines: &[String],
    replacements: &[(usize, usize, Vec<String>)],
) -> Vec<String> {
    let mut result = Vec::with_capacity(lines.len());
    let mut cursor = 0usize;
    for (start_index, old_length, new_segment) in replacements {
        let start = (*start_index).min(lines.len());
        if start > cursor {
            result.extend_from_slice(&lines[cursor..start]);
        }
        let end = start.saturating_add(*old_length).min(lines.len());
        cursor = cursor.max(end);
        result.extend(new_segment.iter().cloned());
    }
    if cursor < lines.len() {
        result.extend_from_slice(&lines[cursor..]);
    }
    result
}
