//! Pairing and token state for the Gemini gateway.
//!
//! The persisted JSON stores only SHA-256 digests of the pairing PIN, client
//! secret, authorization code, access token and refresh token, plus their
//! expiries. Plaintext tokens exist only in the token response returned over
//! loopback. Every exchange and refresh persists the complete `tokens`
//! object before returning, so a restart restores a usable refresh grant and
//! an access-token expiry never requires re-pairing.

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
    CryptoError, ct_eq, digest_b64, grouped_pin, normalize_grouped_pin, opaque_token, random_bytes,
};
use crate::issuer::{RouteKind, google_callback};

pub const PAIR_TTL_MS: u64 = 300_000;
pub const CODE_TTL_MS: u64 = 90_000;
pub const ACCESS_TTL_MS: u64 = 900_000;
pub const REFRESH_TTL_MS: u64 = 30 * 86_400_000;
pub const MAX_SAFE_INT: u64 = (1_u64 << 53) - 1;
pub const STATE_MAX_BYTES: usize = 8192;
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client: Option<ClientRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code: Option<CodeRecord>,
    #[serde(default)]
    paired: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tokens: Option<TokenRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PairWindow {
    pin: String,
    until: u64,
    tries: u32,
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
    hash: String,
    challenge: String,
    redirect: String,
    until: u64,
}

/// Persisted token record. Only digests and expiries are stored.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TokenRecord {
    access: String,
    #[serde(rename = "accessUntil")]
    access_until: u64,
    refresh: String,
    #[serde(rename = "refreshUntil")]
    refresh_until: u64,
}

impl State {
    fn blank(issuer: &str, route_kind: RouteKind, grant_scope: &str) -> Self {
        Self {
            version: 1,
            issuer: issuer.to_owned(),
            route_kind: route_kind.as_str().to_owned(),
            grant_scope: Some(grant_scope.to_owned()),
            redirect: None,
            pair: None,
            client: None,
            code: None,
            paired: false,
            tokens: None,
        }
    }
}

/// Validate origin and previous immutable grant before a native owner can
/// stage an explicit same-route re-pair; never surface stored secret material.
pub(crate) fn tailscale_regrant_source(bytes: &[u8], issuer: &str, prior_grant: &str) -> bool {
    bytes.len() <= STATE_MAX_BYTES
        && serde_json::from_slice::<State>(bytes).is_ok_and(|s| {
            s.version == 1
                && s.issuer == issuer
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

fn client_ready(state: &State) -> bool {
    state
        .client
        .as_ref()
        .is_some_and(|client| safe_token(&client.id) && safe_token(&client.secret))
}

fn window_open(state: &State, now: u64) -> bool {
    !state.paired
        && state.code.is_none()
        && state.tokens.is_none()
        && state
            .pair
            .as_ref()
            .is_some_and(|pair| safe_token(&pair.pin) && active(pair.until, now) && pair.tries < 5)
}

fn resumable(state: &State, now: u64) -> bool {
    state.paired
        && state.pair.is_none()
        && state.code.is_none()
        && client_ready(state)
        && state.tokens.as_ref().is_some_and(|tokens| {
            safe_token(&tokens.access)
                && safe_token(&tokens.refresh)
                && valid_time(tokens.access_until)
                && active(tokens.refresh_until, now)
                && tokens.access_until <= tokens.refresh_until
        })
}

fn tokens_complete(state: &State) -> bool {
    state.paired
        && state.pair.is_none()
        && state.code.is_none()
        && client_ready(state)
        && state.tokens.as_ref().is_some_and(|tokens| {
            safe_token(&tokens.access)
                && safe_token(&tokens.refresh)
                && valid_time(tokens.access_until)
                && valid_time(tokens.refresh_until)
                && tokens.access_until <= tokens.refresh_until
        })
}

fn expired_pairing(state: &State, now: u64) -> bool {
    if !state.paired || state.pair.is_some() || !client_ready(state) {
        return false;
    }
    let expired = |until: u64| valid_time(until) && until <= now;
    if let Some(code) = &state.code {
        return state.tokens.is_none()
            && safe_token(&code.hash)
            && safe_token(&code.challenge)
            && expired(code.until);
    }
    state.tokens.as_ref().is_some_and(|tokens| {
        safe_token(&tokens.access)
            && safe_token(&tokens.refresh)
            && expired(tokens.access_until)
            && expired(tokens.refresh_until)
    })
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
    let Some(client) = state.client.as_ref() else {
        return false;
    };
    let method_ok = auth_method == client.auth_method
        || (client.manual && matches!(auth_method, "client_secret_basic" | "client_secret_post"));
    method_ok
        && client.id == client_id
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
    revoke_epoch: Arc<AtomicU64>,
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
        let state: State = serde_json::from_slice(&bytes).map_err(|_| StateError::Malformed)?;
        if state.version != 1 {
            return Err(StateError::VersionUnsupported);
        }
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

    pub(crate) fn epoch_current(&self, epoch: u64) -> bool {
        epoch & 1 == 0
            && !self.revoke_failed.load(Ordering::Acquire)
            && self.current_epoch() == epoch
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
        Ok(self.load()?.paired && self.grant.is_current() && self.epoch_current(epoch))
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
        let tokens = state.tokens.as_ref();
        Ok(PairingStatus {
            paired: state.paired,
            has_tokens: tokens.is_some(),
            resumable: resumable(&state, now),
            access_active: tokens
                .is_some_and(|tokens| tokens_complete(&state) && active(tokens.access_until, now)),
            refresh_active: tokens
                .is_some_and(|tokens| tokens_complete(&state) && active(tokens.refresh_until, now)),
        })
    }

    fn ticket(&self, state: &State, epoch: u64) -> Option<PendingPairTicket> {
        if !window_open(state, self.now())
            || !client_ready(state)
            || !self.grant.is_current()
            || !self.epoch_current(epoch)
        {
            return None;
        }
        let client = state.client.as_ref().filter(|c| c.manual)?;
        let pair = state.pair.as_ref()?;
        Some(PendingPairTicket {
            instance: Arc::downgrade(&self.revoke_epoch),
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
        let epoch = self.current_epoch();
        let _guard = self.begin_mutation(epoch, Rejection::WindowInactive)?;
        Ok(self.ticket(&self.load()?, epoch))
    }

    /// Remaining lifetime of this exact durable generation. Clamp to the original
    /// monotonic deadline as well, so moving the OS clock back never extends a PIN.
    pub fn pending_pair_remaining_ms(&self, expected: &PendingPairTicket) -> Option<u64> {
        let epoch = self.current_epoch();
        let _guard = self.begin_mutation(epoch, Rejection::WindowInactive).ok()?;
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
            && self.epoch_current(epoch)
        {
            ticket.presentation_hint.store(hint, Ordering::Relaxed);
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
        held.bundle = Some((ticket, armed.clone(), deadline));
        Ok(())
    }

    /// View/Create is idempotent. A live durable record without this process's
    /// original bundle cannot be recovered: only an explicitly confirmed exact
    /// generation can be replaced, never a concurrent later generation.
    pub fn owner_pair(
        &self,
        replace: Option<&PendingPairTicket>,
    ) -> Result<(Armed, PendingPairTicket), Failure> {
        let epoch = self.current_epoch();
        let _guard = self.begin_mutation(epoch, Rejection::WindowInactive)?;
        let state = self.load()?;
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
            // Do not replace an active DCR or malformed manual client silently.
            (None, None) if window_open(&state, self.now()) => {
                return Err(Rejection::WindowInactive.into());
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
        let epoch = self.current_epoch();
        let _mutation = self.begin_mutation(epoch, Rejection::WindowInactive)?;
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
        let state = self.load()?;
        let occupied = state.paired || state.code.is_some() || state.tokens.is_some();
        if occupied && !(manual && expired_pairing(&state, now)) {
            return Err(Rejection::WindowInactive.into());
        }
        let pin = match self.pin_style {
            PinStyle::Opaque => opaque_token()?,
            PinStyle::Grouped => grouped_pin()?,
        };
        let mut next = State::blank(&self.issuer, self.route_kind, &self.grant_scope);
        next.pair = Some(PairWindow {
            pin: pin_digest(self.pin_style, &pin),
            until: now + PAIR_TTL_MS,
            tries: 0,
        });
        let mut client = None;
        if manual {
            let client_id = opaque_token()?;
            let client_secret = opaque_token()?;
            next.client = Some(ClientRecord {
                id: client_id.clone(),
                secret: digest_b64(client_secret.as_bytes()),
                auth_method: "client_secret_basic".to_owned(),
                manual: true,
                redirects: Vec::new(),
            });
            client = Some(ClientCredentials {
                client_id,
                client_secret,
            });
        }
        self.save_current(&next, epoch, Rejection::WindowInactive)?;
        // Re-arming is a new intentional pairing window, including when
        // the old window had no tokens. Retire requests queued under the
        // earlier window before releasing the shared transaction gate.
        self.revoke_epoch
            .compare_exchange(epoch, epoch + 2, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Rejection::WindowInactive)?;
        Ok(Armed { pin, client })
    }

    pub fn register(
        &self,
        redirects: &[String],
        auth_method: &str,
    ) -> Result<RegisteredClient, Failure> {
        self.register_at_epoch(redirects, auth_method, self.current_epoch())
    }

    pub(crate) fn register_at_epoch(
        &self,
        redirects: &[String],
        auth_method: &str,
        epoch: u64,
    ) -> Result<RegisteredClient, Failure> {
        let _mutation = self.begin_mutation(epoch, Rejection::WindowInactive)?;
        let now = self.now();
        let mut state = self.load()?;
        if !window_open(&state, now) || state.client.is_some() {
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
        let client_id = opaque_token()?;
        let client_secret = if auth_method == "none" {
            String::new()
        } else {
            opaque_token()?
        };
        state.client = Some(ClientRecord {
            id: client_id.clone(),
            secret: digest_b64(client_secret.as_bytes()),
            auth_method: auth_method.to_owned(),
            manual: false,
            redirects: redirects.to_vec(),
        });
        self.save_current(&state, epoch, Rejection::WindowInactive)?;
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
        let callback_matches = state.client.as_ref().is_some_and(|client| {
            client.redirects.contains(&request.redirect_uri)
                || (client.manual
                    && client.redirects.is_empty()
                    && google_callback(&request.redirect_uri))
        });
        Ok(AuthInspection {
            window_active: window_open(&state, now),
            client_matches: state
                .client
                .as_ref()
                .is_some_and(|client| client.id == request.client_id),
            callback_matches,
            pkce_shape: safe_token(&request.code_challenge)
                && request.code_challenge_method == "S256",
            resource_matches: request.resource_or_default(&audience) == audience,
            state_valid: valid_state(&request.state),
        })
    }

    pub fn authorize(&self, request: &AuthRequest, pin: &str) -> Result<String, Failure> {
        self.authorize_at_epoch(request, pin, self.current_epoch())
    }

    pub(crate) fn authorize_at_epoch(
        &self,
        request: &AuthRequest,
        pin: &str,
        epoch: u64,
    ) -> Result<String, Failure> {
        let _mutation = self.begin_mutation(epoch, Rejection::WindowInactive)?;
        let now = self.now();
        let mut state = self.load()?;
        if !window_open(&state, now) {
            return Err(Rejection::WindowInactive.into());
        }
        if !client_ready(&state) {
            return Err(Rejection::StateIncomplete.into());
        }
        let Some(client) = state.client.clone() else {
            return Err(Rejection::ClientMismatch.into());
        };
        if request.client_id != client.id {
            return Err(Rejection::ClientMismatch.into());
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
            self.save_current(&state, epoch, Rejection::WindowInactive)?;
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
            if let Some(record) = state.client.as_mut() {
                record.redirects = vec![request.redirect_uri.clone()];
            }
        }
        state.pair = None;
        let code = opaque_token()?;
        state.code = Some(CodeRecord {
            hash: digest_b64(code.as_bytes()),
            challenge: request.code_challenge.clone(),
            redirect: request.redirect_uri.clone(),
            until: now + CODE_TTL_MS,
        });
        state.paired = true;
        self.save_current(&state, epoch, Rejection::WindowInactive)?;
        self.clear_pair_details();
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
        if !state.paired || state.pair.is_some() || state.tokens.is_some() || !client_ready(&state)
        {
            return Err(Rejection::NotPaired.into());
        }
        let Some(code) = state.code.clone() else {
            return Err(Rejection::CodeInvalid.into());
        };
        if !active(code.until, now) {
            return Err(Rejection::CodeExpired.into());
        }
        if !is_client(
            &state,
            &request.client_id,
            &request.client_secret,
            &request.auth_method,
        ) {
            return Err(Rejection::ClientMismatch.into());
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
        state.code = None;
        self.new_tokens(&mut state, now, epoch)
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
        if !state.paired {
            return Err(Rejection::NotPaired.into());
        }
        if state.pair.is_some() || state.code.is_some() {
            return Err(Rejection::StateIncomplete.into());
        }
        let Some(tokens) = state.tokens.clone() else {
            return Err(Rejection::NoTokens.into());
        };
        if !client_ready(&state)
            || !safe_token(&tokens.access)
            || !safe_token(&tokens.refresh)
            || !valid_time(tokens.access_until)
            || !valid_time(tokens.refresh_until)
            || tokens.access_until > tokens.refresh_until
        {
            return Err(Rejection::StateIncomplete.into());
        }
        if !is_client(
            &state,
            &request.client_id,
            &request.client_secret,
            &request.auth_method,
        ) {
            return Err(Rejection::ClientMismatch.into());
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
        self.new_tokens(&mut state, now, epoch)
    }

    fn new_tokens(
        &self,
        state: &mut State,
        now: u64,
        epoch: u64,
    ) -> Result<TokenResponse, Failure> {
        // The outer exchange/refresh holds the mutation guard. Current
        // owner and epoch checks happen just before issuing the durable state.
        let access = opaque_token()?;
        let refresh = opaque_token()?;
        state.tokens = Some(TokenRecord {
            access: digest_b64(access.as_bytes()),
            access_until: now + ACCESS_TTL_MS,
            refresh: digest_b64(refresh.as_bytes()),
            refresh_until: now + REFRESH_TTL_MS,
        });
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
        let Some(tokens) = state.tokens.as_ref() else {
            return Ok((VerifyStatus::Invalid, None));
        };
        if !tokens_complete(&state) {
            return Ok((VerifyStatus::Invalid, None));
        }
        let matches =
            digest.is_some_and(|digest| ct_eq(tokens.access.as_bytes(), digest.as_bytes()));
        if !matches {
            return Ok((VerifyStatus::Invalid, None));
        }
        if !active(tokens.refresh_until, now) {
            return Ok((VerifyStatus::RefreshExpired, None));
        }
        if !active(tokens.access_until, now) {
            return Ok((VerifyStatus::AccessExpired, None));
        }
        let Some(client) = state.client.as_ref() else {
            return Ok((VerifyStatus::Invalid, None));
        };
        // Unauthenticated requests never cause a workspace/settings scan.
        if !self.grant.is_current() || !self.epoch_current(epoch) {
            return Ok((VerifyStatus::Invalid, None));
        }
        let payload = serde_json::to_string(&[self.issuer.as_str(), client.id.as_str()])
            .map_err(|_| StateError::Malformed)?;
        Ok((VerifyStatus::Valid, Some(digest_b64(payload.as_bytes()))))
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
            if !resumable(&state, self.now()) {
                return false;
            }
            let Some(client) = state.client.as_ref() else {
                return false;
            };
            let valid = serde_json::to_string(&[self.issuer.as_str(), client.id.as_str()])
                .is_ok_and(|payload| {
                    ct_eq(
                        digest_b64(payload.as_bytes()).as_bytes(),
                        principal.as_bytes(),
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
        if before & 1 != 0 || before >= u64::MAX - 1 {
            return Err(StateError::Io);
        }
        self.revoke_epoch
            .compare_exchange(before, before + 1, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| StateError::Io)?;
        struct FinishEpoch<'a>(&'a AtomicU64, u64);
        impl Drop for FinishEpoch<'_> {
            fn drop(&mut self) {
                self.0.store(self.1, Ordering::Release);
            }
        }
        let _finish = FinishEpoch(&self.revoke_epoch, before + 2);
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
        let old_epoch = store.current_epoch();
        // New owner arm must retire the previous window even without a
        // separate revoke. The earlier request carries the original epoch.
        store.arm(false).unwrap();
        let rearmed_epoch = store.current_epoch();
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
        store.note_authorize_rejection(store.current_epoch(), Rejection::ClientMismatch);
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
        let request = auth_request(
            &new.client.as_ref().unwrap().client_id,
            &opaque_token().unwrap(),
        );
        assert!(store.authorize(&request, &new.pin).is_ok());
        assert!(store.owner_pair(Some(&current)).is_err() && store.owner_pair(None).is_err());
        assert!(store.pending_pair_remaining_ms(&current).is_none());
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
        (client.client_id, client.client_secret, tokens.refresh_token)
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
        let stored = json.get("tokens").expect("tokens object persisted");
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
        assert_eq!(error, Failure::Rejected(Rejection::NoTokens));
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
    fn expired_pairing_allows_manual_rearm() {
        let dir = temp_dir("rearm");
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let store = store(&dir, Arc::clone(&clock));
        let (_, _, _) = pair(&store);
        assert_eq!(
            store.arm(true).unwrap_err(),
            Failure::Rejected(Rejection::WindowInactive)
        );
        clock.store(1_000_000 + REFRESH_TTL_MS + 1, Ordering::SeqCst);
        assert!(store.arm(true).is_ok());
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
