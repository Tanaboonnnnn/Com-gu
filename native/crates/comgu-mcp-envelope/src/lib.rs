//! Pure protocol decisions for already-admitted, parsed Core discovery POSTs.
//! This module grants no permission. It does not parse HTTP/JSON, route paths,
//! build response bodies, implement tools, or execute a tool or a notification.
#![forbid(unsafe_code)]

pub mod read_arguments;

pub const MODERN_VERSION: &str = "2026-07-28";
pub const MODERN_VERSIONS: &[&str] = &[MODERN_VERSION];
pub const LEGACY_VERSIONS: &[&str] = &[
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
    "2024-10-07",
];
pub const LEGACY_DEFAULT: &str = "2025-03-26";

/// `Unsupported` is an assertion by the caller's method registry, not a way to
/// dispatch arbitrary methods. Return `OutsideSlice` for a registered method
/// handled elsewhere, including tools/call and unimplemented notification kinds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Method<'a> {
    Initialize(InitParams<'a>),
    ListTools,
    Discover,
    Ping,
    LegacyInitialized,
    Unsupported(&'a str),
    OutsideSlice,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InitParams<'a> {
    /// All remaining initialize parameters meet the legacy schema.
    Valid {
        requested_version: &'a str,
    },
    Malformed,
}

impl Method<'_> {
    fn wire(self) -> Option<&'static str> {
        match self {
            Self::Initialize(_) => Some("initialize"),
            Self::ListTools => Some("tools/list"),
            Self::Discover => Some("server/discover"),
            Self::Ping => Some("ping"),
            Self::LegacyInitialized => Some("notifications/initialized"),
            Self::Unsupported(_) | Self::OutsideSlice => None,
        }
    }

    fn method_eq(self, value: &str) -> bool {
        match self {
            Self::Unsupported(method) => value == method,
            _ => self.wire() == Some(value),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Id<'a> {
    Integer(i64),
    String(&'a str),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Body<'a> {
    /// JSON-RPC version/method object validation should happen in the caller.
    InvalidRpc {
        echoable_id: Option<Id<'a>>,
    },
    Request {
        id: Id<'a>,
        method: Method<'a>,
    },
    Notification {
        method: Method<'a>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Claim<'a> {
    /// Reserved protocol-version key absent; unrelated metadata is not a claim.
    Absent,
    /// Reserved key present; the v4 standard envelope shape did not validate.
    Invalid,
    /// A parsed and shape-validated reserved envelope.
    Version(&'a str),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request<'a> {
    pub body: Body<'a>,
    pub claim: Claim<'a>,
    /// Header values are already disambiguated by the HTTP adapter. Only SP
    /// and HTAB are stripped here; duplicates must not be guessed at this layer.
    pub protocol_header: Option<&'a str>,
    pub method_header: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Era {
    Legacy(&'static str),
    Modern,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reply {
    Initialized {
        version: &'static str,
    },
    Discover {
        supported_versions: &'static [&'static str],
    },
    ListTools(Era),
    Pong,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rejection {
    InvalidRpc,
    HeaderMismatch,
    InvalidEnvelope,
    UnsupportedRevision,
    InvalidLegacyHeader,
    BadLegacyInitializeParams,
    UnknownLegacyMethod,
    UnknownModernMethod,
}

impl Rejection {
    #[must_use]
    pub const fn http_status(self) -> u16 {
        match self {
            Self::InvalidRpc
            | Self::HeaderMismatch
            | Self::InvalidEnvelope
            | Self::UnsupportedRevision
            | Self::InvalidLegacyHeader => 400,
            Self::BadLegacyInitializeParams | Self::UnknownLegacyMethod => 200,
            Self::UnknownModernMethod => 404,
        }
    }

    #[must_use]
    pub const fn code(self) -> i32 {
        match self {
            Self::InvalidRpc => -32600,
            Self::HeaderMismatch => -32020,
            Self::InvalidEnvelope => -32602,
            Self::UnsupportedRevision => -32022,
            Self::InvalidLegacyHeader => -32000,
            Self::BadLegacyInitializeParams => -32603,
            Self::UnknownLegacyMethod | Self::UnknownModernMethod => -32601,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision<'a> {
    Reply {
        id: Id<'a>,
        reply: Reply,
    },
    Reject {
        id: Option<Id<'a>>,
        reason: Rejection,
    },
    NoBody202,
    OutsideSlice,
}

fn legacy_supported(version: &str) -> Option<&'static str> {
    LEGACY_VERSIONS.iter().copied().find(|v| *v == version)
}

fn trim_ows(value: &str) -> &str {
    value.trim_matches([' ', '\t'])
}

/// Returns a decision only for the selected v4 observations. The caller must
/// not translate `OutsideSlice` into permission, a success, or a generic v4
/// fallback. It remains unsupported by this crate.
#[must_use]
pub fn negotiate(request: Request<'_>) -> Decision<'_> {
    let header = request.protocol_header.map(trim_ows);
    let method_header = request.method_header.map(trim_ows);
    let header_names_modern = header.is_some_and(|h| h >= MODERN_VERSION);
    let (id, method) = match request.body {
        Body::InvalidRpc { echoable_id } => {
            return Decision::Reject {
                id: echoable_id,
                reason: Rejection::InvalidRpc,
            };
        }
        Body::Request { id, method } => (id, method),
        Body::Notification { method } => {
            return if method == Method::LegacyInitialized
                && request.claim == Claim::Absent
                && !header_names_modern
                && header.is_none_or(|value| legacy_supported(value).is_some())
            {
                Decision::NoBody202
            } else {
                Decision::OutsideSlice
            };
        }
    };
    if matches!(method, Method::OutsideSlice | Method::LegacyInitialized) {
        return Decision::OutsideSlice;
    }
    let reject = |reason| Decision::Reject {
        id: Some(id),
        reason,
    };
    let reply = |reply| Decision::Reply { id, reply };

    // Initialize normally lives in the legacy era. Only a well-formed claim
    // naming a modern revision can make it a modern method dispatch.
    if let Method::Initialize(params) = method {
        if !matches!(request.claim, Claim::Version(v) if v >= MODERN_VERSION) {
            if header_names_modern {
                return reject(Rejection::HeaderMismatch);
            }
            // The legacy handshake negotiates from params, even when the
            // non-modern header itself is not a supported legacy revision.
            let InitParams::Valid { requested_version } = params else {
                return reject(Rejection::BadLegacyInitializeParams);
            };
            return reply(Reply::Initialized {
                version: legacy_supported(requested_version).unwrap_or(LEGACY_VERSIONS[0]),
            });
        }
    }
    // A claim always takes the envelope path; neither malformed claims nor
    // modern headers without an envelope degrade to legacy stateless mode.
    let claim = match request.claim {
        Claim::Invalid => return reject(Rejection::InvalidEnvelope),
        Claim::Absent if header_names_modern => return reject(Rejection::InvalidEnvelope),
        Claim::Absent => {
            let version = match header {
                Some(value) => match legacy_supported(value) {
                    Some(value) => value,
                    None => {
                        return Decision::Reject {
                            id: None,
                            reason: Rejection::InvalidLegacyHeader,
                        };
                    }
                },
                None => LEGACY_DEFAULT,
            };
            return match method {
                Method::ListTools => reply(Reply::ListTools(Era::Legacy(version))),
                Method::Ping => reply(Reply::Pong),
                Method::Discover | Method::Unsupported(_) => reject(Rejection::UnknownLegacyMethod),
                _ => Decision::OutsideSlice,
            };
        }
        Claim::Version(version) => version,
    };
    // Compare present headers before checking support; ask for missing
    // standard headers after version support, as v4 does for requests.
    if header.is_some_and(|v| v != claim) || method_header.is_some_and(|m| !method.method_eq(m)) {
        return reject(Rejection::HeaderMismatch);
    }
    if !MODERN_VERSIONS.contains(&claim) {
        return reject(Rejection::UnsupportedRevision);
    }
    if header.is_none() || method_header.is_none() {
        return reject(Rejection::HeaderMismatch);
    }
    match method {
        Method::Discover => reply(Reply::Discover {
            supported_versions: MODERN_VERSIONS,
        }),
        Method::ListTools => reply(Reply::ListTools(Era::Modern)),
        Method::Initialize(_) | Method::Ping | Method::Unsupported(_) => {
            reject(Rejection::UnknownModernMethod)
        }
        _ => Decision::OutsideSlice,
    }
}
