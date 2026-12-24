use comgu_core_mcp_admission::{Purpose, RouteCredentials, Surface};
use comgu_legacy_dry_run_candidate::existing_routes::{
    ExistingRouteObservation::{self, ConfirmedAbsent, Present, Unavailable},
    RouteRecovery::{
        self, InvalidCredentialPair, MissingRecord, RecordTooLarge, UnavailableRecord,
        UnsupportedRecord,
    },
    recover_existing_routes,
};

// Inert placeholders; the v4 writer's two-field JSON.stringify layout, not real secrets.
const V4_PAIR: &[u8] = br#"{"core":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","desktop":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#;
const CORE: &[u8] = b"/mcp/core/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const DESKTOP: &[u8] = b"/mcp/desktop/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const CORE_META: &[u8] =
    b"/.well-known/oauth-protected-resource/mcp/core/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const DESKTOP_META: &[u8] =
    b"/.well-known/oauth-protected-resource/mcp/desktop/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[test]
fn writer_bytes_preserve_only_the_original_two_path_shapes_in_the_matcher() {
    let pair: RouteCredentials = recover_existing_routes(Present(V4_PAIR)).unwrap();
    for (raw, surface, purpose) in [
        (CORE, Surface::Core, Purpose::Mcp),
        (DESKTOP, Surface::Desktop, Purpose::Mcp),
        (CORE_META, Surface::Core, Purpose::ProtectedResourceMetadata),
        (
            DESKTOP_META,
            Surface::Desktop,
            Purpose::ProtectedResourceMetadata,
        ),
    ] {
        let admitted = pair.admit_path(raw).unwrap();
        assert_eq!((admitted.surface(), admitted.purpose()), (surface, purpose));
    }
}

#[test]
fn restored_core_and_desktop_credentials_are_not_interchangeable() {
    let pair = recover_existing_routes(Present(V4_PAIR)).unwrap();
    for raw in [
        b"/mcp/core/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".as_slice(),
        b"/mcp/desktop/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        b"/.well-known/oauth-protected-resource/mcp/core/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        b"/.well-known/oauth-protected-resource/mcp/desktop/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        // A recovered v4 record predates the Gemini combined route.
        b"/mcp/gemini/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        b"/mcp/gemini/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        b"/.well-known/oauth-protected-resource/mcp/gemini/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    ] {
        assert!(pair.admit_path(raw).is_err());
    }
}

#[test]
fn confirmed_absence_unavailability_and_damaged_record_are_recovery_not_enrollment() {
    for (seen, expected) in [
        (ConfirmedAbsent, MissingRecord),
        (Unavailable, UnavailableRecord),
        (Present(b""), UnsupportedRecord),
    ] {
        assert_recovery(seen, expected);
    }
}

#[test]
fn incomplete_arrays_unknown_and_duplicate_members_fail_without_precedence() {
    for raw in [
        br#"{"core":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}"#.as_slice(),
        br#"["AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"]"#,
        br#"{"desktop":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","core":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","extra":false}"#,
        br#"{"desktop":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","core":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","core":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}"#,
        br#"{"desktop":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","core":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","\u0063ore":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}"#,
        br#"{"desktop":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","core":null}"#,
    ] {
        assert_recovery(Present(raw), UnsupportedRecord);
    }
}

#[test]
fn malformed_invalid_utf8_and_escaped_value_are_refused_without_repair_or_matcher() {
    let invalid =
        b"{\"core\":\"\xff\",\"desktop\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"}";
    for raw in [
        &V4_PAIR[..V4_PAIR.len() - 1],
        invalid.as_slice(),
        br#"{"core":"\u0041AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","desktop":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#,
        br#"{"core":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","desktop":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}{}"#,
    ] {
        assert_recovery(Present(raw), UnsupportedRecord);
    }
}

#[test]
fn equal_noncanonical_and_wrong_size_values_never_form_an_opaque_pair() {
    for raw in [
        br#"{"core":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","desktop":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}"#.as_slice(),
        br#"{"core":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=","desktop":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#,
        br#"{"core":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA ","desktop":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#,
        br#"{"core":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","desktop":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#,
    ] {
        assert_recovery(Present(raw), InvalidCredentialPair);
    }
}

#[test]
fn fully_valid_record_at_exact_cap_passes_and_one_more_byte_fails() {
    let mut bytes = V4_PAIR.to_vec();
    bytes.resize(512, b' ');
    let pair = recover_existing_routes(Present(&bytes)).unwrap();
    assert!(pair.admit_path(CORE).is_ok());
    bytes.push(b' ');
    assert_recovery(Present(&bytes), RecordTooLarge);
}

#[test]
fn success_and_failure_diagnostics_do_not_display_synthetic_values() {
    let pair = recover_existing_routes(Present(V4_PAIR)).unwrap();
    assert_eq!(format!("{pair:?}"), "RouteCredentials([redacted])");
    let damaged = &V4_PAIR[..V4_PAIR.len() - 1];
    let issue = recover_existing_routes(Present(damaged)).unwrap_err();
    let shown = format!("{issue:?}");
    assert!(!shown.contains("AAAAAAAA") && !shown.contains("bbbbbbbb"));
}

fn assert_recovery(input: ExistingRouteObservation<'_>, wanted: RouteRecovery) {
    assert_eq!(recover_existing_routes(input).unwrap_err(), wanted);
}
