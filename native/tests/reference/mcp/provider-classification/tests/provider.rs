use comgu_provider_classification::*;

const HOST: &str = "node.fixture.ts.net";
const SHARED: &str = "https://node.fixture.ts.net/comgu";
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
fn core_modes_are_not_gemini_ingress_types() {
    assert_eq!(CoreMode::from_config("openai"), Some(CoreMode::OpenAi));
    assert_eq!(
        CoreMode::from_config("cloudflared"),
        Some(CoreMode::Cloudflared)
    );
    assert_eq!(
        CoreMode::from_config("manual"),
        Some(CoreMode::ManualLocalOnly)
    );
    for not_core in ["tailscale", "zrok", "zrok2", "OpenAI", ""] {
        assert_eq!(CoreMode::from_config(not_core), None);
    }
}

#[test]
fn exact_gemini_issuer_conventions_no_alias_normalization() {
    for (url, kind) in [
        (
            "https://node.fixture.ts.net",
            IssuerKind::TailscaleLegacyLocal443,
        ),
        (
            "https://node.fixture.ts.net:8443",
            IssuerKind::TailscaleDedicated8443,
        ),
        (
            "https://node.fixture.ts.net:10000",
            IssuerKind::TailscaleDedicated10000,
        ),
        (SHARED, IssuerKind::TailscaleShared443),
        (ZROK, IssuerKind::Zrok2Reserved),
    ] {
        let issuer = classify_issuer(url).unwrap();
        assert_eq!(issuer.kind(), kind);
        assert!(!format!("{issuer:?}").contains(url));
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
}

#[test]
fn matches_three_frozen_shared_mapping_projections_and_never_claims_readiness() {
    let full = mapping(443, &ALL_SHARED);
    let partial = mapping(443, &ALL_SHARED[1..]);
    let private = PublicMapping {
        funnel_public: false,
        ..full
    };
    let local = LocalListener::NoOwnerPortFree;
    let policy = SharedPolicy::Allows443;
    let mut projected = std::collections::BTreeMap::new();
    let configured_core = ["openai", "cloudflared", "manual"]
        .into_iter()
        .filter(|kind| CoreMode::from_config(kind).is_some())
        .collect::<Vec<_>>()
        .join(",");
    for section in ["core.config", "core.dispatch", "core.type"] {
        projected.insert(section, configured_core.clone());
    }
    projected.insert("mounts", SHARED_MOUNTS.join(","));
    for (case, entry) in [
        ("complete", full),
        ("partial", partial),
        ("private", private),
    ] {
        let mapped = match classify(SHARED, &[entry], policy, local) {
            TailscaleStatus::NeedsVerification {
                mapped: true,
                foreground: false,
            } => "mapped",
            TailscaleStatus::Conflict(RouteConflict::PartialNamespace) => {
                "conflict:partial-namespace"
            }
            TailscaleStatus::Conflict(RouteConflict::Private) => "conflict:private-443",
            unexpected => panic!("unexpected classification: {unexpected:?}"),
        };
        projected.insert(case, mapped.to_owned());
    }
    projected.insert("zrokReserved", classify_issuer(ZROK).is_some().to_string());
    projected.insert(
        "zrokNoSubpath",
        classify_issuer("https://reserved-fixture.shares.zrok.io/comgu")
            .is_none()
            .to_string(),
    );
    projected.insert(
        "zrokNoTailnetAlias",
        (classify_issuer(SHARED).unwrap().kind() != IssuerKind::Zrok2Reserved).to_string(),
    );
    projected.insert("zrokBindingPort", ZROK_LOOPBACK_PORT.to_string());
    let route = ZrokRoute {
        canonical_issuer: ZROK,
        selected_root: "fixture",
        revision: 1,
    };
    let scope = ZrokScope {
        revision: 2,
        capabilities: 3,
    };
    let status = classify_zrok_resume(
        Some(route),
        ZrokIntent::Active { route, scope },
        scope,
        PairObservation::OwnerConfirmsExactRetainedPair,
        Some(5),
        ProofObservation::None,
    );
    projected.insert(
        "zrokNoReadyBeforeProof",
        (status != ZrokStatus::OwnerReportsVerifiedCurrent).to_string(),
    );
    for line in include_str!("../fixtures/v4-provider.tsv").lines() {
        let (key, value) = line.split_once('\t').unwrap();
        assert_eq!(projected.remove(key).as_deref(), Some(value), "{key}");
    }
    assert!(projected.is_empty());
}

#[test]
fn legacy_and_dedicated_vs_shared_serve_rules_stay_distinct() {
    let ordinary = [Handler {
        mount: "/",
        proxy: "http://127.0.0.1:43827/",
    }];
    let exact = mapping(8443, &ordinary);
    let local = LocalListener::NoOwnerPortFree;
    let policy = SharedPolicy::Disabled;
    let host = "https://node.fixture.ts.net:8443";
    assert_eq!(
        classify(host, &[exact], policy, local),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    );
    assert_eq!(
        classify(
            host,
            &[PublicMapping {
                foreground: true,
                ..exact
            }],
            policy,
            local
        ),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: true
        }
    );
    assert_eq!(
        classify(
            host,
            &[PublicMapping {
                funnel_public: false,
                ..exact
            }],
            policy,
            local
        ),
        TailscaleStatus::Conflict(RouteConflict::Private)
    );
    assert_eq!(
        classify(host, &[mapping(8443, &ALL_SHARED)], policy, local),
        TailscaleStatus::Conflict(RouteConflict::Incompatible)
    );
    assert_eq!(
        classify("https://node.fixture.ts.net", &[], policy, local),
        TailscaleStatus::LegacyLocalOnly
    );
    assert_eq!(
        classify(SHARED, &[mapping(443, &ALL_SHARED)], policy, local),
        TailscaleStatus::FunnelDisabled
    );
    let entry = PublicMapping {
        foreground: true,
        ..mapping(443, &ALL_SHARED)
    };
    assert_eq!(
        classify(SHARED, &[entry], SharedPolicy::Allows443, local),
        TailscaleStatus::Conflict(RouteConflict::ForegroundShared443)
    );
}

#[test]
fn absent_unknown_and_competing_shared_maps_do_not_infer_readiness() {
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
    let conflicting = PublicMapping {
        hostname: "other.fixture.ts.net",
        ..mapping(443, &ALL_SHARED)
    };
    assert_eq!(
        classify(
            SHARED,
            &[conflicting],
            SharedPolicy::Allows443,
            LocalListener::NoOwnerPortFree
        ),
        TailscaleStatus::Conflict(RouteConflict::OtherHostOrDuplicate)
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
fn explicit_stop_overrides_valid_configuration_and_stale_proof() {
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
            Some(ROUTE),
            ZrokIntent::UnavailableOrLegacy,
            SCOPE,
            PairObservation::OwnerConfirmsExactRetainedPair,
            Some(7),
            proof
        ),
        ZrokStatus::NeedsVerification
    );
}

#[test]
fn zrok_aba_scope_and_capability_changes_require_new_owner_evidence() {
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
                capabilities: 4,
                ..SCOPE
            },
            pair,
            None,
            ProofObservation::None
        ),
        ZrokStatus::StaleIntent
    );
}

#[test]
fn zrok_verified_diagnostic_requires_same_owner_generation_and_exact_scope() {
    let reduced = ZrokScope {
        capabilities: 1,
        ..SCOPE
    };
    let pair = PairObservation::OwnerConfirmsExactRetainedPair;
    let intent = ZrokIntent::Active {
        route: ROUTE,
        scope: SCOPE,
    };
    let proof = ProofObservation::OwnerObserved {
        route: ROUTE,
        scope: reduced,
        listener_generation: 7,
    };
    assert_eq!(
        classify_zrok_resume(Some(ROUTE), intent, reduced, pair, Some(8), proof),
        ZrokStatus::NeedsVerification
    );
    assert_eq!(
        classify_zrok_resume(
            Some(ROUTE),
            intent,
            reduced,
            PairObservation::NotResumable,
            Some(7),
            proof
        ),
        ZrokStatus::NeedsVerification
    );
    assert_eq!(
        classify_zrok_resume(Some(ROUTE), intent, reduced, pair, Some(7), proof),
        ZrokStatus::OwnerReportsVerifiedCurrent
    );
    let review = ProofObservation::Interstitial {
        route: ROUTE,
        scope: reduced,
        listener_generation: 7,
    };
    assert_eq!(
        classify_zrok_resume(Some(ROUTE), intent, reduced, pair, Some(7), review),
        ZrokStatus::NeedsManualReview
    );
    assert_eq!(
        classify_zrok_resume(Some(ROUTE), intent, reduced, pair, Some(8), review),
        ZrokStatus::NeedsVerification
    );
}
