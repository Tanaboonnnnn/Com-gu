use comgu_provider_classification::{
    LocalListener, Node, RouteConflict, SharedPolicy, TailscaleStatus,
};
use comgu_tailscale_serve_observer::{MAX_INPUT_BYTES, MAX_MAP_ENTRIES, ParseFailure, observe};

const SHARED: &str = "https://machine.fixture.ts.net/comgu";
const DEDICATED: &str = "https://machine.fixture.ts.net:8443";
const LOCAL: u16 = 43_827;
const NODE: Node<'static> = Node::Running {
    dns_name: "machine.fixture.ts.net.",
    shared_policy: SharedPolicy::Allows443,
};
const NONE: LocalListener = LocalListener::NoOwnerPortFree;
const FLAT_SHARED: &str = r#"{
 "TCP":{"443":{"HTTPS":true}},
 "Web":{"machine.fixture.ts.net:443":{"Handlers":{
   "/comgu":{"Proxy":"http://127.0.0.1:43827"},
   "/.well-known/oauth-protected-resource/comgu/mcp":{"Proxy":"http://127.0.0.1:43827/.well-known/oauth-protected-resource/mcp"},
   "/.well-known/oauth-authorization-server/comgu":{"Proxy":"http://127.0.0.1:43827/.well-known/oauth-authorization-server"}
 }}},
 "AllowFunnel":{"machine.fixture.ts.net:443":true}
}"#;
const FLAT_DEDICATED: &str = r#"{
 "TCP":{"8443":{"HTTPS":true}},
 "Web":{"machine.fixture.ts.net:8443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:43827/"}}}},
 "AllowFunnel":{"machine.fixture.ts.net:8443":true},
 "Services":{}
}"#;

fn status(raw: &str, issuer: &str) -> TailscaleStatus {
    observe(raw.as_bytes(), issuer, LOCAL)
        .unwrap()
        .classify(NODE, NONE)
}

#[test]
fn absent_map_is_only_a_need_for_verification() {
    for doc in ["null", "{}"] {
        assert_eq!(
            status(doc, SHARED),
            TailscaleStatus::NeedsVerification {
                mapped: false,
                foreground: false
            }
        );
    }
    let bound = observe(b"{}", SHARED, LOCAL).unwrap();
    assert_eq!(
        bound.classify(Node::Offline, NONE),
        TailscaleStatus::Offline
    );
}

#[test]
fn shared_maps_and_exact_dedicated_shapes_reach_typed_classifier() {
    assert_eq!(
        status(FLAT_SHARED, SHARED),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    );
    assert_eq!(
        status(FLAT_DEDICATED, DEDICATED),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    );
    let partial = FLAT_SHARED.replace(r#""/comgu":{"Proxy":"http://127.0.0.1:43827"},"#, "");
    assert_eq!(
        status(&partial, SHARED),
        TailscaleStatus::Conflict(RouteConflict::PartialNamespace)
    );
    let private = FLAT_SHARED.replace(
        r#""AllowFunnel":{"machine.fixture.ts.net:443":true}"#,
        r#""AllowFunnel":{"machine.fixture.ts.net:443":false}"#,
    );
    assert_eq!(
        status(&private, SHARED),
        TailscaleStatus::Conflict(RouteConflict::Private)
    );
}

#[test]
fn foreground_is_not_dropped_and_nested_services_are_not_supported() {
    let foreground = format!(r#"{{"Foreground":{{"opaque":{FLAT_SHARED}}}}}"#);
    assert_eq!(
        status(&foreground, SHARED),
        TailscaleStatus::Conflict(RouteConflict::ForegroundShared443)
    );
    let dedicated = FLAT_DEDICATED.replace(",\n \"Services\":{}", "");
    let foreground = format!(r#"{{"Foreground":{{"opaque":{dedicated}}}}}"#);
    assert_eq!(
        status(&foreground, DEDICATED),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: true
        }
    );
    let duplicate = format!(r#"{{"Foreground":{{"a":{dedicated},"b":{dedicated}}}}}"#);
    assert_eq!(
        status(&duplicate, DEDICATED),
        TailscaleStatus::Conflict(RouteConflict::OtherHostOrDuplicate)
    );
    assert_eq!(
        observe(
            format!(r#"{{"Foreground":{{"a":{FLAT_DEDICATED}}}}}"#).as_bytes(),
            DEDICATED,
            LOCAL
        )
        .err(),
        Some(ParseFailure::MalformedOrUnsupported)
    );
}

#[test]
fn raw_tcp_and_web_claims_on_unrelated_public_ports_are_not_lost() {
    let raw = r#"{"TCP":{"10000":{"TCPForward":"127.0.0.1:43827"}}}"#;
    assert_eq!(
        status(raw, SHARED),
        TailscaleStatus::Conflict(RouteConflict::LocalPortReserved)
    );
    let raw = r#"{"Web":{"machine.fixture.ts.net:10000":{"Handlers":{"/other":{"Proxy":"http://[::1]:43827/other"}}}}}"#;
    assert_eq!(
        status(raw, SHARED),
        TailscaleStatus::Conflict(RouteConflict::LocalPortReserved)
    );
    let raw = r#"{"Web":{"other.fixture.ts.net:10000":{"Handlers":{"/other":{"Proxy":"http://localhost:43826/other"}}}}}"#;
    assert_eq!(
        status(raw, SHARED),
        TailscaleStatus::NeedsVerification {
            mapped: false,
            foreground: false
        }
    );
}

#[test]
fn incomplete_public_occupancy_is_not_translated_into_absence() {
    for raw in [
        r#"{"TCP":{"443":{"HTTPS":true}}}"#,
        r#"{"AllowFunnel":{"machine.fixture.ts.net:443":true}}"#,
        r#"{"Web":{"machine.fixture.ts.net:443":{"Handlers":{"/other":{"Proxy":"http://localhost:43826/other"}}}}}"#,
    ] {
        assert!(matches!(status(raw, SHARED), TailscaleStatus::Conflict(_)));
    }
    let other = r#"{"TCP":{"443":{"HTTPS":true}},"AllowFunnel":{"other.fixture.ts.net:443":true}}"#;
    assert_eq!(
        status(other, SHARED),
        TailscaleStatus::Conflict(RouteConflict::OtherHostOrDuplicate)
    );
}

#[test]
fn duplicate_extra_or_malformed_fields_are_rejected_without_echo() {
    for raw in [
        r#"{"TCP":{},"T\u0043P":{}}"#,
        r#"{"TCP":{"443":{"HTTPS":true},"443":{"HTTPS":false}}}"#,
        r#"{"AllowFunnel":{"machine.fixture.ts.net:443":true,"machine.fixture.ts.net:443":false}}"#,
        r#"{"Web":{"machine.fixture.ts.net:443":{"Handlers":{"/x":{"Proxy":"http://localhost:43826"},"/x":{"Proxy":"http://localhost:43827"}}}}}"#,
        r#"{"Web":{"machine.fixture.ts.net:443":{"Handlers":{"/x":{"Proxy":"http://localhost:43826","Text":"x"}}}}}"#,
        r#"{"TCP":{"443":{"HTTPS":true,"TCPForward":null}}}"#,
        r#"{"TCP":{"0443":{"HTTPS":true}}}"#,
        r#"{"TCP":{"65536":{"HTTPS":true}}}"#,
        r#"{"Web":{"machine.fixture.ts.net:443":{"Handlers":{}}}}"#,
        r#"{"Web":{"machine.fixture.ts.net:443":{"Handlers":{"/other":{"Proxy":"http://localhost:43826"},"/other/":{"Proxy":"http://localhost:43825"}}}}}"#,
        r#"{"Services":{"svc:unknown":{}}}"#,
        r#"{"AllowFunnel":[]}"#,
        r#"{"Foreground":null}"#,
        r#"{"TCP":null}"#,
        r#"{"unrecognized":{}}"#,
        r#"{} {}"#,
    ] {
        assert_eq!(
            observe(raw.as_bytes(), SHARED, LOCAL).err(),
            Some(ParseFailure::MalformedOrUnsupported)
        );
    }
}

#[test]
fn unknown_targets_and_ambiguous_mounts_do_not_become_available() {
    for proxy in [
        "https://127.0.0.1:43826",
        "http://unrecognized.fixture.test:43826",
        "http://localhost:43826?x",
    ] {
        let raw = format!(
            r#"{{"Web":{{"machine.fixture.ts.net:10000":{{"Handlers":{{"/other":{{"Proxy":"{proxy}"}}}}}}}}}}"#
        );
        assert_eq!(
            observe(raw.as_bytes(), SHARED, LOCAL).err(),
            Some(ParseFailure::MalformedOrUnsupported)
        );
    }
    let raw = r#"{"Web":{"machine.fixture.ts.net:10000":{"Handlers":{"/a//b":{"Proxy":"http://localhost:43826"}}}}}"#;
    assert_eq!(
        observe(raw.as_bytes(), SHARED, LOCAL).err(),
        Some(ParseFailure::MalformedOrUnsupported)
    );
}

#[test]
fn explicit_bounds_and_selection_scope_precede_admission() {
    assert_eq!(
        observe(&vec![b' '; MAX_INPUT_BYTES + 1], SHARED, LOCAL).err(),
        Some(ParseFailure::InputTooLarge)
    );
    let members = (1..=MAX_MAP_ENTRIES + 1)
        .map(|i| format!("\"{i}\":{{\"HTTPS\":true}}"))
        .collect::<Vec<_>>()
        .join(",");
    let raw = format!(r#"{{"TCP":{{{members}}}}}"#);
    assert_eq!(
        observe(raw.as_bytes(), SHARED, LOCAL).err(),
        Some(ParseFailure::MalformedOrUnsupported)
    );
    assert_eq!(
        observe(b"{}", "https://fixture.shares.zrok.io", LOCAL).err(),
        Some(ParseFailure::InvalidSelection)
    );
    assert_eq!(
        observe(b"{}", "https://machine.fixture.ts.net", LOCAL).err(),
        Some(ParseFailure::InvalidSelection)
    );
    assert_eq!(
        observe(b"{}", SHARED, 1).err(),
        Some(ParseFailure::InvalidSelection)
    );
}

#[test]
fn identical_map_only_reports_diagnostics_even_when_runtime_policy_changes() {
    let bound = observe(FLAT_SHARED.as_bytes(), SHARED, LOCAL).unwrap();
    let disabled = Node::Running {
        dns_name: "machine.fixture.ts.net",
        shared_policy: SharedPolicy::Disabled,
    };
    assert_eq!(
        bound.classify(disabled, LocalListener::OwnedCurrent),
        TailscaleStatus::FunnelDisabled
    );
    assert_eq!(
        bound.classify(NODE, NONE),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    );
    assert_eq!(
        bound.classify(NODE, LocalListener::Unknown),
        TailscaleStatus::Unknown
    );
}

#[test]
fn array_shorthand_is_never_an_object_even_when_serde_struct_defaults_exist() {
    for raw in [
        "[]",
        r#"{"Services":[]}"#,
        r#"{"Foreground":{"opaque":[]}}"#,
        r#"{"TCP":{"443":[]}}"#,
        r#"{"TCP":{"443":[true]}}"#,
        r#"{"Web":{"machine.fixture.ts.net:443":[{"/x":{"Proxy":"http://127.0.0.1:43826"}}]}}"#,
        r#"{"Web":{"machine.fixture.ts.net:443":{"Handlers":{"/x":["http://127.0.0.1:43826"]}}}}"#,
    ] {
        assert_eq!(
            observe(raw.as_bytes(), SHARED, LOCAL).err(),
            Some(ParseFailure::MalformedOrUnsupported)
        );
    }
}
