//! Test-only fixture program for `comgu-exec` tests. Never packaged.

use std::env;
use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(mode) = args.first().map(String::as_str) else {
        return ExitCode::from(2);
    };
    match mode {
        "args" => {
            println!("ARGS:{}", args[1..].join("|"));
            ExitCode::SUCCESS
        }
        "exit" => {
            let code: u8 = args
                .get(1)
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            println!("FIXTURE-EXIT {code}");
            let _ = io::stdout().flush();
            ExitCode::from(code)
        }
        "echo" => {
            println!("READY");
            let _ = io::stdout().flush();
            let stdin = io::stdin();
            for line in stdin.lock().lines() {
                let Ok(line) = line else { break };
                if line == "quit" {
                    break;
                }
                println!("GOT:{line}");
                let _ = io::stdout().flush();
            }
            ExitCode::SUCCESS
        }
        "sleep" => {
            let millis: u64 = args
                .get(1)
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            thread::sleep(Duration::from_millis(millis));
            ExitCode::SUCCESS
        }
        "delay" => {
            let millis: u64 = args
                .get(1)
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            let text = args.get(2).cloned().unwrap_or_default();
            thread::sleep(Duration::from_millis(millis));
            println!("DELAYED:{text}");
            let _ = io::stdout().flush();
            ExitCode::SUCCESS
        }
        "cwd" => {
            match env::current_dir() {
                Ok(dir) => println!("CWD:{}", dir.display()),
                Err(_) => println!("CWD:ERROR"),
            }
            ExitCode::SUCCESS
        }
        "env" => {
            let name = args.get(1).map(String::as_str).unwrap_or("");
            match env::var(name) {
                Ok(value) => println!("ENV:{name}={value}"),
                Err(_) => println!("ENV:{name}=MISSING"),
            }
            ExitCode::SUCCESS
        }
        "write" => {
            let path = args.get(1).cloned().unwrap_or_default();
            let text = args.get(2).cloned().unwrap_or_default();
            match std::fs::write(&path, text) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                    ExitCode::from(3)
                }
                Err(_) => ExitCode::from(4),
            }
        }
        "read" => {
            let path = args.get(1).cloned().unwrap_or_default();
            match std::fs::read(&path) {
                Ok(_) => ExitCode::SUCCESS,
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                    ExitCode::from(3)
                }
                Err(_) => ExitCode::from(4),
            }
        }
        "socket" => match std::net::TcpListener::bind("127.0.0.1:0") {
            Ok(_) => ExitCode::SUCCESS,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => ExitCode::from(3),
            Err(_) => ExitCode::from(4),
        },
        "flood" => {
            let bytes: usize = args
                .get(1)
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            let pattern = b"0123456789abcdef";
            let stdout = io::stdout();
            let mut out = stdout.lock();
            let _ = out.write_all(b"STARTMARKER");
            let mut remaining = bytes;
            while remaining > 0 {
                let count = remaining.min(pattern.len());
                if out.write_all(&pattern[..count]).is_err() {
                    break;
                }
                remaining -= count;
            }
            let _ = out.write_all(b"ENDMARKER");
            let _ = out.flush();
            ExitCode::SUCCESS
        }
        _ => ExitCode::from(2),
    }
}
