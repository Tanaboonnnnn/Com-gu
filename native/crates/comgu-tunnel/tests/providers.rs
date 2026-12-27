use comgu_tunnel::*;

const HOST: &str = "node.fixture.ts.net";
const SHARED: &str = "https://node.fixture.ts.net/comgu";
const DEDICATED: &str = "https://node.fixture.ts.net:8443";
const DEDICATED_10000: &str = "https://node.fixture.ts.net:10000";
const ZROK: &str = "https://reserved-fixture.shares.zrok.io";
const LOCAL: u16 = 43_827;

fn node(policy: SharedPolicy) -> Node<'static> {
    Node::Running {
        dns_name: "NODE.FIXTURE.TS.NET.",
        shared_policy: policy,
    }
}

fn mapping<'a>(port: u16, handlers: &'a [Handler<'a>]) -> PublicMapping<'a> {
    PublicMapping {
        hostname: HOST,
        public_port: port,
        foreground: false,
        exact_https: true,
        funnel_public: true,
        handlers,
    }
}

fn classify(
    issuer: &str,
    entries: &[PublicMapping<'_>],
    policy: SharedPolicy,
    listener: LocalListener,
) -> TailscaleStatus {
    classify_tailscale(
        &classify_issuer(issuer).unwrap(),
        LOCAL,
        node(policy),
        Serve::Known {
            entries,
            unrelated_claims_selected_local_port: false,
        },
        listener,
    )
}

const ALL_SHARED: [Handler; 3] = [
    Handler {
        mount: "/comgu",
        proxy: "http://127.0.0.1:43827",
    },
    Handler {
        mount: "/.well-known/oauth-protected-resource/comgu/mcp",
        proxy: "http://127.0.0.1:43827/.well-known/oauth-protected-resource/mcp",
    },
    Handler {
        mount: "/.well-known/oauth-authorization-server/comgu",
        proxy: "http://127.0.0.1:43827/.well-known/oauth-authorization-server",
    },
];

#[test]
fn core_modes_and_issuer_grammar_match_v4() {
    assert_eq!(TunnelKind::from_config("openai"), Some(TunnelKind::OpenAi));
    assert_eq!(
        TunnelKind::from_config("cloudflared"),
        Some(TunnelKind::Cloudflared)
    );
    assert_eq!(TunnelKind::from_config("manual"), Some(TunnelKind::Manual));
    for not_core in ["tailscale", "zrok", "zrok2", "OpenAI", ""] {
        assert_eq!(TunnelKind::from_config(not_core), None);
    }
    for (url, kind) in [
        (
            "https://node.fixture.ts.net",
            IssuerKind::TailscaleLegacyLocal443,
        ),
        (DEDICATED, IssuerKind::TailscaleDedicated8443),
        (DEDICATED_10000, IssuerKind::TailscaleDedicated10000),
        (SHARED, IssuerKind::TailscaleShared443),
        (ZROK, IssuerKind::Zrok2Reserved),
    ] {
        let issuer = classify_issuer(url).unwrap();
        assert_eq!(issuer.kind(), kind);
        assert!(!format!("{issuer:?}").contains(url));
        assert!(!format!("{issuer:?}").contains(HOST));
    }
    for bad in [
        "http://node.fixture.ts.net",
        "https://node.fixture.ts.net:443",
        "https://node.fixture.ts.net:08443",
        "https://node.fixture.ts.net:8443/comgu",
        "https://NODE.fixture.ts.net/comgu",
        "https://foo.node.fixture.ts.net/comgu",
        "https://node.fixture.ts.net./comgu",
        "https://node.fixture.ts.net/comgu/",
        "https://node.fixture.ts.net/%63omgu",
        "https://node.fixture.ts.net/comgu#",
        "https://node.fixture.ts.net/comgu?q",
        "https://user@node.fixture.ts.net/comgu",
        "https://-node.fixture.ts.net/comgu",
        "https://node-.fixture.ts.net/comgu",
        "https://xn--a.fixture.ts.net/comgu",
        "https://reserved-fixture.shares.zrok.io/",
        "https://reserved-fixture.shares.zrok.io/comgu",
        "https://reserved-fixture.shares.zrok.io:443",
        "https://reserved-fixture.share.zrok.io",
        "https://reserved-fixture.shares.zrok.io.fixture.test",
    ] {
        assert!(classify_issuer(bad).is_none(), "{bad}");
    }
    assert_eq!(SHARED_MOUNTS.len(), 3);
    assert_eq!(ZROK_LOOPBACK_PORT, 43_829);
}

#[test]
fn tailscale_mapping_classification_preserves_private_and_published_rules() {
    let full = mapping(443, &ALL_SHARED);
    let partial = mapping(443, &ALL_SHARED[1..]);
    let private = PublicMapping {
        funnel_public: false,
        ..full
    };
    let local = LocalListener::NoOwnerPortFree;
    let policy = SharedPolicy::Allows443;
    assert_eq!(
        classify(SHARED, &[full], policy, local),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    );
    assert_eq!(
        classify(SHARED, &[partial], policy, local),
        TailscaleStatus::Conflict(RouteConflict::PartialNamespace)
    );
    assert_eq!(
        classify(SHARED, &[private], policy, local),
        TailscaleStatus::Conflict(RouteConflict::Private)
    );
    let foreground = PublicMapping {
        foreground: true,
        ..full
    };
    assert_eq!(
        classify(SHARED, &[foreground], policy, local),
        TailscaleStatus::Conflict(RouteConflict::ForegroundShared443)
    );
    assert_eq!(
        classify(SHARED, &[full], SharedPolicy::Disabled, local),
        TailscaleStatus::FunnelDisabled
    );
    assert_eq!(
        classify(SHARED, &[full], SharedPolicy::Unavailable, local),
        TailscaleStatus::Unknown
    );
    assert_eq!(
        classify("https://node.fixture.ts.net", &[], policy, local),
        TailscaleStatus::LegacyLocalOnly
    );

    let ordinary = [Handler {
        mount: "/",
        proxy: "http://127.0.0.1:43827/",
    }];
    let exact = mapping(8443, &ordinary);
    assert_eq!(
        classify(DEDICATED, &[exact], SharedPolicy::Disabled, local),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    );
    let foreground = PublicMapping {
        foreground: true,
        ..exact
    };
    assert_eq!(
        classify(DEDICATED, &[foreground], SharedPolicy::Disabled, local),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: true
        }
    );
    let private = PublicMapping {
        funnel_public: false,
        ..exact
    };
    assert_eq!(
        classify(DEDICATED, &[private], SharedPolicy::Disabled, local),
        TailscaleStatus::Conflict(RouteConflict::Private)
    );
    assert_eq!(
        classify(
            DEDICATED,
            &[mapping(8443, &ALL_SHARED)],
            SharedPolicy::Disabled,
            local
        ),
        TailscaleStatus::Conflict(RouteConflict::Incompatible)
    );
    assert_eq!(
        classify(
            DEDICATED_10000,
            &[mapping(10000, &ordinary)],
            SharedPolicy::Disabled,
            local
        ),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    );
    assert_eq!(
        classify(
            DEDICATED,
            &[PublicMapping {
                hostname: "other.fixture.ts.net",
                ..exact
            }],
            SharedPolicy::Disabled,
            local
        ),
        TailscaleStatus::Conflict(RouteConflict::OtherHostOrDuplicate)
    );
}

#[test]
fn absent_unknown_and_competing_maps_do_not_infer_readiness() {
    let shared = classify_issuer(SHARED).unwrap();
    let empty = Serve::Known {
        entries: &[],
        unrelated_claims_selected_local_port: false,
    };
    assert_eq!(
        classify_tailscale(
            &shared,
            LOCAL,
            Node::Offline,
            empty,
            LocalListener::NoOwnerPortFree
        ),
        TailscaleStatus::Offline
    );
    assert_eq!(
        classify_tailscale(
            &shared,
            LOCAL,
            Node::Missing,
            empty,
            LocalListener::NoOwnerPortFree
        ),
        TailscaleStatus::Missing
    );
    assert_eq!(
        classify_tailscale(
            &shared,
            LOCAL,
            Node::Unknown,
            empty,
            LocalListener::NoOwnerPortFree
        ),
        TailscaleStatus::Unknown
    );
    assert_eq!(
        classify_tailscale(
            &shared,
            LOCAL,
            node(SharedPolicy::Allows443),
            Serve::UnknownOrUnsupported,
            LocalListener::NoOwnerPortFree
        ),
        TailscaleStatus::Unknown
    );
    assert_eq!(
        classify_tailscale(
            &shared,
            LOCAL,
            node(SharedPolicy::Allows443),
            empty,
            LocalListener::NoOwnerPortBusy
        ),
        TailscaleStatus::PortBusy
    );
    assert_eq!(
        classify_tailscale(
            &shared,
            1,
            node(SharedPolicy::Allows443),
            empty,
            LocalListener::NoOwnerPortFree
        ),
        TailscaleStatus::InvalidLocalPort
    );
    assert_eq!(
        classify_tailscale(
            &classify_issuer(ZROK).unwrap(),
            LOCAL,
            node(SharedPolicy::Allows443),
            empty,
            LocalListener::NoOwnerPortFree
        ),
        TailscaleStatus::WrongProvider
    );
    assert_eq!(
        classify(
            SHARED,
            &[],
            SharedPolicy::Allows443,
            LocalListener::NoOwnerPortFree
        ),
        TailscaleStatus::NeedsVerification {
            mapped: false,
            foreground: false
        }
    );
    assert_eq!(
        classify(
            SHARED,
            &[mapping(443, &ALL_SHARED)],
            SharedPolicy::Allows443,
            LocalListener::Unknown
        ),
        TailscaleStatus::Unknown
    );
    let wrong_host = Node::Running {
        dns_name: "other.fixture.ts.net",
        shared_policy: SharedPolicy::Allows443,
    };
    assert_eq!(
        classify_tailscale(
            &shared,
            LOCAL,
            wrong_host,
            Serve::Known {
                entries: &[mapping(443, &ALL_SHARED)],
                unrelated_claims_selected_local_port: false
            },
            LocalListener::NoOwnerPortFree
        ),
        TailscaleStatus::WrongHost
    );
}

#[test]
fn shared_root_reservation_and_namespace_conflicts_dont_become_ownership() {
    let policy = SharedPolicy::Allows443;
    let root = Handler {
        mount: "/",
        proxy: "http://127.0.0.1:43111",
    };
    assert_eq!(
        classify(
            SHARED,
            &[mapping(443, &[root])],
            policy,
            LocalListener::NoOwnerPortFree
        ),
        TailscaleStatus::NeedsExplicitReservation { mapped: false }
    );
    let full = [ALL_SHARED[0], ALL_SHARED[1], ALL_SHARED[2], root];
    assert_eq!(
        classify(
            SHARED,
            &[mapping(443, &full)],
            policy,
            LocalListener::NoOwnerPortFree
        ),
        TailscaleStatus::Conflict(RouteConflict::Namespace)
    );
    assert_eq!(
        classify(
            SHARED,
            &[mapping(443, &full)],
            policy,
            LocalListener::OwnedCurrent
        ),
        TailscaleStatus::NeedsExplicitReservation { mapped: true }
    );
    let nested = Handler {
        mount: "/comgu/other",
        proxy: "http://127.0.0.1:43111",
    };
    assert_eq!(
        classify(
            SHARED,
            &[mapping(443, &[nested])],
            policy,
            LocalListener::NoOwnerPortFree
        ),
        TailscaleStatus::Conflict(RouteConflict::Namespace)
    );
    let reserved = Handler {
        mount: "/other",
        proxy: "http://localhost:43827",
    };
    assert_eq!(
        classify(
            SHARED,
            &[mapping(443, &[reserved])],
            policy,
            LocalListener::NoOwnerPortFree
        ),
        TailscaleStatus::Conflict(RouteConflict::LocalPortReserved)
    );
    let ambiguous = Handler {
        mount: "/a//b",
        proxy: "http://127.0.0.1:43111",
    };
    assert_eq!(
        classify(
            SHARED,
            &[mapping(443, &[ambiguous])],
            policy,
            LocalListener::NoOwnerPortFree
        ),
        TailscaleStatus::Conflict(RouteConflict::AmbiguousMount)
    );
    let fallback = Handler {
        mount: "/",
        proxy: "http://localhost:43111/",
    };
    assert_eq!(
        classify(
            SHARED,
            &[mapping(443, &[fallback])],
            policy,
            LocalListener::NoOwnerPortFree
        ),
        TailscaleStatus::Conflict(RouteConflict::RootFallback)
    );
}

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
const MACHINE_SHARED: &str = "https://machine.fixture.ts.net/comgu";
const MACHINE_DEDICATED: &str = "https://machine.fixture.ts.net:8443";
const MACHINE_NODE: Node<'static> = Node::Running {
    dns_name: "machine.fixture.ts.net.",
    shared_policy: SharedPolicy::Allows443,
};
const NONE: LocalListener = LocalListener::NoOwnerPortFree;

fn serve_status(raw: &str, issuer: &str) -> TailscaleStatus {
    observe_serve(raw.as_bytes(), issuer, LOCAL)
        .unwrap()
        .classify(MACHINE_NODE, NONE)
}

#[test]
fn serve_observer_parses_synthetic_serve_json() {
    for doc in ["null", "{}"] {
        assert_eq!(
            serve_status(doc, MACHINE_SHARED),
            TailscaleStatus::NeedsVerification {
                mapped: false,
                foreground: false
            }
        );
    }
    assert_eq!(
        observe_serve(b"{}", MACHINE_SHARED, LOCAL)
            .unwrap()
            .classify(Node::Offline, NONE),
        TailscaleStatus::Offline
    );
    assert_eq!(
        serve_status(FLAT_SHARED, MACHINE_SHARED),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    );
    assert_eq!(
        serve_status(FLAT_DEDICATED, MACHINE_DEDICATED),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    );
    let partial = FLAT_SHARED.replace(r#""/comgu":{"Proxy":"http://127.0.0.1:43827"},"#, "");
    assert_eq!(
        serve_status(&partial, MACHINE_SHARED),
        TailscaleStatus::Conflict(RouteConflict::PartialNamespace)
    );
    let private = FLAT_SHARED.replace(
        r#""AllowFunnel":{"machine.fixture.ts.net:443":true}"#,
        r#""AllowFunnel":{"machine.fixture.ts.net:443":false}"#,
    );
    assert_eq!(
        serve_status(&private, MACHINE_SHARED),
        TailscaleStatus::Conflict(RouteConflict::Private)
    );
    let foreground = format!(r#"{{"Foreground":{{"opaque":{FLAT_SHARED}}}}}"#);
    assert_eq!(
        serve_status(&foreground, MACHINE_SHARED),
        TailscaleStatus::Conflict(RouteConflict::ForegroundShared443)
    );
    let dedicated = FLAT_DEDICATED.replace(",\n \"Services\":{}", "");
    let foreground = format!(r#"{{"Foreground":{{"opaque":{dedicated}}}}}"#);
    assert_eq!(
        serve_status(&foreground, MACHINE_DEDICATED),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: true
        }
    );
    let duplicate = format!(r#"{{"Foreground":{{"a":{dedicated},"b":{dedicated}}}}}"#);
    assert_eq!(
        serve_status(&duplicate, MACHINE_DEDICATED),
        TailscaleStatus::Conflict(RouteConflict::OtherHostOrDuplicate)
    );
    assert_eq!(
        observe_serve(
            format!(r#"{{"Foreground":{{"a":{FLAT_DEDICATED}}}}}"#).as_bytes(),
            MACHINE_DEDICATED,
            LOCAL
        )
        .err(),
        Some(ServeParseFailure::MalformedOrUnsupported)
    );
}

#[test]
fn serve_observer_keeps_unrelated_claims_and_rejects_ambiguous_input() {
    let raw = r#"{"TCP":{"10000":{"TCPForward":"127.0.0.1:43827"}}}"#;
    assert_eq!(
        serve_status(raw, MACHINE_SHARED),
        TailscaleStatus::Conflict(RouteConflict::LocalPortReserved)
    );
    let raw = r#"{"Web":{"machine.fixture.ts.net:10000":{"Handlers":{"/other":{"Proxy":"http://[::1]:43827/other"}}}}}"#;
    assert_eq!(
        serve_status(raw, MACHINE_SHARED),
        TailscaleStatus::Conflict(RouteConflict::LocalPortReserved)
    );
    let raw = r#"{"Web":{"other.fixture.ts.net:10000":{"Handlers":{"/other":{"Proxy":"http://localhost:43826/other"}}}}}"#;
    assert_eq!(
        serve_status(raw, MACHINE_SHARED),
        TailscaleStatus::NeedsVerification {
            mapped: false,
            foreground: false
        }
    );
    for raw in [
        r#"{"TCP":{"443":{"HTTPS":true}}}"#,
        r#"{"AllowFunnel":{"machine.fixture.ts.net:443":true}}"#,
        r#"{"Web":{"machine.fixture.ts.net:443":{"Handlers":{"/other":{"Proxy":"http://localhost:43826/other"}}}}}"#,
    ] {
        assert!(matches!(
            serve_status(raw, MACHINE_SHARED),
            TailscaleStatus::Conflict(_)
        ));
    }
    let other = r#"{"TCP":{"443":{"HTTPS":true}},"AllowFunnel":{"other.fixture.ts.net:443":true}}"#;
    assert_eq!(
        serve_status(other, MACHINE_SHARED),
        TailscaleStatus::Conflict(RouteConflict::OtherHostOrDuplicate)
    );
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
        "[]",
        r#"{"Services":[]}"#,
        r#"{"Foreground":{"opaque":[]}}"#,
        r#"{"TCP":{"443":[]}}"#,
        r#"{"TCP":{"443":[true]}}"#,
        r#"{"Web":{"machine.fixture.ts.net:443":[{"/x":{"Proxy":"http://127.0.0.1:43826"}}]}}"#,
        r#"{"Web":{"machine.fixture.ts.net:443":{"Handlers":{"/x":["http://127.0.0.1:43826"]}}}}"#,
    ] {
        assert_eq!(
            observe_serve(raw.as_bytes(), MACHINE_SHARED, LOCAL).err(),
            Some(ServeParseFailure::MalformedOrUnsupported),
            "{raw}"
        );
    }
    for proxy in [
        "https://127.0.0.1:43826",
        "http://unrecognized.fixture.test:43826",
        "http://localhost:43826?x",
    ] {
        let raw = format!(
            r#"{{"Web":{{"machine.fixture.ts.net:10000":{{"Handlers":{{"/other":{{"Proxy":"{proxy}"}}}}}}}}}}"#
        );
        assert_eq!(
            observe_serve(raw.as_bytes(), MACHINE_SHARED, LOCAL).err(),
            Some(ServeParseFailure::MalformedOrUnsupported)
        );
    }
    let raw = r#"{"Web":{"machine.fixture.ts.net:10000":{"Handlers":{"/a//b":{"Proxy":"http://localhost:43826"}}}}}"#;
    assert_eq!(
        observe_serve(raw.as_bytes(), MACHINE_SHARED, LOCAL).err(),
        Some(ServeParseFailure::MalformedOrUnsupported)
    );
}

#[test]
fn serve_observer_bounds_and_selection_scope_precede_admission() {
    assert_eq!(
        observe_serve(
            &vec![b' '; MAX_SERVE_INPUT_BYTES + 1],
            MACHINE_SHARED,
            LOCAL
        )
        .err(),
        Some(ServeParseFailure::InputTooLarge)
    );
    let members = (1..=MAX_SERVE_MAP_ENTRIES + 1)
        .map(|i| format!("\"{i}\":{{\"HTTPS\":true}}"))
        .collect::<Vec<_>>()
        .join(",");
    let raw = format!(r#"{{"TCP":{{{members}}}}}"#);
    assert_eq!(
        observe_serve(raw.as_bytes(), MACHINE_SHARED, LOCAL).err(),
        Some(ServeParseFailure::MalformedOrUnsupported)
    );
    assert_eq!(
        observe_serve(b"{}", ZROK, LOCAL).err(),
        Some(ServeParseFailure::InvalidSelection)
    );
    assert_eq!(
        observe_serve(b"{}", "https://machine.fixture.ts.net", LOCAL).err(),
        Some(ServeParseFailure::InvalidSelection)
    );
    assert_eq!(
        observe_serve(b"{}", MACHINE_SHARED, 1).err(),
        Some(ServeParseFailure::InvalidSelection)
    );
    let bound = observe_serve(FLAT_SHARED.as_bytes(), MACHINE_SHARED, LOCAL).unwrap();
    let disabled = Node::Running {
        dns_name: "machine.fixture.ts.net",
        shared_policy: SharedPolicy::Disabled,
    };
    assert_eq!(
        bound.classify(disabled, LocalListener::OwnedCurrent),
        TailscaleStatus::FunnelDisabled
    );
    assert_eq!(
        bound.classify(MACHINE_NODE, NONE),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    );
    assert_eq!(
        bound.classify(MACHINE_NODE, LocalListener::Unknown),
        TailscaleStatus::Unknown
    );
}

#[test]
fn tailscale_route_validation() {
    let shared = TailscaleRoute::parse("fixture", SHARED, LOCAL).unwrap();
    assert_eq!(shared.selected_root(), "fixture");
    assert_eq!(shared.issuer_kind(), IssuerKind::TailscaleShared443);
    assert_eq!(shared.port(), LOCAL);
    assert!(!format!("{shared:?}").contains(HOST));
    assert_eq!(
        shared.classify(
            node(SharedPolicy::Allows443),
            Serve::Known {
                entries: &[mapping(443, &ALL_SHARED)],
                unrelated_claims_selected_local_port: false
            },
            LocalListener::NoOwnerPortFree
        ),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    );
    assert_eq!(
        TailscaleRoute::parse("fixture", DEDICATED, LOCAL)
            .unwrap()
            .issuer_kind(),
        IssuerKind::TailscaleDedicated8443
    );
    assert_eq!(
        TailscaleRoute::parse("fixture", DEDICATED_10000, LOCAL)
            .unwrap()
            .issuer_kind(),
        IssuerKind::TailscaleDedicated10000
    );
    assert_eq!(
        TailscaleRoute::parse("fixture", "https://node.fixture.ts.net", LOCAL).unwrap_err(),
        TailscaleRouteError::NotGuided
    );
    assert_eq!(
        TailscaleRoute::parse("fixture", ZROK, LOCAL).unwrap_err(),
        TailscaleRouteError::WrongProvider
    );
    assert_eq!(
        TailscaleRoute::parse("fixture", "https://example.test", LOCAL).unwrap_err(),
        TailscaleRouteError::InvalidIssuer
    );
    for root in ["", "Upper", ".dot", "a/b", &"a".repeat(33)] {
        assert_eq!(
            TailscaleRoute::parse(root, SHARED, LOCAL).unwrap_err(),
            TailscaleRouteError::InvalidRoot
        );
    }
    for port in [0, 1023] {
        assert_eq!(
            TailscaleRoute::parse("fixture", SHARED, port).unwrap_err(),
            TailscaleRouteError::InvalidPort
        );
    }
}

const SCOPE: ZrokScope = ZrokScope {
    revision: 2,
    capabilities: 3,
};
const ROUTE: ZrokRoute = ZrokRoute {
    canonical_issuer: ZROK,
    selected_root: "fixture",
    revision: 1,
};

#[test]
fn zrok_resume_classification_and_stop_intent() {
    let proof = ProofObservation::OwnerObserved {
        route: ROUTE,
        scope: SCOPE,
        listener_generation: 7,
    };
    assert_eq!(
        classify_zrok_resume(
            Some(ROUTE),
            ZrokIntent::Stopped,
            SCOPE,
            PairObservation::OwnerConfirmsExactRetainedPair,
            Some(7),
            proof
        ),
        ZrokStatus::Stopped
    );
    assert_eq!(
        classify_zrok_resume(
            None,
            ZrokIntent::Stopped,
            SCOPE,
            PairObservation::Unknown,
            None,
            ProofObservation::None
        ),
        ZrokStatus::Stopped
    );
    assert_eq!(
        classify_zrok_resume(
            None,
            ZrokIntent::UnavailableOrLegacy,
            SCOPE,
            PairObservation::Unknown,
            None,
            ProofObservation::None
        ),
        ZrokStatus::NotConfigured
    );
    assert_eq!(
        classify_zrok_resume(
            Some(ROUTE),
            ZrokIntent::UnavailableOrLegacy,
            SCOPE,
            PairObservation::OwnerConfirmsExactRetainedPair,
            Some(7),
            proof
        ),
        ZrokStatus::NeedsVerification
    );
    let invalid = ZrokRoute {
        canonical_issuer: SHARED,
        ..ROUTE
    };
    assert_eq!(
        classify_zrok_resume(
            Some(invalid),
            ZrokIntent::Active {
                route: invalid,
                scope: SCOPE
            },
            SCOPE,
            PairObservation::OwnerConfirmsExactRetainedPair,
            Some(7),
            ProofObservation::None
        ),
        ZrokStatus::InvalidRoute
    );
    let pair = PairObservation::OwnerConfirmsExactRetainedPair;
    let intent = ZrokIntent::Active {
        route: ROUTE,
        scope: SCOPE,
    };
    let reload = ZrokRoute {
        revision: 9,
        ..ROUTE
    };
    assert_eq!(
        classify_zrok_resume(
            Some(reload),
            intent,
            SCOPE,
            pair,
            None,
            ProofObservation::None
        ),
        ZrokStatus::StaleIntent
    );
    assert_eq!(
        classify_zrok_resume(
            Some(ROUTE),
            intent,
            ZrokScope {
                revision: 3,
                ..SCOPE
            },
            pair,
            None,
            ProofObservation::None
        ),
        ZrokStatus::StaleIntent
    );
    assert_eq!(
        classify_zrok_resume(
            Some(ROUTE),
            intent,
            ZrokScope {
                capabilities: 7,
                ..SCOPE
            },
            pair,
            None,
            ProofObservation::None
        ),
        ZrokStatus::StaleIntent
    );
    assert_eq!(
        classify_zrok_resume(
            Some(ROUTE),
            intent,
            ZrokScope {
                capabilities: 1,
                ..SCOPE
            },
            pair,
            None,
            ProofObservation::None
        ),
        ZrokStatus::NeedsVerification
    );
    assert_eq!(
        classify_zrok_resume(
            Some(ROUTE),
            intent,
            SCOPE,
            pair,
            Some(7),
            ProofObservation::Interstitial {
                route: ROUTE,
                scope: SCOPE,
                listener_generation: 7
            }
        ),
        ZrokStatus::NeedsManualReview
    );
    assert_eq!(
        classify_zrok_resume(
            Some(ROUTE),
            intent,
            SCOPE,
            pair,
            Some(8),
            ProofObservation::Interstitial {
                route: ROUTE,
                scope: SCOPE,
                listener_generation: 7
            }
        ),
        ZrokStatus::NeedsVerification
    );
    assert_eq!(
        classify_zrok_resume(
            Some(ROUTE),
            intent,
            SCOPE,
            pair,
            Some(7),
            ProofObservation::OwnerObserved {
                route: ROUTE,
                scope: SCOPE,
                listener_generation: 7
            }
        ),
        ZrokStatus::OwnerReportsVerifiedCurrent
    );
    assert_eq!(
        classify_zrok_resume(
            Some(ROUTE),
            intent,
            SCOPE,
            PairObservation::Unknown,
            Some(7),
            ProofObservation::OwnerObserved {
                route: ROUTE,
                scope: SCOPE,
                listener_generation: 7
            }
        ),
        ZrokStatus::NeedsVerification
    );
    assert_eq!(
        classify_zrok_resume(
            Some(ROUTE),
            intent,
            SCOPE,
            pair,
            Some(8),
            ProofObservation::OwnerObserved {
                route: ROUTE,
                scope: SCOPE,
                listener_generation: 7
            }
        ),
        ZrokStatus::NeedsVerification
    );
    assert_eq!(
        classify_zrok_resume(
            Some(ROUTE),
            intent,
            SCOPE,
            pair,
            Some(7),
            ProofObservation::None
        ),
        ZrokStatus::NeedsVerification
    );
}

#[test]
fn zrok_resume_record_parsing() {
    let digest = "a".repeat(64);
    let scope = "b".repeat(64);
    assert_eq!(
        ZrokResumeIntent::parse_json(br#"{"schema":1,"active":false}"#).unwrap(),
        ZrokResumeIntent::Stopped
    );
    let active = format!(
        r#"{{"schema":1,"active":true,"issuer":"{ZROK}","selectedRoot":"fixture","routeIdentity":"{digest}","scope":"{scope}","capabilities":3}}"#
    );
    let parsed = ZrokResumeIntent::parse_json(active.as_bytes()).unwrap();
    let ZrokResumeIntent::Active(record) = parsed else {
        panic!("expected active record");
    };
    assert_eq!(record.route().canonical_issuer(), ZROK);
    assert_eq!(record.route().selected_root(), "fixture");
    assert_eq!(record.capabilities(), 3);
    assert_eq!(record.route_identity(), &[0xaa; 32]);
    assert_eq!(record.scope(), &[0xbb; 32]);
    let stopped_with_consent = format!(
        r#"{{"schema":2,"active":false,"verifyOnStartup":true,"issuer":"{ZROK}","selectedRoot":"fixture","routeIdentity":"{digest}","scope":"{scope}","capabilities":3}}"#
    );
    let parsed = ZrokResumeIntent::parse_json(stopped_with_consent.as_bytes()).unwrap();
    let ZrokResumeIntent::StoppedWithConsent(record) = parsed else {
        panic!("expected stopped-with-consent record");
    };
    assert!(record.startup_proof());
    assert_eq!(record.route().canonical_issuer(), ZROK);
    assert_eq!(record.route().selected_root(), "fixture");
    assert_eq!(record.capabilities(), 3);
    assert_eq!(record.route_identity(), &[0xaa; 32]);
    assert_eq!(record.scope(), &[0xbb; 32]);
    assert!(!format!("{record:?}").contains(ZROK));
    assert!(!format!("{record:?}").contains(&digest));
    assert!(!format!("{record:?}").contains(&scope));
    assert_eq!(
        ZrokSavedRoute::parse(ZROK, "fixture")
            .unwrap()
            .as_route(4)
            .revision,
        4
    );
    assert_eq!(
        ZrokSavedRoute::parse(SHARED, "fixture").unwrap_err(),
        ZrokRecordError::InvalidIssuer
    );
    assert_eq!(
        ZrokSavedRoute::parse("https://reserved-fixture.shares.zrok.io/comgu", "fixture")
            .unwrap_err(),
        ZrokRecordError::InvalidIssuer
    );
    assert_eq!(
        ZrokSavedRoute::parse(ZROK, "Upper").unwrap_err(),
        ZrokRecordError::InvalidRoot
    );
    for bad in [
        r#"{"schema":2,"active":false}"#.to_owned(),
        r#"{"schema":2,"active":false,"verifyOnStartup":true}"#.to_owned(),
        format!(
            r#"{{"schema":2,"active":false,"verifyOnStartup":true,"issuer":"{ZROK}","selectedRoot":"fixture","routeIdentity":"{digest}","scope":"{scope}","capabilities":3,"extra":1}}"#
        ),
        format!(
            r#"{{"schema":2,"active":false,"verifyOnStartup":false,"issuer":"{ZROK}","selectedRoot":"fixture","routeIdentity":"{digest}","scope":"{scope}","capabilities":3}}"#
        ),
        format!(
            r#"{{"schema":2,"active":false,"issuer":"{ZROK}","selectedRoot":"fixture","routeIdentity":"{digest}","scope":"{scope}","capabilities":3}}"#
        ),
        r#"{"schema":1,"active":false,"issuer":"https://reserved-fixture.shares.zrok.io"}"#
            .to_owned(),
        r#"{"schema":1,"active":true}"#.to_owned(),
        format!(
            r#"{{"schema":1,"active":true,"issuer":"{ZROK}","selectedRoot":"fixture","routeIdentity":"{digest}","scope":"{scope}","capabilities":3,"extra":1}}"#
        ),
        format!(
            r#"{{"schema":1,"active":true,"issuer":"{ZROK}","selectedRoot":"fixture","routeIdentity":"{digest}","scope":"{scope}","capabilities":4}}"#
        ),
        format!(
            r#"{{"schema":1,"active":true,"issuer":"{ZROK}","selectedRoot":"fixture","routeIdentity":"{digest}","scope":"{scope}","capabilities":0}}"#
        ),
        format!(
            r#"{{"schema":1,"active":true,"issuer":"{ZROK}","selectedRoot":"fixture","routeIdentity":"{digest}","scope":"{scope}","capabilities":8}}"#
        ),
        format!(
            r#"{{"schema":1,"active":true,"issuer":"{ZROK}","selectedRoot":"fixture","routeIdentity":"{}","scope":"{scope}","capabilities":3}}"#,
            "A".repeat(64)
        ),
        format!(
            r#"{{"schema":1,"active":true,"issuer":"{ZROK}","selectedRoot":"fixture","routeIdentity":"{}","scope":"{scope}","capabilities":3}}"#,
            "a".repeat(63)
        ),
        format!(
            r#"{{"schema":1,"active":true,"issuer":"{ZROK}","selectedRoot":"fixture","routeIdentity":"{digest}","scope":"{scope}","capabilities":3,"capabilities":3}}"#
        ),
        format!(r#"[1,"{ZROK}","fixture","{digest}","{scope}",3]"#),
        format!(
            r#"{{"schema":1,"active":true,"issuer":"{SHARED}","selectedRoot":"fixture","routeIdentity":"{digest}","scope":"{scope}","capabilities":3}}"#
        ),
        format!(
            r#"{{"schema":1,"active":true,"issuer":"{ZROK}","selectedRoot":"Upper","routeIdentity":"{digest}","scope":"{scope}","capabilities":3}}"#
        ),
        r#"{"schema":1,"active":"false"}"#.to_owned(),
        "not json".to_owned(),
    ] {
        assert!(
            ZrokResumeIntent::parse_json(bad.as_bytes()).is_err(),
            "{bad}"
        );
    }
    assert_eq!(
        ZrokResumeIntent::parse_json(&vec![b' '; 4097]).unwrap_err(),
        ZrokRecordError::TooLarge
    );
    assert_eq!(
        ZrokResumeRecord::parse(ZROK, "fixture", &digest, &scope, 4).unwrap_err(),
        ZrokRecordError::InvalidCapabilities
    );
}

fn proof_path() -> String {
    format!("{ZROK_PROOF_PREFIX}challenge-fixture")
}

fn request<'a>(method: &'a str, path: &'a str) -> ZrokRequest<'a> {
    ZrokRequest {
        method,
        path,
        has_authorization: false,
        has_cookie: false,
        has_origin: false,
    }
}

#[test]
fn zrok_admission_gate_requires_one_time_proof() {
    assert_eq!(
        ZrokAdmission::new(SHARED).unwrap_err(),
        ZrokAdmissionError::InvalidIssuer
    );
    assert_eq!(
        ZrokAdmission::new("https://reserved-fixture.shares.zrok.io/comgu").unwrap_err(),
        ZrokAdmissionError::InvalidIssuer
    );
    let mut gate = ZrokAdmission::new(ZROK).unwrap();
    assert_eq!(gate.issuer_kind(), IssuerKind::Zrok2Reserved);
    assert!(!gate.ready());
    assert_eq!(
        gate.serve(&request("GET", "/mcp")),
        ZrokServeDecision::NotFound
    );
    assert_eq!(
        gate.begin_proof("/wrong", "response"),
        Err(ZrokAdmissionError::InvalidProof)
    );
    assert_eq!(
        gate.begin_proof(&proof_path(), ""),
        Err(ZrokAdmissionError::InvalidProof)
    );
    let path = proof_path();
    gate.begin_proof(&path, "response-fixture").unwrap();
    assert_eq!(
        gate.begin_proof(&path, "response-fixture"),
        Err(ZrokAdmissionError::ProofPending)
    );
    assert_eq!(
        gate.serve(&ZrokRequest {
            method: "GET",
            path: &path,
            has_authorization: true,
            has_cookie: false,
            has_origin: false,
        }),
        ZrokServeDecision::NotFound
    );
    assert_eq!(
        gate.serve(&ZrokRequest {
            method: "GET",
            path: &path,
            has_authorization: false,
            has_cookie: true,
            has_origin: false,
        }),
        ZrokServeDecision::NotFound
    );
    assert_eq!(
        gate.serve(&ZrokRequest {
            method: "GET",
            path: &path,
            has_authorization: false,
            has_cookie: false,
            has_origin: true,
        }),
        ZrokServeDecision::NotFound
    );
    assert_eq!(
        gate.serve(&request("POST", &path)),
        ZrokServeDecision::NotFound
    );
    assert_eq!(
        gate.serve(&request("GET", "/other")),
        ZrokServeDecision::NotFound
    );
    assert_eq!(
        gate.serve(&request("GET", &path)),
        ZrokServeDecision::ChallengeServed {
            response: "response-fixture".to_owned()
        }
    );
    assert_eq!(
        gate.serve(&request("GET", &path)),
        ZrokServeDecision::NotFound
    );
    assert_eq!(gate.complete_proof(true), Ok(()));
    assert!(gate.ready());
    assert_eq!(
        gate.begin_proof(&proof_path(), "response-fixture"),
        Err(ZrokAdmissionError::AlreadyGranted)
    );
    assert_eq!(
        gate.serve(&request("GET", "/mcp")),
        ZrokServeDecision::Forward
    );
    assert_eq!(
        gate.serve(&request("GET", &path)),
        ZrokServeDecision::NotFound
    );
    gate.set_live(false);
    assert!(!gate.ready());
    assert_eq!(
        gate.serve(&request("GET", "/mcp")),
        ZrokServeDecision::NotFound
    );
    gate.set_live(true);
    assert!(gate.ready());
    gate.close();
    assert!(!gate.ready());
    assert_eq!(
        gate.serve(&request("GET", "/mcp")),
        ZrokServeDecision::NotFound
    );
    assert_eq!(
        gate.complete_proof(true),
        Err(ZrokAdmissionError::NoProofPending)
    );
}

#[test]
fn zrok_admission_gate_fails_closed_on_unserved_or_stale_proof() {
    let mut gate = ZrokAdmission::new(ZROK).unwrap();
    let path = proof_path();
    gate.begin_proof(&path, "response-fixture").unwrap();
    assert_eq!(
        gate.complete_proof(true),
        Err(ZrokAdmissionError::ProofNotServed)
    );
    assert!(!gate.ready());
    gate.begin_proof(&path, "response-fixture").unwrap();
    assert_eq!(
        gate.serve(&request("GET", &path)),
        ZrokServeDecision::ChallengeServed {
            response: "response-fixture".to_owned()
        }
    );
    assert_eq!(
        gate.complete_proof(false),
        Err(ZrokAdmissionError::NotCurrent)
    );
    assert!(!gate.ready());
    gate.begin_proof(&path, "response-fixture").unwrap();
    gate.set_live(false);
    assert_eq!(
        gate.serve(&request("GET", &path)),
        ZrokServeDecision::NotFound
    );
    assert_eq!(
        gate.complete_proof(true),
        Err(ZrokAdmissionError::ProofNotServed)
    );
    gate.set_live(true);
    gate.begin_proof(&path, "response-fixture").unwrap();
    assert_eq!(
        gate.serve(&request("GET", &path)),
        ZrokServeDecision::ChallengeServed {
            response: "response-fixture".to_owned()
        }
    );
    assert_eq!(gate.complete_proof(true), Ok(()));
    assert!(gate.ready());
    assert!(!format!("{gate:?}").contains(ZROK));
    assert!(!format!("{gate:?}").contains(&path));
}

#[test]
fn stale_hosted_proof_cannot_consume_replacement_challenge() {
    let mut gate = ZrokAdmission::new(ZROK).unwrap();
    let first = format!("{ZROK_PROOF_PREFIX}first");
    let second = format!("{ZROK_PROOF_PREFIX}second");
    gate.begin_proof(&first, "first-response").unwrap();
    assert_eq!(
        gate.complete_owned_proof(&first, "first-response", false),
        Err(ZrokAdmissionError::ProofNotServed)
    );
    gate.begin_proof(&second, "second-response").unwrap();
    assert_eq!(
        gate.complete_owned_proof(&first, "first-response", true),
        Err(ZrokAdmissionError::NotCurrent)
    );
    assert_eq!(
        gate.serve(&request("GET", &second)),
        ZrokServeDecision::ChallengeServed {
            response: "second-response".to_owned(),
        }
    );
    assert_eq!(
        gate.complete_owned_proof(&second, "second-response", true),
        Ok(())
    );
    assert!(gate.ready());
}

#[test]
fn legacy_complete_proof_refuses_hosted_owner_pending_without_consuming_it() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let mut gate = ZrokAdmission::new(ZROK).unwrap();
    let path = proof_path();
    let current = Arc::new(AtomicBool::new(true));
    let owner = Arc::clone(&current);
    gate.begin_hosted_proof(
        &path,
        "hosted-response",
        Arc::new(move || owner.load(Ordering::Acquire)),
    )
    .unwrap();
    assert!(gate.forward_authority().is_none());
    assert_eq!(
        gate.serve(&request("GET", &path)),
        ZrokServeDecision::ChallengeServed {
            response: "hosted-response".into(),
        }
    );
    assert_eq!(
        gate.complete_proof(true),
        Err(ZrokAdmissionError::NotCurrent)
    );
    assert_eq!(
        gate.complete_proof(false),
        Err(ZrokAdmissionError::NotCurrent)
    );
    assert!(!gate.ready());
    assert!(gate.forward_authority().is_none());
    assert_eq!(
        gate.begin_proof(&path, "replacement"),
        Err(ZrokAdmissionError::ProofPending)
    );
    // Exact pending owner generation remains available only to the proper
    // hosted completion API; neither stale path nor local seam may consume it.
    assert_eq!(
        gate.complete_owned_proof(&path, "wrong-response", true),
        Err(ZrokAdmissionError::NotCurrent)
    );
    assert_eq!(
        gate.complete_owned_proof(&path, "hosted-response", true),
        Ok(())
    );
    assert!(gate.ready());
    assert!(gate.forward_authority().unwrap().is_current());
    current.store(false, Ordering::Release);
    assert!(!gate.ready());
}

#[test]
fn forwarding_receipt_checks_live_owner_outside_admission_lock_and_retires_generation() {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    };
    use std::time::Duration;

    let owner_live = Arc::new(AtomicBool::new(true));
    let owner_calls = Arc::new(AtomicUsize::new(0));
    let publish = Arc::new(AtomicBool::new(false));
    let p = Arc::clone(&publish);
    let mut gate = ZrokAdmission::new(ZROK)
        .unwrap()
        .with_publication_gate(Arc::new(move || p.load(Ordering::Acquire)));
    let owner = Arc::clone(&owner_live);
    let count = Arc::clone(&owner_calls);
    let path = proof_path();
    gate.begin_hosted_proof(
        &path,
        "response",
        Arc::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
            owner.load(Ordering::Acquire)
        }),
    )
    .unwrap();
    assert_eq!(
        gate.serve(&request("GET", &path)),
        ZrokServeDecision::ChallengeServed {
            response: "response".into()
        }
    );
    gate.complete_owned_proof(&path, "response", true).unwrap();
    assert!(!gate.ready());
    let before = owner_calls.load(Ordering::Relaxed);
    // Construction is structural only: no disk-backed owner callback under
    // lock. An early receipt withheld by publication remains retired.
    let withheld = gate.forward_authority().unwrap();
    assert_eq!(owner_calls.load(Ordering::Relaxed), before);
    assert!(!withheld.is_current());
    publish.store(true, Ordering::Release);
    assert!(!withheld.is_current());
    assert_eq!(
        gate.serve(&request("POST", "/mcp")),
        ZrokServeDecision::Forward
    );
    let receipt = gate.forward_authority().unwrap();
    assert!(receipt.is_current());
    let locked_gate = Mutex::new(gate);
    let guard = locked_gate.lock().unwrap();
    let outside = receipt.clone();
    let (sender, receiver) = mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        sender.send(outside.is_current()).unwrap();
    });
    // The actual action's owner check must not spuriously revoke because
    // an unrelated request or status read currently holds the gate.
    let checked = receiver.recv_timeout(Duration::from_secs(1));
    drop(guard);
    worker.join().unwrap();
    assert!(checked.unwrap());
    assert!(receipt.is_current());
    let mut gate = locked_gate.into_inner().unwrap();

    // Withdrawing publication and restoring it cannot revive the receipt
    // that saw it withdrawn, even if a faulty fixture toggles it back.
    publish.store(false, Ordering::Release);
    assert!(!receipt.is_current());
    publish.store(true, Ordering::Release);
    assert!(!receipt.is_current());
    let new_receipt = gate.forward_authority().unwrap();
    assert!(new_receipt.is_current());
    assert!(new_receipt.same_generation(&receipt));

    // A current owner callback is evaluated live, and an old receipt cannot
    // be reused once it observed a changed owner grant.
    owner_live.store(false, Ordering::Release);
    assert!(!new_receipt.is_current());
    owner_live.store(true, Ordering::Release);
    assert!(!new_receipt.is_current());
    let old_generation = gate.forward_authority().unwrap();
    assert!(old_generation.is_current());
    gate.set_live(false);
    assert!(gate.forward_authority().is_none());
    gate.set_live(true);
    // The legacy gate may return to ready, but its existing actions never
    // reuse the old structural generation even across a rapid off/on.
    let renewed = gate.forward_authority().unwrap();
    assert!(!old_generation.same_generation(&renewed));
    assert!(!old_generation.is_current());
    assert!(renewed.is_current());
    assert!(!format!("{renewed:?}").contains(ZROK));
    gate.close();
    assert!(!renewed.is_current());
    assert!(gate.forward_authority().is_none());
}

#[test]
fn forwarding_receipt_retires_on_admission_drop_or_publication_gate_replacement() {
    use std::sync::Arc;
    let mut gate = ZrokAdmission::new(ZROK).unwrap();
    let path = proof_path();
    gate.begin_proof(&path, "response").unwrap();
    assert!(matches!(
        gate.serve(&request("GET", &path)),
        ZrokServeDecision::ChallengeServed { .. }
    ));
    gate.complete_proof(true).unwrap();
    let before = gate.forward_authority().unwrap();
    assert!(before.is_current());
    let gate = gate.with_publication_gate(Arc::new(|| true));
    let after = gate.forward_authority().unwrap();
    assert!(!before.same_generation(&after));
    assert!(!before.is_current());
    assert!(after.is_current());
    drop(gate);
    assert!(!after.is_current());
}

#[test]
fn two_phase_challenge_consumption_requires_checked_exact_preparation_once() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let mut gate = ZrokAdmission::new(ZROK).unwrap();
    let path = proof_path();
    gate.begin_hosted_proof(
        &path,
        "response",
        Arc::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
            true
        }),
    )
    .unwrap();
    let baseline = calls.load(Ordering::Relaxed);
    let unchecked = gate.prepare_serve(&request("GET", &path)).unwrap();
    assert!(unchecked.forward_authority().is_none());
    assert!(unchecked.challenge_authority().is_none());
    assert_eq!(gate.commit_serve(unchecked), ZrokServeDecision::NotFound);
    let mut first = gate.prepare_serve(&request("GET", &path)).unwrap();
    let mut competing = gate.prepare_serve(&request("GET", &path)).unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), baseline);
    assert!(first.is_current());
    assert!(competing.is_current());
    let checked = calls.load(Ordering::Relaxed);
    assert_eq!(checked, baseline + 2);
    assert!(first.forward_authority().is_none());
    let response_authority = first.challenge_authority().unwrap();
    assert_eq!(
        gate.commit_serve(first),
        ZrokServeDecision::ChallengeServed {
            response: "response".into()
        }
    );
    assert_eq!(gate.commit_serve(competing), ZrokServeDecision::NotFound);
    assert_eq!(calls.load(Ordering::Relaxed), checked);
    // Rare anonymous challenge response has one additional off-lock owner
    // check before delivery. The commit itself never runs that callback.
    assert!(response_authority.is_current());
    assert_eq!(calls.load(Ordering::Relaxed), checked + 1);
    assert!(gate.prepare_serve(&request("GET", &path)).is_none());
    assert_eq!(gate.complete_owned_proof(&path, "response", true), Ok(()));
    assert!(!response_authority.is_current());
    assert!(gate.ready());
}

#[test]
fn two_phase_forward_checks_owner_and_publication_once_outside_lock() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    let owner_calls = Arc::new(AtomicUsize::new(0));
    let pub_calls = Arc::new(AtomicUsize::new(0));
    let publication = Arc::new(AtomicBool::new(true));
    let p = Arc::clone(&publication);
    let count = Arc::clone(&pub_calls);
    let mut gate = ZrokAdmission::new(ZROK)
        .unwrap()
        .with_publication_gate(Arc::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
            p.load(Ordering::Acquire)
        }));
    let count = Arc::clone(&owner_calls);
    let path = proof_path();
    gate.begin_hosted_proof(
        &path,
        "response",
        Arc::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
            true
        }),
    )
    .unwrap();
    assert!(matches!(
        gate.serve(&request("GET", &path)),
        ZrokServeDecision::ChallengeServed { .. }
    ));
    gate.complete_owned_proof(&path, "response", true).unwrap();
    let before = (
        owner_calls.load(Ordering::Relaxed),
        pub_calls.load(Ordering::Relaxed),
    );
    let unchecked = gate.prepare_serve(&request("POST", "/mcp")).unwrap();
    assert!(unchecked.forward_authority().is_none());
    assert_eq!(gate.commit_serve(unchecked), ZrokServeDecision::NotFound);
    let mut forward = gate.prepare_serve(&request("POST", "/mcp")).unwrap();
    assert_eq!(
        (
            owner_calls.load(Ordering::Relaxed),
            pub_calls.load(Ordering::Relaxed)
        ),
        before
    );
    assert!(forward.is_current());
    let checked = (before.0 + 1, before.1 + 1);
    assert_eq!(
        (
            owner_calls.load(Ordering::Relaxed),
            pub_calls.load(Ordering::Relaxed)
        ),
        checked
    );
    let receipt = forward.forward_authority().unwrap();
    assert_eq!(gate.commit_serve(forward), ZrokServeDecision::Forward);
    assert_eq!(
        (
            owner_calls.load(Ordering::Relaxed),
            pub_calls.load(Ordering::Relaxed)
        ),
        checked
    );
    // Check publication only after structural commit, without duplicating
    // the disk-backed owner predicate. Downstream actions still use the
    // full current check before any sensitive operation.
    assert!(receipt.publication_is_current());
    assert_eq!(owner_calls.load(Ordering::Relaxed), checked.0);
    assert_eq!(pub_calls.load(Ordering::Relaxed), checked.1 + 1);
    publication.store(false, Ordering::Release);
    assert!(!receipt.publication_is_current());
    assert_eq!(owner_calls.load(Ordering::Relaxed), checked.0);
    publication.store(true, Ordering::Release);
    assert!(!receipt.is_current());
}

#[test]
fn postcommit_challenge_recheck_withdraws_response_and_forbids_stale_completion() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let current = Arc::new(AtomicBool::new(true));
    let owner = Arc::clone(&current);
    let mut gate = ZrokAdmission::new(ZROK).unwrap();
    let path = proof_path();
    gate.begin_hosted_proof(
        &path,
        "response",
        Arc::new(move || owner.load(Ordering::Acquire)),
    )
    .unwrap();
    let mut prepared = gate.prepare_serve(&request("GET", &path)).unwrap();
    assert!(prepared.is_current());
    let delivery = prepared.challenge_authority().unwrap();
    // Owner can revoke while the gateway reacquires its short structural
    // lock, without changing the pending identity yet. Commit by itself is
    // not permission to emit a stale anonymous response.
    current.store(false, Ordering::Release);
    assert!(matches!(
        gate.commit_serve(prepared),
        ZrokServeDecision::ChallengeServed { .. }
    ));
    assert!(!delivery.is_current());
    // Even buggy ABA owner predicates cannot resurrect the consumed nonce
    // after that final check, and no subsequent challenge is served.
    current.store(true, Ordering::Release);
    assert!(!delivery.is_current());
    assert!(gate.prepare_serve(&request("GET", &path)).is_none());
    assert_eq!(
        gate.complete_owned_proof(&path, "response", true),
        Err(ZrokAdmissionError::NotCurrent)
    );
    assert!(!gate.ready());
}

#[test]
fn two_phase_stale_preparations_do_not_authorize_replacements_or_off_on_generations() {
    let mut gate = ZrokAdmission::new(ZROK).unwrap();
    let path = proof_path();
    gate.begin_proof(&path, "same-response").unwrap();
    let mut stale = gate.prepare_serve(&request("GET", &path)).unwrap();
    assert!(stale.is_current());
    // Replace with identical path AND response bytes. Identity, not
    // serialized challenge equality, controls stale preparation.
    assert_eq!(
        gate.complete_proof(false),
        Err(ZrokAdmissionError::ProofNotServed)
    );
    gate.begin_proof(&path, "same-response").unwrap();
    assert_eq!(gate.commit_serve(stale), ZrokServeDecision::NotFound);
    let mut pending = gate.prepare_serve(&request("GET", &path)).unwrap();
    assert!(pending.is_current());
    gate.set_live(false);
    gate.set_live(true);
    assert_eq!(gate.commit_serve(pending), ZrokServeDecision::NotFound);
    assert!(gate.prepare_serve(&request("GET", &path)).is_none());
    assert_eq!(
        gate.complete_proof(true),
        Err(ZrokAdmissionError::ProofNotServed)
    );
    gate.begin_proof(&path, "new-response").unwrap();
    assert!(matches!(
        gate.serve(&request("GET", &path)),
        ZrokServeDecision::ChallengeServed { .. }
    ));
    gate.complete_proof(true).unwrap();
    let mut old = gate.prepare_serve(&request("POST", "/mcp")).unwrap();
    assert!(old.is_current());
    let receipt = old.forward_authority().unwrap();
    gate.set_live(false);
    gate.set_live(true);
    assert_eq!(gate.commit_serve(old), ZrokServeDecision::NotFound);
    assert!(!receipt.is_current());
    let mut fresh = gate.prepare_serve(&request("POST", "/mcp")).unwrap();
    assert!(fresh.is_current());
    let fresh_receipt = fresh.forward_authority().unwrap();
    assert!(!fresh_receipt.same_generation(&receipt));
    assert_eq!(gate.commit_serve(fresh), ZrokServeDecision::Forward);
    gate.close();
    assert!(!fresh_receipt.is_current());
}

#[test]
fn slow_challenge_owner_check_allows_admission_close_and_revoke_without_stale_grant() {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use std::time::Duration;

    for close in [false, true] {
        let gate = Arc::new(Mutex::new(ZrokAdmission::new(ZROK).unwrap()));
        let block = Arc::new(AtomicBool::new(false));
        let live = Arc::new(AtomicBool::new(true));
        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        let release_rx = Mutex::new(release_rx);
        let should_block = Arc::clone(&block);
        let owner_live = Arc::clone(&live);
        let path = proof_path();
        gate.lock()
            .unwrap()
            .begin_hosted_proof(
                &path,
                "response",
                Arc::new(move || {
                    if should_block.load(Ordering::Acquire) {
                        if entered_tx.send(()).is_err() {
                            return false;
                        }
                        if release_rx
                            .lock()
                            .unwrap()
                            .recv_timeout(Duration::from_secs(2))
                            .is_err()
                        {
                            return false;
                        }
                    }
                    owner_live.load(Ordering::Acquire)
                }),
            )
            .unwrap();
        let mut prepared = gate
            .lock()
            .unwrap()
            .prepare_serve(&request("GET", &path))
            .unwrap();
        block.store(true, Ordering::Release);
        let worker = std::thread::spawn(move || {
            let checked = prepared.is_current();
            (checked, prepared)
        });
        entered_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        // The callback is intentionally blocked, but structural close or
        // other admission work can proceed immediately on this mutex.
        {
            let mut admission = gate.try_lock().expect("callback held admission lock");
            if close {
                admission.close();
            } else {
                live.store(false, Ordering::Release);
            }
        }
        release_tx.send(()).unwrap();
        let (checked, prepared) = worker.join().unwrap();
        assert!(!checked);
        assert_eq!(
            gate.lock().unwrap().commit_serve(prepared),
            ZrokServeDecision::NotFound
        );
        block.store(false, Ordering::Release);
        live.store(true, Ordering::Release);
        // A false owner check retires this exact pending challenge. Neither
        // toggling the fixture predicate back nor closing can resurrect it.
        assert!(
            gate.lock()
                .unwrap()
                .prepare_serve(&request("GET", &path))
                .is_none()
        );
        assert!(!gate.lock().unwrap().ready());
    }
}

#[test]
fn slow_begin_owner_check_does_not_hold_gate_or_authorize_new_vacancy() {
    use std::sync::{Arc, Condvar, Mutex, mpsc};
    use std::time::Duration;
    let gate = Arc::new(Mutex::new(ZrokAdmission::new(ZROK).unwrap()));
    let path = proof_path();
    let (entered, observed) = mpsc::sync_channel(1);
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let callback_release = Arc::clone(&release);
    let mut prepared = gate
        .lock()
        .unwrap()
        .prepare_begin_proof(
            &path,
            "response",
            Some(Arc::new(move || {
                let _ = entered.send(());
                let (lock, ready) = &*callback_release;
                let _guard = ready
                    .wait_while(lock.lock().unwrap(), |released| !*released)
                    .unwrap();
                true
            })),
        )
        .unwrap();
    let worker = std::thread::spawn(move || {
        let current = prepared.is_current();
        (current, prepared)
    });
    let reached = observed.recv_timeout(Duration::from_secs(2)).is_ok();
    let changed = gate.try_lock().is_ok_and(|mut gate| {
        gate.set_live(false);
        gate.set_live(true);
        true
    });
    *release.0.lock().unwrap() = true;
    release.1.notify_all();
    let (current, prepared) = worker.join().unwrap();
    assert!(
        reached && changed,
        "slow start check must not hold admission"
    );
    assert!(!current, "off/on withdrawal retired the original vacancy");
    assert!(gate.lock().unwrap().commit_begin_proof(prepared).is_err());

    let mut gate = gate.lock().unwrap();
    let mut stale = gate.prepare_begin_proof(&path, "response", None).unwrap();
    assert!(stale.is_current());
    let mut competitor = gate.prepare_begin_proof(&path, "response", None).unwrap();
    assert!(competitor.is_current());
    let exact = gate.commit_begin_proof(competitor).unwrap();
    gate.cancel_proof_attempt(&exact);
    assert!(
        gate.commit_begin_proof(stale).is_err(),
        "vacancy ABA must not restart an old begin"
    );
    let unchecked = gate.prepare_begin_proof(&path, "response", None).unwrap();
    assert!(gate.commit_begin_proof(unchecked).is_err());
    gate.begin_proof(&path, "response").unwrap();
}

#[test]
fn slow_finish_owner_check_cannot_grant_or_cancel_replacement() {
    use std::sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use std::time::Duration;
    let gate = Arc::new(Mutex::new(ZrokAdmission::new(ZROK).unwrap()));
    let path = proof_path();
    let paused = Arc::new(AtomicBool::new(false));
    let active = Arc::new(AtomicBool::new(true));
    let check_active = Arc::clone(&active);
    let check_pause = Arc::clone(&paused);
    let (entered, observed) = mpsc::sync_channel(1);
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let callback_release = Arc::clone(&release);
    let mut begin = gate
        .lock()
        .unwrap()
        .prepare_begin_proof(
            &path,
            "response",
            Some(Arc::new(move || {
                if check_pause.load(Ordering::Acquire) {
                    let _ = entered.send(());
                    let (lock, ready) = &*callback_release;
                    let _guard = ready
                        .wait_while(lock.lock().unwrap(), |released| !*released)
                        .unwrap();
                }
                check_active.load(Ordering::Acquire)
            })),
        )
        .unwrap();
    assert!(begin.is_current());
    let original = gate.lock().unwrap().commit_begin_proof(begin).unwrap();
    assert!(matches!(
        gate.lock().unwrap().serve(&request("GET", &path)),
        ZrokServeDecision::ChallengeServed { .. }
    ));
    let mut finish = gate
        .lock()
        .unwrap()
        .prepare_complete_attempt(&original)
        .unwrap();
    paused.store(true, Ordering::Release);
    let worker = std::thread::spawn(move || {
        let valid = finish.is_current(true);
        (valid, finish)
    });
    let reached = observed.recv_timeout(Duration::from_secs(2)).is_ok();
    let mut replacement = None;
    let changed = gate.try_lock().is_ok_and(|mut gate| {
        gate.cancel_proof_attempt(&original);
        let mut begin = gate.prepare_begin_proof(&path, "response", None).unwrap();
        // No owner callback in this legacy fixture.
        assert!(begin.is_current());
        replacement = Some(gate.commit_begin_proof(begin).unwrap());
        true
    });
    active.store(false, Ordering::Release);
    *release.0.lock().unwrap() = true;
    release.1.notify_all();
    let (valid, finish) = worker.join().unwrap();
    assert!(
        reached && changed,
        "slow finish check must not hold admission"
    );
    assert!(!valid);
    let mut gate = gate.lock().unwrap();
    assert_eq!(
        gate.commit_finish_proof(finish).unwrap_err(),
        ZrokAdmissionError::NotCurrent
    );
    gate.cancel_proof_attempt(&original);
    assert!(matches!(
        gate.serve(&request("GET", &path)),
        ZrokServeDecision::ChallengeServed { .. }
    ));
    let mut fresh = gate
        .prepare_complete_attempt(&replacement.unwrap())
        .unwrap();
    assert!(fresh.is_current(true));
    let grant = gate.commit_finish_proof(fresh).unwrap();
    assert!(grant.is_current());
    assert!(gate.ready());
    gate.cancel_granted_proof(&grant);
    assert!(!gate.ready());
    assert!(!grant.is_current());
}

#[test]
fn finish_rejects_unchecked_unserved_and_retired_pending_snapshots() {
    let mut gate = ZrokAdmission::new(ZROK).unwrap();
    let path = proof_path();
    gate.begin_proof(&path, "response").unwrap();
    let unchecked = gate.prepare_complete_proof().unwrap();
    assert_eq!(
        gate.commit_finish_proof(unchecked).unwrap_err(),
        ZrokAdmissionError::NotCurrent
    );
    let mut unserved = gate.prepare_complete_proof().unwrap();
    assert!(!unserved.is_current(true));
    assert!(matches!(
        gate.serve(&request("GET", &path)),
        ZrokServeDecision::ChallengeServed { .. }
    ));
    assert_eq!(
        gate.commit_finish_proof(unserved).unwrap_err(),
        ZrokAdmissionError::ProofNotServed
    );
    assert!(!gate.ready());
    gate.begin_proof(&path, "response").unwrap();
    assert!(matches!(
        gate.serve(&request("GET", &path)),
        ZrokServeDecision::ChallengeServed { .. }
    ));
    let mut finish = gate.prepare_complete_proof().unwrap();
    assert!(finish.is_current(true));
    gate.set_live(false);
    gate.set_live(true);
    assert_eq!(
        gate.commit_finish_proof(finish).unwrap_err(),
        ZrokAdmissionError::NotCurrent
    );
    assert!(!gate.ready());
    gate.begin_proof(&path, "response").unwrap();
}

#[test]
fn zrok_stop_plan_is_explicit_and_preserves_legacy_files() {
    assert_eq!(
        plan_zrok_stop(true, true),
        ZrokStopPlan {
            persist_stopped_intent: true,
            close_owner: true,
            clear_ready: true
        }
    );
    assert_eq!(
        plan_zrok_stop(false, false),
        ZrokStopPlan {
            persist_stopped_intent: false,
            close_owner: false,
            clear_ready: false
        }
    );
    assert_eq!(
        plan_zrok_stop(true, false),
        ZrokStopPlan {
            persist_stopped_intent: true,
            close_owner: false,
            clear_ready: false
        }
    );
    assert_eq!(
        plan_zrok_stop(false, true),
        ZrokStopPlan {
            persist_stopped_intent: false,
            close_owner: true,
            clear_ready: true
        }
    );
}
