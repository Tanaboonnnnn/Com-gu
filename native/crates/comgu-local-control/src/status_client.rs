//! One-shot authenticated local control client wire and bounded reply reader.
//!
//! No profile lookup, OS peer admission, IPC connection, deadline, method
//! selection or retry. A caller must already own the verified local stream and
//! the current control secret. This codec is not a v4 status response decoder.

use super::{Challenge, Method};
use crate::activity::valid_job_id;
use std::io::{Read, Write};

const TOKEN_LEN: usize = 64;
const REQUEST_PREFIX: &[u8] = b"{\"token\":\"";
const REQUEST_MIDDLE: &[u8] = b"\",\"method\":\"";
const REQUEST_SUFFIX: &[u8] = b"\"}\n";
mod reply;

pub use reply::{
    STATUS_REPLY_LIMIT, STATUS_VERSION_LIMIT, StatusDecodeError, StatusReply, StatusReport,
    decode_status_reply, decode_status_report, encode_status_version_reply,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusWriteError {
    TokenUnavailable,
    TransportUnavailable,
    InvalidRequest,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineReadError {
    TransportUnavailable,
    TooLarge,
    TrailingData,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplyReadError {
    TransportUnavailable,
    Decode(StatusDecodeError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExchangeError {
    Write(StatusWriteError),
    Read(ReplyReadError),
}

/// Write one fixed v4-compatible Status request to an already admitted local
/// peer. A failure after any write may leave a partial frame; the caller must
/// close that exchange, not retry or reuse the stream. No flush is performed.
pub fn write_status_request(secret: &str, writer: &mut impl Write) -> Result<(), StatusWriteError> {
    write_request(secret, Method::Status, writer)
}

/// Write one authenticated request frame for an admitted local method to an
/// already admitted local peer. A failure after any write may leave a partial
/// frame; the caller must close that exchange, not retry or reuse the stream.
/// No flush is performed.
pub fn write_request(
    secret: &str,
    method: Method,
    writer: &mut impl Write,
) -> Result<(), StatusWriteError> {
    write_request_with_id(secret, method, None, writer)
}

/// Write one authenticated request frame, optionally carrying the bounded job
/// id required by `activity.detail`. Every other method refuses an id.
pub fn write_request_with_id(
    secret: &str,
    method: Method,
    job_id: Option<&str>,
    writer: &mut impl Write,
) -> Result<(), StatusWriteError> {
    Challenge::from_verified_profile(secret).map_err(|_| StatusWriteError::TokenUnavailable)?;
    match (method, job_id) {
        (Method::ActivityDetail, Some(id)) if valid_job_id(id) => {}
        (Method::ActivityDetail, _) | (_, Some(_)) => {
            return Err(StatusWriteError::InvalidRequest);
        }
        (_, None) => {}
    }
    let name = method.wire_name().as_bytes();
    let id_len = job_id.map_or(0, |id| id.len() + 10);
    let mut frame = Vec::with_capacity(
        REQUEST_PREFIX.len()
            + TOKEN_LEN
            + REQUEST_MIDDLE.len()
            + name.len()
            + id_len
            + REQUEST_SUFFIX.len(),
    );
    frame.extend_from_slice(REQUEST_PREFIX);
    frame.extend_from_slice(secret.as_bytes());
    frame.extend_from_slice(REQUEST_MIDDLE);
    frame.extend_from_slice(name);
    if let Some(id) = job_id {
        frame.extend_from_slice(b"\",\"id\":\"");
        frame.extend_from_slice(id.as_bytes());
    }
    frame.extend_from_slice(REQUEST_SUFFIX);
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

/// Read one bounded reply line from an already admitted local stream. The
/// caller owns the transport deadline; a timeout or unverified EOF is not a
/// health receipt. Bytes after the first newline in the same read are trailing
/// data.
pub fn read_line_bounded(reader: &mut impl Read, limit: usize) -> Result<Vec<u8>, LineReadError> {
    let mut buffer = vec![0_u8; limit + 1];
    let mut filled = 0;
    loop {
        if filled == buffer.len() {
            return Err(LineReadError::TooLarge);
        }
        let read = match reader.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(LineReadError::TransportUnavailable),
        };
        filled += read;
        if let Some(position) = buffer[..filled].iter().position(|byte| *byte == b'\n') {
            if position + 1 != filled {
                return Err(LineReadError::TrailingData);
            }
            buffer.truncate(filled);
            return Ok(buffer);
        }
    }
    buffer.truncate(filled);
    Ok(buffer)
}

/// Read one bounded reply from an already admitted local stream. The caller
/// owns the transport deadline; a timeout or unverified EOF is not a health
/// receipt. Bytes after the first newline in the same read are trailing data.
pub fn read_reply(reader: &mut impl Read) -> Result<StatusReply, ReplyReadError> {
    let bytes = read_line_bounded(reader, STATUS_REPLY_LIMIT).map_err(|error| match error {
        LineReadError::TransportUnavailable => ReplyReadError::TransportUnavailable,
        LineReadError::TooLarge => ReplyReadError::Decode(StatusDecodeError::TooLarge),
        LineReadError::TrailingData => ReplyReadError::Decode(StatusDecodeError::TrailingData),
    })?;
    decode_status_reply(&bytes).map_err(ReplyReadError::Decode)
}

/// Write one authenticated request and read its bounded reply on the same
/// stream. A failed write is never replayed.
pub fn exchange(
    secret: &str,
    method: Method,
    stream: &mut (impl Read + Write),
) -> Result<StatusReply, ExchangeError> {
    write_request(secret, method, stream).map_err(ExchangeError::Write)?;
    stream
        .flush()
        .map_err(|_| ExchangeError::Write(StatusWriteError::TransportUnavailable))?;
    read_reply(stream).map_err(ExchangeError::Read)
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
    fn every_admitted_method_round_trips_through_the_server_parser() {
        let challenge = Challenge::from_verified_profile(SYNTHETIC).unwrap();
        for method in [
            Method::Status,
            Method::Connect,
            Method::Disconnect,
            Method::Shutdown,
            Method::Reload,
            Method::ToolsState,
            Method::ConnectionsState,
            Method::SettingsSummary,
        ] {
            let mut wire = Vec::new();
            write_request(SYNTHETIC, method, &mut wire).unwrap();
            assert_eq!(read_once(&mut Cursor::new(wire), &challenge), Ok(method));
        }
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

    #[test]
    fn bounded_reply_reader_accepts_chunked_health_and_refuses_oversize() {
        struct Chunked<'a>(&'a [u8], usize);
        impl Read for Chunked<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let count = self.0.len().min(self.1).min(buffer.len());
                buffer[..count].copy_from_slice(&self.0[..count]);
                self.0 = &self.0[count..];
                Ok(count)
            }
        }
        assert_eq!(
            read_reply(&mut Chunked(HEALTH, 1)),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert_eq!(
            read_reply(&mut Chunked(REFUSAL, 2)),
            Ok(StatusReply::Refused)
        );
        assert_eq!(
            read_reply(&mut Cursor::new(&HEALTH[..HEALTH.len() - 1])),
            Err(ReplyReadError::Decode(StatusDecodeError::Truncated))
        );
        assert_eq!(
            read_reply(&mut Cursor::new([HEALTH, REFUSAL].concat())),
            Err(ReplyReadError::Decode(StatusDecodeError::TrailingData))
        );
        assert_eq!(
            read_reply(&mut Cursor::new(vec![b' '; STATUS_REPLY_LIMIT + 1])),
            Err(ReplyReadError::Decode(StatusDecodeError::TooLarge))
        );
    }

    #[test]
    fn activity_frames_round_trip_through_the_server_parser() {
        let challenge = Challenge::from_verified_profile(SYNTHETIC).unwrap();
        let mut wire = Vec::new();
        write_request(SYNTHETIC, Method::ActivityList, &mut wire).unwrap();
        assert_eq!(
            wire.as_slice(),
            b"{\"token\":\"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\",\"method\":\"activity.list\"}\n"
        );
        assert_eq!(
            crate::read_request(&mut Cursor::new(wire), &challenge),
            Ok(crate::Request::new(Method::ActivityList))
        );
        let mut wire = Vec::new();
        write_request_with_id(SYNTHETIC, Method::ActivityDetail, Some("job-12"), &mut wire)
            .unwrap();
        assert_eq!(
            wire.as_slice(),
            b"{\"token\":\"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\",\"method\":\"activity.detail\",\"id\":\"job-12\"}\n"
        );
        assert_eq!(
            crate::read_request(&mut Cursor::new(wire), &challenge),
            Ok(crate::Request::activity_detail("job-12"))
        );
    }

    #[test]
    fn activity_id_is_required_only_for_detail_and_never_partially_written() {
        let mut output = Vec::new();
        assert_eq!(
            write_request(SYNTHETIC, Method::ActivityDetail, &mut output),
            Err(StatusWriteError::InvalidRequest)
        );
        assert_eq!(
            write_request_with_id(SYNTHETIC, Method::Status, Some("job-1"), &mut output),
            Err(StatusWriteError::InvalidRequest)
        );
        assert_eq!(
            write_request_with_id(
                SYNTHETIC,
                Method::ActivityDetail,
                Some("job 1"),
                &mut output
            ),
            Err(StatusWriteError::InvalidRequest)
        );
        assert!(output.is_empty());
    }

    #[test]
    fn bounded_line_reader_accepts_chunked_lines_and_refuses_oversize_or_trailing() {
        struct Chunked<'a>(&'a [u8], usize);
        impl Read for Chunked<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let count = self.0.len().min(self.1).min(buffer.len());
                buffer[..count].copy_from_slice(&self.0[..count]);
                self.0 = &self.0[count..];
                Ok(count)
            }
        }
        assert_eq!(
            read_line_bounded(&mut Chunked(HEALTH, 1), STATUS_REPLY_LIMIT),
            Ok(HEALTH.to_vec())
        );
        assert_eq!(
            read_line_bounded(
                &mut Cursor::new(vec![b' '; STATUS_REPLY_LIMIT + 1]),
                STATUS_REPLY_LIMIT
            ),
            Err(LineReadError::TooLarge)
        );
        assert_eq!(
            read_line_bounded(
                &mut Cursor::new([HEALTH, REFUSAL].concat()),
                STATUS_REPLY_LIMIT
            ),
            Err(LineReadError::TrailingData)
        );
    }

    #[test]
    fn exchange_writes_one_frame_and_decodes_the_reply() {
        struct Duplex {
            incoming: Cursor<Vec<u8>>,
            outgoing: Vec<u8>,
        }
        impl Read for Duplex {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                self.incoming.read(buffer)
            }
        }
        impl Write for Duplex {
            fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
                self.outgoing.extend_from_slice(buffer);
                Ok(buffer.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut duplex = Duplex {
            incoming: Cursor::new(HEALTH.to_vec()),
            outgoing: Vec::new(),
        };
        assert_eq!(
            exchange(SYNTHETIC, Method::Shutdown, &mut duplex),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        let challenge = Challenge::from_verified_profile(SYNTHETIC).unwrap();
        assert_eq!(
            read_once(&mut Cursor::new(duplex.outgoing), &challenge),
            Ok(Method::Shutdown)
        );
    }

    #[test]
    fn state_frames_round_trip_through_the_server_parser() {
        let challenge = Challenge::from_verified_profile(SYNTHETIC).unwrap();
        for (method, name) in [
            (Method::ToolsState, "tools.state"),
            (Method::ConnectionsState, "connections.state"),
            (Method::SettingsSummary, "settings.summary"),
        ] {
            let mut wire = Vec::new();
            write_request(SYNTHETIC, method, &mut wire).unwrap();
            assert_eq!(
                wire.as_slice(),
                format!("{{\"token\":\"{SYNTHETIC}\",\"method\":\"{name}\"}}\n").as_bytes()
            );
            assert_eq!(
                crate::read_request(&mut Cursor::new(wire), &challenge),
                Ok(crate::Request::new(method))
            );
        }
    }
}
