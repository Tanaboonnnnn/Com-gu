#![forbid(unsafe_code)]

//! Bounded local control framing, token handling and local transport.
//!
//! `read_once` admits one authenticated request frame for a listener that
//! already owns the verified profile secret. `status_client` writes one
//! authenticated request and decodes the bounded reply. `token` reads or
//! creates the private `control.token` file. `transport` carries those frames
//! over a Unix domain socket or a Windows named pipe.

pub mod status_client;
pub mod token;
pub mod transport;

use serde::Deserialize;
use std::{borrow::Cow, io::BufRead};
use subtle::ConstantTimeEq;

pub const FRAME_LIMIT: usize = 16 * 1024;

/// A trusted caller supplies the already opened/approved profile secret.
pub struct Challenge([u8; 64]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Status,
    Connect,
    Disconnect,
    Shutdown,
    Reload,
}

impl Method {
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Connect => "connect",
            Self::Disconnect => "disconnect",
            Self::Shutdown => "shutdown",
            Self::Reload => "reload",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Denied;

impl Challenge {
    pub fn from_verified_profile(secret: &str) -> Result<Self, Denied> {
        let bytes: [u8; 64] = secret.as_bytes().try_into().map_err(|_| Denied)?;
        if !bytes.iter().all(u8::is_ascii_hexdigit) {
            return Err(Denied);
        }
        Ok(Self(bytes))
    }
}

/// One authenticated frame per connection. Callers must close after invoking
/// this and separately enforce local peer/OS/profile policy and any operation
/// authority. An admitted method does not schedule or execute anything.
pub fn read_once(reader: &mut impl BufRead, challenge: &Challenge) -> Result<Method, Denied> {
    // Scan and store at most FRAME_LIMIT bytes, including the delimiter.
    let mut frame = Vec::with_capacity(256);
    loop {
        let chunk = reader.fill_buf().map_err(|_| Denied)?;
        if chunk.is_empty() {
            return Err(Denied);
        }
        let remaining = FRAME_LIMIT - frame.len();
        let prefix = &chunk[..chunk.len().min(remaining)];
        let delimiter = prefix.iter().position(|byte| *byte == b'\n');
        if delimiter.is_none() && prefix.len() == remaining {
            return Err(Denied);
        }
        let count = delimiter.map_or(prefix.len(), |i| i + 1);
        frame.extend_from_slice(&chunk[..count]);
        reader.consume(count);
        if delimiter.is_some() {
            break;
        }
    }
    #[derive(Deserialize)]
    struct Request<'a> {
        #[serde(borrow)]
        token: Cow<'a, str>,
        #[serde(borrow)]
        method: Cow<'a, str>,
    }
    let document = &frame[..frame.len() - 1];
    // A derived Deserialize struct also accepts positional representations.
    // The local control wire only admits an object with named fields.
    if document
        .iter()
        .find(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
        != Some(&b'{')
    {
        return Err(Denied);
    }
    let parsed: Request<'_> = serde_json::from_slice(document).map_err(|_| Denied)?;
    let presented: &[u8; 64] = parsed.token.as_bytes().try_into().map_err(|_| Denied)?;
    if !bool::from(challenge.0.ct_eq(presented)) {
        return Err(Denied);
    }

    match parsed.method.as_ref() {
        "status" => Ok(Method::Status),
        "connect" => Ok(Method::Connect),
        "disconnect" => Ok(Method::Disconnect),
        "shutdown" => Ok(Method::Shutdown),
        "reload" => Ok(Method::Reload),
        _ => Err(Denied),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Cursor};

    const SYNTHETIC: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn checked(line: &str) -> Result<Method, Denied> {
        let key = Challenge::from_verified_profile(SYNTHETIC).unwrap();
        let mut split = BufReader::with_capacity(3, Cursor::new(line.as_bytes()));
        read_once(&mut split, &key)
    }

    #[test]
    fn authenticates_across_small_chunks() {
        let line = format!("{{\"token\":\"{SYNTHETIC}\",\"method\":\"status\"}}\r\n");
        assert_eq!(checked(&line), Ok(Method::Status));
    }

    #[test]
    fn rejects_invalid_secret_syntax_and_case_sensitive_unknown_credentials() {
        assert!(Challenge::from_verified_profile(&"z".repeat(64)).is_err());
        assert!(Challenge::from_verified_profile(&"a".repeat(63)).is_err());
        let wrong = SYNTHETIC.to_uppercase();
        assert_eq!(
            checked(&format!(
                "{{\"token\":\"{wrong}\",\"method\":\"status\"}}\n"
            )),
            Err(Denied)
        );
    }

    #[test]
    fn rejects_duplicate_credentials_or_no_newline_without_echo() {
        let line = format!(
            "{{\"token\":\"{SYNTHETIC}\",\"token\":\"{SYNTHETIC}\",\"method\":\"status\"}}\n"
        );
        assert_eq!(checked(&line), Err(Denied));
        assert_eq!(
            checked(&format!(
                "{{\"token\":\"{SYNTHETIC}\",\"method\":\"status\"}}"
            )),
            Err(Denied)
        );
    }

    #[test]
    fn permits_exact_bounded_frame_and_refuses_one_byte_extra() {
        let start =
            format!("{{\"token\":\"{SYNTHETIC}\",\"method\":\"reload\",\"fixture_padding\":\"");
        let end = "\"}\n";
        let bounded = format!(
            "{start}{}{end}",
            " ".repeat(FRAME_LIMIT - start.len() - end.len())
        );
        assert_eq!(bounded.len(), FRAME_LIMIT);
        assert_eq!(checked(&bounded), Ok(Method::Reload));
        let oversize = format!(" {bounded}");
        assert_eq!(checked(&oversize), Err(Denied));
    }
    #[test]
    fn unknown_commands_and_duplicate_methods_never_turn_into_intents() {
        let unknown = format!("{{\"token\":\"{SYNTHETIC}\",\"method\":\"other\"}}\n");
        assert_eq!(checked(&unknown), Err(Denied));
        let duplicated = format!(
            "{{\"token\":\"{SYNTHETIC}\",\"method\":\"status\",\"method\":\"shutdown\"}}\n"
        );
        assert_eq!(checked(&duplicated), Err(Denied));
    }
    #[test]
    fn full_buffer_without_delimiter_does_not_request_more_input() {
        use std::io::{self, Read};
        struct Filled {
            offered: usize,
            bytes: Vec<u8>,
        }
        impl Read for Filled {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                unreachable!("bounded reader uses its buffered input")
            }
        }
        impl BufRead for Filled {
            fn fill_buf(&mut self) -> io::Result<&[u8]> {
                self.offered += 1;
                Ok(if self.offered == 1 { &self.bytes } else { &[] })
            }
            fn consume(&mut self, _: usize) {}
        }
        let challenge = Challenge::from_verified_profile(SYNTHETIC).unwrap();
        let mut stream = Filled {
            offered: 0,
            bytes: vec![b' '; FRAME_LIMIT],
        };
        assert_eq!(read_once(&mut stream, &challenge), Err(Denied));
        assert_eq!(stream.offered, 1);
    }
    #[test]
    fn control_message_must_be_a_json_object() {
        let positional = format!("[\"{SYNTHETIC}\",\"status\"]\n");
        assert_eq!(checked(&positional), Err(Denied));
    }
}
