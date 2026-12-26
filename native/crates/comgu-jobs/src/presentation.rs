//! Local owner-facing projections only. These never authorize a tool, run a
//! command or supply input to a replay. Do not display serialized job payloads.
use std::borrow::Cow;

/// Profile-local predicate supplied by the Core after it loads its actual
/// credentials. No globals, persistence, formatting or renderer access.
#[derive(Clone)]
pub struct ActivityFilter {
    matches: std::sync::Arc<dyn Fn(&str) -> bool + Send + Sync>,
    unavailable: bool,
}
impl Default for ActivityFilter {
    fn default() -> Self {
        Self::new(|_| false)
    }
}
impl ActivityFilter {
    pub fn new(known: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        Self {
            matches: std::sync::Arc::new(known),
            unavailable: false,
        }
    }
    pub fn credential_unavailable() -> Self {
        Self {
            matches: std::sync::Arc::new(|_| true),
            unavailable: true,
        }
    }
    pub fn capture_unavailable(&self) -> bool {
        self.unavailable
    }
    /// Check the actual profile credential matcher even when a PTY field
    /// still contains a control sequence that must never be displayed.
    pub fn matches_configured(&self, raw: &str) -> bool {
        (self.matches)(raw)
    }
    pub fn display<'a>(&self, raw: &'a str) -> Cow<'a, str> {
        if (self.matches)(raw) {
            Cow::Borrowed(REDACTED)
        } else {
            display(raw)
        }
    }
}

pub const REDACTED: &str = "[redacted]";

/// Suppress the entire field, including adjacent values and multiline bodies,
/// rather than trying to splice a secret out of a shell command. Arbitrary
/// unlabelled text cannot universally be identified as a secret.
pub fn sensitive(raw: &str) -> bool {
    let s = raw.to_ascii_lowercase();
    s.contains(REDACTED)
        || [
            "authorization",
            "bearer",
            "credential",
            "password",
            "passwd",
            "secret",
            "cookie",
            "token",
            "api_key",
            "api-key",
            "apikey",
            "private key",
            "client-id",
            "client_id",
            "pin=",
            "pin:",
            "--pin",
            "sk-",
            "ghp_",
            "github_pat_",
            "gho_",
            "ghu_",
            "ghs_",
            "ghr_",
            "aiza",
            "akia",
            "eyj",
            "xoxb-",
            "xoxp-",
            "sshpass",
            "printenv",
        ]
        .iter()
        .any(|sensitive| s.contains(sensitive))
        || raw.split("://").skip(1).any(|part| {
            part.split(['/', ' ', '\n'])
                .next()
                .is_some_and(|authority| authority.contains('@'))
        })
        // Gemini issues 43 base64url characters for opaque OAuth tokens;
        // do not rely on a label (or a mixture of letters and numbers).
        || raw.split(|c:char|!c.is_ascii_alphanumeric() && !matches!(c,'-'|'_')).any(|word|word.len()>=43)
        || raw.contains('\u{1b}')
        || raw.contains('\0')
        || raw
            .chars()
            .any(|ch| matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        || s.split(|c: char| !c.is_ascii_alphanumeric()).any(|chunk| {
            chunk.len() >= 32
                && chunk.bytes().any(|b| b.is_ascii_digit())
                && chunk.bytes().any(|b| b.is_ascii_alphabetic())
        })
}

pub fn display(raw: &str) -> Cow<'_, str> {
    if sensitive(raw) {
        Cow::Borrowed(REDACTED)
    } else if raw
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        Cow::Owned(
            raw.chars()
                .map(|c| {
                    if c.is_control() && !matches!(c, '\n' | '\t') {
                        ' '
                    } else {
                        c
                    }
                })
                .collect(),
        )
    } else {
        Cow::Borrowed(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn whole_fields_are_withheld_including_neighboring_values() {
        for raw in [
            "cmd --password 'one two'",
            "Authorization: Bearer abc",
            "key=sk-demo",
            "https://u:p@host/path",
            // Synthetic header only. Never include a real key in a regression fixture.
            concat!("before\n-----BEGIN ", "PRIVATE KEY", "-----"),
            "AAEEFF012345678901234567890123456789xyz",
        ] {
            assert_eq!(display(raw), REDACTED);
        }
        assert_eq!(display("cargo fmt --check"), "cargo fmt --check");
    }
}
