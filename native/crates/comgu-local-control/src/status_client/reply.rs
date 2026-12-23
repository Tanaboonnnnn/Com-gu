//! Exact bounded one-shot v5 Status reply, shared independently of request authentication.

pub const STATUS_REPLY_LIMIT: usize = 256;

const HELD: &[u8] = b"{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\"}}\n";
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
        Ok(StatusReply::LeaseHeldStorageNotOpened)
    } else if reply == DENIED {
        Ok(StatusReply::Refused)
    } else {
        Err(StatusDecodeError::InvalidReply)
    }
}
