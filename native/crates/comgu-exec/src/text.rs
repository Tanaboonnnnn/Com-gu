//! Bounded output buffering and the v4.1.7 model-facing response shapes.
//!
//! The head/tail buffer keeps half of its budget as a stable head and half as
//! a rolling tail, counting whatever falls out of the middle. Truncation
//! follows the v4 token policy: roughly four UTF-8 bytes per token, a middle
//! cut with an explicit marker, and the warning header when the model budget
//! is exceeded.

use serde_json::{Value, json};
use std::collections::VecDeque;

pub const DEFAULT_MAX_OUTPUT_TOKENS: usize = 10_000;
pub const OUTPUT_LIMIT_BYTES: usize = 1024 * 1024;
pub const MAX_OUTPUT_TOKENS_CEILING: usize = OUTPUT_LIMIT_BYTES / 4;
const APPROX_BYTES_PER_TOKEN: usize = 4;

pub fn approx_token_count(text: &str) -> usize {
    approx_tokens_from_byte_count(text.len())
}

pub fn approx_tokens_from_byte_count(bytes: usize) -> usize {
    bytes.div_ceil(APPROX_BYTES_PER_TOKEN)
}

pub fn count_lines(text: &str) -> usize {
    text.lines().count()
}

/// Capped output buffer: half head, half rolling tail, explicit omission count.
pub struct HeadTailBuffer {
    max_bytes: usize,
    head_budget: usize,
    tail_budget: usize,
    head: Vec<u8>,
    tail: VecDeque<u8>,
    omitted: u64,
}

impl HeadTailBuffer {
    pub fn new(max_bytes: usize) -> Self {
        let head_budget = max_bytes / 2;
        let tail_budget = max_bytes - head_budget;
        Self {
            max_bytes,
            head_budget,
            tail_budget,
            head: Vec::new(),
            tail: VecDeque::new(),
            omitted: 0,
        }
    }

    pub fn push(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        if self.max_bytes == 0 {
            self.omitted = self.omitted.saturating_add(data.len() as u64);
            return;
        }
        let remaining_head = self.head_budget.saturating_sub(self.head.len());
        let head_len = remaining_head.min(data.len());
        if head_len > 0 {
            self.head.extend_from_slice(&data[..head_len]);
        }
        self.push_tail(&data[head_len..]);
    }

    fn push_tail(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        if self.tail_budget == 0 {
            self.omitted = self.omitted.saturating_add(data.len() as u64);
            return;
        }
        if data.len() >= self.tail_budget {
            let kept = &data[data.len() - self.tail_budget..];
            self.omitted = self
                .omitted
                .saturating_add((self.tail.len() + (data.len() - kept.len())) as u64);
            self.tail.clear();
            self.tail.extend(kept.iter().copied());
            return;
        }
        self.tail.extend(data.iter().copied());
        let excess = self.tail.len().saturating_sub(self.tail_budget);
        if excess > 0 {
            self.omitted = self.omitted.saturating_add(excess as u64);
            self.tail.drain(..excess);
        }
    }

    /// Accounts bytes the terminal ring buffer already dropped before this
    /// buffer saw them.
    pub fn push_omitted(&mut self, bytes: u64) {
        self.omitted = self.omitted.saturating_add(bytes);
    }

    pub fn retained_bytes(&self) -> usize {
        self.head.len() + self.tail.len()
    }

    pub fn omitted_bytes(&self) -> u64 {
        self.omitted
    }

    pub fn total_bytes(&self) -> u64 {
        self.retained_bytes() as u64 + self.omitted
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.retained_bytes());
        out.extend_from_slice(&self.head);
        out.extend(self.tail.iter().copied());
        out
    }

    pub fn to_bytes_with_omission_marker(&self) -> Vec<u8> {
        if self.omitted == 0 {
            return self.to_bytes();
        }
        let marker = format!("... {} bytes omitted ...", self.omitted);
        let mut out = Vec::with_capacity(self.retained_bytes() + marker.len() + 2);
        out.extend_from_slice(&self.head);
        out.push(b'\n');
        out.extend_from_slice(marker.as_bytes());
        out.push(b'\n');
        out.extend(self.tail.iter().copied());
        out
    }
}

fn format_truncation_marker(use_tokens: bool, removed: usize) -> String {
    if use_tokens {
        format!("…{removed} tokens truncated…")
    } else {
        format!("…{removed} chars truncated…")
    }
}

fn split_string(text: &str, beginning_bytes: usize, end_bytes: usize) -> (usize, usize, usize) {
    if text.is_empty() {
        return (0, 0, 0);
    }
    let total = text.len();
    let tail_start_target = total.saturating_sub(end_bytes);
    let mut byte_index = 0usize;
    let mut prefix_end = 0usize;
    let mut suffix_start = total;
    let mut suffix_started = false;
    let mut removed_chars = 0usize;
    for ch in text.chars() {
        let char_end = byte_index + ch.len_utf8();
        if char_end <= beginning_bytes {
            prefix_end = char_end;
        } else if byte_index >= tail_start_target {
            if !suffix_started {
                suffix_start = byte_index;
                suffix_started = true;
            }
        } else {
            removed_chars += 1;
        }
        byte_index = char_end;
    }
    if suffix_start < prefix_end {
        suffix_start = prefix_end;
    }
    (prefix_end, suffix_start, removed_chars)
}

fn truncate_with_byte_estimate(text: &str, max_bytes: usize, use_tokens: bool) -> String {
    if text.is_empty() {
        return String::new();
    }
    let total = text.len();
    if max_bytes == 0 {
        let removed = if use_tokens {
            approx_tokens_from_byte_count(total)
        } else {
            text.chars().count()
        };
        return format_truncation_marker(use_tokens, removed);
    }
    if total <= max_bytes {
        return text.to_owned();
    }
    let left = max_bytes / 2;
    let right = max_bytes - left;
    let (prefix_end, suffix_start, removed_chars) = split_string(text, left, right);
    let removed_bytes = total.saturating_sub(max_bytes);
    let removed = if use_tokens {
        approx_tokens_from_byte_count(removed_bytes)
    } else {
        removed_chars
    };
    let marker = format_truncation_marker(use_tokens, removed);
    let mut out = String::with_capacity(prefix_end + marker.len() + (total - suffix_start));
    out.push_str(&text[..prefix_end]);
    out.push_str(&marker);
    out.push_str(&text[suffix_start..]);
    out
}

pub fn truncate_middle_with_token_budget(text: &str, max_tokens: usize) -> String {
    if text.is_empty() {
        return String::new();
    }
    let budget_bytes = max_tokens.saturating_mul(APPROX_BYTES_PER_TOKEN);
    if max_tokens > 0 && text.len() <= budget_bytes {
        return text.to_owned();
    }
    truncate_with_byte_estimate(text, budget_bytes, true)
}

pub fn formatted_truncate_text(content: &str, max_tokens: usize) -> String {
    let budget_bytes = max_tokens.saturating_mul(APPROX_BYTES_PER_TOKEN);
    if content.len() <= budget_bytes {
        return content.to_owned();
    }
    let original = approx_token_count(content);
    let total_lines = count_lines(content);
    let result = truncate_middle_with_token_budget(content, max_tokens);
    format!(
        "Warning: truncated output (original token count: {original})\nTotal output lines: {total_lines}\n\n{result}"
    )
}

pub fn truncated_output(raw: &str, omitted_bytes: u64, max_tokens: usize) -> String {
    if omitted_bytes == 0 {
        return formatted_truncate_text(raw, max_tokens);
    }
    let marker = format!("... {omitted_bytes} bytes omitted ...");
    let budget_bytes = max_tokens.saturating_mul(APPROX_BYTES_PER_TOKEN);
    if raw.len() <= budget_bytes {
        if raw.contains(&marker) {
            return raw.to_owned();
        }
        return format!("{marker}\n{raw}");
    }
    let original = approx_token_count(raw);
    let truncated = truncate_middle_with_token_budget(raw, max_tokens);
    let omission_notice = if truncated.contains(&marker) {
        String::new()
    } else {
        format!("{marker}\n")
    };
    format!(
        "Warning: truncated output (original token count: {original})\n{omission_notice}\n{truncated}"
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecStatus {
    Running,
    Exited(Option<i32>),
    Unknown,
}

pub struct ExecOutput {
    pub chunk_id: String,
    pub wall_time_ms: u64,
    pub raw_output: Vec<u8>,
    pub max_output_tokens: Option<u64>,
    pub process_id: Option<u32>,
    pub status_handle: Option<String>,
    pub terminal_handle: Option<String>,
    pub exit_code: Option<i32>,
    pub original_token_count: usize,
    pub output_omitted_bytes: u64,
}

impl ExecOutput {
    pub fn model_max_tokens(&self) -> usize {
        let requested = self
            .max_output_tokens
            .map(|value| value.min(usize::MAX as u64) as usize)
            .unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS);
        requested.min(MAX_OUTPUT_TOKENS_CEILING)
    }

    pub fn truncated(&self) -> String {
        let text = String::from_utf8_lossy(&self.raw_output);
        truncated_output(&text, self.output_omitted_bytes, self.model_max_tokens())
    }

    pub fn response_text(&self) -> String {
        let mut sections: Vec<String> = Vec::new();
        if !self.chunk_id.is_empty() {
            sections.push(format!("Chunk ID: {}", self.chunk_id));
        }
        sections.push(format!(
            "Wall time: {:.4} seconds",
            self.wall_time_ms as f64 / 1000.0
        ));
        if let Some(code) = self.exit_code {
            sections.push(format!("Process exited with code {code}"));
        }
        if let Some(id) = self.process_id {
            sections.push(format!("Process running with session ID {id}"));
        }
        if let Some(handle) = &self.status_handle {
            sections.push(format!("Status handle: {handle}"));
        }
        sections.push(format!(
            "Original token count: {}",
            self.original_token_count
        ));
        sections.push("Output:".to_owned());
        sections.push(self.truncated());
        sections.join("\n")
    }

    pub fn structured(&self) -> Value {
        let mut map = serde_json::Map::new();
        if !self.chunk_id.is_empty() {
            map.insert("chunk_id".to_owned(), json!(self.chunk_id));
        }
        map.insert(
            "wall_time_seconds".to_owned(),
            json!(self.wall_time_ms as f64 / 1000.0),
        );
        if let Some(code) = self.exit_code {
            map.insert("exit_code".to_owned(), json!(code));
        }
        if let Some(id) = self.process_id {
            map.insert("session_id".to_owned(), json!(id));
        }
        if let Some(handle) = &self.status_handle {
            map.insert("status_handle".to_owned(), json!(handle));
        }
        if let Some(handle) = &self.terminal_handle {
            map.insert("terminal_handle".to_owned(), json!(handle));
        }
        map.insert(
            "original_token_count".to_owned(),
            json!(self.original_token_count),
        );
        map.insert("output".to_owned(), json!(self.truncated()));
        Value::Object(map)
    }
}

pub fn status_response(status: ExecStatus) -> (String, Value) {
    let (state, exit_code) = match status {
        ExecStatus::Running => ("running", None),
        ExecStatus::Exited(code) => ("exited", code),
        ExecStatus::Unknown => ("unknown", None),
    };
    let text = match exit_code {
        Some(code) => format!("Command status: {state} (exit code {code})"),
        None => format!("Command status: {state}"),
    };
    let mut structured = serde_json::Map::new();
    structured.insert("command_status".to_owned(), json!(state));
    if let Some(code) = exit_code {
        structured.insert("exit_code".to_owned(), json!(code));
    }
    structured.insert("output".to_owned(), json!(""));
    structured.insert("wall_time_seconds".to_owned(), json!(0));
    (text, Value::Object(structured))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_tail_buffer_keeps_head_and_tail_and_counts_omissions() {
        let mut buffer = HeadTailBuffer::new(16);
        buffer.push(b"0123456789");
        assert_eq!(buffer.retained_bytes(), 10);
        assert_eq!(buffer.omitted_bytes(), 0);
        buffer.push(b"abcdefghij");
        assert_eq!(buffer.retained_bytes(), 16);
        assert_eq!(buffer.omitted_bytes(), 4);
        assert_eq!(buffer.total_bytes(), 20);
        assert_eq!(buffer.to_bytes(), b"01234567cdefghij");
        let marked = String::from_utf8(buffer.to_bytes_with_omission_marker()).unwrap();
        assert_eq!(marked, "01234567\n... 4 bytes omitted ...\ncdefghij");
    }

    #[test]
    fn head_tail_buffer_handles_oversized_chunks() {
        let mut buffer = HeadTailBuffer::new(8);
        buffer.push(b"abcdefghijklmnop");
        assert_eq!(buffer.retained_bytes(), 8);
        assert_eq!(buffer.omitted_bytes(), 8);
        assert_eq!(buffer.to_bytes(), b"abcdmnop");
        let mut buffer = HeadTailBuffer::new(8);
        buffer.push(b"12345678");
        buffer.push(b"ABCDEFGHIJ");
        assert_eq!(buffer.to_bytes(), b"1234GHIJ");
        assert_eq!(buffer.omitted_bytes(), 10);
    }

    #[test]
    fn token_truncation_matches_the_v4_middle_cut() {
        let text = "a".repeat(100);
        assert_eq!(truncate_middle_with_token_budget(&text, 25), text);
        let cut = truncate_middle_with_token_budget(&text, 10);
        assert_eq!(
            cut,
            format!("{}…15 tokens truncated…{}", "a".repeat(20), "a".repeat(20))
        );
        let formatted = formatted_truncate_text(&text, 5);
        assert!(
            formatted.starts_with(
                "Warning: truncated output (original token count: 25)\nTotal output lines: 1\n\n"
            ),
            "{formatted}"
        );
        assert_eq!(truncated_output("short", 0, 10), "short");
        assert_eq!(
            truncated_output("short", 7, 10),
            "... 7 bytes omitted ...\nshort"
        );
    }

    #[test]
    fn response_text_and_structured_output_follow_the_v4_shape() {
        let output = ExecOutput {
            chunk_id: "abc123".to_owned(),
            wall_time_ms: 12,
            raw_output: b"hello\n".to_vec(),
            max_output_tokens: None,
            process_id: Some(1000),
            status_handle: Some("123e4567-e89b-12d3-a456-426614174000".to_owned()),
            terminal_handle: Some("123e4567-e89b-12d3-a456-426614174001".to_owned()),
            exit_code: None,
            original_token_count: 2,
            output_omitted_bytes: 0,
        };
        let text = output.response_text();
        assert_eq!(
            text,
            "Chunk ID: abc123\nWall time: 0.0120 seconds\nProcess running with session ID 1000\nStatus handle: 123e4567-e89b-12d3-a456-426614174000\nOriginal token count: 2\nOutput:\nhello\n"
        );
        let structured = output.structured();
        assert_eq!(structured["chunk_id"], "abc123");
        assert_eq!(structured["session_id"], 1000);
        assert_eq!(
            structured["status_handle"],
            "123e4567-e89b-12d3-a456-426614174000"
        );
        assert_eq!(
            structured["terminal_handle"],
            "123e4567-e89b-12d3-a456-426614174001"
        );
        assert_eq!(structured["original_token_count"], 2);
        assert!(structured.get("exit_code").is_none());
        assert_eq!(structured["output"], "hello\n");

        let exited = ExecOutput {
            chunk_id: "abc123".to_owned(),
            wall_time_ms: 5,
            raw_output: b"done\n".to_vec(),
            max_output_tokens: Some(10),
            process_id: None,
            status_handle: None,
            terminal_handle: None,
            exit_code: Some(3),
            original_token_count: 2,
            output_omitted_bytes: 0,
        };
        let text = exited.response_text();
        assert!(text.contains("Process exited with code 3"), "{text}");
        assert!(!text.contains("Process running"), "{text}");
        assert!(!text.contains("Status handle"), "{text}");
        assert_eq!(exited.structured()["exit_code"], 3);
        assert!(exited.structured().get("session_id").is_none());
    }

    #[test]
    fn status_responses_use_the_v4_text_and_structured_shape() {
        let (text, structured) = status_response(ExecStatus::Running);
        assert_eq!(text, "Command status: running");
        assert_eq!(structured["command_status"], "running");
        assert_eq!(structured["output"], "");
        assert_eq!(structured["wall_time_seconds"], 0);
        assert!(structured.get("exit_code").is_none());
        let (text, structured) = status_response(ExecStatus::Exited(Some(0)));
        assert_eq!(text, "Command status: exited (exit code 0)");
        assert_eq!(structured["command_status"], "exited");
        assert_eq!(structured["exit_code"], 0);
        let (text, structured) = status_response(ExecStatus::Exited(None));
        assert_eq!(text, "Command status: exited");
        assert!(structured.get("exit_code").is_none());
        let (text, structured) = status_response(ExecStatus::Unknown);
        assert_eq!(text, "Command status: unknown");
        assert_eq!(structured["command_status"], "unknown");
        assert!(structured.get("exit_code").is_none());
    }
}
