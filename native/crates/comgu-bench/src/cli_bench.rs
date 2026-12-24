//! CLI process-startup measurement and an in-process control endpoint.

use comgu_local_control::Method;
use comgu_local_control::status_client::StatusReply;
use comgu_local_control::transport;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub struct CliRun {
    pub first_output: Duration,
    pub total: Duration,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub code: Option<i32>,
}

pub fn run_cli(cli: &Path, args: &[&str]) -> Result<CliRun, String> {
    let start = Instant::now();
    let mut child = Command::new(cli)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("spawn {}: {error}", cli.display()))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "missing child stdout".to_owned())?;
    let mut out = Vec::new();
    let mut buffer = [0u8; 4096];
    let mut first_output = None;
    loop {
        let read = stdout
            .read(&mut buffer)
            .map_err(|error| format!("read child stdout: {error}"))?;
        if read == 0 {
            break;
        }
        if first_output.is_none() {
            first_output = Some(start.elapsed());
        }
        out.extend_from_slice(&buffer[..read]);
    }
    let mut err = Vec::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_end(&mut err);
    }
    let status = child
        .wait()
        .map_err(|error| format!("wait for child: {error}"))?;
    let total = start.elapsed();
    Ok(CliRun {
        first_output: first_output.unwrap_or(total),
        total,
        stdout: out,
        stderr: err,
        code: status.code(),
    })
}

pub struct ControlServer {
    profile: PathBuf,
    token: String,
    handle: Option<JoinHandle<()>>,
}

impl ControlServer {
    pub fn start(profile: &Path, token: &str) -> Result<Self, String> {
        let challenge = comgu_local_control::Challenge::from_verified_profile(token)
            .map_err(|_| "invalid control token".to_owned())?;
        let profile_owned = profile.to_path_buf();
        let handle = spawn_server(profile, challenge)?;
        let server = Self {
            profile: profile_owned,
            token: token.to_owned(),
            handle: Some(handle),
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if transport::request(profile, token, Method::Status).is_ok() {
                return Ok(server);
            }
            if Instant::now() >= deadline {
                return Err("control server did not become ready".to_owned());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn stop(mut self) {
        let _ = transport::request(&self.profile, &self.token, Method::Shutdown);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = transport::request(&self.profile, &self.token, Method::Shutdown);
            let _ = handle.join();
        }
    }
}

fn handler(method: Method) -> (StatusReply, bool) {
    match method {
        Method::Status => (StatusReply::LeaseHeldStorageNotOpened, false),
        Method::Shutdown => (StatusReply::LeaseHeldStorageNotOpened, true),
        _ => (StatusReply::Refused, false),
    }
}

#[cfg(unix)]
fn spawn_server(
    profile: &Path,
    challenge: comgu_local_control::Challenge,
) -> Result<JoinHandle<()>, String> {
    let listener = transport::unix::bind_private(profile)
        .map_err(|error| format!("bind control socket: {error:?}"))?;
    Ok(std::thread::spawn(move || {
        transport::unix::serve(&listener, &challenge, handler);
    }))
}

#[cfg(windows)]
fn spawn_server(
    profile: &Path,
    challenge: comgu_local_control::Challenge,
) -> Result<JoinHandle<()>, String> {
    let profile = profile.to_path_buf();
    Ok(std::thread::spawn(move || {
        let _ = transport::windows::serve(&profile, &challenge, handler);
    }))
}

#[cfg(not(any(unix, windows)))]
fn spawn_server(
    _profile: &Path,
    _challenge: comgu_local_control::Challenge,
) -> Result<JoinHandle<()>, String> {
    Err("local control transport is unsupported on this platform".to_owned())
}
