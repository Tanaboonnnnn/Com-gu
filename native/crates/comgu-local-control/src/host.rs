//! One authenticated local-control host loop and the host `Dispatch` seam.
//!
//! `ControlHost` owns the local-control wire: it reads one bounded frame,
//! checks the token, parses the method, refuses invalid frames and unserved
//! methods, dispatches one `Request` to a host adapter and writes the exact
//! bounded reply. A host implements `Dispatch` and supplies its already bound
//! endpoint; it never handles framing, authentication or reply writing.

use crate::status_client::StatusReply;
use crate::{Challenge, Reply, Request, read_request};
use std::io::{BufRead, Write};
use std::time::Duration;

/// Deadline for one bounded status health probe.
pub const HEALTH_TIMEOUT: Duration = Duration::from_secs(1);

/// The outcome of dispatching one authenticated request: the exact wire bytes
/// to write and whether the host loop must stop after writing them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostReply {
    body: Vec<u8>,
    stop: bool,
}

impl HostReply {
    /// One typed wire reply; serving continues.
    pub fn from_reply(reply: Reply) -> Self {
        Self {
            body: reply.wire_bytes(),
            stop: false,
        }
    }

    /// One exact status reply; serving continues.
    pub fn from_status(reply: StatusReply) -> Self {
        Self {
            body: reply.wire_bytes().to_vec(),
            stop: false,
        }
    }

    /// The additive versioned health receipt; serving continues. An invalid
    /// version falls back to the exact unversioned health receipt.
    pub fn status_with_version(version: &str) -> Self {
        Self {
            body: crate::status_client::encode_status_version_reply(version),
            stop: false,
        }
    }

    /// The exact status reply for one bounded health observation; serving
    /// continues. Only `true` yields the health receipt, anything else is
    /// refused.
    pub fn health(healthy: bool) -> Self {
        Self::from_status(if healthy {
            StatusReply::LeaseHeldStorageNotOpened
        } else {
            StatusReply::Refused
        })
    }

    /// Stop the host loop after writing this reply.
    pub fn stop(self) -> Self {
        Self { stop: true, ..self }
    }

    /// The exact wire bytes to write, including the trailing LF.
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// Whether the host loop must stop after writing this reply.
    pub fn stops(&self) -> bool {
        self.stop
    }
}

/// A host adapter's answer to one authenticated request.
pub trait Dispatch {
    fn handle(&mut self, request: Request) -> HostReply;
}

impl<F: FnMut(Request) -> HostReply> Dispatch for F {
    fn handle(&mut self, request: Request) -> HostReply {
        self(request)
    }
}

/// One authenticated host loop over a local control endpoint.
///
/// A `ControlHost` borrows the challenge for the profile it serves and owns
/// the adapter's `Dispatch`. Each exchange reads at most one bounded frame,
/// dispatches one valid request (or refuses the frame), writes exactly one
/// reply and leaves closing to the transport.
pub struct ControlHost<'a, D> {
    challenge: &'a Challenge,
    dispatch: D,
}

impl<'a, D: Dispatch> ControlHost<'a, D> {
    pub fn new(challenge: &'a Challenge, dispatch: D) -> Self {
        Self {
            challenge,
            dispatch,
        }
    }

    /// Read one bounded frame, dispatch it and write the exact reply.
    /// Returns `true` when the dispatch asked the host loop to stop.
    pub fn exchange(&mut self, reader: &mut impl BufRead, writer: &mut impl Write) -> bool {
        let reply = self.reply_for(reader);
        let _ = writer.write_all(reply.body());
        let _ = writer.flush();
        reply.stops()
    }

    fn reply_for(&mut self, reader: &mut impl BufRead) -> HostReply {
        match read_request(reader, self.challenge) {
            Ok(request) => self.dispatch.handle(request),
            Err(_) => HostReply::from_status(StatusReply::Refused),
        }
    }
}

#[cfg(unix)]
mod unix {
    use super::{ControlHost, Dispatch};
    use crate::transport::IO_TIMEOUT;
    use std::io::{self, BufReader};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::thread;
    use std::time::Duration;

    const ACCEPT_POLL: Duration = Duration::from_millis(25);

    impl<D: Dispatch> ControlHost<'_, D> {
        /// Serve authenticated requests on an already bound private socket
        /// until a dispatch returns stop or the listener fails. Returns true
        /// only when the loop stopped because a dispatch asked to stop.
        pub fn serve_unix(mut self, listener: &UnixListener) -> bool {
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if self.serve_stream(stream) {
                            return true;
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(ACCEPT_POLL);
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => return false,
                }
            }
        }

        fn serve_stream(&mut self, stream: UnixStream) -> bool {
            if !peer_is_owner(&stream) {
                return false;
            }
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
            let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
            let Ok(mut writer) = stream.try_clone() else {
                return false;
            };
            let mut reader = BufReader::new(stream);
            self.exchange(&mut reader, &mut writer)
        }
    }

    fn peer_is_owner(stream: &UnixStream) -> bool {
        #[cfg(target_os = "linux")]
        {
            match rustix::net::sockopt::socket_peercred(stream) {
                Ok(credentials) => credentials.uid.as_raw() == rustix::process::geteuid().as_raw(),
                Err(_) => false,
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            // Non-Linux Unix has no SO_PEERCRED in this workspace's safe API.
            // The 0700 profile directory and 0600 socket/token modes remain the
            // boundary; the caller still has to present the exact token.
            let _ = stream;
            true
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::{ControlHost, Dispatch};
    use crate::FRAME_LIMIT;
    use crate::transport::{IO_TIMEOUT, TransportError};
    use std::io::{BufReader, Cursor};
    use std::path::Path;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use tokio::time::timeout;

    impl<D: Dispatch> ControlHost<'_, D> {
        /// Serve authenticated requests over one private local named pipe
        /// until a dispatch returns stop or the pipe fails.
        pub fn serve_windows(self, profile: &Path) -> Result<(), TransportError> {
            self.serve_windows_with_ready(profile, || {})
        }

        /// Signal the local owner only when the first exclusive pipe
        /// instance has actually been created. Never signal on bind failure.
        pub fn serve_windows_with_ready(
            self,
            profile: &Path,
            ready: impl FnOnce(),
        ) -> Result<(), TransportError> {
            let name = crate::transport::windows::pipe_name(profile);
            let runtime =
                crate::transport::windows::runtime().map_err(|_| TransportError::Unavailable)?;
            runtime.block_on(serve_pipe(self, &name, ready))
        }

        async fn serve_connection(&mut self, mut pipe: NamedPipeServer) -> bool {
            let frame = match timeout(IO_TIMEOUT, read_frame(&mut pipe)).await {
                Ok(Ok(frame)) => frame,
                _ => Vec::new(),
            };
            let mut reader = BufReader::new(Cursor::new(frame.as_slice()));
            let reply = self.reply_for(&mut reader);
            let _ = timeout(IO_TIMEOUT, async {
                pipe.write_all(reply.body()).await?;
                pipe.flush().await
            })
            .await;
            reply.stops()
        }
    }

    async fn serve_pipe<D: Dispatch>(
        mut host: ControlHost<'_, D>,
        name: &str,
        ready: impl FnOnce(),
    ) -> Result<(), TransportError> {
        let mut server = ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(name)
            .map_err(|_| TransportError::Unavailable)?;
        ready();
        loop {
            server
                .connect()
                .await
                .map_err(|_| TransportError::Unavailable)?;
            let connected = server;
            server = ServerOptions::new()
                .reject_remote_clients(true)
                .create(name)
                .map_err(|_| TransportError::Unavailable)?;
            if host.serve_connection(connected).await {
                return Ok(());
            }
        }
    }

    async fn read_frame(pipe: &mut NamedPipeServer) -> std::io::Result<Vec<u8>> {
        let mut frame = Vec::with_capacity(256);
        let mut chunk = [0_u8; 512];
        loop {
            if frame.len() >= FRAME_LIMIT {
                return Ok(frame);
            }
            let want = (FRAME_LIMIT - frame.len()).min(chunk.len());
            let read = pipe.read(&mut chunk[..want]).await?;
            if read == 0 {
                return Ok(frame);
            }
            frame.extend_from_slice(&chunk[..read]);
            if frame.contains(&b'\n') {
                return Ok(frame);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::{ACTIVITY_PAGE_LIMIT, ActivityError, ActivityListData};
    use crate::status_client::write_request_with_id;
    use crate::{FRAME_LIMIT, Method};
    use std::io::{BufReader, Cursor};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const WRONG: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
    const HEALTH: &[u8] =
        b"{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\"}}\n";
    const REFUSAL: &[u8] = b"{\"ok\":false,\"error\":\"Control request denied\"}\n";
    const EMPTY_LIST: &[u8] =
        b"{\"ok\":true,\"data\":{\"running\":[],\"history\":[],\"limit\":100,\"truncated\":false}}\n";

    struct Recording {
        seen: Vec<Request>,
        stop_on: Option<Method>,
    }

    impl Recording {
        fn new(stop_on: Option<Method>) -> Self {
            Self {
                seen: Vec::new(),
                stop_on,
            }
        }
    }

    impl Dispatch for Recording {
        fn handle(&mut self, request: Request) -> HostReply {
            let stop = self.stop_on == Some(request.method);
            self.seen.push(request.clone());
            let reply = match request.method {
                Method::Status => HostReply::health(true),
                Method::Shutdown => HostReply::from_status(StatusReply::LeaseHeldStorageNotOpened),
                Method::ActivityList => {
                    HostReply::from_reply(Reply::ActivityList(ActivityListData {
                        running: Vec::new(),
                        history: Vec::new(),
                        limit: ACTIVITY_PAGE_LIMIT,
                        truncated: false,
                    }))
                }
                Method::ActivityDetail => {
                    HostReply::from_reply(Reply::ActivityError(ActivityError::NotFound))
                }
                _ => HostReply::from_status(StatusReply::Refused),
            };
            if stop { reply.stop() } else { reply }
        }
    }

    fn challenge() -> Challenge {
        Challenge::from_verified_profile(TOKEN).unwrap()
    }

    fn frame(method: Method) -> Vec<u8> {
        let mut frame = Vec::new();
        let id = (method == Method::ActivityDetail).then_some("job-12");
        write_request_with_id(TOKEN, method, id, &mut frame).unwrap();
        frame
    }

    fn refused(frame: &[u8]) {
        let challenge = challenge();
        let mut host = ControlHost::new(&challenge, Recording::new(None));
        let mut writer = Vec::new();
        let mut reader = BufReader::new(Cursor::new(frame));
        assert!(!host.exchange(&mut reader, &mut writer));
        assert_eq!(writer, REFUSAL);
        assert!(host.dispatch.seen.is_empty());
    }

    #[test]
    fn every_wire_method_reaches_dispatch_once_with_its_bounded_id() {
        let challenge = challenge();
        let mut host = ControlHost::new(&challenge, Recording::new(None));
        let methods = [
            Method::Status,
            Method::Connect,
            Method::Disconnect,
            Method::Shutdown,
            Method::Reload,
            Method::ActivityList,
            Method::ActivityDetail,
            Method::ToolsState,
            Method::ConnectionsState,
            Method::SettingsSummary,
        ];
        for method in methods {
            let mut writer = Vec::new();
            let mut reader = BufReader::new(Cursor::new(frame(method)));
            assert!(!host.exchange(&mut reader, &mut writer), "{method:?}");
            assert!(!writer.is_empty(), "{method:?}");
        }
        let expected: Vec<Request> = methods
            .iter()
            .map(|method| {
                if *method == Method::ActivityDetail {
                    Request::activity_detail("job-12")
                } else {
                    Request::new(*method)
                }
            })
            .collect();
        assert_eq!(host.dispatch.seen, expected);
    }

    #[test]
    fn replies_are_written_byte_identically_and_only_dispatch_stops_the_loop() {
        let challenge = challenge();
        let mut host = ControlHost::new(&challenge, Recording::new(Some(Method::Shutdown)));
        let mut exchange = |method: Method| {
            let mut writer = Vec::new();
            let mut reader = BufReader::new(Cursor::new(frame(method)));
            let stop = host.exchange(&mut reader, &mut writer);
            (writer, stop)
        };
        assert_eq!(exchange(Method::Status), (HEALTH.to_vec(), false));
        assert_eq!(exchange(Method::ActivityList), (EMPTY_LIST.to_vec(), false));
        assert_eq!(
            exchange(Method::ActivityDetail),
            (
                b"{\"ok\":false,\"error\":\"job not found\"}\n".to_vec(),
                false
            )
        );
        assert_eq!(exchange(Method::Connect), (REFUSAL.to_vec(), false));
        assert_eq!(exchange(Method::Shutdown), (HEALTH.to_vec(), true));
    }

    #[test]
    fn unauthenticated_malformed_oversize_and_unknown_frames_are_refused() {
        let mut oversize = format!("{{\"token\":\"{TOKEN}\",\"method\":\"reload\",\"p\":\"");
        let end = "\"}\n";
        oversize.push_str(&" ".repeat(FRAME_LIMIT + 1 - oversize.len() - end.len()));
        oversize.push_str(end);
        assert_eq!(oversize.len(), FRAME_LIMIT + 1);
        let frames = [
            format!("{{\"token\":\"{WRONG}\",\"method\":\"status\"}}\n"),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"other\"}}\n"),
            format!("[\"{TOKEN}\",\"status\"]\n"),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"status\"}}"),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"status\",\"method\":\"shutdown\"}}\n"),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"activity.detail\"}}\n"),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"activity.list\",\"id\":\"job-1\"}}\n"),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"status\",\"id\":\"job-1\"}}\n"),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"activity.detail\",\"id\":\"bad id\"}}\n"),
            format!("{{\"token\":\"{WRONG}\",\"method\":\"tools.state\"}}\n"),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"tools.state\",\"id\":\"job-1\"}}\n"),
            format!(
                "{{\"token\":\"{TOKEN}\",\"method\":\"connections.state\",\"id\":\"job-1\"}}\n"
            ),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"settings.summary\",\"id\":\"job-1\"}}\n"),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"tools.state\",\"method\":\"status\"}}\n"),
            oversize,
        ];
        for frame in &frames {
            refused(frame.as_bytes());
        }
        refused(b"");
    }

    #[test]
    fn exchange_handles_one_frame_and_leaves_later_frames_for_the_next_exchange() {
        let challenge = challenge();
        let mut host = ControlHost::new(&challenge, Recording::new(None));
        let mut input = frame(Method::Status);
        input.extend_from_slice(&frame(Method::Status));
        let mut reader = BufReader::new(Cursor::new(input));
        let mut first = Vec::new();
        let mut second = Vec::new();
        assert!(!host.exchange(&mut reader, &mut first));
        assert_eq!(first, HEALTH);
        assert!(!host.exchange(&mut reader, &mut second));
        assert_eq!(second, HEALTH);
        assert_eq!(host.dispatch.seen.len(), 2);
    }

    #[test]
    fn health_reply_keeps_the_exact_health_receipt_or_strict_refusal() {
        assert_eq!(HostReply::health(true).body(), HEALTH);
        assert!(!HostReply::health(true).stops());
        assert_eq!(HostReply::health(false).body(), REFUSAL);
        assert!(!HostReply::health(false).stops());
        assert!(HostReply::health(true).stop().stops());
        assert_eq!(HostReply::from_status(StatusReply::Refused).body(), REFUSAL);
    }

    #[test]
    fn exchange_returns_the_stop_flag_even_when_the_reply_write_fails() {
        struct Failing;
        impl Write for Failing {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("synthetic"))
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::Error::other("synthetic"))
            }
        }
        let challenge = challenge();
        let mut host = ControlHost::new(&challenge, Recording::new(Some(Method::Shutdown)));
        let mut reader = BufReader::new(Cursor::new(frame(Method::Shutdown)));
        assert!(host.exchange(&mut reader, &mut Failing));
    }
}
