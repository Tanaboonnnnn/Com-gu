//! Inert provider/route diagnostics; never authorizes, starts, attaches or
//! probes a provider. Owner-supplied observation types are not proof tokens.
#![forbid(unsafe_code)]

use url::Url;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CoreMode {
    OpenAi,
    Cloudflared,
    ManualLocalOnly,
}

impl CoreMode {
    #[must_use]
    pub fn from_config(value: &str) -> Option<Self> {
        match value {
            "openai" => Some(Self::OpenAi),
            "cloudflared" => Some(Self::Cloudflared),
            "manual" => Some(Self::ManualLocalOnly),
            _ => None,
        }
    }
}

pub const SHARED_MOUNTS: [&str; 3] = [
    "/comgu",
    "/.well-known/oauth-protected-resource/comgu/mcp",
    "/.well-known/oauth-authorization-server/comgu",
];
pub const ZROK_LOOPBACK_PORT: u16 = 43_829;
const SHARED_TARGETS: [&str; 3] = [
    "",
    "/.well-known/oauth-protected-resource/mcp",
    "/.well-known/oauth-authorization-server",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IssuerKind {
    TailscaleLegacyLocal443,
    TailscaleDedicated8443,
    TailscaleDedicated10000,
    TailscaleShared443,
    Zrok2Reserved,
}

pub struct Issuer {
    host: String,
    kind: IssuerKind,
}

impl std::fmt::Debug for Issuer {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("Issuer")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl Issuer {
    #[must_use]
    pub const fn kind(&self) -> IssuerKind {
        self.kind
    }
}

fn label(label: &str) -> bool {
    let bytes = label.as_bytes();
    let alnum = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    (1..=63).contains(&bytes.len())
        && alnum(bytes[0])
        && alnum(bytes[bytes.len() - 1])
        && bytes.iter().copied().all(|b| alnum(b) || b == b'-')
}

fn tailscale_host(host: &str) -> bool {
    let Some(labels) = host.strip_suffix(".ts.net") else {
        return false;
    };
    let Some((node, tailnet)) = labels.split_once('.') else {
        return false;
    };
    label(node) && label(tailnet)
}

/// Recognizes the pinned canonical issuer grammar; never normalizes an
/// input into approval, follows redirects, resolves DNS, or treats an URL
/// as executable. The maintained parser handles canonical host/IDNA rules;
/// exact original-string comparison rejects aliases and parser rewrites.
#[must_use]
pub fn classify_issuer(value: &str) -> Option<Issuer> {
    if value.len() > 200 || !value.is_ascii() {
        return None;
    }
    let url = Url::parse(value).ok()?;
    if url.scheme() != "https" {
        return None;
    }
    let host = url.domain()?;
    let origin = url.origin().ascii_serialization();
    let kind = if let Some(prefix) = host.strip_suffix(".shares.zrok.io") {
        if value.len() <= 100 && url.port().is_none() && value == origin && label(prefix) {
            IssuerKind::Zrok2Reserved
        } else {
            return None;
        }
    } else if tailscale_host(host) {
        match (url.port(), value.strip_prefix(&origin)?) {
            (Some(8443), "") => IssuerKind::TailscaleDedicated8443,
            (Some(10000), "") => IssuerKind::TailscaleDedicated10000,
            (None, "") => IssuerKind::TailscaleLegacyLocal443,
            (None, "/comgu") => IssuerKind::TailscaleShared443,
            _ => return None,
        }
    } else {
        return None;
    };
    Some(Issuer {
        host: host.to_owned(),
        kind,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SharedPolicy {
    Unavailable,
    Disabled,
    Allows443,
}

#[derive(Clone, Copy)]
pub enum Node<'a> {
    Missing,
    Offline,
    Unknown,
    Running {
        dns_name: &'a str,
        shared_policy: SharedPolicy,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalListener {
    /// A fresh owner observation, never inferred from Serve or a saved route.
    OwnedCurrent,
    NoOwnerPortFree,
    NoOwnerPortBusy,
    Unknown,
}

#[derive(Clone, Copy)]
pub struct Handler<'a> {
    pub mount: &'a str,
    /// Exact unnormalized proxy value parsed from an otherwise supported
    /// typed Serve snapshot by a future adapter.
    pub proxy: &'a str,
}

#[derive(Clone, Copy)]
pub struct PublicMapping<'a> {
    pub hostname: &'a str,
    pub public_port: u16,
    pub foreground: bool,
    pub exact_https: bool,
    pub funnel_public: bool,
    pub handlers: &'a [Handler<'a>],
}

#[derive(Clone, Copy)]
pub enum Serve<'a> {
    UnknownOrUnsupported,
    Known {
        /// The adapter inspects typed address/TCP/Web/foreground entries and
        /// does not silently discard unknown or conflicting maps. Represent
        /// unknown shapes using the other enum branch instead.
        entries: &'a [PublicMapping<'a>],
        unrelated_claims_selected_local_port: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouteConflict {
    OtherHostOrDuplicate,
    ForegroundShared443,
    Private,
    Incompatible,
    LocalPortReserved,
    Namespace,
    PartialNamespace,
    AmbiguousMount,
    RootFallback,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TailscaleStatus {
    WrongProvider,
    InvalidLocalPort,
    Missing,
    Offline,
    Unknown,
    WrongHost,
    LegacyLocalOnly,
    FunnelDisabled,
    PortBusy,
    Conflict(RouteConflict),
    NeedsExplicitReservation { mapped: bool },
    NeedsVerification { mapped: bool, foreground: bool },
}

/// Parses only the pre-declared loopback HTTP target subset from pinned
/// Serve evidence; this is not a general URL parser or fetch target builder.
fn loopback_proxy(proxy: &str) -> Option<(u16, &str, bool)> {
    let (rest, ipv4) = if let Some(rest) = proxy.strip_prefix("http://127.0.0.1:") {
        (rest, true)
    } else {
        (
            proxy
                .strip_prefix("http://localhost:")
                .or_else(|| proxy.strip_prefix("http://[::1]:"))?,
            false,
        )
    };
    let (digits, path) = match rest.split_once('/') {
        Some((digits, _)) => (digits, &rest[digits.len()..]),
        None => (rest, ""),
    };
    if digits.starts_with('0')
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || path.contains(['?', '#', '\\'])
    {
        return None;
    }
    Some((digits.parse().ok()?, path, ipv4))
}

fn clean_mount(mount: &str) -> Option<&str> {
    let rest = mount.strip_prefix('/')?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if !rest.split('/').all(|part| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-'))
    }) {
        return None;
    }
    Some(&mount[..rest.len() + 1])
}

fn matches_shared_namespace(path: &str, mount: &str) -> bool {
    path == mount
        || path.strip_prefix(mount).is_some_and(|r| r.starts_with('/'))
        || mount.strip_prefix(path).is_some_and(|r| r.starts_with('/'))
}

fn shared_map(entry: &PublicMapping<'_>, local: u16) -> Result<(bool, bool), TailscaleStatus> {
    let conflict = |why| Err(TailscaleStatus::Conflict(why));
    let base = format!("http://127.0.0.1:{local}");
    let mut matches = 0_u8;
    let mut needs_reservation = false;
    if entry.handlers.is_empty() {
        return Err(TailscaleStatus::Unknown);
    }
    for handler in entry.handlers {
        if let Some(index) = SHARED_MOUNTS.iter().position(|m| *m == handler.mount) {
            let expected = format!("{base}{}", SHARED_TARGETS[index]);
            let bit = 1_u8 << index;
            if matches & bit != 0 || handler.proxy != expected {
                return conflict(RouteConflict::Namespace);
            }
            matches |= bit;
        } else {
            let Some((port, path, ipv4)) = loopback_proxy(handler.proxy) else {
                return Err(TailscaleStatus::Unknown);
            };
            if port == local {
                return conflict(RouteConflict::LocalPortReserved);
            }
            if handler.mount == "/" {
                if !matches!(path, "/_hub" | "/_hub/") {
                    if !ipv4 || !matches!(path, "" | "/") || needs_reservation {
                        return conflict(RouteConflict::RootFallback);
                    }
                    needs_reservation = true;
                }
                continue;
            }
            let Some(path) = clean_mount(handler.mount) else {
                return conflict(RouteConflict::AmbiguousMount);
            };
            if SHARED_MOUNTS
                .iter()
                .any(|m| matches_shared_namespace(path, m))
            {
                return conflict(RouteConflict::Namespace);
            }
        }
    }
    match matches {
        0 => Ok((false, needs_reservation)),
        7 => Ok((true, needs_reservation)),
        _ => conflict(RouteConflict::PartialNamespace),
    }
}

#[must_use]
pub fn classify_tailscale(
    issuer: &Issuer,
    local_port: u16,
    node: Node<'_>,
    serve: Serve<'_>,
    listener: LocalListener,
) -> TailscaleStatus {
    let (shared, port) = match issuer.kind {
        IssuerKind::Zrok2Reserved => return TailscaleStatus::WrongProvider,
        IssuerKind::TailscaleLegacyLocal443 => (false, 443),
        IssuerKind::TailscaleDedicated8443 => (false, 8443),
        IssuerKind::TailscaleDedicated10000 => (false, 10000),
        IssuerKind::TailscaleShared443 => (true, 443),
    };
    if local_port < 1024 {
        return TailscaleStatus::InvalidLocalPort;
    }
    let Node::Running {
        dns_name,
        shared_policy,
    } = node
    else {
        return match node {
            Node::Missing => TailscaleStatus::Missing,
            Node::Offline => TailscaleStatus::Offline,
            Node::Unknown => TailscaleStatus::Unknown,
            Node::Running { .. } => unreachable!("classified above"),
        };
    };
    let host = dns_name
        .strip_suffix('.')
        .unwrap_or(dns_name)
        .to_ascii_lowercase();
    if !tailscale_host(&host) {
        return TailscaleStatus::Unknown;
    }
    if host != issuer.host {
        return TailscaleStatus::WrongHost;
    }
    if issuer.kind == IssuerKind::TailscaleLegacyLocal443 {
        return TailscaleStatus::LegacyLocalOnly;
    }
    let Serve::Known {
        entries,
        unrelated_claims_selected_local_port,
    } = serve
    else {
        return TailscaleStatus::Unknown;
    };
    let conflict = TailscaleStatus::Conflict;
    if unrelated_claims_selected_local_port {
        return conflict(RouteConflict::LocalPortReserved);
    }
    let mut matching = entries.iter().filter(|e| e.public_port == port);
    let hit = matching.next();
    if matching.next().is_some() || hit.is_some_and(|e| e.hostname != issuer.host) {
        return conflict(RouteConflict::OtherHostOrDuplicate);
    }
    let (mapped, foreground, reservation) = if let Some(entry) = hit {
        if shared && entry.foreground {
            return conflict(RouteConflict::ForegroundShared443);
        }
        if !entry.exact_https {
            return conflict(RouteConflict::Incompatible);
        }
        if !entry.funnel_public {
            return conflict(RouteConflict::Private);
        }
        if shared {
            match shared_map(entry, local_port) {
                Ok((mapped, reserve)) => (mapped, false, reserve),
                Err(status) => return status,
            }
        } else {
            let base = format!("http://127.0.0.1:{local_port}");
            if !matches!(entry.handlers, [h] if h.mount == "/" && (h.proxy == base || h.proxy.strip_suffix('/') == Some(base.as_str())))
            {
                return conflict(RouteConflict::Incompatible);
            }
            (true, entry.foreground, false)
        }
    } else {
        (false, false, false)
    };
    if mapped && reservation && listener != LocalListener::OwnedCurrent {
        return conflict(RouteConflict::Namespace);
    }
    if shared {
        match shared_policy {
            SharedPolicy::Unavailable => return TailscaleStatus::Unknown,
            SharedPolicy::Disabled => return TailscaleStatus::FunnelDisabled,
            SharedPolicy::Allows443 => {}
        }
    }
    match listener {
        LocalListener::Unknown => TailscaleStatus::Unknown,
        LocalListener::NoOwnerPortBusy => TailscaleStatus::PortBusy,
        _ if reservation => TailscaleStatus::NeedsExplicitReservation { mapped },
        _ => TailscaleStatus::NeedsVerification { mapped, foreground },
    }
}

/// Opaque owner-defined immutable incarnation identifiers, not hashes of
/// bytes that an old profile or untrusted config can mint.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct ZrokRoute<'a> {
    pub canonical_issuer: &'a str,
    pub selected_root: &'a str,
    pub revision: u64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct ZrokScope {
    pub revision: u64,
    pub capabilities: u8,
}

#[derive(Clone, Copy)]
pub enum ZrokIntent<'a> {
    UnavailableOrLegacy,
    Stopped,
    Active {
        route: ZrokRoute<'a>,
        scope: ZrokScope,
    },
}

#[derive(Clone, Copy)]
pub enum PairObservation {
    Unknown,
    NotResumable,
    OwnerConfirmsExactRetainedPair,
}

#[derive(Clone, Copy)]
pub enum ProofObservation<'a> {
    None,
    Interstitial {
        route: ZrokRoute<'a>,
        scope: ZrokScope,
        listener_generation: u64,
    },
    /// Owner's volatile runtime evidence only. Serialized pairing/route/
    /// resume data cannot establish this observation. This model does not
    /// create or verify a route proof; the owner must independently do so.
    OwnerObserved {
        route: ZrokRoute<'a>,
        scope: ZrokScope,
        listener_generation: u64,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ZrokStatus {
    NotConfigured,
    InvalidRoute,
    Stopped,
    StaleIntent,
    NeedsVerification,
    NeedsManualReview,
    OwnerReportsVerifiedCurrent,
}

fn valid_scope(scope: ZrokScope) -> bool {
    (1..=7).contains(&scope.capabilities) && scope.capabilities & 3 != 0
}

fn valid_root(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && (name.as_bytes()[0].is_ascii_lowercase() || name.as_bytes()[0].is_ascii_digit())
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_')
        })
}

/// Saved zrok2 resume diagnostics, not first-pairing flow, authorization or
/// a launch decision. Even the strongest status merely reflects current
/// explicit owner evidence supplied separately; no result routes MCP traffic.
#[must_use]
pub fn classify_zrok_resume(
    saved: Option<ZrokRoute<'_>>,
    intent: ZrokIntent<'_>,
    live_scope: ZrokScope,
    pair: PairObservation,
    owner_generation: Option<u64>,
    proof: ProofObservation<'_>,
) -> ZrokStatus {
    if matches!(intent, ZrokIntent::Stopped) {
        return ZrokStatus::Stopped;
    }
    let Some(saved) = saved else {
        return ZrokStatus::NotConfigured;
    };
    if !valid_root(saved.selected_root)
        || !matches!(classify_issuer(saved.canonical_issuer), Some(i) if i.kind == IssuerKind::Zrok2Reserved)
    {
        return ZrokStatus::InvalidRoute;
    }
    let ZrokIntent::Active { route, scope } = intent else {
        return ZrokStatus::NeedsVerification;
    };
    if saved != route
        || !valid_scope(scope)
        || !valid_scope(live_scope)
        || scope.revision != live_scope.revision
        || live_scope.capabilities & !scope.capabilities != 0
    {
        return ZrokStatus::StaleIntent;
    }
    if let ProofObservation::Interstitial {
        route,
        scope,
        listener_generation,
    } = proof
    {
        return if route == saved
            && scope == live_scope
            && owner_generation == Some(listener_generation)
        {
            ZrokStatus::NeedsManualReview
        } else {
            ZrokStatus::NeedsVerification
        };
    }
    if !matches!(pair, PairObservation::OwnerConfirmsExactRetainedPair) {
        return ZrokStatus::NeedsVerification;
    }
    match proof {
        ProofObservation::OwnerObserved {
            route,
            scope,
            listener_generation,
        } if route == saved
            && scope == live_scope
            && owner_generation == Some(listener_generation) =>
        {
            ZrokStatus::OwnerReportsVerifiedCurrent
        }
        _ => ZrokStatus::NeedsVerification,
    }
}
