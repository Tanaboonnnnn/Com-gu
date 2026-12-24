//! Test-only probe program for `comgu-confinement` integration tests.
//! Never packaged.

use std::env;
use std::fs;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::process::{Command, ExitCode};
use std::thread;
use std::time::Duration;

const DENIED: u8 = 3;
const FAILED: u8 = 4;
const ALLOC_DENIED: u8 = 5;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(mode) = args.first().map(String::as_str) else {
        return ExitCode::from(2);
    };
    match mode {
        "noop" => ExitCode::SUCCESS,
        "write" => {
            let path = args.get(1).cloned().unwrap_or_default();
            let text = args.get(2).cloned().unwrap_or_default();
            match fs::write(&path, text) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) if error.kind() == ErrorKind::PermissionDenied => ExitCode::from(DENIED),
                Err(_) => ExitCode::from(FAILED),
            }
        }
        "read" => {
            let path = args.get(1).cloned().unwrap_or_default();
            match fs::read(&path) {
                Ok(_) => ExitCode::SUCCESS,
                Err(error) if error.kind() == ErrorKind::PermissionDenied => ExitCode::from(DENIED),
                Err(_) => ExitCode::from(FAILED),
            }
        }
        "socket" => match TcpListener::bind("127.0.0.1:0") {
            Ok(_) => ExitCode::SUCCESS,
            Err(error) if error.kind() == ErrorKind::PermissionDenied => ExitCode::from(DENIED),
            Err(_) => ExitCode::from(FAILED),
        },
        "spawn" => {
            let count: usize = args
                .get(1)
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            let Some(exe) = env::args().next() else {
                return ExitCode::from(FAILED);
            };
            let mut successes = 0usize;
            for _ in 0..count {
                if Command::new(&exe).arg("sleep").arg("5000").spawn().is_ok() {
                    successes += 1;
                }
            }
            ExitCode::from(successes.min(255) as u8)
        }
        "sleep" => {
            let millis: u64 = args
                .get(1)
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            thread::sleep(Duration::from_millis(millis));
            ExitCode::SUCCESS
        }
        "alloc" => {
            let bytes: usize = args
                .get(1)
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            // try_reserve_exact is fallible; vec![0; bytes] would abort on OOM.
            #[allow(clippy::slow_vector_initialization)]
            let mut buffer: Vec<u8> = Vec::new();
            match buffer.try_reserve_exact(bytes) {
                Ok(()) => {
                    buffer.resize(bytes, 0);
                    ExitCode::SUCCESS
                }
                Err(_) => ExitCode::from(ALLOC_DENIED),
            }
        }
        _ => ExitCode::from(2),
    }
}
