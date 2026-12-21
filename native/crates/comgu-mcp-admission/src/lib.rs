//! Pure credential-path selection for ComGu Core and Desktop.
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Surface {
    Core,
    Desktop,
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

impl RouteCredentials {
    /// Accepts the two preloaded configured values only. Does not open a
    /// profile, generate secrets, or trim/decode/canonicalize values.
    pub fn new(core: &[u8], desktop: &[u8]) -> Result<Self, InvalidCredentialSet> {
        let core = token_shape(core).ok_or(InvalidCredentialSet::InvalidShape)?;
        let desktop = token_shape(desktop).ok_or(InvalidCredentialSet::InvalidShape)?;
        if bool::from(core.as_slice().ct_eq(desktop.as_slice())) {
            return Err(InvalidCredentialSet::NotIndependent);
        }
        Ok(Self {
            core: *core,
            desktop: *desktop,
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
            (Surface::Core, supplied, &self.core)
        } else if let Some(supplied) = route.strip_prefix(DESKTOP_PREFIX) {
            (Surface::Desktop, supplied, &self.desktop)
        } else {
            return Err(NotFound);
        };
        let supplied = token_shape(supplied).ok_or(NotFound)?;
        if !bool::from(supplied.as_slice().ct_eq(expected.as_slice())) {
            return Err(NotFound);
        }
        Ok(AdmittedPath { surface, purpose })
    }
}
