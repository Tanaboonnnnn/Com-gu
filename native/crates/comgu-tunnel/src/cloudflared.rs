//! Cloudflared quick-tunnel launch plan and explicitly owner-started worker.
//!
//! Cloudflared publishes a whole origin, so Core and Desktop share the same
//! public URL with their own paths. The adapter only builds the fixed
//! argument list and recognizes the public trycloudflare origin in provider
//! output. The worker only starts after a trusted local owner supplies the
//! live filtered origin and approved existing helper; no automatic launch.

use std::{
    fmt,
    fs::{self, File},
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crate::target::{LocatedBinary, LoopbackTarget, PublicUrl};

pub const CLOUDFLARED: &str = "cloudflared";
pub const CLOUDFLARED_STARTUP_TIMEOUT_MS: u64 = 45_000;

/// Launch plan for one `cloudflared` quick tunnel. The secret loopback path
/// is kept only to build the public URL; Debug output redacts it.
pub struct CloudflaredLaunchPlan {
    binary: LocatedBinary,
    origin: String,
    host_header: String,
    local_path: String,
}

impl CloudflaredLaunchPlan {
    #[must_use]
    pub fn program(&self) -> &str {
        self.binary.path()
    }

    #[must_use]
    pub fn args(&self) -> Vec<String> {
        vec![
            "tunnel".to_owned(),
            "--no-autoupdate".to_owned(),
            "--url".to_owned(),
            self.origin.clone(),
            "--http-host-header".to_owned(),
            self.host_header.clone(),
        ]
    }

    /// Recognizes the first `https://<label>.trycloudflare.com` origin in a
    /// provider line and appends this surface's secret loopback path.
    #[must_use]
    pub fn public_url_from_line(&self, line: &str) -> Option<PublicUrl> {
        extract_trycloudflare_origin(line)
            .map(|origin| PublicUrl::new(origin, self.local_path.clone()))
    }
}

impl fmt::Debug for CloudflaredLaunchPlan {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("CloudflaredLaunchPlan")
            .field("binary", &self.binary)
            .field("origin", &self.origin)
            .field("host_header", &self.host_header)
            .field("local_path", &"[redacted]")
            .finish()
    }
}

#[must_use]
pub fn plan_cloudflared_tunnel(
    binary: LocatedBinary,
    local_url: &LoopbackTarget,
) -> CloudflaredLaunchPlan {
    CloudflaredLaunchPlan {
        binary,
        origin: local_url.origin(),
        host_header: local_url.host_header(),
        local_path: local_url.path().to_owned(),
    }
}

fn extract_trycloudflare_origin(line: &str) -> Option<String> {
    // The provider prints a table line with a whitespace-delimited URL.
    // Never accept a valid-looking prefix of an attacker-controlled host,
    // explicit port, path, userinfo, query or fragment.
    let mut found: Option<String> = None;
    for word in line.split_ascii_whitespace() {
        let word = word.trim_matches(['|', '"', '\'', '(', ')']);
        let lower = word.to_ascii_lowercase();
        let Some(label) = lower
            .strip_prefix("https://")
            .and_then(|host| host.strip_suffix(".trycloudflare.com"))
        else {
            continue;
        };
        let bytes = label.as_bytes();
        if bytes.is_empty()
            || bytes.len() > 63
            || !bytes[0].is_ascii_alphanumeric()
            || !bytes[bytes.len() - 1].is_ascii_alphanumeric()
            || !bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        {
            continue;
        }
        if found
            .as_ref()
            .is_some_and(|prior| !prior.eq_ignore_ascii_case(word))
        {
            return None;
        }
        found = Some(word.to_owned());
    }
    found
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloudflaredState {
    Starting,
    Ready,
    Unavailable,
    Stopped,
    CleanupUnconfirmed,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloudflaredError {
    InvalidTarget,
    HelperUnavailable,
    OwnerRetired,
    Spawn,
    CleanupUnconfirmed,
}
impl fmt::Display for CloudflaredError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::InvalidTarget => "Cloudflared filtered loopback target refused",
            Self::HelperUnavailable => "Approved local cloudflared executable unavailable",
            Self::OwnerRetired => "Cloudflared owner approval is no longer current",
            Self::Spawn => "Cloudflared helper could not start",
            Self::CleanupUnconfirmed => "Cloudflared helper cleanup unconfirmed",
        })
    }
}
impl std::error::Error for CloudflaredError {}

const MAX_LINE_BYTES: usize = 16_384;
const HEALTH_TIMEOUT: Duration = Duration::from_millis(500);
const READY_FRESH: Duration = Duration::from_secs(5);
const STOP_TIMEOUT: Duration = Duration::from_secs(3);
type Current = Arc<dyn Fn() -> bool + Send + Sync>;

/// Owner-selected, already installed native executable. This is a local
/// confirmation and shape check, not code signing or an installer/downloader.
/// The trusted Core additionally excludes every approved workspace/profile
/// root and verifies the Unix subject ownership before authorizing launch.
fn admitted_binary(program: &str) -> Result<PathBuf, CloudflaredError> {
    let refused = CloudflaredError::HelperUnavailable;
    if !cfg!(any(target_os = "linux", windows)) || program.bytes().any(|b| b.is_ascii_control()) {
        return Err(refused);
    }
    let path = Path::new(program);
    if !path.is_absolute() || program.starts_with(r"\\") || program.starts_with("//") {
        return Err(refused);
    }
    let canonical = fs::canonicalize(path).map_err(|_| refused)?;
    #[cfg(windows)]
    let canonical = PathBuf::from(
        canonical
            .to_str()
            .ok_or(refused)?
            .strip_prefix(r"\\?\")
            .ok_or(refused)?,
    );
    if canonical.as_os_str() != path.as_os_str() {
        return Err(refused);
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(refused)?
        .to_ascii_lowercase();
    #[cfg(windows)]
    let named =
        name == "cloudflared.exe" || (name.starts_with("cloudflared-") && name.ends_with(".exe"));
    #[cfg(not(windows))]
    let named = name == "cloudflared" || name.starts_with("cloudflared-");
    if !named {
        return Err(refused);
    }
    // Check every ancestor of the canonical local path; reject reparse or
    // group/world-writable directories rather than follow an alias/config.
    for (index, item) in path.ancestors().enumerate() {
        let meta = fs::symlink_metadata(item).map_err(|_| refused)?;
        if meta.file_type().is_symlink()
            || (index == 0 && !meta.is_file())
            || (index != 0 && !meta.is_dir())
        {
            return Err(refused);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.mode() & 0o022 != 0 || (index == 0 && meta.mode() & 0o111 == 0) {
                return Err(refused);
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & (0x400 | 0x1000 | 0x40000 | 0x400000) != 0 {
                return Err(refused);
            }
        }
    }
    let mut magic = [0_u8; 4];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .map_err(|_| refused)?;
    if cfg!(windows) && &magic[..2] != b"MZ" || cfg!(target_os = "linux") && &magic != b"\x7fELF" {
        return Err(refused);
    }
    Ok(canonical)
}

#[derive(Default)]
struct Evidence {
    origin: Option<String>,
    metrics: Option<SocketAddr>,
    invalid: bool,
}
impl Evidence {
    fn line(&mut self, line: &str) {
        // Upstream quick-service URL is emitted as its own log-table row,
        // not an arbitrary URL from a warning/error message.
        if line.contains('|')
            && let Some(origin) = extract_trycloudflare_origin(line)
        {
            if self
                .origin
                .as_ref()
                .is_some_and(|old| !old.eq_ignore_ascii_case(&origin))
            {
                self.invalid = true;
            } else {
                self.origin = Some(origin);
            }
        }
        if let Some(after) = line
            .split_once("Starting metrics server on ")
            .map(|(_, after)| after)
        {
            let address = after
                .split_ascii_whitespace()
                .next()
                .and_then(|v| v.trim_matches('"').strip_suffix("/metrics"))
                .and_then(|v| v.parse::<SocketAddr>().ok());
            match address {
                Some(addr) if addr.ip() == std::net::Ipv4Addr::LOCALHOST && addr.port() != 0 => {
                    if self.metrics.is_some_and(|old| old != addr) {
                        self.invalid = true;
                    } else {
                        self.metrics = Some(addr);
                    }
                }
                _ => self.invalid = true,
            }
        }
    }
}
struct Observation {
    status: CloudflaredState,
    public: Option<PublicUrl>,
    ready_at: Option<Instant>,
}
struct Inner {
    child: Mutex<Child>,
    evidence: Mutex<Evidence>,
    clean_eofs: AtomicUsize,
    retired: AtomicBool,
    observation: Mutex<Observation>,
    current: Current,
    desktop: Option<LoopbackTarget>,
}
impl Inner {
    fn observe(&self, status: CloudflaredState, public: Option<PublicUrl>) {
        if let Ok(mut state) = self.observation.lock() {
            if self.retired.load(Ordering::Acquire) && status == CloudflaredState::Ready {
                return;
            }
            state.status = status;
            state.public = public;
            state.ready_at = (status == CloudflaredState::Ready).then(Instant::now);
        }
    }
    fn child_live(&self) -> bool {
        self.child
            .lock()
            .is_ok_and(|mut child| child.try_wait().is_ok_and(|exit| exit.is_none()))
    }
    fn cleanup(&self, deadline: Instant) -> bool {
        // The direct approved cloudflared process, never a process name/PID
        // lookup or a general shell. Its auto-updater is disabled. A child
        // holding a pipe after exit is not affirmative clean shutdown.
        if let Ok(mut child) = self.child.lock() {
            if !matches!(child.try_wait(), Ok(Some(_))) {
                // Even if the status query failed, retry only through the
                // same owned Child handle, never a PID/name lookup.
                let _ = child.kill();
            }
        } else {
            return false;
        }
        loop {
            let reaped = self
                .child
                .lock()
                .is_ok_and(|mut child| child.try_wait().is_ok_and(|exit| exit.is_some()));
            if reaped && self.clean_eofs.load(Ordering::Acquire) == 2 {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Live owner-only observation handle. Clones cannot start or reconfigure a
/// helper. Poll status contains no route paths or provider URL.
#[derive(Clone)]
pub struct CloudflaredHandle {
    inner: Arc<Inner>,
    stop: Sender<()>,
}
impl CloudflaredHandle {
    #[must_use]
    pub fn status(&self) -> CloudflaredState {
        self.inner
            .observation
            .lock()
            .map(|state| {
                if (self.inner.retired.load(Ordering::Acquire)
                    && matches!(
                        state.status,
                        CloudflaredState::Starting | CloudflaredState::Ready
                    ))
                    || (state.status == CloudflaredState::Ready
                        && state.ready_at.is_none_or(|at| at.elapsed() > READY_FRESH))
                {
                    CloudflaredState::Unavailable
                } else {
                    state.status
                }
            })
            .unwrap_or(CloudflaredState::Unavailable)
    }
    #[must_use]
    pub fn public_urls(&self) -> Option<(PublicUrl, Option<PublicUrl>)> {
        if self.inner.retired.load(Ordering::Acquire) || !(self.inner.current)() {
            self.inner.retired.store(true, Ordering::Release);
            let _ = self.stop.send(());
            return None;
        }
        if !self.inner.child_live() {
            return None;
        }
        let state = self.inner.observation.lock().ok()?;
        if self.inner.retired.load(Ordering::Acquire)
            || state.status != CloudflaredState::Ready
            || state.ready_at.is_none_or(|at| at.elapsed() > READY_FRESH)
        {
            return None;
        }
        let core = state.public.clone()?;
        let desktop = self
            .inner
            .desktop
            .as_ref()
            .map(|local| PublicUrl::new(core.origin().to_owned(), local.path().to_owned()));
        Some((core, desktop))
    }
}

pub struct CloudflaredWorker {
    handle: CloudflaredHandle,
    thread: Option<JoinHandle<()>>,
}
impl CloudflaredWorker {
    /// The trusted in-process caller must have explicit fresh native consent
    /// for this generation, an approved helper outside all shared roots, and
    /// a currently bound *filtered* Core/Desktop origin. Never pass the raw
    /// Gemini internal listener or an arbitrary path from an MCP caller.
    pub fn start(
        plan: CloudflaredLaunchPlan,
        desktop: Option<LoopbackTarget>,
        current: Current,
    ) -> Result<Self, CloudflaredError> {
        if !plan.origin.starts_with("http://127.0.0.1:")
            || desktop.as_ref().is_some_and(|target| {
                target.origin() != plan.origin || target.path() == plan.local_path
            })
        {
            return Err(CloudflaredError::InvalidTarget);
        }
        if !current() {
            return Err(CloudflaredError::OwnerRetired);
        }
        let binary = admitted_binary(plan.program())?;
        let mut command = Command::new(&binary);
        // Preserve v4's fixed origin/Host arguments. Explicit empty config
        // overrides discovery of any preexisting named tunnel/ingress and
        // the cleared environment supplies no account, token, or proxy.
        command
            .args(plan.args())
            .args([
                "--config=",
                "--metrics",
                "127.0.0.1:0",
                "--loglevel",
                "info",
            ])
            .env_clear();
        command.current_dir(binary.parent().ok_or(CloudflaredError::HelperUnavailable)?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            for key in ["SystemRoot", "WINDIR"] {
                if let Some(value) = std::env::var_os(key) {
                    command.env(key, value);
                }
            }
        }
        if !current() {
            return Err(CloudflaredError::OwnerRetired);
        }
        Self::spawn(
            command,
            plan,
            desktop,
            current,
            Duration::from_millis(CLOUDFLARED_STARTUP_TIMEOUT_MS),
        )
    }
    fn spawn(
        mut command: Command,
        plan: CloudflaredLaunchPlan,
        desktop: Option<LoopbackTarget>,
        current: Current,
        startup: Duration,
    ) -> Result<Self, CloudflaredError> {
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| CloudflaredError::Spawn)?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let inner = Arc::new(Inner {
            child: Mutex::new(child),
            evidence: Mutex::new(Evidence::default()),
            clean_eofs: AtomicUsize::new(0),
            retired: AtomicBool::new(false),
            observation: Mutex::new(Observation {
                status: CloudflaredState::Starting,
                public: None,
                ready_at: None,
            }),
            current,
            desktop,
        });
        let (tx, rx) = mpsc::channel();
        let readers = stdout.is_some_and(|pipe| spawn_reader(pipe, inner.clone()).is_ok())
            && stderr.is_some_and(|pipe| spawn_reader(pipe, inner.clone()).is_ok());
        let watched = inner.clone();
        let thread = if readers {
            thread::Builder::new()
                .name("comgu-cloudflared-owner".to_owned())
                .spawn(move || supervise(watched, rx, plan, startup))
                .ok()
        } else {
            None
        };
        if thread.is_none() {
            inner.retired.store(true, Ordering::Release);
            return Err(if inner.cleanup(Instant::now() + STOP_TIMEOUT) {
                CloudflaredError::Spawn
            } else {
                CloudflaredError::CleanupUnconfirmed
            });
        }
        Ok(Self {
            handle: CloudflaredHandle { inner, stop: tx },
            thread,
        })
    }
    pub fn handle(&self) -> CloudflaredHandle {
        self.handle.clone()
    }
    pub fn status(&self) -> CloudflaredState {
        self.handle.status()
    }
    pub fn public_urls(&self) -> Option<(PublicUrl, Option<PublicUrl>)> {
        self.handle.public_urls()
    }
    /// Bounded stop of only the owned helper, with actual reap and pipe EOF.
    pub fn stop(&mut self) -> bool {
        self.handle.inner.retired.store(true, Ordering::Release);
        let _ = self.handle.stop.send(());
        let deadline = Instant::now() + STOP_TIMEOUT;
        let reaped = self.handle.inner.cleanup(deadline);
        let finished = if let Some(thread) = self.thread.as_ref() {
            while !thread.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(20));
            }
            thread.is_finished()
        } else {
            true
        };
        let joined = finished
            && self
                .thread
                .take()
                .is_none_or(|thread| thread.join().is_ok());
        let confirmed = reaped && joined;
        self.handle.inner.observe(
            if confirmed {
                CloudflaredState::Stopped
            } else {
                CloudflaredState::CleanupUnconfirmed
            },
            None,
        );
        confirmed
    }
}
impl Drop for CloudflaredWorker {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn spawn_reader<R: Read + Send + 'static>(mut input: R, inner: Arc<Inner>) -> std::io::Result<()> {
    thread::Builder::new()
        .name("comgu-cloudflared-output".into())
        .spawn(move || {
            let mut line = Vec::with_capacity(1024);
            let mut discard = false;
            let mut chunk = [0_u8; 4096];
            loop {
                let count = match input.read(&mut chunk) {
                    Ok(0) => {
                        inner.clean_eofs.fetch_add(1, Ordering::AcqRel);
                        break;
                    }
                    Ok(count) => count,
                    Err(error)
                        if cfg!(windows) && matches!(error.raw_os_error(), Some(109 | 233)) =>
                    {
                        inner.clean_eofs.fetch_add(1, Ordering::AcqRel);
                        break;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        if let Ok(mut evidence) = inner.evidence.lock() {
                            evidence.invalid = true;
                        }
                        break;
                    }
                };
                for byte in &chunk[..count] {
                    if *byte == b'\n' {
                        if !discard
                            && let Ok(text) = std::str::from_utf8(&line)
                            && let Ok(mut evidence) = inner.evidence.lock()
                        {
                            evidence.line(text.trim_end_matches('\r'));
                        }
                        discard = false;
                        line.clear();
                    } else if !discard {
                        if line.len() < MAX_LINE_BYTES {
                            line.push(*byte);
                        } else {
                            discard = true;
                            line.clear();
                        }
                    }
                }
            }
        })
        .map(|_| ())
}
fn ready(addr: SocketAddr) -> bool {
    if addr.ip() != std::net::Ipv4Addr::LOCALHOST || addr.port() == 0 {
        return false;
    }
    let deadline = Instant::now() + HEALTH_TIMEOUT;
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, HEALTH_TIMEOUT) else {
        return false;
    };
    if stream.set_write_timeout(Some(HEALTH_TIMEOUT)).is_err()
        || stream.set_read_timeout(Some(HEALTH_TIMEOUT)).is_err()
    {
        return false;
    }
    if write!(
        stream,
        "GET /ready HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )
    .is_err()
    {
        return false;
    }
    // Local bounded readiness response only; no redirect or provider probe.
    let mut line = [0_u8; 256];
    let mut used = 0;
    while used < line.len() && Instant::now() < deadline {
        let Ok(count) = stream.read(&mut line[used..]) else {
            return false;
        };
        if count == 0 {
            return false;
        }
        used += count;
        if let Some(at) = line[..used].windows(2).position(|v| v == b"\r\n") {
            return line[..at].starts_with(b"HTTP/1.1 200 ")
                || line[..at].starts_with(b"HTTP/1.0 200 ");
        }
    }
    false
}
fn supervise(
    inner: Arc<Inner>,
    stop: Receiver<()>,
    plan: CloudflaredLaunchPlan,
    startup: Duration,
) {
    let start = Instant::now();
    let mut ever_ready = false;
    loop {
        if inner.retired.load(Ordering::Acquire) || !(inner.current)() || !inner.child_live() {
            break;
        }
        let evidence = inner
            .evidence
            .lock()
            .ok()
            .map(|data| (data.invalid, data.origin.clone(), data.metrics));
        let Some((false, origin, metrics)) = evidence else {
            break;
        };
        let public = origin.zip(metrics).and_then(|(origin, addr)| {
            if plan.host_header == addr.to_string() || !ready(addr) {
                return None;
            }
            Some(PublicUrl::new(origin, plan.local_path.clone()))
        });
        if public.is_some() {
            // A single false observation is terminal for this generation,
            // including a loss while the readiness request was in flight.
            if inner.retired.load(Ordering::Acquire) || !(inner.current)() || !inner.child_live() {
                break;
            }
            ever_ready = true;
            inner.observe(CloudflaredState::Ready, public);
        } else if ever_ready {
            inner.observe(CloudflaredState::Unavailable, None);
        } else if start.elapsed() >= startup {
            break;
        }
        match stop.recv_timeout(if ever_ready {
            Duration::from_secs(2)
        } else {
            Duration::from_millis(250)
        }) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    inner.retired.store(true, Ordering::Release);
    inner.observe(CloudflaredState::Unavailable, None);
    if !inner.cleanup(Instant::now() + STOP_TIMEOUT) {
        inner.observe(CloudflaredState::CleanupUnconfirmed, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn public_origin_and_metrics_refuse_prefix_confusion() {
        assert_eq!(
            extract_trycloudflare_origin("INF | https://fixture.trycloudflare.com |"),
            Some("https://fixture.trycloudflare.com".into())
        );
        for line in [
            "https://fixture.trycloudflare.com.evil.test",
            "https://fixture.trycloudflare.com@evil.test",
            "https://fixture.trycloudflare.com:443",
            "https://fixture.trycloudflare.com/path",
            "https://-bad.trycloudflare.com",
            "https://bad-.trycloudflare.com",
            "https://foo.bar.trycloudflare.com",
            "https://fixture.trycloudflare.com?q=1",
        ] {
            assert_eq!(extract_trycloudflare_origin(line), None);
        }
        let mut evidence = Evidence::default();
        evidence.line("INF | https://fixture.trycloudflare.com |");
        evidence.line("INF Starting metrics server on 127.0.0.1:12345/metrics");
        assert!(!evidence.invalid && evidence.origin.is_some() && evidence.metrics.is_some());
        evidence.line("INF | https://other.trycloudflare.com |");
        assert!(evidence.invalid);
        let mut evidence = Evidence::default();
        evidence.line("INF Starting metrics server on 0.0.0.0:12345/metrics");
        assert!(evidence.invalid);
    }

    // The real test binary serves only disposable local readiness data. It
    // never runs a shell, actual cloudflared, or a provider connection.
    #[test]
    #[ignore = "spawned by the synthetic supervised child fixture only"]
    fn synthetic_child_entry() {
        let mode = std::env::var("COMGU_CLOUDFLARED_LOCAL_FIXTURE").expect("fixture marker");
        println!("INF | https://fixture.trycloudflare.com |");
        if mode == "no-ready" {
            std::io::stdout().flush().unwrap();
            thread::sleep(Duration::from_secs(30));
            return;
        }
        assert_eq!(mode, "ready");
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        println!(
            "INF Starting metrics server on {}/metrics",
            listener.local_addr().unwrap()
        );
        std::io::stdout().flush().unwrap();
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                break;
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            let mut request = [0_u8; 1024];
            let read = stream.read(&mut request).unwrap_or(0);
            if request[..read].starts_with(b"GET /ready HTTP/1.1\r\n") {
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        }
    }
    fn fixture(mode: &str, current: Current, startup: Duration) -> CloudflaredWorker {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--ignored",
                "--exact",
                "cloudflared::tests::synthetic_child_entry",
                "--nocapture",
            ])
            .env("COMGU_CLOUDFLARED_LOCAL_FIXTURE", mode);
        let core = LoopbackTarget::parse("http://127.0.0.1:43827/synthetic-core").unwrap();
        let desktop = LoopbackTarget::parse("http://127.0.0.1:43827/synthetic-desktop").unwrap();
        let plan =
            plan_cloudflared_tunnel(LocatedBinary::new("synthetic fixture only").unwrap(), &core);
        CloudflaredWorker::spawn(command, plan, Some(desktop), current, startup).unwrap()
    }
    fn wait_for(worker: &CloudflaredWorker, state: CloudflaredState) {
        let deadline = Instant::now() + Duration::from_secs(6);
        while worker.status() != state && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(worker.status(), state);
    }
    #[test]
    fn worker_ready_only_after_local_health_and_retires_on_owner_loss() {
        let live = Arc::new(AtomicBool::new(true));
        let current = live.clone();
        let mut worker = fixture(
            "ready",
            Arc::new(move || current.load(Ordering::Acquire)),
            Duration::from_secs(4),
        );
        let handle = worker.handle();
        wait_for(&worker, CloudflaredState::Ready);
        let (core, desktop) = handle.public_urls().unwrap();
        assert_eq!(
            core.as_str(),
            "https://fixture.trycloudflare.com/synthetic-core"
        );
        assert_eq!(
            desktop.unwrap().as_str(),
            "https://fixture.trycloudflare.com/synthetic-desktop"
        );
        live.store(false, Ordering::Release);
        assert!(handle.public_urls().is_none());
        live.store(true, Ordering::Release); // sticky old generation refusal
        assert!(handle.public_urls().is_none());
        assert!(worker.stop());
        assert_eq!(handle.status(), CloudflaredState::Stopped);
        assert!(handle.public_urls().is_none());
    }
    #[test]
    fn worker_timeout_does_not_publish_unready_url_or_restart_child() {
        let mut worker = fixture("no-ready", Arc::new(|| true), Duration::from_millis(100));
        wait_for(&worker, CloudflaredState::Unavailable);
        assert!(worker.public_urls().is_none());
        assert!(worker.stop());
    }
}
