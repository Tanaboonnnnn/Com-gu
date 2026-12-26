//! Foreground-only, owner-bound stock LocalAPI. Opening a bus session gives
//! the mapping a daemon lifetime. After an ambiguous write, a missing mapping
//! is NOT evidence the daemon cannot still apply that write. Retain the
//! listener and watcher for reconciliation; never reset another owner's rules.
//! Based on Tailscale v1.82.0 serve_v2.go, local.go and ipn/backend.go.
use super::tailscale_managed::ManagedError as Fault;
use crate::crypto::digest_hex;
use comgu_tunnel::{
    IssuerKind, LocalApiClient, LocalApiEndpoint, LocalListener, Node, SharedPolicy,
    TailscaleRoute, TailscaleStatus, observe_serve, transport::read_stock_serve_for_owner,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    future::Future,
    io,
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    task::Poll,
    thread,
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
const LIMIT: usize = 64 * 1024;
const TIME: Duration = Duration::from_secs(5);
trait Sock: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Sock for T {}
type Stream = Box<dyn Sock>;
#[cfg(unix)]
async fn stock() -> io::Result<Stream> {
    Ok(Box::new(
        tokio::net::UnixStream::connect("/var/run/tailscale/tailscaled.sock").await?,
    ))
}
#[cfg(windows)]
async fn stock() -> io::Result<Stream> {
    Ok(Box::new(
        tokio::net::windows::named_pipe::ClientOptions::new()
            .open(r"\\.\pipe\ProtectedPrefix\Administrators\Tailscale\tailscaled")?,
    ))
}
async fn line(r: &mut (impl AsyncRead + Unpin), cap: usize) -> Result<Vec<u8>, Fault> {
    let mut bytes = Vec::new();
    while bytes.len() < cap {
        let b = r.read_u8().await.map_err(|_| Fault::Daemon)?;
        bytes.push(b);
        if b == b'\n' {
            if !bytes.ends_with(b"\r\n") {
                return Err(Fault::Daemon);
            }
            bytes.truncate(bytes.len() - 2);
            return Ok(bytes);
        }
    }
    Err(Fault::Daemon)
}
async fn head(r: &mut (impl AsyncRead + Unpin)) -> Result<(u16, bool, Option<usize>), Fault> {
    let first = line(r, 256).await?;
    let first = std::str::from_utf8(&first).map_err(|_| Fault::Daemon)?;
    let mut words = first.split(' ');
    if !matches!(words.next(), Some("HTTP/1.1" | "HTTP/1.0")) {
        return Err(Fault::Daemon);
    }
    let status = words
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or(Fault::Daemon)?;
    let mut chunked = false;
    let mut length = None;
    for _ in 0..32 {
        let bytes = line(r, 1024).await?;
        if bytes.is_empty() {
            return Ok((status, chunked, length));
        }
        let (name, v) = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|s| s.split_once(':'))
            .ok_or(Fault::Daemon)?;
        if name.eq_ignore_ascii_case("Transfer-Encoding") {
            if chunked || length.is_some() || !v.trim().eq_ignore_ascii_case("chunked") {
                return Err(Fault::Daemon);
            }
            chunked = true;
        } else if name.eq_ignore_ascii_case("Content-Length") {
            if length.is_some() || chunked {
                return Err(Fault::Daemon);
            }
            length = Some(v.trim().parse::<usize>().map_err(|_| Fault::Daemon)?)
        } else if name.eq_ignore_ascii_case("Content-Encoding")
            && !v.trim().eq_ignore_ascii_case("identity")
        {
            return Err(Fault::Daemon);
        }
    }
    Err(Fault::Daemon)
}
async fn watch_open() -> Result<(String, BufReader<Stream>), Fault> {
    watch_handshake(stock().await.map_err(|_| Fault::Daemon)?).await
}
async fn watch_handshake(mut stream: Stream) -> Result<(String, BufReader<Stream>), Fault> {
    stream.write_all(b"GET /localapi/v0/watch-ipn-bus?mask=18 HTTP/1.1\r\nHost: local-tailscaled.sock\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n").await.map_err(|_|Fault::Daemon)?;
    let mut rd = BufReader::new(stream);
    if head(&mut rd).await? != (200, true, None) {
        return Err(Fault::Daemon);
    }
    let mut event = Vec::new();
    while event.len() < LIMIT {
        let size = line(&mut rd, 16).await?;
        if size.is_empty() || !size.iter().all(u8::is_ascii_hexdigit) {
            return Err(Fault::Daemon);
        }
        let size =
            usize::from_str_radix(std::str::from_utf8(&size).map_err(|_| Fault::Daemon)?, 16)
                .map_err(|_| Fault::Daemon)?;
        if size == 0 || size > LIMIT - event.len() {
            return Err(Fault::Daemon);
        }
        let from = event.len();
        event.resize(from + size, 0);
        rd.read_exact(&mut event[from..])
            .await
            .map_err(|_| Fault::Daemon)?;
        if !line(&mut rd, 2).await?.is_empty() {
            return Err(Fault::Daemon);
        }
        if let Some(end) = event.iter().position(|&b| b == b'\n') {
            #[derive(Deserialize)]
            struct Init {
                #[serde(rename = "SessionID")]
                id: String,
            }
            let id = serde_json::from_slice::<Init>(&event[..end])
                .map_err(|_| Fault::Daemon)?
                .id;
            if id.len() != 16
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(Fault::Daemon);
            }
            return Ok((id, rd));
        }
    }
    Err(Fault::Daemon)
}
pub(super) struct Watch {
    id: String,
    live: Arc<AtomicBool>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    finished: mpsc::Receiver<()>,
}
impl Watch {
    fn start() -> Result<Self, Fault> {
        let (tx, rx) = mpsc::sync_channel(1);
        let (stop, end) = tokio::sync::oneshot::channel();
        let (done, finished) = mpsc::sync_channel(1);
        let live = Arc::new(AtomicBool::new(false));
        let mark = live.clone();
        thread::Builder::new()
            .name("comgu-tailscale-lease".into())
            .spawn(move || {
                let run = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                if let Ok(rt) = run {
                    rt.block_on(async move {
                        let Ok(Ok((id, mut rd))) = tokio::time::timeout(TIME, watch_open()).await
                        else {
                            return;
                        };
                        mark.store(true, Ordering::Release);
                        struct Retire(Arc<AtomicBool>);
                        impl Drop for Retire {
                            fn drop(&mut self) {
                                self.0.store(false, Ordering::Release)
                            }
                        }
                        let _guard = Retire(mark);
                        if tx.send(id).is_err() {
                            return;
                        }
                        let mut end = Box::pin(end);
                        let mut drain = Box::pin(async move {
                            let mut buf = [0; 2048];
                            loop {
                                match rd.read(&mut buf).await {
                                    Ok(0) | Err(_) => break,
                                    Ok(_) => {}
                                }
                            }
                        });
                        std::future::poll_fn(move |cx| {
                            if end.as_mut().poll(cx).is_ready()
                                || drain.as_mut().poll(cx).is_ready()
                            {
                                Poll::Ready(())
                            } else {
                                Poll::Pending
                            }
                        })
                        .await;
                    });
                }
                let _ = done.send(());
            })
            .map_err(|_| Fault::Daemon)?;
        let id = rx
            .recv_timeout(TIME + Duration::from_secs(1))
            .map_err(|_| Fault::Daemon)?;
        Ok(Self {
            id,
            live,
            stop: Some(stop),
            finished,
        })
    }
    fn close(&mut self) -> Result<(), Fault> {
        self.live.store(false, Ordering::Release);
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
            self.finished
                .recv_timeout(TIME + Duration::from_millis(100))
                .map_err(|_| Fault::Cleanup)?;
        }
        Ok(())
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

struct Selection {
    issuer: String,
    port: u16,
    public: u16,
    host: String,
}
impl Selection {
    fn target(&self) -> Value {
        let base = format!("http://127.0.0.1:{}", self.port);
        let site = if self.public == 443 {
            json!({ "Handlers":{
                "/comgu":{"Proxy":base},
                "/.well-known/oauth-protected-resource/comgu/mcp":{"Proxy":format!("{base}/.well-known/oauth-protected-resource/mcp")},
                "/.well-known/oauth-authorization-server/comgu":{"Proxy":format!("{base}/.well-known/oauth-authorization-server")}
            }})
        } else {
            json!({"Handlers":{"/":{"Proxy":base}}})
        };
        let port = self.public.to_string();
        let hostport = format!("{}:{}", self.host, self.public);
        json!({"TCP":{(port):{"HTTPS":true}},"Web":{(hostport.clone()):site},"AllowFunnel":{(hostport):true}})
    }
    fn free(&self, raw: &[u8], cfg: &Value) -> Result<(), Fault> {
        let status = LocalApiClient::new(LocalApiEndpoint::production_default())
            .status()
            .map_err(|_| Fault::Daemon)?;
        self.free_with_status(raw, cfg, &status)
    }
    fn free_with_status(
        &self,
        raw: &[u8],
        cfg: &Value,
        status: &comgu_tunnel::transport::LocalApiStatus,
    ) -> Result<(), Fault> {
        if !matches!(status.node_for_owner_preflight(),Node::Running{dns_name,..} if dns_name.trim_end_matches('.').eq_ignore_ascii_case(&self.host))
            || status.funnel_policy(self.public) != SharedPolicy::Allows443
        {
            return Err(Fault::Policy);
        }
        if observe_serve(raw, &self.issuer, self.port)
            .map_err(|_| Fault::Conflict)?
            .classify(
                status.node_for_owner_preflight(),
                LocalListener::OwnedCurrent,
            )
            != (TailscaleStatus::NeedsVerification {
                mapped: false,
                foreground: false,
            })
        {
            return Err(Fault::Conflict);
        }
        // Foreground owns the entire port, not individual mount paths.
        // Even a compatible unrelated public site on it is a refusal.
        let selected = self.public.to_string();
        let suffix = format!(":{selected}");
        let occupies = |c: &Value| {
            c.get("TCP").and_then(|v| v.get(&selected)).is_some()
                || ["Web", "AllowFunnel"].iter().any(|k| {
                    c.get(*k)
                        .and_then(Value::as_object)
                        .is_some_and(|m| m.keys().any(|key| key.ends_with(&suffix)))
                })
        };
        if occupies(cfg)
            || cfg
                .get("Foreground")
                .and_then(Value::as_object)
                .is_some_and(|f| f.values().any(occupies))
        {
            return Err(Fault::Conflict);
        }
        Ok(())
    }
}

fn snapshot() -> Result<(Vec<u8>, String), Fault> {
    let s = read_stock_serve_for_owner().map_err(|_| Fault::Daemon)?;
    if digest_hex(s.body()) != s.etag() {
        return Err(Fault::Daemon);
    }
    Ok((s.body().to_vec(), s.etag().into()))
}
async fn commit(tag: &str, body: &[u8]) -> Result<(), Fault> {
    commit_on(stock().await.map_err(|_| Fault::Daemon)?, tag, body).await
}
async fn commit_on(mut s: Stream, tag: &str, body: &[u8]) -> Result<(), Fault> {
    if tag.len() != 64
        || !tag
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || body.len() > comgu_tunnel::MAX_SERVE_INPUT_BYTES
    {
        return Err(Fault::Daemon);
    }
    let header = format!(
        "POST /localapi/v0/serve-config HTTP/1.1\r\nHost: local-tailscaled.sock\r\nContent-Type: application/json\r\nIf-Match: {tag}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(header.as_bytes())
        .await
        .map_err(|_| Fault::Ambiguous)?;
    s.write_all(body).await.map_err(|_| Fault::Ambiguous)?;
    let mut rd = BufReader::new(s);
    let (status, chunked, len) = head(&mut rd).await.map_err(|_| Fault::Ambiguous)?;
    if matches!(status, 401 | 403) {
        return Err(Fault::Permission);
    }
    if status == 412 {
        return Err(Fault::Conflict);
    }
    if status != 200 || chunked || len.is_some_and(|n| n != 0) {
        return Err(Fault::Ambiguous);
    }
    let mut one = [0];
    if rd.read(&mut one).await.map_err(|_| Fault::Ambiguous)? != 0 {
        return Err(Fault::Ambiguous);
    }
    Ok(())
}

// Bound resource use even across profiles: this process may hold exactly one
// native managed owner or quarantine. Passive observer remains independent.
static CLAIMED: AtomicBool = AtomicBool::new(false);
static QUARANTINE: std::sync::Mutex<Option<Pending>> = std::sync::Mutex::new(None);
struct Slot;
impl Slot {
    fn take() -> Result<Self, Fault> {
        // A later explicit setup may re-observe a late commit. No autonomous
        // background writer, no repeated POST, no timer that drops the socket.
        {
            let mut guard = QUARANTINE.try_lock().map_err(|_| Fault::Cleanup)?;
            if let Some(p) = guard.as_mut() {
                if !p.resolve() {
                    return Err(Fault::Cleanup);
                }
                guard.take();
            }
        }
        CLAIMED
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Fault::Conflict)?;
        Ok(Self)
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        CLAIMED.store(false, Ordering::Release);
    }
}
struct Pending {
    watch: Watch,
    selection: Arc<Selection>,
    acknowledged: bool,
    // Keep the address unavailable to unrelated local applications until the
    // exact acknowledged generation is gone, even after the HTTP server stops.
    _socket: TcpListener,
    _slot: Slot,
}
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Observed {
    Exact,
    Absent,
    Unknown,
}
fn read_owned(sel: &Selection, id: &str) -> Observed {
    let Ok((raw, _)) = snapshot() else {
        return Observed::Unknown;
    };
    if observe_serve(&raw, &sel.issuer, sel.port).is_err() {
        return Observed::Unknown;
    }
    let Ok(cfg) = serde_json::from_slice::<Value>(&raw) else {
        return Observed::Unknown;
    };
    match cfg.get("Foreground").and_then(|f| f.get(id)) {
        Some(member) if member == &sel.target() => Observed::Exact,
        None => Observed::Absent,
        _ => Observed::Unknown,
    }
}
fn reconcile(
    acknowledged: &mut bool,
    mut observe: impl FnMut() -> Observed,
    close: impl FnOnce() -> bool,
    pause: impl Fn(),
) -> bool {
    if !*acknowledged {
        for i in 0..3 {
            if observe() == Observed::Exact {
                *acknowledged = true;
                break;
            }
            if i < 2 {
                pause()
            }
        }
        // Absence can precede delayed application, even when other unrelated
        // configuration changed. Do not release the watch or listening socket.
        if !*acknowledged {
            return false;
        }
    }
    if !close() {
        return false;
    }
    for i in 0..4 {
        if observe() == Observed::Absent {
            return true;
        }
        if i < 3 {
            pause()
        }
    }
    false
}
impl Pending {
    fn resolve(&mut self) -> bool {
        let id = self.watch.id.clone();
        let selection = self.selection.clone();
        reconcile(
            &mut self.acknowledged,
            || read_owned(&selection, &id),
            || self.watch.close().is_ok(),
            || thread::sleep(Duration::from_millis(75)),
        )
    }
}
pub(super) struct Session {
    pending: Option<Pending>,
}
impl Session {
    pub(super) fn open(
        root: &str,
        issuer: &str,
        socket: &TcpListener,
        current: &(impl Fn() -> bool + ?Sized),
    ) -> Result<Self, Fault> {
        if !current() {
            return Err(Fault::Revoked);
        }
        let addr = socket.local_addr().map_err(|_| Fault::Invalid)?;
        if addr.ip() != std::net::Ipv4Addr::LOCALHOST {
            return Err(Fault::Invalid);
        }
        let route = TailscaleRoute::parse(root, issuer, addr.port()).map_err(|_| Fault::Invalid)?;
        let public = match route.issuer_kind() {
            IssuerKind::TailscaleDedicated8443 => 8443,
            IssuerKind::TailscaleDedicated10000 => 10000,
            IssuerKind::TailscaleShared443 => 443,
            _ => return Err(Fault::Invalid),
        };
        let host = url::Url::parse(issuer)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .ok_or(Fault::Invalid)?;
        let sel = Arc::new(Selection {
            issuer: issuer.into(),
            port: addr.port(),
            public,
            host,
        });
        let slot = Slot::take()?;
        let held = socket.try_clone().map_err(|_| Fault::Invalid)?;
        let watch = Watch::start()?;
        let (raw, tag) = snapshot()?;
        let mut cfg: Value = serde_json::from_slice(&raw).map_err(|_| Fault::Conflict)?;
        sel.free(&raw, &cfg)?;
        if cfg.is_null() {
            cfg = json!({})
        }
        if cfg.get("Foreground").is_none() {
            cfg["Foreground"] = json!({});
        }
        if cfg["Foreground"]
            .as_object_mut()
            .ok_or(Fault::Conflict)?
            .insert(watch.id.clone(), sel.target())
            .is_some()
        {
            return Err(Fault::Conflict);
        }
        let body = serde_json::to_vec(&cfg).map_err(|_| Fault::Daemon)?;
        if !watch.live.load(Ordering::Acquire) || !current() {
            return Err(Fault::Revoked);
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Fault::Daemon)?;
        // Install the cleanup owner *before* issuing a possibly effectful POST.
        let mut session = Self {
            pending: Some(Pending {
                watch,
                selection: sel,
                acknowledged: false,
                _socket: held,
                _slot: slot,
            }),
        };
        let outcome = rt.block_on(async {
            tokio::time::timeout(TIME, commit(&tag, &body))
                .await
                .map_err(|_| Fault::Ambiguous)?
        });
        match outcome {
            Ok(()) => {
                if let Some(p) = session.pending.as_mut() {
                    p.acknowledged = true;
                }
            }
            Err(Fault::Ambiguous) => {
                session.close_inner()?;
                return Err(Fault::Ambiguous);
            }
            Err(err) => {
                session.pending.take();
                return Err(err);
            } // no request, definite refusal/412
        }
        if !session.predicate()() || !current() {
            session.close_inner()?;
            return Err(Fault::Ambiguous);
        }
        Ok(session)
    }
    pub(super) fn predicate(&self) -> Arc<dyn Fn() -> bool + Send + Sync> {
        let Some(p) = &self.pending else {
            return Arc::new(|| false);
        };
        let id = p.watch.id.clone();
        let live = p.watch.live.clone();
        let sel = p.selection.clone();
        Arc::new(move || {
            if !live.load(Ordering::Acquire) {
                return false;
            }
            let Ok((raw, _)) = snapshot() else {
                return false;
            };
            if observe_serve(&raw, &sel.issuer, sel.port).is_err() {
                return false;
            }
            let Ok(mut cfg) = serde_json::from_slice::<Value>(&raw) else {
                return false;
            };
            if cfg
                .get_mut("Foreground")
                .and_then(Value::as_object_mut)
                .and_then(|m| m.remove(&id))
                != Some(sel.target())
            {
                return false;
            }
            serde_json::to_vec(&cfg).is_ok_and(|rest| sel.free(&rest, &cfg).is_ok())
                && live.load(Ordering::Acquire)
        })
    }
    pub(super) fn close(mut self) -> Result<(), Fault> {
        self.close_inner()
    }
    fn close_inner(&mut self) -> Result<(), Fault> {
        let Some(mut p) = self.pending.take() else {
            return Ok(());
        };
        if p.resolve() {
            return Ok(());
        }
        // Slot::take prevents two owners (including concurrent onboarding)
        // from ever reaching this point at once. Quarantine has no listener
        // handler; it only keeps the loopback address from being reassigned.
        let mut q = QUARANTINE
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        *q = Some(p);
        Err(Fault::Cleanup)
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.close_inner();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }
    // Duplex streams only. No tailscaled, stock socket or live URL in these tests.
    async fn fixture(reply: Vec<u8>) -> (Stream, tokio::task::JoinHandle<Vec<u8>>) {
        let (a, mut b) = tokio::io::duplex(4096);
        let peer = tokio::spawn(async move {
            let mut requested = Vec::new();
            while !requested.ends_with(b"\r\n\r\n") && requested.len() < 2048 {
                requested.push(b.read_u8().await.unwrap());
            }
            if requested.starts_with(b"POST") {
                let n = std::str::from_utf8(&requested)
                    .unwrap()
                    .lines()
                    .find_map(|s| s.strip_prefix("Content-Length: "))
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                let offset = requested.len();
                requested.resize(offset + n, 0);
                b.read_exact(&mut requested[offset..]).await.unwrap();
            }
            b.write_all(&reply).await.unwrap();
            b.shutdown().await.unwrap();
            requested
        });
        (Box::new(a), peer)
    }
    fn chunk(bytes: &[u8], v: &mut Vec<u8>) {
        v.extend(format!("{:x}\r\n", bytes.len()).as_bytes());
        v.extend(bytes);
        v.extend(b"\r\n");
    }
    #[test]
    fn stock_watch_accepts_only_bounded_session_event_and_fixed_private_key_free_mask() {
        run(async {
            for (value, valid) in [
                ("{\"SessionID\":\"deadbeef12345678\"}\n", true),
                ("{\"SessionID\":\"x\"}\n", false),
                ("{\"SessionID\":\"../unsafe\"}\n", false),
                (
                    "{\"SessionID\":\"aabbccddee112233\",\"SessionID\":\"deadbeef12345678\"}\n",
                    false,
                ),
                ("{\"SessionID\":\"DEADBEEF12345678\"}\n", false),
            ] {
                let mut response =
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
                chunk(&value.as_bytes()[..5], &mut response);
                chunk(&value.as_bytes()[5..], &mut response);
                let (s, peer) = fixture(response).await;
                let actual = watch_handshake(s).await;
                if valid {
                    assert_eq!(actual.unwrap().0, "deadbeef12345678");
                } else {
                    assert!(actual.is_err())
                }
                let request = String::from_utf8(peer.await.unwrap()).unwrap();
                assert!(request.starts_with("GET /localapi/v0/watch-ipn-bus?mask=18 HTTP/1.1\r\n"));
            }
        });
    }
    #[test]
    fn daemon_post_requires_conditional_header_and_unknown_ack_is_never_success() {
        run(async {
            for (response, expected) in [
                ("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n", Ok(())),
                (
                    "HTTP/1.1 412 Precondition Failed\r\nContent-Length: 0\r\n\r\n",
                    Err(Fault::Conflict),
                ),
                (
                    "HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\nx",
                    Err(Fault::Ambiguous),
                ),
                (
                    "HTTP/1.1 500 Error\r\nContent-Length: 0\r\n\r\n",
                    Err(Fault::Ambiguous),
                ),
            ] {
                let (s, peer) = fixture(response.as_bytes().to_vec()).await;
                let digest = "ab".repeat(32);
                assert_eq!(commit_on(s, &digest, b"{}").await, expected);
                let request = String::from_utf8(peer.await.unwrap()).unwrap();
                assert!(request.starts_with("POST /localapi/v0/serve-config HTTP/1.1\r\n"));
                assert_eq!(
                    request.matches(&format!("If-Match: {digest}\r\n")).count(),
                    1
                );
                assert!(request.ends_with("\r\n\r\n{}"));
            }
        })
    }
    #[test]
    fn foreground_exclusivity_refuses_existing_websites_and_preserves_other_ports() {
        let s = Selection {
            issuer: "https://node.tail.ts.net/comgu".into(),
            host: "node.tail.ts.net".into(),
            public: 443,
            port: 45123,
        };
        let status=comgu_tunnel::transport::LocalApiStatus::parse(br#"{"BackendState":"Running","Self":{"Online":true,"DNSName":"node.tail.ts.net.","Capabilities":["https","funnel","https://tailscale.com/cap/funnel-ports?ports=443,8443,10000"]}}"#).unwrap();
        for (config, result) in [
            (Value::Null, Ok(())),
            (json!({}), Ok(())),
            (json!({"TCP":{"8443":{"HTTPS":true}}}), Ok(())),
            (json!({"TCP":{"443":{"HTTPS":true}}}), Err(Fault::Conflict)),
            (
                json!({"Foreground":{"deadbeef12345678":s.target()}}),
                Err(Fault::Conflict),
            ),
            (
                json!({"ForeignUnsupported":{"one":true}}),
                Err(Fault::Conflict),
            ),
        ] {
            assert_eq!(
                s.free_with_status(&serde_json::to_vec(&config).unwrap(), &config, &status),
                result,
                "{config}"
            );
        }
        let target = s.target();
        assert_eq!(
            target["Web"]["node.tail.ts.net:443"]["Handlers"]
                .as_object()
                .unwrap()
                .len(),
            3
        );
    }

    #[test]
    fn delayed_post_never_releases_held_port_on_absence_alone() {
        use std::cell::{Cell, RefCell};
        let holder = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = holder.local_addr().unwrap();
        let close_called = Cell::new(false);
        let mut ack = false;
        assert!(!reconcile(
            &mut ack,
            || Observed::Absent,
            || {
                close_called.set(true);
                true
            },
            || {}
        ));
        assert!(!ack && !close_called.get());
        // A later explicit attempt sees the late owned mapping, closes the
        // watch first, and still retains the port if removal is not confirmed.
        let queue = RefCell::new(
            [
                Observed::Exact,
                Observed::Exact,
                Observed::Unknown,
                Observed::Unknown,
                Observed::Exact,
            ]
            .into_iter(),
        );
        assert!(!reconcile(
            &mut ack,
            || queue.borrow_mut().next().unwrap(),
            || {
                close_called.set(true);
                true
            },
            || {}
        ));
        assert!(ack && close_called.get());
        assert!(TcpListener::bind(addr).is_err());
        assert!(reconcile(&mut ack, || Observed::Absent, || true, || {}));
        drop(holder);
        assert!(TcpListener::bind(addr).is_ok());
    }
}
