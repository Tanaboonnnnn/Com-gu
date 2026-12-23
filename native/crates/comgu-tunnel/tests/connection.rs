use comgu_tunnel::*;

const CORE_ID: &str = "tunnel_11111111111111111111111111111111";
const DESKTOP_ID: &str = "tunnel_22222222222222222222222222222222";
const API_KEY: &str = "sk-fixture-secret-api-key";
const BINARY_PATH: &str = "C:\\secret-fixture\\tunnel-client.exe";
const CLOUDFLARED_PATH: &str = "C:\\secret-fixture\\cloudflared.exe";
const PROBE_TOKEN: &str = "probe-secret-fixture-token";
const HEALTH_FILE: &str = "C:\\temp-fixture\\health.url";

fn token(byte: char) -> String {
    std::iter::repeat_n(byte, 43).collect()
}

fn local_core() -> LoopbackTarget {
    LoopbackTarget::parse(&format!("http://127.0.0.1:43827/mcp/core/{}", token('A'))).unwrap()
}

fn local_desktop() -> LoopbackTarget {
    LoopbackTarget::parse(&format!(
        "http://127.0.0.1:43827/mcp/desktop/{}",
        token('B')
    ))
    .unwrap()
}

fn local_endpoint() -> LocalEndpoint {
    LocalEndpoint {
        core: local_core(),
        desktop: local_desktop(),
    }
}

fn settings<'a>(
    kind: TunnelKind,
    core_tunnel_id: &'a str,
    desktop_tunnel_id: &'a str,
    binary_path: &'a str,
    linux_desktop_on_core: bool,
) -> TunnelSettings<'a> {
    TunnelSettings {
        kind,
        core_tunnel_id,
        desktop_tunnel_id,
        binary_path,
        linux_desktop_on_core,
    }
}

fn binaries() -> AvailableBinaries {
    AvailableBinaries {
        tunnel_client: LocatedBinary::new(BINARY_PATH),
        cloudflared: LocatedBinary::new(CLOUDFLARED_PATH),
    }
}

fn headers() -> Vec<(String, String)> {
    vec![(OPENAI_DISCOVERY_HEADER.to_owned(), PROBE_TOKEN.to_owned())]
}

fn poll(last_success_ms: Option<i64>, errors: Option<u64>) -> PollHealth {
    PollHealth {
        last_success_ms,
        polls: Some(1),
        errors,
    }
}

#[test]
fn openai_tunnel_id_and_launch_plan() {
    assert!(TunnelId::parse(CORE_ID).is_ok());
    for bad in [
        "",
        "tunnel_",
        "tunnel_1111111111111111111111111111111",
        "tunnel_111111111111111111111111111111111",
        "tunnel_1111111111111111111111111111111A",
        "tunnel_1111111111111111111111111111111g",
        "TUNNEL_11111111111111111111111111111111",
        "11111111111111111111111111111111",
    ] {
        assert!(TunnelId::parse(bad).is_err(), "{bad}");
    }
    assert!(OpenAiApiKey::new("").is_none());
    assert!(OpenAiApiKey::new(API_KEY).is_some());

    let plan = plan_openai_tunnel(
        LocatedBinary::new(BINARY_PATH).unwrap(),
        TunnelId::parse(CORE_ID).unwrap(),
        OpenAiApiKey::new(API_KEY).unwrap(),
        local_core(),
        &headers(),
        HEALTH_FILE,
        SurfaceLabel::Core,
    )
    .unwrap();
    assert_eq!(plan.program(), BINARY_PATH);
    assert_eq!(plan.label(), SurfaceLabel::Core);
    assert_eq!(plan.health_url_file(), HEALTH_FILE);
    assert_eq!(
        plan.args(),
        vec![
            "run",
            "--control-plane.tunnel-id",
            CORE_ID,
            "--health.listen-addr",
            "127.0.0.1:0",
            "--health.url-file",
            HEALTH_FILE,
            "--log.format",
            "json",
            "--log.level",
            "info",
        ]
    );
    let env = plan.env();
    assert_eq!(env[0].0, "CONTROL_PLANE_API_KEY");
    assert_eq!(env[0].1, API_KEY);
    assert_eq!(env[1].0, "MCP_SERVER_URL");
    assert_eq!(env[1].1, format!("url={},channel=main", local_core().url()));
    assert_eq!(env[2].0, "MCP_DISCOVERY_EXTRA_HEADERS");
    assert_eq!(
        env[2].1,
        format!("{OPENAI_DISCOVERY_HEADER}: {PROBE_TOKEN}")
    );
    assert!(!plan.args().iter().any(|arg| arg.contains(API_KEY)));
    assert!(!plan.args().iter().any(|arg| arg.contains(&token('A'))));
    let debug = format!("{plan:?}");
    for secret in [
        API_KEY,
        CORE_ID,
        BINARY_PATH,
        PROBE_TOKEN,
        HEALTH_FILE,
        &token('A'),
    ] {
        assert!(!debug.contains(secret), "{debug}");
    }
    assert!(!format!("{:?}", TunnelId::parse(CORE_ID).unwrap()).contains(CORE_ID));
    assert!(!format!("{:?}", OpenAiApiKey::new(API_KEY).unwrap()).contains(API_KEY));
    assert!(!format!("{:?}", LocatedBinary::new(BINARY_PATH).unwrap()).contains(BINARY_PATH));

    let no_headers = plan_openai_tunnel(
        LocatedBinary::new(BINARY_PATH).unwrap(),
        TunnelId::parse(CORE_ID).unwrap(),
        OpenAiApiKey::new(API_KEY).unwrap(),
        local_core(),
        &[],
        HEALTH_FILE,
        SurfaceLabel::Desktop,
    )
    .unwrap();
    assert_eq!(no_headers.env().len(), 2);
    assert_eq!(no_headers.label(), SurfaceLabel::Desktop);
    assert_eq!(
        plan_openai_tunnel(
            LocatedBinary::new(BINARY_PATH).unwrap(),
            TunnelId::parse(CORE_ID).unwrap(),
            OpenAiApiKey::new(API_KEY).unwrap(),
            local_core(),
            &headers(),
            "",
            SurfaceLabel::Core,
        )
        .unwrap_err(),
        Refusal::InvalidHealthFile
    );
    assert_eq!(
        plan_openai_tunnel(
            LocatedBinary::new(BINARY_PATH).unwrap(),
            TunnelId::parse(CORE_ID).unwrap(),
            OpenAiApiKey::new(API_KEY).unwrap(),
            local_core(),
            &[("bad name".to_owned(), "value".to_owned())],
            HEALTH_FILE,
            SurfaceLabel::Core,
        )
        .unwrap_err(),
        Refusal::InvalidDiscoveryHeader
    );
    assert_eq!(
        plan_openai_tunnel(
            LocatedBinary::new(BINARY_PATH).unwrap(),
            TunnelId::parse(CORE_ID).unwrap(),
            OpenAiApiKey::new(API_KEY).unwrap(),
            local_core(),
            &[("x-probe".to_owned(), "bad\r\nvalue".to_owned())],
            HEALTH_FILE,
            SurfaceLabel::Core,
        )
        .unwrap_err(),
        Refusal::InvalidDiscoveryHeader
    );
}

#[test]
fn loopback_target_and_public_url_validation() {
    for (url, origin, host_header) in [
        (
            "http://127.0.0.1:43827/mcp/core/token",
            "http://127.0.0.1:43827",
            "127.0.0.1:43827",
        ),
        (
            "http://localhost:43827/mcp/desktop/token",
            "http://localhost:43827",
            "localhost:43827",
        ),
        (
            "http://[::1]:43827/mcp/core/token",
            "http://[::1]:43827",
            "[::1]:43827",
        ),
    ] {
        let target = LoopbackTarget::parse(url).unwrap();
        assert_eq!(target.origin(), origin);
        assert_eq!(target.host_header(), host_header);
        assert_eq!(target.port(), 43827);
        assert_eq!(target.url(), url);
        let debug = format!("{target:?}");
        assert!(!debug.contains("token"), "{debug}");
    }
    for bad in [
        "https://127.0.0.1:43827/mcp/core/token",
        "http://example.test:43827/mcp/core/token",
        "http://127.0.0.1:43827",
        "http://127.0.0.1:0/mcp/core/token",
        "http://127.0.0.1:043827/mcp/core/token",
        "http://127.0.0.1:43827/mcp/core/token?x=1",
        "http://127.0.0.1:43827/mcp/core/token#frag",
        "http://user@127.0.0.1:43827/mcp/core/token",
        "http://127.0.0.1:43827/mcp/../token",
        "http://127.0.0.1:43827/mcp//token",
        "http://127.0.0.1:43827/",
        "http://127.0.0.1:43827/mcp/core/token ",
    ] {
        assert!(LoopbackTarget::parse(bad).is_err(), "{bad}");
    }
    let plan =
        plan_cloudflared_tunnel(LocatedBinary::new(CLOUDFLARED_PATH).unwrap(), &local_core());
    let public = plan
        .public_url_from_line("https://fixture.trycloudflare.com")
        .unwrap();
    assert_eq!(public.origin(), "https://fixture.trycloudflare.com");
    assert_eq!(public.path(), local_core().path());
    assert_eq!(
        public.as_str(),
        format!("https://fixture.trycloudflare.com{}", local_core().path())
    );
    assert!(!format!("{public:?}").contains(&token('A')));
    let sibling = sibling_public_url(Some(&public), &local_desktop()).unwrap();
    assert_eq!(sibling.origin(), "https://fixture.trycloudflare.com");
    assert_eq!(sibling.path(), local_desktop().path());
    assert_eq!(sibling_public_url(None, &local_desktop()), None);
}

const REAL_OUTAGE_LINES: [&str; 6] = [
    "poll failed; backing off",
    "Post \"https://api.openai.com/v1/tunnels/poll\": dial tcp: lookup api.openai.com: no such host",
    "read tcp 192.168.0.24:51544->104.18.32.115:443: wsarecv: An established connection was aborted by the software in your host machine",
    "dial tcp 104.18.32.115:443: i/o timeout",
    "connection refused",
    "network is unreachable",
];

#[test]
fn openai_line_classification() {
    for line in REAL_OUTAGE_LINES {
        assert!(is_unreachable_error(line), "{line}");
    }
    for line in [
        "WARN config reload skipped",
        "ERROR unauthorized: invalid api key",
        "tunnel not found",
    ] {
        assert!(!is_unreachable_error(line), "{line}");
    }
    assert_eq!(
        describe_network_error("lookup api.openai.com: no such host"),
        "no internet connection"
    );
    assert_eq!(
        describe_network_error("wsarecv: An established connection was aborted"),
        "the connection dropped"
    );
    assert_eq!(
        describe_network_error("dial tcp: connection refused"),
        "the connection was refused"
    );
    assert_eq!(
        describe_network_error("dial tcp: i/o timeout"),
        "the connection timed out"
    );
    assert_eq!(
        describe_network_error("network is unreachable"),
        "the network is unreachable"
    );
    assert_eq!(
        describe_network_error("something odd happened"),
        "a network error"
    );
    for line in REAL_OUTAGE_LINES {
        let said = describe_network_error(line);
        assert!(!said.chars().any(|c| c.is_ascii_digit()), "{said}");
        assert!(said.len() < 40, "{said}");
    }
    for line in [
        "401 Unauthorized",
        "ERROR unauthorized: invalid api key",
        "invalid_request_error",
        "403 forbidden",
        "invalid_api_key",
    ] {
        assert_eq!(
            classify_openai_line(line),
            OpenAiLineEvent::AuthFailure,
            "{line}"
        );
    }
    assert_eq!(
        classify_openai_line("tunnel not found"),
        OpenAiLineEvent::Ignored
    );
    assert_eq!(
        classify_openai_line("WARN config reload skipped"),
        OpenAiLineEvent::Warning {
            text: "WARN config reload skipped".to_owned()
        }
    );
    assert_eq!(
        classify_openai_line("ERROR something broke"),
        OpenAiLineEvent::Warning {
            text: "ERROR something broke".to_owned()
        }
    );
    assert_eq!(
        classify_openai_line(
            r#"{"level":"WARN","msg":"harpoon host auto-registration failed","inclusion_reason":"loopback"}"#
        ),
        OpenAiLineEvent::Ignored
    );
    assert_eq!(
        classify_openai_line(
            r#"{"level":"ERROR","msg":"poll failed","error":"dial tcp: i/o timeout"}"#
        ),
        OpenAiLineEvent::Unreachable {
            reason: "the connection timed out"
        }
    );
    assert_eq!(
        classify_openai_line(r#"{"level":"WARN","msg":"config reload skipped"}"#),
        OpenAiLineEvent::Warning {
            text: "WARN config reload skipped".to_owned()
        }
    );
    assert_eq!(
        classify_openai_line(r#"{"level":"INFO","msg":"connected"}"#),
        OpenAiLineEvent::Ignored
    );
    assert_eq!(
        classify_openai_line(r#"{"level":"ERROR","msg":"unauthorized"}"#),
        OpenAiLineEvent::AuthFailure
    );
    let long = format!("ERROR {}", "x".repeat(500));
    let OpenAiLineEvent::Warning { text } = classify_openai_line(&long) else {
        panic!("expected warning");
    };
    assert_eq!(text.chars().count(), 400);
}

const METRICS: &str = r#"# HELP commands_poll_cycles_total Total number of poll cycles initiated by the poller.
# TYPE commands_poll_cycles_total counter
commands_poll_cycles_total{otel_scope_name="controlplane",otel_scope_schema_url="",otel_scope_version=""} 35
# HELP commands_poll_errors_total Total number of control-plane poll errors encountered.
# TYPE commands_poll_errors_total counter
commands_poll_errors_total{error_kind="other",otel_scope_name="controlplane"} 9
commands_poll_errors_total{error_kind="host_unreachable",otel_scope_name="controlplane"} 4
# HELP commands_poll_last_successful_timestamp_seconds Unix timestamp in seconds of the last successful poll.
# TYPE commands_poll_last_successful_timestamp_seconds gauge
commands_poll_last_successful_timestamp_seconds{otel_scope_name="controlplane"} 1.786783114e+09
commands_poll_latency_seconds_count{error="false",otel_scope_name="controlplane"} 25
"#;

#[test]
fn openai_metrics_and_client_status() {
    assert_eq!(
        read_metric(METRICS, "commands_poll_errors_total"),
        Some(13.0)
    );
    assert_eq!(
        read_metric(METRICS, "commands_poll_cycles_total"),
        Some(35.0)
    );
    assert_eq!(read_metric(METRICS, "commands_poll_cycles"), None);
    assert_eq!(read_metric(METRICS, "commands_poll_latency_seconds"), None);
    let health = parse_poll_health(METRICS);
    assert_eq!(health.last_success_ms, Some(1_786_783_114_000));
    assert_eq!(health.errors, Some(13));
    assert_eq!(health.polls, Some(35));
    let never = parse_poll_health(
        "commands_poll_last_successful_timestamp_seconds{a=\"b\"} 0\ncommands_poll_cycles_total{a=\"b\"} 3\n",
    );
    assert_eq!(never.last_success_ms, None);
    assert_eq!(never.polls, Some(3));
    assert_eq!(never.errors, None);
    assert_eq!(
        parse_poll_health("# nothing here\n"),
        PollHealth {
            last_success_ms: None,
            polls: None,
            errors: None
        }
    );

    let status = parse_client_status(
        r#"{
          "version":"0.0.11",
          "uptime_seconds":833,
          "channels":[
            {"name":"harpoon","enabled":false,"probe_status":"skipped"},
            {"name":"main","enabled":true,"probe_status":"ok"}
          ],
          "tunnel_metadata_error":"dial tcp: lookup api.openai.com: no such host"
        }"#,
    )
    .unwrap();
    assert_eq!(status.probe.as_deref(), Some("ok"));
    assert_eq!(status.version.as_deref(), Some("0.0.11"));
    assert_eq!(status.uptime_seconds, Some(833));
    assert!(
        status
            .metadata_error
            .as_deref()
            .unwrap()
            .contains("no such host")
    );
    assert_eq!(parse_client_status("{}").unwrap(), ClientStatus::default());
    assert_eq!(
        parse_client_status("null").unwrap(),
        ClientStatus::default()
    );
    assert_eq!(parse_client_status("not json"), None);
    let direct = parse_client_status(
        r#"{"control_plane_route":{"target":"api.openai.com:443","route_mode":"direct","proxy_source":"none"}}"#,
    )
    .unwrap();
    assert_eq!(direct.route.as_deref(), Some("api.openai.com:443 · direct"));
    let proxy = parse_client_status(
        r#"{"control_plane_route":{"target":"api.openai.com:443","route_mode":"proxy","proxy_source":"HTTPS_PROXY"}}"#,
    )
    .unwrap();
    assert_eq!(
        proxy.route.as_deref(),
        Some("api.openai.com:443 · via HTTPS_PROXY")
    );
    let no_target =
        parse_client_status(r#"{"control_plane_route":{"route_mode":"direct"}}"#).unwrap();
    assert_eq!(no_target.route, None);
}

#[test]
fn openai_outage_confirmation_and_recovery() {
    let t = 1_000_000_000_000_i64;
    let run = UnreachableRun {
        since: t,
        handshake_before: Some(t - 19_000),
    };
    assert!(!outage_confirmed(run, t));
    assert!(!outage_confirmed(run, t + 6_000));
    assert!(outage_confirmed(run, t + 35_000));
    assert!(outage_confirmed(run, t + 120_000));
    assert!(outage_recovered(run, Some(t + 6_000)));
    assert!(!outage_recovered(run, Some(t - 19_000)));
    assert!(!outage_recovered(run, None));
    assert!(outage_recovered(
        UnreachableRun {
            since: t,
            handshake_before: None
        },
        Some(t - 60_000)
    ));
    assert!(!outage_confirmed(NO_OUTAGE, t + 10 * 60_000));
    assert!(!outage_recovered(NO_OUTAGE, Some(t)));
}

#[test]
fn openai_health_requires_fresh_poll_and_handles_outage() {
    let t = 1_000_000_000_000_i64;
    let client = ClientStatus {
        version: Some("0.0.11".to_owned()),
        probe: Some("ok".to_owned()),
        metadata_error: None,
        uptime_seconds: Some(833),
        route: Some("api.openai.com:443 · direct".to_owned()),
    };
    let mut health = OpenAiHealth::new(t);
    let fresh = poll(Some(t + 5_000), Some(0));
    let OpenAiObservation::Report(report) =
        health.observe(t + 10_000, true, Some(&fresh), Some(&client))
    else {
        panic!("expected report");
    };
    assert_eq!(report.state, OpenAiState::Connected);
    assert!(report.changed);
    assert_eq!(report.handshake_at, Some(t + 5_000));
    assert!(
        report
            .detail
            .contains("Last verified handshake with OpenAI 5s ago")
    );
    assert_eq!(report.health.client_version.as_deref(), Some("0.0.11"));
    assert_eq!(report.health.probe.as_deref(), Some("ok"));
    assert_eq!(report.health.uptime_seconds, Some(833));
    assert_eq!(
        report.health.route.as_deref(),
        Some("api.openai.com:443 · direct")
    );
    assert_eq!(health.last_handshake(), Some(t + 5_000));
    assert_eq!(health.shown(), Some(OpenAiShown::Connected));
    let OpenAiObservation::Report(report) =
        health.observe(t + 11_000, true, Some(&fresh), Some(&client))
    else {
        panic!("expected report");
    };
    assert_eq!(report.state, OpenAiState::Connected);
    assert!(!report.changed);

    let stale = poll(Some(t - 100_000), Some(0));
    let OpenAiObservation::Report(report) = health.observe(t + 10_000, true, Some(&stale), None)
    else {
        panic!("expected report");
    };
    assert_eq!(report.state, OpenAiState::Offline);
    assert!(report.changed);
    assert!(report.detail.contains("This PC cannot reach OpenAI"));
    assert!(report.detail.contains("Last verified handshake"));
    let OpenAiObservation::Report(report) = health.observe(t + 11_000, true, Some(&stale), None)
    else {
        panic!("expected report");
    };
    assert_eq!(report.state, OpenAiState::Offline);
    assert!(!report.changed);
    let recovered = poll(Some(t + 9_000), Some(0));
    let OpenAiObservation::Report(report) =
        health.observe(t + 12_000, true, Some(&recovered), None)
    else {
        panic!("expected report");
    };
    assert_eq!(report.state, OpenAiState::Connected);
    assert!(report.changed);
    let OpenAiObservation::Restart { detail } =
        health.observe(t + 13_000, false, Some(&recovered), None)
    else {
        panic!("expected restart");
    };
    assert_eq!(detail, "The tunnel stopped responding.");

    let mut grace = OpenAiHealth::new(t);
    let never = poll(None, Some(0));
    let OpenAiObservation::Report(report) = grace.observe(t + 10_000, true, Some(&never), None)
    else {
        panic!("expected report");
    };
    assert_eq!(report.state, OpenAiState::Connected);
    assert_eq!(report.handshake_at, None);
    assert_eq!(report.detail, "Connected. Pick the tunnel in ChatGPT.");
    let OpenAiObservation::Report(report) = grace.observe(t + 96_000, true, Some(&never), None)
    else {
        panic!("expected report");
    };
    assert_eq!(report.state, OpenAiState::Offline);
    assert!(report.detail.contains("it stopped answering"));

    let mut run = OpenAiHealth::new(t);
    let baseline = poll(Some(t - 19_000), Some(0));
    let OpenAiObservation::Report(report) = run.observe(t, true, Some(&baseline), None) else {
        panic!("expected report");
    };
    assert_eq!(report.state, OpenAiState::Connected);
    assert_eq!(
        run.note_line(
            &OpenAiLineEvent::Unreachable {
                reason: "no internet connection"
            },
            t + 1_000
        ),
        None
    );
    let OpenAiObservation::Report(report) = run.observe(t + 7_000, true, Some(&baseline), None)
    else {
        panic!("expected report");
    };
    assert_eq!(report.state, OpenAiState::Connected);
    let OpenAiObservation::Report(report) = run.observe(t + 36_000, true, Some(&baseline), None)
    else {
        panic!("expected report");
    };
    assert_eq!(report.state, OpenAiState::Offline);
    assert!(report.detail.contains("no internet connection"));
    let recovered = poll(Some(t + 35_000), Some(0));
    let OpenAiObservation::Report(report) = run.observe(t + 37_000, true, Some(&recovered), None)
    else {
        panic!("expected report");
    };
    assert_eq!(report.state, OpenAiState::Connected);

    let auth = run
        .note_line(&OpenAiLineEvent::AuthFailure, t + 40_000)
        .unwrap();
    assert_eq!(auth.state, OpenAiState::AuthFailed);
    assert_eq!(
        auth.detail,
        "The tunnel rejected the API key or tunnel ID. Check both in Connection settings."
    );

    let mut no_metrics = OpenAiHealth::new(t);
    let OpenAiObservation::Report(report) = no_metrics.observe(t + 10_000, true, None, None) else {
        panic!("expected report");
    };
    assert_eq!(report.state, OpenAiState::Connected);
    let mut recent = OpenAiHealth::new(t);
    recent.note_line(
        &OpenAiLineEvent::Unreachable {
            reason: "the connection dropped",
        },
        t,
    );
    let OpenAiObservation::Report(report) = recent.observe(t + 10_000, true, None, None) else {
        panic!("expected report");
    };
    assert_eq!(report.state, OpenAiState::Offline);
    let OpenAiObservation::Report(report) = recent.observe(t + 40_000, true, None, None) else {
        panic!("expected report");
    };
    assert_eq!(report.state, OpenAiState::Connected);
}

#[test]
fn openai_backoff_and_ago() {
    assert_eq!(backoff_ms(0), 0);
    assert_eq!(backoff_ms(1), 2_000);
    assert_eq!(backoff_ms(2), 4_000);
    assert_eq!(backoff_ms(3), 8_000);
    assert_eq!(backoff_ms(6), 60_000);
    assert_eq!(backoff_ms(10), 60_000);
    let now = 1_000_000_000_000_i64;
    assert_eq!(ago(None, now), "never");
    assert_eq!(ago(Some(now - 1_000), now), "just now");
    assert_eq!(ago(Some(now - 12_000), now), "12s ago");
    assert_eq!(ago(Some(now - 5 * 60_000), now), "5m ago");
    assert_eq!(ago(Some(now - 3 * 3_600_000), now), "3h ago");
    assert_eq!(ago(Some(now + 60_000), now), "just now");
}

#[test]
fn cloudflared_plan_and_public_url() {
    assert_eq!(CLOUDFLARED_STARTUP_TIMEOUT_MS, 45_000);
    let plan =
        plan_cloudflared_tunnel(LocatedBinary::new(CLOUDFLARED_PATH).unwrap(), &local_core());
    assert_eq!(plan.program(), CLOUDFLARED_PATH);
    assert_eq!(
        plan.args(),
        vec![
            "tunnel",
            "--no-autoupdate",
            "--url",
            "http://127.0.0.1:43827",
            "--http-host-header",
            "127.0.0.1:43827",
        ]
    );
    let public = plan
        .public_url_from_line("INF |  https://fixture-quick.trycloudflare.com  |")
        .unwrap();
    assert_eq!(public.origin(), "https://fixture-quick.trycloudflare.com");
    assert_eq!(public.path(), local_core().path());
    assert_eq!(
        public.as_str(),
        format!(
            "https://fixture-quick.trycloudflare.com{}",
            local_core().path()
        )
    );
    let upper = plan
        .public_url_from_line("https://FIXTURE-QUICK.trycloudflare.com")
        .unwrap();
    assert_eq!(upper.origin(), "https://FIXTURE-QUICK.trycloudflare.com");
    assert_eq!(plan.public_url_from_line("no url here"), None);
    let debug = format!("{plan:?}");
    assert!(!debug.contains(CLOUDFLARED_PATH));
    assert!(!debug.contains(&token('A')));
    assert!(!format!("{public:?}").contains(&token('A')));
}

#[test]
fn connection_planner_openai_separate_core_and_desktop() {
    let settings = settings(TunnelKind::OpenAi, CORE_ID, DESKTOP_ID, "", false);
    let local = local_endpoint();
    let binaries = binaries();
    let headers = headers();
    let inputs = ConnectionInputs {
        platform: Platform::Windows,
        settings: &settings,
        route_credentials: RouteCredentialState::ExistingPair,
        desktop: DesktopRights::available(),
        binaries: &binaries,
        api_key: Some(API_KEY),
        local: &local,
        discovery_headers: &headers,
        health_url_file: HEALTH_FILE,
    };
    let plan = plan_connection(&inputs).unwrap();
    assert_eq!(
        plan.local_server,
        LocalServerPlan {
            start_existing_loopback: true,
            bind_new_listener: false
        }
    );
    let CorePlan::OpenAi(core) = &plan.core else {
        panic!("expected OpenAI core plan");
    };
    assert_eq!(core.label(), SurfaceLabel::Core);
    assert_eq!(core.args()[2], CORE_ID);
    assert_eq!(
        core.env()[1].1,
        format!("url={},channel=main", local.core.url())
    );
    let DesktopPlan::OpenAiSeparate(desktop) = &plan.desktop else {
        panic!("expected separate desktop plan");
    };
    assert_eq!(desktop.label(), SurfaceLabel::Desktop);
    assert_eq!(desktop.args()[2], DESKTOP_ID);
    assert_eq!(
        desktop.env()[1].1,
        format!("url={},channel=main", local.desktop.url())
    );
    assert_ne!(core.args()[2], desktop.args()[2]);
    assert_eq!(
        plan.surfaces,
        SurfaceProjection {
            desktop_on_core: false,
            core_listed: true,
            desktop_listed: true,
            desktop_tools_on_core: false
        }
    );
    let debug = format!("{plan:?}");
    for secret in [
        API_KEY,
        CORE_ID,
        DESKTOP_ID,
        BINARY_PATH,
        PROBE_TOKEN,
        HEALTH_FILE,
        &token('A'),
        &token('B'),
    ] {
        assert!(!debug.contains(secret), "{debug}");
    }
}

#[test]
fn connection_planner_openai_desktop_failures_are_contained() {
    let local = local_endpoint();
    let binaries = binaries();
    let headers = headers();
    let cases: [(&str, DesktopPlan, bool); 4] = [
        (
            "",
            DesktopPlan::NotPublished(DesktopNotPublished::MissingDesktopTunnelId),
            true,
        ),
        (
            "not-a-tunnel",
            DesktopPlan::Failed(DesktopFailure::InvalidDesktopTunnelId),
            true,
        ),
        (
            CORE_ID,
            DesktopPlan::Failed(DesktopFailure::SharedTunnelId),
            true,
        ),
        (DESKTOP_ID, DesktopPlan::NotRequested, false),
    ];
    for (desktop_id, expected, available) in cases {
        let settings = settings(TunnelKind::OpenAi, CORE_ID, desktop_id, "", false);
        let inputs = ConnectionInputs {
            platform: Platform::Windows,
            settings: &settings,
            route_credentials: RouteCredentialState::ExistingPair,
            desktop: if available {
                DesktopRights::available()
            } else {
                DesktopRights::none()
            },
            binaries: &binaries,
            api_key: Some(API_KEY),
            local: &local,
            discovery_headers: &headers,
            health_url_file: HEALTH_FILE,
        };
        let plan = plan_connection(&inputs).unwrap();
        assert!(matches!(plan.core, CorePlan::OpenAi(_)));
        assert_eq!(format!("{:?}", plan.desktop), format!("{expected:?}"));
    }
}

#[test]
fn connection_planner_linux_desktop_on_core() {
    let local = local_endpoint();
    let binaries = binaries();
    let headers = headers();
    let openai_settings = settings(TunnelKind::OpenAi, CORE_ID, DESKTOP_ID, "", true);
    let inputs = ConnectionInputs {
        platform: Platform::Linux,
        settings: &openai_settings,
        route_credentials: RouteCredentialState::ExistingPair,
        desktop: DesktopRights::available(),
        binaries: &binaries,
        api_key: Some(API_KEY),
        local: &local,
        discovery_headers: &headers,
        health_url_file: HEALTH_FILE,
    };
    let plan = plan_connection(&inputs).unwrap();
    assert!(matches!(plan.core, CorePlan::OpenAi(_)));
    assert!(matches!(plan.desktop, DesktopPlan::SharedOnCore));
    assert_eq!(
        plan.surfaces,
        SurfaceProjection {
            desktop_on_core: true,
            core_listed: true,
            desktop_listed: false,
            desktop_tools_on_core: true
        }
    );

    let windows = ConnectionInputs {
        platform: Platform::Windows,
        ..inputs
    };
    let plan = plan_connection(&windows).unwrap();
    assert!(matches!(plan.desktop, DesktopPlan::OpenAiSeparate(_)));
    assert!(plan.surfaces.desktop_listed);
    assert!(!plan.surfaces.desktop_on_core);

    let cloudflared = settings(TunnelKind::Cloudflared, CORE_ID, DESKTOP_ID, "", true);
    let inputs = ConnectionInputs {
        platform: Platform::Linux,
        settings: &cloudflared,
        ..inputs
    };
    let plan = plan_connection(&inputs).unwrap();
    assert!(matches!(plan.desktop, DesktopPlan::WholeOriginSibling));
    assert!(!plan.surfaces.desktop_on_core);

    let unavailable = ConnectionInputs {
        desktop: DesktopRights::none(),
        ..inputs
    };
    let plan = plan_connection(&unavailable).unwrap();
    assert!(matches!(plan.desktop, DesktopPlan::NotRequested));
    assert!(!plan.surfaces.desktop_tools_on_core);
    assert!(!plan.surfaces.desktop_listed);
}

#[test]
fn connection_planner_refuses_missing_rights() {
    let local = local_endpoint();
    let binaries = binaries();
    let headers = headers();
    let openai = settings(TunnelKind::OpenAi, CORE_ID, DESKTOP_ID, "", false);
    let base = ConnectionInputs {
        platform: Platform::Windows,
        settings: &openai,
        route_credentials: RouteCredentialState::ExistingPair,
        desktop: DesktopRights::available(),
        binaries: &binaries,
        api_key: Some(API_KEY),
        local: &local,
        discovery_headers: &headers,
        health_url_file: HEALTH_FILE,
    };
    for state in [
        RouteCredentialState::Missing,
        RouteCredentialState::Unavailable,
        RouteCredentialState::Invalid,
    ] {
        let inputs = ConnectionInputs {
            route_credentials: state,
            ..base
        };
        assert_eq!(
            plan_connection(&inputs).unwrap_err(),
            Refusal::RouteCredentialsNotReady(state)
        );
    }
    let no_key = ConnectionInputs {
        api_key: None,
        ..base
    };
    assert_eq!(
        plan_connection(&no_key).unwrap_err(),
        Refusal::MissingApiKey
    );
    let empty_key = ConnectionInputs {
        api_key: Some(""),
        ..base
    };
    assert_eq!(
        plan_connection(&empty_key).unwrap_err(),
        Refusal::MissingApiKey
    );
    let bad_id = settings(TunnelKind::OpenAi, "tunnel_bad", DESKTOP_ID, "", false);
    let inputs = ConnectionInputs {
        settings: &bad_id,
        ..base
    };
    assert_eq!(
        plan_connection(&inputs).unwrap_err(),
        Refusal::InvalidCoreTunnelId
    );
    let no_binary = AvailableBinaries::default();
    let inputs = ConnectionInputs {
        binaries: &no_binary,
        ..base
    };
    assert_eq!(
        plan_connection(&inputs).unwrap_err(),
        Refusal::MissingTunnelClient
    );
    let cloudflared = settings(TunnelKind::Cloudflared, "", "", "", false);
    let inputs = ConnectionInputs {
        settings: &cloudflared,
        binaries: &no_binary,
        ..base
    };
    assert_eq!(
        plan_connection(&inputs).unwrap_err(),
        Refusal::MissingCloudflared
    );
    let bad_headers = vec![("bad name".to_owned(), "value".to_owned())];
    let inputs = ConnectionInputs {
        discovery_headers: &bad_headers,
        ..base
    };
    assert_eq!(
        plan_connection(&inputs).unwrap_err(),
        Refusal::InvalidDiscoveryHeader
    );
    let inputs = ConnectionInputs {
        health_url_file: "",
        ..base
    };
    assert_eq!(
        plan_connection(&inputs).unwrap_err(),
        Refusal::InvalidHealthFile
    );
    let manual = settings(TunnelKind::Manual, "", "", "", false);
    let inputs = ConnectionInputs {
        settings: &manual,
        binaries: &no_binary,
        api_key: None,
        ..base
    };
    assert!(plan_connection(&inputs).is_ok());
}

#[test]
fn connection_planner_cloudflared_and_manual() {
    let local = local_endpoint();
    let binaries = binaries();
    let headers = headers();
    let cloudflared = settings(TunnelKind::Cloudflared, CORE_ID, DESKTOP_ID, "", false);
    let inputs = ConnectionInputs {
        platform: Platform::Windows,
        settings: &cloudflared,
        route_credentials: RouteCredentialState::ExistingPair,
        desktop: DesktopRights::available(),
        binaries: &binaries,
        api_key: None,
        local: &local,
        discovery_headers: &headers,
        health_url_file: HEALTH_FILE,
    };
    let plan = plan_connection(&inputs).unwrap();
    let CorePlan::Cloudflared(core) = &plan.core else {
        panic!("expected cloudflared core plan");
    };
    assert_eq!(core.args()[3], "http://127.0.0.1:43827");
    assert!(matches!(plan.desktop, DesktopPlan::WholeOriginSibling));
    let public = core
        .public_url_from_line("https://fixture-quick.trycloudflare.com")
        .unwrap();
    let sibling = sibling_public_url(Some(&public), &local.desktop).unwrap();
    assert_eq!(sibling.origin(), public.origin());
    assert_eq!(sibling.path(), local.desktop.path());
    assert!(!plan.surfaces.desktop_on_core);

    let manual = settings(TunnelKind::Manual, CORE_ID, DESKTOP_ID, "", false);
    let inputs = ConnectionInputs {
        settings: &manual,
        ..inputs
    };
    let plan = plan_connection(&inputs).unwrap();
    let CorePlan::Manual(core) = &plan.core else {
        panic!("expected manual core plan");
    };
    assert_eq!(core.local_url().url(), local.core.url());
    assert_eq!(core.public_url(), None);
    assert_eq!(
        core.detail(),
        "Local server running. Expose it with your own tunnel and use the URL below."
    );
    assert!(matches!(plan.desktop, DesktopPlan::WholeOriginSibling));
    assert_eq!(sibling_public_url(None, &local.desktop), None);
    assert!(!format!("{core:?}").contains(&token('A')));
}

#[test]
fn settings_change_decision() {
    let cloudflared = settings(TunnelKind::Cloudflared, "", "", "", false);
    let manual = settings(TunnelKind::Manual, "", "", "", false);
    let openai = settings(TunnelKind::OpenAi, CORE_ID, DESKTOP_ID, "", false);
    let base = SettingsChangeInputs {
        connected: true,
        pending_shared_desktop_reconnect: false,
        active_core_transport: Some(core_transport(&cloudflared)),
        active_desktop_requested: false,
        active_desktop_on_core: false,
        active_desktop_tunnel_id: None,
        desired: &manual,
        desired_desktop_requested: false,
        desired_desktop_available: false,
        platform: Platform::Windows,
    };
    assert_eq!(plan_settings_change(&base), SettingsChange::ReconnectCore);
    let hidden_id = settings(TunnelKind::Cloudflared, CORE_ID, DESKTOP_ID, "", false);
    let inputs = SettingsChangeInputs {
        desired: &hidden_id,
        ..base
    };
    assert_eq!(plan_settings_change(&inputs), SettingsChange::NoOp);
    let manual_a = settings(TunnelKind::Manual, "", "", "a", false);
    let manual_b = settings(TunnelKind::Manual, "", "", "b", false);
    let inputs = SettingsChangeInputs {
        active_core_transport: Some(core_transport(&manual_a)),
        desired: &manual_b,
        ..base
    };
    assert_eq!(plan_settings_change(&inputs), SettingsChange::NoOp);
    let openai_other = settings(TunnelKind::OpenAi, DESKTOP_ID, DESKTOP_ID, "", false);
    let inputs = SettingsChangeInputs {
        active_core_transport: Some(core_transport(&openai)),
        desired: &openai_other,
        ..base
    };
    assert_eq!(plan_settings_change(&inputs), SettingsChange::ReconnectCore);
    let openai_binary = settings(TunnelKind::OpenAi, CORE_ID, DESKTOP_ID, "other", false);
    let inputs = SettingsChangeInputs {
        active_core_transport: Some(core_transport(&openai)),
        desired: &openai_binary,
        ..base
    };
    assert_eq!(plan_settings_change(&inputs), SettingsChange::ReconnectCore);
    let inputs = SettingsChangeInputs {
        active_core_transport: Some(core_transport(&openai)),
        desired: &openai,
        desired_desktop_requested: true,
        ..base
    };
    assert_eq!(
        plan_settings_change(&inputs),
        SettingsChange::ReconnectDesktopCapabilities
    );
    let inputs = SettingsChangeInputs {
        active_core_transport: Some(core_transport(&openai)),
        desired: &openai,
        desired_desktop_requested: true,
        active_desktop_requested: true,
        desired_desktop_available: true,
        active_desktop_tunnel_id: Some(DESKTOP_ID),
        ..base
    };
    assert_eq!(plan_settings_change(&inputs), SettingsChange::NoOp);
    let inputs = SettingsChangeInputs {
        active_desktop_tunnel_id: Some(CORE_ID),
        ..inputs
    };
    assert_eq!(
        plan_settings_change(&inputs),
        SettingsChange::HotSwapDesktop
    );
    let inputs = SettingsChangeInputs {
        desired_desktop_available: false,
        ..inputs
    };
    assert_eq!(plan_settings_change(&inputs), SettingsChange::StopDesktop);
    let linux_on_core = settings(TunnelKind::OpenAi, CORE_ID, DESKTOP_ID, "", true);
    let on_core_inputs = SettingsChangeInputs {
        platform: Platform::Linux,
        active_core_transport: Some(core_transport(&openai)),
        desired: &linux_on_core,
        desired_desktop_requested: true,
        active_desktop_requested: true,
        active_desktop_on_core: true,
        desired_desktop_available: true,
        ..base
    };
    assert_eq!(plan_settings_change(&on_core_inputs), SettingsChange::NoOp);
    let linux_boundary = SettingsChangeInputs {
        platform: Platform::Linux,
        active_core_transport: Some(core_transport(&openai)),
        desired: &linux_on_core,
        desired_desktop_requested: true,
        active_desktop_requested: true,
        desired_desktop_available: true,
        ..base
    };
    assert_eq!(
        plan_settings_change(&linux_boundary),
        SettingsChange::ReconnectDesktopCapabilities
    );
    let disconnected = SettingsChangeInputs {
        connected: false,
        pending_shared_desktop_reconnect: true,
        desired: &openai,
        ..base
    };
    assert_eq!(plan_settings_change(&disconnected), SettingsChange::Connect);
    let disconnected_cloudflared = SettingsChangeInputs {
        desired: &cloudflared,
        ..disconnected
    };
    assert_eq!(
        plan_settings_change(&disconnected_cloudflared),
        SettingsChange::NoOp
    );
    let disconnected_plain = SettingsChangeInputs {
        pending_shared_desktop_reconnect: false,
        ..disconnected
    };
    assert_eq!(
        plan_settings_change(&disconnected_plain),
        SettingsChange::NoOp
    );
}

#[test]
fn surface_state_and_transport_normalization() {
    assert_eq!(
        surface_state_for_connection(ConnectionState::Connected),
        SurfaceState::Live
    );
    assert_eq!(
        surface_state_for_connection(ConnectionState::StartingServer),
        SurfaceState::Starting
    );
    assert_eq!(
        surface_state_for_connection(ConnectionState::ConnectingTunnel),
        SurfaceState::Starting
    );
    for state in [
        ConnectionState::Disconnected,
        ConnectionState::Offline,
        ConnectionState::AuthFailed,
        ConnectionState::TunnelUnavailable,
    ] {
        assert_eq!(surface_state_for_connection(state), SurfaceState::Error);
    }
    let openai = settings(TunnelKind::OpenAi, CORE_ID, DESKTOP_ID, "bin", false);
    assert_eq!(
        core_transport(&openai),
        CoreTransport {
            kind: TunnelKind::OpenAi,
            tunnel_id: CORE_ID,
            binary_path: "bin"
        }
    );
    let cloudflared = settings(TunnelKind::Cloudflared, CORE_ID, DESKTOP_ID, "bin", false);
    assert_eq!(
        core_transport(&cloudflared),
        CoreTransport {
            kind: TunnelKind::Cloudflared,
            tunnel_id: "",
            binary_path: "bin"
        }
    );
    let manual = settings(TunnelKind::Manual, CORE_ID, DESKTOP_ID, "bin", false);
    assert_eq!(
        core_transport(&manual),
        CoreTransport {
            kind: TunnelKind::Manual,
            tunnel_id: "",
            binary_path: ""
        }
    );
    assert!(same_core_transport(
        &core_transport(&cloudflared),
        &core_transport(&settings(
            TunnelKind::Cloudflared,
            DESKTOP_ID,
            "",
            "bin",
            true
        ))
    ));
    assert!(!same_core_transport(
        &core_transport(&openai),
        &core_transport(&settings(
            TunnelKind::OpenAi,
            DESKTOP_ID,
            DESKTOP_ID,
            "bin",
            false
        ))
    ));
    assert!(desktop_uses_core(
        Platform::Linux,
        &settings(TunnelKind::OpenAi, CORE_ID, DESKTOP_ID, "", true)
    ));
    assert!(!desktop_uses_core(
        Platform::Windows,
        &settings(TunnelKind::OpenAi, CORE_ID, DESKTOP_ID, "", true)
    ));
    assert!(!desktop_uses_core(
        Platform::Linux,
        &settings(TunnelKind::Cloudflared, CORE_ID, DESKTOP_ID, "", true)
    ));
}
