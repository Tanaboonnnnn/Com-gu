//! Pairing and token state for the Gemini gateway.
//!
//! Schema v2 stores up to `MAX_ACCOUNTS` paired accounts as per-client
//! registrations, authorization codes and token records. The persisted JSON
//! stores only SHA-256 digests of the pairing PIN, client secret,
//! authorization code, access token and refresh token, plus their expiries.
//! Plaintext tokens exist only in the token response returned over loopback.
//! Every exchange and refresh persists the complete token record before
//! returning, so a restart restores usable refresh grants and an access-token
//! expiry never requires re-pairing. A v1 single-account state migrates in
//! memory on load.

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::crypto::{
    CryptoError, ct_eq, digest_b64, digest_hex, grouped_pin, normalize_grouped_pin, opaque_token,
    random_bytes,
};
use crate::issuer::{RouteKind, google_callback};

pub const PAIR_TTL_MS: u64 = 300_000;
pub const CODE_TTL_MS: u64 = 90_000;
pub const ACCESS_TTL_MS: u64 = 900_000;
pub const REFRESH_TTL_MS: u64 = 30 * 86_400_000;
pub const MAX_SAFE_INT: u64 = (1_u64 << 53) - 1;
pub const MAX_ACCOUNTS: usize = 8;
const MAX_CLIENTS: usize = MAX_ACCOUNTS * 2;
pub const STATE_MAX_BYTES: usize = 64 * 1024;
const LAST_USED_RESOLUTION_MS: u64 = 60_000;
const PIN_MAX_BYTES: usize = 512;

pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// Wall-clock milliseconds since the Unix epoch.
#[must_use]
pub fn system_clock() -> Clock {
    Arc::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0)
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PinStyle {
    Opaque,
    Grouped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rejection {
    WindowInactive,
    ClientMismatch,
    CallbackMismatch,
    CallbackNotAllowed,
    PkceShape,
    PkceMismatch,
    ResourceMismatch,
    StateInvalid,
    ResponseTypeInvalid,
    PinInvalid,
    PinLocked,
    CodeInvalid,
    CodeExpired,
    RedirectMismatch,
    VerifierInvalid,
    NotPaired,
    NoTokens,
    StateIncomplete,
    RefreshInvalid,
    RefreshExpired,
    AuthInvalid,
    GrantUnsupported,
    OriginInvalid,
    ConfirmationInvalid,
    MetadataInvalid,
    DuplicateParameter,
    InvalidRequest,
    InvalidToken,
    AccessExpired,
    AuthorizationInvalid,
    AccountLimit,
}

impl Rejection {
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::WindowInactive => "windowInactive",
            Self::ClientMismatch => "clientMismatch",
            Self::CallbackMismatch => "callbackMismatch",
            Self::CallbackNotAllowed => "callbackNotAllowed",
            Self::PkceShape => "pkceShape",
            Self::PkceMismatch => "pkceMismatch",
            Self::ResourceMismatch => "resourceMismatch",
            Self::StateInvalid => "stateInvalid",
            Self::ResponseTypeInvalid => "responseTypeInvalid",
            Self::PinInvalid => "pinInvalid",
            Self::PinLocked => "pinLocked",
            Self::CodeInvalid => "codeInvalid",
            Self::CodeExpired => "codeExpired",
            Self::RedirectMismatch => "redirectMismatch",
            Self::VerifierInvalid => "verifierInvalid",
            Self::NotPaired => "notPaired",
            Self::NoTokens => "noTokens",
            Self::StateIncomplete => "stateIncomplete",
            Self::RefreshInvalid => "refreshInvalid",
            Self::RefreshExpired => "refreshExpired",
            Self::AuthInvalid => "authInvalid",
            Self::GrantUnsupported => "grantUnsupported",
            Self::OriginInvalid => "originInvalid",
            Self::ConfirmationInvalid => "confirmationInvalid",
            Self::MetadataInvalid => "metadataInvalid",
            Self::DuplicateParameter => "duplicateParameter",
            Self::InvalidRequest => "invalidRequest",
            Self::InvalidToken => "invalidToken",
            Self::AccessExpired => "accessExpired",
            Self::AuthorizationInvalid => "authorizationInvalid",
            Self::AccountLimit => "accountLimit",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StateError {
    Io,
    Malformed,
    TooLarge,
    VersionUnsupported,
    IssuerMismatch,
    RouteMismatch,
    GrantMismatch,
    Crypto,
}

impl fmt::Display for StateError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Io => "pairing state I/O failed",
            Self::Malformed => "pairing state is malformed",
            Self::TooLarge => "pairing state exceeds its bound",
            Self::VersionUnsupported => "pairing state version is unsupported",
            Self::IssuerMismatch => "pairing state belongs to another issuer",
            Self::RouteMismatch => "pairing state belongs to another route",
            Self::GrantMismatch => "pairing state belongs to another grant",
            Self::Crypto => "operating system randomness unavailable",
        })
    }
}

impl std::error::Error for StateError {}

impl From<CryptoError> for StateError {
    fn from(_: CryptoError) -> Self {
        Self::Crypto
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Rejected(Rejection),
    State(StateError),
}

impl Failure {
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Rejected(rejection) => rejection.reason(),
            Self::State(error) => match error {
                StateError::Io => "stateIo",
                StateError::Malformed => "stateMalformed",
                StateError::TooLarge => "stateTooLarge",
                StateError::VersionUnsupported => "stateVersion",
                StateError::IssuerMismatch => "stateIssuerMismatch",
                StateError::RouteMismatch => "stateRouteMismatch",
                StateError::GrantMismatch => "stateGrantMismatch",
                StateError::Crypto => "stateCrypto",
            },
        }
    }
}

impl From<Rejection> for Failure {
    fn from(rejection: Rejection) -> Self {
        Self::Rejected(rejection)
    }
}

impl From<StateError> for Failure {
    fn from(error: StateError) -> Self {
        Self::State(error)
    }
}

impl From<CryptoError> for Failure {
    fn from(_: CryptoError) -> Self {
        Self::State(StateError::Crypto)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    version: u8,
    issuer: String,
    #[serde(rename = "routeKind")]
    route_kind: String,
    #[serde(default, rename = "grantScope")]
    grant_scope: Option<String>,
    #[serde(default)]
    redirect: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pair: Option<PairWindow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    clients: Vec<ClientRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    codes: Vec<CodeRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tokens: Vec<TokenRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PairWindow {
    pin: String,
    until: u64,
    tries: u32,
    #[serde(
        default,
        rename = "pendingClient",
        skip_serializing_if = "Option::is_none"
    )]
    pending_client: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientRecord {
    id: String,
    secret: String,
    #[serde(rename = "authMethod")]
    auth_method: String,
    #[serde(default)]
    manual: bool,
    #[serde(default)]
    redirects: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CodeRecord {
    #[serde(rename = "clientId")]
    client_id: String,
    hash: String,
    challenge: String,
    redirect: String,
    until: u64,
}

/// Persisted token record. Only digests and expiries are stored.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TokenRecord {
    #[serde(rename = "clientId")]
    client_id: String,
    access: String,
    #[serde(rename = "accessUntil")]
    access_until: u64,
    refresh: String,
    #[serde(rename = "refreshUntil")]
    refresh_until: u64,
    #[serde(default, rename = "pairedAt")]
    paired_at: u64,
    #[serde(default, rename = "lastUsed")]
    last_used: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StateV1 {
    version: u8,
    issuer: String,
    #[serde(rename = "routeKind")]
    route_kind: String,
    #[serde(default, rename = "grantScope")]
    grant_scope: Option<String>,
    #[serde(default)]
    redirect: Option<String>,
    #[serde(default)]
    pair: Option<PairWindow>,
    #[serde(default)]
    client: Option<ClientRecord>,
    #[serde(default)]
    code: Option<CodeRecordV1>,
    #[serde(default)]
    paired: bool,
    #[serde(default)]
    tokens: Option<TokenRecordV1>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CodeRecordV1 {
    hash: String,
    challenge: String,
    redirect: String,
    until: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TokenRecordV1 {
    access: String,
    #[serde(rename = "accessUntil")]
    access_until: u64,
    refresh: String,
    #[serde(rename = "refreshUntil")]
    refresh_until: u64,
}

#[derive(Deserialize)]
struct VersionProbe {
    version: u8,
}

impl State {
    fn blank(issuer: &str, route_kind: RouteKind, grant_scope: &str) -> Self {
        Self {
            version: 2,
            issuer: issuer.to_owned(),
            route_kind: route_kind.as_str().to_owned(),
            grant_scope: Some(grant_scope.to_owned()),
            redirect: None,
            pair: None,
            clients: Vec::new(),
            codes: Vec::new(),
            tokens: Vec::new(),
        }
    }
}

impl StateV1 {
    fn into_v2(self) -> Result<State, StateError> {
        if self.version != 1 {
            return Err(StateError::VersionUnsupported);
        }
        if self.paired && self.client.is_none() {
            return Err(StateError::Malformed);
        }
        if !self.paired && (self.code.is_some() || self.tokens.is_some()) {
            return Err(StateError::Malformed);
        }
        let StateV1 {
            issuer,
            route_kind,
            grant_scope,
            redirect,
            pair,
            client,
            code,
            tokens,
            ..
        } = self;
        let mut state = State {
            version: 2,
            issuer,
            route_kind,
            grant_scope,
            redirect,
            pair,
            clients: Vec::new(),
            codes: Vec::new(),
            tokens: Vec::new(),
        };
        let Some(client) = client else {
            validate_state(&state)?;
            return Ok(state);
        };
        let client_id = client.id.clone();
        let manual = client.manual;
        state.clients.push(client);
        if let Some(code) = code {
            state.codes.push(CodeRecord {
                client_id: client_id.clone(),
                hash: code.hash,
                challenge: code.challenge,
                redirect: code.redirect,
                until: code.until,
            });
        }
        if let Some(tokens) = tokens {
            let paired_at =
                if valid_time(tokens.access_until) && tokens.access_until >= ACCESS_TTL_MS {
                    tokens.access_until - ACCESS_TTL_MS
                } else {
                    0
                };
            state.tokens.push(TokenRecord {
                client_id: client_id.clone(),
                access: tokens.access,
                access_until: tokens.access_until,
                refresh: tokens.refresh,
                refresh_until: tokens.refresh_until,
                paired_at,
                last_used: 0,
            });
        }
        if manual && state.tokens.is_empty() {
            if let Some(pair) = state.pair.as_mut() {
                pair.pending_client = Some(client_id);
            }
        }
        validate_state(&state)?;
        Ok(state)
    }
}

fn parse_state(bytes: &[u8]) -> Result<State, StateError> {
    let probe: VersionProbe = serde_json::from_slice(bytes).map_err(|_| StateError::Malformed)?;
    match probe.version {
        1 => {
            let v1: StateV1 = serde_json::from_slice(bytes).map_err(|_| StateError::Malformed)?;
            v1.into_v2()
        }
        2 => {
            let state: State = serde_json::from_slice(bytes).map_err(|_| StateError::Malformed)?;
            validate_state(&state)?;
            Ok(state)
        }
        _ => Err(StateError::VersionUnsupported),
    }
}

fn validate_state(state: &State) -> Result<(), StateError> {
    if state.version != 2 {
        return Err(StateError::VersionUnsupported);
    }
    if state.clients.len() > MAX_CLIENTS
        || state.codes.len() > MAX_CLIENTS
        || state.tokens.len() > MAX_ACCOUNTS
    {
        return Err(StateError::Malformed);
    }
    let mut client_ids = BTreeSet::new();
    for client in &state.clients {
        if !client_ids.insert(client.id.as_str()) {
            return Err(StateError::Malformed);
        }
    }
    let mut code_clients = BTreeSet::new();
    for code in &state.codes {
        if !client_ids.contains(code.client_id.as_str())
            || !code_clients.insert(code.client_id.as_str())
        {
            return Err(StateError::Malformed);
        }
    }
    let mut token_clients = BTreeSet::new();
    for tokens in &state.tokens {
        if !client_ids.contains(tokens.client_id.as_str())
            || !token_clients.insert(tokens.client_id.as_str())
        {
            return Err(StateError::Malformed);
        }
    }
    if let Some(pending) = state
        .pair
        .as_ref()
        .and_then(|pair| pair.pending_client.as_deref())
    {
        let Some(client) = state.clients.iter().find(|client| client.id == pending) else {
            return Err(StateError::Malformed);
        };
        if !client.manual {
            return Err(StateError::Malformed);
        }
    }
    Ok(())
}

/// Validate origin and previous immutable grant before a native owner can
/// stage an explicit same-route re-pair; never surface stored secret material.
pub(crate) fn tailscale_regrant_source(bytes: &[u8], issuer: &str, prior_grant: &str) -> bool {
    bytes.len() <= STATE_MAX_BYTES
        && parse_state(bytes).is_ok_and(|s| {
            s.issuer == issuer
                && s.route_kind == RouteKind::Tailscale.as_str()
                && s.redirect.is_none()
                && s.grant_scope.as_deref() == Some(prior_grant)
        })
}

#[derive(Clone, Eq, PartialEq)]
pub struct ClientCredentials {
    pub client_id: String,
    pub client_secret: String,
}

#[derive(Clone, Eq, PartialEq)]
pub struct Armed {
    pub pin: String,
    pub client: Option<ClientCredentials>,
}

impl fmt::Debug for Armed {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("Armed").finish_non_exhaustive()
    }
}
impl fmt::Debug for ClientCredentials {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ClientCredentials")
            .finish_non_exhaustive()
    }
}

/// Opaque, process-local CAS witness. Not serializable; contains no usable credential.
#[derive(Clone)]
pub struct PendingPairTicket {
    instance: std::sync::Weak<AtomicU64>,
    presentation_hint: Arc<AtomicU8>,
    presentation_deadline: std::time::Instant,
    clock: Clock,
    epoch: u64,
    id: String,
    secret_digest: String,
    pin_digest: String,
    until: u64,
}
impl PendingPairTicket {
    #[must_use]
    pub fn expires_at_ms(&self) -> u64 {
        self.until
    }

    /// Only a bound for keeping an already-open native sheet on screen while
    /// the host is busy. Never evidence authorizing a copy or replacement.
    #[must_use]
    pub fn may_wait_for_presentation(&self) -> bool {
        std::time::Instant::now() < self.presentation_deadline
            && (self.clock)() < self.until
            && self.presentation_hint.load(Ordering::Acquire) != u8::MAX
            && self
                .instance
                .upgrade()
                .is_some_and(|epoch| epoch.load(Ordering::Acquire) == self.epoch)
    }

    /// Only fixed, local-owner text, never values supplied by a remote client.
    #[must_use]
    pub fn authorization_hint(&self) -> &'static str {
        if self
            .instance
            .upgrade()
            .is_none_or(|epoch| epoch.load(Ordering::Acquire) != self.epoch)
        {
            return "";
        }
        match self.presentation_hint.load(Ordering::Relaxed) {
            1 => {
                "Gemini sent a different client ID. Copy the ID and secret from this same set into the same Gemini app."
            }
            2 => {
                "The authorization request has no valid S256 PKCE challenge. A new PIN will not fix that request."
            }
            3 => "The approval PIN did not match. Copy the PIN for this same app.",
            _ => "",
        }
    }

    fn same(&self, rhs: &Self) -> bool {
        self.instance.ptr_eq(&rhs.instance)
            && self.epoch == rhs.epoch
            && self.until == rhs.until
            && self.id == rhs.id
            && self.secret_digest == rhs.secret_digest
            && self.pin_digest == rhs.pin_digest
    }
}

#[derive(Default)]
struct VolatilePair {
    bundle: Option<(PendingPairTicket, Armed, std::time::Instant)>,
    reaper_started: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegisteredClient {
    pub client_id: String,
    pub client_secret: String,
    pub auth_method: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AuthRequest {
    pub response_type: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub code_challenge_method: String,
    pub state: String,
    pub resource: Option<String>,
}

impl AuthRequest {
    #[must_use]
    pub fn resource_or_default<'a>(&'a self, audience: &'a str) -> &'a str {
        self.resource.as_deref().unwrap_or(audience)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AuthInspection {
    pub window_active: bool,
    pub client_matches: bool,
    pub callback_matches: bool,
    pub pkce_shape: bool,
    pub resource_matches: bool,
    pub state_valid: bool,
}

impl AuthInspection {
    #[must_use]
    pub const fn all(self) -> bool {
        self.window_active
            && self.client_matches
            && self.callback_matches
            && self.pkce_shape
            && self.resource_matches
            && self.state_valid
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExchangeRequest {
    pub client_id: String,
    pub client_secret: String,
    pub auth_method: String,
    pub code: String,
    pub verifier: String,
    pub redirect_uri: String,
    pub resource: Option<String>,
}

impl ExchangeRequest {
    #[must_use]
    pub fn resource_or_default<'a>(&'a self, audience: &'a str) -> &'a str {
        self.resource.as_deref().unwrap_or(audience)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefreshRequest {
    pub client_id: String,
    pub client_secret: String,
    pub auth_method: String,
    pub token: String,
    pub resource: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct TokenResponse {
    pub token_type: &'static str,
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: u64,
    pub scope: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VerifyStatus {
    Valid,
    AccessExpired,
    RefreshExpired,
    Invalid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PairingStatus {
    pub paired: bool,
    pub has_tokens: bool,
    pub resumable: bool,
    pub access_active: bool,
    pub refresh_active: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct PairedAccount {
    pub account_id: String,
    pub client_id_prefix: String,
    pub paired_at: u64,
    pub last_used: u64,
    pub access_active: bool,
    pub refresh_active: bool,
}

fn safe_token(value: &str) -> bool {
    value.len() == 43
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn valid_time(value: u64) -> bool {
    value > 0 && value <= MAX_SAFE_INT
}

fn active(until: u64, now: u64) -> bool {
    valid_time(until) && now < until
}

fn valid_state(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 4096
        && value.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
}

fn valid_verifier(value: &str) -> bool {
    (43..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'~' | b'-'))
}

fn find_client<'a>(state: &'a State, client_id: &str) -> Option<&'a ClientRecord> {
    state.clients.iter().find(|client| client.id == client_id)
}

fn find_client_mut<'a>(state: &'a mut State, client_id: &str) -> Option<&'a mut ClientRecord> {
    state
        .clients
        .iter_mut()
        .find(|client| client.id == client_id)
}

fn client_ready_record(client: &ClientRecord) -> bool {
    safe_token(&client.id) && safe_token(&client.secret)
}

fn has_tokens(state: &State, client_id: &str) -> bool {
    state
        .tokens
        .iter()
        .any(|tokens| tokens.client_id == client_id)
}

fn account_tokens_complete(client: &ClientRecord, tokens: &TokenRecord) -> bool {
    client_ready_record(client)
        && tokens.client_id == client.id
        && safe_token(&tokens.access)
        && safe_token(&tokens.refresh)
        && valid_time(tokens.access_until)
        && valid_time(tokens.refresh_until)
        && tokens.access_until <= tokens.refresh_until
}

fn window_open(state: &State, now: u64) -> bool {
    state.tokens.len() < MAX_ACCOUNTS
        && state
            .pair
            .as_ref()
            .is_some_and(|pair| safe_token(&pair.pin) && active(pair.until, now) && pair.tries < 5)
}

fn resumable(state: &State, now: u64) -> bool {
    state.tokens.iter().any(|tokens| {
        find_client(state, &tokens.client_id).is_some_and(|client| {
            account_tokens_complete(client, tokens) && active(tokens.refresh_until, now)
        })
    })
}

fn prune_unpaired_clients(state: &mut State, now: u64) {
    // A live pairing window may hold several clients that registered before
    // any of them authorized. Keep all of them until the window expires or
    // the owner explicitly replaces it; MAX_CLIENTS still bounds the list.
    if window_open(state, now) {
        return;
    }
    let pending = state
        .pair
        .as_ref()
        .and_then(|pair| pair.pending_client.clone());
    let keep: BTreeSet<String> = state
        .tokens
        .iter()
        .map(|tokens| tokens.client_id.clone())
        .chain(state.codes.iter().map(|code| code.client_id.clone()))
        .chain(pending)
        .collect();
    state.clients.retain(|client| keep.contains(&client.id));
}

fn fresh_manual_client<'a>(state: &'a State) -> Option<&'a ClientRecord> {
    let pending = state.pair.as_ref()?.pending_client.as_deref()?;
    let client = find_client(state, pending)?;
    (client.manual && !has_tokens(state, &client.id)).then_some(client)
}

fn has_manual_client(state: &State) -> bool {
    let pending = state
        .pair
        .as_ref()
        .and_then(|pair| pair.pending_client.as_deref());
    state.clients.iter().any(|client| {
        client.manual
            && (has_tokens(state, &client.id)
                || state.codes.iter().any(|code| code.client_id == client.id)
                || pending == Some(client.id.as_str()))
    })
}

fn remove_client_credentials(state: &mut State, client_id: &str) -> bool {
    let before_codes = state.codes.len();
    let before_tokens = state.tokens.len();
    state.codes.retain(|code| code.client_id != client_id);
    state.tokens.retain(|tokens| tokens.client_id != client_id);
    let mut changed = state.codes.len() != before_codes || state.tokens.len() != before_tokens;
    if state
        .pair
        .as_ref()
        .and_then(|pair| pair.pending_client.as_deref())
        == Some(client_id)
    {
        if let Some(pair) = state.pair.as_mut() {
            pair.pending_client = None;
        }
        changed = true;
    }
    changed
}

fn pin_digest(style: PinStyle, pin: &str) -> String {
    if pin.len() > PIN_MAX_BYTES {
        return String::new();
    }
    match style {
        PinStyle::Opaque => digest_b64(pin.as_bytes()),
        PinStyle::Grouped => normalize_grouped_pin(pin)
            .map(|normalized| digest_b64(normalized.as_bytes()))
            .unwrap_or_default(),
    }
}

fn is_client(state: &State, client_id: &str, secret: &str, auth_method: &str) -> bool {
    let Some(client) = find_client(state, client_id) else {
        return false;
    };
    let method_ok = auth_method == client.auth_method
        || (client.manual && matches!(auth_method, "client_secret_basic" | "client_secret_post"));
    method_ok
        && ct_eq(
            client.secret.as_bytes(),
            digest_b64(secret.as_bytes()).as_bytes(),
        )
}

/// Creates the state directory and restricts it to the current user.
///
/// On Unix the directory is `0700` and files are created `0600`. On Windows
/// the directory DACL is replaced with a single inheriting ACE for the
/// current user, so files created inside inherit a user-only ACL. A marker
/// avoids repeating the `icacls` call on every restart.
pub fn ensure_private_dir(dir: &Path) -> Result<(), StateError> {
    fs::create_dir_all(dir).map_err(|_| StateError::Io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|_| StateError::Io)?;
    }
    #[cfg(windows)]
    {
        let marker = dir.join(".comgu-private");
        if !marker.is_file() {
            let user = std::env::var("USERNAME").map_err(|_| StateError::Io)?;
            if user.is_empty() {
                return Err(StateError::Io);
            }
            let status = std::process::Command::new("icacls")
                .arg(dir)
                .arg("/inheritance:r")
                .arg("/grant:r")
                .arg(format!("{user}:(OI)(CI)F"))
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map_err(|_| StateError::Io)?;
            if !status.success() {
                return Err(StateError::Io);
            }
            fs::write(&marker, b"private\n").map_err(|_| StateError::Io)?;
        }
    }
    Ok(())
}

/// Atomically replaces `path` with `bytes`, creating the temporary file with
/// owner-only permissions before the rename.
pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> Result<(), StateError> {
    let parent = path.parent().ok_or(StateError::Io)?;
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or(StateError::Io)?;
    let mut suffix = [0_u8; 8];
    random_bytes(&mut suffix).map_err(|_| StateError::Crypto)?;
    let tmp = parent.join(format!(".{name}.{}.tmp", crate::crypto::hex(&suffix)));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp).map_err(|_| StateError::Io)?;
    let result = (|| -> Result<(), StateError> {
        file.write_all(bytes).map_err(|_| StateError::Io)?;
        file.sync_all().map_err(|_| StateError::Io)?;
        drop(file);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))
                .map_err(|_| StateError::Io)?;
        }
        fs::rename(&tmp, path).map_err(|_| StateError::Io)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Reads at most `limit` bytes from `path`; `Ok(None)` when missing.
pub fn read_bounded(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, StateError> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(StateError::Io),
    };
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        let read = file.read(&mut chunk).map_err(|_| StateError::Io)?;
        if read == 0 {
            break;
        }
        if buffer.len() + read > limit {
            return Err(StateError::TooLarge);
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    Ok(Some(buffer))
}

/// A host-approved immutable authority fingerprint and its live revocation check.
#[derive(Clone)]
pub struct PairingGrant {
    digest: [u8; 32],
    current: Arc<dyn Fn() -> bool + Send + Sync>,
}
impl PairingGrant {
    pub fn new(digest: [u8; 32], current: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self {
            digest,
            current: Arc::new(current),
        }
    }

    #[must_use]
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }

    #[must_use]
    pub fn is_current(&self) -> bool {
        (self.current)()
    }
}

/// Durable pairing state bound to one issuer, route kind, and workspace grant.
pub struct PairingStore {
    path: PathBuf,
    issuer: String,
    route_kind: RouteKind,
    grant_scope: String,
    grant: PairingGrant,
    owner_private: bool,
    owner_records: Option<Arc<dyn crate::HostedOwnerRecords>>,
    pin_style: PinStyle,
    clock: Clock,
    // One transaction gate for ALL owner and HTTP pairing mutations. A
    // revoke announces its epoch before waiting for an older writer, then
    // durably blanks state under this same gate.
    mutation: Mutex<()>,
    // Global revocation epoch: retires proxy proofs, tokens and monitored
    // jobs. Pairing-window re-arms must not advance it.
    revoke_epoch: Arc<AtomicU64>,
    // Pairing-window generation: retires only pairing requests and tickets
    // so adding an account never cancels existing accounts' running work.
    pairing_epoch: Arc<AtomicU64>,
    revoke_failed: AtomicBool,
    volatile_pair: Arc<Mutex<VolatilePair>>,
}

impl fmt::Debug for PairingStore {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("PairingStore")
            .field("route_kind", &self.route_kind)
            .field("pin_style", &self.pin_style)
            .finish_non_exhaustive()
    }
}

impl PairingStore {
    #[must_use]
    pub fn new(
        path: PathBuf,
        issuer: impl Into<String>,
        route_kind: RouteKind,
        grant: PairingGrant,
        pin_style: PinStyle,
        clock: Clock,
    ) -> Self {
        Self {
            path,
            issuer: issuer.into(),
            grant_scope: crate::crypto::hex(&grant.digest),
            grant,
            owner_private: false,
            owner_records: None,
            route_kind,
            pin_style,
            clock,
            mutation: Mutex::new(()),
            revoke_epoch: Arc::new(AtomicU64::new(0)),
            pairing_epoch: Arc::new(AtomicU64::new(0)),
            revoke_failed: AtomicBool::new(false),
            volatile_pair: Default::default(),
        }
    }

    pub(crate) fn with_owner_private(mut self) -> Self {
        self.owner_private = true;
        self
    }

    pub(crate) fn with_owner_records(
        mut self,
        records: Arc<dyn crate::HostedOwnerRecords>,
    ) -> Self {
        self.owner_private = true;
        self.path
            .set_file_name(crate::HostedOwnerRecord::Pairing.private_file_name());
        self.owner_records = Some(records);
        self
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn exists(&self) -> bool {
        if let Some(records) = &self.owner_records {
            records
                .read(crate::HostedOwnerRecord::Pairing)
                .is_ok_and(|state| state.is_some())
        } else {
            self.path.is_file()
        }
    }

    #[must_use]
    pub fn audience(&self) -> String {
        format!("{}/mcp", self.issuer)
    }

    fn now(&self) -> u64 {
        (self.clock)()
    }

    fn load(&self) -> Result<State, StateError> {
        let bytes = if let Some(records) = &self.owner_records {
            records.read(crate::HostedOwnerRecord::Pairing)
        } else if self.owner_private {
            crate::owned_state::read(&self.path, STATE_MAX_BYTES)
        } else {
            read_bounded(&self.path, STATE_MAX_BYTES)
        }?;
        let Some(bytes) = bytes else {
            return Ok(State::blank(
                &self.issuer,
                self.route_kind,
                &self.grant_scope,
            ));
        };
        if bytes.len() > STATE_MAX_BYTES {
            return Err(StateError::TooLarge);
        }
        let state = parse_state(&bytes)?;
        if state.issuer != self.issuer {
            return Err(StateError::IssuerMismatch);
        }
        if state.route_kind != self.route_kind.as_str() {
            return Err(StateError::RouteMismatch);
        }
        if state.redirect.is_some() {
            return Err(StateError::Malformed);
        }
        if state.grant_scope.as_deref() != Some(&self.grant_scope) {
            return Err(StateError::GrantMismatch);
        }
        Ok(state)
    }

    /// Called before binding the single profile-owned listener. Never copy a
    /// PIN, client, authorization code, or token from an old grant. Persist
    /// the reset even if nobody pairs, so switching back cannot resurrect it.
    pub(crate) fn prepare_grant(&self) -> Result<bool, StateError> {
        match self.load() {
            Ok(_) => Ok(false),
            Err(StateError::GrantMismatch) => self.revoke().map(|()| true),
            Err(error) => Err(error),
        }
    }

    fn save(&self, state: &State) -> Result<(), StateError> {
        let bytes = serde_json::to_vec(state).map_err(|_| StateError::Malformed)?;
        if bytes.len() > STATE_MAX_BYTES {
            return Err(StateError::TooLarge);
        }
        if let Some(records) = &self.owner_records {
            records.replace(crate::HostedOwnerRecord::Pairing, &bytes)
        } else if self.owner_private {
            crate::owned_state::write(&self.path, &bytes)
        } else {
            write_private_atomic(&self.path, &bytes)
        }
    }

    /// The same immutable host-owned grant used for pairing, tokens and
    /// proxy dispatch. Public ingress proof must not outlive it either.
    pub(crate) fn grant_current(&self) -> bool {
        self.grant.is_current()
    }

    pub(crate) fn revocation_epoch(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.revoke_epoch)
    }

    fn current_epoch(&self) -> u64 {
        self.revoke_epoch.load(Ordering::Acquire)
    }

    pub(crate) fn current_pairing_epoch(&self) -> u64 {
        self.pairing_epoch.load(Ordering::Acquire)
    }

    pub(crate) fn epoch_current(&self, epoch: u64) -> bool {
        epoch & 1 == 0
            && !self.revoke_failed.load(Ordering::Acquire)
            && self.current_epoch() == epoch
    }

    pub(crate) fn pairing_epoch_current(&self, epoch: u64) -> bool {
        epoch & 1 == 0
            && !self.revoke_failed.load(Ordering::Acquire)
            && self.current_pairing_epoch() == epoch
    }

    // Capture the expected epoch BEFORE queueing for this gate. An owner
    // revoke/rearm cannot let an old request adopt a newly armed window.
    fn begin_mutation(
        &self,
        epoch: u64,
        rejection: Rejection,
    ) -> Result<MutexGuard<'_, ()>, Failure> {
        if !self.epoch_current(epoch) {
            return Err(rejection.into());
        }
        let guard = self.mutation.lock().map_err(|_| StateError::Io)?;
        if !self.epoch_current(epoch) {
            return Err(rejection.into());
        }
        Ok(guard)
    }

    fn begin_pairing_mutation(
        &self,
        epoch: u64,
        rejection: Rejection,
    ) -> Result<MutexGuard<'_, ()>, Failure> {
        if !self.pairing_epoch_current(epoch) {
            return Err(rejection.into());
        }
        let guard = self.mutation.lock().map_err(|_| StateError::Io)?;
        if !self.pairing_epoch_current(epoch) {
            return Err(rejection.into());
        }
        Ok(guard)
    }

    // The caller holds the transaction gate. Check current owner authority
    // and exact epoch before writing and recheck the epoch afterwards. If
    // revoke starts during the atomic write, it waits for this guard, then
    // blanks even the just-written state before returning to its caller.
    fn save_current(&self, state: &State, epoch: u64, rejection: Rejection) -> Result<(), Failure> {
        if !self.epoch_current(epoch) || !self.grant.is_current() || !self.epoch_current(epoch) {
            return Err(rejection.into());
        }
        self.save(state)?;
        if !self.epoch_current(epoch) || !self.grant.is_current() || !self.epoch_current(epoch) {
            return Err(rejection.into());
        }
        Ok(())
    }

    fn save_current_pairing(
        &self,
        state: &State,
        epoch: u64,
        rejection: Rejection,
    ) -> Result<(), Failure> {
        if !self.pairing_epoch_current(epoch)
            || !self.grant.is_current()
            || !self.pairing_epoch_current(epoch)
        {
            return Err(rejection.into());
        }
        self.save(state)?;
        if !self.pairing_epoch_current(epoch)
            || !self.grant.is_current()
            || !self.pairing_epoch_current(epoch)
        {
            return Err(rejection.into());
        }
        Ok(())
    }

    // Same immutable grant and retained predicate, not a digest-collision or
    // another independently constructed policy callback.
    pub(crate) fn matches_grant(&self, grant: &PairingGrant) -> bool {
        self.grant.digest == grant.digest && Arc::ptr_eq(&self.grant.current, &grant.current)
    }

    pub fn can_resume(&self) -> Result<bool, StateError> {
        let epoch = self.current_epoch();
        let state = self.load()?;
        Ok(resumable(&state, self.now()) && self.grant.is_current() && self.epoch_current(epoch))
    }

    pub fn paired(&self) -> Result<bool, StateError> {
        let epoch = self.current_epoch();
        Ok(!self.load()?.tokens.is_empty() && self.grant.is_current() && self.epoch_current(epoch))
    }

    pub fn status(&self) -> Result<PairingStatus, StateError> {
        let epoch = self.current_epoch();
        let state = self.load()?;
        let now = self.now();
        if !self.grant.is_current() || !self.epoch_current(epoch) {
            return Ok(PairingStatus {
                paired: false,
                has_tokens: false,
                resumable: false,
                access_active: false,
                refresh_active: false,
            });
        }
        let mut access_active = false;
        let mut refresh_active = false;
        for tokens in &state.tokens {
            if let Some(client) = find_client(&state, &tokens.client_id)
                && account_tokens_complete(client, tokens)
            {
                access_active |= active(tokens.access_until, now);
                refresh_active |= active(tokens.refresh_until, now);
            }
        }
        Ok(PairingStatus {
            paired: !state.tokens.is_empty(),
            has_tokens: !state.tokens.is_empty(),
            resumable: resumable(&state, now),
            access_active,
            refresh_active,
        })
    }

    pub fn accounts(&self) -> Result<Vec<PairedAccount>, StateError> {
        let epoch = self.current_epoch();
        let state = self.load()?;
        let now = self.now();
        if !self.grant.is_current() || !self.epoch_current(epoch) {
            return Ok(Vec::new());
        }
        let mut accounts: Vec<PairedAccount> = state
            .tokens
            .iter()
            .filter_map(|tokens| {
                let client = find_client(&state, &tokens.client_id)?;
                if !account_tokens_complete(client, tokens) {
                    return None;
                }
                Some(PairedAccount {
                    account_id: digest_hex(client.id.as_bytes()),
                    client_id_prefix: client.id.chars().take(8).collect(),
                    paired_at: tokens.paired_at,
                    last_used: tokens.last_used,
                    access_active: active(tokens.access_until, now),
                    refresh_active: active(tokens.refresh_until, now),
                })
            })
            .collect();
        accounts.sort_by(|left, right| {
            left.paired_at
                .cmp(&right.paired_at)
                .then_with(|| left.account_id.cmp(&right.account_id))
        });
        Ok(accounts)
    }

    pub fn revoke_client(&self, client_id: &str) -> Result<bool, Failure> {
        let epoch = self.current_epoch();
        let _mutation = self.begin_mutation(epoch, Rejection::NotPaired)?;
        let mut state = self.load()?;
        let changed = remove_client_credentials(&mut state, client_id);
        if changed {
            self.save_current(&state, epoch, Rejection::NotPaired)?;
        }
        Ok(changed)
    }

    pub fn revoke_account(&self, account_id: &str) -> Result<bool, Failure> {
        if account_id.len() != 64
            || !account_id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(Rejection::InvalidRequest.into());
        }
        let epoch = self.current_epoch();
        let _mutation = self.begin_mutation(epoch, Rejection::NotPaired)?;
        let mut state = self.load()?;
        let Some(client_id) = state
            .clients
            .iter()
            .find(|client| digest_hex(client.id.as_bytes()) == account_id)
            .map(|client| client.id.clone())
        else {
            return Ok(false);
        };
        let changed = remove_client_credentials(&mut state, &client_id);
        if changed {
            self.save_current(&state, epoch, Rejection::NotPaired)?;
        }
        Ok(changed)
    }

    fn ticket(&self, state: &State, epoch: u64) -> Option<PendingPairTicket> {
        if !window_open(state, self.now())
            || !self.grant.is_current()
            || !self.pairing_epoch_current(epoch)
        {
            return None;
        }
        let client = fresh_manual_client(state)?;
        if !client_ready_record(client) {
            return None;
        }
        let pair = state.pair.as_ref()?;
        Some(PendingPairTicket {
            instance: Arc::downgrade(&self.pairing_epoch),
            presentation_hint: Arc::new(AtomicU8::new(0)),
            presentation_deadline: std::time::Instant::now()
                + std::time::Duration::from_millis(
                    pair.until.saturating_sub(self.now()).min(PAIR_TTL_MS),
                ),
            clock: Arc::clone(&self.clock),
            epoch,
            id: client.id.clone(),
            secret_digest: client.secret.clone(),
            pin_digest: pair.pin.clone(),
            until: pair.until,
        })
    }

    /// Returns only a native witness for Replace confirmation. The durable store, not
    /// a WebView-supplied clock, ID or cached URL, is authoritative for each observation.
    pub fn pending_pair_ticket(&self) -> Result<Option<PendingPairTicket>, Failure> {
        let epoch = self.current_pairing_epoch();
        let _guard = self.begin_pairing_mutation(epoch, Rejection::WindowInactive)?;
        Ok(self.ticket(&self.load()?, epoch))
    }

    /// Remaining lifetime of this exact durable generation. Clamp to the original
    /// monotonic deadline as well, so moving the OS clock back never extends a PIN.
    pub fn pending_pair_remaining_ms(&self, expected: &PendingPairTicket) -> Option<u64> {
        let epoch = self.current_pairing_epoch();
        let _guard = self
            .begin_pairing_mutation(epoch, Rejection::WindowInactive)
            .ok()?;
        let stamp = self.ticket(&self.load().ok()?, epoch)?;
        if !stamp.same(expected) {
            return None;
        }
        let held = self.volatile_pair.lock().ok()?;
        let (cached, _, end) = held.bundle.as_ref()?;
        if !cached.same(&stamp) {
            return None;
        }
        let mono = u64::try_from(
            end.saturating_duration_since(std::time::Instant::now())
                .as_millis(),
        )
        .ok()?;
        let remaining = mono.min(stamp.until.saturating_sub(self.now()));
        (remaining > 0).then_some(remaining)
    }

    pub(crate) fn note_authorize_rejection(&self, epoch: u64, reason: Rejection) {
        let hint = match reason {
            Rejection::ClientMismatch => 1,
            Rejection::PkceShape => 2,
            Rejection::PinInvalid => 3,
            _ => return,
        };
        if let Ok(slot) = self.volatile_pair.lock()
            && let Some((ticket, _, _)) = slot.bundle.as_ref()
            && ticket.epoch == epoch
            && self.pairing_epoch_current(epoch)
        {
            ticket.presentation_hint.store(hint, Ordering::Relaxed);
        }
    }

    pub(crate) fn note_authorize_accepted(&self, epoch: u64, client_id: &str) {
        if let Ok(slot) = self.volatile_pair.lock()
            && let Some((ticket, _, _)) = slot.bundle.as_ref()
            && ticket.epoch == epoch
            && ticket.id == client_id
            && self.pairing_epoch_current(epoch)
        {
            ticket.presentation_hint.store(0, Ordering::Relaxed);
        }
    }

    pub(crate) fn clear_pair_details(&self) {
        if let Some((ticket, _, _)) = self
            .volatile_pair
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .bundle
            .take()
        {
            ticket.presentation_hint.store(u8::MAX, Ordering::Release);
        }
    }

    // A single bounded worker per live window/store, including after the window is dismissed.
    // It owns neither the store nor any credential value while waiting.
    fn remember_pair(&self, ticket: PendingPairTicket, armed: &Armed) -> Result<(), Failure> {
        let mut held = self.volatile_pair.lock().map_err(|_| StateError::Io)?;
        let deadline = ticket.presentation_deadline;
        if let Some((old, _, _)) = held.bundle.replace((ticket, armed.clone(), deadline)) {
            old.presentation_hint.store(u8::MAX, Ordering::Release);
        }
        if !held.reaper_started {
            let weak = Arc::downgrade(&self.volatile_pair);
            let clock = Arc::clone(&self.clock);
            let grant = self.grant.clone();
            std::thread::Builder::new()
                .name("comgu-pair-expiry".into())
                .spawn(move || {
                    loop {
                        std::thread::sleep(std::time::Duration::from_millis(250));
                        let Some(cache) = weak.upgrade() else {
                            break;
                        };
                        let grant_current = grant.is_current();
                        let mut slot = cache.lock().unwrap_or_else(|p| p.into_inner());
                        if !grant_current
                            || slot.bundle.as_ref().is_none_or(|(stamp, _, end)| {
                                clock() >= stamp.until || std::time::Instant::now() >= *end
                            })
                        {
                            if let Some((ticket, _, _)) = slot.bundle.take() {
                                ticket.presentation_hint.store(u8::MAX, Ordering::Release);
                            }
                            slot.reaper_started = false;
                            break;
                        }
                    }
                })
                .map_err(|_| StateError::Io)?;
            held.reaper_started = true;
        }
        Ok(())
    }

    /// View/Create is idempotent. A live durable record without this process's
    /// original bundle cannot be recovered: only an explicitly confirmed exact
    /// generation can be replaced, never a concurrent later generation.
    pub fn owner_pair(
        &self,
        replace: Option<&PendingPairTicket>,
    ) -> Result<(Armed, PendingPairTicket), Failure> {
        let epoch = self.current_pairing_epoch();
        let _guard = self.begin_pairing_mutation(epoch, Rejection::WindowInactive)?;
        let state = self.load()?;
        let now = self.now();
        let current = self.ticket(&state, epoch);
        match (replace, current) {
            (Some(expected), Some(now)) if now.same(expected) => {}
            (Some(_), _) => return Err(Rejection::WindowInactive.into()),
            (None, Some(now)) => {
                let held = self.volatile_pair.lock().map_err(|_| StateError::Io)?;
                let (cached, armed, _) = held
                    .bundle
                    .as_ref()
                    .filter(|(saved, armed, end)| {
                        saved.same(&now)
                            && *end > std::time::Instant::now()
                            && pin_digest(self.pin_style, &armed.pin) == now.pin_digest
                            && armed.client.as_ref().is_some_and(|c| {
                                c.client_id == now.id
                                    && digest_b64(c.client_secret.as_bytes()) == now.secret_digest
                            })
                    })
                    .ok_or(Rejection::WindowInactive)?;
                return Ok((armed.clone(), cached.clone()));
            }
            (None, None) if window_open(&state, now) && has_manual_client(&state) => {
                // A manual window whose pending client already exchanged can
                // add another manual account with the same PIN while the
                // original bundle is live. A DCR-only window falls through to
                // a fresh manual window below.
                let pin = {
                    let held = self.volatile_pair.lock().map_err(|_| StateError::Io)?;
                    let (_, armed, _) = held
                        .bundle
                        .as_ref()
                        .filter(|(saved, armed, end)| {
                            saved.epoch == epoch
                                && state.pair.as_ref().is_some_and(|pair| {
                                    saved.until == pair.until
                                        && pin_digest(self.pin_style, &armed.pin) == pair.pin
                                })
                                && *end > std::time::Instant::now()
                                && armed.client.is_some()
                        })
                        .ok_or(Rejection::WindowInactive)?;
                    armed.pin.clone()
                };
                let mut next = state;
                prune_unpaired_clients(&mut next, now);
                if next.clients.len() >= MAX_CLIENTS {
                    return Err(Rejection::AccountLimit.into());
                }
                let client_id = opaque_token()?;
                let client_secret = opaque_token()?;
                next.clients.push(ClientRecord {
                    id: client_id.clone(),
                    secret: digest_b64(client_secret.as_bytes()),
                    auth_method: "client_secret_basic".to_owned(),
                    manual: true,
                    redirects: Vec::new(),
                });
                if let Some(pair) = next.pair.as_mut() {
                    pair.pending_client = Some(client_id.clone());
                }
                self.save_current_pairing(&next, epoch, Rejection::WindowInactive)?;
                let armed = Armed {
                    pin,
                    client: Some(ClientCredentials {
                        client_id,
                        client_secret,
                    }),
                };
                let stamp = self
                    .ticket(&self.load()?, epoch)
                    .ok_or(Rejection::WindowInactive)?;
                self.remember_pair(stamp.clone(), &armed)?;
                return Ok((armed, stamp));
            }
            _ => {}
        }
        let armed = self.arm_locked(true, epoch)?;
        let stamp = self
            .ticket(&self.load()?, epoch + 2)
            .ok_or(Rejection::WindowInactive)?;
        self.remember_pair(stamp.clone(), &armed)?;
        Ok((armed, stamp))
    }

    pub fn arm(&self, manual: bool) -> Result<Armed, Failure> {
        if manual {
            return self.owner_pair(None).map(|(pair, _)| pair);
        }
        let epoch = self.current_pairing_epoch();
        let _mutation = self.begin_pairing_mutation(epoch, Rejection::WindowInactive)?;
        if self.ticket(&self.load()?, epoch).is_some() {
            return Err(Rejection::WindowInactive.into());
        }
        self.arm_locked(manual, epoch)
    }

    fn arm_locked(&self, manual: bool, epoch: u64) -> Result<Armed, Failure> {
        if epoch >= u64::MAX - 1 {
            return Err(StateError::Io.into());
        }
        let now = self.now();
        if !(self.grant.current)() {
            return Err(Rejection::WindowInactive.into());
        }
        let mut state = self.load()?;
        if state.tokens.len() >= MAX_ACCOUNTS {
            return Err(Rejection::AccountLimit.into());
        }
        let pin = match self.pin_style {
            PinStyle::Opaque => opaque_token()?,
            PinStyle::Grouped => grouped_pin()?,
        };
        state.codes.clear();
        state.pair = None;
        prune_unpaired_clients(&mut state, now);
        state.pair = Some(PairWindow {
            pin: pin_digest(self.pin_style, &pin),
            until: now + PAIR_TTL_MS,
            tries: 0,
            pending_client: None,
        });
        if state.clients.len() >= MAX_CLIENTS {
            return Err(Rejection::AccountLimit.into());
        }
        let mut client = None;
        if manual {
            let client_id = opaque_token()?;
            let client_secret = opaque_token()?;
            state.clients.push(ClientRecord {
                id: client_id.clone(),
                secret: digest_b64(client_secret.as_bytes()),
                auth_method: "client_secret_basic".to_owned(),
                manual: true,
                redirects: Vec::new(),
            });
            if let Some(pair) = state.pair.as_mut() {
                pair.pending_client = Some(client_id.clone());
            }
            client = Some(ClientCredentials {
                client_id,
                client_secret,
            });
        }
        self.save_current_pairing(&state, epoch, Rejection::WindowInactive)?;
        // Re-arming is a new intentional pairing window, including when
        // the old window had no tokens. Retire pairing requests queued under
        // the earlier window without retiring existing accounts' request or
        // job lifetimes.
        self.pairing_epoch
            .compare_exchange(epoch, epoch + 2, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Rejection::WindowInactive)?;
        Ok(Armed { pin, client })
    }

    pub fn register(
        &self,
        redirects: &[String],
        auth_method: &str,
    ) -> Result<RegisteredClient, Failure> {
        self.register_at_epoch(redirects, auth_method, self.current_pairing_epoch())
    }

    pub(crate) fn register_at_epoch(
        &self,
        redirects: &[String],
        auth_method: &str,
        epoch: u64,
    ) -> Result<RegisteredClient, Failure> {
        let _mutation = self.begin_pairing_mutation(epoch, Rejection::WindowInactive)?;
        let now = self.now();
        let mut state = self.load()?;
        if state.tokens.len() >= MAX_ACCOUNTS {
            return Err(Rejection::AccountLimit.into());
        }
        if !window_open(&state, now) {
            return Err(Rejection::WindowInactive.into());
        }
        if redirects.is_empty()
            || redirects.len() > 10
            || !matches!(
                auth_method,
                "client_secret_post" | "client_secret_basic" | "none"
            )
        {
            return Err(Rejection::MetadataInvalid.into());
        }
        let mut unique = BTreeSet::new();
        for redirect in redirects {
            if !google_callback(redirect) || !unique.insert(redirect.as_str()) {
                return Err(Rejection::MetadataInvalid.into());
            }
        }
        prune_unpaired_clients(&mut state, now);
        if state.clients.len() >= MAX_CLIENTS {
            return Err(Rejection::AccountLimit.into());
        }
        let client_id = opaque_token()?;
        let client_secret = if auth_method == "none" {
            String::new()
        } else {
            opaque_token()?
        };
        state.clients.push(ClientRecord {
            id: client_id.clone(),
            secret: digest_b64(client_secret.as_bytes()),
            auth_method: auth_method.to_owned(),
            manual: false,
            redirects: redirects.to_vec(),
        });
        self.save_current_pairing(&state, epoch, Rejection::WindowInactive)?;
        Ok(RegisteredClient {
            client_id,
            client_secret,
            auth_method: auth_method.to_owned(),
        })
    }

    pub fn inspect_authorization(
        &self,
        request: &AuthRequest,
    ) -> Result<AuthInspection, StateError> {
        let now = self.now();
        let state = self.load()?;
        let audience = self.audience();
        let client = find_client(&state, &request.client_id);
        let callback_matches = client.is_some_and(|client| {
            client.redirects.contains(&request.redirect_uri)
                || (client.manual
                    && client.redirects.is_empty()
                    && google_callback(&request.redirect_uri))
        });
        Ok(AuthInspection {
            window_active: window_open(&state, now),
            client_matches: client.is_some(),
            callback_matches,
            pkce_shape: safe_token(&request.code_challenge)
                && request.code_challenge_method == "S256",
            resource_matches: request.resource_or_default(&audience) == audience,
            state_valid: valid_state(&request.state),
        })
    }

    pub fn authorize(&self, request: &AuthRequest, pin: &str) -> Result<String, Failure> {
        self.authorize_at_epoch(request, pin, self.current_pairing_epoch())
    }

    pub(crate) fn authorize_at_epoch(
        &self,
        request: &AuthRequest,
        pin: &str,
        epoch: u64,
    ) -> Result<String, Failure> {
        let _mutation = self.begin_pairing_mutation(epoch, Rejection::WindowInactive)?;
        let now = self.now();
        let mut state = self.load()?;
        if !window_open(&state, now) {
            return Err(Rejection::WindowInactive.into());
        }
        let Some(client) = find_client(&state, &request.client_id).cloned() else {
            return Err(Rejection::ClientMismatch.into());
        };
        if !client_ready_record(&client) {
            return Err(Rejection::StateIncomplete.into());
        }
        if request.code_challenge_method != "S256" || !safe_token(&request.code_challenge) {
            return Err(Rejection::PkceShape.into());
        }
        let audience = self.audience();
        if request.resource_or_default(&audience) != audience {
            return Err(Rejection::ResourceMismatch.into());
        }
        if !valid_state(&request.state) {
            return Err(Rejection::StateInvalid.into());
        }
        let allowed = client.redirects.contains(&request.redirect_uri)
            || (client.manual
                && client.redirects.is_empty()
                && google_callback(&request.redirect_uri));
        if !allowed {
            return Err(Rejection::CallbackMismatch.into());
        }
        let digest = pin_digest(self.pin_style, pin);
        let Some(pair) = state.pair.as_mut() else {
            return Err(Rejection::WindowInactive.into());
        };
        if !ct_eq(pair.pin.as_bytes(), digest.as_bytes()) {
            pair.tries = pair.tries.saturating_add(1);
            let locked = pair.tries >= 5;
            self.save_current_pairing(&state, epoch, Rejection::WindowInactive)?;
            if locked {
                self.clear_pair_details();
            }
            return Err(if locked {
                Rejection::PinLocked
            } else {
                Rejection::PinInvalid
            }
            .into());
        }
        if client.manual {
            if let Some(record) = find_client_mut(&mut state, &client.id) {
                record.redirects = vec![request.redirect_uri.clone()];
            }
        }
        let code = opaque_token()?;
        state.codes.retain(|code| code.client_id != client.id);
        state.codes.push(CodeRecord {
            client_id: client.id.clone(),
            hash: digest_b64(code.as_bytes()),
            challenge: request.code_challenge.clone(),
            redirect: request.redirect_uri.clone(),
            until: now + CODE_TTL_MS,
        });
        self.save_current_pairing(&state, epoch, Rejection::WindowInactive)?;
        self.note_authorize_accepted(epoch, &client.id);
        Ok(code)
    }

    pub fn exchange(&self, request: &ExchangeRequest) -> Result<TokenResponse, Failure> {
        self.exchange_at_epoch(request, self.current_epoch())
    }

    pub(crate) fn exchange_at_epoch(
        &self,
        request: &ExchangeRequest,
        epoch: u64,
    ) -> Result<TokenResponse, Failure> {
        let _mutation = self.begin_mutation(epoch, Rejection::NotPaired)?;
        let now = self.now();
        let mut state = self.load()?;
        if state.tokens.is_empty() && state.codes.is_empty() {
            return Err(Rejection::NotPaired.into());
        }
        if !is_client(
            &state,
            &request.client_id,
            &request.client_secret,
            &request.auth_method,
        ) {
            return Err(Rejection::ClientMismatch.into());
        }
        let Some(code) = state
            .codes
            .iter()
            .find(|code| code.client_id == request.client_id)
            .cloned()
        else {
            return Err(Rejection::CodeInvalid.into());
        };
        if !active(code.until, now) {
            return Err(Rejection::CodeExpired.into());
        }
        if !safe_token(&request.code)
            || !ct_eq(
                code.hash.as_bytes(),
                digest_b64(request.code.as_bytes()).as_bytes(),
            )
        {
            return Err(Rejection::CodeInvalid.into());
        }
        if request.redirect_uri != code.redirect {
            return Err(Rejection::RedirectMismatch.into());
        }
        let audience = self.audience();
        if request.resource_or_default(&audience) != audience {
            return Err(Rejection::ResourceMismatch.into());
        }
        if !valid_verifier(&request.verifier) {
            return Err(Rejection::VerifierInvalid.into());
        }
        if !ct_eq(
            code.challenge.as_bytes(),
            digest_b64(request.verifier.as_bytes()).as_bytes(),
        ) {
            return Err(Rejection::PkceMismatch.into());
        }
        let existing = state
            .tokens
            .iter()
            .any(|tokens| tokens.client_id == request.client_id);
        if !existing && state.tokens.len() >= MAX_ACCOUNTS {
            return Err(Rejection::AccountLimit.into());
        }
        if state
            .pair
            .as_ref()
            .and_then(|pair| pair.pending_client.as_deref())
            == Some(request.client_id.as_str())
        {
            if let Some(pair) = state.pair.as_mut() {
                pair.pending_client = None;
            }
        }
        state
            .codes
            .retain(|code| code.client_id != request.client_id);
        self.new_tokens(&mut state, &request.client_id, now, epoch, now)
    }

    pub fn refresh(&self, request: &RefreshRequest) -> Result<TokenResponse, Failure> {
        self.refresh_at_epoch(request, self.current_epoch())
    }

    pub(crate) fn refresh_at_epoch(
        &self,
        request: &RefreshRequest,
        epoch: u64,
    ) -> Result<TokenResponse, Failure> {
        let _mutation = self.begin_mutation(epoch, Rejection::NotPaired)?;
        let now = self.now();
        let mut state = self.load()?;
        if state.tokens.is_empty() {
            return Err(Rejection::NotPaired.into());
        }
        if !is_client(
            &state,
            &request.client_id,
            &request.client_secret,
            &request.auth_method,
        ) {
            return Err(Rejection::ClientMismatch.into());
        }
        let Some(tokens) = state
            .tokens
            .iter()
            .find(|tokens| tokens.client_id == request.client_id)
            .cloned()
        else {
            return Err(Rejection::NoTokens.into());
        };
        let Some(client) = find_client(&state, &tokens.client_id) else {
            return Err(Rejection::StateIncomplete.into());
        };
        if !account_tokens_complete(client, &tokens) {
            return Err(Rejection::StateIncomplete.into());
        }
        if let Some(resource) = request.resource.as_deref() {
            if resource != self.audience() {
                return Err(Rejection::ResourceMismatch.into());
            }
        }
        if !safe_token(&request.token)
            || !ct_eq(
                tokens.refresh.as_bytes(),
                digest_b64(request.token.as_bytes()).as_bytes(),
            )
        {
            return Err(Rejection::RefreshInvalid.into());
        }
        if !active(tokens.refresh_until, now) {
            return Err(Rejection::RefreshExpired.into());
        }
        self.new_tokens(&mut state, &request.client_id, now, epoch, tokens.paired_at)
    }

    fn new_tokens(
        &self,
        state: &mut State,
        client_id: &str,
        now: u64,
        epoch: u64,
        paired_at: u64,
    ) -> Result<TokenResponse, Failure> {
        // The outer exchange/refresh holds the mutation guard. Current
        // owner and epoch checks happen just before issuing the durable state.
        let access = opaque_token()?;
        let refresh = opaque_token()?;
        let record = TokenRecord {
            client_id: client_id.to_owned(),
            access: digest_b64(access.as_bytes()),
            access_until: now + ACCESS_TTL_MS,
            refresh: digest_b64(refresh.as_bytes()),
            refresh_until: now + REFRESH_TTL_MS,
            paired_at,
            last_used: now,
        };
        if let Some(existing) = state
            .tokens
            .iter_mut()
            .find(|tokens| tokens.client_id == client_id)
        {
            *existing = record;
        } else {
            state.tokens.push(record);
        }
        self.save_current(state, epoch, Rejection::NotPaired)?;
        Ok(TokenResponse {
            token_type: "Bearer",
            access_token: access,
            refresh_token: refresh,
            expires_in: ACCESS_TTL_MS / 1000,
            scope: "mcp",
        })
    }

    /// Validates a bearer token with one state read and returns the status
    /// plus the stable principal when valid.
    pub fn authenticate(&self, token: &str) -> Result<(VerifyStatus, Option<String>), StateError> {
        let digest = safe_token(token).then(|| digest_b64(token.as_bytes()));
        self.authenticate_digest(digest.as_deref())
    }

    // Internal proof revalidation accepts only the digest held in an opaque
    // authenticated request proof, never an HTTP argument or bearer header.
    pub(crate) fn authenticate_digest(
        &self,
        digest: Option<&str>,
    ) -> Result<(VerifyStatus, Option<String>), StateError> {
        let epoch = self.current_epoch();
        if !self.epoch_current(epoch) {
            return Ok((VerifyStatus::Invalid, None));
        }
        let now = self.now();
        let state = self.load()?;
        let Some(digest) = digest else {
            return Ok((VerifyStatus::Invalid, None));
        };
        let mut matched = None;
        for tokens in &state.tokens {
            if ct_eq(tokens.access.as_bytes(), digest.as_bytes()) {
                matched = Some(tokens);
            }
        }
        let Some(tokens) = matched else {
            return Ok((VerifyStatus::Invalid, None));
        };
        let Some(client) = find_client(&state, &tokens.client_id) else {
            return Ok((VerifyStatus::Invalid, None));
        };
        if !account_tokens_complete(client, tokens) {
            return Ok((VerifyStatus::Invalid, None));
        }
        if !active(tokens.refresh_until, now) {
            return Ok((VerifyStatus::RefreshExpired, None));
        }
        if !active(tokens.access_until, now) {
            return Ok((VerifyStatus::AccessExpired, None));
        }
        // Unauthenticated requests never cause a workspace/settings scan.
        if !self.grant.is_current() || !self.epoch_current(epoch) {
            return Ok((VerifyStatus::Invalid, None));
        }
        let payload = serde_json::to_string(&[self.issuer.as_str(), client.id.as_str()])
            .map_err(|_| StateError::Malformed)?;
        let principal = digest_b64(payload.as_bytes());
        self.touch_last_used(&client.id, now);
        Ok((VerifyStatus::Valid, Some(principal)))
    }

    fn touch_last_used(&self, client_id: &str, now: u64) {
        let epoch = self.current_epoch();
        let Ok(_guard) = self.mutation.try_lock() else {
            return;
        };
        if !self.epoch_current(epoch) || !self.grant.is_current() {
            return;
        }
        let Ok(mut state) = self.load() else {
            return;
        };
        let Some(tokens) = state
            .tokens
            .iter_mut()
            .find(|tokens| tokens.client_id == client_id)
        else {
            return;
        };
        if tokens.last_used != 0 && now < tokens.last_used.saturating_add(LAST_USED_RESOLUTION_MS) {
            return;
        }
        tokens.last_used = now;
        let _ = self.save_current(&state, epoch, Rejection::NotPaired);
    }

    // Monitoring an already admitted durable native job does not require the
    // same short-lived access token. It still requires the exact unchanged
    // pairing epoch and stable client with a currently resumable refresh
    // grant. This is never an authorization for a new request or stdin.
    pub(crate) fn principal_lifetime_current(&self, principal: &str, epoch: u64) -> bool {
        if !self.epoch_current(epoch) {
            return false;
        }
        self.load().is_ok_and(|state| {
            let now = self.now();
            let valid = state.tokens.iter().any(|tokens| {
                let Some(client) = find_client(&state, &tokens.client_id) else {
                    return false;
                };
                if !account_tokens_complete(client, tokens) || !active(tokens.refresh_until, now) {
                    return false;
                }
                serde_json::to_string(&[self.issuer.as_str(), client.id.as_str()]).is_ok_and(
                    |payload| {
                        ct_eq(
                            digest_b64(payload.as_bytes()).as_bytes(),
                            principal.as_bytes(),
                        )
                    },
                )
            });
            valid && self.grant.is_current() && self.epoch_current(epoch)
        })
    }

    pub fn verify_status(&self, token: &str) -> Result<VerifyStatus, StateError> {
        Ok(self.authenticate(token)?.0)
    }

    pub fn verify(&self, token: &str) -> Result<bool, StateError> {
        Ok(self.verify_status(token)? == VerifyStatus::Valid)
    }

    pub fn principal(&self, token: &str) -> Result<Option<String>, StateError> {
        Ok(self.authenticate(token)?.1)
    }

    pub fn revoke(&self) -> Result<(), StateError> {
        // Mark explicit intent before waiting for the old transaction. The
        // public PairingStore API and RunningGateway share this same epoch,
        // so direct owner callers retire queued and in-flight proxy proofs.
        let before = self.current_epoch();
        let pairing_before = self.current_pairing_epoch();
        if before & 1 != 0
            || before >= u64::MAX - 1
            || pairing_before & 1 != 0
            || pairing_before >= u64::MAX - 1
        {
            return Err(StateError::Io);
        }
        self.pairing_epoch
            .compare_exchange(
                pairing_before,
                pairing_before + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .map_err(|_| StateError::Io)?;
        if self
            .revoke_epoch
            .compare_exchange(before, before + 1, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            self.pairing_epoch.store(pairing_before, Ordering::Release);
            return Err(StateError::Io);
        }
        struct FinishEpoch<'a>(&'a AtomicU64, u64);
        impl Drop for FinishEpoch<'_> {
            fn drop(&mut self) {
                self.0.store(self.1, Ordering::Release);
            }
        }
        let _finish = FinishEpoch(&self.revoke_epoch, before + 2);
        let _finish_pairing = FinishEpoch(&self.pairing_epoch, pairing_before + 2);
        // If persistence fails, never authenticate restored old tokens in
        // this running instance. An explicit successful revoke may retry.
        self.revoke_failed.store(true, Ordering::Release);
        self.clear_pair_details();
        let _mutation = self.mutation.lock().map_err(|_| StateError::Io)?;
        self.save(&State::blank(
            &self.issuer,
            self.route_kind,
            &self.grant_scope,
        ))?;
        self.revoke_failed.store(false, Ordering::Release);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_dir(name: &str) -> PathBuf {
        let mut suffix = [0_u8; 6];
        random_bytes(&mut suffix).unwrap();
        let dir = std::env::temp_dir().join(format!(
            "comgu-gateway-state-{name}-{}-{}",
            std::process::id(),
            crate::crypto::hex(&suffix)
        ));
        ensure_private_dir(&dir).unwrap();
        dir
    }

    fn store(dir: &Path, clock: Arc<AtomicU64>) -> PairingStore {
        let clock: Clock = Arc::new(move || clock.load(Ordering::SeqCst));
        PairingStore::new(
            dir.join("pairing.json"),
            "https://bridge.example.test",
            RouteKind::Manual,
            PairingGrant::new([1; 32], || true),
            PinStyle::Opaque,
            clock,
        )
    }

    #[test]
    fn proxy_grant_binding_requires_same_live_predicate_not_only_digest() {
        let dir = temp_dir("exact-proxy-grant");
        let grant = PairingGrant::new([7; 32], || true);
        let store = PairingStore::new(
            dir.join("pairing.json"),
            "https://bridge.example.test",
            RouteKind::Manual,
            grant.clone(),
            PinStyle::Opaque,
            Arc::new(|| 1_700_000_000_000),
        );
        assert!(store.matches_grant(&grant));
        assert!(store.matches_grant(&grant.clone()));
        assert!(!store.matches_grant(&PairingGrant::new([7; 32], || true)));
        assert!(!store.matches_grant(&PairingGrant::new([7; 32], || false)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn delayed_registration_cannot_attach_to_new_owner_pair_window() {
        let dir = temp_dir("old-register-epoch");
        let store = store(&dir, Arc::new(AtomicU64::new(1_000_000)));
        store.arm(false).unwrap();
        let old_epoch = store.current_pairing_epoch();
        // New owner arm must retire the previous window even without a
        // separate revoke. The earlier request carries the original epoch.
        store.arm(false).unwrap();
        let rearmed_epoch = store.current_pairing_epoch();
        assert_ne!(old_epoch, rearmed_epoch);
        store.revoke().unwrap();
        store.arm(false).unwrap();
        let redirects = vec!["https://oauth-redirect.googleusercontent.com/r/test-app".into()];
        assert_eq!(
            store
                .register_at_epoch(&redirects, "client_secret_post", old_epoch)
                .unwrap_err(),
            Failure::Rejected(Rejection::WindowInactive)
        );
        assert_eq!(
            store
                .register_at_epoch(&redirects, "client_secret_post", rearmed_epoch)
                .unwrap_err(),
            Failure::Rejected(Rejection::WindowInactive)
        );
        assert!(store.register(&redirects, "client_secret_post").is_ok());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_owner_views_never_create_two_pairing_sets() {
        let dir = temp_dir("pending-concurrent-view");
        let store = store(&dir, Arc::new(AtomicU64::new(1_000_000)));
        let together = std::sync::Barrier::new(8);
        let views = std::thread::scope(|scope| {
            let workers = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        together.wait();
                        store.owner_pair(None)
                    })
                })
                .collect::<Vec<_>>();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>()
        });
        let (actual, stamp) = store.owner_pair(None).unwrap();
        let mut accepted = 0;
        for view in views {
            match view {
                Ok((pair, ticket)) => {
                    assert!(pair == actual && ticket.same(&stamp));
                    accepted += 1;
                }
                // An operation already queued against the previous epoch fails closed.
                Err(Failure::Rejected(Rejection::WindowInactive)) => {}
                Err(_) => panic!("unexpected pairing outcome"),
            }
        }
        assert!(accepted > 0);
        assert!(stamp.may_wait_for_presentation());
        store.clear_pair_details();
        assert!(!stamp.may_wait_for_presentation());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn native_details_reuse_generation_without_renewing_pin_and_replace_exactly_once() {
        let dir = temp_dir("pending-view");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, clock.clone());
        let (first, stamp) = store.owner_pair(None).unwrap();
        let saved = fs::read(store.path()).unwrap();
        clock.fetch_add(240_000, Ordering::SeqCst);
        let (view, same) = store.owner_pair(None).unwrap();
        assert!(same.same(&stamp) && view == first);
        store.note_authorize_rejection(store.current_pairing_epoch(), Rejection::ClientMismatch);
        assert!(same.authorization_hint().contains("different client ID"));
        assert_eq!(fs::read(store.path()).unwrap(), saved);
        let left = store.pending_pair_remaining_ms(&stamp).unwrap();
        assert!(left > 0 && left <= 60_000);
        let (new, current) = store.owner_pair(Some(&stamp)).unwrap();
        assert_ne!(new, first);
        store.note_authorize_rejection(stamp.epoch, Rejection::ClientMismatch);
        assert!(stamp.authorization_hint().is_empty() && current.authorization_hint().is_empty());
        assert!(store.owner_pair(Some(&stamp)).is_err());
        assert!(store.pending_pair_remaining_ms(&stamp).is_none());
        let verifier = opaque_token().unwrap();
        let request = auth_request(&new.client.as_ref().unwrap().client_id, &verifier);
        let code = store.authorize(&request, &new.pin).unwrap();
        assert!(store.pending_pair_remaining_ms(&current).is_some());
        let (cached, cached_ticket) = store.owner_pair(None).unwrap();
        assert!(cached == new && cached_ticket.same(&current));
        let tokens = store
            .exchange(&ExchangeRequest {
                client_id: new.client.as_ref().unwrap().client_id.clone(),
                client_secret: new.client.as_ref().unwrap().client_secret.clone(),
                auth_method: "client_secret_basic".to_owned(),
                code,
                verifier,
                redirect_uri: request.redirect_uri.clone(),
                resource: request.resource.clone(),
            })
            .unwrap();
        assert!(store.verify(&tokens.access_token).unwrap());
        assert!(store.pending_pair_remaining_ms(&current).is_none());
        assert!(store.owner_pair(Some(&current)).is_err());
        let (next, next_ticket) = store.owner_pair(None).unwrap();
        assert_eq!(next.pin, new.pin);
        assert_ne!(
            next.client.as_ref().unwrap().client_id,
            new.client.as_ref().unwrap().client_id
        );
        assert!(!next_ticket.same(&current));
        assert!(store.pending_pair_remaining_ms(&current).is_none());
        assert!(store.pending_pair_remaining_ms(&next_ticket).is_some());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn restarted_owner_needs_current_ticket_for_replacement_and_never_recovers_plaintext() {
        let dir = temp_dir("pending-restart");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let old = store(&dir, clock.clone());
        let (first, stale) = old.owner_pair(None).unwrap();
        let original = fs::read(old.path()).unwrap();
        let raw = std::str::from_utf8(&original).unwrap();
        assert!(
            !raw.contains(&first.pin)
                && !raw.contains(&first.client.as_ref().unwrap().client_secret)
        );
        drop(old);
        let restarted = store(&dir, clock.clone());
        assert!(restarted.owner_pair(None).is_err());
        assert!(restarted.owner_pair(Some(&stale)).is_err());
        assert_eq!(fs::read(restarted.path()).unwrap(), original);
        let exact = restarted.pending_pair_ticket().unwrap().unwrap();
        let (_, next) = restarted.owner_pair(Some(&exact)).unwrap();
        clock.store(next.expires_at_ms(), Ordering::SeqCst);
        assert!(restarted.pending_pair_remaining_ms(&next).is_none());
        assert!(restarted.owner_pair(Some(&next)).is_err());
        let (_, fresh) = restarted.owner_pair(None).unwrap();
        restarted.revoke().unwrap();
        assert!(restarted.pending_pair_remaining_ms(&fresh).is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    fn auth_request(client_id: &str, verifier: &str) -> AuthRequest {
        AuthRequest {
            response_type: "code".to_owned(),
            client_id: client_id.to_owned(),
            redirect_uri: "https://oauth-redirect.googleusercontent.com/r/test-app".to_owned(),
            code_challenge: digest_b64(verifier.as_bytes()),
            code_challenge_method: "S256".to_owned(),
            state: "state-1".to_owned(),
            resource: Some("https://bridge.example.test/mcp".to_owned()),
        }
    }

    fn pair(store: &PairingStore) -> (String, String, String) {
        let armed = store.arm(true).unwrap();
        let client = armed.client.unwrap();
        let tokens = authorize_exchange(
            store,
            &client.client_id,
            &client.client_secret,
            "client_secret_basic",
            &armed.pin,
        );
        (client.client_id, client.client_secret, tokens.refresh_token)
    }

    fn authorize_exchange(
        store: &PairingStore,
        client_id: &str,
        client_secret: &str,
        auth_method: &str,
        pin: &str,
    ) -> TokenResponse {
        let verifier = opaque_token().unwrap();
        let request = auth_request(client_id, &verifier);
        let code = store.authorize(&request, pin).unwrap();
        store
            .exchange(&ExchangeRequest {
                client_id: client_id.to_owned(),
                client_secret: client_secret.to_owned(),
                auth_method: auth_method.to_owned(),
                code,
                verifier,
                redirect_uri: request.redirect_uri.clone(),
                resource: request.resource.clone(),
            })
            .unwrap()
    }

    fn redirects() -> Vec<String> {
        vec!["https://oauth-redirect.googleusercontent.com/r/test-app".to_owned()]
    }

    fn prefix(client_id: &str) -> String {
        client_id.chars().take(8).collect()
    }

    #[test]
    fn failed_revoke_never_authenticates_old_pairing_in_same_instance() {
        let dir = temp_dir("failed-revoke");
        let store = store(&dir, Arc::new(AtomicU64::new(1_000_000)));
        let (client_id, client_secret, refresh) = pair(&store);
        let request = RefreshRequest {
            client_id,
            client_secret,
            auth_method: "client_secret_basic".into(),
            token: refresh,
            resource: None,
        };
        let old = dir.join("saved-fixture");
        // Make the atomic rename impossible, then restore the exact test
        // file. The live instance must not resume stale authority.
        fs::rename(store.path(), &old).unwrap();
        fs::create_dir(store.path()).unwrap();
        assert!(store.revoke().is_err());
        fs::remove_dir(store.path()).unwrap();
        fs::rename(&old, store.path()).unwrap();
        assert!(!store.can_resume().unwrap());
        assert!(!store.status().unwrap().has_tokens);
        assert_eq!(
            store.refresh(&request).unwrap_err(),
            Failure::Rejected(Rejection::NotPaired)
        );
        // A later explicit successful clear safely restores ability to arm.
        store.revoke().unwrap();
        assert!(store.arm(false).is_ok());
        assert!(store.refresh(&request).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn exchange_persists_complete_token_digests() {
        let dir = temp_dir("persist");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, Arc::clone(&clock));
        let armed = store.arm(true).unwrap();
        let client = armed.client.unwrap();
        let verifier = opaque_token().unwrap();
        let request = auth_request(&client.client_id, &verifier);
        let code = store.authorize(&request, &armed.pin).unwrap();
        let tokens = store
            .exchange(&ExchangeRequest {
                client_id: client.client_id.clone(),
                client_secret: client.client_secret.clone(),
                auth_method: "client_secret_basic".to_owned(),
                code,
                verifier,
                redirect_uri: request.redirect_uri.clone(),
                resource: request.resource.clone(),
            })
            .unwrap();
        let raw = fs::read_to_string(store.path()).unwrap();
        let json: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(json["version"], 2);
        let stored = json
            .get("tokens")
            .and_then(serde_json::Value::as_array)
            .and_then(|items| items.first())
            .expect("tokens array persisted");
        assert_eq!(stored["clientId"], client.client_id);
        assert_eq!(stored["access"].as_str().unwrap().len(), 43);
        assert_eq!(stored["refresh"].as_str().unwrap().len(), 43);
        assert_eq!(
            stored["accessUntil"].as_u64().unwrap(),
            1_000_000 + ACCESS_TTL_MS
        );
        assert_eq!(
            stored["refreshUntil"].as_u64().unwrap(),
            1_000_000 + REFRESH_TTL_MS
        );
        assert_eq!(stored["pairedAt"], 1_000_000);
        assert_eq!(stored["lastUsed"], 1_000_000);
        assert_eq!(json["clients"][0]["id"], client.client_id);
        assert!(!raw.contains(&tokens.access_token));
        assert!(!raw.contains(&tokens.refresh_token));
        assert!(!raw.contains(&client.client_secret));
        assert!(!raw.contains(&armed.pin));
        assert!(store.verify(&tokens.access_token).unwrap());
        assert_eq!(
            store
                .principal(&tokens.access_token)
                .unwrap()
                .unwrap()
                .len(),
            43
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refresh_rotates_tokens_and_extends_expiry() {
        let dir = temp_dir("refresh");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, Arc::clone(&clock));
        let (client_id, client_secret, refresh) = pair(&store);
        clock.store(1_000_000 + ACCESS_TTL_MS + 1, Ordering::SeqCst);
        let renewed = store
            .refresh(&RefreshRequest {
                client_id,
                client_secret,
                auth_method: "client_secret_basic".to_owned(),
                token: refresh.clone(),
                resource: None,
            })
            .unwrap();
        assert_ne!(renewed.refresh_token, refresh);
        assert!(store.verify(&renewed.access_token).unwrap());
        let stale = store
            .refresh(&RefreshRequest {
                client_id: String::new(),
                client_secret: String::new(),
                auth_method: "none".to_owned(),
                token: refresh,
                resource: None,
            })
            .unwrap_err();
        assert_eq!(stale, Failure::Rejected(Rejection::ClientMismatch));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn expired_refresh_is_reported_and_missing_tokens_are_distinct() {
        let dir = temp_dir("expired");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, Arc::clone(&clock));
        let (client_id, client_secret, refresh) = pair(&store);
        clock.store(1_000_000 + REFRESH_TTL_MS + 1, Ordering::SeqCst);
        let error = store
            .refresh(&RefreshRequest {
                client_id: client_id.clone(),
                client_secret: client_secret.clone(),
                auth_method: "client_secret_basic".to_owned(),
                token: refresh,
                resource: None,
            })
            .unwrap_err();
        assert_eq!(error, Failure::Rejected(Rejection::RefreshExpired));

        let raw = fs::read_to_string(store.path()).unwrap();
        let mut json: serde_json::Value = serde_json::from_str(&raw).unwrap();
        json.as_object_mut().unwrap().remove("tokens");
        fs::write(store.path(), serde_json::to_vec(&json).unwrap()).unwrap();
        let error = store
            .refresh(&RefreshRequest {
                client_id,
                client_secret,
                auth_method: "client_secret_basic".to_owned(),
                token: "A".repeat(43),
                resource: None,
            })
            .unwrap_err();
        assert_eq!(error, Failure::Rejected(Rejection::NotPaired));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wrong_client_and_resource_are_refused() {
        let dir = temp_dir("wrong");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, Arc::clone(&clock));
        let (client_id, client_secret, refresh) = pair(&store);
        let wrong_client = store
            .refresh(&RefreshRequest {
                client_id: "B".repeat(43),
                client_secret: client_secret.clone(),
                auth_method: "client_secret_basic".to_owned(),
                token: refresh.clone(),
                resource: None,
            })
            .unwrap_err();
        assert_eq!(wrong_client, Failure::Rejected(Rejection::ClientMismatch));
        let wrong_secret = store
            .refresh(&RefreshRequest {
                client_id: client_id.clone(),
                client_secret: "C".repeat(43),
                auth_method: "client_secret_basic".to_owned(),
                token: refresh.clone(),
                resource: None,
            })
            .unwrap_err();
        assert_eq!(wrong_secret, Failure::Rejected(Rejection::ClientMismatch));
        let wrong_resource = store
            .refresh(&RefreshRequest {
                client_id,
                client_secret,
                auth_method: "client_secret_basic".to_owned(),
                token: refresh,
                resource: Some("https://other.example.test/mcp".to_owned()),
            })
            .unwrap_err();
        assert_eq!(
            wrong_resource,
            Failure::Rejected(Rejection::ResourceMismatch)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn incomplete_windows_and_codes_are_not_approvable() {
        let dir = temp_dir("windows");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, Arc::clone(&clock));
        let armed = store.arm(true).unwrap();
        let client = armed.client.unwrap();
        let verifier = opaque_token().unwrap();
        let request = auth_request(&client.client_id, &verifier);
        clock.store(1_000_000 + PAIR_TTL_MS + 1, Ordering::SeqCst);
        assert!(!store.inspect_authorization(&request).unwrap().window_active);
        assert_eq!(
            store.authorize(&request, &armed.pin).unwrap_err(),
            Failure::Rejected(Rejection::WindowInactive)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wrong_pin_locks_after_five_attempts() {
        let dir = temp_dir("pin");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, Arc::clone(&clock));
        let armed = store.arm(true).unwrap();
        let client = armed.client.unwrap();
        let verifier = opaque_token().unwrap();
        let request = auth_request(&client.client_id, &verifier);
        for attempt in 1..=4 {
            assert_eq!(
                store.authorize(&request, "wrong").unwrap_err(),
                Failure::Rejected(Rejection::PinInvalid),
                "attempt {attempt}"
            );
        }
        assert_eq!(
            store.authorize(&request, "wrong").unwrap_err(),
            Failure::Rejected(Rejection::PinLocked)
        );
        assert_eq!(
            store.authorize(&request, &armed.pin).unwrap_err(),
            Failure::Rejected(Rejection::WindowInactive)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn state_is_bound_to_issuer_and_route_kind() {
        let dir = temp_dir("bound");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, Arc::clone(&clock));
        store.arm(true).unwrap();
        let other_issuer = PairingStore::new(
            store.path().to_path_buf(),
            "https://other.example.test",
            RouteKind::Manual,
            PairingGrant::new([1; 32], || true),
            PinStyle::Opaque,
            Arc::new(|| 1_000_000),
        );
        assert_eq!(other_issuer.can_resume(), Err(StateError::IssuerMismatch));
        let other_route = PairingStore::new(
            store.path().to_path_buf(),
            "https://bridge.example.test",
            RouteKind::Tailscale,
            PairingGrant::new([1; 32], || true),
            PinStyle::Opaque,
            Arc::new(|| 1_000_000),
        );
        assert_eq!(other_route.can_resume(), Err(StateError::RouteMismatch));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unscoped_legacy_pairing_is_discarded_not_upgraded_in_place() {
        let dir = temp_dir("legacy-scope");
        let store = store(&dir, Arc::new(AtomicU64::new(1_000_000)));
        let (client_id, client_secret, token) = pair(&store);
        let mut previous: serde_json::Value =
            serde_json::from_slice(&fs::read(store.path()).unwrap()).unwrap();
        previous.as_object_mut().unwrap().remove("grantScope");
        write_private_atomic(store.path(), &serde_json::to_vec(&previous).unwrap()).unwrap();

        assert_eq!(store.status(), Err(StateError::GrantMismatch));
        assert!(store.prepare_grant().unwrap());
        assert!(!store.status().unwrap().paired);
        assert!(!store.status().unwrap().has_tokens);
        assert!(
            store
                .refresh(&RefreshRequest {
                    client_id,
                    client_secret,
                    token,
                    auth_method: "client_secret_basic".into(),
                    resource: None,
                })
                .is_err()
        );
        assert!(store.arm(true).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_rearm_adds_accounts_until_cap() {
        let dir = temp_dir("manual-cap");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, Arc::clone(&clock));
        let (client_id, client_secret, refresh) = pair(&store);
        // A paired account does not block a new manual pairing window.
        let armed = store.arm(true).unwrap();
        let client = armed.client.clone().unwrap();
        let tokens = authorize_exchange(
            &store,
            &client.client_id,
            &client.client_secret,
            "client_secret_basic",
            &armed.pin,
        );
        assert!(store.verify(&tokens.access_token).unwrap());
        // The original account still refreshes while the new window is open.
        let refreshed = store
            .refresh(&RefreshRequest {
                client_id,
                client_secret,
                auth_method: "client_secret_basic".into(),
                token: refresh,
                resource: None,
            })
            .unwrap();
        assert!(store.verify(&refreshed.access_token).unwrap());
        for _ in 2..MAX_ACCOUNTS {
            let armed = store.arm(true).unwrap();
            let client = armed.client.clone().unwrap();
            let tokens = authorize_exchange(
                &store,
                &client.client_id,
                &client.client_secret,
                "client_secret_basic",
                &armed.pin,
            );
            assert!(store.verify(&tokens.access_token).unwrap());
        }
        assert_eq!(store.accounts().unwrap().len(), MAX_ACCOUNTS);
        assert_eq!(
            store.arm(true).unwrap_err(),
            Failure::Rejected(Rejection::AccountLimit)
        );
        assert_eq!(
            store.arm(false).unwrap_err(),
            Failure::Rejected(Rejection::AccountLimit)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn v1_paired_state_migrates_and_refreshes_as_v2() {
        let dir = temp_dir("v1-paired");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, clock.clone());
        let client_id = opaque_token().unwrap();
        let client_secret = opaque_token().unwrap();
        let access = opaque_token().unwrap();
        let refresh = opaque_token().unwrap();
        let access_until = 1_000_000 + ACCESS_TTL_MS;
        let refresh_until = 1_000_000 + REFRESH_TTL_MS;
        let v1 = serde_json::json!({
            "version": 1,
            "issuer": "https://bridge.example.test",
            "routeKind": "manual",
            "grantScope": "01".repeat(32),
            "redirect": null,
            "pair": null,
            "client": {
                "id": client_id,
                "secret": digest_b64(client_secret.as_bytes()),
                "authMethod": "client_secret_basic",
                "manual": true,
                "redirects": ["https://oauth-redirect.googleusercontent.com/r/test-app"],
            },
            "code": null,
            "paired": true,
            "tokens": {
                "access": digest_b64(access.as_bytes()),
                "accessUntil": access_until,
                "refresh": digest_b64(refresh.as_bytes()),
                "refreshUntil": refresh_until,
            },
        });
        write_private_atomic(store.path(), &serde_json::to_vec(&v1).unwrap()).unwrap();
        let status = store.status().unwrap();
        assert!(
            status.paired
                && status.has_tokens
                && status.resumable
                && status.access_active
                && status.refresh_active
        );
        let accounts = store.accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].account_id, digest_hex(client_id.as_bytes()));
        assert_eq!(accounts[0].client_id_prefix, prefix(&client_id));
        assert_eq!(accounts[0].paired_at, 1_000_000);
        assert_eq!(accounts[0].last_used, 0);
        assert!(store.verify(&access).unwrap());
        let refreshed = store
            .refresh(&RefreshRequest {
                client_id: client_id.clone(),
                client_secret: client_secret.clone(),
                auth_method: "client_secret_basic".into(),
                token: refresh,
                resource: None,
            })
            .unwrap();
        assert!(store.verify(&refreshed.access_token).unwrap());
        let raw: serde_json::Value =
            serde_json::from_slice(&fs::read(store.path()).unwrap()).unwrap();
        assert_eq!(raw["version"], 2);
        assert_eq!(raw["tokens"][0]["clientId"], client_id);
        assert_eq!(raw["tokens"][0]["pairedAt"], 1_000_000);
        assert_eq!(raw["tokens"][0]["lastUsed"], 1_000_000);
        assert_eq!(raw["clients"][0]["id"], client_id);
        assert!(raw.get("client").is_none() && raw.get("paired").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn v1_pending_code_and_manual_window_migrate() {
        let dir = temp_dir("v1-code");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let code_store = store(&dir, clock.clone());
        let client_id = opaque_token().unwrap();
        let client_secret = opaque_token().unwrap();
        let verifier = opaque_token().unwrap();
        let code = opaque_token().unwrap();
        let redirect = "https://oauth-redirect.googleusercontent.com/r/test-app";
        let v1 = serde_json::json!({
            "version": 1,
            "issuer": "https://bridge.example.test",
            "routeKind": "manual",
            "grantScope": "01".repeat(32),
            "redirect": null,
            "pair": null,
            "client": {
                "id": client_id,
                "secret": digest_b64(client_secret.as_bytes()),
                "authMethod": "client_secret_basic",
                "manual": true,
                "redirects": [redirect],
            },
            "code": {
                "hash": digest_b64(code.as_bytes()),
                "challenge": digest_b64(verifier.as_bytes()),
                "redirect": redirect,
                "until": 1_000_000 + CODE_TTL_MS,
            },
            "paired": true,
            "tokens": null,
        });
        write_private_atomic(code_store.path(), &serde_json::to_vec(&v1).unwrap()).unwrap();
        let tokens = code_store
            .exchange(&ExchangeRequest {
                client_id: client_id.clone(),
                client_secret: client_secret.clone(),
                auth_method: "client_secret_basic".into(),
                code,
                verifier,
                redirect_uri: redirect.into(),
                resource: Some("https://bridge.example.test/mcp".into()),
            })
            .unwrap();
        assert!(code_store.verify(&tokens.access_token).unwrap());
        let raw: serde_json::Value =
            serde_json::from_slice(&fs::read(code_store.path()).unwrap()).unwrap();
        assert_eq!(raw["version"], 2);
        assert_eq!(raw["tokens"][0]["clientId"], client_id);
        let _ = fs::remove_dir_all(&dir);

        let dir = temp_dir("v1-window");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let window_store = store(&dir, clock.clone());
        let client_id = opaque_token().unwrap();
        let client_secret = opaque_token().unwrap();
        let pin = "1234567890".to_owned();
        let v1 = serde_json::json!({
            "version": 1,
            "issuer": "https://bridge.example.test",
            "routeKind": "manual",
            "grantScope": "01".repeat(32),
            "redirect": null,
            "pair": {
                "pin": digest_b64(pin.as_bytes()),
                "until": 1_000_000 + PAIR_TTL_MS,
                "tries": 0,
            },
            "client": {
                "id": client_id,
                "secret": digest_b64(client_secret.as_bytes()),
                "authMethod": "client_secret_basic",
                "manual": true,
                "redirects": [],
            },
            "code": null,
            "paired": false,
            "tokens": null,
        });
        write_private_atomic(window_store.path(), &serde_json::to_vec(&v1).unwrap()).unwrap();
        let ticket = window_store.pending_pair_ticket().unwrap().unwrap();
        assert_eq!(ticket.id, client_id);
        let verifier = opaque_token().unwrap();
        let request = auth_request(&client_id, &verifier);
        let code = window_store.authorize(&request, &pin).unwrap();
        let tokens = window_store
            .exchange(&ExchangeRequest {
                client_id: client_id.clone(),
                client_secret: client_secret.clone(),
                auth_method: "client_secret_basic".into(),
                code,
                verifier,
                redirect_uri: request.redirect_uri.clone(),
                resource: request.resource.clone(),
            })
            .unwrap();
        assert!(window_store.verify(&tokens.access_token).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_and_unsupported_state_versions_are_rejected() {
        let dir = temp_dir("versions");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, clock);
        let base = |version: u8| {
            serde_json::json!({
                "version": version,
                "issuer": "https://bridge.example.test",
                "routeKind": "manual",
                "grantScope": "01".repeat(32),
            })
        };
        write_private_atomic(store.path(), &serde_json::to_vec(&base(3)).unwrap()).unwrap();
        assert_eq!(store.status().unwrap_err(), StateError::VersionUnsupported);
        let mut v1 = base(1);
        v1["paired"] = serde_json::json!(true);
        write_private_atomic(store.path(), &serde_json::to_vec(&v1).unwrap()).unwrap();
        assert_eq!(store.status().unwrap_err(), StateError::Malformed);
        let mut v1 = base(1);
        v1["paired"] = serde_json::json!(false);
        v1["tokens"] = serde_json::json!({
            "access": "a",
            "accessUntil": 1,
            "refresh": "r",
            "refreshUntil": 2,
        });
        write_private_atomic(store.path(), &serde_json::to_vec(&v1).unwrap()).unwrap();
        assert_eq!(store.status().unwrap_err(), StateError::Malformed);
        let mut v2 = base(2);
        v2["clients"] = serde_json::json!([
            {"id": "A".repeat(43), "secret": "s", "authMethod": "client_secret_basic"},
            {"id": "A".repeat(43), "secret": "s", "authMethod": "client_secret_basic"},
        ]);
        write_private_atomic(store.path(), &serde_json::to_vec(&v2).unwrap()).unwrap();
        assert_eq!(store.status().unwrap_err(), StateError::Malformed);
        let mut v2 = base(2);
        v2["tokens"] = serde_json::json!([{
            "clientId": "A".repeat(43),
            "access": "a",
            "accessUntil": 1,
            "refresh": "r",
            "refreshUntil": 2,
        }]);
        write_private_atomic(store.path(), &serde_json::to_vec(&v2).unwrap()).unwrap();
        assert_eq!(store.status().unwrap_err(), StateError::Malformed);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn multi_client_window_pairs_manual_and_dcr_accounts_with_isolated_tokens() {
        let dir = temp_dir("multi-window");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, clock.clone());
        let armed = store.arm(true).unwrap();
        let manual = armed.client.clone().unwrap();
        let dcr = store.register(&redirects(), "client_secret_post").unwrap();
        let manual_tokens = authorize_exchange(
            &store,
            &manual.client_id,
            &manual.client_secret,
            "client_secret_basic",
            &armed.pin,
        );
        let dcr_tokens = authorize_exchange(
            &store,
            &dcr.client_id,
            &dcr.client_secret,
            "client_secret_post",
            &armed.pin,
        );
        assert!(store.verify(&manual_tokens.access_token).unwrap());
        assert!(store.verify(&dcr_tokens.access_token).unwrap());
        let manual_principal = store
            .principal(&manual_tokens.access_token)
            .unwrap()
            .unwrap();
        let dcr_principal = store.principal(&dcr_tokens.access_token).unwrap().unwrap();
        assert_ne!(manual_principal, dcr_principal);
        let accounts = store.accounts().unwrap();
        assert_eq!(accounts.len(), 2);
        assert!(
            accounts
                .iter()
                .any(|account| account.client_id_prefix == prefix(&manual.client_id))
        );
        assert!(
            accounts
                .iter()
                .any(|account| account.client_id_prefix == prefix(&dcr.client_id))
        );
        let refreshed = store
            .refresh(&RefreshRequest {
                client_id: manual.client_id.clone(),
                client_secret: manual.client_secret.clone(),
                auth_method: "client_secret_basic".into(),
                token: manual_tokens.refresh_token.clone(),
                resource: None,
            })
            .unwrap();
        assert!(store.verify(&refreshed.access_token).unwrap());
        assert!(store.verify(&dcr_tokens.access_token).unwrap());
        assert!(store.revoke_client(&dcr.client_id).unwrap());
        assert!(!store.verify(&dcr_tokens.access_token).unwrap());
        assert!(store.verify(&refreshed.access_token).unwrap());
        let error = store
            .refresh(&RefreshRequest {
                client_id: dcr.client_id.clone(),
                client_secret: dcr.client_secret.clone(),
                auth_method: "client_secret_post".into(),
                token: dcr_tokens.refresh_token.clone(),
                resource: None,
            })
            .unwrap_err();
        assert_eq!(error, Failure::Rejected(Rejection::NoTokens));
        assert_eq!(store.accounts().unwrap().len(), 1);
        let manual_account = store.accounts().unwrap()[0].account_id.clone();
        assert_eq!(
            store.revoke_account("not-a-digest").unwrap_err(),
            Failure::Rejected(Rejection::InvalidRequest)
        );
        assert!(store.revoke_account(&manual_account).unwrap());
        assert!(!store.verify(&refreshed.access_token).unwrap());
        assert!(!store.status().unwrap().paired);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn account_cap_refuses_arming_registration_and_ninth_exchange() {
        let dir = temp_dir("cap");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, clock.clone());
        let armed = store.arm(false).unwrap();
        let redirects = redirects();
        let mut clients = Vec::new();
        for _ in 0..9 {
            let registered = store.register(&redirects, "client_secret_post").unwrap();
            let verifier = opaque_token().unwrap();
            let request = auth_request(&registered.client_id, &verifier);
            let code = store.authorize(&request, &armed.pin).unwrap();
            clients.push((registered, verifier, request, code));
        }
        for (registered, verifier, request, code) in clients.iter().take(8) {
            let response = store
                .exchange(&ExchangeRequest {
                    client_id: registered.client_id.clone(),
                    client_secret: registered.client_secret.clone(),
                    auth_method: "client_secret_post".into(),
                    code: code.clone(),
                    verifier: verifier.clone(),
                    redirect_uri: request.redirect_uri.clone(),
                    resource: request.resource.clone(),
                })
                .unwrap();
            assert!(store.verify(&response.access_token).unwrap());
        }
        assert_eq!(store.accounts().unwrap().len(), 8);
        assert_eq!(
            store.arm(true).unwrap_err(),
            Failure::Rejected(Rejection::AccountLimit)
        );
        assert_eq!(
            store.arm(false).unwrap_err(),
            Failure::Rejected(Rejection::AccountLimit)
        );
        assert_eq!(
            store
                .register(&redirects, "client_secret_post")
                .unwrap_err(),
            Failure::Rejected(Rejection::AccountLimit)
        );
        let (ninth, verifier, request, code) = &clients[8];
        let error = store
            .exchange(&ExchangeRequest {
                client_id: ninth.client_id.clone(),
                client_secret: ninth.client_secret.clone(),
                auth_method: "client_secret_post".into(),
                code: code.clone(),
                verifier: verifier.clone(),
                redirect_uri: request.redirect_uri.clone(),
                resource: request.resource.clone(),
            })
            .unwrap_err();
        assert_eq!(error, Failure::Rejected(Rejection::AccountLimit));
        assert_eq!(store.accounts().unwrap().len(), 8);
        let first_account = store.accounts().unwrap()[0].account_id.clone();
        assert!(store.revoke_account(&first_account).unwrap());
        let accepted = store
            .exchange(&ExchangeRequest {
                client_id: ninth.client_id.clone(),
                client_secret: ninth.client_secret.clone(),
                auth_method: "client_secret_post".into(),
                code: code.clone(),
                verifier: verifier.clone(),
                redirect_uri: request.redirect_uri.clone(),
                resource: request.resource.clone(),
            })
            .unwrap();
        assert!(store.verify(&accepted.access_token).unwrap());
        assert_eq!(store.accounts().unwrap().len(), 8);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_token_record_for_one_client_is_no_tokens_not_not_paired() {
        let dir = temp_dir("per-client-no-tokens");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, clock.clone());
        let armed = store.arm(false).unwrap();
        let redirects = redirects();
        let first = store.register(&redirects, "client_secret_post").unwrap();
        let first_tokens = authorize_exchange(
            &store,
            &first.client_id,
            &first.client_secret,
            "client_secret_post",
            &armed.pin,
        );
        let second = store.register(&redirects, "client_secret_post").unwrap();
        let second_tokens = authorize_exchange(
            &store,
            &second.client_id,
            &second.client_secret,
            "client_secret_post",
            &armed.pin,
        );
        let mut raw: serde_json::Value =
            serde_json::from_slice(&fs::read(store.path()).unwrap()).unwrap();
        raw["tokens"]
            .as_array_mut()
            .unwrap()
            .retain(|token| token["clientId"].as_str() != Some(second.client_id.as_str()));
        write_private_atomic(store.path(), &serde_json::to_vec(&raw).unwrap()).unwrap();
        let error = store
            .refresh(&RefreshRequest {
                client_id: second.client_id.clone(),
                client_secret: second.client_secret.clone(),
                auth_method: "client_secret_post".into(),
                token: second_tokens.refresh_token.clone(),
                resource: None,
            })
            .unwrap_err();
        assert_eq!(error, Failure::Rejected(Rejection::NoTokens));
        let refreshed = store
            .refresh(&RefreshRequest {
                client_id: first.client_id.clone(),
                client_secret: first.client_secret.clone(),
                auth_method: "client_secret_post".into(),
                token: first_tokens.refresh_token.clone(),
                resource: None,
            })
            .unwrap();
        assert!(store.verify(&refreshed.access_token).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn account_last_used_is_throttled_and_visible() {
        let dir = temp_dir("last-used");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, clock.clone());
        let armed = store.arm(true).unwrap();
        let client = armed.client.clone().unwrap();
        let tokens = authorize_exchange(
            &store,
            &client.client_id,
            &client.client_secret,
            "client_secret_basic",
            &armed.pin,
        );
        let account = store.accounts().unwrap().remove(0);
        assert_eq!(account.paired_at, 1_000_000);
        assert_eq!(account.last_used, 1_000_000);
        clock.store(1_000_000 + 30_000, Ordering::SeqCst);
        assert!(store.verify(&tokens.access_token).unwrap());
        assert_eq!(store.accounts().unwrap()[0].last_used, 1_000_000);
        clock.store(1_000_000 + 60_000, Ordering::SeqCst);
        assert!(store.verify(&tokens.access_token).unwrap());
        assert_eq!(store.accounts().unwrap()[0].last_used, 1_060_000);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rearm_bumps_epoch_and_retires_old_requests_while_existing_accounts_keep_working() {
        let dir = temp_dir("rearm-epoch");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, clock.clone());
        let armed = store.arm(true).unwrap();
        let client = armed.client.clone().unwrap();
        let tokens = authorize_exchange(
            &store,
            &client.client_id,
            &client.client_secret,
            "client_secret_basic",
            &armed.pin,
        );
        let old_epoch = store.current_pairing_epoch();
        let revoke_epoch = store.current_epoch();
        let armed_dcr = store.arm(false).unwrap();
        let new_epoch = store.current_pairing_epoch();
        assert_ne!(old_epoch, new_epoch);
        assert_eq!(store.current_epoch(), revoke_epoch);
        assert_eq!(
            store
                .register_at_epoch(&redirects(), "client_secret_post", old_epoch)
                .unwrap_err(),
            Failure::Rejected(Rejection::WindowInactive)
        );
        assert!(store.verify(&tokens.access_token).unwrap());
        let refreshed = store
            .refresh(&RefreshRequest {
                client_id: client.client_id.clone(),
                client_secret: client.client_secret.clone(),
                auth_method: "client_secret_basic".into(),
                token: tokens.refresh_token.clone(),
                resource: None,
            })
            .unwrap();
        assert!(store.verify(&refreshed.access_token).unwrap());
        let registered = store.register(&redirects(), "client_secret_post").unwrap();
        let second_tokens = authorize_exchange(
            &store,
            &registered.client_id,
            &registered.client_secret,
            "client_secret_post",
            &armed_dcr.pin,
        );
        assert!(store.verify(&second_tokens.access_token).unwrap());
        assert_eq!(store.accounts().unwrap().len(), 2);
        assert_eq!(
            store
                .register_at_epoch(&redirects(), "client_secret_post", old_epoch)
                .unwrap_err(),
            Failure::Rejected(Rejection::WindowInactive)
        );
        let before_revoke = store.current_epoch();
        let pairing_before_revoke = store.current_pairing_epoch();
        store.revoke().unwrap();
        assert_ne!(store.current_epoch(), before_revoke);
        assert_ne!(store.current_pairing_epoch(), pairing_before_revoke);
        assert!(!store.verify(&refreshed.access_token).unwrap());
        assert!(!store.verify(&second_tokens.access_token).unwrap());
        assert!(!store.status().unwrap().paired);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adding_account_keeps_existing_account_lifetime_and_retires_old_pairing_requests() {
        let dir = temp_dir("add-account-lifetime");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, clock.clone());
        let (armed, ticket) = store.owner_pair(None).unwrap();
        let client = armed.client.clone().unwrap();
        let tokens = authorize_exchange(
            &store,
            &client.client_id,
            &client.client_secret,
            "client_secret_basic",
            &armed.pin,
        );
        let principal = store.principal(&tokens.access_token).unwrap().unwrap();
        let revoke_epoch = store.current_epoch();
        let pairing_epoch = store.current_pairing_epoch();
        clock.fetch_add(PAIR_TTL_MS + 1, Ordering::SeqCst);
        let added = store.arm(true).unwrap();
        assert!(added.client.is_some());
        assert_eq!(store.current_epoch(), revoke_epoch);
        assert_ne!(store.current_pairing_epoch(), pairing_epoch);
        assert!(store.verify(&tokens.access_token).unwrap());
        assert!(store.principal_lifetime_current(&principal, revoke_epoch));
        assert!(!ticket.may_wait_for_presentation());
        assert_eq!(
            store
                .register_at_epoch(&redirects(), "client_secret_post", pairing_epoch)
                .unwrap_err(),
            Failure::Rejected(Rejection::WindowInactive)
        );
        assert!(store.register(&redirects(), "client_secret_post").is_ok());
        assert_eq!(store.accounts().unwrap().len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn registering_second_client_keeps_first_awaiting_authorization() {
        let dir = temp_dir("pending-dcr-order");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, clock);
        let armed = store.arm(false).unwrap();
        let first = store.register(&redirects(), "client_secret_post").unwrap();
        let second = store.register(&redirects(), "client_secret_post").unwrap();
        let first_tokens = authorize_exchange(
            &store,
            &first.client_id,
            &first.client_secret,
            "client_secret_post",
            &armed.pin,
        );
        assert!(store.verify(&first_tokens.access_token).unwrap());
        let second_tokens = authorize_exchange(
            &store,
            &second.client_id,
            &second.client_secret,
            "client_secret_post",
            &armed.pin,
        );
        assert!(store.verify(&second_tokens.access_token).unwrap());
        assert_eq!(store.accounts().unwrap().len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pending_client_cap_refuses_without_deleting_awaiting_clients() {
        let dir = temp_dir("pending-client-cap");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, clock);
        let armed = store.arm(false).unwrap();
        let mut first = None;
        for _ in 0..MAX_CLIENTS {
            let client = store.register(&redirects(), "client_secret_post").unwrap();
            if first.is_none() {
                first = Some(client);
            }
        }
        assert_eq!(
            store
                .register(&redirects(), "client_secret_post")
                .unwrap_err(),
            Failure::Rejected(Rejection::AccountLimit)
        );
        let first = first.unwrap();
        let tokens = authorize_exchange(
            &store,
            &first.client_id,
            &first.client_secret,
            "client_secret_post",
            &armed.pin,
        );
        assert!(store.verify(&tokens.access_token).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dcr_only_paired_route_can_add_manual_account() {
        let dir = temp_dir("dcr-add-manual");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, clock.clone());
        let armed = store.arm(false).unwrap();
        let dcr = store.register(&redirects(), "client_secret_post").unwrap();
        let dcr_tokens = authorize_exchange(
            &store,
            &dcr.client_id,
            &dcr.client_secret,
            "client_secret_post",
            &armed.pin,
        );
        assert!(store.verify(&dcr_tokens.access_token).unwrap());
        let manual = store.arm(true).unwrap();
        let client = manual.client.clone().unwrap();
        let manual_tokens = authorize_exchange(
            &store,
            &client.client_id,
            &client.client_secret,
            "client_secret_basic",
            &manual.pin,
        );
        assert!(store.verify(&manual_tokens.access_token).unwrap());
        assert!(store.verify(&dcr_tokens.access_token).unwrap());
        assert_eq!(store.accounts().unwrap().len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn state_size_bound_fits_eight_accounts_with_maximum_redirects() {
        let dir = temp_dir("size-bound");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, clock.clone());
        let armed = store.arm(false).unwrap();
        let mut redirects =
            vec!["https://oauth-redirect.googleusercontent.com/r/test-app".to_owned()];
        for index in 0..9 {
            redirects.push(format!(
                "https://oauth-redirect.googleusercontent.com/r/test-app-{index}"
            ));
        }
        for _ in 0..8 {
            let registered = store.register(&redirects, "client_secret_post").unwrap();
            let verifier = opaque_token().unwrap();
            let request = auth_request(&registered.client_id, &verifier);
            let code = store.authorize(&request, &armed.pin).unwrap();
            let tokens = store
                .exchange(&ExchangeRequest {
                    client_id: registered.client_id.clone(),
                    client_secret: registered.client_secret.clone(),
                    auth_method: "client_secret_post".into(),
                    code,
                    verifier,
                    redirect_uri: request.redirect_uri.clone(),
                    resource: request.resource.clone(),
                })
                .unwrap();
            assert!(store.verify(&tokens.access_token).unwrap());
        }
        let bytes = fs::read(store.path()).unwrap();
        assert!(
            bytes.len() > 8192,
            "multi-account state exceeds the old single-account bound"
        );
        assert!(bytes.len() <= STATE_MAX_BYTES);
        assert_eq!(store.accounts().unwrap().len(), 8);
        let mut raw: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let template = raw["clients"][0].clone();
        let mut clients = Vec::new();
        for index in 0..=MAX_CLIENTS {
            let mut client = template.clone();
            client["id"] = serde_json::json!(format!("{index:0>43}"));
            clients.push(client);
        }
        raw["clients"] = serde_json::Value::Array(clients);
        raw["codes"] = serde_json::json!([]);
        raw["tokens"] = serde_json::json!([]);
        write_private_atomic(store.path(), &serde_json::to_vec(&raw).unwrap()).unwrap();
        assert_eq!(store.status().unwrap_err(), StateError::Malformed);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_state_and_bounded_reads_are_refused() {
        let dir = temp_dir("oversized");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, Arc::clone(&clock));
        fs::write(store.path(), vec![b' '; STATE_MAX_BYTES + 1]).unwrap();
        assert_eq!(store.status().unwrap_err(), StateError::TooLarge);
        assert_eq!(store.paired().unwrap_err(), StateError::TooLarge);

        let exact = dir.join("exact.json");
        fs::write(&exact, vec![b' '; STATE_MAX_BYTES]).unwrap();
        assert_eq!(
            read_bounded(&exact, STATE_MAX_BYTES)
                .unwrap()
                .unwrap()
                .len(),
            STATE_MAX_BYTES
        );
        let over = dir.join("over.json");
        fs::write(&over, vec![b' '; STATE_MAX_BYTES + 1]).unwrap();
        assert_eq!(
            read_bounded(&over, STATE_MAX_BYTES).unwrap_err(),
            StateError::TooLarge
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
