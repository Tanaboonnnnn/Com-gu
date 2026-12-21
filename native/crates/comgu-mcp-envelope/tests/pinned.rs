use comgu_core_mcp_envelope::{
    Body, Claim, Decision, Id, InitParams, Method, Reply, Request, negotiate,
};

#[derive(Debug, PartialEq)]
enum Projection {
    None,
    Tools,
    Pong,
    Error(i32),
    Initialized(&'static str),
    Discovery(&'static [&'static str]),
}

#[test]
fn exact_status_id_code_and_negotiation_match_the_pinned_v4_wire_projection() {
    let vectors = include!("../fixtures/observations.inc");
    for (label, request, expected) in vectors {
        let got = match negotiate(request) {
            Decision::Reply { id, reply } => (
                200,
                Some(id),
                match reply {
                    Reply::Initialized { version } => Projection::Initialized(version),
                    Reply::Discover { supported_versions } => {
                        Projection::Discovery(supported_versions)
                    }
                    Reply::ListTools(_) => Projection::Tools,
                    Reply::Pong => Projection::Pong,
                },
            ),
            Decision::Reject { id, reason } => {
                (reason.http_status(), id, Projection::Error(reason.code()))
            }
            Decision::NoBody202 => (202, None, Projection::None),
            Decision::OutsideSlice => {
                panic!("{label}: pinned differential input should be in scope")
            }
        };
        assert_eq!(got, expected, "{label}");
    }
}
