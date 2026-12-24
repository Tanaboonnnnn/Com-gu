#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use comgu_cua_adapter::{
    AdapterConfig, Authorizer, CapabilitySet, CuaAdapter, GrantTable, GuiRequest, LifecycleConfig,
    Phase, SidecarCommand,
};

pub const DRIVER: &str = env!("CARGO_BIN_EXE_comgu-cua-synthetic-driver");

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct TestDir {
    path: PathBuf,
}

impl TestDir {
    pub fn new(name: &str) -> Self {
        let base = std::env::var_os("COMGU_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let path = base.join(format!(
            "comgu-cua-adapter-{}-{}-{}",
            name,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&path).expect("create test directory");
        Self { path }
    }

    pub fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub fn driver(dir: &TestDir, extra: &[&str]) -> SidecarCommand {
    let mut command = SidecarCommand::new(DRIVER)
        .arg("--pid-log")
        .arg(dir.join("pids.log"))
        .arg("--exit-marker")
        .arg(dir.join("exit.marker"))
        .arg("--ops-log")
        .arg(dir.join("ops.log"));
    for arg in extra {
        command = command.arg(arg);
    }
    command
}

pub fn fast_config() -> AdapterConfig {
    AdapterConfig {
        lifecycle: LifecycleConfig {
            idle_ms: 10_000,
            startup_ms: 10_000,
            job_ms: 3_000,
            cancel_grace_ms: 500,
            stop_ms: 1_000,
            recovery_backoff_ms: 50,
            max_pending: 16,
        },
        health_interval_ms: 10_000,
        health_timeout_ms: 500,
        ..AdapterConfig::default()
    }
}

pub fn allow_all() -> Arc<dyn Authorizer> {
    Arc::new(|_: &GuiRequest| Ok(()))
}

pub fn all_grants() -> Arc<GrantTable> {
    Arc::new(GrantTable::new(CapabilitySet::ALL))
}

pub fn adapter(
    dir: &TestDir,
    config: AdapterConfig,
    extra: &[&str],
    authorizer: Arc<dyn Authorizer>,
    grants: Arc<GrantTable>,
) -> CuaAdapter {
    CuaAdapter::new(config, driver(dir, extra), authorizer, grants).expect("adapter")
}

pub fn lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .map(|text| text.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

pub fn spawn_count(dir: &TestDir) -> usize {
    lines(&dir.join("pids.log")).len()
}

pub fn pids(dir: &TestDir) -> Vec<u32> {
    lines(&dir.join("pids.log"))
        .iter()
        .filter_map(|line| line.trim().parse().ok())
        .collect()
}

pub fn exit_marker_exists(dir: &TestDir) -> bool {
    dir.join("exit.marker").exists()
}

pub fn ops(dir: &TestDir) -> Vec<String> {
    lines(&dir.join("ops.log"))
}

pub fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if condition() {
            return true;
        }
        if start.elapsed() >= timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn wait_phase(adapter: &CuaAdapter, phase: Phase, timeout: Duration) -> bool {
    wait_until(timeout, || {
        adapter
            .phase()
            .map(|current| current == phase)
            .unwrap_or(false)
    })
}

pub fn process_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let filter = format!("PID eq {pid}");
        let output = std::process::Command::new("tasklist")
            .args(["/FI", &filter, "/NH", "/FO", "CSV"])
            .output();
        match output {
            Ok(output) => String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\"")),
            Err(_) => false,
        }
    }
    #[cfg(unix)]
    {
        let output = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output();
        match output {
            Ok(output) => {
                let text = String::from_utf8_lossy(&output.stdout);
                let state = text.trim();
                !state.is_empty() && !state.starts_with('Z')
            }
            Err(_) => false,
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}
