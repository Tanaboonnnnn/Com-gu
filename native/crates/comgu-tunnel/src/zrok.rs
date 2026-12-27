//! zrok2 reserved-route ownership, saved resume intent and one-time proof gate.
//!
//! Saved route/resume diagnostics are not first pairing, authorization or a
//! launch decision. Explicit Stop wins even over stale in-memory evidence; a
//! missing or legacy intent is not a Start. The admission gate starts with no
//! HTTP OAuth/MCP authority, including after restart with a valid saved
//! pairing for the same issuer.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Deserialize;

use crate::issuer::{Issuer, IssuerKind, classify_issuer, valid_root};
use crate::strict::Object;

pub const ZROK_PROOF_PREFIX: &str = "/.well-known/comgu-route-check/";
pub const ZROK_ISSUER_MAX_BYTES: usize = 100;
pub const ZROK_RECORD_MAX_BYTES: usize = 4096;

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
        || !matches!(classify_issuer(saved.canonical_issuer), Some(i) if i.kind() == IssuerKind::Zrok2Reserved)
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ZrokRecordError {
    TooLarge,
    Malformed,
    UnsupportedShape,
    InvalidIssuer,
    InvalidRoot,
    InvalidDigest,
    InvalidCapabilities,
}

/// A validated saved zrok2 route (`issuer` + `selectedRoot`).
#[derive(Clone, Eq, PartialEq)]
pub struct ZrokSavedRoute {
    issuer: String,
    selected_root: String,
}

impl ZrokSavedRoute {
    pub fn parse(issuer: &str, selected_root: &str) -> Result<Self, ZrokRecordError> {
        if issuer.len() > ZROK_ISSUER_MAX_BYTES
            || !matches!(classify_issuer(issuer), Some(i) if i.kind() == IssuerKind::Zrok2Reserved)
        {
            return Err(ZrokRecordError::InvalidIssuer);
        }
        if !valid_root(selected_root) {
            return Err(ZrokRecordError::InvalidRoot);
        }
        Ok(Self {
            issuer: issuer.to_owned(),
            selected_root: selected_root.to_owned(),
        })
    }

    #[must_use]
    pub fn canonical_issuer(&self) -> &str {
        &self.issuer
    }

    #[must_use]
    pub fn selected_root(&self) -> &str {
        &self.selected_root
    }

    #[must_use]
    pub fn as_route(&self, revision: u64) -> ZrokRoute<'_> {
        ZrokRoute {
            canonical_issuer: &self.issuer,
            selected_root: &self.selected_root,
            revision,
        }
    }
}

impl fmt::Debug for ZrokSavedRoute {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ZrokSavedRoute")
            .field("issuer", &"[redacted]")
            .field("selected_root", &self.selected_root)
            .finish()
    }
}

/// Active saved resume record. `route_identity` and `scope` are the v4
/// 64-character lowercase hex digests; they are opaque owner values, not
/// proof of current ownership.
#[derive(Clone, Eq, PartialEq)]
pub struct ZrokResumeRecord {
    route: ZrokSavedRoute,
    route_identity: [u8; 32],
    scope: [u8; 32],
    capabilities: u8,
    startup_proof: bool,
}

impl ZrokResumeRecord {
    pub fn parse(
        issuer: &str,
        selected_root: &str,
        route_identity: &str,
        scope: &str,
        capabilities: u8,
    ) -> Result<Self, ZrokRecordError> {
        let route = ZrokSavedRoute::parse(issuer, selected_root)?;
        if !(1..=7).contains(&capabilities) || capabilities & 3 == 0 {
            return Err(ZrokRecordError::InvalidCapabilities);
        }
        Ok(Self {
            route,
            route_identity: parse_digest(route_identity)?,
            scope: parse_digest(scope)?,
            capabilities,
            startup_proof: false,
        })
    }

    #[must_use]
    pub fn route(&self) -> &ZrokSavedRoute {
        &self.route
    }

    #[must_use]
    pub fn route_identity(&self) -> &[u8; 32] {
        &self.route_identity
    }

    #[must_use]
    pub fn scope(&self) -> &[u8; 32] {
        &self.scope
    }

    #[must_use]
    pub fn capabilities(&self) -> u8 {
        self.capabilities
    }

    /// Explicit owner consent for a fresh proof of this exact retained route.
    /// Never inferred from a v4/v5.0.2 active record or mere file presence.
    #[must_use]
    pub fn with_startup_proof(mut self, enabled: bool) -> Self {
        self.startup_proof = enabled;
        self
    }

    #[must_use]
    pub fn startup_proof(&self) -> bool {
        self.startup_proof
    }
}

impl fmt::Debug for ZrokResumeRecord {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ZrokResumeRecord")
            .field("route", &self.route)
            .field("route_identity", &"[redacted]")
            .field("scope", &"[redacted]")
            .field("capabilities", &self.capabilities)
            .finish()
    }
}

fn parse_digest(value: &str) -> Result<[u8; 32], ZrokRecordError> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err(ZrokRecordError::InvalidDigest);
    }
    let mut digest = [0_u8; 32];
    for (index, pair) in value.as_bytes().chunks_exact(2).enumerate() {
        let hi = hex_nibble(pair[0]).ok_or(ZrokRecordError::InvalidDigest)?;
        let lo = hex_nibble(pair[1]).ok_or(ZrokRecordError::InvalidDigest)?;
        digest[index] = (hi << 4) | lo;
    }
    Ok(digest)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

/// Saved resume intent: explicit Stop or an active record. A missing or
/// legacy intent is represented by the caller as `None`, never as Start.
/// `StoppedWithConsent` is an explicit Stop that retains the owner's prior
/// startup-verification consent for the exact bound route, scope and
/// capabilities; it never starts a route by itself.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ZrokResumeIntent {
    Stopped,
    StoppedWithConsent(ZrokResumeRecord),
    Active(ZrokResumeRecord),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawResume {
    schema: u8,
    #[serde(default, rename = "verifyOnStartup")]
    startup_proof: Option<bool>,
    active: bool,
    #[serde(default)]
    issuer: Option<String>,
    #[serde(rename = "selectedRoot", default)]
    selected_root: Option<String>,
    #[serde(rename = "routeIdentity", default)]
    route_identity: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    capabilities: Option<u8>,
}

impl ZrokResumeIntent {
    /// Strictly decodes the v4 saved resume schema. Unknown fields, duplicate
    /// keys, array shorthand, wrong schema versions and malformed values are
    /// refused without echoing input.
    pub fn parse_json(bytes: &[u8]) -> Result<Self, ZrokRecordError> {
        if bytes.len() > ZROK_RECORD_MAX_BYTES {
            return Err(ZrokRecordError::TooLarge);
        }
        let Object(raw) = serde_json::from_slice::<Object<RawResume>>(bytes)
            .map_err(|_| ZrokRecordError::Malformed)?;
        if !matches!(
            (raw.schema, raw.startup_proof, raw.active),
            (1, None, _) | (2, Some(true), _)
        ) {
            return Err(ZrokRecordError::UnsupportedShape);
        }
        let extra = raw.issuer.is_some()
            || raw.selected_root.is_some()
            || raw.route_identity.is_some()
            || raw.scope.is_some()
            || raw.capabilities.is_some();
        if !raw.active && raw.schema == 1 {
            return if extra {
                Err(ZrokRecordError::UnsupportedShape)
            } else {
                Ok(Self::Stopped)
            };
        }
        let (
            Some(issuer),
            Some(selected_root),
            Some(route_identity),
            Some(scope),
            Some(capabilities),
        ) = (
            raw.issuer,
            raw.selected_root,
            raw.route_identity,
            raw.scope,
            raw.capabilities,
        )
        else {
            return Err(ZrokRecordError::UnsupportedShape);
        };
        let record = ZrokResumeRecord::parse(
            &issuer,
            &selected_root,
            &route_identity,
            &scope,
            capabilities,
        )?;
        if raw.active {
            Ok(Self::Active(record.with_startup_proof(raw.schema == 2)))
        } else {
            Ok(Self::StoppedWithConsent(record.with_startup_proof(true)))
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ZrokAdmissionError {
    InvalidIssuer,
    NotListening,
    AlreadyGranted,
    ProofPending,
    InvalidProof,
    NoProofPending,
    ProofNotServed,
    NotCurrent,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ZrokServeDecision {
    /// The one-time challenge response to write with `200`, `no-store`,
    /// `nosniff` and `no-referrer` headers.
    ChallengeServed {
        response: String,
    },
    Forward,
    NotFound,
}

pub struct ZrokRequest<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub has_authorization: bool,
    pub has_cookie: bool,
    pub has_origin: bool,
}

type OwnerCurrent = Arc<dyn Fn() -> bool + Send + Sync>;

/// Opaque admitted forwarding generation. Creation is purely structural;
/// callers capture it while holding the ingress gate and MUST evaluate
/// `is_current` after releasing that gate. Owner/publication predicates may
/// read private disk state and must remain current for every action.
#[derive(Clone)]
pub struct ZrokForwardAuthority {
    generation: Arc<AtomicBool>,
    owner: Option<OwnerCurrent>,
    publication: Option<OwnerCurrent>,
    retired: Arc<AtomicBool>,
}

impl fmt::Debug for ZrokForwardAuthority {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("ZrokForwardAuthority(<redacted>)")
    }
}

impl ZrokForwardAuthority {
    /// An off/on structural transition is a different forwarding generation,
    /// even when the underlying OAuth session or legacy proof is retained.
    #[must_use]
    pub fn same_generation(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.generation, &other.generation)
    }

    fn structurally_current(&self) -> bool {
        self.generation.load(Ordering::Acquire) && !self.retired.load(Ordering::Acquire)
    }

    /// After a checked Forward commit, observe publication once more outside
    /// the admission mutex. This catches the hosted owner's atomic withdrawal
    /// without repeating the disk-backed owner predicate. It is deliberately
    /// NOT a full owner/token/action authorization check; those still call
    /// `is_current` immediately before their sensitive operations.
    #[must_use]
    pub fn publication_is_current(&self) -> bool {
        let valid = self.structurally_current()
            && self.publication.as_ref().is_none_or(|publish| publish())
            && self.structurally_current();
        if !valid {
            self.retired.store(true, Ordering::Release);
        }
        valid && self.structurally_current()
    }

    /// Never wait on the admission mutex, and never cache current owner
    /// authority. Once this receipt sees revocation, it cannot recover.
    #[must_use]
    pub fn is_current(&self) -> bool {
        if self.retired.load(Ordering::Acquire) {
            return false;
        }
        let valid = self.generation.load(Ordering::Acquire)
            && self.owner.as_ref().is_none_or(|owner| owner())
            && self.publication.as_ref().is_none_or(|publish| publish())
            && self.generation.load(Ordering::Acquire);
        if !valid {
            // Retire this admitted request (and its clones), not an
            // uncommitted gate whose publication may still be withheld.
            self.retired.store(true, Ordering::Release);
        }
        valid && self.generation.load(Ordering::Acquire) && !self.retired.load(Ordering::Acquire)
    }
}

/// Opaque challenge-generation receipt for the one rare postcommit check
/// before writing the anonymous response. It contains no challenge bytes,
/// cannot consume or complete a proof, and must be checked outside the
/// admission mutex. Withdrawal retires the pending exact proof permanently.
#[derive(Clone)]
pub struct ZrokChallengeAuthority {
    generation: Arc<AtomicBool>,
    owner: Option<OwnerCurrent>,
}

impl fmt::Debug for ZrokChallengeAuthority {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("ZrokChallengeAuthority(<redacted>)")
    }
}

impl ZrokChallengeAuthority {
    #[must_use]
    pub fn is_current(&self) -> bool {
        let valid = self.generation.load(Ordering::Acquire)
            && self.owner.as_ref().is_none_or(|check| check())
            && self.generation.load(Ordering::Acquire);
        if !valid {
            self.generation.store(false, Ordering::Release);
        }
        valid && self.generation.load(Ordering::Acquire)
    }
}

enum PreparedServe {
    Challenge(ZrokChallengeAuthority),
    Forward(ZrokForwardAuthority),
}

/// An opaque, single-use structural snapshot of exactly one eligible
/// ingress request. Preparation and commit must be short, callback-free
/// admission-lock operations. Check the owner/publication predicates only
/// between them, with that mutex released. The one-time challenge response
/// stays inside the admission gate until the checked snapshot is committed.
pub struct ZrokServePrepared {
    action: PreparedServe,
    checked: bool,
    refused: bool,
}

impl fmt::Debug for ZrokServePrepared {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("ZrokServePrepared(<redacted>)")
    }
}

impl ZrokServePrepared {
    /// Called outside the admission lock. A withdrawn pending proof or
    /// forwarding generation cannot become current again, even if its
    /// callback was slow or observed an old owner grant.
    #[must_use]
    pub fn is_current(&mut self) -> bool {
        if self.refused {
            return false;
        }
        let valid = match &self.action {
            PreparedServe::Challenge(authority) => authority.is_current(),
            PreparedServe::Forward(authority) => authority.is_current(),
        };
        self.checked = valid;
        self.refused = !valid;
        valid
    }

    /// Retain only the exact checked challenge receipt, then check it
    /// outside the lock once more after ChallengeServed commit and before
    /// emitting its anonymous response. A revoked, consumed nonce remains
    /// unusable even if that final check fails.
    #[must_use]
    pub fn challenge_authority(&self) -> Option<ZrokChallengeAuthority> {
        if !self.checked || self.refused {
            return None;
        }
        match &self.action {
            PreparedServe::Challenge(authority) if authority.generation.load(Ordering::Acquire) => {
                Some(authority.clone())
            }
            _ => None,
        }
    }

    /// Clone the same checked forwarding receipt for later per-action
    /// checks. Do not use it as admission unless commit returns Forward.
    #[must_use]
    pub fn forward_authority(&self) -> Option<ZrokForwardAuthority> {
        if !self.checked || self.refused {
            return None;
        }
        match &self.action {
            PreparedServe::Forward(authority) if authority.structurally_current() => {
                Some(authority.clone())
            }
            _ => None,
        }
    }
}

/// An opaque single-use snapshot of the vacant challenge slot. Its owner
/// predicate must be checked outside the admission mutex before committing.
pub struct ZrokBeginPrepared {
    vacancy: Arc<AtomicBool>,
    path: String,
    response: String,
    owner: Option<OwnerCurrent>,
    checked: Option<bool>,
}

impl ZrokBeginPrepared {
    #[must_use]
    pub fn is_current(&mut self) -> bool {
        let valid = self.checked != Some(false)
            && self.vacancy.load(Ordering::Acquire)
            && self.owner.as_ref().is_none_or(|check| check())
            && self.vacancy.load(Ordering::Acquire);
        self.checked = Some(valid);
        valid
    }
}

/// A completion of exactly one pending proof, not of a path/response that
/// could belong to a replacement. No callback runs until checked off-lock.
pub struct ZrokFinishPrepared {
    authority: ZrokChallengeAuthority,
    served: bool,
    checked: Option<bool>,
}

impl ZrokFinishPrepared {
    /// A false external validation is an explicit failed completion. It can
    /// consume this exact attempt but must never grant or clear another.
    #[must_use]
    pub fn is_current(&mut self, still_current: bool) -> bool {
        let valid = self.checked != Some(false)
            && self.served
            && still_current
            && self.authority.is_current();
        self.checked = Some(valid);
        valid
    }
}

struct PendingProof {
    path: String,
    response: String,
    served: bool,
    owner: Option<OwnerCurrent>,
    generation: Arc<AtomicBool>,
}

/// One loopback listener's zrok admission gate. It starts with no HTTP
/// OAuth/MCP authority, including after restart with a valid saved pairing
/// for this same issuer. The one-time challenge endpoint always closes after
/// use, even if OAuth routes are subsequently unlocked; unknown paths are
/// never forwarded.
pub struct ZrokAdmission {
    issuer: Issuer,
    listening: bool,
    live: bool,
    granted: bool,
    granted_owner: Option<OwnerCurrent>,
    publication: Option<OwnerCurrent>,
    pending: Option<PendingProof>,
    vacant_generation: Arc<AtomicBool>,
    forward_generation: Option<Arc<AtomicBool>>,
}

impl ZrokAdmission {
    pub fn new(issuer: &str) -> Result<Self, ZrokAdmissionError> {
        let issuer = classify_issuer(issuer).ok_or(ZrokAdmissionError::InvalidIssuer)?;
        if issuer.kind() != IssuerKind::Zrok2Reserved {
            return Err(ZrokAdmissionError::InvalidIssuer);
        }
        Ok(Self {
            issuer,
            listening: true,
            live: true,
            granted: false,
            granted_owner: None,
            publication: None,
            pending: None,
            vacant_generation: Arc::new(AtomicBool::new(true)),
            forward_generation: None,
        })
    }

    /// Trusted in-process owners may withhold all forwarding until their
    /// durable route intent is committed; the anonymous pending challenge is
    /// deliberately unaffected.
    pub fn with_publication_gate(mut self, gate: OwnerCurrent) -> Self {
        self.retire_forward_generation();
        self.publication = Some(gate);
        self.refresh_forward_generation();
        self
    }

    #[must_use]
    pub fn issuer_kind(&self) -> IssuerKind {
        self.issuer.kind()
    }

    #[must_use]
    pub fn ready(&self) -> bool {
        self.permitted()
            && self.granted
            && self.publication.as_ref().is_none_or(|publish| publish())
    }

    fn permitted(&self) -> bool {
        self.listening
            && self.live
            && self.granted_owner.as_ref().is_none_or(|owner| owner())
            && self
                .pending
                .as_ref()
                .and_then(|p| p.owner.as_ref())
                .is_none_or(|owner| owner())
    }

    fn retire_forward_generation(&mut self) {
        if let Some(generation) = self.forward_generation.take() {
            generation.store(false, Ordering::Release);
        }
    }

    fn refresh_forward_generation(&mut self) {
        if self.listening && self.live && self.granted && self.forward_generation.is_none() {
            self.forward_generation = Some(Arc::new(AtomicBool::new(true)));
        }
    }

    /// Snapshot the structurally granted generation without executing any
    /// owner/publication predicate under an admission lock. This is not a
    /// successful current-root/token check; obtain only after Forward and
    /// evaluate the receipt outside the admission lock before any use.
    #[must_use]
    pub fn forward_authority(&self) -> Option<ZrokForwardAuthority> {
        if !self.listening || !self.live || !self.granted {
            return None;
        }
        Some(ZrokForwardAuthority {
            generation: Arc::clone(self.forward_generation.as_ref()?),
            owner: self.granted_owner.clone(),
            publication: self.publication.clone(),
            retired: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Models the owner's current scope check. A false value withholds
    /// proof completion and retires all existing forwarding receipts. The
    /// legacy gate may reopen on a true value, but with a new generation.
    pub fn set_live(&mut self, live: bool) {
        if !live {
            self.retire_forward_generation();
            self.retire_pending_generation();
            self.rotate_vacancy();
        }
        self.live = live;
        self.refresh_forward_generation();
    }

    pub fn begin_proof(&mut self, path: &str, response: &str) -> Result<(), ZrokAdmissionError> {
        self.begin_with_owner(path, response, None)
    }

    /// Real hosted verification binds the monotonic owner check to this
    /// listener, both while the challenge is pending and after it is proven.
    pub fn begin_hosted_proof(
        &mut self,
        path: &str,
        response: &str,
        owner: OwnerCurrent,
    ) -> Result<(), ZrokAdmissionError> {
        self.begin_with_owner(path, response, Some(owner))
    }

    fn begin_with_owner(
        &mut self,
        path: &str,
        response: &str,
        owner: Option<OwnerCurrent>,
    ) -> Result<(), ZrokAdmissionError> {
        // Legacy exclusive-borrow seam. Shared mutex callers use the
        // prepare/check/commit phases rather than running callbacks here.
        if !self.permitted() {
            return Err(ZrokAdmissionError::NotListening);
        }
        let mut prepared = self.prepare_begin_proof(path, response, owner)?;
        let _ = prepared.is_current();
        self.commit_begin_proof(prepared).map(|_| ())
    }

    /// Prepare the current vacant slot, without invoking private owner
    /// callbacks. Already-pending or granted states refuse structurally.
    pub fn prepare_begin_proof(
        &self,
        path: &str,
        response: &str,
        owner: Option<OwnerCurrent>,
    ) -> Result<ZrokBeginPrepared, ZrokAdmissionError> {
        if !self.listening || !self.live {
            return Err(ZrokAdmissionError::NotListening);
        }
        if self.pending.is_some() {
            return Err(ZrokAdmissionError::ProofPending);
        }
        if self.granted {
            return Err(ZrokAdmissionError::AlreadyGranted);
        }
        if !path.starts_with(ZROK_PROOF_PREFIX)
            || path.len() == ZROK_PROOF_PREFIX.len()
            || response.is_empty()
        {
            return Err(ZrokAdmissionError::InvalidProof);
        }
        Ok(ZrokBeginPrepared {
            vacancy: Arc::clone(&self.vacant_generation),
            path: path.to_owned(),
            response: response.to_owned(),
            owner,
            checked: None,
        })
    }

    /// Install only the exact, checked vacant-slot snapshot. Competing
    /// starts, even ones that already cancelled, cannot reuse that slot.
    pub fn commit_begin_proof(
        &mut self,
        prepared: ZrokBeginPrepared,
    ) -> Result<ZrokChallengeAuthority, ZrokAdmissionError> {
        if prepared.checked != Some(true) || !self.listening || !self.live {
            return Err(ZrokAdmissionError::NotListening);
        }
        if self.pending.is_some() {
            return Err(ZrokAdmissionError::ProofPending);
        }
        if self.granted {
            return Err(ZrokAdmissionError::AlreadyGranted);
        }
        if !Arc::ptr_eq(&self.vacant_generation, &prepared.vacancy)
            || !prepared.vacancy.load(Ordering::Acquire)
        {
            return Err(ZrokAdmissionError::NotCurrent);
        }
        self.rotate_vacancy();
        let authority = ZrokChallengeAuthority {
            generation: Arc::new(AtomicBool::new(true)),
            owner: prepared.owner.clone(),
        };
        self.pending = Some(PendingProof {
            path: prepared.path,
            response: prepared.response,
            served: false,
            owner: prepared.owner,
            generation: Arc::clone(&authority.generation),
        });
        Ok(authority)
    }

    fn rotate_vacancy(&mut self) {
        self.vacant_generation.store(false, Ordering::Release);
        self.vacant_generation = Arc::new(AtomicBool::new(true));
    }

    /// Callback-free unwind/cancellation. The exact runtime identity is
    /// required, so an old guard cannot clear a replacement challenge.
    pub fn cancel_proof_attempt(&mut self, authority: &ZrokChallengeAuthority) {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| Arc::ptr_eq(&pending.generation, &authority.generation))
        {
            self.retire_pending_generation();
            self.pending = None;
            self.rotate_vacancy();
        }
    }

    fn retire_pending_generation(&self) {
        if let Some(pending) = &self.pending {
            pending.generation.store(false, Ordering::Release);
        }
    }

    /// Capture an exact candidate challenge or forwarding generation. No
    /// owner/publication predicate, I/O or response string is evaluated or
    /// copied here; the caller may safely hold the admission mutex.
    #[must_use]
    pub fn prepare_serve(&self, request: &ZrokRequest<'_>) -> Option<ZrokServePrepared> {
        if !self.listening || !self.live {
            return None;
        }
        let action = if let Some(pending) = &self.pending
            && !pending.served
            && pending.generation.load(Ordering::Acquire)
            && request.method == "GET"
            && request.path == pending.path
            && !request.has_authorization
            && !request.has_cookie
            && !request.has_origin
        {
            PreparedServe::Challenge(ZrokChallengeAuthority {
                generation: Arc::clone(&pending.generation),
                owner: pending.owner.clone(),
            })
        } else if !request.path.starts_with(ZROK_PROOF_PREFIX) {
            PreparedServe::Forward(self.forward_authority()?)
        } else {
            return None;
        };
        Some(ZrokServePrepared {
            action,
            checked: false,
            refused: false,
        })
    }

    /// Finish a successfully checked, exact candidate while holding the
    /// admission mutex again. Only volatile structural identity is checked;
    /// a replacement proof (even with identical bytes), a closed listener or
    /// an off/on generation change cannot consume/authorize an old snapshot.
    /// The challenge is consumed once at this linearization point. The
    /// owner proof completion itself still rechecks current authority.
    pub fn commit_serve(&mut self, prepared: ZrokServePrepared) -> ZrokServeDecision {
        if !prepared.checked || prepared.refused || !self.listening || !self.live {
            return ZrokServeDecision::NotFound;
        }
        match prepared.action {
            PreparedServe::Challenge(authority) => {
                if let Some(pending) = &mut self.pending
                    && !pending.served
                    && Arc::ptr_eq(&pending.generation, &authority.generation)
                    && authority.generation.load(Ordering::Acquire)
                {
                    pending.served = true;
                    return ZrokServeDecision::ChallengeServed {
                        response: pending.response.clone(),
                    };
                }
            }
            PreparedServe::Forward(authority) => {
                if self.granted
                    && authority.structurally_current()
                    && self
                        .forward_generation
                        .as_ref()
                        .is_some_and(|generation| Arc::ptr_eq(generation, &authority.generation))
                {
                    return ZrokServeDecision::Forward;
                }
            }
        }
        ZrokServeDecision::NotFound
    }

    /// Synchronous legacy/test seam. Real ingress must use the two-phase
    /// API so disk-backed callbacks are never held under an admission mutex.
    pub fn serve(&mut self, request: &ZrokRequest<'_>) -> ZrokServeDecision {
        let Some(mut prepared) = self.prepare_serve(request) else {
            return ZrokServeDecision::NotFound;
        };
        if !prepared.is_current() {
            return ZrokServeDecision::NotFound;
        }
        let challenge = prepared.challenge_authority();
        let decision = self.commit_serve(prepared);
        if matches!(decision, ZrokServeDecision::ChallengeServed { .. })
            && !challenge.is_some_and(|authority| authority.is_current())
        {
            return ZrokServeDecision::NotFound;
        }
        decision
    }

    /// Finish only this exact pending owner attempt. Legacy synchronous
    /// seam retained for exclusive-borrow callers; shared gateway uses
    /// the runtime identity, not bytes alone, with off-lock preparation.
    pub fn complete_owned_proof(
        &mut self,
        path: &str,
        response: &str,
        still_current: bool,
    ) -> Result<(), ZrokAdmissionError> {
        let pending = self
            .pending
            .as_ref()
            .ok_or(ZrokAdmissionError::NoProofPending)?;
        if pending.path != path || pending.response != response {
            return Err(ZrokAdmissionError::NotCurrent);
        }
        let mut prepared = Self::prepare_finish(pending);
        let _ = prepared.is_current(still_current);
        self.commit_finish_proof(prepared).map(|_| ())
    }

    pub fn complete_proof(&mut self, still_current: bool) -> Result<(), ZrokAdmissionError> {
        let mut prepared = self.prepare_complete_proof()?;
        let _ = prepared.is_current(still_current);
        self.commit_finish_proof(prepared).map(|_| ())
    }

    /// Legacy local completion must never finish an owner-hosted attempt.
    pub fn prepare_complete_proof(&self) -> Result<ZrokFinishPrepared, ZrokAdmissionError> {
        let pending = self
            .pending
            .as_ref()
            .ok_or(ZrokAdmissionError::NoProofPending)?;
        if pending.owner.is_some() {
            return Err(ZrokAdmissionError::NotCurrent);
        }
        Ok(Self::prepare_finish(pending))
    }

    /// Snapshot the exact proof installed by commit_begin_proof, carrying
    /// its owner and served-at-prepare state. No callback under the mutex.
    pub fn prepare_complete_attempt(
        &self,
        authority: &ZrokChallengeAuthority,
    ) -> Result<ZrokFinishPrepared, ZrokAdmissionError> {
        let pending = self
            .pending
            .as_ref()
            .ok_or(ZrokAdmissionError::NoProofPending)?;
        if !Arc::ptr_eq(&pending.generation, &authority.generation) {
            return Err(ZrokAdmissionError::NotCurrent);
        }
        Ok(Self::prepare_finish(pending))
    }

    fn prepare_finish(pending: &PendingProof) -> ZrokFinishPrepared {
        ZrokFinishPrepared {
            authority: ZrokChallengeAuthority {
                generation: Arc::clone(&pending.generation),
                owner: pending.owner.clone(),
            },
            served: pending.served,
            checked: None,
        }
    }

    /// Consume only the checked exact pending attempt. A failed check
    /// consumes its own attempt, never a newer pending identity. A proof
    /// unserved at preparation cannot gain authority from a later request.
    pub fn commit_finish_proof(
        &mut self,
        prepared: ZrokFinishPrepared,
    ) -> Result<ZrokForwardAuthority, ZrokAdmissionError> {
        let Some(checked) = prepared.checked else {
            return Err(ZrokAdmissionError::NotCurrent);
        };
        let pending = self
            .pending
            .as_ref()
            .ok_or(ZrokAdmissionError::NoProofPending)?;
        if !Arc::ptr_eq(&pending.generation, &prepared.authority.generation) {
            return Err(ZrokAdmissionError::NotCurrent);
        }
        let pending = self
            .pending
            .take()
            .ok_or(ZrokAdmissionError::NoProofPending)?;
        let pending_current = pending.generation.swap(false, Ordering::AcqRel);
        self.rotate_vacancy();
        if !prepared.served || !pending.served {
            return Err(ZrokAdmissionError::ProofNotServed);
        }
        if !pending_current || !self.listening || !self.live || !checked {
            return Err(ZrokAdmissionError::NotCurrent);
        }
        self.granted_owner = pending.owner;
        self.granted = true;
        self.refresh_forward_generation();
        self.forward_authority()
            .ok_or(ZrokAdmissionError::NotCurrent)
    }

    /// Retire exactly the newly committed grant if its final off-lock
    /// owner check fails (or unwinds). No callback or publication here.
    pub fn cancel_granted_proof(&mut self, authority: &ZrokForwardAuthority) {
        if self
            .forward_generation
            .as_ref()
            .is_some_and(|generation| Arc::ptr_eq(generation, &authority.generation))
        {
            self.retire_forward_generation();
            self.granted = false;
            self.granted_owner = None;
            self.rotate_vacancy();
        }
    }

    pub fn close(&mut self) {
        self.retire_forward_generation();
        self.retire_pending_generation();
        self.rotate_vacancy();
        self.listening = false;
        self.granted = false;
        self.granted_owner = None;
        self.pending = None;
    }
}

impl Drop for ZrokAdmission {
    fn drop(&mut self) {
        self.retire_forward_generation();
        self.retire_pending_generation();
        self.vacant_generation.store(false, Ordering::Release);
    }
}

impl fmt::Debug for ZrokAdmission {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ZrokAdmission")
            .field("kind", &self.issuer.kind())
            .field("listening", &self.listening)
            .field("live", &self.live)
            .field("granted", &self.granted)
            .field("proof_pending", &self.pending.is_some())
            .finish()
    }
}

/// Explicit Stop plan. Stop is deliberate even before OAuth completes, and a
/// Stop already initiated while the app was open still persists if Quit
/// arrives in flight. The legacy route and OAuth files stay intact.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ZrokStopPlan {
    pub persist_stopped_intent: bool,
    pub close_owner: bool,
    pub clear_ready: bool,
}

#[must_use]
pub fn plan_zrok_stop(resume_file_present: bool, owner_active: bool) -> ZrokStopPlan {
    ZrokStopPlan {
        persist_stopped_intent: resume_file_present,
        close_owner: owner_active,
        clear_ready: owner_active,
    }
}
