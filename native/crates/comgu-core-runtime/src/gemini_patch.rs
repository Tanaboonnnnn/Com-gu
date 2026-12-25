//! Pure contract for v4.1.7 Gemini files_patch_v1.
//!
//! The planner deliberately cannot open or mutate a file. A successful plan
//! is neither permission nor an MCP success receipt.
//! Dispatch requires a handle-backed conditional-write primitive that preserves
//! the v4 exact grant, content digest, identity and rollback checks.

use comgu_gemini_gateway::crypto::digest_hex;
use serde_json::{Value, json};

pub const MAX_FILE_BYTES: usize = 512 * 1024;
const MAX_PATCH_BYTES: usize = 32 * 1024;
const MAX_PATH_UNITS: usize = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PatchError {
    InvalidArguments,
    Disabled,
    UnsafeTarget,
    InvalidSnippets,
    Conflict,
    Mismatch,
    NoChangeOrTooLarge,
}

impl PatchError {
    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidArguments => "Invalid arguments for files_patch_v1.",
            Self::Disabled => "TOOL_DISABLED: read and edit must both be enabled.",
            Self::UnsafeTarget => {
                "PATCH_REFUSED: use one existing unlinked UTF-8 text file up to 512 KiB in the approved workspace."
            }
            Self::InvalidSnippets => {
                "PATCH_REFUSED: use valid text and at most 32 KiB of snippets."
            }
            Self::Conflict => {
                "PATCH_CONFLICT: the target changed or is busy. Read the file before editing again."
            }
            Self::Mismatch => "PATCH_MISMATCH: old_text must match exactly once.",
            Self::NoChangeOrTooLarge => "PATCH_REFUSED: no change or result larger than 512 KiB.",
        }
    }
}

/// Trusted host projection, never accepted from an MCP request. Must be checked
/// live before opening the target and again immediately before writing.
#[derive(Clone, Copy)]
pub struct EditGrant {
    pub host_read: bool,
    pub host_edit: bool,
    pub folder_edit: bool,
    pub read_only: bool,
}
impl EditGrant {
    pub fn require(self) -> Result<(), PatchError> {
        if self.host_read && self.host_edit && self.folder_edit && !self.read_only {
            Ok(())
        } else {
            Err(PatchError::Disabled)
        }
    }
}

pub struct PatchArgs {
    relative: String,
    expected_sha256: String,
    old_text: String,
    new_text: String,
}

impl PatchArgs {
    /// The trusted routing layer removes the optional workspace selector before
    /// calling this parser. It must choose exactly one edit-granted folder.
    pub fn parse(input: &Value) -> Result<Self, PatchError> {
        let object = input.as_object().ok_or(PatchError::InvalidArguments)?;
        if object.len() != 3 {
            return Err(PatchError::InvalidArguments);
        }
        let relative = object
            .get("path")
            .and_then(Value::as_str)
            .ok_or(PatchError::InvalidArguments)?;
        let expected = object
            .get("expected_sha256")
            .and_then(Value::as_str)
            .ok_or(PatchError::InvalidArguments)?;
        let patch = object
            .get("patch")
            .and_then(Value::as_object)
            .ok_or(PatchError::InvalidArguments)?;
        if patch.len() != 2
            || expected.len() != 64
            || !expected.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(PatchError::InvalidArguments);
        }
        let old_text = patch
            .get("old_text")
            .and_then(Value::as_str)
            .ok_or(PatchError::InvalidArguments)?;
        let new_text = patch
            .get("new_text")
            .and_then(Value::as_str)
            .ok_or(PatchError::InvalidArguments)?;
        if old_text.is_empty()
            || relative.is_empty()
            || relative.encode_utf16().count() > MAX_PATH_UNITS
        {
            return Err(PatchError::InvalidArguments);
        }
        // Do not normalize away traversal or turn absolute/native paths into a
        // relative path. FileEngine policy must still validate each component and
        // check that the selected root and lexical target resolve unchanged.
        if relative.trim() != relative
            || relative
                .chars()
                .any(|ch| matches!(ch, ':' | '\\' | '*' | '?') || ch.is_control())
            || relative
                .split('/')
                .any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(PatchError::UnsafeTarget);
        }
        if old_text.len().saturating_add(new_text.len()) > MAX_PATCH_BYTES
            || !well_formed(old_text)
            || !well_formed(new_text)
        {
            return Err(PatchError::InvalidSnippets);
        }
        Ok(Self {
            relative: relative.to_owned(),
            expected_sha256: expected.to_ascii_lowercase(),
            old_text: old_text.to_owned(),
            new_text: new_text.to_owned(),
        })
    }

    pub fn relative_path(&self) -> &str {
        &self.relative
    }
}

fn well_formed(text: &str) -> bool {
    !text
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\n' | '\r'))
}

/// Choose the v4 predominant line ending, including CRLF tie precedence.
fn preferred_newline(text: &str) -> &'static str {
    let mut crlf = 0;
    let mut lf = 0;
    let mut cr = 0;
    let mut bytes = text.bytes().peekable();
    while let Some(byte) = bytes.next() {
        match byte {
            b'\r' if bytes.peek() == Some(&b'\n') => {
                bytes.next();
                crlf += 1;
            }
            b'\r' => cr += 1,
            b'\n' => lf += 1,
            _ => {}
        }
    }
    if crlf > 0 && crlf >= lf && crlf >= cr {
        "\r\n"
    } else if cr > lf {
        "\r"
    } else {
        "\n"
    }
}

fn adapt_newlines(text: &str, newline: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str(newline);
            }
            '\n' => out.push_str(newline),
            _ => out.push(ch),
        }
    }
    out
}

/// Intentionally no Debug implementation: plans contain private file contents.
pub struct PatchPlan {
    relative: String,
    // The Windows native primitive separately retains original bytes for
    // verified rollback; avoid a duplicate snapshot in production.
    #[cfg(test)]
    #[allow(dead_code)] // exercised by the standalone contract tests
    before: Vec<u8>,
    after: Vec<u8>,
}

impl PatchPlan {
    /// Prepare bytes from the authorized existing target's complete bounded
    /// snapshot. The caller must read that snapshot from the same checked
    /// descriptor it will later write. Never produce a plan from arbitrary
    /// user-supplied bytes or a synthetic receipt.
    pub fn prepare(args: &PatchArgs, grant: EditGrant, before: &[u8]) -> Result<Self, PatchError> {
        grant.require()?;
        if before.len() > MAX_FILE_BYTES {
            return Err(PatchError::UnsafeTarget);
        }
        if digest_hex(before) != args.expected_sha256 {
            return Err(PatchError::Conflict);
        }
        let raw = std::str::from_utf8(before).map_err(|_| PatchError::UnsafeTarget)?;
        let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        if !well_formed(text) {
            return Err(PatchError::UnsafeTarget);
        }
        let newline = preferred_newline(text);
        let needle = adapt_newlines(&args.old_text, newline);
        let replacement = adapt_newlines(&args.new_text, newline);
        let start = text.find(&needle).ok_or(PatchError::Mismatch)?;
        // Rust match_indices skips overlaps. v4 indexOf(needle, start + 1)
        // rejects overlaps too, so resume from the next Unicode scalar boundary.
        let next_char = text[start..]
            .chars()
            .next()
            .ok_or(PatchError::Mismatch)?
            .len_utf8();
        if text[start + next_char..].contains(&needle) {
            return Err(PatchError::Mismatch);
        }
        let new_len = before.len() - needle.len() + replacement.len();
        if new_len > MAX_FILE_BYTES {
            return Err(PatchError::NoChangeOrTooLarge);
        }
        let mut after = Vec::with_capacity(new_len);
        if raw.starts_with('\u{feff}') {
            after.extend_from_slice(&[0xef, 0xbb, 0xbf]);
        }
        after.extend_from_slice(&text.as_bytes()[..start]);
        after.extend_from_slice(replacement.as_bytes());
        after.extend_from_slice(&text.as_bytes()[start + needle.len()..]);
        if after == before {
            return Err(PatchError::NoChangeOrTooLarge);
        }
        Ok(Self {
            relative: args.relative.clone(),
            #[cfg(test)]
            before: before.to_owned(),
            after,
        })
    }

    #[cfg(test)]
    #[allow(dead_code)] // exercised by the standalone contract tests
    pub fn original_bytes(&self) -> &[u8] {
        &self.before
    }

    pub fn replacement_bytes(&self) -> &[u8] {
        &self.after
    }

    /// Byte equality is necessary but not sufficient. This is the candidate
    /// v4 structuredContent value only AFTER a real same-handle write,
    /// durability check, full readback, exact target identity and link check.
    /// Not suitable for discovery, prediction, or an early success reply.
    pub fn candidate_result_after_byte_verification(&self, readback: &[u8]) -> Option<Value> {
        if readback != self.after {
            return None;
        }
        Some(json!({"status": "updated", "path": self.relative, "sha256": digest_hex(&self.after)}))
    }

    /// The v4 rollback decision classifies current bytes as old, a plausible
    /// partial positional write, or divergent. The caller must separately prove
    /// the same descriptor/identity, prevent concurrent writes and recheck live
    /// authority. A plausible prefix alone is not permission to restore.
    #[cfg(test)]
    #[allow(dead_code)] // exercised by the standalone contract tests
    pub fn classify_failed_write(&self, current: &[u8]) -> RollbackEvidence {
        if current == self.before {
            return RollbackEvidence::Original;
        }
        if current.len() > MAX_FILE_BYTES {
            return RollbackEvidence::Divergent;
        }
        if current == self.after {
            return RollbackEvidence::PlausiblyOurWrite;
        }
        let prefix = self
            .after
            .iter()
            .zip(current)
            .take_while(|(a, b)| a == b)
            .count();
        if current.len() == prefix.max(self.before.len())
            && current[prefix..] == self.before[prefix.min(self.before.len())..]
        {
            RollbackEvidence::PlausiblyOurWrite
        } else {
            RollbackEvidence::Divergent
        }
    }
}

#[cfg(test)]
#[allow(dead_code)] // exercised by the standalone contract tests
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RollbackEvidence {
    Original,
    PlausiblyOurWrite,
    Divergent,
}
