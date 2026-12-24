//! Test-only mini Core process for the crash-recovery E2E test. Never packaged.
//!
//! Opens the durable job runtime and the exec manager for a disposable profile,
//! starts one real exec session, writes the job/session/child ids to an info
//! file, and then sleeps until the test kills this process mid-exec.

use comgu_exec::{ExecConfig, ExecJobRecorder, ExecManager};
use comgu_files::ApprovedRoots;
use comgu_jobs::{HandlerRegistry, JobRuntime, JobState, Mode, RuntimeConfig};
use comgu_terminal::OwnerProof;
use serde_json::{Value, json};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() < 4 {
        return ExitCode::from(2);
    }
    let profile = PathBuf::from(&args[0]);
    let root = PathBuf::from(&args[1]);
    let info = PathBuf::from(&args[2]);
    let command_line = args[3].clone();

    let roots = Arc::new(ApprovedRoots::new());
    if roots.add_root("project", &root).is_err() {
        return ExitCode::from(3);
    }
    let recorder = Arc::new(ExecJobRecorder::new());
    let mut handlers = HandlerRegistry::new();
    if recorder.register(&mut handlers).is_err() {
        return ExitCode::from(4);
    }
    let (runtime, _) = match JobRuntime::open(
        &profile,
        Mode::CreateNew,
        RuntimeConfig::new(1).with_poll_interval_ms(10),
        handlers,
    ) {
        Ok(pair) => pair,
        Err(_) => return ExitCode::from(5),
    };
    let runtime = Arc::new(runtime);
    let exec = match ExecManager::from_owner_proof(
        Arc::clone(&roots),
        OwnerProof::fixture(),
        ExecConfig::default(),
    ) {
        Ok(manager) => Arc::new(manager.with_jobs(Arc::clone(&runtime), Arc::clone(&recorder))),
        Err(_) => return ExitCode::from(6),
    };
    let started = match exec.exec_command(&json!({
        "cmd": command_line,
        "workdir": "/project",
        "yield_time_ms": 250,
    })) {
        Ok(response) => response,
        Err(_) => return ExitCode::from(7),
    };
    let Some(session_id) = started.structured.get("session_id").and_then(Value::as_i64) else {
        return ExitCode::from(8);
    };

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut collected = started
        .structured
        .get("output")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let pid = loop {
        if let Some(pid) = parse_pid(&collected) {
            break pid;
        }
        if Instant::now() >= deadline {
            return ExitCode::from(9);
        }
        match exec.write_stdin(&json!({ "session_id": session_id, "yield_time_ms": 5000 })) {
            Ok(response) => {
                if let Some(output) = response.structured.get("output").and_then(Value::as_str) {
                    collected.push_str(output);
                }
            }
            Err(_) => return ExitCode::from(10),
        }
    };

    let deadline = Instant::now() + Duration::from_secs(10);
    let job_id = loop {
        if let Ok(jobs) = runtime.list(10)
            && let Some(job) = jobs
                .into_iter()
                .find(|job| job.kind == "exec_command" && job.state == JobState::Running)
        {
            break job.id;
        }
        if Instant::now() >= deadline {
            return ExitCode::from(11);
        }
        thread::sleep(Duration::from_millis(10));
    };

    let line = format!("{job_id} {session_id} {pid}\n");
    if fs::write(&info, line).is_err() {
        return ExitCode::from(12);
    }
    loop {
        thread::sleep(Duration::from_secs(60));
    }
}

fn parse_pid(output: &str) -> Option<u32> {
    let index = output.find("PID:")?;
    let rest = &output[index + 4..];
    let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}
