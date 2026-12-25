mod common;

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use comgu_cua_adapter::{
    Authorizer, Cause, CuaError, GuiRequest, Operation, Phase, Refusal, Rejected,
};
use common::*;
use serde_json::json;

#[test]
fn lazy_start_only_on_authorized_request() {
    let dir = TestDir::new("lazy");
    let denying: Arc<dyn Authorizer> = Arc::new(|_: &GuiRequest| Err(Refusal::Unauthorized));
    let cua = adapter(&dir, fast_config(), &[], denying, all_grants());
    assert_eq!(cua.phase().unwrap(), Phase::Stopped);
    assert_eq!(spawn_count(&dir), 0);
    let error = cua
        .execute(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap_err();
    assert_eq!(error, CuaError::Refused(Refusal::Unauthorized));
    assert_eq!(spawn_count(&dir), 0);
    assert_eq!(cua.phase().unwrap(), Phase::Stopped);
    assert!(cua.shutdown().is_ok());
    assert_eq!(spawn_count(&dir), 0);

    let dir = TestDir::new("lazy-allowed");
    let cua = adapter(&dir, fast_config(), &[], allow_all(), all_grants());
    assert_eq!(spawn_count(&dir), 0);
    let response = cua
        .execute(GuiRequest::new(
            Operation::Observe,
            json!({"target": "window"}),
        ))
        .unwrap();
    assert_eq!(response.payload["op"], "observe");
    assert_eq!(response.payload["echo"], json!({"target": "window"}));
    assert_eq!(spawn_count(&dir), 1);
    assert!(cua.shutdown().is_ok());
}

#[test]
fn waits_for_readiness_and_coalesces_concurrent_startup() {
    let dir = TestDir::new("coalesce");
    let cua = adapter(
        &dir,
        fast_config(),
        &["--startup-delay-ms", "240"],
        allow_all(),
        all_grants(),
    );
    let started = Instant::now();
    let mut handles = Vec::new();
    for index in 0..4 {
        let cua = cua.clone();
        handles.push(thread::spawn(move || {
            let payload = json!({"index": index});
            let response = cua
                .execute(GuiRequest::new(Operation::Observe, payload.clone()))
                .unwrap();
            assert_eq!(response.payload["echo"], payload);
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    assert!(
        started.elapsed() >= Duration::from_millis(200),
        "requests must wait for driver readiness"
    );
    assert_eq!(spawn_count(&dir), 1);
    assert_eq!(pids(&dir).len(), 1);
    assert!(cua.shutdown().is_ok());
}

#[test]
fn sequential_requests_reuse_one_driver_instance() {
    let dir = TestDir::new("reuse");
    let cua = adapter(&dir, fast_config(), &[], allow_all(), all_grants());
    for index in 0..3 {
        let response = cua
            .execute(GuiRequest::new(Operation::Observe, json!({"n": index})))
            .unwrap();
        assert_eq!(response.payload["echo"], json!({"n": index}));
    }
    assert_eq!(spawn_count(&dir), 1);
    assert_eq!(pids(&dir).len(), 1);
    assert!(cua.shutdown().is_ok());
}

#[test]
fn idle_timeout_stops_driver_and_next_request_restarts() {
    let dir = TestDir::new("idle");
    let mut config = fast_config();
    config.lifecycle.idle_ms = 150;
    config.lifecycle.stop_ms = 1_000;
    let cua = adapter(&dir, config, &[], allow_all(), all_grants());
    cua.execute(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap();
    assert_eq!(spawn_count(&dir), 1);
    let pid = pids(&dir)[0];
    assert!(
        wait_phase(&cua, Phase::Stopped, Duration::from_secs(5)),
        "idle timeout should stop the driver"
    );
    assert!(
        exit_marker_exists(&dir),
        "driver should exit gracefully on idle shutdown"
    );
    assert!(!process_alive(pid), "driver process must be gone");
    cua.execute(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap();
    assert_eq!(spawn_count(&dir), 2);
    assert_ne!(pids(&dir)[0], pids(&dir)[1]);
    assert!(cua.shutdown().is_ok());
}

#[test]
fn idle_timeout_never_stops_while_work_is_active_or_pending() {
    let dir = TestDir::new("idle-busy");
    let mut config = fast_config();
    config.lifecycle.idle_ms = 120;
    config.lifecycle.job_ms = 5_000;
    config.lifecycle.stop_ms = 1_000;
    let cua = adapter(
        &dir,
        config,
        &["--slow-execute-ms", "250"],
        allow_all(),
        all_grants(),
    );
    let first = cua
        .submit(GuiRequest::new(Operation::Observe, json!({"job": 1})))
        .unwrap();
    let second = cua
        .submit(GuiRequest::new(Operation::Observe, json!({"job": 2})))
        .unwrap();
    assert!(wait_phase(&cua, Phase::Busy, Duration::from_secs(5)));
    let third = cua
        .execute(GuiRequest::new(Operation::Observe, json!({"job": 3})))
        .unwrap();
    assert_eq!(third.payload["echo"], json!({"job": 3}));
    assert_eq!(first.wait().unwrap().payload["echo"], json!({"job": 1}));
    assert_eq!(second.wait().unwrap().payload["echo"], json!({"job": 2}));
    assert_eq!(spawn_count(&dir), 1);
    assert!(wait_phase(&cua, Phase::Stopped, Duration::from_secs(5)));
    assert!(exit_marker_exists(&dir));
    assert!(!process_alive(pids(&dir)[0]));
}

#[test]
fn new_request_during_shutdown_waits_for_exit_and_restarts() {
    let dir = TestDir::new("shutdown-race");
    let mut config = fast_config();
    config.lifecycle.idle_ms = 150;
    config.lifecycle.stop_ms = 3_000;
    config.lifecycle.recovery_backoff_ms = 50;
    let cua = adapter(
        &dir,
        config,
        &["--shutdown-delay-ms", "1500"],
        allow_all(),
        all_grants(),
    );
    cua.execute(GuiRequest::new(Operation::Observe, json!({"job": 1})))
        .unwrap();
    assert!(
        wait_phase(&cua, Phase::Stopping, Duration::from_secs(3)),
        "idle timeout should begin stopping"
    );
    let second = cua
        .submit(GuiRequest::new(Operation::Observe, json!({"job": 2})))
        .unwrap();
    assert_eq!(second.wait().unwrap().payload["echo"], json!({"job": 2}));
    assert_eq!(spawn_count(&dir), 2);
    let pids = pids(&dir);
    assert_ne!(pids[0], pids[1]);
    assert!(cua.shutdown().is_ok());
}

#[test]
fn shutdown_settles_active_and_pending_and_rejects_later_requests() {
    let dir = TestDir::new("shutdown");
    let mut config = fast_config();
    config.lifecycle.job_ms = 5_000;
    config.lifecycle.stop_ms = 1_000;
    let cua = adapter(
        &dir,
        config,
        &["--slow-execute-ms", "600"],
        allow_all(),
        all_grants(),
    );
    let active = cua
        .submit(GuiRequest::new(
            Operation::Observe,
            json!({"job": "active"}),
        ))
        .unwrap();
    assert!(wait_phase(&cua, Phase::Busy, Duration::from_secs(5)));
    let pending = cua
        .submit(GuiRequest::new(
            Operation::Observe,
            json!({"job": "pending"}),
        ))
        .unwrap();
    assert!(cua.shutdown().is_ok());
    assert_eq!(
        active.wait().unwrap_err(),
        CuaError::Interrupted(Cause::Shutdown)
    );
    assert_eq!(
        pending.wait().unwrap_err(),
        CuaError::NotStarted(Cause::Shutdown)
    );
    assert_eq!(cua.phase().unwrap(), Phase::Stopped);
    assert!(exit_marker_exists(&dir));
    assert!(!process_alive(pids(&dir)[0]));
    let error = cua
        .execute(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap_err();
    assert_eq!(error, CuaError::Rejected(Rejected::Closed));
    assert_eq!(spawn_count(&dir), 1);
}

#[test]
fn dropping_the_adapter_stops_the_driver() {
    let dir = TestDir::new("drop");
    let cua = adapter(&dir, fast_config(), &[], allow_all(), all_grants());
    cua.execute(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap();
    let pid = pids(&dir)[0];
    drop(cua);
    assert!(
        exit_marker_exists(&dir),
        "driver should exit gracefully when the adapter is dropped"
    );
    assert!(!process_alive(pid), "driver must not outlive the adapter");
}

#[test]
fn hung_driver_is_killed_after_stop_deadline_without_orphan() {
    let dir = TestDir::new("hung-shutdown");
    let mut config = fast_config();
    config.lifecycle.stop_ms = 150;
    config.lifecycle.recovery_backoff_ms = 50;
    let cua = adapter(
        &dir,
        config,
        &["--ignore-shutdown"],
        allow_all(),
        all_grants(),
    );
    cua.execute(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap();
    let pid = pids(&dir)[0];
    assert!(cua.shutdown().is_ok());
    assert!(
        !exit_marker_exists(&dir),
        "hung driver should be killed, not gracefully exited"
    );
    assert!(!process_alive(pid), "killed driver must be reaped");
    assert_eq!(cua.phase().unwrap(), Phase::Stopped);
}

#[test]
fn idle_timeout_kills_hung_driver_after_stop_deadline() {
    let dir = TestDir::new("hung-idle");
    let mut config = fast_config();
    config.lifecycle.idle_ms = 100;
    config.lifecycle.stop_ms = 150;
    config.lifecycle.recovery_backoff_ms = 50;
    let cua = adapter(
        &dir,
        config,
        &["--ignore-shutdown"],
        allow_all(),
        all_grants(),
    );
    cua.execute(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap();
    let pid = pids(&dir)[0];
    assert!(wait_phase(&cua, Phase::Stopped, Duration::from_secs(5)));
    assert!(!exit_marker_exists(&dir));
    assert!(!process_alive(pid));
    assert!(cua.shutdown().is_ok());
}

#[test]
fn generation_bound_requests_do_not_replay_after_idle_retirement() {
    let dir = TestDir::new("generation-binding");
    let mut config = fast_config();
    config.lifecycle.idle_ms = 200;
    let cua = adapter(&dir, config, &[], allow_all(), all_grants());
    let first = cua
        .execute(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap();
    let click = || {
        GuiRequest::new(Operation::Control, json!({"action": "click"}))
            .in_generation(first.generation)
    };
    cua.execute(click()).unwrap();
    cua.execute(click()).unwrap();
    assert_eq!(spawn_count(&dir), 1);
    assert!(wait_phase(&cua, Phase::Stopped, Duration::from_secs(5)));
    assert_eq!(cua.execute(click()).unwrap_err(), CuaError::StaleGeneration);
    assert_eq!(spawn_count(&dir), 1, "old frame must not start a driver");
    let next = cua
        .execute(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap();
    assert_ne!(first.generation, next.generation);
    assert_eq!(spawn_count(&dir), 2);
    assert_eq!(cua.execute(click()).unwrap_err(), CuaError::StaleGeneration);
    cua.execute(
        GuiRequest::new(Operation::Control, json!({"action": "click"}))
            .in_generation(next.generation),
    )
    .unwrap();
    assert!(cua.shutdown().is_ok());
}
