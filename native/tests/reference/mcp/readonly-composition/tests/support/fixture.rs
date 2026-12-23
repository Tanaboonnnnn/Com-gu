//! Fixture-only transport composition. It has no listeners or provider I/O;
//! the integration test supplies a bounded byte stream or local TCP stream.
use std::io::{self, BufReader, Read, Write};

use comgu_core_mcp_admission::{NotFound, Purpose, RouteCredentials, Surface as RouteSurface};
use comgu_core_mcp_envelope::{
    Body, Claim, Decision, Era, Id, InitParams, Method, Reply, Request, negotiate,
};
use comgu_mcp_discovery_cache::{
    DesktopPlacement, EffectiveCapabilities as Caps, ExposureCache, ExposureSnapshot, Surface,
};
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, MapAccess, Visitor},
};
use serde_json::{Value, json};

pub(super) const CORE: &[u8; 43] = &[b'A'; 43];
pub(super) const DESKTOP: &[u8; 43] = &[b'B'; 43];
pub(super) const BODY_LIMIT: usize = 64 * 1024;
const HEADER_LIMIT: usize = 8 * 1024;
const JSON: &str = "application/json";
const SSE: &str = "text/event-stream";
const SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";

pub(super) struct Harness {
    gate: RouteCredentials,
    cache: ExposureCache,
    reference: Value,
    pub(super) caps: Caps,
}

impl Harness {
    pub(super) fn new() -> Self {
        Self {
            gate: RouteCredentials::from_pair(CORE, DESKTOP).expect("fixture credentials"),
            cache: ExposureCache::new(DesktopPlacement::Disabled),
            reference: serde_json::from_str(include_str!("../../pinned-wire.json"))
                .expect("verified fixture"),
            caps: Caps {
                read: true,
                browse: true,
                metadata: true,
                search: true,
                ..Caps::default()
            },
        }
    }

    /// Serve one bounded Content-Length request; caller supplies trusted
    /// fixture Host and owns stream timeouts. No persistent connection.
    pub(super) fn serve_one<R: Read, W: Write>(
        &mut self,
        input: R,
        output: W,
        host: &str,
    ) -> io::Result<()> {
        let mut input = BufReader::new(input);
        self.handle(&mut input, host)
            .unwrap_or_else(Response::from)
            .write(output)
    }

    fn handle<R: Read>(&mut self, input: &mut R, host: &str) -> Result<Response, Reject> {
        with_bounded_post(input, host, |input, path, headers| {
            self.handle_post(input, path, headers)
        })
    }

    fn handle_post<R: Read>(
        &mut self,
        input: &mut R,
        path: &str,
        headers: &[httparse::Header<'_>],
    ) -> Result<Response, Reject> {
        let admitted = self
            .gate
            .admit_path(path.as_bytes())
            .map_err(|_| Reject::NotFound)?;
        if admitted.purpose() != Purpose::Mcp {
            return Err(Reject::NotFound);
        }
        let surface = match admitted.surface() {
            RouteSurface::Core => Surface::Core,
            RouteSurface::Desktop => Surface::Desktop,
            RouteSurface::Gemini => return Err(Reject::NotFound),
        };
        let Object(body): Object<Packet> = read_post_json(input, headers, BODY_LIMIT)?;
        let Params {
            version,
            capabilities,
            client,
            meta,
        } = body.params.as_ref().map_or(&EMPTY_PARAMS, |p| &p.0);
        // No tool/call or other tool dispatch exists even for a valid route.
        let method = match body.method.as_str() {
            "initialize" => Method::Initialize(match (version, capabilities, client) {
                (Some(v), Some(_), Some(client))
                    if !client.0.name.is_empty() && !client.0.version.is_empty() =>
                {
                    InitParams::Valid {
                        requested_version: v,
                    }
                }
                _ => InitParams::Malformed,
            }),
            "tools/list" => Method::ListTools,
            _ => return Err(Reject::Unsupported),
        };
        let id = match &body.id {
            WireId::Number(n) => Id::Integer(*n),
            WireId::Text(s) => Id::String(s),
        };
        let claim = match meta {
            None => Claim::Absent,
            Some(Object(meta)) => match (&meta.version, &meta.capabilities) {
                (Some(version), Some(_)) => Claim::Version(version),
                _ => Claim::Invalid,
            },
        };
        let outcome = negotiate(Request {
            body: if body.jsonrpc == "2.0" {
                Body::Request { id, method }
            } else {
                Body::InvalidRpc {
                    echoable_id: Some(id),
                }
            },
            claim,
            protocol_header: header(headers, "mcp-protocol-version")?,
            method_header: header(headers, "mcp-method")?,
        });
        match outcome {
            Decision::Reply { id, reply } => {
                // Retain v4 factory behavior: use even initialize to seed
                // exposure, but never build for rejected/unadmitted requests.
                let snapshot = self.cache.build_for_request(surface, self.caps);
                match reply {
                    Reply::Initialized { version } => Ok(Response::success(
                        id,
                        SSE,
                        json!({
                            "protocolVersion":version,"serverInfo":server_info(surface),
                            "capabilities":{"tools":{"listChanged":true}},
                            "instructions":"Synthetic read-only compatibility fixture. No tools can execute."
                        }),
                    )),
                    Reply::ListTools(era) => {
                        let modern = matches!(era, Era::Modern);
                        let tools = self.descriptors(surface, modern, snapshot)?;
                        let mut result = json!({"tools":tools});
                        if modern {
                            result["resultType"] = json!("complete");
                            result["ttlMs"] = json!(0);
                            result["cacheScope"] = json!("private");
                            result["_meta"] = json!({SERVER_INFO:server_info(surface)});
                        }
                        Ok(Response::success(
                            id,
                            if modern { JSON } else { SSE },
                            result,
                        ))
                    }
                    _ => Err(Reject::Unsupported),
                }
            }
            Decision::Reject { id, reason } => Ok(Response {
                status: reason.http_status(),
                media: JSON,
                value: json!({"jsonrpc":"2.0","id":id.map_or(Value::Null,encode_id),
                    "error":{"code":reason.code(),"message":"Fixture envelope refused"}}),
            }),
            _ => Err(Reject::Unsupported),
        }
    }

    fn descriptors(
        &self,
        surface: Surface,
        modern: bool,
        snapshot: ExposureSnapshot,
    ) -> Result<Vec<Value>, Reject> {
        let key = match (surface, modern) {
            (Surface::Core, false) => "coreLegacyList",
            (Surface::Core, true) => "coreModernList",
            (Surface::Desktop, false) => "desktopLegacyList",
            (Surface::Desktop, true) => "desktopModernList",
            (Surface::Gemini, _) => return Err(Reject::Unsupported),
        };
        let v4 = self.reference[key]["projected"]["tools"]
            .as_array()
            .ok_or(Reject::Unsupported)?;
        snapshot
            .tools()
            .map(|tool| {
                // Test-only projection uses verified v4 descriptors for the
                // cache-chosen names. Never fabricate a schema when a new name
                // appears; a test configuration with no fixture is unsupported.
                v4.iter()
                    .find(|d| d["name"].as_str() == Some(tool.name()))
                    .cloned()
                    .ok_or(Reject::Unsupported)
            })
            .collect()
    }
}

fn server_info(surface: Surface) -> Value {
    let name = match surface {
        Surface::Core => "chat-on-steroids-core",
        Surface::Desktop => "chat-on-steroids-desktop",
        Surface::Gemini => "chat-on-steroids-gemini",
    };
    json!({"name":name,"version":"4.1.7"})
}
fn encode_id(id: Id<'_>) -> Value {
    match id {
        Id::Integer(n) => json!(n),
        Id::String(s) => json!(s),
    }
}
/// Reuse the same bounded POST checks in developer fixtures without sharing
/// routing, live grants, or dispatch.
pub(super) fn with_bounded_post<R: Read, T>(
    input: &mut R,
    host: &str,
    handle: impl FnOnce(&mut R, &str, &[httparse::Header<'_>]) -> Result<T, Reject>,
) -> Result<T, Reject> {
    let head = read_head(input)?;
    let mut storage = [httparse::EMPTY_HEADER; 32];
    let mut req = httparse::Request::new(&mut storage);
    if !matches!(req.parse(&head), Ok(httparse::Status::Complete(n)) if n == head.len()) {
        return Err(Reject::BadFrame);
    }
    if req.method != Some("POST")
        || req.version != Some(1)
        || header(req.headers, "host")? != Some(host)
        || header(req.headers, "origin")?.is_some()
        || header(req.headers, "transfer-encoding")?.is_some()
    {
        return Err(Reject::BadFrame);
    }
    let raw_target = req.path.ok_or(Reject::BadFrame)?;
    if !raw_target.starts_with('/') || raw_target.contains('#') {
        return Err(Reject::BadFrame);
    }
    let path = raw_target.split_once('?').map_or(raw_target, |(p, _)| p);
    handle(input, path, req.headers)
}

pub(super) fn read_post_json<T: DeserializeOwned>(
    input: &mut impl Read,
    headers: &[httparse::Header<'_>],
    limit: usize,
) -> Result<T, Reject> {
    let length = header(headers, "content-length")?.ok_or(Reject::BadFrame)?;
    if length.is_empty() || !length.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Reject::BadFrame);
    }
    let length = length.parse::<usize>().map_err(|_| Reject::BodyTooLarge)?;
    if length > limit {
        return Err(Reject::BodyTooLarge);
    }
    let content_type = header(headers, "content-type")?.ok_or(Reject::BadFrame)?;
    let accept = header(headers, "accept")?.ok_or(Reject::BadFrame)?;
    if !content_type.eq_ignore_ascii_case(JSON)
        || !accept
            .split(',')
            .any(|t| t.trim().eq_ignore_ascii_case(JSON))
        || !accept
            .split(',')
            .any(|t| t.trim().eq_ignore_ascii_case(SSE))
    {
        return Err(Reject::BadFrame);
    }
    let mut bytes = vec![0; length];
    input.read_exact(&mut bytes).map_err(|_| Reject::BadFrame)?;
    serde_json::from_slice(&bytes).map_err(|_| Reject::BadFrame)
}

fn read_head(input: &mut impl Read) -> Result<Vec<u8>, Reject> {
    let mut bytes = Vec::new();
    let mut byte = [0];
    while bytes.len() < HEADER_LIMIT {
        input.read_exact(&mut byte).map_err(|_| Reject::BadFrame)?;
        bytes.push(byte[0]);
        if bytes.ends_with(b"\r\n\r\n") {
            return Ok(bytes);
        }
    }
    Err(Reject::BadFrame)
}
pub(super) fn header<'a>(
    headers: &'a [httparse::Header<'a>],
    name: &str,
) -> Result<Option<&'a str>, Reject> {
    let mut candidates = headers.iter().filter(|h| h.name.eq_ignore_ascii_case(name));
    let first = candidates.next();
    if candidates.next().is_some() {
        return Err(Reject::BadFrame);
    }
    first
        .map(|h| {
            std::str::from_utf8(h.value)
                .map(|value| value.trim_matches([' ', '\t']))
                .map_err(|_| Reject::BadFrame)
        })
        .transpose()
}

pub(super) enum Reject {
    BadFrame,
    BodyTooLarge,
    NotFound,
    Unsupported,
}
impl From<Reject> for Response {
    fn from(reject: Reject) -> Self {
        let (status, error) = match reject {
            Reject::BadFrame => (400, "fixture_bad_frame"),
            Reject::BodyTooLarge => (413, "fixture_body_too_large"),
            Reject::NotFound => (NotFound::HTTP_STATUS, NotFound::ERROR_LABEL),
            Reject::Unsupported => (400, "fixture_method_or_descriptor_out_of_scope"),
        };
        Self {
            status,
            media: JSON,
            value: json!({"error":error}),
        }
    }
}
struct Response {
    status: u16,
    media: &'static str,
    value: Value,
}
impl Response {
    fn success(id: Id<'_>, media: &'static str, result: Value) -> Self {
        Self {
            status: 200,
            media,
            value: json!({"jsonrpc":"2.0","id":encode_id(id),"result":result}),
        }
    }
    fn write(self, mut out: impl Write) -> io::Result<()> {
        let json = serde_json::to_string(&self.value).map_err(io::Error::other)?;
        let body = if self.media == SSE {
            format!("event: message\ndata: {json}\n\n")
        } else {
            json
        };
        let label = match self.status {
            200 => "OK",
            400 => "Bad Request",
            404 => "Not Found",
            413 => "Payload Too Large",
            _ => "Fixture Response",
        };
        write!(
            out,
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.status,
            label,
            self.media,
            body.len()
        )?;
        out.write_all(body.as_bytes())?;
        out.flush()
    }
}

/// Constrain structs to JSON objects; serde's derive normally also accepts
/// positional sequences. Test fixture uses only a closed shape, no open maps.
pub(super) struct Object<T>(pub(super) T);
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Map<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Map<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a fixture object")
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        d.deserialize_map(Map(std::marker::PhantomData))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Packet {
    jsonrpc: String,
    id: WireId,
    method: String,
    params: Option<Object<Params>>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum WireId {
    Number(i64),
    Text(String),
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    #[serde(rename = "protocolVersion")]
    version: Option<String>,
    capabilities: Option<Object<Empty>>,
    #[serde(rename = "clientInfo")]
    client: Option<Object<Client>>,
    #[serde(rename = "_meta")]
    meta: Option<Object<Meta>>,
}
const EMPTY_PARAMS: Params = Params {
    version: None,
    capabilities: None,
    client: None,
    meta: None,
};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Client {
    name: String,
    version: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Meta {
    #[serde(rename = "io.modelcontextprotocol/protocolVersion")]
    version: Option<String>,
    #[serde(rename = "io.modelcontextprotocol/clientCapabilities")]
    capabilities: Option<Object<Empty>>,
}
