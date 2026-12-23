//! Inbound `x-request-id` extraction and normalization.
//!
//! Mirrors the v4.1.7 join key: only the part before the first `/` matches
//! the conversation that issued the call, and duplicate headers fail closed
//! rather than picking one value.

/// Normalizes the raw `x-request-id` header values of one HTTP request.
///
/// Returns `None` when the header is absent, repeated, empty, or does not
/// normalize to 1..=100 ASCII alphanumeric/`_`/`-` characters.
#[must_use]
pub fn normalize_request_id(values: &[&str]) -> Option<String> {
    if values.len() != 1 {
        return None;
    }
    let raw = values[0];
    if raw.is_empty() {
        return None;
    }
    let id = raw.split('/').next().unwrap_or("").trim();
    if id.is_empty() || id.len() > 100 {
        return None;
    }
    if !id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return None;
    }
    Some(id.to_owned())
}
