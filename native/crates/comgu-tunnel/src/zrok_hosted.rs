//! Hosted zrok2 Reserved Name proof, ported from v4.1.7's
//! src/main/gemini-zrok-proof.ts. This is NOT the mock reservation/share API.
//! The owner configures the zrok share separately. Only the OAuth ingress
//! owner may initiate this anonymous challenge after explicit local consent.

use std::fmt;
use std::io::Read;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use ureq::config::Config;
use ureq::http::{HeaderMap, Uri};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::unversioned::resolver::{ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{Connector, NextTimeout, RustlsConnector, TcpConnector};

use crate::{IssuerKind, ZrokProof, classify_issuer};

const DEADLINE: Duration = Duration::from_secs(5);
const DNS_CANCEL_POLL: Duration = Duration::from_millis(50);
const BODY_LIMIT: usize = 4096;
const HEADER_LIMIT: usize = 32 * 1024;

// The OS resolver cannot always cancel getaddrinfo. Permit only one outstanding
// lookup in this process; a timed-out DNS worker keeps the slot until it exits.
static DNS_ACTIVE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostedZrokProofError {
    Invalid,
    Unreachable,
    Tls,
    Access,
    Interstitial,
    WrongTarget,
    Cancelled,
}

fn v4_in_subnet(address: u32, network: u32, bits: u32) -> bool {
    address >> (32 - bits) == network >> (32 - bits)
}

fn v6_in_subnet(address: u128, network: u128, bits: u32) -> bool {
    address >> (128 - bits) == network >> (128 - bits)
}

// Match the v4 DNS policy: reject any address family/scope or special-use
// result outside its explicitly public ranges. Never truncate DNS results
// before this check or allow a second lookup after validation.
fn public_address(addr: SocketAddr) -> bool {
    if addr.port() != 443 {
        return false;
    }
    match addr.ip() {
        IpAddr::V4(ip) => {
            let value = u32::from(ip);
            let denied = [
                ([0, 0, 0, 0], 8),
                ([10, 0, 0, 0], 8),
                ([100, 64, 0, 0], 10),
                ([127, 0, 0, 0], 8),
                ([169, 254, 0, 0], 16),
                ([172, 16, 0, 0], 12),
                ([192, 0, 0, 0], 24),
                ([192, 0, 2, 0], 24),
                ([192, 88, 99, 0], 24),
                ([192, 168, 0, 0], 16),
                ([198, 18, 0, 0], 15),
                ([198, 51, 100, 0], 24),
                ([203, 0, 113, 0], 24),
                ([224, 0, 0, 0], 4),
                ([240, 0, 0, 0], 4),
            ];
            !denied
                .iter()
                .any(|(net, bits)| v4_in_subnet(value, u32::from_be_bytes(*net), *bits))
        }
        IpAddr::V6(ip) => {
            if !matches!(addr, SocketAddr::V6(v6) if v6.scope_id() == 0 && v6.flowinfo() == 0) {
                return false;
            }
            let value = u128::from(ip);
            v6_in_subnet(value, 0x2000_u128 << 112, 3)
                && ![
                    (0x2001_u128 << 112, 23),
                    (0x2001_0db8_u128 << 96, 32),
                    (0x2002_u128 << 112, 16),
                    (0x3fff_u128 << 112, 20),
                ]
                .iter()
                .any(|(net, bits)| v6_in_subnet(value, *net, *bits))
        }
    }
}

fn select_public_addresses(
    addrs: impl IntoIterator<Item = SocketAddr>,
) -> Option<ResolvedSocketAddrs> {
    let mut retained = ResolvedSocketAddrs::from_fn(|_| SocketAddr::from(([0, 0, 0, 0], 0)));
    for addr in addrs {
        // Inspect EVERY DNS result, even duplicates and those beyond the
        // pinned connector's fixed capacity. A late private/malformed answer
        // invalidates the entire lookup, not just the candidate subset.
        if !public_address(addr) {
            return None;
        }
        if !retained.contains(&addr) {
            // ureq's pinned resolver array holds at most sixteen addresses.
            // Keep unique candidates in DNS order; never truncate validation.
            let _ = retained.try_push(addr);
        }
    }
    (!retained.is_empty()).then_some(retained)
}

fn remaining(deadline: Instant) -> Result<Duration, HostedZrokProofError> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .ok_or(HostedZrokProofError::Unreachable)
}

fn current(still_current: &impl Fn() -> bool) -> Result<(), HostedZrokProofError> {
    if still_current() {
        Ok(())
    } else {
        Err(HostedZrokProofError::Cancelled)
    }
}

struct DnsSlot;
impl Drop for DnsSlot {
    fn drop(&mut self) {
        DNS_ACTIVE.store(false, Ordering::Release);
    }
}

fn resolve_public(
    hostname: &str,
    deadline: Instant,
    still_current: &impl Fn() -> bool,
) -> Result<ResolvedSocketAddrs, HostedZrokProofError> {
    current(still_current)?;
    remaining(deadline)?;
    if DNS_ACTIVE
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err(HostedZrokProofError::Unreachable);
    }
    let slot = DnsSlot;
    let hostname = hostname.to_owned();
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("comgu-zrok-dns".to_owned())
        .spawn(move || {
            let _slot = slot;
            let addresses = (hostname.as_str(), 443)
                .to_socket_addrs()
                .ok()
                .and_then(select_public_addresses);
            let _ = sender.send(addresses);
        })
        .map_err(|_| HostedZrokProofError::Unreachable)?;
    loop {
        current(still_current)?;
        match receiver.recv_timeout(remaining(deadline)?.min(DNS_CANCEL_POLL)) {
            Ok(Some(addresses)) => return Ok(addresses),
            Ok(None) | Err(RecvTimeoutError::Disconnected) => {
                return Err(HostedZrokProofError::Unreachable);
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

struct PinnedResolver {
    hostname: String,
    addresses: ResolvedSocketAddrs,
}
impl fmt::Debug for PinnedResolver {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("PinnedResolver").finish_non_exhaustive()
    }
}
impl Resolver for PinnedResolver {
    fn resolve(
        &self,
        uri: &Uri,
        _: &Config,
        _: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        if uri.scheme_str() != Some("https")
            || uri.host() != Some(self.hostname.as_str())
            || !matches!(uri.port_u16(), None | Some(443))
            || self.addresses.is_empty()
            || !self.addresses.iter().copied().all(public_address)
        {
            return Err(ureq::Error::HostNotFound);
        }
        let mut resolved = self.empty();
        for addr in &self.addresses {
            // Same bounded type as the validated source. No DNS lookup,
            // hostname rewriting, or retry against an unvalidated address.
            resolved
                .try_push(*addr)
                .map_err(|_| ureq::Error::HostNotFound)?;
        }
        Ok(resolved)
    }
}

#[allow(deprecated)] // Same pinned ring TLS provider as the native updater.
pub(crate) fn proof_config(time_left: Duration) -> Config {
    // No environment proxy, cookies, auth credentials, decompression, redirects
    // or global TLS override. Use the pinned Rustls provider and WebPKI roots
    // already present in the workspace updater. The URI retains its DNS host
    // for SNI, certificate verification and Host; the resolver only selects IP.
    ureq::Agent::config_builder()
        .https_only(true)
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .max_idle_connections(0)
        .max_response_header_size(HEADER_LIMIT)
        .timeout_global(Some(time_left))
        .user_agent("ComGu/5 (public-link verifier)")
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::Rustls)
                .root_certs(RootCerts::WebPki)
                .use_sni(true)
                .disable_verification(false)
                .unversioned_rustls_crypto_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .build(),
        )
        .build()
}

fn proof_status(status: u16) -> Result<(), HostedZrokProofError> {
    match status {
        200 => Ok(()),
        // An offline upstream is not proof of the wrong target. The owner
        // may retry only with a new exact challenge, never accept this reply.
        408 | 500 | 502 | 503 | 504 => Err(HostedZrokProofError::Unreachable),
        401 | 403 | 407 | 300..=399 => Err(HostedZrokProofError::Access),
        _ => Err(HostedZrokProofError::WrongTarget),
    }
}

fn interstitial(prefix: &[u8]) -> bool {
    // Match the v4 warning tag, bounded to one meta tag and case-insensitive.
    let lower = prefix.to_ascii_lowercase();
    lower.windows(5).enumerate().any(|(position, marker)| {
        if marker != b"<meta" {
            return false;
        }
        let rest = &lower[position + 5..];
        if rest
            .first()
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            return false;
        }
        let end = rest
            .iter()
            .position(|&b| b == b'>')
            .unwrap_or(rest.len())
            .min(180 + 27);
        let tag = &rest[..end];
        [
            b"content=\"zrok interstitial\"".as_slice(),
            b"content='zrok interstitial'".as_slice(),
        ]
        .iter()
        .any(|needle| {
            tag.windows(needle.len())
                .enumerate()
                .any(|(offset, window)| {
                    offset <= 180
                        && window == *needle
                        && (offset == 0
                            || !(tag[offset - 1].is_ascii_alphanumeric()
                                || tag[offset - 1] == b'_'))
                })
        })
    })
}

fn proof_headers(headers: &HeaderMap) -> bool {
    if headers.contains_key("content-encoding") {
        return false;
    }
    let all = headers.get_all("content-type");
    let mut values = all.iter();
    let Some(value) = values.next().and_then(|v| v.to_str().ok()) else {
        return false;
    };
    if values.next().is_some() {
        return false;
    }
    let mime = value
        .split_once(';')
        .map_or(value, |(mime, _)| mime.trim_end());
    mime.eq_ignore_ascii_case("text/plain")
}

pub(crate) fn read_proof(
    status: u16,
    headers: &HeaderMap,
    mut reader: impl Read,
    expected: &str,
    deadline: Instant,
    still_current: &impl Fn() -> bool,
) -> Result<(), HostedZrokProofError> {
    proof_status(status)?;
    let mut body = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        current(still_current)?;
        remaining(deadline)?;
        let read = reader
            .read(&mut chunk)
            .map_err(|_| HostedZrokProofError::Unreachable)?;
        if read == 0 {
            break;
        }
        let available = BODY_LIMIT - body.len();
        body.extend_from_slice(&chunk[..read.min(available)]);
        if interstitial(&body) {
            return Err(HostedZrokProofError::Interstitial);
        }
        if read > available {
            return Err(HostedZrokProofError::WrongTarget);
        }
    }
    current(still_current)?;
    remaining(deadline)?;
    if !proof_headers(headers) || body != expected.as_bytes() {
        return Err(HostedZrokProofError::WrongTarget);
    }
    Ok(())
}

fn map_error(error: ureq::Error) -> HostedZrokProofError {
    match error {
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) | ureq::Error::TlsRequired => {
            HostedZrokProofError::Tls
        }
        // rustls complete_io wraps certificate/handshake errors in io::Error.
        ureq::Error::Io(ref source)
            if source
                .get_ref()
                .and_then(|e| e.downcast_ref::<rustls::Error>())
                .is_some() =>
        {
            HostedZrokProofError::Tls
        }
        ureq::Error::TooManyRedirects => HostedZrokProofError::Access,
        _ => HostedZrokProofError::Unreachable,
    }
}

/// One anonymous HTTPS proof for an existing Reserved Name. Call only after
/// local owner authorization for this exact issuer, with a monotonic current
/// check binding the listener/route/grant generation. This never opens the
/// ingress itself: the route owner must independently observe the exact
/// challenge being served and recheck the same live authority before grant.
/// A canceled or timed-out DNS worker cannot trigger a later HTTP request.
pub fn verify_zrok_proof_hosted(
    proof: &ZrokProof,
    still_current: impl Fn() -> bool,
) -> Result<(), HostedZrokProofError> {
    let issuer = classify_issuer(proof.issuer())
        .filter(|i| i.kind() == IssuerKind::Zrok2Reserved)
        .ok_or(HostedZrokProofError::Invalid)?;
    let deadline = Instant::now() + DEADLINE;
    let addresses = resolve_public(issuer.host(), deadline, &still_current)?;
    current(&still_current)?;
    let config = proof_config(remaining(deadline)?);
    // The chain intentionally has no proxy connectors, even if HTTP(S)_PROXY,
    // ALL_PROXY or platform proxy configuration is present. The reviewed
    // pinned ureq TcpConnector tries address-specific TCP failures across
    // this immutable ordered address set within its ONE global timeout.
    // Only the chosen TCP socket reaches TLS and the single HTTPS GET;
    // certificate/HTTP/proof failures are not retried on another address.
    let direct_tls = ().chain(TcpConnector::default()).chain(RustlsConnector::default());
    let agent = ureq::Agent::with_parts(
        config,
        direct_tls,
        PinnedResolver {
            hostname: issuer.host().to_owned(),
            addresses,
        },
    );
    let url = format!("{}{}", proof.issuer(), proof.path());
    current(&still_current)?;
    remaining(deadline)?;
    let mut response = agent
        .get(&url)
        .header("Host", issuer.host())
        .header("Accept", "text/plain")
        .header("Accept-Encoding", "identity")
        .header("Cache-Control", "no-store")
        .header("Connection", "close")
        .call()
        .map_err(map_error)?;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    read_proof(
        status,
        &headers,
        response.body_mut().as_reader(),
        proof.response(),
        deadline,
        &still_current,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn addr(ip: &str) -> SocketAddr {
        SocketAddr::new(ip.parse().unwrap(), 443)
    }
    fn headers(content_type: &str) -> HeaderMap {
        let mut map = HeaderMap::new();
        map.insert("content-type", content_type.parse().unwrap());
        map
    }

    #[test]
    fn all_dns_answers_are_checked_not_only_first_or_first_sixteen() {
        let public = addr("8.8.8.8");
        let v6 = addr("2606:4700:4700::1111");
        let selected = select_public_addresses([v6, public, v6]).unwrap();
        assert_eq!(&selected[..], &[v6, public]);
        assert!(select_public_addresses([]).is_none());
        // Sixteen unique public answers fill the bounded connector array.
        // A seventeenth is not retained but must still be validated.
        let mut many: Vec<_> = (1..=17)
            .map(|last| addr(&format!("8.8.8.{last}")))
            .collect();
        let bounded = select_public_addresses(many.iter().copied()).unwrap();
        assert_eq!(&bounded[..], &many[..16]);
        many.push(addr("127.0.0.1"));
        assert!(select_public_addresses(many).is_none());
        for denied in [
            "0.1.2.3",
            "10.0.0.1",
            "100.127.255.255",
            "127.0.0.1",
            "169.254.0.1",
            "172.31.255.255",
            "192.0.0.1",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.0.1",
            "198.19.255.255",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:8.8.8.8",
            "fc00::1",
            "fe80::1",
            "2001:db8::1",
            "2001::1",
            "2002::1",
            "3fff:0::1",
        ] {
            assert!(!public_address(addr(denied)), "denied IP fixture {denied}");
        }
        assert!(!public_address("8.8.8.8:80".parse().unwrap()));
        assert!(!public_address("[2606:4700::1%2]:443".parse().unwrap()));
        assert!(public_address(addr("3ffe::1")));
    }

    #[test]
    fn resolver_is_pinned_and_tls_configuration_cannot_redirect_or_proxy() {
        let config = proof_config(DEADLINE);
        assert!(config.https_only());
        assert_eq!(config.max_redirects(), 0);
        assert!(config.proxy().is_none());
        assert_eq!(config.max_idle_connections(), 0);
        assert!(config.tls_config().use_sni());
        assert!(!config.tls_config().disable_verification());
        assert!(matches!(
            config.tls_config().root_certs(),
            RootCerts::WebPki
        ));
        let addresses = [addr("2606:4700:4700::1111"), addr("8.8.8.8")];
        let resolver = PinnedResolver {
            hostname: "owner.shares.zrok.io".into(),
            addresses: select_public_addresses(addresses).unwrap(),
        };
        let resolve =
            |url: &str| resolver.resolve(&url.parse().unwrap(), &config, NextTimeout::default());
        assert_eq!(
            &resolve("https://owner.shares.zrok.io/path").unwrap()[..],
            &addresses
        );
        // Repeated resolver calls on this agent cannot re-resolve or change
        // the ordered set. Another proof gets its own immutable candidate set.
        assert_eq!(
            &resolve("https://owner.shares.zrok.io/another-path").unwrap()[..],
            &addresses
        );
        let mut corrupt = resolver.empty();
        corrupt.push(addresses[0]);
        corrupt.push(addr("127.0.0.1"));
        let invalid = PinnedResolver {
            hostname: resolver.hostname.clone(),
            addresses: corrupt,
        };
        assert!(
            invalid
                .resolve(
                    &"https://owner.shares.zrok.io/path".parse().unwrap(),
                    &config,
                    NextTimeout::default()
                )
                .is_err()
        );
        for url in [
            "http://owner.shares.zrok.io/path",
            "https://other.shares.zrok.io/path",
            "https://owner.shares.zrok.io:8443/path",
            "https://8.8.8.8/path",
        ] {
            assert!(resolve(url).is_err());
        }
        assert!(!format!("{resolver:?}").contains("owner.shares"));
    }

    #[test]
    fn pinned_ureq_tcp_connector_falls_back_before_http_without_a_second_lookup() {
        // Production refuses loopback answers (tested above). This separate
        // resolver exists ONLY in the unit test to exercise the exact pinned
        // ureq TCP connector locally without contacting any hosted service.
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::AtomicUsize;

        #[derive(Debug)]
        struct FixtureResolver {
            first: SocketAddr,
            second: SocketAddr,
            calls: Arc<AtomicUsize>,
        }
        impl Resolver for FixtureResolver {
            fn resolve(
                &self,
                uri: &Uri,
                _: &Config,
                _: NextTimeout,
            ) -> Result<ResolvedSocketAddrs, ureq::Error> {
                if uri.host() != Some("fixture.invalid") || uri.scheme_str() != Some("http") {
                    return Err(ureq::Error::HostNotFound);
                }
                self.calls.fetch_add(1, Ordering::Relaxed);
                let mut resolved = self.empty();
                resolved.push(self.first);
                resolved.push(self.second);
                Ok(resolved)
            }
        }

        for _ in 0..2 {
            // Hold both distinct ephemeral ports until the failed first
            // endpoint has been selected, then close only that listener.
            let refused = TcpListener::bind("127.0.0.1:0").unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let first = refused.local_addr().unwrap();
            let second = listener.local_addr().unwrap();
            drop(refused);
            listener.set_nonblocking(true).unwrap();
            let server = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(3);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(
                                Instant::now() < deadline,
                                "fallback server never received request"
                            );
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("fixture listener failed: {error}"),
                    }
                };
                // Winsock accept inherits the listener's nonblocking mode
                // (unlike Linux). Setting SO_RCVTIMEO/SO_SNDTIMEO alone
                // does not enable blocking I/O: the first read may fail
                // immediately with WSAEWOULDBLOCK (10035). Normalize only
                // the accepted fixture socket, keeping accept nonblocking.
                stream.set_nonblocking(false).unwrap();
                let io_budget = || remaining(deadline).unwrap().min(Duration::from_secs(1));
                let mut request = Vec::new();
                let mut chunk = [0_u8; 512];
                while !request.ends_with(b"\r\n\r\n") {
                    // Every read stays inside the existing fixture deadline.
                    stream.set_read_timeout(Some(io_budget())).unwrap();
                    let n = stream.read(&mut chunk).unwrap();
                    assert!(n > 0 && request.len() + n < 4096);
                    request.extend_from_slice(&chunk[..n]);
                }
                assert!(request.starts_with(b"GET /proof HTTP/1.1\r\n"));
                stream.set_write_timeout(Some(io_budget())).unwrap();
                stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
            });
            let calls = Arc::new(AtomicUsize::new(0));
            let config = ureq::Agent::config_builder()
                .proxy(None)
                .max_redirects(0)
                .max_idle_connections(0)
                .timeout_global(Some(Duration::from_secs(2)))
                .build();
            let agent = ureq::Agent::with_parts(
                config,
                ().chain(TcpConnector::default()),
                FixtureResolver {
                    first,
                    second,
                    calls: Arc::clone(&calls),
                },
            );
            let started = Instant::now();
            let response = agent.get("http://fixture.invalid/proof").call();
            server.join().unwrap();
            assert_eq!(response.unwrap().body_mut().read_to_string().unwrap(), "ok");
            assert!(started.elapsed() < DEADLINE);
            assert_eq!(calls.load(Ordering::Relaxed), 1);
        }
    }

    #[test]
    fn proof_is_exact_anonymous_body_and_refuses_interstitial_redirect_encoding_or_duplicates() {
        let expected = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopq";
        let check = |status, headers: &HeaderMap, bytes: &[u8]| {
            read_proof(
                status,
                headers,
                Cursor::new(bytes),
                expected,
                Instant::now() + DEADLINE,
                &|| true,
            )
        };
        let valid = headers("text/plain; charset=us-ascii");
        assert_eq!(check(200, &valid, expected.as_bytes()), Ok(()));
        for code in [408, 500, 502, 503, 504] {
            assert_eq!(
                check(code, &valid, expected.as_bytes()),
                Err(HostedZrokProofError::Unreachable)
            );
        }
        for code in [301, 302, 307, 308, 401, 403, 407] {
            assert_eq!(
                check(code, &valid, expected.as_bytes()),
                Err(HostedZrokProofError::Access)
            );
        }
        assert_eq!(
            check(404, &valid, expected.as_bytes()),
            Err(HostedZrokProofError::WrongTarget)
        );
        assert_eq!(
            check(200, &headers("text/plainx"), expected.as_bytes()),
            Err(HostedZrokProofError::WrongTarget)
        );
        let mut encoded = valid.clone();
        encoded.insert("content-encoding", "identity".parse().unwrap());
        assert_eq!(
            check(200, &encoded, expected.as_bytes()),
            Err(HostedZrokProofError::WrongTarget)
        );
        let mut duplicate = valid.clone();
        duplicate.append("content-type", "text/plain".parse().unwrap());
        assert_eq!(
            check(200, &duplicate, expected.as_bytes()),
            Err(HostedZrokProofError::WrongTarget)
        );
        assert_eq!(
            check(200, &valid, &[b'a'; BODY_LIMIT + 1]),
            Err(HostedZrokProofError::WrongTarget)
        );
        assert_eq!(
            check(200, &valid, format!("{expected}\n").as_bytes()),
            Err(HostedZrokProofError::WrongTarget)
        );
        let mut warning = vec![b' '; 1010];
        warning.extend_from_slice(b"<META name='x' content='ZROK INTERSTITIAL'>");
        warning.extend_from_slice(&[b' '; BODY_LIMIT]);
        assert_eq!(
            check(200, &headers("text/html"), &warning),
            Err(HostedZrokProofError::Interstitial)
        );
    }

    #[test]
    fn tls_refusals_are_not_reported_as_provider_success_or_access() {
        let error = ureq::Error::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            rustls::Error::General("synthetic TLS refusal".into()),
        ));
        assert_eq!(map_error(error), HostedZrokProofError::Tls);
    }

    #[test]
    fn cancelled_or_expired_proof_does_not_accept_bytes_or_start_dns() {
        let proof = ZrokProof::new(
            "https://owner.shares.zrok.io",
            "/.well-known/comgu-route-check/abcdefghijklmnopqrstuvwxyz012345",
            "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopq",
        )
        .unwrap();
        assert_eq!(
            verify_zrok_proof_hosted(&proof, || false),
            Err(HostedZrokProofError::Cancelled)
        );
        assert_eq!(
            read_proof(
                200,
                &headers("text/plain"),
                Cursor::new(proof.response().as_bytes()),
                proof.response(),
                Instant::now() - Duration::from_secs(1),
                &|| true
            ),
            Err(HostedZrokProofError::Unreachable)
        );
    }
}
