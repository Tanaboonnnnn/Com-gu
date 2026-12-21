//! Bounded passive conversion of Serve JSON bytes to one exact route's typed
//! diagnostic observations. No plugin/API, network, URL fetch, subprocess,
//! binding, proof generation, join, provider lifecycle or authorization.
#![forbid(unsafe_code)]

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    marker::PhantomData,
};

use comgu_provider_classification::{
    Handler, Issuer, IssuerKind, LocalListener, Node, PublicMapping, Serve, TailscaleStatus,
    classify_issuer, classify_tailscale,
};
use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, Visitor},
};

/// Matches the v4 local Serve diagnostic subprocess maxBuffer; this API never
/// runs a subprocess. Explicitly applied before the parser accepts any bytes.
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;
/// Conservative candidate limit, not a statement about v4's accepted maximum.
pub const MAX_MAP_ENTRIES: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParseFailure {
    InvalidSelection,
    InputTooLarge,
    MalformedOrUnsupported,
}

/// Serde's common map types would otherwise silently overwrite prior keys.
/// This applies the limit and checks uniqueness after JSON string decoding.
struct UniqueMap<T>(BTreeMap<String, T>);

impl<T> Default for UniqueMap<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for UniqueMap<T> {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        struct MapVisitor<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for MapVisitor<T> {
            type Value = UniqueMap<T>;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("an object with unique keys within budget")
            }

            fn visit_map<M: MapAccess<'de>>(
                self,
                mut incoming: M,
            ) -> Result<Self::Value, M::Error> {
                let mut values = BTreeMap::new();
                while let Some(key) = incoming.next_key::<String>()? {
                    if values.len() >= MAX_MAP_ENTRIES || values.contains_key(&key) {
                        return Err(M::Error::custom("ambiguous or oversized map"));
                    }
                    values.insert(key, incoming.next_value()?);
                }
                Ok(UniqueMap(values))
            }
        }
        decoder.deserialize_map(MapVisitor(PhantomData))
    }
}

/// Serde struct derives can accept positional sequences. Require a JSON
/// object at every structural boundary before invoking derived validation.
#[derive(Default)]
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a strict configuration object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        decoder.deserialize_map(ObjectVisitor(PhantomData))
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Root {
    #[serde(rename = "TCP")]
    tcp: UniqueMap<Object<TcpRule>>,
    #[serde(rename = "Web")]
    web: UniqueMap<Object<Web>>,
    #[serde(rename = "AllowFunnel")]
    allow_funnel: UniqueMap<bool>,
    #[serde(rename = "Foreground")]
    foreground: UniqueMap<Object<Frame>>,
    #[serde(rename = "Services")]
    _services: Object<Empty>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Frame {
    #[serde(rename = "TCP")]
    tcp: UniqueMap<Object<TcpRule>>,
    #[serde(rename = "Web")]
    web: UniqueMap<Object<Web>>,
    #[serde(rename = "AllowFunnel")]
    allow_funnel: UniqueMap<bool>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TcpRule {
    Https(HttpsRule),
    Forward(ForwardRule),
    Occupied(Empty),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HttpsRule {
    #[serde(rename = "HTTPS")]
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ForwardRule {
    #[serde(rename = "TCPForward")]
    target: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Web {
    #[serde(rename = "Handlers")]
    handlers: UniqueMap<Object<Proxy>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proxy {
    #[serde(rename = "Proxy")]
    target: String,
}

struct Mapping {
    host: String,
    foreground: bool,
    exact_https: bool,
    funnel_public: bool,
    handlers: BTreeMap<String, Proxy>,
}

/// Owns selection and evidence together, preventing a filtered snapshot from
/// being fed to a different route's classifier. The API returns only existing
/// passive diagnostics, not raw host data, provider settings or control.
pub struct BoundServe {
    issuer: Issuer,
    selected_host: String,
    public_port: u16,
    local_port: u16,
    observed: Vec<Mapping>,
    unrelated_claim: bool,
}

impl BoundServe {
    #[must_use]
    pub fn classify(&self, node: Node<'_>, listener: LocalListener) -> TailscaleStatus {
        let handlers: Vec<Vec<Handler<'_>>> = self
            .observed
            .iter()
            .map(|mapping| {
                mapping
                    .handlers
                    .iter()
                    .map(|(mount, proxy)| Handler {
                        mount,
                        proxy: &proxy.target,
                    })
                    .collect()
            })
            .collect();
        let entries: Vec<PublicMapping<'_>> = self
            .observed
            .iter()
            .zip(&handlers)
            .map(|(mapping, handlers)| PublicMapping {
                hostname: &mapping.host,
                public_port: self.public_port,
                foreground: mapping.foreground,
                exact_https: mapping.exact_https,
                funnel_public: mapping.funnel_public,
                handlers,
            })
            .collect();
        classify_tailscale(
            &self.issuer,
            self.local_port,
            node,
            Serve::Known {
                entries: &entries,
                unrelated_claims_selected_local_port: self.unrelated_claim,
            },
            listener,
        )
    }

    fn convert_frame(&mut self, frame: Frame, foreground: bool) -> Result<(), ParseFailure> {
        let unsupported = ParseFailure::MalformedOrUnsupported;
        let mut selected_tcp = None;
        for (key, Object(rule)) in frame.tcp.0 {
            let port = canonical_port(&key).ok_or(unsupported)?;
            if let TcpRule::Forward(rule) = &rule {
                let target = loopback_forward(&rule.target).ok_or(unsupported)?;
                if target == self.local_port {
                    self.unrelated_claim = true;
                }
            }
            if port == self.public_port {
                selected_tcp = Some(matches!(rule, TcpRule::Https(HttpsRule { enabled: true })));
            }
        }
        let mut selected: BTreeMap<String, Mapping> = BTreeMap::new();
        let make = |host: &str| Mapping {
            host: host.to_owned(),
            foreground,
            exact_https: selected_tcp == Some(true),
            funnel_public: false,
            handlers: BTreeMap::new(),
        };
        for (address, Object(web)) in frame.web.0 {
            let (host, port) = address_scope(&address).ok_or(unsupported)?;
            if web.handlers.0.is_empty() {
                return Err(unsupported);
            }
            let mut forms = BTreeSet::new();
            for (mount, Object(proxy)) in &web.handlers.0 {
                let target = loopback_proxy(&proxy.target).ok_or(unsupported)?;
                if !supported_mount(mount)
                    || !forms.insert(mount.strip_suffix('/').unwrap_or(mount))
                {
                    return Err(unsupported);
                }
                if (port != self.public_port || host != self.selected_host)
                    && target == self.local_port
                {
                    self.unrelated_claim = true;
                }
            }
            if port == self.public_port {
                selected
                    .entry(host.to_owned())
                    .or_insert_with(|| make(host))
                    .handlers = web
                    .handlers
                    .0
                    .into_iter()
                    .map(|(mount, Object(proxy))| (mount, proxy))
                    .collect();
            }
        }
        for (address, public) in frame.allow_funnel.0 {
            let (host, port) = address_scope(&address).ok_or(unsupported)?;
            if port == self.public_port {
                selected
                    .entry(host.to_owned())
                    .or_insert_with(|| make(host))
                    .funnel_public = public;
            }
        }
        // TCP-only configuration is still an occupied public port. Creating
        // an opaque entry for the selected host with no Web/AllowFunnel data
        // forces a conflict, never "available".
        if selected.is_empty() && selected_tcp.is_some() {
            selected.insert(self.selected_host.clone(), make(&self.selected_host));
        }
        self.observed.extend(selected.into_values());
        Ok(())
    }
}

/// Parses only the validated, explicitly guided Tailscale subset. Missing
/// readback, unsupported or malformed JSON never means no configuration;
/// the caller must show an unavailable diagnostic on error, not retry with
/// an empty document or bind a route. A JSON null is the explicit v4 no-map
/// response only when supplied by the trusted owner.
pub fn observe(
    raw: &[u8],
    canonical_issuer: &str,
    local_port: u16,
) -> Result<BoundServe, ParseFailure> {
    if raw.len() > MAX_INPUT_BYTES {
        return Err(ParseFailure::InputTooLarge);
    }
    let invalid = ParseFailure::InvalidSelection;
    let issuer = classify_issuer(canonical_issuer).ok_or(invalid)?;
    let (public_port, suffix) = match issuer.kind() {
        IssuerKind::TailscaleShared443 => (443, "/comgu"),
        IssuerKind::TailscaleDedicated8443 => (8443, ":8443"),
        IssuerKind::TailscaleDedicated10000 => (10000, ":10000"),
        _ => return Err(invalid),
    };
    if local_port < 1024 {
        return Err(invalid);
    }
    let selected_host = canonical_issuer
        .strip_prefix("https://")
        .and_then(|value| value.strip_suffix(suffix))
        .ok_or(invalid)?;
    let mut bound = BoundServe {
        issuer,
        selected_host: selected_host.to_owned(),
        public_port,
        local_port,
        observed: Vec::new(),
        unrelated_claim: false,
    };
    let raw: Option<Object<Root>> =
        serde_json::from_slice(raw).map_err(|_| ParseFailure::MalformedOrUnsupported)?;
    if let Some(Object(root)) = raw {
        bound.convert_frame(
            Frame {
                tcp: root.tcp,
                web: root.web,
                allow_funnel: root.allow_funnel,
            },
            false,
        )?;
        for Object(frame) in root.foreground.0.into_values() {
            bound.convert_frame(frame, true)?;
        }
    }
    Ok(bound)
}

fn canonical_port(value: &str) -> Option<u16> {
    if value.is_empty()
        || value.len() > 5
        || value.starts_with('0')
        || !value.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    value.parse().ok()
}

fn address_scope(address: &str) -> Option<(&str, u16)> {
    let (host, port) = address.split_once(':')?;
    // Deliberately conservative: ASCII address keys from the supported
    // Tailscale subset. Do not lowercase, elide labels or ignore unfamiliar
    // address forms at other ports.
    if host.len() > 253
        || !host.split('.').all(|label| {
            let ascii = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit();
            let bytes = label.as_bytes();
            (1..=63).contains(&bytes.len())
                && ascii(&bytes[0])
                && ascii(&bytes[bytes.len() - 1])
                && bytes.iter().all(|b| ascii(b) || *b == b'-')
        })
    {
        return None;
    }
    Some((host, canonical_port(port)?))
}

fn without_loopback(target: &str) -> Option<&str> {
    target
        .strip_prefix("127.0.0.1:")
        .or_else(|| target.strip_prefix("localhost:"))
        .or_else(|| target.strip_prefix("[::1]:"))
}

fn loopback_forward(target: &str) -> Option<u16> {
    canonical_port(without_loopback(target)?)
}

fn loopback_proxy(proxy: &str) -> Option<u16> {
    let rest = without_loopback(proxy.strip_prefix("http://")?)?;
    let (port, path) = rest.split_once('/').unwrap_or((rest, ""));
    if path
        .bytes()
        .any(|b| b.is_ascii_control() || matches!(b, b'?' | b'#' | b'\\'))
    {
        return None;
    }
    canonical_port(port)
}

fn supported_mount(key: &str) -> bool {
    if key == "/" {
        return true;
    }
    let Some(path) = key.strip_prefix('/') else {
        return false;
    };
    let path = path.strip_suffix('/').unwrap_or(path);
    path.split('/').all(|part| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-'))
    })
}
