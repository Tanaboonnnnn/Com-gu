//! Read-only handoff for an already-observed v4.1.7 MCP route credential record.
//! This module cannot select a profile, open a file, start a listener, enroll,
//! rotate credentials, validate a tunnel, or verify a login.

use crate::Object;
use comgu_core_mcp_admission::RouteCredentials;
use serde::Deserialize;

const MAX_EXISTING_RECORD_BYTES: usize = 512;

/// The caller must already be authorized to read this exact existing
/// same-account record, and separately establish the selected profile and
/// current snapshot. These labels cannot witness ownership or freshness.
/// The observation deliberately has no Debug or Clone implementation.
pub enum ExistingRouteObservation<'a> {
    ConfirmedAbsent,
    Unavailable,
    Present(&'a [u8]),
}

/// Internal recovery diagnostics only; never include input or parser errors.
/// No outcome recommends enrollment or a replacement endpoint identity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouteRecovery {
    MissingRecord,
    UnavailableRecord,
    RecordTooLarge,
    UnsupportedRecord,
    InvalidCredentialPair,
}

// The writer emits exactly these two values, in the base64url alphabet.
// Accepted strings borrow from the approved bytes; escaped values are not
// repaired for admission. The deserializer can use temporary scratch to
// decode an escape before refusing the value that cannot be borrowed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriterRecord<'a> {
    core: &'a str,
    desktop: &'a str,
}

/// Decodes the v4 writer's object into the existing opaque route matcher.
/// Any conservative rejection here is a recovery task, not fresh setup.
/// Even success is not endpoint readiness, provider proof, or a tool grant.
pub fn recover_existing_routes(
    observation: ExistingRouteObservation<'_>,
) -> Result<RouteCredentials, RouteRecovery> {
    let bytes = match observation {
        ExistingRouteObservation::ConfirmedAbsent => return Err(RouteRecovery::MissingRecord),
        ExistingRouteObservation::Unavailable => return Err(RouteRecovery::UnavailableRecord),
        ExistingRouteObservation::Present(bytes) => bytes,
    };
    if bytes.len() > MAX_EXISTING_RECORD_BYTES {
        return Err(RouteRecovery::RecordTooLarge);
    }
    let utf8 = std::str::from_utf8(bytes).map_err(|_| RouteRecovery::UnsupportedRecord)?;
    let Object(pair) = serde_json::from_str::<Object<WriterRecord<'_>>>(utf8)
        .map_err(|_| RouteRecovery::UnsupportedRecord)?;
    RouteCredentials::from_pair(pair.core.as_bytes(), pair.desktop.as_bytes())
        .map_err(|_| RouteRecovery::InvalidCredentialPair)
}
