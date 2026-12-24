use comgu_core_mcp_admission::{
    InvalidCredentialSet, NotFound, Purpose, RouteCredentials, Surface,
};

const CORE: &[u8; 43] = &[b'A'; 43];
const DESKTOP: &[u8; 43] = &[b'B'; 43];
const GEMINI: &[u8; 43] = &[b'C'; 43];
const UNRELATED: &[u8; 43] = &[b'Z'; 43];
const CORE_PATH: &[u8] = b"/mcp/core/";
const DESKTOP_PATH: &[u8] = b"/mcp/desktop/";
const GEMINI_PATH: &[u8] = b"/mcp/gemini/";
const PRM: &[u8] = b"/.well-known/oauth-protected-resource";

fn credential_set() -> RouteCredentials {
    RouteCredentials::new(CORE, DESKTOP, GEMINI).expect("three independent, synthetic credentials")
}

#[test]
fn positive_v4_route_scope_and_metadata_are_separate() {
    let credentials = credential_set();
    for (lane, token, expected) in [
        (CORE_PATH, CORE, Surface::Core),
        (DESKTOP_PATH, DESKTOP, Surface::Desktop),
        (GEMINI_PATH, GEMINI, Surface::Gemini),
    ] {
        for (prefix, purpose) in [
            (b"".as_slice(), Purpose::Mcp),
            (PRM, Purpose::ProtectedResourceMetadata),
        ] {
            let path = [prefix, lane, token].concat();
            let admission = credentials
                .admit_path(&path)
                .expect("right synthetic scope");
            assert_eq!(admission.surface(), expected);
            assert_eq!(admission.purpose(), purpose);
        }
    }
}

#[test]
fn ordinary_misses_have_one_public_error() {
    let credentials = credential_set();
    let routes = [
        b"/mcp/core".to_vec(),
        b"/mcp/desktop".to_vec(),
        b"/mcp/gemini".to_vec(),
        [CORE_PATH, DESKTOP].concat(),
        [DESKTOP_PATH, CORE].concat(),
        [GEMINI_PATH, CORE].concat(),
        [GEMINI_PATH, DESKTOP].concat(),
        [CORE_PATH, GEMINI].concat(),
        [DESKTOP_PATH, GEMINI].concat(),
        [PRM, CORE_PATH, DESKTOP].concat(),
        [PRM, DESKTOP_PATH, CORE].concat(),
        [PRM, GEMINI_PATH, CORE].concat(),
        [PRM, GEMINI_PATH, DESKTOP].concat(),
        [PRM, CORE_PATH, GEMINI].concat(),
        [PRM, DESKTOP_PATH, GEMINI].concat(),
        [CORE_PATH, UNRELATED].concat(),
        [GEMINI_PATH, UNRELATED].concat(),
    ];
    for route in routes {
        assert_eq!(credentials.admit_path(&route).unwrap_err(), NotFound);
    }
    assert_eq!(NotFound::HTTP_STATUS, 404);
    assert_eq!(NotFound::ERROR_LABEL, "not_found");
}

#[test]
fn recovered_v4_pair_never_admits_the_gemini_combined_route() {
    let pair = RouteCredentials::from_pair(CORE, DESKTOP).expect("two independent credentials");
    assert_eq!(
        pair.admit_path(&[CORE_PATH, CORE].concat())
            .unwrap()
            .surface(),
        Surface::Core
    );
    assert_eq!(
        pair.admit_path(&[DESKTOP_PATH, DESKTOP].concat())
            .unwrap()
            .surface(),
        Surface::Desktop
    );
    for route in [
        [GEMINI_PATH, GEMINI].concat(),
        [GEMINI_PATH, CORE].concat(),
        [PRM, GEMINI_PATH, GEMINI].concat(),
    ] {
        assert_eq!(pair.admit_path(&route).unwrap_err(), NotFound);
    }
}

#[test]
fn raw_paths_never_accept_normalization_or_alternate_spellings() {
    // These are synthetic shape-rejection cases, not probes against a host.
    let credentials = credential_set();
    let routes = [
        [b"/mcp/Core/", CORE.as_slice()].concat(),
        [b"/mcp/core//", CORE.as_slice()].concat(),
        [b"/mcp//core/", CORE.as_slice()].concat(),
        [b"/mcp/./core/", CORE.as_slice()].concat(),
        [b"/mcp/core".as_slice(), b"%2F", CORE.as_slice()].concat(),
        [CORE_PATH, b"%41", &CORE[1..]].concat(),
        [CORE_PATH, CORE, b"/"].concat(),
        [CORE_PATH, CORE, b"#suffix"].concat(),
        [CORE_PATH, CORE, b"?must-be-separated-at-http-entry"].concat(),
        [CORE_PATH, CORE, b"="].concat(),
        [CORE_PATH, &CORE[..42]].concat(),
        [b"http://127.0.0.1", CORE_PATH, CORE].concat(),
        [PRM, b"/mcp/core", b" "].concat(),
        [b"/mcp/Gemini/", GEMINI.as_slice()].concat(),
        [GEMINI_PATH, b"%43", &GEMINI[1..]].concat(),
        [GEMINI_PATH, GEMINI, b"/"].concat(),
        [GEMINI_PATH, &GEMINI[..42]].concat(),
    ];
    for route in routes {
        assert_eq!(credentials.admit_path(&route).unwrap_err(), NotFound);
    }
}

#[test]
fn malformed_or_unindependent_configuration_is_rejected_without_exposing_it() {
    let mut invalid = *DESKTOP;
    invalid[1] = b'!';
    assert_eq!(
        RouteCredentials::new(CORE, &invalid, GEMINI).unwrap_err(),
        InvalidCredentialSet::InvalidShape
    );
    assert_eq!(
        RouteCredentials::new(CORE, &CORE[..42], GEMINI).unwrap_err(),
        InvalidCredentialSet::InvalidShape
    );
    let mut invalid_gemini = *GEMINI;
    invalid_gemini[42] = b'=';
    assert_eq!(
        RouteCredentials::new(CORE, DESKTOP, &invalid_gemini).unwrap_err(),
        InvalidCredentialSet::InvalidShape
    );
    assert_eq!(
        RouteCredentials::new(CORE, CORE, GEMINI).unwrap_err(),
        InvalidCredentialSet::NotIndependent
    );
    assert_eq!(
        RouteCredentials::new(CORE, DESKTOP, CORE).unwrap_err(),
        InvalidCredentialSet::NotIndependent
    );
    assert_eq!(
        RouteCredentials::new(CORE, DESKTOP, DESKTOP).unwrap_err(),
        InvalidCredentialSet::NotIndependent
    );
    assert_eq!(
        RouteCredentials::from_pair(CORE, CORE).unwrap_err(),
        InvalidCredentialSet::NotIndependent
    );
    assert_eq!(
        format!("{:?}", credential_set()),
        "RouteCredentials([redacted])"
    );
}

#[test]
fn match_result_debug_contains_scope_only() {
    let credentials = credential_set();
    let ok = credentials
        .admit_path(&[PRM, DESKTOP_PATH, DESKTOP].concat())
        .unwrap();
    assert_eq!(
        format!("{ok:?}"),
        "AdmittedPath { surface: Desktop, purpose: ProtectedResourceMetadata }"
    );
    let gemini = credentials
        .admit_path(&[GEMINI_PATH, GEMINI].concat())
        .unwrap();
    assert_eq!(
        format!("{gemini:?}"),
        "AdmittedPath { surface: Gemini, purpose: Mcp }"
    );
    assert_eq!(format!("{NotFound:?}"), "NotFound");
}
