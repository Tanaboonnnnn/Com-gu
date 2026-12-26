//! Owner-approved anonymous data-plane check against the stock node's own
//! Tailscale addresses. No caller-supplied IP, port outside Funnel's fixed
//! public ports, DNS, environment proxy, redirect, auth header or TLS override.
//! This proves the exact local node/origin and challenge, NOT ingress from
//! an external Google account. The caller must separately verify AllowFunnel.
use crate::{IssuerKind, LocalApiClient, LocalApiEndpoint, Node, classify_issuer, zrok_hosted};
use std::{
    fmt,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};
use ureq::{
    config::Config,
    http::Uri,
    unversioned::{
        resolver::{ResolvedSocketAddrs, Resolver},
        transport::{Connector, NextTimeout, RustlsConnector, TcpConnector},
    },
};

struct NodeResolver {
    host: String,
    port: u16,
    addrs: Vec<SocketAddr>,
}
impl fmt::Debug for NodeResolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TailscaleNodeResolver(<private>)")
    }
}
impl Resolver for NodeResolver {
    fn resolve(
        &self,
        uri: &Uri,
        _: &Config,
        _: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        if uri.scheme_str() != Some("https")
            || uri.host() != Some(self.host.as_str())
            || uri.port_u16().unwrap_or(443) != self.port
            || self.addrs.is_empty()
        {
            return Err(ureq::Error::HostNotFound);
        }
        let mut out = self.empty();
        for addr in &self.addrs {
            out.try_push(*addr).map_err(|_| ureq::Error::HostNotFound)?;
        }
        Ok(out)
    }
}
fn node_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => u32::from(v) >> 22 == u32::from_be_bytes([100, 64, 0, 0]) >> 22,
        IpAddr::V6(v) => v.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VerificationRefused;

#[cfg(any(unix, windows))]
pub fn verify_owner_challenge(
    issuer: &str,
    nonce: &str,
    expected: &str,
    current: impl Fn() -> bool,
) -> Result<(), VerificationRefused> {
    let good = |v: &str| {
        (32..=64).contains(&v.len())
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    if !good(nonce) || !good(expected) || !current() {
        return Err(VerificationRefused);
    }
    let parsed = classify_issuer(issuer).ok_or(VerificationRefused)?;
    let port = match parsed.kind() {
        IssuerKind::TailscaleShared443 => 443,
        IssuerKind::TailscaleDedicated8443 => 8443,
        IssuerKind::TailscaleDedicated10000 => 10000,
        _ => return Err(VerificationRefused),
    };
    let status = LocalApiClient::new(LocalApiEndpoint::production_default())
        .status()
        .map_err(|_| VerificationRefused)?;
    if !matches!(status.node_for_owner_preflight(), Node::Running{dns_name,..} if dns_name.trim_end_matches('.').eq_ignore_ascii_case(parsed.host()))
        || status.funnel_policy(port) != crate::SharedPolicy::Allows443
    {
        return Err(VerificationRefused);
    }
    let mut addrs = Vec::new();
    for raw in status.tailscale_ips() {
        let ip: IpAddr = raw.parse().map_err(|_| VerificationRefused)?;
        if !node_ip(ip) || addrs.len() >= 16 {
            return Err(VerificationRefused);
        }
        addrs.push(SocketAddr::new(ip, port));
    }
    if addrs.is_empty() || !current() {
        return Err(VerificationRefused);
    }
    let timeout = Duration::from_secs(5);
    let deadline = Instant::now() + timeout;
    let agent = ureq::Agent::with_parts(
        zrok_hosted::proof_config(timeout),
        ().chain(TcpConnector::default())
            .chain(RustlsConnector::default()),
        NodeResolver {
            host: parsed.host().into(),
            port,
            addrs,
        },
    );
    let url = format!("{issuer}/.well-known/comgu-owner/{nonce}");
    let mut response = agent
        .get(&url)
        .header("Accept", "text/plain")
        .header("Accept-Encoding", "identity")
        .header("Cache-Control", "no-store")
        .header("Connection", "close")
        .call()
        .map_err(|_| VerificationRefused)?;
    let code = response.status().as_u16();
    let headers = response.headers().clone();
    zrok_hosted::read_proof(
        code,
        &headers,
        response.body_mut().as_reader(),
        expected,
        deadline,
        &current,
    )
    .map_err(|_| VerificationRefused)
}
