#![cfg(unix)]
#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, ShutdownStep};
use comgu_jobs::{ActivityReader, RuntimeConfig};
use comgu_profile::ProfileLease;
use serde_json::json;
use std::net::TcpStream;
use std::thread;
use std::time::{Duration, Instant};
use support::*;

#[test]
fn shutdown_stops_mcp_then_exec_then_jobs_then_releases_lease_bounded() {
    let scratch = Scratch::new("shutdown");
    let profile = scratch.profile();
    let root = scratch.dir("project");
    let lease = ProfileLease::try_acquire(&profile).unwrap();
    let config = CoreRuntimeConfig::new(&profile)
        .with_roots(vec![("project".to_owned(), root)])
        .with_runtime_config(
            RuntimeConfig::new(2)
                .with_poll_interval_ms(10)
                .with_shutdown_grace_ms(1_000),
        );
    let runtime = CoreRuntime::start(config, lease).expect("runtime starts");
    let port = runtime.mcp_port().unwrap();
    let core_url = runtime.core_url().unwrap().to_owned();
    let path = url_path(&core_url, port).to_owned();

    let started = post_json(
        port,
        &path,
        &call_body(
            json!(1),
            "exec_command",
            json!({ "cmd": "\"/bin/sleep\" 30", "workdir": "/project", "yield_time_ms": 250 }),
        ),
    );
    let rpc = started.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert!(
        rpc["result"]["structuredContent"]["session_id"]
            .as_u64()
            .is_some(),
        "{rpc}"
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let reader = ActivityReader::open(&profile)
            .unwrap()
            .expect("store exists");
        let list = reader.list(100).unwrap();
        if list.running.iter().any(|job| job.kind == "exec_command") {
            break;
        }
        assert!(Instant::now() < deadline, "exec job did not start");
        thread::sleep(Duration::from_millis(10));
    }

    let started_at = Instant::now();
    let report = runtime.shutdown();
    let elapsed = started_at.elapsed();
    assert_eq!(
        report.steps,
        [
            ShutdownStep::McpServerStopped,
            ShutdownStep::ExecStopped,
            ShutdownStep::JobsStopped,
            ShutdownStep::LeaseReleased
        ]
    );
    assert!(report.completed());
    assert!(
        elapsed < Duration::from_secs(10),
        "shutdown took {elapsed:?}"
    );
    assert!(
        TcpStream::connect_timeout(
            &format!("127.0.0.1:{port}").parse().unwrap(),
            Duration::from_millis(500)
        )
        .is_err()
    );
    let reader = ActivityReader::open(&profile)
        .unwrap()
        .expect("store exists");
    let list = reader.list(100).unwrap();
    assert!(
        list.running.is_empty(),
        "running jobs remain: {:?}",
        list.running
    );
    assert!(ProfileLease::try_acquire(&profile).is_ok());
}
