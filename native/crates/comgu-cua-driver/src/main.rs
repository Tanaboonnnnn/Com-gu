#![deny(unsafe_code)]

//! `comgu-cua-driver`: private stdio sidecar for ComGu v5 Computer Use.
//!
//! On start it writes one `ready` frame to stdout, then reads strict
//! newline-delimited JSON `AdapterFrame`s from stdin and writes
//! `DriverFrame`s to stdout. Diagnostics go to stderr only and never include
//! payloads, clipboard text, window titles or secrets. The process exits on
//! `shutdown` or stdin EOF.

use std::io::{BufRead, BufReader, BufWriter, Write};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use comgu_cua_adapter::capability::CapabilitySet;
use comgu_cua_adapter::protocol::{DriverFrame, PROTOCOL_VERSION};
use comgu_cua_driver::{JobOutcome, Runtime};
use serde::Deserialize;
use serde_json::Value;

const MAX_INPUT_FRAME_BYTES: usize = 1024 * 1024;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum InboundFrame {
    Ping { id: u64 },
    Execute { id: u64, op: String, payload: Value },
    Cancel { id: u64 },
    Shutdown {},
}

fn read_bounded_line<R: BufRead>(reader: &mut R, limit: usize) -> std::io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return if line.is_empty() {
                Ok(None)
            } else {
                Ok(Some(line))
            };
        }
        let (chunk_len, done) = match available.iter().position(|&byte| byte == b'\n') {
            Some(position) => (position + 1, true),
            None => (available.len(), false),
        };
        if line.len().saturating_add(chunk_len) > limit {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "frame exceeds the configured limit",
            ));
        }
        line.extend_from_slice(&available[..chunk_len]);
        reader.consume(chunk_len);
        if done {
            return Ok(Some(line));
        }
    }
}

struct InFlight {
    id: u64,
    cancel: Arc<AtomicBool>,
}

struct Shared {
    runtime: Runtime,
    out: Mutex<BufWriter<std::io::Stdout>>,
    in_flight: Mutex<Option<InFlight>>,
}

impl Shared {
    fn write_frame(&self, frame: &DriverFrame) {
        if let Ok(mut out) = self.out.lock() {
            if let Ok(mut line) = serde_json::to_vec(frame) {
                line.push(b'\n');
                let _ = out.write_all(&line);
                let _ = out.flush();
            }
        }
    }

    fn write_outcome(&self, id: u64, outcome: JobOutcome) {
        self.write_frame(&DriverFrame::JobResult {
            id,
            ok: outcome.ok,
            applied: outcome.applied,
            cancelled: outcome.cancelled,
            code: outcome.code,
            error: outcome.error,
            payload: outcome.payload,
        });
    }

    fn reject(&self, id: u64, code: &str, message: &str) {
        self.write_frame(&DriverFrame::JobResult {
            id,
            ok: false,
            applied: Some(false),
            cancelled: false,
            code: Some(code.to_string()),
            error: Some(message.to_string()),
            payload: None,
        });
    }
}

fn run_job(shared: Arc<Shared>, id: u64, op: String, payload: Value, cancel: Arc<AtomicBool>) {
    let outcome = shared.runtime.execute(&op, payload, &cancel);
    if let Ok(mut guard) = shared.in_flight.lock() {
        if guard.as_ref().is_some_and(|in_flight| in_flight.id == id) {
            *guard = None;
        }
        shared.write_outcome(id, outcome);
    }
}

fn main() -> ExitCode {
    if std::env::args().len() > 1 {
        eprintln!("comgu-cua-driver: no arguments are supported");
        return ExitCode::from(2);
    }
    let shared = Arc::new(Shared {
        runtime: Runtime::new(),
        out: Mutex::new(BufWriter::new(std::io::stdout())),
        in_flight: Mutex::new(None),
    });
    shared.write_frame(&DriverFrame::Ready {
        protocol: PROTOCOL_VERSION,
        capabilities: CapabilitySet::ALL,
    });
    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    loop {
        let bytes = match read_bounded_line(&mut reader, MAX_INPUT_FRAME_BYTES) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                if let Ok(guard) = shared.in_flight.lock() {
                    if let Some(in_flight) = guard.as_ref() {
                        in_flight.cancel.store(true, Ordering::SeqCst);
                    }
                }
                thread::sleep(Duration::from_millis(20));
                return ExitCode::SUCCESS;
            }
            Err(_) => {
                eprintln!("comgu-cua-driver: input frame exceeds the bound or could not be read");
                return ExitCode::from(2);
            }
        };
        let mut end = bytes.len();
        while end > 0 && matches!(bytes[end - 1], b'\n' | b'\r') {
            end -= 1;
        }
        if end == 0 {
            continue;
        }
        let line = match std::str::from_utf8(&bytes[..end]) {
            Ok(line) => line,
            Err(_) => {
                eprintln!("comgu-cua-driver: ignoring a non-UTF-8 input frame");
                continue;
            }
        };
        let frame: InboundFrame = match serde_json::from_str(line) {
            Ok(frame) => frame,
            Err(_) => {
                eprintln!("comgu-cua-driver: ignoring a malformed input frame");
                continue;
            }
        };
        match frame {
            InboundFrame::Ping { id } => {
                shared.write_frame(&DriverFrame::Pong { id });
            }
            InboundFrame::Execute { id, op, payload } => {
                let mut guard = match shared.in_flight.lock() {
                    Ok(guard) => guard,
                    Err(_) => {
                        shared.reject(id, "INTERNAL", "driver state is unavailable");
                        continue;
                    }
                };
                if guard.is_some() {
                    drop(guard);
                    shared.reject(id, "BUSY", "a job is already in flight");
                    continue;
                }
                let cancel = Arc::new(AtomicBool::new(false));
                *guard = Some(InFlight {
                    id,
                    cancel: Arc::clone(&cancel),
                });
                drop(guard);
                let worker = Arc::clone(&shared);
                let spawned = thread::Builder::new()
                    .name("comgu-cua-driver-job".to_string())
                    .spawn(move || run_job(worker, id, op, payload, cancel));
                if spawned.is_err() {
                    if let Ok(mut guard) = shared.in_flight.lock() {
                        if guard.as_ref().is_some_and(|in_flight| in_flight.id == id) {
                            *guard = None;
                        }
                    }
                    shared.reject(id, "INTERNAL", "could not start the job worker");
                }
            }
            InboundFrame::Cancel { id } => {
                if let Ok(guard) = shared.in_flight.lock() {
                    if let Some(in_flight) = guard.as_ref() {
                        if in_flight.id == id {
                            in_flight.cancel.store(true, Ordering::SeqCst);
                        }
                    }
                }
            }
            InboundFrame::Shutdown {} => {
                if let Ok(guard) = shared.in_flight.lock() {
                    if let Some(in_flight) = guard.as_ref() {
                        in_flight.cancel.store(true, Ordering::SeqCst);
                    }
                }
                thread::sleep(Duration::from_millis(50));
                if let Ok(mut out) = shared.out.lock() {
                    let _ = out.flush();
                }
                return ExitCode::SUCCESS;
            }
        }
    }
}
