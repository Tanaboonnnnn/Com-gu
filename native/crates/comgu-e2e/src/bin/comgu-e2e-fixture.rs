//! Test-only fixture program for the native E2E suite. Never packaged.

use std::env;
use std::fs::OpenOptions;
use std::io::{self, BufRead, Write};
use std::process::{Command, ExitCode};
use std::thread;
use std::time::Duration;

const HOLD: Duration = Duration::from_secs(60);
const HEARTBEAT_TICKS: u32 = 2400;
const HEARTBEAT_TICK: Duration = Duration::from_millis(25);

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
        "hold" => {
            let tag = args.get(1).cloned().unwrap_or_default();
            println!("PID:{}", std::process::id());
            println!("TAG:{tag}");
            let _ = io::stdout().flush();
            thread::sleep(HOLD);
            ExitCode::SUCCESS
        }
        "tree" => {
            let heartbeat = args.get(1).cloned().unwrap_or_default();
            let exe = match env::current_exe() {
                Ok(path) => path,
                Err(_) => return ExitCode::from(3),
            };
            match Command::new(exe).arg("heartbeat").arg(&heartbeat).spawn() {
                Ok(child) => {
                    println!("PID:{}", std::process::id());
                    println!("DESCENDANT:{}", child.id());
                    let _ = io::stdout().flush();
                    thread::sleep(HOLD);
                    ExitCode::SUCCESS
                }
                Err(_) => ExitCode::from(4),
            }
        }
        "heartbeat" => {
            let path = args.get(1).cloned().unwrap_or_default();
            for _ in 0..HEARTBEAT_TICKS {
                if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
                    let _ = file.write_all(b"x");
                    let _ = file.flush();
                }
                thread::sleep(HEARTBEAT_TICK);
            }
            ExitCode::SUCCESS
        }
        "write" => {
            let Some(path) = args.get(1) else {
                return ExitCode::from(2);
            };
            let text = args.get(2).cloned().unwrap_or_default();
            if std::fs::write(path, text).is_err() {
                return ExitCode::from(5);
            }
            println!("WROTE:{path}");
            let _ = io::stdout().flush();
            ExitCode::SUCCESS
        }
        _ => ExitCode::from(2),
    }
}
