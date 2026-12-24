//! Exact bounded one-shot v5 Status reply, shared independently of request authentication.

pub const STATUS_REPLY_LIMIT: usize = 256;
pub const STATUS_VERSION_LIMIT: usize = 64;

const HELD: &[u8] = b"{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\"}}\n";
const HELD_VERSION_PREFIX: &[u8] =
    b"{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\",\"version\":\"";
const HELD_VERSION_SUFFIX: &[u8] = b"\"}}\n";
const DENIED: &[u8] = b"{\"ok\":false,\"error\":\"Control request denied\"}\n";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusReply {
    /// The current one-shot health receipt, not a durable lease, grant or
    /// readiness signal. In particular its storage is explicitly not opened.
    LeaseHeldStorageNotOpened,
    Refused,
}

impl StatusReply {
    /// The exact wire bytes for this reply, including the trailing LF.
    pub fn wire_bytes(self) -> &'static [u8] {
        match self {
            Self::LeaseHeldStorageNotOpened => HELD,
            Self::Refused => DENIED,
        }
    }
}

/// One decoded status reply plus the additive Core version when the Core
/// reported it. Older exact health replies decode with `version: None`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StatusReport {
    pub reply: StatusReply,
    pub version: Option<String>,
}

impl StatusReport {
    /// The exact wire bytes for this report, including the trailing LF.
    pub fn wire_bytes(&self) -> Vec<u8> {
        match (self.reply, self.version.as_deref()) {
            (StatusReply::LeaseHeldStorageNotOpened, Some(version)) if valid_version(version) => {
                encode_versioned_held(version)
            }
            (reply, _) => reply.wire_bytes().to_vec(),
        }
    }
}

/// Encode the additive versioned health receipt. An invalid version falls
/// back to the exact unversioned health receipt.
pub fn encode_status_version_reply(version: &str) -> Vec<u8> {
    if valid_version(version) {
        encode_versioned_held(version)
    } else {
        HELD.to_vec()
    }
}

fn encode_versioned_held(version: &str) -> Vec<u8> {
    let mut bytes =
        Vec::with_capacity(HELD_VERSION_PREFIX.len() + version.len() + HELD_VERSION_SUFFIX.len());
    bytes.extend_from_slice(HELD_VERSION_PREFIX);
    bytes.extend_from_slice(version.as_bytes());
    bytes.extend_from_slice(HELD_VERSION_SUFFIX);
    bytes
}

fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= STATUS_VERSION_LIMIT
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+'))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusDecodeError {
    TooLarge,
    Truncated,
    TrailingData,
    InvalidReply,
}

/// Decode the complete reply from this exact native status host. The caller
/// bounds reads to STATUS_REPLY_LIMIT and verifies transport completion; a
/// timeout or unverified EOF is not a health receipt. Unknown shapes (including
/// v4's broader reply) are invalid, never downgraded to the known health.
pub fn decode_status_reply(reply: &[u8]) -> Result<StatusReply, StatusDecodeError> {
    decode_status_report(reply).map(|report| report.reply)
}

/// Decode the complete status reply including the additive Core version when
/// present. The exact unversioned health receipt and refusal remain valid.
pub fn decode_status_report(reply: &[u8]) -> Result<StatusReport, StatusDecodeError> {
    if reply.len() > STATUS_REPLY_LIMIT {
        return Err(StatusDecodeError::TooLarge);
    }
    let newline = reply
        .iter()
        .position(|byte| *byte == b'\n')
        .ok_or(StatusDecodeError::Truncated)?;
    if newline + 1 != reply.len() {
        return Err(StatusDecodeError::TrailingData);
    }
    if reply == HELD {
        return Ok(StatusReport {
            reply: StatusReply::LeaseHeldStorageNotOpened,
            version: None,
        });
    }
    if reply == DENIED {
        return Ok(StatusReport {
            reply: StatusReply::Refused,
            version: None,
        });
    }
    if let Some(version) = parse_versioned_held(reply) {
        return Ok(StatusReport {
            reply: StatusReply::LeaseHeldStorageNotOpened,
            version: Some(version),
        });
    }
    Err(StatusDecodeError::InvalidReply)
}

fn parse_versioned_held(reply: &[u8]) -> Option<String> {
    let body = reply.strip_prefix(HELD_VERSION_PREFIX)?;
    let body = body.strip_suffix(HELD_VERSION_SUFFIX)?;
    let version = std::str::from_utf8(body).ok()?;
    if !valid_version(version) {
        return None;
    }
    Some(version.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_health_and_refusal_still_decode_without_a_version() {
        assert_eq!(
            decode_status_report(HELD),
            Ok(StatusReport {
                reply: StatusReply::LeaseHeldStorageNotOpened,
                version: None,
            })
        );
        assert_eq!(
            decode_status_report(DENIED),
            Ok(StatusReport {
                reply: StatusReply::Refused,
                version: None,
            })
        );
        assert_eq!(
            decode_status_reply(HELD),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert_eq!(decode_status_reply(DENIED), Ok(StatusReply::Refused));
    }

    #[test]
    fn versioned_health_round_trips_and_keeps_existing_decoders_working() {
        let encoded = encode_status_version_reply("5.0.0-dev.0");
        assert_eq!(
            encoded,
            b"{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\",\"version\":\"5.0.0-dev.0\"}}\n"
        );
        assert_eq!(
            decode_status_reply(&encoded),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert_eq!(
            decode_status_report(&encoded),
            Ok(StatusReport {
                reply: StatusReply::LeaseHeldStorageNotOpened,
                version: Some("5.0.0-dev.0".to_owned()),
            })
        );
        let report = StatusReport {
            reply: StatusReply::LeaseHeldStorageNotOpened,
            version: Some("5.0.0-dev.0".to_owned()),
        };
        assert_eq!(report.wire_bytes(), encoded);
    }

    #[test]
    fn invalid_versions_fall_back_or_are_refused() {
        assert_eq!(encode_status_version_reply(""), HELD);
        assert_eq!(encode_status_version_reply("bad version"), HELD);
        assert_eq!(encode_status_version_reply(&"a".repeat(65)), HELD);
        for bad in [
            b"{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\",\"version\":\"\"}}\n".as_slice(),
            b"{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\",\"version\":\"bad version\"}}\n",
            b"{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\",\"version\":\"5.0\",\"extra\":true}}\n",
            b"{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\",\"version\":\"5.0\"}}\r\n",
        ] {
            assert_eq!(
                decode_status_report(bad),
                Err(StatusDecodeError::InvalidReply),
                "{:?}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn truncated_trailing_and_over_limit_versioned_replies_are_refused() {
        let encoded = encode_status_version_reply("5.0.0-dev.0");
        assert_eq!(
            decode_status_report(&encoded[..encoded.len() - 1]),
            Err(StatusDecodeError::Truncated)
        );
        let mut trailing = encoded.clone();
        trailing.extend_from_slice(b"x");
        assert_eq!(
            decode_status_report(&trailing),
            Err(StatusDecodeError::TrailingData)
        );
        assert_eq!(
            decode_status_report(&[b' '; STATUS_REPLY_LIMIT + 1]),
            Err(StatusDecodeError::TooLarge)
        );
    }
}
