use comgu_provider_mocks::{
    DUMMY_TAILSCALE_KEY, TailscaleMock, dedicated_serve_config, foreground_shared_serve_config,
    private_shared_serve_config, shared_serve_config,
};
use comgu_tunnel::*;
use serde_json::{Value, json};

const HOST: &str = "node.fixture.ts.net";
const SHARED: &str = "https://node.fixture.ts.net/comgu";
const DEDICATED_8443: &str = "https://node.fixture.ts.net:8443";
const DEDICATED_10000: &str = "https://node.fixture.ts.net:10000";
const LEGACY: &str = "https://node.fixture.ts.net";
const LOCAL: u16 = 43_827;

fn tcp_client(mock: &TailscaleMock) -> LocalApiClient {
    let endpoint = LocalApiEndpoint::loopback_tcp(mock.addr()).unwrap();
    LocalApiClient::new(endpoint)
}

fn status_with_caps(capabilities: Value, cap_map: Value) -> Value {
    json!({
        "BackendState": "Running",
        "Running": true,
        "Self": {
            "DNSName": "node.fixture.ts.net.",
            "Online": true,
            "TailscaleIPs": ["100.64.0.1"],
            "Capabilities": capabilities,
            "CapMap": cap_map
        },
        "MagicDNSSuffix": "fixture.ts.net",
        "CertDomains": ["node.fixture.ts.net"]
    })
}

#[test]
fn localapi_status_and_prefs_parse_over_loopback_tcp() {
    let mock = TailscaleMock::start_tcp().unwrap();
    assert!(mock.addr().ip().is_loopback());
    let client = tcp_client(&mock);
    let status = client.status().unwrap();
    assert_eq!(status.backend_state(), "Running");
    assert!(status.running());
    assert_eq!(status.dns_name(), "node.fixture.ts.net.");
    assert!(status.online());
    assert_eq!(status.tailscale_ips(), ["100.64.0.1", "fd7a:115c:a1e0::1"]);
    assert_eq!(status.magic_dns_suffix(), "fixture.ts.net");
    assert_eq!(status.cert_domains(), ["node.fixture.ts.net"]);
    assert_eq!(status.shared_policy(), SharedPolicy::Allows443);
    assert!(matches!(
        status.node(),
        Node::Running {
            shared_policy: SharedPolicy::Allows443,
            ..
        }
    ));
    let prefs = client.prefs().unwrap();
    assert_eq!(prefs.advertise_services(), ["svc:comgu"]);
    assert!(prefs.want_running());
    assert!(!prefs.logged_out());
    let debug = format!("{status:?} {prefs:?} {client:?}");
    assert!(!debug.contains(DUMMY_TAILSCALE_KEY));
    assert!(!debug.contains("tskey-test-"));
    assert!(!debug.contains("privkey:"));
    let requests = mock.requests();
    assert!(requests.contains(&("GET".to_owned(), "/localapi/v0/status".to_owned())));
    assert!(requests.contains(&("GET".to_owned(), "/localapi/v0/prefs".to_owned())));
    assert!(!requests.contains(&("GET".to_owned(), "/localapi/v0/serve-config".to_owned())));
}

#[test]
fn shared_serve_classification_over_localapi() {
    let mock = TailscaleMock::start_tcp().unwrap();
    let client = tcp_client(&mock);
    let route = TailscaleRoute::parse("comgu-root", SHARED, LOCAL).unwrap();
    assert_eq!(route.canonical_issuer(), SHARED);
    assert_eq!(route.issuer_kind(), IssuerKind::TailscaleShared443);
    assert_eq!(
        client
            .classify(&route, LocalListener::NoOwnerPortFree)
            .unwrap(),
        TailscaleStatus::NeedsVerification {
            mapped: false,
            foreground: false
        }
    );
    mock.set_serve_config(shared_serve_config(HOST, LOCAL));
    assert_eq!(
        client
            .classify(&route, LocalListener::NoOwnerPortFree)
            .unwrap(),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    );
    mock.set_serve_config(private_shared_serve_config(HOST, LOCAL));
    assert_eq!(
        client
            .classify(&route, LocalListener::NoOwnerPortFree)
            .unwrap(),
        TailscaleStatus::Conflict(RouteConflict::Private)
    );
    mock.set_serve_config(foreground_shared_serve_config(HOST, LOCAL));
    assert_eq!(
        client
            .classify(&route, LocalListener::NoOwnerPortFree)
            .unwrap(),
        TailscaleStatus::Conflict(RouteConflict::ForegroundShared443)
    );
    let mut partial = shared_serve_config(HOST, LOCAL);
    let shared_key = format!("{HOST}:443");
    partial["Web"][shared_key.as_str()]["Handlers"]
        .as_object_mut()
        .unwrap()
        .remove("/comgu");
    mock.set_serve_config(partial);
    assert_eq!(
        client
            .classify(&route, LocalListener::NoOwnerPortFree)
            .unwrap(),
        TailscaleStatus::Conflict(RouteConflict::PartialNamespace)
    );
    let mut unrelated = shared_serve_config(HOST, LOCAL);
    unrelated["TCP"]["8443"] = json!({ "TCPForward": format!("127.0.0.1:{LOCAL}") });
    mock.set_serve_config(unrelated);
    assert_eq!(
        client
            .classify(&route, LocalListener::NoOwnerPortFree)
            .unwrap(),
        TailscaleStatus::Conflict(RouteConflict::LocalPortReserved)
    );
    mock.set_serve_config(shared_serve_config(HOST, LOCAL));
    assert_eq!(
        client
            .classify(&route, LocalListener::NoOwnerPortBusy)
            .unwrap(),
        TailscaleStatus::PortBusy
    );
    assert_eq!(
        client.classify(&route, LocalListener::Unknown).unwrap(),
        TailscaleStatus::Unknown
    );
    let observed = client.observe_serve(SHARED, LOCAL).unwrap();
    assert_eq!(
        observed.classify(
            Node::Running {
                dns_name: "NODE.FIXTURE.TS.NET.",
                shared_policy: SharedPolicy::Allows443,
            },
            LocalListener::OwnedCurrent,
        ),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    );
}

#[test]
fn dedicated_ports_and_legacy_bare_443() {
    let mock = TailscaleMock::start_tcp().unwrap();
    let client = tcp_client(&mock);
    for (issuer, port) in [(DEDICATED_8443, 8443), (DEDICATED_10000, 10000)] {
        let route = TailscaleRoute::parse("comgu-root", issuer, LOCAL).unwrap();
        mock.set_serve_config(dedicated_serve_config(HOST, port, LOCAL));
        assert_eq!(
            client
                .classify(&route, LocalListener::NoOwnerPortFree)
                .unwrap(),
            TailscaleStatus::NeedsVerification {
                mapped: true,
                foreground: false
            }
        );
        let mut private = dedicated_serve_config(HOST, port, LOCAL);
        let funnel_key = format!("{HOST}:{port}");
        private["AllowFunnel"][funnel_key.as_str()] = Value::Bool(false);
        mock.set_serve_config(private);
        assert_eq!(
            client
                .classify(&route, LocalListener::NoOwnerPortFree)
                .unwrap(),
            TailscaleStatus::Conflict(RouteConflict::Private)
        );
        mock.set_serve_config(dedicated_serve_config(HOST, port, LOCAL + 1));
        assert_eq!(
            client
                .classify(&route, LocalListener::NoOwnerPortFree)
                .unwrap(),
            TailscaleStatus::Conflict(RouteConflict::Incompatible)
        );
        let mut foreground = dedicated_serve_config(HOST, port, LOCAL);
        if let Some(object) = foreground.as_object_mut() {
            object.remove("Services");
        }
        mock.set_serve_config(json!({ "Foreground": { "opaque": foreground } }));
        assert_eq!(
            client
                .classify(&route, LocalListener::NoOwnerPortFree)
                .unwrap(),
            TailscaleStatus::NeedsVerification {
                mapped: true,
                foreground: true
            }
        );
    }
    assert_eq!(
        TailscaleRoute::parse("comgu-root", LEGACY, LOCAL).err(),
        Some(TailscaleRouteError::NotGuided)
    );
    assert_eq!(
        TailscaleRoute::parse("comgu-root", "https://tan-comgu-mcp.shares.zrok.io", LOCAL).err(),
        Some(TailscaleRouteError::WrongProvider)
    );
    let legacy = classify_issuer(LEGACY).unwrap();
    assert_eq!(legacy.kind(), IssuerKind::TailscaleLegacyLocal443);
    mock.set_serve_config(shared_serve_config(HOST, LOCAL));
    let status = client.status().unwrap();
    assert_eq!(
        classify_tailscale(
            &legacy,
            LOCAL,
            status.node(),
            Serve::Known {
                entries: &[],
                unrelated_claims_selected_local_port: false
            },
            LocalListener::NoOwnerPortFree,
        ),
        TailscaleStatus::LegacyLocalOnly
    );
}

#[test]
fn offline_wrong_host_and_shared_policy_fail_closed() {
    let mock = TailscaleMock::start_tcp().unwrap();
    let client = tcp_client(&mock);
    let route = TailscaleRoute::parse("comgu-root", SHARED, LOCAL).unwrap();
    mock.set_serve_config(shared_serve_config(HOST, LOCAL));
    mock.set_offline();
    assert_eq!(
        client
            .classify(&route, LocalListener::NoOwnerPortFree)
            .unwrap(),
        TailscaleStatus::Offline
    );
    mock.set_running(true);
    assert_eq!(
        client
            .classify(&route, LocalListener::NoOwnerPortFree)
            .unwrap(),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    );
    mock.set_status(status_with_caps(
        json!(["https", "funnel"]),
        json!({
            "https": null,
            "funnel": null,
            "https://tailscale.com/cap/funnel-ports?ports=8443": null
        }),
    ));
    assert_eq!(
        client
            .classify(&route, LocalListener::NoOwnerPortFree)
            .unwrap(),
        TailscaleStatus::FunnelDisabled
    );
    mock.set_status(status_with_caps(json!([]), json!({})));
    assert_eq!(
        client
            .classify(&route, LocalListener::NoOwnerPortFree)
            .unwrap(),
        TailscaleStatus::Unknown
    );
    mock.set_status(json!({
        "BackendState": "Running",
        "Running": true,
        "Self": {
            "DNSName": "other.fixture.ts.net.",
            "Online": true,
            "Capabilities": ["https", "funnel"],
            "CapMap": {
                "https": null,
                "funnel": null,
                "https://tailscale.com/cap/funnel-ports?ports=443": null
            }
        }
    }));
    assert_eq!(
        client
            .classify(&route, LocalListener::NoOwnerPortFree)
            .unwrap(),
        TailscaleStatus::WrongHost
    );
    mock.set_status(status_with_caps(
        json!(["https", "funnel"]),
        json!({
            "https": null,
            "funnel": null,
            "https://tailscale.com/cap/funnel-ports?ports=443-8443": null
        }),
    ));
    assert_eq!(
        client
            .classify(&route, LocalListener::NoOwnerPortFree)
            .unwrap(),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    );
}

#[cfg(unix)]
#[test]
fn localapi_over_temp_unix_socket() {
    let dir = std::env::temp_dir().join(format!("comgu-tailscale-mock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("tailscaled.sock");
    let mock = TailscaleMock::start_unix(&socket).unwrap();
    assert_eq!(mock.unix_path(), Some(socket.as_path()));
    let client = LocalApiClient::new(LocalApiEndpoint::unix(&socket));
    let status = client.status().unwrap();
    assert_eq!(status.dns_name(), "node.fixture.ts.net.");
    let route = TailscaleRoute::parse("comgu-root", SHARED, LOCAL).unwrap();
    mock.set_serve_config(shared_serve_config(HOST, LOCAL));
    assert_eq!(
        client
            .classify(&route, LocalListener::NoOwnerPortFree)
            .unwrap(),
        TailscaleStatus::NeedsVerification {
            mapped: true,
            foreground: false
        }
    );
    assert_eq!(
        LocalApiEndpoint::production_default(),
        LocalApiEndpoint::unix("/var/run/tailscale/tailscaled.sock")
    );
    drop(mock);
    assert!(!socket.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn endpoints_refuse_non_loopback_and_https() {
    assert_eq!(
        LocalApiEndpoint::loopback_tcp("192.0.2.1:80".parse().unwrap()).err(),
        Some(TransportError::InvalidEndpoint)
    );
    assert_eq!(
        LocalApiEndpoint::loopback_tcp("127.0.0.1:0".parse().unwrap()).err(),
        Some(TransportError::InvalidEndpoint)
    );
    assert!(LocalApiEndpoint::loopback_tcp("127.0.0.1:12345".parse().unwrap()).is_ok());
    for bad in [
        "https://api.zrok.io",
        "http://example.com:80",
        "http://127.0.0.1:80/path",
        "http://127.0.0.1:0",
        "http://127.0.0.1:080",
        "http://10.0.0.1:80",
        "http://localhost:43829",
    ] {
        assert_eq!(
            LoopbackHttpBase::parse(bad).err(),
            Some(TransportError::InvalidEndpoint),
            "{bad}"
        );
    }
    assert!(LoopbackHttpBase::parse("http://127.0.0.1:43829").is_ok());
    assert!(LoopbackHttpBase::parse("http://[::1]:43829").is_ok());
}
