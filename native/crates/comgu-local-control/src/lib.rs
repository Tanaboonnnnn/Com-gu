#![forbid(unsafe_code)]

//! Bounded local control framing, token handling and local transport.
//!
//! `read_once` admits one authenticated request frame for a listener that
//! already owns the verified profile secret. `read_request` additionally
//! carries the bounded job id for read-only Activity detail requests.
//! `status_client` writes one authenticated request and decodes the bounded
//! reply. `host` owns the authenticated host loop and the `Dispatch` seam a
//! profile owner implements. `token` reads or creates the private
//! `control.token` file. `transport` carries those frames over a Unix domain
//! socket or a Windows named pipe. `activity` holds the bounded read-only
//! Activity wire codec. `state` holds the bounded read-only state wire codec
//! for `tools.state`, `connections.state` and `settings.summary`.

pub mod activity;
pub mod host;
pub mod state;
pub mod status_client;
pub mod token;
pub mod transport;
#[cfg(windows)]
pub mod windows_client;

use activity::{
    ActivityError, ActivityJobDetail, ActivityListData, encode_detail_reply, encode_error_reply,
    encode_list_reply, valid_job_id,
};
use serde::Deserialize;
use state::{
    ConnectionsStateData, SettingsSummaryData, StateError, ToolsStateData,
    encode_connections_state_reply, encode_settings_summary_reply, encode_state_error_reply,
    encode_tools_state_reply,
};
use status_client::{StatusReply, StatusReport};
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
    ActivityList,
    ActivityDetail,
    ToolsState,
    ConnectionsState,
    SettingsSummary,
}

impl Method {
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Connect => "connect",
            Self::Disconnect => "disconnect",
            Self::Shutdown => "shutdown",
            Self::Reload => "reload",
            Self::ActivityList => "activity.list",
            Self::ActivityDetail => "activity.detail",
            Self::ToolsState => "tools.state",
            Self::ConnectionsState => "connections.state",
            Self::SettingsSummary => "settings.summary",
        }
    }

    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "status" => Some(Self::Status),
            "connect" => Some(Self::Connect),
            "disconnect" => Some(Self::Disconnect),
            "shutdown" => Some(Self::Shutdown),
            "reload" => Some(Self::Reload),
            "activity.list" => Some(Self::ActivityList),
            "activity.detail" => Some(Self::ActivityDetail),
            "tools.state" => Some(Self::ToolsState),
            "connections.state" => Some(Self::ConnectionsState),
            "settings.summary" => Some(Self::SettingsSummary),
            _ => None,
        }
    }

    pub fn is_activity(self) -> bool {
        matches!(self, Self::ActivityList | Self::ActivityDetail)
    }

    pub fn is_state(self) -> bool {
        matches!(
            self,
            Self::ToolsState | Self::ConnectionsState | Self::SettingsSummary
        )
    }
}

/// One authenticated local control request. Only `activity.detail` carries a
/// bounded job id; every other method refuses an id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    pub job_id: Option<String>,
}

impl Request {
    pub fn new(method: Method) -> Self {
        Self {
            method,
            job_id: None,
        }
    }

    pub fn activity_detail(id: impl Into<String>) -> Self {
        Self {
            method: Method::ActivityDetail,
            job_id: Some(id.into()),
        }
    }
}

/// One bounded reply on the authenticated local control channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    Status(StatusReply),
    StatusReport(StatusReport),
    ToolsState(ToolsStateData),
    ConnectionsState(ConnectionsStateData),
    SettingsSummary(SettingsSummaryData),
    StateError(StateError),
    ActivityList(ActivityListData),
    ActivityDetail(ActivityJobDetail),
    ActivityError(ActivityError),
}

impl Reply {
    /// The exact wire bytes for this reply, including the trailing LF.
    pub fn wire_bytes(&self) -> Vec<u8> {
        match self {
            Self::Status(reply) => reply.wire_bytes().to_vec(),
            Self::StatusReport(report) => report.wire_bytes(),
            Self::ToolsState(data) => encode_tools_state_reply(data),
            Self::ConnectionsState(data) => encode_connections_state_reply(data),
            Self::SettingsSummary(data) => encode_settings_summary_reply(data),
            Self::StateError(error) => encode_state_error_reply(*error),
            Self::ActivityList(data) => encode_list_reply(data),
            Self::ActivityDetail(data) => encode_detail_reply(data),
            Self::ActivityError(error) => encode_error_reply(*error),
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
    let request = read_request(reader, challenge)?;
    if request.job_id.is_some() {
        return Err(Denied);
    }
    Ok(request.method)
}

/// Read one authenticated request frame, including the bounded job id for
/// `activity.detail`. The frame is bounded to `FRAME_LIMIT` bytes and must be
/// one JSON object with named fields.
pub fn read_request(reader: &mut impl BufRead, challenge: &Challenge) -> Result<Request, Denied> {
    let frame = read_frame(reader)?;
    #[derive(Deserialize)]
    struct WireRequest<'a> {
        #[serde(borrow)]
        token: Cow<'a, str>,
        #[serde(borrow)]
        method: Cow<'a, str>,
        #[serde(default)]
        id: Option<String>,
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
    let parsed: WireRequest<'_> = serde_json::from_slice(document).map_err(|_| Denied)?;
    let presented: &[u8; 64] = parsed.token.as_bytes().try_into().map_err(|_| Denied)?;
    if !bool::from(challenge.0.ct_eq(presented)) {
        return Err(Denied);
    }
    let method = Method::from_wire_name(parsed.method.as_ref()).ok_or(Denied)?;
    match (method, parsed.id) {
        (Method::ActivityDetail, Some(id)) if valid_job_id(&id) => Ok(Request {
            method,
            job_id: Some(id),
        }),
        (Method::ActivityDetail, _) => Err(Denied),
        (_, Some(_)) => Err(Denied),
        (_, None) => Ok(Request {
            method,
            job_id: None,
        }),
    }
}

fn read_frame(reader: &mut impl BufRead) -> Result<Vec<u8>, Denied> {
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
    Ok(frame)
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

    fn checked_request(line: &str) -> Result<Request, Denied> {
        let key = Challenge::from_verified_profile(SYNTHETIC).unwrap();
        let mut split = BufReader::with_capacity(3, Cursor::new(line.as_bytes()));
        read_request(&mut split, &key)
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

    #[test]
    fn state_methods_round_trip_and_refuse_ids() {
        for (name, method) in [
            ("tools.state", Method::ToolsState),
            ("connections.state", Method::ConnectionsState),
            ("settings.summary", Method::SettingsSummary),
        ] {
            let line = format!("{{\"token\":\"{SYNTHETIC}\",\"method\":\"{name}\"}}\n");
            assert_eq!(checked(&line), Ok(method));
            assert_eq!(checked_request(&line), Ok(Request::new(method)));
            assert!(method.is_state());
            let with_id =
                format!("{{\"token\":\"{SYNTHETIC}\",\"method\":\"{name}\",\"id\":\"job-1\"}}\n");
            assert_eq!(checked_request(&with_id), Err(Denied));
            let wrong = format!(
                "{{\"token\":\"{}\",\"method\":\"{name}\"}}\n",
                SYNTHETIC.to_uppercase()
            );
            assert_eq!(checked_request(&wrong), Err(Denied));
        }
    }

    #[test]
    fn activity_requests_require_the_exact_method_and_bounded_id_shape() {
        let list = format!("{{\"token\":\"{SYNTHETIC}\",\"method\":\"activity.list\"}}\n");
        assert_eq!(
            checked_request(&list),
            Ok(Request::new(Method::ActivityList))
        );
        assert_eq!(checked(&list), Ok(Method::ActivityList));
        let detail = format!(
            "{{\"token\":\"{SYNTHETIC}\",\"method\":\"activity.detail\",\"id\":\"job-12\"}}\n"
        );
        assert_eq!(
            checked_request(&detail),
            Ok(Request::activity_detail("job-12"))
        );
        assert_eq!(checked(&detail), Err(Denied));
        for bad in [
            format!("{{\"token\":\"{SYNTHETIC}\",\"method\":\"activity.detail\"}}\n"),
            format!("{{\"token\":\"{SYNTHETIC}\",\"method\":\"activity.detail\",\"id\":\"\"}}\n"),
            format!(
                "{{\"token\":\"{SYNTHETIC}\",\"method\":\"activity.detail\",\"id\":\"job 1\"}}\n"
            ),
            format!(
                "{{\"token\":\"{SYNTHETIC}\",\"method\":\"activity.detail\",\"id\":\"{}\"}}\n",
                "a".repeat(65)
            ),
            format!(
                "{{\"token\":\"{SYNTHETIC}\",\"method\":\"activity.list\",\"id\":\"job-1\"}}\n"
            ),
            format!("{{\"token\":\"{SYNTHETIC}\",\"method\":\"status\",\"id\":\"job-1\"}}\n"),
            format!(
                "{{\"token\":\"{SYNTHETIC}\",\"method\":\"activity.detail\",\"id\":\"job-1\",\"id\":\"job-2\"}}\n"
            ),
        ] {
            assert_eq!(checked_request(&bad), Err(Denied), "{bad}");
        }
        let wrong = format!(
            "{{\"token\":\"{}\",\"method\":\"activity.detail\",\"id\":\"job-1\"}}\n",
            SYNTHETIC.to_uppercase()
        );
        assert_eq!(checked_request(&wrong), Err(Denied));
    }
}
