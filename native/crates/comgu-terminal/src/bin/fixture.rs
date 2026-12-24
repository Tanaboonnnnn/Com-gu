use std::env;
use std::fs::OpenOptions;
use std::io::{self, BufRead, Write};
use std::process::{Command, ExitCode};
use std::thread;
use std::time::Duration;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(mode) = args.first().map(String::as_str) else {
        return ExitCode::from(2);
    };
    match mode {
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
        "args" => {
            println!("ARGS:{}", args[1..].join("|"));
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
        "sleep" => {
            let millis: u64 = args
                .get(1)
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            thread::sleep(Duration::from_millis(millis));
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
                    println!("DESCENDANT:{}", child.id());
                    let _ = io::stdout().flush();
                    thread::sleep(Duration::from_secs(60));
                    ExitCode::SUCCESS
                }
                Err(_) => ExitCode::from(4),
            }
        }
        "heartbeat" => {
            let path = args.get(1).cloned().unwrap_or_default();
            loop {
                if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
                    let _ = file.write_all(b"x");
                    let _ = file.flush();
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
        "spam" => {
            let stdout = io::stdout();
            let mut out = stdout.lock();
            loop {
                if out.write_all(b"spam\n").is_err() {
                    break;
                }
                let _ = out.flush();
                thread::sleep(Duration::from_millis(10));
            }
            ExitCode::SUCCESS
        }
        _ => ExitCode::from(2),
    }
}
