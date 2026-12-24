//! Pure credential-path selection for ComGu Core, Desktop and the Gemini
//! combined surface.
//!
//! Matching this layer is **not** a tool grant, approved Origin/Host, or
//! authentication for any other subsystem. Transport and live authorization
//! are separately required. No raw URL, token, or request body is returned.
#![forbid(unsafe_code)]

use std::fmt;
use subtle::ConstantTimeEq;

const TOKEN_LEN: usize = 43;
const PROTECTED_RESOURCE_PREFIX: &[u8] = b"/.well-known/oauth-protected-resource";
const CORE_PREFIX: &[u8] = b"/mcp/core/";
const DESKTOP_PREFIX: &[u8] = b"/mcp/desktop/";
const GEMINI_PREFIX: &[u8] = b"/mcp/gemini/";

/// The one surface identity shared by route admission and the discovery
/// exposure cache.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Surface {
    Core,
    Desktop,
    /// The Gemini combined surface: Core and Desktop tools on one tokenized
    /// path. ChatGPT keeps the separate Core and Desktop surfaces.
    Gemini,
}

impl Surface {
    /// Position in the fixed Core, Desktop, Gemini order used by per-surface
    /// tables.
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Core => 0,
            Self::Desktop => 1,
            Self::Gemini => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Purpose {
    Mcp,
    ProtectedResourceMetadata,
}

/// Proof of a matching route credential for this particular path. Constructed
/// only by `RouteCredentials::admit_path`. Callers must not cache this as
/// authority, promote metadata matching into MCP dispatch, or share it between
/// requests. Scope and live permission enforcement still belong to dispatch.
#[must_use]
#[derive(Debug)]
pub struct AdmittedPath {
    surface: Surface,
    purpose: Purpose,
}

impl AdmittedPath {
    #[must_use]
    pub const fn surface(&self) -> Surface {
        self.surface
    }

    #[must_use]
    pub const fn purpose(&self) -> Purpose {
        self.purpose
    }
}

/// A single public failure for malformed, incomplete or unmatched paths.
/// No variation distinguishes an enrolled surface, missing credential or
/// a different surface's credential. HTTP response ownership is external.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NotFound;

impl NotFound {
    pub const HTTP_STATUS: u16 = 404;
    pub const ERROR_LABEL: &'static str = "not_found";
}

/// Invalid local credential configuration. No credentials or input values
/// are returned; the owner must decide how to report a local startup error
/// without implicitly rotating an existing connector configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvalidCredentialSet {
    InvalidShape,
    NotIndependent,
}

pub struct RouteCredentials {
    core: [u8; TOKEN_LEN],
    desktop: [u8; TOKEN_LEN],
    gemini: Option<[u8; TOKEN_LEN]>,
}

impl fmt::Debug for RouteCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RouteCredentials([redacted])")
    }
}

fn token_shape(input: &[u8]) -> Option<&[u8; TOKEN_LEN]> {
    let array: &[u8; TOKEN_LEN] = input.try_into().ok()?;
    if array
        .iter()
        .all(|&byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        Some(array)
    } else {
        None
    }
}

fn independent(left: &[u8; TOKEN_LEN], right: &[u8; TOKEN_LEN]) -> bool {
    !bool::from(left.as_slice().ct_eq(right.as_slice()))
}

impl RouteCredentials {
    /// Accepts the three preloaded configured values only: Core, Desktop and
    /// the Gemini combined route. Does not open a profile, generate secrets,
    /// or trim/decode/canonicalize values.
    pub fn new(core: &[u8], desktop: &[u8], gemini: &[u8]) -> Result<Self, InvalidCredentialSet> {
        let core = token_shape(core).ok_or(InvalidCredentialSet::InvalidShape)?;
        let desktop = token_shape(desktop).ok_or(InvalidCredentialSet::InvalidShape)?;
        let gemini = token_shape(gemini).ok_or(InvalidCredentialSet::InvalidShape)?;
        if !independent(core, desktop)
            || !independent(core, gemini)
            || !independent(desktop, gemini)
        {
            return Err(InvalidCredentialSet::NotIndependent);
        }
        Ok(Self {
            core: *core,
            desktop: *desktop,
            gemini: Some(*gemini),
        })
    }

    /// Two-surface matcher for a recovered v4.1.7 credential record, which
    /// predates the Gemini combined route. Core and Desktop are admitted; the
    /// Gemini path is never admitted by this matcher.
    pub fn from_pair(core: &[u8], desktop: &[u8]) -> Result<Self, InvalidCredentialSet> {
        let core = token_shape(core).ok_or(InvalidCredentialSet::InvalidShape)?;
        let desktop = token_shape(desktop).ok_or(InvalidCredentialSet::InvalidShape)?;
        if !independent(core, desktop) {
            return Err(InvalidCredentialSet::NotIndependent);
        }
        Ok(Self {
            core: *core,
            desktop: *desktop,
            gemini: None,
        })
    }

    /// Consumes the exact, non-decoded raw path component. The HTTP adapter
    /// validates the request-target form and separates any query at the first
    /// literal '?' before calling this function, as v4.1.7 does. Do not pass a
    /// framework-normalized URI/path. Enforces literal surface/metadata prefixes,
    /// one base64url-alphabet segment of exactly 43 bytes, and no suffix or
    /// alternate spelling. The credential comparison uses equal-length slices
    /// and the established `subtle::ConstantTimeEq` helper.
    pub fn admit_path(&self, path: &[u8]) -> Result<AdmittedPath, NotFound> {
        let (purpose, route) = if let Some(route) = path.strip_prefix(PROTECTED_RESOURCE_PREFIX) {
            (Purpose::ProtectedResourceMetadata, route)
        } else {
            (Purpose::Mcp, path)
        };
        let (surface, supplied, expected) = if let Some(supplied) = route.strip_prefix(CORE_PREFIX)
        {
            (Surface::Core, supplied, Some(&self.core))
        } else if let Some(supplied) = route.strip_prefix(DESKTOP_PREFIX) {
            (Surface::Desktop, supplied, Some(&self.desktop))
        } else if let Some(supplied) = route.strip_prefix(GEMINI_PREFIX) {
            (Surface::Gemini, supplied, self.gemini.as_ref())
        } else {
            return Err(NotFound);
        };
        let expected = expected.ok_or(NotFound)?;
        let supplied = token_shape(supplied).ok_or(NotFound)?;
        if !bool::from(supplied.as_slice().ct_eq(expected.as_slice())) {
            return Err(NotFound);
        }
        Ok(AdmittedPath { surface, purpose })
    }
}
