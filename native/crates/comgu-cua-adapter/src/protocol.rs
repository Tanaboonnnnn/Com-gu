//! Private newline-delimited JSON protocol spoken over the sidecar's stdio
//! pipes. There is no network transport and no public endpoint.
//!
//! Frames are strict: unknown message types, unknown fields, missing fields and
//! wrong value types are rejected so the adapter can fail closed.

use std::io::{self, BufRead};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::capability::{CapabilitySet, Operation};

/// The only protocol version this adapter speaks.
pub const PROTOCOL_VERSION: u32 = 1;

/// Frames the adapter writes to the driver's stdin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AdapterFrame {
    Ping {
        id: u64,
    },
    Execute {
        id: u64,
        op: Operation,
        payload: Value,
    },
    Cancel {
        id: u64,
    },
    Shutdown {},
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Frames the driver writes to its stdout.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum DriverFrame {
    Ready {
        protocol: u32,
        capabilities: CapabilitySet,
    },
    Pong {
        id: u64,
    },
    #[serde(rename = "result")]
    JobResult {
        id: u64,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        applied: Option<bool>,
        #[serde(default, skip_serializing_if = "is_false")]
        cancelled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<Value>,
    },
}

/// Reads one newline-terminated frame, refusing frames longer than `limit`
/// bytes before buffering them in full.
pub(crate) fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    limit: usize,
) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return if line.is_empty() {
                Ok(None)
            } else {
                Ok(Some(line))
            };
        }
        let (chunk_len, done) = match available.iter().position(|&byte| byte == b'\n') {
            Some(position) => (position + 1, true),
            None => (available.len(), false),
        };
        if line.len().saturating_add(chunk_len) > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "frame exceeds the configured limit",
            ));
        }
        line.extend_from_slice(&available[..chunk_len]);
        reader.consume(chunk_len);
        if done {
            return Ok(Some(line));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capability::Capability;
    use std::io::Cursor;

    #[test]
    fn frames_round_trip() {
        let execute = AdapterFrame::Execute {
            id: 7,
            op: Operation::Control,
            payload: serde_json::json!({"x": 1}),
        };
        let text = serde_json::to_string(&execute).unwrap();
        assert_eq!(
            text,
            r#"{"type":"execute","id":7,"op":"control","payload":{"x":1}}"#
        );
        assert_eq!(
            serde_json::from_str::<AdapterFrame>(&text).unwrap(),
            execute
        );

        let ready = DriverFrame::Ready {
            protocol: PROTOCOL_VERSION,
            capabilities: CapabilitySet::SCREEN.union(CapabilitySet::CONTROL),
        };
        let text = serde_json::to_string(&ready).unwrap();
        assert_eq!(
            text,
            r#"{"type":"ready","protocol":1,"capabilities":["screen","control"]}"#
        );
        assert_eq!(serde_json::from_str::<DriverFrame>(&text).unwrap(), ready);

        let result = DriverFrame::JobResult {
            id: 3,
            ok: true,
            applied: None,
            cancelled: false,
            code: None,
            error: None,
            payload: Some(serde_json::json!({"ok": true})),
        };
        let text = serde_json::to_string(&result).unwrap();
        assert_eq!(
            text,
            r#"{"type":"result","id":3,"ok":true,"payload":{"ok":true}}"#
        );
        assert_eq!(serde_json::from_str::<DriverFrame>(&text).unwrap(), result);
    }

    #[test]
    fn driver_frames_reject_unknown_and_malformed_shapes() {
        assert!(
            serde_json::from_str::<DriverFrame>(r#"{"type":"pong","id":1,"extra":1}"#).is_err()
        );
        assert!(serde_json::from_str::<DriverFrame>(r#"{"type":"bogus"}"#).is_err());
        assert!(serde_json::from_str::<DriverFrame>(r#"{"type":"pong"}"#).is_err());
        assert!(serde_json::from_str::<DriverFrame>(r#"{"type":"pong","id":"1"}"#).is_err());
        assert!(
            serde_json::from_str::<DriverFrame>(
                r#"{"type":"ready","protocol":1,"capabilities":["screen","camera"]}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<DriverFrame>(
                r#"{"type":"result","id":1,"ok":true,"unexpected":true}"#
            )
            .is_err()
        );
        assert!(serde_json::from_str::<DriverFrame>("not json").is_err());
    }

    #[test]
    fn adapter_frames_reject_unknown_shapes() {
        assert!(serde_json::from_str::<AdapterFrame>(r#"{"type":"ping","id":1,"x":2}"#).is_err());
        assert!(
            serde_json::from_str::<AdapterFrame>(r#"{"type":"execute","id":1,"op":"fly"}"#)
                .is_err()
        );
        assert!(serde_json::from_str::<AdapterFrame>(r#"{"type":"shutdown","x":1}"#).is_err());
    }

    #[test]
    fn bounded_reader_splits_lines_and_refuses_oversized_frames() {
        let mut reader = Cursor::new(b"one\ntwo\r\nthree".to_vec());
        assert_eq!(
            read_bounded_line(&mut reader, 16).unwrap(),
            Some(b"one\n".to_vec())
        );
        assert_eq!(
            read_bounded_line(&mut reader, 16).unwrap(),
            Some(b"two\r\n".to_vec())
        );
        assert_eq!(
            read_bounded_line(&mut reader, 16).unwrap(),
            Some(b"three".to_vec())
        );
        assert_eq!(read_bounded_line(&mut reader, 16).unwrap(), None);

        let mut reader = Cursor::new(b"0123456789\n".to_vec());
        assert!(read_bounded_line(&mut reader, 8).is_err());
    }

    #[test]
    fn capability_names_match_wire_names() {
        let names: Vec<&str> = Capability::ALL.iter().map(|c| c.name()).collect();
        assert_eq!(
            names,
            vec!["screen", "control", "clipboard_read", "clipboard_write"]
        );
    }
}
