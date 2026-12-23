mod common;

use std::time::Duration;

use comgu_cua_adapter::{Cause, CuaError, GuiRequest, Operation, Phase};
use common::*;
use serde_json::json;

#[test]
fn driver_crash_does_not_crash_core_and_recovers() {
    let dir = TestDir::new("crash");
    let mut config = fast_config();
    config.lifecycle.recovery_backoff_ms = 500;
    let marker = dir.join("crashed.once");
    let marker_text = marker.to_string_lossy().to_string();
    let cua = adapter(
        &dir,
        config,
        &["--crash-on-execute", "--crash-once-marker", &marker_text],
        allow_all(),
        all_grants(),
    );
    let error = cua
        .execute(GuiRequest::new(Operation::Observe, json!({"n": 1})))
        .unwrap_err();
    assert_eq!(error, CuaError::Interrupted(Cause::DriverExited));
    assert_eq!(cua.phase().unwrap(), Phase::Recovering);
    assert!(wait_phase(&cua, Phase::Stopped, Duration::from_secs(5)));
    assert!(!process_alive(pids(&dir)[0]));
    let response = cua
        .execute(GuiRequest::new(Operation::Observe, json!({"n": 2})))
        .unwrap();
    assert_eq!(response.payload["echo"], json!({"n": 2}));
    assert_eq!(spawn_count(&dir), 2);
    assert_ne!(pids(&dir)[0], pids(&dir)[1]);
    assert!(cua.shutdown().is_ok());
}

#[test]
fn driver_crash_while_idle_is_detected_and_recovered() {
    let dir = TestDir::new("crash-idle");
    let mut config = fast_config();
    config.lifecycle.recovery_backoff_ms = 500;
    let marker = dir.join("crashed.once");
    let marker_text = marker.to_string_lossy().to_string();
    let cua = adapter(
        &dir,
        config,
        &[
            "--crash-after-ready-ms",
            "120",
            "--crash-once-marker",
            &marker_text,
        ],
        allow_all(),
        all_grants(),
    );
    cua.execute(GuiRequest::new(Operation::Observe, json!({"n": 1})))
        .unwrap();
    let pid = pids(&dir)[0];
    assert!(
        wait_phase(&cua, Phase::Recovering, Duration::from_secs(5)),
        "idle crash should be detected"
    );
    assert!(!process_alive(pid));
    assert!(wait_phase(&cua, Phase::Stopped, Duration::from_secs(5)));
    let response = cua
        .execute(GuiRequest::new(Operation::Observe, json!({"n": 2})))
        .unwrap();
    assert_eq!(response.payload["echo"], json!({"n": 2}));
    assert_eq!(spawn_count(&dir), 2);
    assert!(cua.shutdown().is_ok());
}

#[test]
fn health_check_failure_stops_the_driver() {
    let dir = TestDir::new("health");
    let mut config = fast_config();
    config.lifecycle.idle_ms = 10_000;
    config.lifecycle.recovery_backoff_ms = 50;
    config.health_interval_ms = 60;
    config.health_timeout_ms = 120;
    let cua = adapter(
        &dir,
        config,
        &["--health-fail-after", "1"],
        allow_all(),
        all_grants(),
    );
    cua.execute(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap();
    let pid = pids(&dir)[0];
    assert!(
        wait_phase(&cua, Phase::Stopped, Duration::from_secs(5)),
        "health failure should retire the driver"
    );
    assert!(
        exit_marker_exists(&dir),
        "driver should receive shutdown after health failure"
    );
    assert!(!process_alive(pid));
    assert!(cua.shutdown().is_ok());
}

#[test]
fn startup_failures_fail_closed_without_orphans() {
    for (name, extra) in [
        ("fail-startup", vec!["--fail-startup"]),
        ("malformed-ready", vec!["--malformed-ready"]),
        ("wrong-protocol", vec!["--ready-protocol", "2"]),
    ] {
        let dir = TestDir::new(name);
        let mut config = fast_config();
        config.lifecycle.recovery_backoff_ms = 50;
        let cua = adapter(&dir, config, &extra, allow_all(), all_grants());
        let error = cua
            .execute(GuiRequest::new(Operation::Observe, json!({})))
            .unwrap_err();
        assert_eq!(error, CuaError::NotStarted(Cause::StartupFailed), "{name}");
        assert_eq!(spawn_count(&dir), 1, "{name}");
        let pid = pids(&dir)[0];
        assert!(
            wait_phase(&cua, Phase::Stopped, Duration::from_secs(5)),
            "{name}"
        );
        assert!(!process_alive(pid), "{name}: driver must be reaped");
        assert!(cua.shutdown().is_ok(), "{name}");
    }
}

#[test]
fn startup_timeout_retires_the_driver_without_orphan() {
    let dir = TestDir::new("startup-timeout");
    let mut config = fast_config();
    config.lifecycle.startup_ms = 1_000;
    config.lifecycle.stop_ms = 500;
    config.lifecycle.recovery_backoff_ms = 50;
    let cua = adapter(
        &dir,
        config,
        &["--startup-delay-ms", "3000"],
        allow_all(),
        all_grants(),
    );
    let error = cua
        .execute(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap_err();
    assert_eq!(error, CuaError::NotStarted(Cause::StartupTimeout));
    assert!(wait_until(Duration::from_secs(5), || spawn_count(&dir) == 1));
    let pid = pids(&dir)[0];
    assert!(wait_phase(&cua, Phase::Stopped, Duration::from_secs(5)));
    assert!(!process_alive(pid));
    assert!(cua.shutdown().is_ok());
}

#[test]
fn protocol_violations_fail_closed_and_quarantine_the_driver() {
    for (name, extra) in [
        ("malformed-result", vec!["--malformed-result"]),
        ("unsolicited", vec!["--unsolicited-on-execute"]),
        ("oversized", vec!["--huge-result", "2048"]),
    ] {
        let dir = TestDir::new(name);
        let mut config = fast_config();
        config.lifecycle.recovery_backoff_ms = 50;
        config.max_frame_bytes = 512;
        let cua = adapter(&dir, config, &extra, allow_all(), all_grants());
        let error = cua
            .execute(GuiRequest::new(Operation::Observe, json!({})))
            .unwrap_err();
        assert_eq!(error, CuaError::Interrupted(Cause::RuntimeFault), "{name}");
        let pid = pids(&dir)[0];
        assert!(
            wait_phase(&cua, Phase::Stopped, Duration::from_secs(5)),
            "{name}"
        );
        assert!(!process_alive(pid), "{name}: driver must be reaped");
        assert!(cua.shutdown().is_ok(), "{name}");
    }
}

#[test]
fn driver_error_with_no_effect_is_reported_and_driver_stays_healthy() {
    let dir = TestDir::new("error-no-effect");
    let cua = adapter(
        &dir,
        fast_config(),
        &["--error-applied", "false"],
        allow_all(),
        all_grants(),
    );
    let error = cua
        .execute(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap_err();
    assert_eq!(
        error,
        CuaError::DriverRejected {
            code: "SYNTHETIC_ERROR".to_string(),
            message: "synthetic driver failure".to_string(),
        }
    );
    assert_eq!(spawn_count(&dir), 1);
    assert_eq!(cua.phase().unwrap(), Phase::Idle);
    let error = cua
        .execute(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap_err();
    assert!(matches!(error, CuaError::DriverRejected { .. }));
    assert_eq!(spawn_count(&dir), 1);
    assert!(cua.shutdown().is_ok());
}

#[test]
fn unknown_completion_quarantines_the_driver() {
    let dir = TestDir::new("error-unknown");
    let mut config = fast_config();
    config.lifecycle.recovery_backoff_ms = 50;
    let marker = dir.join("errored.once");
    let marker_text = marker.to_string_lossy().to_string();
    let cua = adapter(
        &dir,
        config,
        &[
            "--error-applied",
            "unknown",
            "--error-once-marker",
            &marker_text,
        ],
        allow_all(),
        all_grants(),
    );
    let error = cua
        .execute(GuiRequest::new(Operation::Observe, json!({"n": 1})))
        .unwrap_err();
    assert_eq!(error, CuaError::Interrupted(Cause::UnknownCompletion));
    assert!(wait_phase(&cua, Phase::Stopped, Duration::from_secs(5)));
    assert!(!process_alive(pids(&dir)[0]));
    let response = cua
        .execute(GuiRequest::new(Operation::Observe, json!({"n": 2})))
        .unwrap();
    assert_eq!(response.payload["echo"], json!({"n": 2}));
    assert_eq!(spawn_count(&dir), 2);
    assert!(cua.shutdown().is_ok());
}

#[test]
fn job_timeout_cancels_then_retires_the_driver() {
    let dir = TestDir::new("job-timeout");
    let mut config = fast_config();
    config.lifecycle.job_ms = 100;
    config.lifecycle.cancel_grace_ms = 100;
    config.lifecycle.stop_ms = 500;
    config.lifecycle.recovery_backoff_ms = 50;
    let cua = adapter(&dir, config, &["--hang-execute"], allow_all(), all_grants());
    let error = cua
        .execute(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap_err();
    assert_eq!(error, CuaError::Interrupted(Cause::JobTimeout));
    assert!(wait_phase(&cua, Phase::Stopped, Duration::from_secs(5)));
    assert!(!process_alive(pids(&dir)[0]));
    assert!(cua.shutdown().is_ok());
}

#[test]
fn cancel_of_active_job_is_confirmed_by_the_driver() {
    let dir = TestDir::new("cancel-ok");
    let mut config = fast_config();
    config.lifecycle.job_ms = 5_000;
    config.lifecycle.cancel_grace_ms = 1_000;
    let cua = adapter(
        &dir,
        config,
        &["--slow-execute-ms", "600"],
        allow_all(),
        all_grants(),
    );
    let job = cua
        .submit(GuiRequest::new(Operation::Observe, json!({"job": 1})))
        .unwrap();
    assert!(wait_phase(&cua, Phase::Busy, Duration::from_secs(5)));
    job.cancel();
    assert_eq!(job.wait().unwrap_err(), CuaError::Cancelled);
    assert_eq!(spawn_count(&dir), 1);
    assert_eq!(cua.phase().unwrap(), Phase::Idle);
    let response = cua
        .execute(GuiRequest::new(Operation::Observe, json!({"job": 2})))
        .unwrap();
    assert_eq!(response.payload["echo"], json!({"job": 2}));
    assert_eq!(spawn_count(&dir), 1);
    assert!(cua.shutdown().is_ok());
}

#[test]
fn unconfirmed_cancel_retires_the_driver() {
    let dir = TestDir::new("cancel-unconfirmed");
    let mut config = fast_config();
    config.lifecycle.job_ms = 5_000;
    config.lifecycle.cancel_grace_ms = 80;
    config.lifecycle.stop_ms = 500;
    config.lifecycle.recovery_backoff_ms = 50;
    let cua = adapter(
        &dir,
        config,
        &["--slow-execute-ms", "600", "--ignore-cancel"],
        allow_all(),
        all_grants(),
    );
    let job = cua
        .submit(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap();
    assert!(wait_phase(&cua, Phase::Busy, Duration::from_secs(5)));
    job.cancel();
    assert_eq!(
        job.wait().unwrap_err(),
        CuaError::Interrupted(Cause::CancelUnconfirmed)
    );
    assert!(wait_phase(&cua, Phase::Stopped, Duration::from_secs(5)));
    assert!(!process_alive(pids(&dir)[0]));
    assert!(cua.shutdown().is_ok());
}

#[test]
fn pending_job_cancels_before_dispatch() {
    let dir = TestDir::new("cancel-pending");
    let cua = adapter(
        &dir,
        fast_config(),
        &["--startup-delay-ms", "1000"],
        allow_all(),
        all_grants(),
    );
    let first = cua
        .submit(GuiRequest::new(Operation::Observe, json!({"job": 1})))
        .unwrap();
    let second = cua
        .submit(GuiRequest::new(Operation::Observe, json!({"job": 2})))
        .unwrap();
    second.cancel();
    assert_eq!(second.wait().unwrap_err(), CuaError::Cancelled);
    assert_eq!(first.wait().unwrap().payload["echo"], json!({"job": 1}));
    assert_eq!(spawn_count(&dir), 1);
    assert_eq!(ops(&dir), vec!["observe"]);
    assert!(cua.shutdown().is_ok());
}
