//! Trusted, in-process owner control; never exposed as an MCP command.
use crate::{
    Armed, GatewayConfig, GatewayStatus, HostedOwnerRecord, HostedOwnerRecords, McpProxy, PinStyle,
    RouteSpec, RunningGateway,
    crypto::{hex, opaque_token},
    http::{RequestHead, Response},
};
use std::{
    fmt,
    net::{Ipv4Addr, TcpListener},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum ManagedError {
    Invalid,
    Policy,
    Permission,
    RegrantRequired(RegrantTicket),
    Conflict,
    Revoked,
    Daemon,
    Ambiguous,
    Cleanup,
    Records,
    Listener,
    Proof,
    Pairing,
    AccountLimit,
    AccountInvalid,
}
impl fmt::Display for ManagedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if matches!(self, Self::AccountLimit) {
            return write!(
                f,
                "All {} Gemini account slots are in use. Revoke an account before adding another.",
                crate::MAX_ACCOUNTS
            );
        }
        f.write_str(match self {
            Self::Invalid=>"Choose a canonical Tailscale Funnel URL and approved folder.",
            Self::RegrantRequired(_)=>"The approved folders or rights changed. Confirm a new pairing for this same Tailscale address and primary workspace.",
            Self::Policy=>"This node has not enabled HTTPS/Funnel for that exact port.",
            Self::Permission=>"Tailscale denied permission to manage this node. ComGu did not enable operator rights.",
            Self::Conflict=>"The Tailscale port is in use or its configuration changed. No existing site is replaced and no alternate URL is selected.",
            Self::Revoked=>"The local owner approval is no longer current.",
            Self::Daemon=>"The stock Tailscale service or foreground protocol is unavailable.",
            Self::Ambiguous=>"Tailscale did not confirm the exact mapping; the session was closed without retrying.",
            Self::Cleanup=>"Tailscale has not confirmed this update or its removal. ComGu is holding the local port and blocking new publication. Retry setup to recheck; inspect Tailscale before restarting ComGu.",
            Self::Records=>"The private saved route could not be verified for this issuer, scope and root.",
            Self::Listener=>"The private loopback gateway could not open.",
            Self::Proof=>"The one-time TLS route proof did not match the held listener.",
            Self::Pairing=>"The gateway is not ready for a new local pairing.",
            Self::AccountLimit=>"All Gemini account slots are in use.",
            Self::AccountInvalid=>"The selected Gemini account is no longer paired."
        })
    }
}
impl std::error::Error for ManagedError {}

/// Opaque proof that the native dialog discussed these exact prior and
/// proposed records, not a renderer-controlled "yes" or permanent consent.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RegrantTicket([u8; 32]);
impl fmt::Debug for RegrantTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RegrantTicket(<private>)")
    }
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    schema: u8,
    issuer: String,
    root: String,
    grant: String,
}
fn ticket_for(
    prior: &[u8],
    desired: &[u8],
    paired: Option<&[u8]>,
    issuer: &str,
    root: &str,
    grant: &str,
) -> Result<RegrantTicket, ManagedError> {
    let old: Receipt = serde_json::from_slice(prior).map_err(|_| ManagedError::Records)?;
    if old.schema != 1
        || old.issuer != issuer
        || old.root != root
        || old.grant == grant
        || old.grant.len() != 64
        || !old
            .grant
            .bytes()
            .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
        || paired.is_some_and(|v| !crate::state::tailscale_regrant_source(v, issuer, &old.grant))
    {
        return Err(ManagedError::Records);
    }
    let mut binding = b"ComGu:managed-tailscale-regrant:v1".to_vec();
    for field in [Some(prior), Some(desired), paired] {
        match field {
            Some(data) => {
                binding.push(1);
                binding.extend(crate::crypto::sha256(data));
            }
            None => binding.push(0),
        }
    }
    Ok(RegrantTicket(crate::crypto::sha256(&binding)))
}
// On a regrant, the proving listener sees an empty candidate, never the
// previous OAuth state. Failed/cancelled proof cannot erase working tokens.
struct CandidateRecords {
    inner: Arc<dyn HostedOwnerRecords>,
    staging: AtomicBool,
    staged_blank: std::sync::Mutex<Option<Vec<u8>>>,
}
impl fmt::Debug for CandidateRecords {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TailscaleCandidateRecords(<private>)")
    }
}
impl HostedOwnerRecords for CandidateRecords {
    fn read(&self, r: HostedOwnerRecord) -> Result<Option<Vec<u8>>, crate::StateError> {
        if r == HostedOwnerRecord::Pairing && self.staging.load(Ordering::Acquire) {
            Ok(self
                .staged_blank
                .lock()
                .map_err(|_| crate::StateError::Io)?
                .clone())
        } else {
            self.inner.read(r)
        }
    }
    fn replace(&self, r: HostedOwnerRecord, data: &[u8]) -> Result<(), crate::StateError> {
        if !self.staging.load(Ordering::Acquire) {
            return self.inner.replace(r, data);
        }
        if r != HostedOwnerRecord::Pairing {
            return Err(crate::StateError::Io);
        }
        *self
            .staged_blank
            .lock()
            .map_err(|_| crate::StateError::Io)? = Some(data.to_owned());
        Ok(())
    }
    fn append_log(&self, line: &[u8]) -> Result<(), crate::StateError> {
        self.inner.append_log(line)
    }
}
impl CandidateRecords {
    fn commit_blank(&self, prior: Option<&[u8]>) -> Result<(), ManagedError> {
        let blank = self
            .staged_blank
            .lock()
            .map_err(|_| ManagedError::Records)?
            .take()
            .ok_or(ManagedError::Records)?;
        self.inner
            .replace_if(HostedOwnerRecord::Pairing, prior, &blank)
            .map_err(|_| ManagedError::Records)?;
        self.staging.store(false, Ordering::Release);
        Ok(())
    }
}
type Current = Arc<dyn Fn() -> bool + Send + Sync>;
const WAIT: u8 = 0;
const SERVED: u8 = 1;
const OPEN: u8 = 2;
const RETIRED: u8 = 3;

pub(crate) struct Gate {
    nonce: String,
    response: String,
    phase: AtomicU8,
    current: Current,
}
impl Gate {
    fn new(current: Current) -> Result<Self, ManagedError> {
        Ok(Self {
            nonce: opaque_token().map_err(|_| ManagedError::Proof)?,
            response: opaque_token().map_err(|_| ManagedError::Proof)?,
            phase: AtomicU8::new(WAIT),
            current,
        })
    }
    pub(crate) fn retire(&self) {
        self.phase.store(RETIRED, Ordering::Release)
    }
    fn owner(&self) -> bool {
        if self.phase.load(Ordering::Acquire) == RETIRED {
            return false;
        }
        if !(self.current)() {
            self.retire();
            return false;
        }
        self.phase.load(Ordering::Acquire) != RETIRED
    }
    pub(crate) fn active(&self) -> bool {
        self.phase.load(Ordering::Acquire) == OPEN
            && self.owner()
            && self.phase.load(Ordering::Acquire) == OPEN
    }
    pub(crate) fn intercept(&self, head: &RequestHead, has_body: bool) -> Option<Response> {
        if self.active() {
            return None;
        }
        let claim = head.method == "GET"
            && !has_body
            && head.target == format!("/.well-known/comgu-owner/{}", self.nonce)
            && ["authorization", "cookie", "origin", "transfer-encoding"]
                .iter()
                .all(|h| head.headers.count(h) == 0)
            && self.phase.load(Ordering::Acquire) == WAIT
            && self.owner()
            && self
                .phase
                .compare_exchange(WAIT, SERVED, Ordering::AcqRel, Ordering::Acquire)
                .is_ok();
        if claim && self.owner() {
            return Some(
                Response::text(200, self.response.clone())
                    .with_header("Cache-Control", "no-store")
                    .with_header("X-Content-Type-Options", "nosniff"),
            );
        }
        Some(Response::empty(404).with_header("Cache-Control", "no-store"))
    }
    fn activate(&self) -> Result<(), ManagedError> {
        if self.owner()
            && self
                .phase
                .compare_exchange(SERVED, OPEN, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            && self.active()
        {
            Ok(())
        } else {
            self.retire();
            Err(ManagedError::Proof)
        }
    }
}

#[cfg(any(unix, windows))]
pub struct ManagedTailscale {
    gate: Arc<Gate>,
    gateway: Option<RunningGateway>,
    session: Option<crate::tailscale_daemon::Session>,
    issuer: String,
}

#[cfg(any(unix, windows))]
impl ManagedTailscale {
    /// Synchronous owner operation: call from a bounded blocking worker after
    /// native confirmation of the exact issuer/root and public access. Never
    /// hold the UI/Core state mutex while calling external local services.
    pub fn open(
        config: GatewayConfig,
        proxy: Arc<dyn McpProxy>,
        records: Arc<dyn HostedOwnerRecords>,
        current: Current,
        selected_root: &str,
    ) -> Result<Self, ManagedError> {
        Self::open_inner(config, proxy, records, current, selected_root, None)
    }
    /// Only after a **second native owner confirmation** for this same issuer
    /// and primary root, naming the new exact folder set/rights and that old
    /// OAuth credentials will be invalidated. Never take the ticket from IPC.
    pub fn open_regrant(
        config: GatewayConfig,
        proxy: Arc<dyn McpProxy>,
        records: Arc<dyn HostedOwnerRecords>,
        current: Current,
        selected_root: &str,
        ticket: RegrantTicket,
    ) -> Result<Self, ManagedError> {
        Self::open_inner(config, proxy, records, current, selected_root, Some(ticket))
    }
    fn open_inner(
        config: GatewayConfig,
        proxy: Arc<dyn McpProxy>,
        records: Arc<dyn HostedOwnerRecords>,
        current: Current,
        selected_root: &str,
        ticket: Option<RegrantTicket>,
    ) -> Result<Self, ManagedError> {
        use crate::tailscale_daemon::Session;
        let RouteSpec::Tailscale { issuer } = &config.route else {
            return Err(ManagedError::Invalid);
        };
        let issuer = issuer.clone();
        if config.port != 0
            || !matches!(config.pin_style, PinStyle::Grouped)
            || !crate::valid_selected_root(selected_root)
            || !matches!(
                comgu_tunnel::classify_issuer(&issuer).map(|i| i.kind()),
                Some(
                    comgu_tunnel::IssuerKind::TailscaleShared443
                        | comgu_tunnel::IssuerKind::TailscaleDedicated8443
                        | comgu_tunnel::IssuerKind::TailscaleDedicated10000
                )
            )
        {
            return Err(ManagedError::Invalid);
        }
        let grant = proxy.pairing_grant();
        if !current() || !grant.is_current() {
            return Err(ManagedError::Revoked);
        }
        let owner=serde_json::to_vec(&serde_json::json!({"schema":1,"issuer":&issuer,"root":selected_root,"grant":hex(&grant.digest())})).map_err(|_|ManagedError::Records)?;
        let previous = records
            .read(HostedOwnerRecord::Route)
            .map_err(|_| ManagedError::Records)?;
        let fresh = previous.is_none();
        let regrant = previous.as_ref().is_some_and(|v| v != &owner);
        let mut old_pair = None;
        match previous.as_deref() {
            Some(v) if v != owner.as_slice() => {
                old_pair = records
                    .read(HostedOwnerRecord::Pairing)
                    .map_err(|_| ManagedError::Records)?;
                let expected = ticket_for(
                    v,
                    &owner,
                    old_pair.as_deref(),
                    &issuer,
                    selected_root,
                    &hex(&grant.digest()),
                )?;
                match ticket {
                    None => return Err(ManagedError::RegrantRequired(expected)),
                    Some(given) if given != expected => return Err(ManagedError::Revoked),
                    _ => {}
                }
            }
            _ if ticket.is_some() => return Err(ManagedError::Revoked),
            None => {
                for slot in [HostedOwnerRecord::Pairing, HostedOwnerRecord::Resume] {
                    if records
                        .read(slot)
                        .map_err(|_| ManagedError::Records)?
                        .is_some()
                    {
                        return Err(ManagedError::Records);
                    }
                }
                if !current() || !grant.is_current() {
                    return Err(ManagedError::Revoked);
                }
            }
            _ => {}
        }
        // A failed policy/proof (or a typo) must not permanently claim the
        // profile's route. Before proof, require the original empty record or
        // this exact claim; once committed, absence also revokes authority.
        let require_receipt = Arc::new(AtomicBool::new(!fresh && !regrant));
        let require = require_receipt.clone();
        let receipt = owner.clone();
        let initial = previous.clone();
        let verified = records.clone();
        let bound: Current = Arc::new(move || {
            current()
                && grant.is_current()
                && verified.read(HostedOwnerRecord::Route).is_ok_and(|r| {
                    r.as_deref() == Some(receipt.as_slice())
                        || (!require.load(Ordering::Acquire) && r == initial)
                })
        });
        if !bound() {
            return Err(ManagedError::Revoked);
        }
        let socket =
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| ManagedError::Listener)?;
        socket
            .set_nonblocking(true)
            .map_err(|_| ManagedError::Listener)?;
        let session = Session::open(selected_root, &issuer, &socket, &*bound)?;
        let mapped = session.predicate();
        let gate = Arc::new(Gate::new(Arc::new(move || bound() && mapped()))?);
        let held = socket.try_clone().map_err(|_| ManagedError::Listener)?;
        let candidate = regrant.then(|| {
            Arc::new(CandidateRecords {
                inner: records.clone(),
                staging: AtomicBool::new(true),
                staged_blank: std::sync::Mutex::new(None),
            })
        });
        let pair_backend: Arc<dyn HostedOwnerRecords> = match &candidate {
            Some(c) => c.clone(),
            None => records.clone(),
        };
        let gateway = match RunningGateway::start_owner_tailscale(
            config,
            proxy,
            pair_backend,
            held,
            gate.clone(),
        ) {
            Ok(gateway) => gateway,
            Err(_) => {
                gate.retire();
                session.close()?;
                return Err(ManagedError::Listener);
            }
        };
        let mut managed = Self {
            gate: gate.clone(),
            gateway: Some(gateway),
            session: Some(session),
            issuer: issuer.clone(),
        };
        if comgu_tunnel::tailscale_verify::verify_owner_challenge(
            &issuer,
            &gate.nonce,
            &gate.response,
            || gate.owner(),
        )
        .is_err()
        {
            managed.close()?;
            return Err(ManagedError::Proof);
        }
        if let Some(candidate) = &candidate {
            // Stage a genuine blank for the new grant without touching the
            // old provider records. Stop before CAS on cancellation/proof loss.
            if !gate.owner()
                || managed
                    .gateway
                    .as_ref()
                    .ok_or(ManagedError::Listener)?
                    .revoke()
                    .is_err()
            {
                managed.close()?;
                return Err(ManagedError::Records);
            }
            if !gate.owner()
                || records
                    .replace_if(HostedOwnerRecord::Route, previous.as_deref(), &owner)
                    .is_err()
            {
                managed.close()?;
                return Err(ManagedError::Records);
            }
            // If interrupted after receipt CAS, normal restart sees the new
            // explicit grant and rejects any old-scope credential; never reuse.
            if candidate.commit_blank(old_pair.as_deref()).is_err() {
                // Only roll back an exactly observed, untouched prior pair;
                // never restore stale source bytes or overwrite an intervening
                // regrant after an ambiguous native store error.
                if let Some(prior) = previous.as_deref()
                    && records
                        .read(HostedOwnerRecord::Pairing)
                        .is_ok_and(|v| v == old_pair)
                {
                    let _ = records.replace_if(HostedOwnerRecord::Route, Some(&owner), prior);
                }
                managed.close()?;
                return Err(ManagedError::Records);
            }
        } else if fresh
            && (!gate.owner()
                || records
                    .replace_if(HostedOwnerRecord::Route, None, &owner)
                    .is_err())
        {
            managed.close()?;
            return Err(ManagedError::Records);
        }
        require_receipt.store(true, Ordering::Release);
        if gate.activate().is_err() {
            managed.close()?;
            return Err(ManagedError::Proof);
        }
        Ok(managed)
    }
    #[must_use]
    pub fn issuer(&self) -> &str {
        &self.issuer
    }
    pub fn status(&self) -> Result<GatewayStatus, ManagedError> {
        if !self.gate.active() {
            return Err(ManagedError::Revoked);
        }
        self.gateway
            .as_ref()
            .ok_or(ManagedError::Listener)?
            .status()
            .map_err(|_| ManagedError::Records)
    }
    #[must_use]
    pub fn grant_reset(&self) -> bool {
        self.gateway
            .as_ref()
            .is_some_and(RunningGateway::grant_reset)
    }
    fn current_pair_gateway(&self) -> Result<&RunningGateway, ManagedError> {
        if !self.gate.active() {
            return Err(ManagedError::Revoked);
        }
        self.gateway.as_ref().ok_or(ManagedError::Listener)
    }

    pub fn pending_pair_ticket(&self) -> Result<Option<crate::PendingPairTicket>, ManagedError> {
        self.current_pair_gateway()?
            .store()
            .pending_pair_ticket()
            .map_err(|_| ManagedError::Pairing)
    }

    pub fn pending_pair_remaining_ms(&self, ticket: &crate::PendingPairTicket) -> Option<u64> {
        self.current_pair_gateway()
            .ok()?
            .store()
            .pending_pair_remaining_ms(ticket)
    }

    pub fn owner_pair(
        &self,
        replace: Option<&crate::PendingPairTicket>,
    ) -> Result<(Armed, crate::PendingPairTicket), ManagedError> {
        let gw = self.current_pair_gateway()?;
        let result = gw
            .store()
            .owner_pair(replace)
            .map_err(|failure| match failure {
                crate::Failure::Rejected(crate::Rejection::AccountLimit) => {
                    ManagedError::AccountLimit
                }
                _ => ManagedError::Pairing,
            })?;
        if !self.gate.active() || result.0.client.is_none() {
            return Err(ManagedError::Pairing);
        }
        Ok(result)
    }

    pub fn arm_pairing(&self) -> Result<Armed, ManagedError> {
        self.owner_pair(None).map(|(armed, _)| armed)
    }

    pub fn accounts(&self) -> Result<Vec<crate::PairedAccount>, ManagedError> {
        self.current_pair_gateway()?
            .accounts()
            .map_err(|_| ManagedError::Records)
    }

    pub fn revoke_account(&self, account_id: &str) -> Result<bool, ManagedError> {
        self.current_pair_gateway()?
            .revoke_account(account_id)
            .map_err(|error| match error {
                crate::GatewayError::Rejected(crate::Rejection::InvalidRequest) => {
                    ManagedError::AccountInvalid
                }
                _ => ManagedError::Records,
            })
    }

    pub fn revoke_client(&self, client_id: &str) -> Result<bool, ManagedError> {
        self.current_pair_gateway()?
            .revoke_client(client_id)
            .map_err(|_| ManagedError::Records)
    }
    pub fn stop(mut self) -> Result<(), ManagedError> {
        self.close()
    }
    fn close(&mut self) -> Result<(), ManagedError> {
        self.gate.retire();
        let result = self.session.take().map_or(Ok(()), |s| s.close());
        if let Some(gateway) = self.gateway.take() {
            gateway.stop();
        }
        result
    }
}
#[cfg(any(unix, windows))]
impl Drop for ManagedTailscale {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::parse_head;
    fn request(method: &str, target: &str, extra: &str) -> RequestHead {
        parse_head(
            format!("{method} {target} HTTP/1.1\r\nHost: node.tail.ts.net\r\n{extra}\r\n")
                .as_bytes(),
        )
        .unwrap()
    }
    #[test]
    fn oauth_and_mcp_stay_closed_until_local_listener_witnesses_exact_challenge() {
        let live = Arc::new(AtomicBool::new(true));
        let probe = live.clone();
        let gate = Gate::new(Arc::new(move || probe.load(Ordering::Acquire))).unwrap();
        let target = format!("/.well-known/comgu-owner/{}", gate.nonce);
        for (method, path, headers, body) in [
            ("GET", "/.well-known/oauth-authorization-server", "", false),
            ("POST", "/token", "", true),
            ("POST", "/mcp", "Authorization: Bearer synthetic\r\n", true),
            ("GET", target.as_str(), "Cookie: bad\r\n", false),
            ("GET", target.as_str(), "", true),
        ] {
            assert_eq!(
                gate.intercept(&request(method, path, headers), body)
                    .unwrap()
                    .status,
                404
            );
        }
        let challenge = request("GET", &target, "");
        let witnessed = gate.intercept(&challenge, false).unwrap();
        assert_eq!(witnessed.status, 200);
        assert_eq!(witnessed.body, gate.response.as_bytes());
        assert_eq!(gate.intercept(&challenge, false).unwrap().status, 404);
        assert!(!gate.active());
        gate.activate().unwrap();
        assert!(gate.active());
        let mcp = request("POST", "/mcp", "");
        assert!(gate.intercept(&mcp, true).is_none());
        live.store(false, Ordering::Release);
        assert_eq!(gate.intercept(&mcp, true).unwrap().status, 404);
        live.store(true, Ordering::Release);
        assert!(!gate.active());
        assert!(gate.activate().is_err());
    }
    #[test]
    fn response_not_witnessed_cannot_enable_publication() {
        let gate = Gate::new(Arc::new(|| true)).unwrap();
        assert_eq!(gate.activate(), Err(ManagedError::Proof));
        assert!(!gate.active());
        assert!(!gate.owner());
    }
    // Real ephemeral listener, real grouped pairing, OAuth refresh, proxy and
    // reload, but synthetic owner records and route; never contact Tailscale.
    #[test]
    fn held_listener_oauth_pair_survives_access_expiry_but_needs_a_new_route_proof() {
        use crate::HostedOwnerRecord as R;
        use crate::gateway::authority_fixture as f;
        use std::sync::Mutex;
        #[derive(Default)]
        struct Records(Mutex<Option<Vec<u8>>>);
        impl fmt::Debug for Records {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("FixtureRecords")
            }
        }
        impl HostedOwnerRecords for Records {
            fn read(&self, r: R) -> Result<Option<Vec<u8>>, crate::StateError> {
                if r != R::Pairing {
                    return Err(crate::StateError::Io);
                }
                Ok(self.0.lock().unwrap().clone())
            }
            fn replace(&self, r: R, v: &[u8]) -> Result<(), crate::StateError> {
                if r != R::Pairing {
                    return Err(crate::StateError::Io);
                }
                *self.0.lock().unwrap() = Some(v.to_owned());
                Ok(())
            }
            fn append_log(&self, _: &[u8]) -> Result<(), crate::StateError> {
                Ok(())
            }
        }
        let records = Arc::new(Records::default());
        let proxy = f::StubProxy::new();
        let clock = f::TestClock::new(1_700_000_000_000);
        let dir = f::TempDir::new("managed-ts-no-path-fallback");
        let start = || {
            let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            socket.set_nonblocking(true).unwrap();
            let gate = Arc::new(Gate::new(Arc::new(|| true)).unwrap());
            let config = GatewayConfig::new(
                RouteSpec::Tailscale {
                    issuer: f::TAILSCALE_ISSUER.into(),
                },
                0,
                dir.join("never-created"),
            )
            .with_pin_style(PinStyle::Grouped)
            .with_clock(clock.clock());
            let gw = RunningGateway::start_owner_tailscale(
                config,
                proxy.clone().into_proxy(),
                records.clone(),
                socket,
                gate.clone(),
            )
            .unwrap();
            let client = f::TestClient::new(gw.port());
            (gw, client, gate)
        };
        let headers = &[("Host", f::TAILSCALE_HOST)];
        let prove = |client: &f::TestClient, gate: &Gate| {
            let response =
                client.get_with(&format!("/.well-known/comgu-owner/{}", gate.nonce), headers);
            assert_eq!(response.status, 200);
            assert_eq!(response.text(), gate.response);
            gate.activate().unwrap();
        };
        let (gw, client, g) = start();
        assert_eq!(
            client
                .get_with("/.well-known/oauth-authorization-server", headers)
                .status,
            404
        );
        prove(&client, &g);
        let armed = gw.arm_manual().unwrap();
        let creds = armed.client.unwrap();
        let tokens = f::authorize_and_exchange(
            &client,
            f::TAILSCALE_ISSUER,
            &creds.client_id,
            &creds.client_secret,
            &armed.pin,
            "client_secret_basic",
            headers,
            &[("Origin", "https://tan.tailnet.ts.net")],
        );
        assert_eq!(
            client
                .mcp(Some(&tokens.access), &f::mcp_rpc(1, "tools/list"), headers)
                .status,
            200
        );
        g.retire();
        gw.stop();
        clock.advance(crate::ACCESS_TTL_MS + 1);
        let (gw, client, g) = start();
        let refresh = || {
            f::refresh(
                &client,
                &creds.client_id,
                &creds.client_secret,
                &tokens.refresh,
                "client_secret_basic",
                Some(&format!("{}/mcp", f::TAILSCALE_ISSUER)),
                headers,
            )
        };
        assert_eq!(refresh().status, 404);
        prove(&client, &g);
        let fresh = refresh();
        assert_eq!(fresh.status, 200);
        assert!(gw.can_resume().unwrap());
        assert_eq!(
            client
                .mcp(
                    Some(fresh.json()["access_token"].as_str().unwrap()),
                    &f::mcp_rpc(2, "tools/list"),
                    headers
                )
                .status,
            200
        );
        g.retire();
        assert_eq!(
            client
                .get_with("/.well-known/oauth-authorization-server", headers)
                .status,
            404
        );
        gw.stop();
        assert!(!dir.join("never-created").exists());
    }

    #[derive(Default, Debug)]
    struct RegrantFixture {
        route: std::sync::Mutex<Option<Vec<u8>>>,
        pair: std::sync::Mutex<Option<Vec<u8>>>,
    }
    impl RegrantFixture {
        fn slot(
            &self,
            r: HostedOwnerRecord,
        ) -> Result<&std::sync::Mutex<Option<Vec<u8>>>, crate::StateError> {
            match r {
                HostedOwnerRecord::Route => Ok(&self.route),
                HostedOwnerRecord::Pairing => Ok(&self.pair),
                _ => Err(crate::StateError::Io),
            }
        }
    }
    impl HostedOwnerRecords for RegrantFixture {
        fn read(&self, r: HostedOwnerRecord) -> Result<Option<Vec<u8>>, crate::StateError> {
            Ok(self.slot(r)?.lock().unwrap().clone())
        }
        fn replace(&self, r: HostedOwnerRecord, data: &[u8]) -> Result<(), crate::StateError> {
            *self.slot(r)?.lock().unwrap() = Some(data.to_vec());
            Ok(())
        }
        fn replace_if(
            &self,
            r: HostedOwnerRecord,
            prior: Option<&[u8]>,
            data: &[u8],
        ) -> Result<(), crate::StateError> {
            let mut slot = self.slot(r)?.lock().unwrap();
            if slot.as_deref() != prior {
                return Err(crate::StateError::Io);
            }
            *slot = Some(data.to_vec());
            Ok(())
        }
        fn append_log(&self, _: &[u8]) -> Result<(), crate::StateError> {
            Ok(())
        }
    }
    #[test]
    fn changed_grant_requests_fresh_native_consent_before_stock_daemon_or_records() {
        use crate::gateway::authority_fixture as f;
        let records = Arc::new(RegrantFixture::default());
        let proxy = f::StubProxy::new().into_proxy();
        let old_grant = "a1".repeat(32);
        let route = |root: &str| {
            serde_json::to_vec(&serde_json::json!({"schema":1,"issuer":f::TAILSCALE_ISSUER,"root":root,"grant":&old_grant})).unwrap()
        };
        let previous = route("docs");
        records
            .replace(HostedOwnerRecord::Route, &previous)
            .unwrap();
        let pair=serde_json::to_vec(&serde_json::json!({"version":1,"issuer":f::TAILSCALE_ISSUER,"routeKind":crate::RouteKind::Tailscale.as_str(),"grantScope":&old_grant,"paired":false})).unwrap();
        records.replace(HostedOwnerRecord::Pairing, &pair).unwrap();
        let config = GatewayConfig::new(
            RouteSpec::Tailscale {
                issuer: f::TAILSCALE_ISSUER.to_owned(),
            },
            0,
            "not-opened",
        )
        .with_pin_style(PinStyle::Grouped);
        let before = || {
            ManagedTailscale::open(
                config.clone(),
                proxy.clone(),
                records.clone(),
                Arc::new(|| true),
                "docs",
            )
        };
        let Err(ManagedError::RegrantRequired(ticket)) = before() else {
            panic!("native regrant expected")
        };
        assert_eq!(
            records.read(HostedOwnerRecord::Route).unwrap().as_deref(),
            Some(previous.as_slice())
        );
        assert_eq!(
            records.read(HostedOwnerRecord::Pairing).unwrap().as_deref(),
            Some(pair.as_slice())
        );
        // The same-scope ticket cannot authorize a different saved pairing or
        // primary workspace. Both decisions happen before any socket opens.
        let mut new_pair = pair.clone();
        new_pair.push(b' ');
        records
            .replace(HostedOwnerRecord::Pairing, &new_pair)
            .unwrap();
        assert!(matches!(
            ManagedTailscale::open_regrant(
                config.clone(),
                proxy.clone(),
                records.clone(),
                Arc::new(|| true),
                "docs",
                ticket
            ),
            Err(ManagedError::Revoked)
        ));
        records
            .replace(HostedOwnerRecord::Route, &route("other"))
            .unwrap();
        assert!(matches!(before(), Err(ManagedError::Records)));
    }
    #[test]
    fn proposed_grant_has_no_old_pair_and_cannot_overwrite_changed_pair_on_commit() {
        let underlying = Arc::new(RegrantFixture::default());
        let slot = HostedOwnerRecord::Pairing;
        underlying.replace(slot, b"previous").unwrap();
        let candidate = CandidateRecords {
            inner: underlying.clone(),
            staging: AtomicBool::new(true),
            staged_blank: std::sync::Mutex::new(None),
        };
        assert_eq!(candidate.read(slot).unwrap(), None);
        candidate.replace(slot, b"empty-new-scope").unwrap();
        assert_eq!(underlying.read(slot).unwrap().unwrap(), b"previous");
        underlying.replace(slot, b"concurrent-replacement").unwrap();
        assert_eq!(
            candidate.commit_blank(Some(b"previous")),
            Err(ManagedError::Records)
        );
        assert_eq!(
            underlying.read(slot).unwrap().unwrap(),
            b"concurrent-replacement"
        );
        candidate.replace(slot, b"empty-new-scope").unwrap();
        candidate
            .commit_blank(Some(b"concurrent-replacement"))
            .unwrap();
        assert_eq!(underlying.read(slot).unwrap().unwrap(), b"empty-new-scope");
        candidate.replace(slot, b"fresh-pair").unwrap();
        assert_eq!(underlying.read(slot).unwrap().unwrap(), b"fresh-pair");
    }
}
