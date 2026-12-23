//! Canonical issuer grammar shared by the Tailscale and zrok2 adapters.
//!
//! This recognizes the pinned v4.1.7 issuer conventions; it never normalizes
//! an input into approval, follows redirects, resolves DNS, or treats a URL
//! as executable. The maintained URL parser handles canonical host/IDNA rules;
//! exact original-string comparison rejects aliases and parser rewrites.

use std::fmt;

use url::Url;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IssuerKind {
    TailscaleLegacyLocal443,
    TailscaleDedicated8443,
    TailscaleDedicated10000,
    TailscaleShared443,
    Zrok2Reserved,
}

pub const SHARED_MOUNTS: [&str; 3] = [
    "/comgu",
    "/.well-known/oauth-protected-resource/comgu/mcp",
    "/.well-known/oauth-authorization-server/comgu",
];
pub const ZROK_LOOPBACK_PORT: u16 = 43_829;

pub struct Issuer {
    host: String,
    kind: IssuerKind,
}

impl fmt::Debug for Issuer {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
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

    pub(crate) fn host(&self) -> &str {
        &self.host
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

/// Recognizes the pinned canonical issuer grammar. A successful classification
/// is a diagnostic only: it does not prove ownership, reachability or consent.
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

/// v4 selected-root grammar (`^[a-z0-9][a-z0-9._-]*$`, at most 32 bytes).
pub(crate) fn valid_root(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && (name.as_bytes()[0].is_ascii_lowercase() || name.as_bytes()[0].is_ascii_digit())
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_')
        })
}
