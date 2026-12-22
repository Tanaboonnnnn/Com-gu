//! One-shot Status client wire for the current native status host.
//!
//! No profile lookup, OS peer admission, IPC connection, deadline, method
//! selection or retry. A caller must already own the verified local stream and
//! the current control secret. This codec is not a v4 status response decoder.

use super::Challenge;
use std::io::Write;

const TOKEN_LEN: usize = 64;
const REQUEST_PREFIX: &[u8] = b"{\"token\":\"";
const REQUEST_SUFFIX: &[u8] = b"\",\"method\":\"status\"}\n";
const REQUEST_LEN: usize = REQUEST_PREFIX.len() + TOKEN_LEN + REQUEST_SUFFIX.len();
pub const STATUS_REPLY_LIMIT: usize = 256;

const HELD: &[u8] = b"{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\"}}\n";
const DENIED: &[u8] = b"{\"ok\":false,\"error\":\"Control request denied\"}\n";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusWriteError {
    TokenUnavailable,
    TransportUnavailable,
}

/// Write one fixed v4-compatible Status request to an already admitted local
/// peer. A failure after any write may leave a partial frame; the caller must
/// close that exchange, not retry or reuse the stream. No flush is performed.
pub fn write_status_request(secret: &str, writer: &mut impl Write) -> Result<(), StatusWriteError> {
    Challenge::from_verified_profile(secret).map_err(|_| StatusWriteError::TokenUnavailable)?;
    let prefix_end = REQUEST_PREFIX.len();
    let token_end = prefix_end + TOKEN_LEN;
    let mut frame = [0_u8; REQUEST_LEN];
    frame[..prefix_end].copy_from_slice(REQUEST_PREFIX);
    frame[prefix_end..token_end].copy_from_slice(secret.as_bytes());
    frame[token_end..].copy_from_slice(REQUEST_SUFFIX);
    let mut offset = 0;
    while offset < frame.len() {
        let pending = &frame[offset..];
        match writer.write(pending) {
            Ok(n) if n > 0 && n <= pending.len() => offset += n,
            _ => return Err(StatusWriteError::TransportUnavailable),
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusReply {
    /// The current one-shot health receipt, not a durable lease, grant or
    /// readiness signal. In particular its storage is explicitly not opened.
    LeaseHeldStorageNotOpened,
    Refused,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Method, read_once};
    use std::io::{self, Cursor};

    const SYNTHETIC: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const HEALTH: &[u8] =
        b"{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\"}}\n";
    const REFUSAL: &[u8] = b"{\"ok\":false,\"error\":\"Control request denied\"}\n";

    #[test]
    fn fixed_v4_status_frame_matches_the_native_admission_parser() {
        let mut wire = Vec::new();
        write_status_request(SYNTHETIC, &mut wire).unwrap();
        assert_eq!(
            wire.as_slice(),
            b"{\"token\":\"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\",\"method\":\"status\"}\n"
        );
        let challenge = Challenge::from_verified_profile(SYNTHETIC).unwrap();
        assert_eq!(
            read_once(&mut Cursor::new(wire), &challenge),
            Ok(Method::Status)
        );
    }

    #[test]
    fn invalid_token_never_writes_part_of_a_request() {
        let mut output = Vec::new();
        let non_hex = "z".repeat(64);
        for secret in ["", &SYNTHETIC[..63], non_hex.as_str()] {
            assert_eq!(
                write_status_request(secret, &mut output),
                Err(StatusWriteError::TokenUnavailable)
            );
            assert!(output.is_empty());
        }
    }

    #[test]
    fn short_positive_writes_complete_one_frame() {
        struct ShortSink(Vec<u8>);
        impl Write for ShortSink {
            fn write(&mut self, input: &[u8]) -> io::Result<usize> {
                let count = input.len().min(3);
                self.0.extend_from_slice(&input[..count]);
                Ok(count)
            }

            fn flush(&mut self) -> io::Result<()> {
                panic!("the caller, not the codec, owns flushing")
            }
        }

        let mut sink = ShortSink(Vec::new());
        write_status_request(SYNTHETIC, &mut sink).unwrap();
        let mut expected = Vec::new();
        write_status_request(SYNTHETIC, &mut expected).unwrap();
        assert_eq!(sink.0, expected);
    }

    #[test]
    fn write_errors_abort_after_prior_progress_and_do_not_retry() {
        struct FailingSink(usize);
        impl Write for FailingSink {
            fn write(&mut self, _input: &[u8]) -> io::Result<usize> {
                self.0 += 1;
                match self.0 {
                    1 => Ok(3),
                    2 => Err(io::Error::from(io::ErrorKind::Interrupted)),
                    _ => panic!("a failed request must not be replayed"),
                }
            }

            fn flush(&mut self) -> io::Result<()> {
                panic!("a failed request must not be flushed")
            }
        }

        let mut sink = FailingSink(0);
        assert_eq!(
            write_status_request(SYNTHETIC, &mut sink),
            Err(StatusWriteError::TransportUnavailable)
        );
        assert_eq!(sink.0, 2);
    }

    #[test]
    fn only_existing_native_reply_values_are_reported() {
        assert_eq!(
            decode_status_reply(HEALTH),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert_eq!(decode_status_reply(REFUSAL), Ok(StatusReply::Refused));
        for malformed in [
            &b"{}\n"[..],
            &b"{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"opened\"}}\n"[..],
            &b"{\"ok\":true,\"data\":{\"runtime\":\"running\",\"mode\":\"desktop\"}}\n"[..],
            &b"{\"ok\":false,\"error\":\"some other reply\"}\n"[..],
        ] {
            assert_eq!(
                decode_status_reply(malformed),
                Err(StatusDecodeError::InvalidReply)
            );
        }
    }

    #[test]
    fn truncated_trailing_and_over_limit_replies_never_report_health() {
        assert_eq!(
            decode_status_reply(&HEALTH[..HEALTH.len() - 1]),
            Err(StatusDecodeError::Truncated)
        );
        assert_eq!(
            decode_status_reply(&[HEALTH, REFUSAL].concat()),
            Err(StatusDecodeError::TrailingData)
        );
        assert_eq!(
            decode_status_reply(&[b' '; STATUS_REPLY_LIMIT + 1]),
            Err(StatusDecodeError::TooLarge)
        );
    }
}
