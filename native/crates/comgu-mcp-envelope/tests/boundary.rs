use comgu_core_mcp_envelope::{Body, Claim, Decision, Era, Id, Method, Reply, Request, negotiate};

#[test]
fn intentionally_out_of_scope_operations_are_not_reinterpreted() {
    assert_eq!(
        negotiate(Request {
            body: Body::Request {
                id: Id::Integer(1),
                method: Method::OutsideSlice
            },
            claim: Claim::Absent,
            protocol_header: None,
            method_header: None,
        }),
        Decision::OutsideSlice
    );
}

#[test]
fn ows_is_not_part_of_the_modern_mirror() {
    assert_eq!(
        negotiate(Request {
            body: Body::Request {
                id: Id::String("matrix"),
                method: Method::ListTools
            },
            claim: Claim::Version("2026-07-28"),
            protocol_header: Some(" \t2026-07-28 "),
            method_header: Some("\ttools/list "),
        }),
        Decision::Reply {
            id: Id::String("matrix"),
            reply: Reply::ListTools(Era::Modern)
        }
    );
}

#[test]
fn modern_notifications_are_not_asserted_from_a_request_only_slice() {
    assert_eq!(
        negotiate(Request {
            body: Body::Notification {
                method: Method::LegacyInitialized
            },
            claim: Claim::Version("2026-07-28"),
            protocol_header: Some("2026-07-28"),
            method_header: None,
        }),
        Decision::OutsideSlice
    );
}
