//! Bounded read-only state wire types and reply codec for `tools.state`,
//! `connections.state` and `settings.summary`.
//!
//! This module is self-contained (serde/serde_json only) so desktop clients
//! can include the exact same wire contract and decoder. Every reply is
//! bounded to `STATE_REPLY_LIMIT` bytes, must end with exactly one LF and is
//! validated strictly: unknown fields, unknown surfaces/channels/states,
//! duplicate tools, control characters and out-of-range values are refused.

use serde::{Deserialize, Serialize};

pub const STATE_REPLY_LIMIT: usize = 16 * 1024;
pub const MAX_ERROR_BYTES: usize = 128;
pub const MAX_NAME_BYTES: usize = 64;
pub const MAX_DETAIL_BYTES: usize = 160;
pub const MAX_PATH_BYTES: usize = 4096;
pub const MAX_ROOTS: usize = 256;
pub const MAX_TOOLS_PER_SURFACE: usize = 16;
pub const MAX_JOBS: usize = 1024;
pub const MAX_SESSIONS: usize = 1024;
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_LOG_BYTES: usize = 64 * 1024 * 1024;

pub const SURFACES: [&str; 3] = ["core", "desktop", "gemini"];
pub const CHANNELS: [&str; 6] = [
    "chatgpt_core",
    "chatgpt_desktop",
    "gemini_gateway",
    "oai_tunnel",
    "tailscale",
    "zrok2",
];
/// Optional appended channel; the six-channel state remains valid.
pub const OPENAI_DESKTOP_CHANNEL: &str = "oai_desktop_tunnel";
/// Legacy v4 compatibility row removed from v5 channel state; accepted only
/// when decoding an older Core's seven-channel payload.
const LEGACY_DOTMAI_CHANNEL: &str = "dotmai";

pub const CHANNEL_STATES: [&str; 5] = [
    "listening",
    "running",
    "stopped",
    "refused",
    "not_configured",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityGrants {
    pub browse: bool,
    pub search: bool,
    pub read: bool,
    pub metadata: bool,
    pub create: bool,
    pub edit: bool,
    pub move_file: bool,
    pub delete_file: bool,
    pub command: bool,
    pub screen: bool,
    pub control: bool,
    pub clipboard_read: bool,
    pub clipboard_write: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolState {
    pub name: String,
    pub live: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceState {
    pub surface: String,
    pub server_name: String,
    pub tools: Vec<ToolState>,
    pub capabilities: CapabilityGrants,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolsStateData {
    pub surfaces: Vec<SurfaceState>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelState {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub request_seen: bool,
    pub channel: String,
    pub state: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionsStateData {
    pub channels: Vec<ChannelState>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovedRootSummary {
    pub alias: String,
    pub path: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionFlags {
    pub gemini_gateway: bool,
    pub tailscale: bool,
    pub zrok2: bool,
    pub openai_tunnel: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsSummaryData {
    pub profile: String,
    pub admission: String,
    pub lease: String,
    pub approved_roots: Vec<ApprovedRootSummary>,
    pub desktop_backend: bool,
    pub max_concurrent_jobs: usize,
    pub exec_max_sessions: usize,
    pub exec_output_limit: usize,
    pub log_limit_bytes: usize,
    pub read_only: bool,
    pub connections: ConnectionFlags,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateError {
    Denied,
    Unavailable,
    Invalid,
}

impl StateError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Denied => "Control request denied",
            Self::Unavailable => "state unavailable",
            Self::Invalid => "invalid request",
        }
    }

    pub fn from_message(message: &str) -> Option<Self> {
        match message {
            "Control request denied" => Some(Self::Denied),
            "state unavailable" => Some(Self::Unavailable),
            "invalid request" => Some(Self::Invalid),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateDecodeError {
    TooLarge,
    Truncated,
    TrailingData,
    InvalidReply,
    Refused(StateError),
}

#[derive(Serialize)]
struct OkEnvelope<'a, T: Serialize> {
    ok: bool,
    data: &'a T,
}

#[derive(Serialize)]
struct ErrorEnvelope<'a> {
    ok: bool,
    error: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEnvelope {
    ok: bool,
    #[serde(default)]
    data: Option<serde_json::Value>,
    #[serde(default)]
    error: Option<String>,
}

enum Envelope {
    Data(serde_json::Value),
    Refused(StateError),
}

pub fn encode_tools_state_reply(data: &ToolsStateData) -> Vec<u8> {
    encode_ok(data)
}

pub fn encode_connections_state_reply(data: &ConnectionsStateData) -> Vec<u8> {
    encode_ok(data)
}

pub fn encode_settings_summary_reply(data: &SettingsSummaryData) -> Vec<u8> {
    encode_ok(data)
}

pub fn encode_state_error_reply(error: StateError) -> Vec<u8> {
    let envelope = ErrorEnvelope {
        ok: false,
        error: error.message(),
    };
    let mut bytes = serde_json::to_vec(&envelope)
        .unwrap_or_else(|_| b"{\"ok\":false,\"error\":\"state unavailable\"}".to_vec());
    bytes.push(b'\n');
    bytes
}

fn encode_ok<T: Serialize>(data: &T) -> Vec<u8> {
    let envelope = OkEnvelope { ok: true, data };
    let Ok(mut bytes) = serde_json::to_vec(&envelope) else {
        return encode_state_error_reply(StateError::Unavailable);
    };
    bytes.push(b'\n');
    if bytes.len() > STATE_REPLY_LIMIT {
        return encode_state_error_reply(StateError::Unavailable);
    }
    bytes
}

pub fn decode_tools_state_reply(reply: &[u8]) -> Result<ToolsStateData, StateDecodeError> {
    match decode_envelope(reply)? {
        Envelope::Data(value) => {
            let data: ToolsStateData =
                serde_json::from_value(value).map_err(|_| StateDecodeError::InvalidReply)?;
            if !valid_tools_state(&data) {
                return Err(StateDecodeError::InvalidReply);
            }
            Ok(data)
        }
        Envelope::Refused(error) => Err(StateDecodeError::Refused(error)),
    }
}

pub fn decode_connections_state_reply(
    reply: &[u8],
) -> Result<ConnectionsStateData, StateDecodeError> {
    match decode_envelope(reply)? {
        Envelope::Data(value) => {
            let data: ConnectionsStateData =
                serde_json::from_value(value).map_err(|_| StateDecodeError::InvalidReply)?;
            if !valid_connections_state(&data) {
                return Err(StateDecodeError::InvalidReply);
            }
            Ok(data)
        }
        Envelope::Refused(error) => Err(StateDecodeError::Refused(error)),
    }
}

pub fn decode_settings_summary_reply(
    reply: &[u8],
) -> Result<SettingsSummaryData, StateDecodeError> {
    match decode_envelope(reply)? {
        Envelope::Data(value) => {
            let data: SettingsSummaryData =
                serde_json::from_value(value).map_err(|_| StateDecodeError::InvalidReply)?;
            if !valid_settings_summary(&data) {
                return Err(StateDecodeError::InvalidReply);
            }
            Ok(data)
        }
        Envelope::Refused(error) => Err(StateDecodeError::Refused(error)),
    }
}

fn decode_envelope(reply: &[u8]) -> Result<Envelope, StateDecodeError> {
    if reply.len() > STATE_REPLY_LIMIT {
        return Err(StateDecodeError::TooLarge);
    }
    let newline = reply
        .iter()
        .position(|byte| *byte == b'\n')
        .ok_or(StateDecodeError::Truncated)?;
    if newline + 1 != reply.len() {
        return Err(StateDecodeError::TrailingData);
    }
    let parsed: RawEnvelope =
        serde_json::from_slice(&reply[..newline]).map_err(|_| StateDecodeError::InvalidReply)?;
    if parsed.ok {
        if parsed.error.is_some() {
            return Err(StateDecodeError::InvalidReply);
        }
        let data = parsed.data.ok_or(StateDecodeError::InvalidReply)?;
        Ok(Envelope::Data(data))
    } else {
        if parsed.data.is_some() {
            return Err(StateDecodeError::InvalidReply);
        }
        let message = parsed.error.ok_or(StateDecodeError::InvalidReply)?;
        if message.len() > MAX_ERROR_BYTES {
            return Err(StateDecodeError::InvalidReply);
        }
        let error = StateError::from_message(&message).ok_or(StateDecodeError::InvalidReply)?;
        Ok(Envelope::Refused(error))
    }
}

fn valid_tools_state(data: &ToolsStateData) -> bool {
    data.surfaces.len() == SURFACES.len()
        && data
            .surfaces
            .iter()
            .zip(SURFACES)
            .all(|(surface, expected)| {
                surface.surface == expected
                    && valid_name(&surface.server_name)
                    && surface.tools.len() <= MAX_TOOLS_PER_SURFACE
                    && surface.tools.iter().all(|tool| valid_name(&tool.name))
                    && {
                        let mut names: Vec<&str> = surface
                            .tools
                            .iter()
                            .map(|tool| tool.name.as_str())
                            .collect();
                        names.sort_unstable();
                        names.windows(2).all(|pair| pair[0] != pair[1])
                    }
            })
}

fn valid_connections_state(data: &ConnectionsStateData) -> bool {
    let valid = |expected: &[&str]| {
        data.channels.len() == expected.len()
            && data
                .channels
                .iter()
                .zip(expected)
                .all(|(channel, expected)| {
                    channel.channel == *expected
                        && CHANNEL_STATES.contains(&channel.state.as_str())
                        && valid_text(&channel.detail, MAX_DETAIL_BYTES)
                })
    };
    let mut current: Vec<&str> = CHANNELS.to_vec();
    if valid(&current) {
        return true;
    }
    current.push(OPENAI_DESKTOP_CHANNEL);
    if valid(&current) {
        return true;
    }
    let mut legacy: Vec<&str> = CHANNELS.to_vec();
    legacy.insert(2, LEGACY_DOTMAI_CHANNEL);
    if valid(&legacy) {
        return true;
    }
    legacy.push(OPENAI_DESKTOP_CHANNEL);
    valid(&legacy)
}

fn valid_settings_summary(data: &SettingsSummaryData) -> bool {
    valid_text(&data.profile, MAX_PATH_BYTES)
        && data.admission == "admitted"
        && matches!(data.lease.as_str(), "held" | "released")
        && data.approved_roots.len() <= MAX_ROOTS
        && data
            .approved_roots
            .iter()
            .all(|root| valid_alias(&root.alias) && valid_text(&root.path, MAX_PATH_BYTES))
        && data.max_concurrent_jobs <= MAX_JOBS
        && data.exec_max_sessions <= MAX_SESSIONS
        && data.exec_output_limit <= MAX_OUTPUT_BYTES
        && data.log_limit_bytes <= MAX_LOG_BYTES
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && name.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
}

fn valid_text(text: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && !text.chars().any(char::is_control)
}

fn valid_alias(alias: &str) -> bool {
    if alias.is_empty() || alias.len() > 32 || alias == "skills" {
        return false;
    }
    let bytes = alias.as_bytes();
    let alnum = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    alnum(bytes[0])
        && bytes
            .iter()
            .all(|byte| alnum(*byte) || matches!(byte, b'.' | b'_' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grants() -> CapabilityGrants {
        CapabilityGrants {
            browse: true,
            search: true,
            read: true,
            metadata: true,
            create: true,
            edit: true,
            move_file: true,
            delete_file: true,
            command: true,
            screen: false,
            control: false,
            clipboard_read: false,
            clipboard_write: false,
        }
    }

    fn tools_state() -> ToolsStateData {
        ToolsStateData {
            surfaces: vec![
                SurfaceState {
                    surface: "core".to_owned(),
                    server_name: "ComGu Core".to_owned(),
                    tools: vec![
                        ToolState {
                            name: "read".to_owned(),
                            live: true,
                        },
                        ToolState {
                            name: "find".to_owned(),
                            live: false,
                        },
                    ],
                    capabilities: grants(),
                },
                SurfaceState {
                    surface: "desktop".to_owned(),
                    server_name: "ComGu Desktop".to_owned(),
                    tools: Vec::new(),
                    capabilities: grants(),
                },
                SurfaceState {
                    surface: "gemini".to_owned(),
                    server_name: "ComGu Gemini".to_owned(),
                    tools: vec![ToolState {
                        name: "read".to_owned(),
                        live: true,
                    }],
                    capabilities: grants(),
                },
            ],
        }
    }

    fn connections_state() -> ConnectionsStateData {
        ConnectionsStateData {
            channels: CHANNELS
                .into_iter()
                .map(|channel| ChannelState {
                    request_seen: false,
                    channel: channel.to_owned(),
                    state: if channel == "chatgpt_core" {
                        "listening".to_owned()
                    } else {
                        "not_configured".to_owned()
                    },
                    detail: "synthetic state".to_owned(),
                })
                .collect(),
        }
    }

    fn settings_summary() -> SettingsSummaryData {
        SettingsSummaryData {
            profile: "/synthetic/comgu5".to_owned(),
            admission: "admitted".to_owned(),
            lease: "held".to_owned(),
            approved_roots: vec![ApprovedRootSummary {
                alias: "project".to_owned(),
                path: "/synthetic/project".to_owned(),
            }],
            desktop_backend: false,
            max_concurrent_jobs: 2,
            exec_max_sessions: 64,
            exec_output_limit: 1024 * 1024,
            log_limit_bytes: 64 * 1024,
            read_only: true,
            connections: ConnectionFlags {
                gemini_gateway: true,
                tailscale: false,
                zrok2: true,
                openai_tunnel: false,
            },
        }
    }

    #[test]
    fn state_replies_round_trip_through_the_bounded_envelope() {
        let encoded = encode_tools_state_reply(&tools_state());
        assert!(encoded.ends_with(b"\n"));
        assert!(encoded.len() <= STATE_REPLY_LIMIT);
        assert_eq!(decode_tools_state_reply(&encoded), Ok(tools_state()));

        let encoded = encode_connections_state_reply(&connections_state());
        assert_eq!(
            decode_connections_state_reply(&encoded),
            Ok(connections_state())
        );

        let encoded = encode_settings_summary_reply(&settings_summary());
        assert_eq!(
            decode_settings_summary_reply(&encoded),
            Ok(settings_summary())
        );
    }

    #[test]
    fn refusals_are_fixed_messages_and_unknown_errors_are_invalid() {
        for error in [
            StateError::Denied,
            StateError::Unavailable,
            StateError::Invalid,
        ] {
            let encoded = encode_state_error_reply(error);
            assert_eq!(
                decode_tools_state_reply(&encoded),
                Err(StateDecodeError::Refused(error))
            );
            assert_eq!(
                decode_connections_state_reply(&encoded),
                Err(StateDecodeError::Refused(error))
            );
            assert_eq!(
                decode_settings_summary_reply(&encoded),
                Err(StateDecodeError::Refused(error))
            );
        }
        let unknown = b"{\"ok\":false,\"error\":\"some other reply\"}\n";
        assert_eq!(
            decode_tools_state_reply(unknown),
            Err(StateDecodeError::InvalidReply)
        );
    }

    #[test]
    fn malformed_truncated_trailing_and_oversized_replies_are_refused() {
        let encoded = encode_tools_state_reply(&tools_state());
        assert_eq!(
            decode_tools_state_reply(&encoded[..encoded.len() - 1]),
            Err(StateDecodeError::Truncated)
        );
        let mut trailing = encoded.clone();
        trailing.extend_from_slice(b"x");
        assert_eq!(
            decode_tools_state_reply(&trailing),
            Err(StateDecodeError::TrailingData)
        );
        assert_eq!(
            decode_tools_state_reply(&vec![b' '; STATE_REPLY_LIMIT + 1]),
            Err(StateDecodeError::TooLarge)
        );
        assert_eq!(
            decode_tools_state_reply(b"{\"ok\":true,\"data\":{},\"extra\":1}\n"),
            Err(StateDecodeError::InvalidReply)
        );
        assert_eq!(
            decode_tools_state_reply(b"{\"ok\":true,\"data\":{},\"error\":\"x\"}\n"),
            Err(StateDecodeError::InvalidReply)
        );
    }

    #[test]
    fn tools_state_validation_refuses_unknown_surfaces_duplicates_and_bad_names() {
        let mut bad = tools_state();
        bad.surfaces[0].surface = "other".to_owned();
        assert_eq!(
            decode_tools_state_reply(&encode_tools_state_reply(&bad)),
            Err(StateDecodeError::InvalidReply)
        );

        let mut bad = tools_state();
        bad.surfaces[0].tools.push(ToolState {
            name: "read".to_owned(),
            live: true,
        });
        assert_eq!(
            decode_tools_state_reply(&encode_tools_state_reply(&bad)),
            Err(StateDecodeError::InvalidReply)
        );

        let mut bad = tools_state();
        bad.surfaces[0].server_name = "bad\u{7f}name".to_owned();
        assert_eq!(
            decode_tools_state_reply(&encode_tools_state_reply(&bad)),
            Err(StateDecodeError::InvalidReply)
        );

        let mut bad = tools_state();
        bad.surfaces.pop();
        assert_eq!(
            decode_tools_state_reply(&encode_tools_state_reply(&bad)),
            Err(StateDecodeError::InvalidReply)
        );
    }

    #[test]
    fn connections_state_validation_refuses_unknown_channels_states_and_details() {
        let mut bad = connections_state();
        bad.channels[0].channel = "other".to_owned();
        assert_eq!(
            decode_connections_state_reply(&encode_connections_state_reply(&bad)),
            Err(StateDecodeError::InvalidReply)
        );

        let mut bad = connections_state();
        bad.channels[0].state = "connected".to_owned();
        assert_eq!(
            decode_connections_state_reply(&encode_connections_state_reply(&bad)),
            Err(StateDecodeError::InvalidReply)
        );

        let mut bad = connections_state();
        bad.channels[0].detail = "line\nbreak".to_owned();
        assert_eq!(
            decode_connections_state_reply(&encode_connections_state_reply(&bad)),
            Err(StateDecodeError::InvalidReply)
        );

        let mut bad = connections_state();
        bad.channels.pop();
        assert_eq!(
            decode_connections_state_reply(&encode_connections_state_reply(&bad)),
            Err(StateDecodeError::InvalidReply)
        );
    }

    #[test]
    fn optional_desktop_tunnel_channel_preserves_legacy_shape_and_rejects_unknown_channels() {
        let mut data = connections_state();
        let legacy = encode_connections_state_reply(&data);
        assert_eq!(decode_connections_state_reply(&legacy), Ok(data.clone()));
        data.channels.push(ChannelState {
            request_seen: false,
            channel: OPENAI_DESKTOP_CHANNEL.to_owned(),
            state: "refused".to_owned(),
            detail: "separate desktop tunnel refused".to_owned(),
        });
        assert_eq!(
            decode_connections_state_reply(&encode_connections_state_reply(&data)),
            Ok(data.clone())
        );
        let last = data.channels.len() - 1;
        data.channels[last].channel = "arbitrary_channel".to_owned();
        assert_eq!(
            decode_connections_state_reply(&encode_connections_state_reply(&data)),
            Err(StateDecodeError::InvalidReply)
        );
        data.channels[last].channel = OPENAI_DESKTOP_CHANNEL.to_owned();
        data.channels.swap(0, last);
        assert_eq!(
            decode_connections_state_reply(&encode_connections_state_reply(&data)),
            Err(StateDecodeError::InvalidReply)
        );
    }

    #[test]
    fn connections_state_accepts_running_and_refused_channel_states() {
        let mut data = connections_state();
        data.channels[2].state = "listening".to_owned();
        data.channels[3].state = "running".to_owned();
        data.channels[4].state = "refused".to_owned();
        data.channels[5].state = "stopped".to_owned();
        assert_eq!(
            decode_connections_state_reply(&encode_connections_state_reply(&data)),
            Ok(data)
        );
    }

    #[test]
    fn legacy_dotmai_channel_payload_still_decodes_for_older_cores() {
        let mut legacy = connections_state();
        legacy.channels.insert(
            2,
            ChannelState {
                request_seen: false,
                channel: "dotmai".to_owned(),
                state: "not_configured".to_owned(),
                detail: "No distinct Dotmai transport is shipped in v5.".to_owned(),
            },
        );
        assert_eq!(
            decode_connections_state_reply(&encode_connections_state_reply(&legacy)),
            Ok(legacy.clone())
        );
        legacy.channels.push(ChannelState {
            request_seen: false,
            channel: OPENAI_DESKTOP_CHANNEL.to_owned(),
            state: "refused".to_owned(),
            detail: "separate desktop tunnel refused".to_owned(),
        });
        assert_eq!(
            decode_connections_state_reply(&encode_connections_state_reply(&legacy)),
            Ok(legacy)
        );
    }

    #[test]
    fn settings_summary_validation_refuses_bad_admission_roots_and_bounds() {
        let mut bad = settings_summary();
        bad.admission = "refused".to_owned();
        assert_eq!(
            decode_settings_summary_reply(&encode_settings_summary_reply(&bad)),
            Err(StateDecodeError::InvalidReply)
        );

        let mut bad = settings_summary();
        bad.lease = "unknown".to_owned();
        assert_eq!(
            decode_settings_summary_reply(&encode_settings_summary_reply(&bad)),
            Err(StateDecodeError::InvalidReply)
        );

        let mut bad = settings_summary();
        bad.approved_roots[0].alias = "Bad Alias".to_owned();
        assert_eq!(
            decode_settings_summary_reply(&encode_settings_summary_reply(&bad)),
            Err(StateDecodeError::InvalidReply)
        );

        let mut bad = settings_summary();
        bad.max_concurrent_jobs = MAX_JOBS + 1;
        assert_eq!(
            decode_settings_summary_reply(&encode_settings_summary_reply(&bad)),
            Err(StateDecodeError::InvalidReply)
        );

        let mut bad = settings_summary();
        bad.profile = "bad\nprofile".to_owned();
        assert_eq!(
            decode_settings_summary_reply(&encode_settings_summary_reply(&bad)),
            Err(StateDecodeError::InvalidReply)
        );
    }

    #[test]
    fn settings_summary_refuses_unknown_or_missing_connection_fields() {
        let mut value = serde_json::to_value(settings_summary()).unwrap();
        value["connections"]["extra"] = serde_json::Value::Bool(true);
        let mut bytes =
            serde_json::to_vec(&serde_json::json!({"ok": true, "data": value})).unwrap();
        bytes.push(b'\n');
        assert_eq!(
            decode_settings_summary_reply(&bytes),
            Err(StateDecodeError::InvalidReply)
        );

        let mut value = serde_json::to_value(settings_summary()).unwrap();
        value["connections"]
            .as_object_mut()
            .unwrap()
            .remove("zrok2");
        let mut bytes =
            serde_json::to_vec(&serde_json::json!({"ok": true, "data": value})).unwrap();
        bytes.push(b'\n');
        assert_eq!(
            decode_settings_summary_reply(&bytes),
            Err(StateDecodeError::InvalidReply)
        );

        let mut value = serde_json::to_value(settings_summary()).unwrap();
        value.as_object_mut().unwrap().remove("read_only");
        let mut bytes =
            serde_json::to_vec(&serde_json::json!({"ok": true, "data": value})).unwrap();
        bytes.push(b'\n');
        assert_eq!(
            decode_settings_summary_reply(&bytes),
            Err(StateDecodeError::InvalidReply)
        );
    }

    #[test]
    fn oversized_encoded_state_falls_back_to_a_bounded_error_reply() {
        let mut huge = settings_summary();
        huge.approved_roots = (0..MAX_ROOTS)
            .map(|index| ApprovedRootSummary {
                alias: format!("root{index}"),
                path: format!("/synthetic/{}", "a".repeat(MAX_PATH_BYTES - 16)),
            })
            .collect();
        let encoded = encode_settings_summary_reply(&huge);
        assert!(encoded.len() <= STATE_REPLY_LIMIT);
        assert_eq!(
            decode_settings_summary_reply(&encoded),
            Err(StateDecodeError::Refused(StateError::Unavailable))
        );
    }
}
