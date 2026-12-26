use std::time::{Duration, Instant};

use comgu_provider_mocks::{
    DUMMY_OPENAI_API_KEY, DUMMY_TUNNEL_ID, OpenAiControlMock, http, now_ms,
};
use comgu_tunnel::*;

const LOCAL_URL: &str = "http://127.0.0.1:43827/mcp/core/secret-route-token";
const PROBE_TOKEN: &str = "probe-secret-token";

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("comgu-mock-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn plan(health_file: &str) -> OpenAiLaunchPlan {
    let local = LoopbackTarget::parse(LOCAL_URL).unwrap();
    let headers = [(OPENAI_DISCOVERY_HEADER.to_owned(), PROBE_TOKEN.to_owned())];
    plan_openai_tunnel(
        LocatedBinary::new(env!("CARGO_BIN_EXE_mock-tunnel-client")).unwrap(),
        TunnelId::parse(DUMMY_TUNNEL_ID).unwrap(),
        OpenAiApiKey::new(DUMMY_OPENAI_API_KEY).unwrap(),
        local,
        &headers,
        health_file,
        SurfaceLabel::Core,
    )
    .unwrap()
}

fn spawn(plan: &OpenAiLaunchPlan, control: &OpenAiControlMock) -> OpenAiProcess {
    OpenAiProcess::spawn_with_env(
        plan,
        &[("COMGU_MOCK_CONTROL_URL".to_owned(), control.base_url())],
    )
    .unwrap()
}

fn wait_for_health(path: &str) -> OpenAiHealthClient {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(client) = OpenAiHealthClient::from_url_file(path) {
            if client.readyz() {
                return client;
            }
        }
        assert!(
            Instant::now() < deadline,
            "health server did not become ready"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for_poll(
    client: &OpenAiHealthClient,
    predicate: impl Fn(&PollHealth) -> bool,
) -> PollHealth {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(poll) = client.poll_health() {
            if predicate(&poll) {
                return poll;
            }
        }
        assert!(
            Instant::now() < deadline,
            "poll health did not satisfy predicate"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for_status(
    client: &OpenAiHealthClient,
    predicate: impl Fn(&ClientStatus) -> bool,
) -> ClientStatus {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = client.client_status() {
            if predicate(&status) {
                return status;
            }
        }
        assert!(
            Instant::now() < deadline,
            "client status did not satisfy predicate"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for_line(process: &OpenAiProcess, predicate: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(line) = process.next_line(Duration::from_millis(50)) {
            if predicate(&line) {
                return line;
            }
        }
        assert!(
            Instant::now() < deadline,
            "expected log line did not arrive"
        );
    }
}

#[cfg(windows)]
#[test]
fn supervised_openai_helper_starts_without_a_visible_console() {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let probe = "COMGU_MOCK_PROBE_CONSOLE";
    // Real positive control: explicitly create a new console, independent
    // of redirected streams. A hosted Windows ConPTY may give it only a
    // hidden message HWND; classify that separately from a visible console.
    let with_console = Command::new(env!("CARGO_BIN_EXE_mock-tunnel-client"))
        .creation_flags(0x10) // CREATE_NEW_CONSOLE
        .env(probe, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .status()
        .unwrap();
    assert!(
        matches!(with_console.code(), Some(17 | 23)),
        "CREATE_NEW_CONSOLE must have an associated window: {:?}",
        with_console.code()
    );
    eprintln!(
        "CREATE_NEW_CONSOLE control: {}",
        if with_console.code() == Some(23) {
            "visible console"
        } else {
            "associated non-visible console (headless/ConPTY)"
        }
    );
    let dir = temp_dir("openai-consoleless");
    let health = dir.join("health.url");
    let mut supervised = OpenAiProcess::spawn_with_env(
        &plan(health.to_str().unwrap()),
        &[(probe.into(), "1".into())],
    )
    .unwrap();
    let observed = supervised.wait().unwrap().code();
    assert!(
        matches!(observed, Some(0 | 17)),
        "CREATE_NO_WINDOW helper unexpectedly exposed a visible console or failed: {observed:?}"
    );
    eprintln!("supervised helper console observation: {observed:?}");

    assert!(!health.exists(), "the probe must not try to connect");
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn unexpected_clean_exit_has_positive_os_pipe_and_listener_evidence() {
    use std::sync::mpsc::RecvTimeoutError;
    let control = OpenAiControlMock::start_default().unwrap();
    let dir = temp_dir("openai-exit-evidence");
    let health_file = dir.join("health.url");
    let path = health_file.to_str().unwrap();
    let plan = plan(path);
    let mut process = spawn(&plan, &control);
    let client = wait_for_health(path);
    wait_for_poll(&client, |poll| poll.last_success_ms.is_some());
    assert!(
        !client.endpoint_closed(),
        "live health listener must not qualify"
    );
    let exit = http::request(&client.base_url(), "POST", "/__mock/exit", &[], None).unwrap();
    assert_eq!(exit.status, 200);
    assert!(process.wait().unwrap().success());
    let end = Instant::now() + Duration::from_secs(1);
    loop {
        match process.next_exit_line(end.saturating_duration_since(Instant::now())) {
            Ok(_) if Instant::now() < end => {}
            Err(RecvTimeoutError::Disconnected) => break,
            _ => panic!("both old output pipes did not finish within the exit evidence window"),
        }
    }
    assert!(
        process.output_closed_cleanly(),
        "old pipe closure was not affirmative"
    );
    assert!(
        client.endpoint_closed(),
        "old health socket did not report connection refused"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn openai_poll_health_reads_large_metrics_body() {
    // The real tunnel-client's /metrics body is dominated by per-route HTTP
    // histograms and runs past 128 KiB; a 64 KiB health cap rejected it as
    // TooLarge and hid every successful poll.
    let control = OpenAiControlMock::start_default().unwrap();
    control.set_metrics_padding_bytes(140 * 1024);
    let dir = temp_dir("openai-large-metrics");
    let health_file = dir.join("health.url");
    let path = health_file.to_str().unwrap();
    let plan = plan(path);
    let mut process = spawn(&plan, &control);
    let client = wait_for_health(path);
    let poll = wait_for_poll(&client, |poll| poll.last_success_ms.is_some());
    assert!(poll.last_success_ms.unwrap() > 0);
    assert!(poll.polls.unwrap() >= 1);
    let body = http::request(&client.base_url(), "GET", "/metrics", &[], None).unwrap();
    assert_eq!(body.status, 200);
    assert!(
        body.body.len() > 64 * 1024,
        "mock metrics body must exceed the old 64 KiB cap: {}",
        body.body.len()
    );
    let exit = http::request(&client.base_url(), "POST", "/__mock/exit", &[], None).unwrap();
    assert_eq!(exit.status, 200);
    assert!(process.wait().unwrap().success());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn openai_child_lifecycle_and_health_machine() {
    let control = OpenAiControlMock::start_default().unwrap();
    assert!(control.addr().ip().is_loopback());
    let dir = temp_dir("openai-lifecycle");
    let health_file = dir.join("health.url");
    let health_file_str = health_file.to_string_lossy().into_owned();
    let plan = plan(&health_file_str);
    let args = plan.args();
    assert!(!args.iter().any(|arg| arg.contains(DUMMY_OPENAI_API_KEY)));
    assert!(!args.iter().any(|arg| arg.contains("secret-route-token")));
    assert!(args.iter().any(|arg| arg.as_str() == DUMMY_TUNNEL_ID));
    let env = plan.env();
    assert!(
        env.iter()
            .any(|(key, value)| key == "CONTROL_PLANE_API_KEY" && value == DUMMY_OPENAI_API_KEY)
    );
    assert!(env.iter().any(|(key, value)| {
        key == "MCP_SERVER_URL"
            && value == "url=http://127.0.0.1:43827/mcp/core/secret-route-token,channel=main"
    }));
    assert!(env.iter().any(|(key, value)| {
        key == "MCP_DISCOVERY_EXTRA_HEADERS" && value == "x-local-tunnel-probe: probe-secret-token"
    }));
    let debug = format!("{plan:?}");
    for secret in [
        DUMMY_OPENAI_API_KEY,
        DUMMY_TUNNEL_ID,
        "secret-route-token",
        PROBE_TOKEN,
        &health_file_str,
    ] {
        assert!(!debug.contains(secret), "plan Debug leaked {secret}");
    }
    let mut process = spawn(&plan, &control);
    assert!(process.pid() > 0);
    let client = wait_for_health(&health_file_str);
    let mut saw_harpoon = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        while let Some(line) = process.next_line(Duration::from_millis(50)) {
            assert!(!line.contains(DUMMY_OPENAI_API_KEY));
            assert!(!line.contains("secret-route-token"));
            let event = classify_openai_line(&line);
            if line.contains("harpoon") {
                saw_harpoon = true;
                assert_eq!(event, OpenAiLineEvent::Ignored);
            }
        }
        if saw_harpoon && control.registered() && control.poll_cycles() > 0 {
            break;
        }
    }
    assert!(saw_harpoon);
    assert!(control.registered());
    let poll = wait_for_poll(&client, |poll| poll.last_success_ms.is_some());
    let first_last = poll.last_success_ms.unwrap();
    let status = client.client_status().unwrap();
    assert_eq!(status.version.as_deref(), Some("0.1.0-mock"));
    assert_eq!(status.probe.as_deref(), Some("ok"));
    assert_eq!(status.route.as_deref(), Some("api.openai.com:443 · direct"));
    assert!(status.uptime_seconds.is_some());
    let mut health = OpenAiHealth::new(first_last);
    let now = now_ms() + 1000;
    let first_handshake = match client.observe(&mut health, now) {
        OpenAiObservation::Report(report) => {
            assert_eq!(report.state, OpenAiState::Connected);
            assert!(report.changed);
            assert!(report.handshake_at.is_some_and(|ms| ms >= first_last));
            assert_eq!(report.health.probe.as_deref(), Some("ok"));
            assert_eq!(
                report.health.route.as_deref(),
                Some("api.openai.com:443 · direct")
            );
            report.handshake_at.unwrap()
        }
        other => panic!("unexpected observation: {other:?}"),
    };
    control.set_poll_ok(false);
    let line = wait_for_line(&process, |line| line.contains("poll failed"));
    let event = classify_openai_line(&line);
    assert_eq!(
        event,
        OpenAiLineEvent::Unreachable {
            reason: "the connection was refused"
        }
    );
    std::thread::sleep(Duration::from_millis(80));
    let settled = client.poll_health().unwrap();
    let last = settled.last_success_ms.unwrap();
    assert!(last >= first_handshake);
    let now = last + 1000;
    match client.observe(&mut health, now) {
        OpenAiObservation::Report(report) => {
            assert_eq!(report.state, OpenAiState::Connected);
            assert_eq!(report.handshake_at, Some(last));
        }
        other => panic!("unexpected observation: {other:?}"),
    }
    assert_eq!(health.note_line(&event, now + 2000), None);
    match client.observe(&mut health, now + 10_000) {
        OpenAiObservation::Report(report) => assert_eq!(report.state, OpenAiState::Connected),
        other => panic!("unexpected observation: {other:?}"),
    }
    match client.observe(&mut health, now + 2_000 + 36_000) {
        OpenAiObservation::Report(report) => {
            assert_eq!(report.state, OpenAiState::Offline);
            assert!(report.changed);
            assert!(report.detail.contains("the connection was refused"));
        }
        other => panic!("unexpected observation: {other:?}"),
    }
    control.set_poll_ok(true);
    let recovered = wait_for_poll(&client, |poll| {
        poll.last_success_ms.is_some_and(|ms| ms > last)
    });
    let new_last = recovered.last_success_ms.unwrap();
    let recovered_handshake = match client.observe(&mut health, new_last + 1000) {
        OpenAiObservation::Report(report) => {
            assert_eq!(report.state, OpenAiState::Connected);
            assert!(report.changed);
            assert!(report.handshake_at.is_some_and(|ms| ms >= new_last));
            report.handshake_at.unwrap()
        }
        other => panic!("unexpected observation: {other:?}"),
    };
    control
        .push_log_line(r#"{"level":"ERROR","msg":"invalid_api_key","error":"401 Unauthorized"}"#);
    let line = wait_for_line(&process, |line| line.contains("invalid_api_key"));
    let event = classify_openai_line(&line);
    assert_eq!(event, OpenAiLineEvent::AuthFailure);
    let report = health
        .note_line(&event, recovered_handshake + 2000)
        .unwrap();
    assert_eq!(report.state, OpenAiState::AuthFailed);
    assert!(report.changed);
    let unready = http::request(&client.base_url(), "POST", "/__mock/unready", &[], None).unwrap();
    assert_eq!(unready.status, 200);
    assert!(!client.readyz());
    match client.observe(&mut health, recovered_handshake + 3000) {
        OpenAiObservation::Restart { detail } => {
            assert_eq!(detail, "The tunnel stopped responding.");
        }
        other => panic!("unexpected observation: {other:?}"),
    }
    let exit = http::request(&client.base_url(), "POST", "/__mock/exit", &[], None).unwrap();
    assert_eq!(exit.status, 200);
    let status = process.wait().unwrap();
    assert_eq!(status.code(), Some(0));
    assert!(!client.readyz());
    let mut restarted = spawn(&plan, &control);
    assert_ne!(restarted.pid(), process.pid());
    let client2 = wait_for_health(&health_file_str);
    assert!(client2.readyz());
    let poll2 = wait_for_poll(&client2, |poll| poll.last_success_ms.is_some());
    assert!(poll2.last_success_ms.is_some());
    restarted.stop().unwrap();
    let status = restarted.wait().unwrap();
    assert!(!status.success());
    assert!(!client2.readyz());
    let health_text = std::fs::read_to_string(&health_file).unwrap();
    assert!(health_text.trim().starts_with("http://127.0.0.1:"));
    assert!(!health_text.contains(DUMMY_OPENAI_API_KEY));
    assert!(!health_text.contains(DUMMY_TUNNEL_ID));
    assert!(!health_text.contains("secret-route-token"));
    let entries: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["health.url".to_owned()]);
    assert!(
        !control
            .requests()
            .iter()
            .any(|line| line.contains(DUMMY_OPENAI_API_KEY))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn openai_status_and_metrics_reflect_control_plane() {
    let control = OpenAiControlMock::start_default().unwrap();
    control.set_probe_status("unreachable");
    control.set_metadata_error(Some("tunnel metadata 503"));
    control.set_route("api.openai.com:443", "proxy", "corp-proxy");
    control.push_log_line(
        r#"{"level":"WARN","msg":"metadata refresh slow","error":"control plane metadata took 2s"}"#,
    );
    let dir = temp_dir("openai-status");
    let health_file = dir.join("health.url");
    let health_file_str = health_file.to_string_lossy().into_owned();
    let plan = plan(&health_file_str);
    let mut process = spawn(&plan, &control);
    let client = wait_for_health(&health_file_str);
    let status = wait_for_status(&client, |status| {
        status.probe.as_deref() == Some("unreachable")
    });
    assert_eq!(
        status.metadata_error.as_deref(),
        Some("tunnel metadata 503")
    );
    assert_eq!(
        status.route.as_deref(),
        Some("api.openai.com:443 · via corp-proxy")
    );
    let poll = wait_for_poll(&client, |poll| poll.last_success_ms.is_some());
    assert!(poll.polls.is_some_and(|polls| polls >= 1));
    assert_eq!(poll.errors, Some(0));
    control.set_poll_ok(false);
    let poll = wait_for_poll(&client, |poll| {
        poll.errors.is_some_and(|errors| errors >= 1)
    });
    assert!(poll.errors.unwrap() >= 1);
    let line = wait_for_line(&process, |line| line.contains("metadata refresh slow"));
    assert_eq!(
        classify_openai_line(&line),
        OpenAiLineEvent::Warning {
            text: "WARN metadata refresh slow: control plane metadata took 2s".to_owned()
        }
    );
    process.stop().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn openai_register_auth_failure_exits_with_auth_line() {
    let control = OpenAiControlMock::start_default().unwrap();
    control.set_auth_ok(false);
    let dir = temp_dir("openai-auth");
    let health_file = dir.join("health.url");
    let health_file_str = health_file.to_string_lossy().into_owned();
    let plan = plan(&health_file_str);
    let mut process = spawn(&plan, &control);
    let line = wait_for_line(&process, |line| line.contains("invalid_api_key"));
    let event = classify_openai_line(&line);
    assert_eq!(event, OpenAiLineEvent::AuthFailure);
    let mut health = OpenAiHealth::new(now_ms());
    let report = health.note_line(&event, now_ms()).unwrap();
    assert_eq!(report.state, OpenAiState::AuthFailed);
    let status = process.wait().unwrap();
    assert_eq!(status.code(), Some(3));
    assert!(!control.registered());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn openai_spawn_missing_binary_and_endpoint_validation() {
    assert_eq!(
        OpenAiHealthClient::new("http://192.0.2.1:80").err(),
        Some(TransportError::InvalidEndpoint)
    );
    assert_eq!(
        OpenAiHealthClient::new("https://api.openai.com").err(),
        Some(TransportError::InvalidEndpoint)
    );
    assert!(OpenAiHealthClient::new("http://127.0.0.1:43829").is_ok());
    let dir = temp_dir("openai-missing");
    let health_file = dir.join("health.url");
    let health_file_str = health_file.to_string_lossy().into_owned();
    let local = LoopbackTarget::parse(LOCAL_URL).unwrap();
    let missing = plan_openai_tunnel(
        LocatedBinary::new("Z:\\definitely-missing\\tunnel-client.exe").unwrap(),
        TunnelId::parse(DUMMY_TUNNEL_ID).unwrap(),
        OpenAiApiKey::new(DUMMY_OPENAI_API_KEY).unwrap(),
        local,
        &[],
        &health_file_str,
        SurfaceLabel::Core,
    )
    .unwrap();
    assert!(OpenAiProcess::spawn(&missing).is_err());
    let _ = std::fs::remove_dir_all(&dir);
    let dir = temp_dir("openai-egress");
    let health_file = dir.join("health.url");
    let health_file_str = health_file.to_string_lossy().into_owned();
    let plan = plan(&health_file_str);
    let mut process = OpenAiProcess::spawn_with_env(
        &plan,
        &[(
            "COMGU_MOCK_CONTROL_URL".to_owned(),
            "http://192.0.2.1:80".to_owned(),
        )],
    )
    .unwrap();
    let line = wait_for_line(&process, |line| line.contains("invalid mock control url"));
    assert_eq!(
        classify_openai_line(&line),
        OpenAiLineEvent::Warning {
            text: "ERROR invalid mock control url: control url must be loopback http".to_owned()
        }
    );
    let status = process.wait().unwrap();
    assert_eq!(status.code(), Some(2));
    std::fs::write(&health_file, "http://192.0.2.1:80\n").unwrap();
    assert_eq!(
        OpenAiHealthClient::from_url_file(&health_file_str).err(),
        Some(TransportError::InvalidEndpoint)
    );
    let _ = std::fs::remove_dir_all(&dir);
}
