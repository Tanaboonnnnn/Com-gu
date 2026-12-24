//! Synthetic CUA sidecar driver used only by the adapter's tests.
//!
//! It speaks the private stdio protocol and can be told to delay startup,
//! crash, hang, ignore cancellation, fail health checks or return malformed
//! frames so the adapter's lifecycle, capability guard and fail-closed paths
//! can be exercised against a real child process. It is a test fixture, not a
//! production driver and it is never packaged.
//!
//! When a `<executable>.fixture.json` file sits next to the binary, execute
//! results are read from that JSON object keyed by the request's `action` (or
//! the operation name when the payload has no action) instead of echoing the
//! request. The Core bridge integration tests copy the binary into a scratch
//! directory with a fixture file to drive realistic observe, control and
//! clipboard responses.

#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use comgu_cua_adapter::capability::{Capability, CapabilitySet, Operation};
use comgu_cua_adapter::protocol::{AdapterFrame, DriverFrame, PROTOCOL_VERSION};
use serde_json::{Value, json};

struct Options {
    capabilities: CapabilitySet,
    startup_delay_ms: u64,
    fail_startup: bool,
    malformed_ready: bool,
    ready_protocol: u32,
    pid_log: Option<PathBuf>,
    exit_marker: Option<PathBuf>,
    ops_log: Option<PathBuf>,
    shutdown_delay_ms: u64,
    ignore_shutdown: bool,
    crash_on_execute: bool,
    crash_once_marker: Option<PathBuf>,
    crash_after_ready_ms: Option<u64>,
    hang_execute: bool,
    slow_execute_ms: u64,
    ignore_cancel: bool,
    error_applied: Option<String>,
    error_once_marker: Option<PathBuf>,
    malformed_result: bool,
    unsolicited_on_execute: bool,
    huge_result: Option<usize>,
    health_fail_after: Option<u64>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            capabilities: CapabilitySet::ALL,
            startup_delay_ms: 0,
            fail_startup: false,
            malformed_ready: false,
            ready_protocol: PROTOCOL_VERSION,
            pid_log: None,
            exit_marker: None,
            ops_log: None,
            shutdown_delay_ms: 0,
            ignore_shutdown: false,
            crash_on_execute: false,
            crash_once_marker: None,
            crash_after_ready_ms: None,
            hang_execute: false,
            slow_execute_ms: 0,
            ignore_cancel: false,
            error_applied: None,
            error_once_marker: None,
            malformed_result: false,
            unsolicited_on_execute: false,
            huge_result: None,
            health_fail_after: None,
        }
    }
}

fn next_value(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("{flag} requires a value"))
}

fn next_u64(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<u64, String> {
    next_value(args, flag)?
        .parse::<u64>()
        .map_err(|_| format!("{flag} requires a non-negative integer"))
}

fn next_usize(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<usize, String> {
    next_value(args, flag)?
        .parse::<usize>()
        .map_err(|_| format!("{flag} requires a non-negative integer"))
}

fn next_path(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<PathBuf, String> {
    Ok(PathBuf::from(next_value(args, flag)?))
}

fn parse() -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--capabilities" => {
                let value = next_value(&mut args, &flag)?;
                let mut set = CapabilitySet::NONE;
                for name in value.split(',').filter(|name| !name.is_empty()) {
                    let capability = match name {
                        "screen" => Capability::Screen,
                        "control" => Capability::Control,
                        "clipboard_read" => Capability::ClipboardRead,
                        "clipboard_write" => Capability::ClipboardWrite,
                        other => return Err(format!("unknown capability: {other}")),
                    };
                    set = set.union(capability.set());
                }
                options.capabilities = set;
            }
            "--startup-delay-ms" => options.startup_delay_ms = next_u64(&mut args, &flag)?,
            "--fail-startup" => options.fail_startup = true,
            "--malformed-ready" => options.malformed_ready = true,
            "--ready-protocol" => {
                options.ready_protocol = u32::try_from(next_u64(&mut args, &flag)?)
                    .map_err(|_| "--ready-protocol is out of range".to_string())?;
            }
            "--pid-log" => options.pid_log = Some(next_path(&mut args, &flag)?),
            "--exit-marker" => options.exit_marker = Some(next_path(&mut args, &flag)?),
            "--ops-log" => options.ops_log = Some(next_path(&mut args, &flag)?),
            "--shutdown-delay-ms" => options.shutdown_delay_ms = next_u64(&mut args, &flag)?,
            "--ignore-shutdown" => options.ignore_shutdown = true,
            "--crash-on-execute" => options.crash_on_execute = true,
            "--crash-once-marker" => options.crash_once_marker = Some(next_path(&mut args, &flag)?),
            "--crash-after-ready-ms" => {
                options.crash_after_ready_ms = Some(next_u64(&mut args, &flag)?);
            }
            "--hang-execute" => options.hang_execute = true,
            "--slow-execute-ms" => options.slow_execute_ms = next_u64(&mut args, &flag)?,
            "--ignore-cancel" => options.ignore_cancel = true,
            "--error-applied" => options.error_applied = Some(next_value(&mut args, &flag)?),
            "--error-once-marker" => options.error_once_marker = Some(next_path(&mut args, &flag)?),
            "--malformed-result" => options.malformed_result = true,
            "--unsolicited-on-execute" => options.unsolicited_on_execute = true,
            "--huge-result" => options.huge_result = Some(next_usize(&mut args, &flag)?),
            "--health-fail-after" => {
                options.health_fail_after = Some(next_u64(&mut args, &flag)?);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(options)
}

fn create_marker(path: &Path) -> bool {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .is_ok()
}

fn append_line(path: &Path, line: &str) {
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
        let _ = file.flush();
    }
}

fn load_fixture() -> Result<Option<HashMap<String, Value>>, String> {
    let Ok(exe) = std::env::current_exe() else {
        return Ok(None);
    };
    let path = exe.with_extension("fixture.json");
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read fixture {}: {error}", path.display()))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| format!("invalid fixture {}: {error}", path.display()))?;
    let object = value
        .as_object()
        .ok_or_else(|| format!("fixture {} must be a JSON object", path.display()))?;
    Ok(Some(
        object
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    ))
}

struct Shared {
    options: Options,
    fixture: Option<HashMap<String, Value>>,
    out: Mutex<BufWriter<std::io::Stdout>>,
    settled: Mutex<HashSet<u64>>,
    in_flight: Mutex<HashMap<u64, Arc<AtomicBool>>>,
    pings: AtomicU64,
}

impl Shared {
    fn write_raw(&self, line: &str) {
        if let Ok(mut out) = self.out.lock() {
            let _ = out.write_all(line.as_bytes());
            let _ = out.write_all(b"\n");
            let _ = out.flush();
        }
    }

    fn write_frame(&self, frame: &DriverFrame) {
        if let Ok(line) = serde_json::to_string(frame) {
            self.write_raw(&line);
        }
    }

    fn settle(&self, id: u64) -> bool {
        match self.settled.lock() {
            Ok(mut settled) => settled.insert(id),
            Err(_) => false,
        }
    }

    fn clean_exit(&self) {
        if let Some(marker) = &self.options.exit_marker {
            let _ = std::fs::write(marker, b"exited\n");
        }
        if let Ok(mut out) = self.out.lock() {
            let _ = out.flush();
        }
    }

    fn result_payload(&self, op: Operation, payload: &Value) -> Value {
        if let Some(fixture) = &self.fixture {
            let key = payload
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or(op.name());
            if let Some(value) = fixture.get(key) {
                return value.clone();
            }
        }
        json!({"op": op.name(), "echo": payload})
    }

    fn handle(self: &Arc<Self>, frame: AdapterFrame) -> Option<ExitCode> {
        match frame {
            AdapterFrame::Ping { id } => {
                let count = self.pings.fetch_add(1, Ordering::SeqCst) + 1;
                if let Some(limit) = self.options.health_fail_after {
                    if count > limit {
                        return None;
                    }
                }
                self.write_frame(&DriverFrame::Pong { id });
                None
            }
            AdapterFrame::Execute { id, op, payload } => {
                self.handle_execute(id, op, payload);
                None
            }
            AdapterFrame::Cancel { id } => {
                self.handle_cancel(id);
                None
            }
            AdapterFrame::Shutdown {} => {
                if self.options.ignore_shutdown {
                    return None;
                }
                if self.options.shutdown_delay_ms > 0 {
                    thread::sleep(Duration::from_millis(self.options.shutdown_delay_ms));
                }
                self.clean_exit();
                Some(ExitCode::SUCCESS)
            }
        }
    }

    fn handle_execute(self: &Arc<Self>, id: u64, op: Operation, payload: Value) {
        if let Some(path) = &self.options.ops_log {
            append_line(path, op.name());
        }
        if self.options.crash_on_execute {
            let crash = match &self.options.crash_once_marker {
                Some(marker) => create_marker(marker),
                None => true,
            };
            if crash {
                std::process::exit(3);
            }
        }
        if self.options.malformed_result {
            self.write_raw("garbage");
            return;
        }
        if self.options.unsolicited_on_execute {
            self.write_raw(r#"{"type":"bogus"}"#);
            return;
        }
        if self.options.hang_execute {
            return;
        }
        if let Some(size) = self.options.huge_result {
            if self.settle(id) {
                self.write_frame(&DriverFrame::JobResult {
                    id,
                    ok: true,
                    applied: None,
                    cancelled: false,
                    code: None,
                    error: None,
                    payload: Some(Value::String("x".repeat(size))),
                });
            }
            return;
        }
        if let Some(applied) = &self.options.error_applied {
            let should_error = match &self.options.error_once_marker {
                Some(marker) => create_marker(marker),
                None => true,
            };
            if should_error {
                if self.settle(id) {
                    let applied = match applied.as_str() {
                        "false" => Some(false),
                        "true" => Some(true),
                        _ => None,
                    };
                    self.write_frame(&DriverFrame::JobResult {
                        id,
                        ok: false,
                        applied,
                        cancelled: false,
                        code: Some("SYNTHETIC_ERROR".to_string()),
                        error: Some("synthetic driver failure".to_string()),
                        payload: None,
                    });
                }
                return;
            }
        }
        if self.options.slow_execute_ms > 0 {
            let cancelled = Arc::new(AtomicBool::new(false));
            if let Ok(mut in_flight) = self.in_flight.lock() {
                in_flight.insert(id, Arc::clone(&cancelled));
            }
            let shared = Arc::clone(self);
            let delay = self.options.slow_execute_ms;
            let result = self.result_payload(op, &payload);
            thread::spawn(move || {
                let mut waited = 0;
                while waited < delay {
                    if cancelled.load(Ordering::SeqCst) {
                        return;
                    }
                    let step = 10.min(delay - waited);
                    thread::sleep(Duration::from_millis(step));
                    waited += step;
                }
                if cancelled.load(Ordering::SeqCst) {
                    return;
                }
                if let Ok(mut in_flight) = shared.in_flight.lock() {
                    in_flight.remove(&id);
                }
                if shared.settle(id) {
                    shared.write_frame(&DriverFrame::JobResult {
                        id,
                        ok: true,
                        applied: None,
                        cancelled: false,
                        code: None,
                        error: None,
                        payload: Some(result),
                    });
                }
            });
            return;
        }
        if self.settle(id) {
            self.write_frame(&DriverFrame::JobResult {
                id,
                ok: true,
                applied: None,
                cancelled: false,
                code: None,
                error: None,
                payload: Some(self.result_payload(op, &payload)),
            });
        }
    }

    fn handle_cancel(&self, id: u64) {
        if self.options.ignore_cancel {
            return;
        }
        let flag = match self.in_flight.lock() {
            Ok(mut in_flight) => in_flight.remove(&id),
            Err(_) => None,
        };
        let Some(flag) = flag else {
            return;
        };
        flag.store(true, Ordering::SeqCst);
        if self.settle(id) {
            self.write_frame(&DriverFrame::JobResult {
                id,
                ok: false,
                applied: Some(false),
                cancelled: true,
                code: Some("CANCELLED".to_string()),
                error: Some("cancelled".to_string()),
                payload: None,
            });
        }
    }
}

fn main() -> ExitCode {
    let options = match parse() {
        Ok(options) => options,
        Err(message) => {
            eprintln!("comgu-cua-synthetic-driver: {message}");
            return ExitCode::from(2);
        }
    };
    if let Some(path) = &options.pid_log {
        append_line(path, &std::process::id().to_string());
    }
    if options.startup_delay_ms > 0 {
        thread::sleep(Duration::from_millis(options.startup_delay_ms));
    }
    if options.fail_startup {
        return ExitCode::from(2);
    }
    let fixture = match load_fixture() {
        Ok(fixture) => fixture,
        Err(message) => {
            eprintln!("comgu-cua-synthetic-driver: {message}");
            return ExitCode::from(2);
        }
    };
    let shared = Arc::new(Shared {
        options,
        fixture,
        out: Mutex::new(BufWriter::new(std::io::stdout())),
        settled: Mutex::new(HashSet::new()),
        in_flight: Mutex::new(HashMap::new()),
        pings: AtomicU64::new(0),
    });
    if shared.options.malformed_ready {
        shared.write_raw("not-json");
    } else {
        shared.write_frame(&DriverFrame::Ready {
            protocol: shared.options.ready_protocol,
            capabilities: shared.options.capabilities,
        });
    }
    if let Some(delay) = shared.options.crash_after_ready_ms {
        let shared = Arc::clone(&shared);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(delay));
            if let Some(marker) = &shared.options.crash_once_marker {
                if !create_marker(marker) {
                    return;
                }
            }
            std::process::exit(3);
        });
    }
    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => {
                if shared.options.ignore_shutdown {
                    thread::sleep(Duration::from_millis(20));
                    continue;
                }
                shared.clean_exit();
                return ExitCode::SUCCESS;
            }
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(frame) = serde_json::from_str::<AdapterFrame>(trimmed) {
                    if let Some(code) = shared.handle(frame) {
                        return code;
                    }
                }
            }
            Err(_) => {
                shared.clean_exit();
                return ExitCode::SUCCESS;
            }
        }
    }
}
