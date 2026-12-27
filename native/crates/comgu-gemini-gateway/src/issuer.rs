//! Route model for the Gemini gateway.
//!
//! Reuses `comgu-tunnel`'s canonical issuer grammar for Tailscale and zrok2
//! and adds the v4.1.7 manual HTTPS issuer shape. A route determines the
//! public issuer, the loopback mount that Tailscale strips, the metadata
//! paths, whether dynamic client registration is available, and the fixed
//! zrok2 loopback port. Nothing here binds a listener or contacts a provider.

use std::fmt;

use comgu_tunnel::{
    IssuerKind, ZROK_LOOPBACK_PORT, ZrokRecordError, ZrokResumeIntent, ZrokResumeRecord,
    ZrokSavedRoute, classify_issuer,
};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::crypto::digest_hex;

pub const ROUTE_RECORD_MAX_BYTES: usize = 4096;
pub const GOOGLE_CALLBACK_HOSTS: [&str; 3] = [
    "oauth-redirect.googleusercontent.com",
    "oauth-redirect-sandbox.googleusercontent.com",
    "oauth-redirect-test.googleusercontent.com",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouteKind {
    Tailscale,
    Zrok2,
    Manual,
}

impl RouteKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tailscale => "tailscale",
            Self::Zrok2 => "zrok2",
            Self::Manual => "manual",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "tailscale" => Some(Self::Tailscale),
            "zrok2" => Some(Self::Zrok2),
            "manual" => Some(Self::Manual),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RouteSpec {
    Tailscale { issuer: String },
    Zrok2 { issuer: String },
    Manual { issuer: String },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouteError {
    InvalidIssuer,
    InvalidPort,
}

impl fmt::Display for RouteError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::InvalidIssuer => "invalid Gemini route issuer",
            Self::InvalidPort => "invalid Gemini loopback port",
        })
    }
}

impl std::error::Error for RouteError {}

/// Validated route facts used by the HTTP surface. Debug output never
/// includes the issuer host or any credential.
#[derive(Clone, Eq, PartialEq)]
pub struct RouteInfo {
    kind: RouteKind,
    issuer: String,
    public_origin: String,
    hostname: String,
    mount: String,
    resource: String,
    resource_metadata_url: String,
    confidential: bool,
    methods: &'static [&'static str],
}

impl fmt::Debug for RouteInfo {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("RouteInfo")
            .field("kind", &self.kind)
            .field("mounted", &!self.mount.is_empty())
            .field("confidential", &self.confidential)
            .finish_non_exhaustive()
    }
}

const CONFIDENTIAL_METHODS: [&str; 2] = ["client_secret_basic", "client_secret_post"];
const PUBLIC_METHODS: [&str; 3] = ["client_secret_post", "client_secret_basic", "none"];

fn manual_parts(value: &str) -> Option<(String, String, String)> {
    if value.is_empty() || value.len() > 200 || !value.is_ascii() {
        return None;
    }
    let url = Url::parse(value).ok()?;
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let host = url.host_str()?.to_owned();
    url.domain()?;
    if classify_issuer(value).is_some() {
        return None;
    }
    let origin = url.origin().ascii_serialization();
    let mount = if value == origin {
        String::new()
    } else if value == format!("{origin}/comgu") {
        "/comgu".to_owned()
    } else {
        return None;
    };
    Some((origin, host, mount))
}

impl RouteSpec {
    #[must_use]
    pub fn kind(&self) -> RouteKind {
        match self {
            Self::Tailscale { .. } => RouteKind::Tailscale,
            Self::Zrok2 { .. } => RouteKind::Zrok2,
            Self::Manual { .. } => RouteKind::Manual,
        }
    }

    #[must_use]
    pub fn issuer(&self) -> &str {
        match self {
            Self::Tailscale { issuer } | Self::Zrok2 { issuer } | Self::Manual { issuer } => issuer,
        }
    }

    /// Validates the issuer grammar and derives the public/loopback surface.
    pub fn info(&self) -> Result<RouteInfo, RouteError> {
        let issuer = self.issuer();
        let (kind, public_origin, hostname, mount) = match self {
            Self::Tailscale { .. } => {
                let classified = classify_issuer(issuer).ok_or(RouteError::InvalidIssuer)?;
                let kind = classified.kind();
                if kind == IssuerKind::Zrok2Reserved {
                    return Err(RouteError::InvalidIssuer);
                }
                let url = Url::parse(issuer).map_err(|_| RouteError::InvalidIssuer)?;
                let host = url.host_str().ok_or(RouteError::InvalidIssuer)?.to_owned();
                let mount = if kind == IssuerKind::TailscaleShared443 {
                    "/comgu".to_owned()
                } else {
                    String::new()
                };
                (
                    RouteKind::Tailscale,
                    url.origin().ascii_serialization(),
                    host,
                    mount,
                )
            }
            Self::Zrok2 { .. } => {
                let classified = classify_issuer(issuer).ok_or(RouteError::InvalidIssuer)?;
                if classified.kind() != IssuerKind::Zrok2Reserved {
                    return Err(RouteError::InvalidIssuer);
                }
                let url = Url::parse(issuer).map_err(|_| RouteError::InvalidIssuer)?;
                let host = url.host_str().ok_or(RouteError::InvalidIssuer)?.to_owned();
                (
                    RouteKind::Zrok2,
                    url.origin().ascii_serialization(),
                    host,
                    String::new(),
                )
            }
            Self::Manual { .. } => {
                let (origin, host, mount) =
                    manual_parts(issuer).ok_or(RouteError::InvalidIssuer)?;
                (RouteKind::Manual, origin, host, mount)
            }
        };
        let confidential = !mount.is_empty() || kind == RouteKind::Zrok2;
        let methods: &'static [&'static str] = if confidential {
            &CONFIDENTIAL_METHODS
        } else {
            &PUBLIC_METHODS
        };
        let resource = format!("{issuer}/mcp");
        let resource_metadata_url =
            format!("{public_origin}/.well-known/oauth-protected-resource{mount}/mcp");
        Ok(RouteInfo {
            kind,
            issuer: issuer.to_owned(),
            public_origin,
            hostname,
            mount,
            resource,
            resource_metadata_url,
            confidential,
            methods,
        })
    }

    /// Default loopback port for this route, if fixed by the route contract.
    #[must_use]
    pub fn default_port(&self) -> Option<u16> {
        match self {
            Self::Zrok2 { .. } => Some(ZROK_LOOPBACK_PORT),
            Self::Tailscale { .. } | Self::Manual { .. } => None,
        }
    }
}

impl RouteInfo {
    #[must_use]
    pub fn kind(&self) -> RouteKind {
        self.kind
    }

    #[must_use]
    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    #[must_use]
    pub fn public_origin(&self) -> &str {
        &self.public_origin
    }

    #[must_use]
    pub fn hostname(&self) -> &str {
        &self.hostname
    }

    #[must_use]
    pub fn mount(&self) -> &str {
        &self.mount
    }

    #[must_use]
    pub fn is_mounted(&self) -> bool {
        !self.mount.is_empty()
    }

    #[must_use]
    pub fn is_zrok(&self) -> bool {
        self.kind == RouteKind::Zrok2
    }

    #[must_use]
    pub fn resource(&self) -> &str {
        &self.resource
    }

    #[must_use]
    pub fn resource_metadata_url(&self) -> &str {
        &self.resource_metadata_url
    }

    #[must_use]
    pub fn confidential(&self) -> bool {
        self.confidential
    }

    #[must_use]
    pub fn methods(&self) -> &'static [&'static str] {
        self.methods
    }

    #[must_use]
    pub fn supports_method(&self, method: &str) -> bool {
        self.methods.contains(&method)
    }

    /// Loopback paths accepted for protected-resource metadata. Tailscale
    /// strips the public `/comgu` mount before proxying to loopback.
    #[must_use]
    pub fn resource_paths(&self) -> &'static [&'static str] {
        if self.is_mounted() {
            &[
                "/.well-known/oauth-protected-resource/mcp",
                "/.well-known/oauth-protected-resource/mcp/",
            ]
        } else {
            &[
                "/.well-known/oauth-protected-resource",
                "/.well-known/oauth-protected-resource/mcp",
            ]
        }
    }

    /// Loopback paths accepted for authorization-server metadata.
    #[must_use]
    pub fn authorization_server_paths(&self) -> &'static [&'static str] {
        if self.is_mounted() {
            &[
                "/.well-known/oauth-authorization-server",
                "/.well-known/oauth-authorization-server/",
            ]
        } else {
            &["/.well-known/oauth-authorization-server"]
        }
    }

    /// Public form action for the consent page (includes the mount prefix).
    #[must_use]
    pub fn form_action(&self) -> String {
        format!("{}/authorize", self.mount)
    }

    /// Host header guard for proxied routes. Tailscale shared `/comgu` and
    /// zrok2 preserve the public Host; dedicated/legacy Tailscale and manual
    /// routes are local-only and have no host guard.
    #[must_use]
    pub fn guarded_host(&self) -> Option<&str> {
        if self.is_mounted() || self.is_zrok() {
            Some(&self.hostname)
        } else {
            None
        }
    }

    /// Validates a loopback port for this route. Port `0` requests an
    /// ephemeral test listener and is never written to a route record.
    pub fn validate_port(&self, port: u16) -> Result<(), RouteError> {
        if port == 0 {
            return Ok(());
        }
        match self.kind {
            RouteKind::Zrok2 => {
                if port == ZROK_LOOPBACK_PORT {
                    Ok(())
                } else {
                    Err(RouteError::InvalidPort)
                }
            }
            RouteKind::Tailscale | RouteKind::Manual => {
                if port >= 1024 {
                    Ok(())
                } else {
                    Err(RouteError::InvalidPort)
                }
            }
        }
    }
}

/// v4 selected-root grammar (`^[a-z0-9][a-z0-9._-]*$`, at most 32 bytes).
#[must_use]
pub fn valid_selected_root(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && (name.as_bytes()[0].is_ascii_lowercase() || name.as_bytes()[0].is_ascii_digit())
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'-' | b'_')
        })
}

/// Google OAuth callback allowlist (v4.1.7 contract).
#[must_use]
pub fn google_callback(value: &str) -> bool {
    if value.is_empty() || value.len() > 512 {
        return false;
    }
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    if url.scheme() != "https"
        || !GOOGLE_CALLBACK_HOSTS.contains(&url.host_str().unwrap_or(""))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.as_str() != value
    {
        return false;
    }
    let path = url.path();
    let Some(rest) = path
        .strip_prefix("/a/")
        .or_else(|| path.strip_prefix("/r/"))
    else {
        return false;
    };
    !rest.is_empty()
        && rest.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'~' | b'/' | b'-')
        })
}

/// v4.1.7 Gemini issuer shape for manual routes: HTTPS origin or origin +
/// `/comgu`, no port, DNS hostname.
#[must_use]
pub fn is_manual_issuer(value: &str) -> bool {
    manual_parts(value).is_some()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouteRecordError {
    TooLarge,
    Malformed,
    InvalidIssuer,
    InvalidRoot,
    InvalidPort,
    InvalidDigest,
    InvalidCapabilities,
    UnsupportedShape,
}

impl fmt::Display for RouteRecordError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::TooLarge => "route record too large",
            Self::Malformed => "malformed route record",
            Self::InvalidIssuer => "invalid route issuer",
            Self::InvalidRoot => "invalid selected root",
            Self::InvalidPort => "invalid route port",
            Self::InvalidDigest => "invalid route digest",
            Self::InvalidCapabilities => "invalid route capabilities",
            Self::UnsupportedShape => "unsupported route record shape",
        })
    }
}

impl std::error::Error for RouteRecordError {}

impl From<ZrokRecordError> for RouteRecordError {
    fn from(error: ZrokRecordError) -> Self {
        match error {
            ZrokRecordError::TooLarge => Self::TooLarge,
            ZrokRecordError::Malformed => Self::Malformed,
            ZrokRecordError::UnsupportedShape => Self::UnsupportedShape,
            ZrokRecordError::InvalidIssuer => Self::InvalidIssuer,
            ZrokRecordError::InvalidRoot => Self::InvalidRoot,
            ZrokRecordError::InvalidDigest => Self::InvalidDigest,
            ZrokRecordError::InvalidCapabilities => Self::InvalidCapabilities,
        }
    }
}

/// Saved Tailscale/manual route record (`gemini-route.json`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RouteRecord {
    pub selected_root: String,
    pub issuer: String,
    pub port: u16,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRouteRecord {
    schema: u8,
    #[serde(rename = "selectedRoot")]
    selected_root: String,
    issuer: String,
    port: u16,
}

impl RouteRecord {
    pub fn parse(bytes: &[u8]) -> Result<Self, RouteRecordError> {
        if bytes.len() > ROUTE_RECORD_MAX_BYTES {
            return Err(RouteRecordError::TooLarge);
        }
        let raw: RawRouteRecord =
            serde_json::from_slice(bytes).map_err(|_| RouteRecordError::Malformed)?;
        if raw.schema != 1 {
            return Err(RouteRecordError::UnsupportedShape);
        }
        if !valid_selected_root(&raw.selected_root) {
            return Err(RouteRecordError::InvalidRoot);
        }
        let spec = match classify_issuer(&raw.issuer) {
            Some(classified) if classified.kind() != IssuerKind::Zrok2Reserved => {
                RouteSpec::Tailscale {
                    issuer: raw.issuer.clone(),
                }
            }
            Some(_) => return Err(RouteRecordError::InvalidIssuer),
            None if is_manual_issuer(&raw.issuer) => RouteSpec::Manual {
                issuer: raw.issuer.clone(),
            },
            None => return Err(RouteRecordError::InvalidIssuer),
        };
        let info = spec.info().map_err(|_| RouteRecordError::InvalidIssuer)?;
        info.validate_port(raw.port)
            .map_err(|_| RouteRecordError::InvalidPort)?;
        if raw.port == 0 {
            return Err(RouteRecordError::InvalidPort);
        }
        Ok(Self {
            selected_root: raw.selected_root,
            issuer: raw.issuer,
            port: raw.port,
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        let raw = RawRouteRecord {
            schema: 1,
            selected_root: self.selected_root.clone(),
            issuer: self.issuer.clone(),
            port: self.port,
        };
        serde_json::to_vec(&raw).unwrap_or_default()
    }
}

/// Saved zrok2 route record (`gemini-zrok-route.json`).
pub fn parse_zrok_route(bytes: &[u8]) -> Result<ZrokSavedRoute, RouteRecordError> {
    if bytes.len() > ROUTE_RECORD_MAX_BYTES {
        return Err(RouteRecordError::TooLarge);
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Raw {
        issuer: String,
        #[serde(rename = "selectedRoot")]
        selected_root: String,
    }
    let raw: Raw = serde_json::from_slice(bytes).map_err(|_| RouteRecordError::Malformed)?;
    ZrokSavedRoute::parse(&raw.issuer, &raw.selected_root).map_err(RouteRecordError::from)
}

pub fn encode_zrok_route(route: &ZrokSavedRoute) -> Vec<u8> {
    #[derive(Serialize)]
    struct Raw<'a> {
        issuer: &'a str,
        #[serde(rename = "selectedRoot")]
        selected_root: &'a str,
    }
    serde_json::to_vec(&Raw {
        issuer: route.canonical_issuer(),
        selected_root: route.selected_root(),
    })
    .unwrap_or_default()
}

/// Saved zrok2 resume intent (`gemini-zrok-resume.json`).
pub fn parse_zrok_resume(bytes: &[u8]) -> Result<ZrokResumeIntent, RouteRecordError> {
    ZrokResumeIntent::parse_json(bytes).map_err(RouteRecordError::from)
}

pub fn encode_zrok_resume_active(record: &ZrokResumeRecord) -> Vec<u8> {
    #[derive(Serialize)]
    struct Raw<'a> {
        schema: u8,
        active: bool,
        #[serde(rename = "verifyOnStartup", skip_serializing_if = "Option::is_none")]
        startup_proof: Option<bool>,
        issuer: &'a str,
        #[serde(rename = "selectedRoot")]
        selected_root: &'a str,
        #[serde(rename = "routeIdentity")]
        route_identity: String,
        scope: String,
        capabilities: u8,
    }
    serde_json::to_vec(&Raw {
        schema: if record.startup_proof() { 2 } else { 1 },
        active: true,
        startup_proof: record.startup_proof().then_some(true),
        issuer: record.route().canonical_issuer(),
        selected_root: record.route().selected_root(),
        route_identity: crate::crypto::hex(record.route_identity()),
        scope: crate::crypto::hex(record.scope()),
        capabilities: record.capabilities(),
    })
    .unwrap_or_default()
}

pub fn encode_zrok_resume_stopped() -> Vec<u8> {
    #[derive(Serialize)]
    struct Raw {
        schema: u8,
        active: bool,
    }
    serde_json::to_vec(&Raw {
        schema: 1,
        active: false,
    })
    .unwrap_or_default()
}

/// Stopped intent that retains the owner's explicit startup-verification
/// consent for the exact bound route, scope and capabilities. It never starts
/// a route by itself; a later explicit Verify may reuse it.
pub fn encode_zrok_resume_stopped_with_consent(record: &ZrokResumeRecord) -> Vec<u8> {
    if !record.startup_proof() {
        return encode_zrok_resume_stopped();
    }
    #[derive(Serialize)]
    struct Raw<'a> {
        schema: u8,
        active: bool,
        #[serde(rename = "verifyOnStartup")]
        startup_proof: bool,
        issuer: &'a str,
        #[serde(rename = "selectedRoot")]
        selected_root: &'a str,
        #[serde(rename = "routeIdentity")]
        route_identity: String,
        scope: String,
        capabilities: u8,
    }
    serde_json::to_vec(&Raw {
        schema: 2,
        active: false,
        startup_proof: true,
        issuer: record.route().canonical_issuer(),
        selected_root: record.route().selected_root(),
        route_identity: crate::crypto::hex(record.route_identity()),
        scope: crate::crypto::hex(record.scope()),
        capabilities: record.capabilities(),
    })
    .unwrap_or_default()
}

/// Opaque route-file identity used by the zrok2 resume record.
#[must_use]
pub fn route_identity(route_bytes: &[u8]) -> String {
    digest_hex(route_bytes)
}

/// Opaque scope digest derived from caller-supplied workspace material.
#[must_use]
pub fn scope_digest(material: &str) -> String {
    digest_hex(material.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tailscale_shared_issuer_is_mounted_and_confidential() {
        let info = RouteSpec::Tailscale {
            issuer: "https://tan.tailnet.ts.net/comgu".to_owned(),
        }
        .info()
        .unwrap();
        assert_eq!(info.kind(), RouteKind::Tailscale);
        assert_eq!(info.mount(), "/comgu");
        assert_eq!(info.resource(), "https://tan.tailnet.ts.net/comgu/mcp");
        assert_eq!(
            info.resource_metadata_url(),
            "https://tan.tailnet.ts.net/.well-known/oauth-protected-resource/comgu/mcp"
        );
        assert!(info.confidential());
        assert_eq!(info.guarded_host(), Some("tan.tailnet.ts.net"));
        assert_eq!(info.form_action(), "/comgu/authorize");
        assert_eq!(
            info.resource_paths(),
            &[
                "/.well-known/oauth-protected-resource/mcp",
                "/.well-known/oauth-protected-resource/mcp/"
            ]
        );
        assert_eq!(
            info.authorization_server_paths(),
            &[
                "/.well-known/oauth-authorization-server",
                "/.well-known/oauth-authorization-server/"
            ]
        );
    }

    #[test]
    fn tailscale_dedicated_and_legacy_are_unmounted() {
        for issuer in [
            "https://tan.tailnet.ts.net",
            "https://tan.tailnet.ts.net:8443",
            "https://tan.tailnet.ts.net:10000",
        ] {
            let info = RouteSpec::Tailscale {
                issuer: issuer.to_owned(),
            }
            .info()
            .unwrap();
            assert_eq!(info.mount(), "");
            assert!(!info.confidential());
            assert_eq!(info.guarded_host(), None);
            assert_eq!(
                info.resource_paths(),
                &[
                    "/.well-known/oauth-protected-resource",
                    "/.well-known/oauth-protected-resource/mcp"
                ]
            );
            assert!(info.supports_method("none"));
        }
    }

    #[test]
    fn zrok_issuer_is_confidential_with_fixed_port() {
        let spec = RouteSpec::Zrok2 {
            issuer: "https://tan-comgu-mcp.shares.zrok.io".to_owned(),
        };
        let info = spec.info().unwrap();
        assert_eq!(info.kind(), RouteKind::Zrok2);
        assert!(info.confidential());
        assert!(info.is_zrok());
        assert_eq!(info.guarded_host(), Some("tan-comgu-mcp.shares.zrok.io"));
        assert_eq!(spec.default_port(), Some(ZROK_LOOPBACK_PORT));
        assert!(info.validate_port(ZROK_LOOPBACK_PORT).is_ok());
        assert!(info.validate_port(43830).is_err());
        assert!(info.validate_port(0).is_ok());
        assert!(!info.supports_method("none"));
    }

    #[test]
    fn manual_issuer_accepts_origin_and_comgu_mount() {
        let plain = RouteSpec::Manual {
            issuer: "https://bridge.example.test".to_owned(),
        }
        .info()
        .unwrap();
        assert_eq!(plain.kind(), RouteKind::Manual);
        assert!(!plain.confidential());
        assert_eq!(plain.mount(), "");
        assert_eq!(
            plain.resource_metadata_url(),
            "https://bridge.example.test/.well-known/oauth-protected-resource/mcp"
        );
        assert!(plain.supports_method("none"));
        let mounted = RouteSpec::Manual {
            issuer: "https://bridge.example.test/comgu".to_owned(),
        }
        .info()
        .unwrap();
        assert_eq!(mounted.mount(), "/comgu");
        assert!(mounted.confidential());
    }

    #[test]
    fn route_grammar_rejects_mismatches_and_aliases() {
        assert!(
            RouteSpec::Tailscale {
                issuer: "https://tan-comgu-mcp.shares.zrok.io".to_owned()
            }
            .info()
            .is_err()
        );
        assert!(
            RouteSpec::Zrok2 {
                issuer: "https://tan.tailnet.ts.net/comgu".to_owned()
            }
            .info()
            .is_err()
        );
        assert!(
            RouteSpec::Manual {
                issuer: "http://bridge.example.test".to_owned()
            }
            .info()
            .is_err()
        );
        assert!(
            RouteSpec::Manual {
                issuer: "https://bridge.example.test:8443".to_owned()
            }
            .info()
            .is_err()
        );
        assert!(
            RouteSpec::Manual {
                issuer: "https://bridge.example.test/other".to_owned()
            }
            .info()
            .is_err()
        );
        assert!(
            RouteSpec::Manual {
                issuer: "https://tan.tailnet.ts.net/comgu".to_owned()
            }
            .info()
            .is_err()
        );
        assert!(
            RouteSpec::Manual {
                issuer: "https://tan-comgu-mcp.shares.zrok.io".to_owned()
            }
            .info()
            .is_err()
        );
    }

    #[test]
    fn google_callbacks_are_strict() {
        assert!(google_callback(
            "https://oauth-redirect.googleusercontent.com/r/test-app"
        ));
        assert!(google_callback(
            "https://oauth-redirect-sandbox.googleusercontent.com/a/test-app"
        ));
        assert!(google_callback(
            "https://oauth-redirect-test.googleusercontent.com/r/test-app"
        ));
        assert!(!google_callback("https://unsafe.example/r/test-app"));
        assert!(!google_callback(
            "https://oauth-redirect.googleusercontent.com/r/test-app?x=1"
        ));
        assert!(!google_callback(
            "https://oauth-redirect.googleusercontent.com/r/"
        ));
        assert!(!google_callback(
            "http://oauth-redirect.googleusercontent.com/r/test-app"
        ));
        assert!(!google_callback(
            "https://oauth-redirect.googleusercontent.com:443/r/test-app"
        ));
    }

    #[test]
    fn route_record_round_trips_and_rejects_unknown_fields() {
        let record = RouteRecord {
            selected_root: "docs".to_owned(),
            issuer: "https://tan.tailnet.ts.net/comgu".to_owned(),
            port: 43829,
        };
        let encoded = record.encode();
        assert_eq!(RouteRecord::parse(&encoded).unwrap(), record);
        let extra = br#"{"schema":1,"selectedRoot":"docs","issuer":"https://tan.tailnet.ts.net/comgu","port":43829,"extra":1}"#;
        assert_eq!(RouteRecord::parse(extra), Err(RouteRecordError::Malformed));
        let v4_shaped =
            br#"{"selectedRoot":"docs","issuer":"https://tan.tailnet.ts.net/comgu","port":43829}"#;
        assert_eq!(
            RouteRecord::parse(v4_shaped),
            Err(RouteRecordError::Malformed)
        );
        let wrong_schema =
            br#"{"schema":2,"selectedRoot":"docs","issuer":"https://tan.tailnet.ts.net/comgu","port":43829}"#;
        assert_eq!(
            RouteRecord::parse(wrong_schema),
            Err(RouteRecordError::UnsupportedShape)
        );
        let zrok = br#"{"schema":1,"selectedRoot":"docs","issuer":"https://tan-comgu-mcp.shares.zrok.io","port":43829}"#;
        assert_eq!(
            RouteRecord::parse(zrok),
            Err(RouteRecordError::InvalidIssuer)
        );
        let bad_port = br#"{"schema":1,"selectedRoot":"docs","issuer":"https://tan.tailnet.ts.net/comgu","port":80}"#;
        assert_eq!(
            RouteRecord::parse(bad_port),
            Err(RouteRecordError::InvalidPort)
        );
    }

    #[test]
    fn zrok_route_and_resume_round_trip() {
        let route = ZrokSavedRoute::parse("https://tan-comgu-mcp.shares.zrok.io", "docs").unwrap();
        let bytes = encode_zrok_route(&route);
        let parsed = parse_zrok_route(&bytes).unwrap();
        assert_eq!(parsed.canonical_issuer(), route.canonical_issuer());
        assert_eq!(parsed.selected_root(), route.selected_root());

        let identity = route_identity(&bytes);
        let scope = scope_digest("workspace-material");
        let record = ZrokResumeRecord::parse(
            "https://tan-comgu-mcp.shares.zrok.io",
            "docs",
            &identity,
            &scope,
            3,
        )
        .unwrap();
        let opted_in = record.clone().with_startup_proof(true);
        let opt_in_bytes = encode_zrok_resume_active(&opted_in);
        assert_eq!(
            parse_zrok_resume(&opt_in_bytes),
            Ok(ZrokResumeIntent::Active(opted_in.clone()))
        );
        let opt_in_json = String::from_utf8(opt_in_bytes).unwrap();
        for wrong in [
            opt_in_json.replace("\"schema\":2", "\"schema\":1"),
            opt_in_json.replace("\"verifyOnStartup\":true", "\"verifyOnStartup\":false"),
        ] {
            assert!(parse_zrok_resume(wrong.as_bytes()).is_err());
        }
        let active = encode_zrok_resume_active(&record);
        let parsed = parse_zrok_resume(&active).unwrap();
        match parsed {
            ZrokResumeIntent::Active(parsed) => {
                assert_eq!(parsed.route().selected_root(), "docs");
                assert_eq!(parsed.capabilities(), 3);
                assert_eq!(crate::crypto::hex(parsed.route_identity()), identity);
            }
            ZrokResumeIntent::Stopped | ZrokResumeIntent::StoppedWithConsent(_) => {
                panic!("expected active intent")
            }
        }
        let stopped = encode_zrok_resume_stopped();
        assert!(matches!(
            parse_zrok_resume(&stopped).unwrap(),
            ZrokResumeIntent::Stopped
        ));
        let stopped_with_consent = encode_zrok_resume_stopped_with_consent(&opted_in);
        assert_eq!(
            parse_zrok_resume(&stopped_with_consent),
            Ok(ZrokResumeIntent::StoppedWithConsent(opted_in.clone()))
        );
        assert_eq!(
            encode_zrok_resume_stopped_with_consent(&record),
            encode_zrok_resume_stopped()
        );
    }

    #[test]
    fn route_records_reject_oversized_bytes() {
        let oversized = vec![b' '; ROUTE_RECORD_MAX_BYTES + 1];
        assert_eq!(
            RouteRecord::parse(&oversized),
            Err(RouteRecordError::TooLarge)
        );
        assert_eq!(
            parse_zrok_route(&oversized),
            Err(RouteRecordError::TooLarge)
        );
        let exact = vec![b' '; ROUTE_RECORD_MAX_BYTES];
        assert_eq!(RouteRecord::parse(&exact), Err(RouteRecordError::Malformed));
        assert_eq!(parse_zrok_route(&exact), Err(RouteRecordError::Malformed));
    }
}
