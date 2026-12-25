//! Local control transport: Unix domain socket and Windows named pipe.
//!
//! The transport carries the authenticated frames from `status_client` and
//! `host::ControlHost`; it does not select a profile, authorize a method or
//! retry an exchange whose outcome is unknown.

use crate::Method;
use crate::activity::{
    ACTIVITY_REPLY_LIMIT, ActivityDecodeError, ActivityError, ActivityJobDetail, ActivityListData,
    decode_detail_reply, decode_list_reply,
};
use crate::state::{
    ConnectionsStateData, STATE_REPLY_LIMIT, SettingsSummaryData, StateDecodeError, StateError,
    ToolsStateData, decode_connections_state_reply, decode_settings_summary_reply,
    decode_tools_state_reply,
};
use crate::status_client::{
    ExchangeError, STATUS_REPLY_LIMIT, StatusDecodeError, StatusReply, StatusReport,
    decode_status_report,
};
use std::path::Path;
use std::time::Duration;

pub const IO_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestError {
    Connect,
    Exchange(ExchangeError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransportError {
    Refused,
    Unavailable,
    Unsupported,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ActivityClientError {
    Connect,
    Exchange,
    Decode,
    Invalid,
    Refused(ActivityError),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StateClientError {
    Connect,
    Exchange,
    Decode,
    Invalid,
    Refused(StateError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusReportError {
    Connect,
    Exchange,
    Decode,
    Invalid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RawError {
    Connect,
    Exchange,
    Decode,
    Invalid,
}

/// Perform one authenticated request against the local Core that owns `profile`.
pub fn request(profile: &Path, secret: &str, method: Method) -> Result<StatusReply, RequestError> {
    #[cfg(unix)]
    {
        let mut stream = unix::connect(profile).map_err(|_| RequestError::Connect)?;
        crate::status_client::exchange(secret, method, &mut stream).map_err(RequestError::Exchange)
    }
    #[cfg(windows)]
    {
        windows::request(profile, secret, method)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (profile, secret, method);
        Err(RequestError::Connect)
    }
}

/// Read the bounded status reply including the additive Core version when the
/// Core reports it.
pub fn request_status_report(
    profile: &Path,
    secret: &str,
) -> Result<StatusReport, StatusReportError> {
    let reply = request_raw(profile, secret, Method::Status, None, STATUS_REPLY_LIMIT).map_err(
        |error| match error {
            RawError::Connect => StatusReportError::Connect,
            RawError::Exchange => StatusReportError::Exchange,
            RawError::Decode => StatusReportError::Decode,
            RawError::Invalid => StatusReportError::Invalid,
        },
    )?;
    decode_status_report(&reply).map_err(|error| match error {
        StatusDecodeError::TooLarge | StatusDecodeError::Truncated => StatusReportError::Decode,
        StatusDecodeError::TrailingData | StatusDecodeError::InvalidReply => {
            StatusReportError::Invalid
        }
    })
}

/// Read the bounded Activity list over the authenticated local control channel.
pub fn request_activity_list(
    profile: &Path,
    secret: &str,
) -> Result<ActivityListData, ActivityClientError> {
    let reply = request_raw(
        profile,
        secret,
        Method::ActivityList,
        None,
        ACTIVITY_REPLY_LIMIT,
    )
    .map_err(map_activity_raw)?;
    decode_list_reply(&reply).map_err(map_activity_decode)
}

/// Read one bounded Activity detail over the authenticated local control channel.
pub fn request_activity_detail(
    profile: &Path,
    secret: &str,
    id: &str,
) -> Result<ActivityJobDetail, ActivityClientError> {
    let reply = request_raw(
        profile,
        secret,
        Method::ActivityDetail,
        Some(id),
        ACTIVITY_REPLY_LIMIT,
    )
    .map_err(map_activity_raw)?;
    decode_detail_reply(&reply).map_err(map_activity_decode)
}

/// Read the bounded per-surface tool state over the authenticated local
/// control channel.
pub fn request_tools_state(
    profile: &Path,
    secret: &str,
) -> Result<ToolsStateData, StateClientError> {
    let reply = request_raw(profile, secret, Method::ToolsState, None, STATE_REPLY_LIMIT)
        .map_err(map_state_raw)?;
    decode_tools_state_reply(&reply).map_err(map_state_decode)
}

/// Read the bounded per-channel connection state over the authenticated local
/// control channel.
pub fn request_connections_state(
    profile: &Path,
    secret: &str,
) -> Result<ConnectionsStateData, StateClientError> {
    let reply = request_raw(
        profile,
        secret,
        Method::ConnectionsState,
        None,
        STATE_REPLY_LIMIT,
    )
    .map_err(map_state_raw)?;
    decode_connections_state_reply(&reply).map_err(map_state_decode)
}

/// Read the bounded read-only settings summary over the authenticated local
/// control channel.
pub fn request_settings_summary(
    profile: &Path,
    secret: &str,
) -> Result<SettingsSummaryData, StateClientError> {
    let reply = request_raw(
        profile,
        secret,
        Method::SettingsSummary,
        None,
        STATE_REPLY_LIMIT,
    )
    .map_err(map_state_raw)?;
    decode_settings_summary_reply(&reply).map_err(map_state_decode)
}

fn map_activity_raw(error: RawError) -> ActivityClientError {
    match error {
        RawError::Connect => ActivityClientError::Connect,
        RawError::Exchange => ActivityClientError::Exchange,
        RawError::Decode => ActivityClientError::Decode,
        RawError::Invalid => ActivityClientError::Invalid,
    }
}

fn map_activity_decode(error: ActivityDecodeError) -> ActivityClientError {
    match error {
        ActivityDecodeError::Refused(error) => ActivityClientError::Refused(error),
        _ => ActivityClientError::Decode,
    }
}

fn map_state_raw(error: RawError) -> StateClientError {
    match error {
        RawError::Connect => StateClientError::Connect,
        RawError::Exchange => StateClientError::Exchange,
        RawError::Decode => StateClientError::Decode,
        RawError::Invalid => StateClientError::Invalid,
    }
}

fn map_state_decode(error: StateDecodeError) -> StateClientError {
    match error {
        StateDecodeError::Refused(error) => StateClientError::Refused(error),
        _ => StateClientError::Decode,
    }
}

fn request_raw(
    profile: &Path,
    secret: &str,
    method: Method,
    id: Option<&str>,
    limit: usize,
) -> Result<Vec<u8>, RawError> {
    let mut frame = Vec::new();
    crate::status_client::write_request_with_id(secret, method, id, &mut frame)
        .map_err(|_| RawError::Invalid)?;
    #[cfg(unix)]
    {
        use std::io::Write;
        let mut stream = unix::connect(profile).map_err(|_| RawError::Connect)?;
        stream.write_all(&frame).map_err(|_| RawError::Exchange)?;
        stream.flush().map_err(|_| RawError::Exchange)?;
        crate::status_client::read_line_bounded(&mut stream, limit).map_err(|_| RawError::Decode)
    }
    #[cfg(windows)]
    {
        windows::request_raw(profile, &frame, limit)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (profile, frame, limit);
        Err(RawError::Connect)
    }
}

#[cfg(unix)]
pub mod unix {
    use super::{IO_TIMEOUT, TransportError};
    use crate::host::{ControlHost, HostReply};
    use crate::status_client::StatusReply;
    use crate::{Challenge, Method, Reply, Request};
    use std::fs;
    use std::io;
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};

    pub const SOCKET_NAME: &str = "control.sock";

    pub fn endpoint(profile: &Path) -> PathBuf {
        profile.join(SOCKET_NAME)
    }

    pub fn connect(profile: &Path) -> Result<UnixStream, TransportError> {
        let stream =
            UnixStream::connect(endpoint(profile)).map_err(|_| TransportError::Unavailable)?;
        stream
            .set_read_timeout(Some(IO_TIMEOUT))
            .map_err(|_| TransportError::Unavailable)?;
        stream
            .set_write_timeout(Some(IO_TIMEOUT))
            .map_err(|_| TransportError::Unavailable)?;
        Ok(stream)
    }

    /// Bind the private control socket for an owner that already holds the
    /// profile lease. A leftover socket with exactly our own private identity
    /// is replaced; any other existing path is refused and left untouched.
    pub fn bind_private(profile: &Path) -> Result<UnixListener, TransportError> {
        let owner = rustix::process::geteuid().as_raw();
        let path = endpoint(profile);
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                if !is_own_socket(&meta, owner) {
                    return Err(TransportError::Refused);
                }
                fs::remove_file(&path).map_err(|_| TransportError::Unavailable)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(TransportError::Unavailable),
        }
        let listener = UnixListener::bind(&path).map_err(|_| TransportError::Unavailable)?;
        if fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).is_err() {
            let _ = fs::remove_file(&path);
            return Err(TransportError::Unavailable);
        }
        match fs::symlink_metadata(&path) {
            Ok(meta) if is_own_socket(&meta, owner) => {}
            _ => {
                let _ = fs::remove_file(&path);
                return Err(TransportError::Refused);
            }
        }
        listener
            .set_nonblocking(true)
            .map_err(|_| TransportError::Unavailable)?;
        Ok(listener)
    }

    pub fn remove_own(profile: &Path) -> Result<(), TransportError> {
        let owner = rustix::process::geteuid().as_raw();
        let path = endpoint(profile);
        let meta = fs::symlink_metadata(&path).map_err(|_| TransportError::Unavailable)?;
        if !is_own_socket(&meta, owner) {
            return Err(TransportError::Refused);
        }
        fs::remove_file(&path).map_err(|_| TransportError::Unavailable)
    }

    fn is_own_socket(meta: &fs::Metadata, owner: u32) -> bool {
        meta.file_type().is_socket()
            && meta.uid() == owner
            && meta.mode() & 0o7777 == 0o600
            && meta.nlink() == 1
    }

    /// Serve authenticated frames until the handler returns `stop`.
    pub fn serve(
        listener: &UnixListener,
        challenge: &Challenge,
        mut handler: impl FnMut(Method) -> (StatusReply, bool),
    ) -> bool {
        serve_requests(listener, challenge, move |request| {
            if request.job_id.is_some() {
                return (Reply::Status(StatusReply::Refused), false);
            }
            let (reply, stop) = handler(request.method);
            (Reply::Status(reply), stop)
        })
    }

    /// Serve authenticated requests, including read-only Activity requests,
    /// until the handler returns `stop`.
    pub fn serve_requests(
        listener: &UnixListener,
        challenge: &Challenge,
        mut handler: impl FnMut(Request) -> (Reply, bool),
    ) -> bool {
        ControlHost::new(challenge, move |request: Request| {
            let (reply, stop) = handler(request);
            let reply = HostReply::from_reply(reply);
            if stop { reply.stop() } else { reply }
        })
        .serve_unix(listener)
    }
}

#[cfg(windows)]
pub mod windows {
    use super::{IO_TIMEOUT, RawError, RequestError, TransportError};
    use crate::host::{ControlHost, HostReply};
    use crate::status_client::{
        ExchangeError, LineReadError, ReplyReadError, STATUS_REPLY_LIMIT, StatusDecodeError,
        StatusReply, StatusWriteError, decode_status_reply, write_request,
    };
    use crate::{Challenge, Method, Reply, Request};
    use std::path::Path;
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
    use tokio::net::windows::named_pipe::ClientOptions;
    use tokio::time::timeout;

    /// Deterministic local pipe name for one profile path. The name is not a
    /// credential; the 64-hex token authenticates every frame.
    pub fn pipe_name(profile: &Path) -> String {
        crate::windows_client::pipe_name(profile)
    }

    pub(crate) fn runtime() -> Result<tokio::runtime::Runtime, ()> {
        tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .map_err(|_| ())
    }

    pub fn request(
        profile: &Path,
        secret: &str,
        method: Method,
    ) -> Result<StatusReply, RequestError> {
        let name = pipe_name(profile);
        let mut frame = Vec::new();
        write_request(secret, method, &mut frame)
            .map_err(|error| RequestError::Exchange(ExchangeError::Write(error)))?;
        let runtime = runtime().map_err(|_| RequestError::Connect)?;
        runtime.block_on(async move {
            let mut client = ClientOptions::new()
                .open(&name)
                .map_err(|_| RequestError::Connect)?;
            timeout(IO_TIMEOUT, async {
                client.write_all(&frame).await?;
                client.flush().await
            })
            .await
            .map_err(|_| {
                RequestError::Exchange(ExchangeError::Write(StatusWriteError::TransportUnavailable))
            })?
            .map_err(|_| {
                RequestError::Exchange(ExchangeError::Write(StatusWriteError::TransportUnavailable))
            })?;
            timeout(IO_TIMEOUT, read_reply_async(&mut client))
                .await
                .map_err(|_| {
                    RequestError::Exchange(ExchangeError::Read(
                        ReplyReadError::TransportUnavailable,
                    ))
                })?
                .map_err(|error| RequestError::Exchange(ExchangeError::Read(error)))
        })
    }

    /// Serve authenticated frames over one private local pipe until the
    /// handler returns `stop`.
    pub fn serve(
        profile: &Path,
        challenge: &Challenge,
        mut handler: impl FnMut(Method) -> (StatusReply, bool),
    ) -> Result<(), TransportError> {
        serve_requests(profile, challenge, move |request| {
            if request.job_id.is_some() {
                return (Reply::Status(StatusReply::Refused), false);
            }
            let (reply, stop) = handler(request.method);
            (Reply::Status(reply), stop)
        })
    }

    /// Serve authenticated requests, including read-only Activity requests,
    /// over one private local pipe until the handler returns `stop`.
    pub fn serve_requests(
        profile: &Path,
        challenge: &Challenge,
        mut handler: impl FnMut(Request) -> (Reply, bool),
    ) -> Result<(), TransportError> {
        ControlHost::new(challenge, move |request: Request| {
            let (reply, stop) = handler(request);
            let reply = HostReply::from_reply(reply);
            if stop { reply.stop() } else { reply }
        })
        .serve_windows(profile)
    }

    pub(crate) fn request_raw(
        profile: &Path,
        frame: &[u8],
        limit: usize,
    ) -> Result<Vec<u8>, RawError> {
        let name = pipe_name(profile);
        let runtime = runtime().map_err(|_| RawError::Connect)?;
        runtime.block_on(async move {
            let mut client = ClientOptions::new()
                .open(&name)
                .map_err(|_| RawError::Connect)?;
            timeout(IO_TIMEOUT, async {
                client.write_all(frame).await?;
                client.flush().await
            })
            .await
            .map_err(|_| RawError::Exchange)?
            .map_err(|_| RawError::Exchange)?;
            timeout(IO_TIMEOUT, read_line_bounded_async(&mut client, limit))
                .await
                .map_err(|_| RawError::Decode)?
                .map_err(|_| RawError::Decode)
        })
    }

    async fn read_line_bounded_async(
        reader: &mut (impl AsyncRead + Unpin),
        limit: usize,
    ) -> Result<Vec<u8>, LineReadError> {
        let mut buffer = vec![0_u8; limit + 1];
        let mut filled = 0;
        loop {
            if filled == buffer.len() {
                return Err(LineReadError::TooLarge);
            }
            let read = match reader.read(&mut buffer[filled..]).await {
                Ok(0) => break,
                Ok(read) => read,
                Err(_) => return Err(LineReadError::TransportUnavailable),
            };
            filled += read;
            if let Some(position) = buffer[..filled].iter().position(|byte| *byte == b'\n') {
                if position + 1 != filled {
                    return Err(LineReadError::TrailingData);
                }
                buffer.truncate(filled);
                return Ok(buffer);
            }
        }
        buffer.truncate(filled);
        Ok(buffer)
    }

    async fn read_reply_async(
        reader: &mut (impl AsyncRead + Unpin),
    ) -> Result<StatusReply, ReplyReadError> {
        let bytes = read_line_bounded_async(reader, STATUS_REPLY_LIMIT)
            .await
            .map_err(|error| match error {
                LineReadError::TransportUnavailable => ReplyReadError::TransportUnavailable,
                LineReadError::TooLarge => ReplyReadError::Decode(StatusDecodeError::TooLarge),
                LineReadError::TrailingData => {
                    ReplyReadError::Decode(StatusDecodeError::TrailingData)
                }
            })?;
        decode_status_reply(&bytes).map_err(ReplyReadError::Decode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status_client::StatusReply;
    use crate::{Challenge, Method, Reply, Request};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const WRONG: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            #[cfg(unix)]
            let base = {
                let base = if Path::new("/tmp").is_dir() {
                    PathBuf::from("/tmp")
                } else {
                    std::env::temp_dir()
                };
                fs::canonicalize(&base).unwrap_or(base)
            };
            #[cfg(not(unix))]
            let base = std::env::temp_dir();
            let path = base.join(format!(
                "comgu5-ipc-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            }
            #[cfg(not(unix))]
            {
                fs::create_dir_all(&path).unwrap();
            }
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn handler(method: Method) -> (StatusReply, bool) {
        match method {
            Method::Status => (StatusReply::LeaseHeldStorageNotOpened, false),
            Method::Shutdown => (StatusReply::LeaseHeldStorageNotOpened, true),
            _ => (StatusReply::Refused, false),
        }
    }

    fn sample_grants() -> crate::state::CapabilityGrants {
        crate::state::CapabilityGrants {
            browse: true,
            search: true,
            read: true,
            metadata: true,
            create: true,
            edit: true,
            move_file: true,
            delete_file: true,
            command: true,
            screen: false,
            control: false,
            clipboard_read: false,
            clipboard_write: false,
        }
    }

    fn sample_tools() -> crate::state::ToolsStateData {
        crate::state::ToolsStateData {
            surfaces: crate::state::SURFACES
                .into_iter()
                .map(|surface| crate::state::SurfaceState {
                    surface: surface.to_owned(),
                    server_name: format!("chat-on-steroids-{surface}"),
                    tools: vec![crate::state::ToolState {
                        name: "read".to_owned(),
                        live: true,
                    }],
                    capabilities: sample_grants(),
                })
                .collect(),
        }
    }

    fn sample_connections() -> crate::state::ConnectionsStateData {
        crate::state::ConnectionsStateData {
            channels: crate::state::CHANNELS
                .into_iter()
                .map(|channel| crate::state::ChannelState {
                    request_seen: false,
                    channel: channel.to_owned(),
                    state: "not_configured".to_owned(),
                    detail: "synthetic state".to_owned(),
                })
                .collect(),
        }
    }

    fn sample_settings() -> crate::state::SettingsSummaryData {
        crate::state::SettingsSummaryData {
            profile: "/synthetic/comgu5".to_owned(),
            admission: "admitted".to_owned(),
            lease: "held".to_owned(),
            approved_roots: Vec::new(),
            desktop_backend: false,
            max_concurrent_jobs: 2,
            exec_max_sessions: 64,
            exec_output_limit: 1024 * 1024,
            log_limit_bytes: 64 * 1024,
            read_only: false,
            connections: crate::state::ConnectionFlags::default(),
        }
    }

    fn state_handler(request: Request) -> (Reply, bool) {
        match request.method {
            Method::Status => (Reply::Status(StatusReply::LeaseHeldStorageNotOpened), false),
            Method::ToolsState => (Reply::ToolsState(sample_tools()), false),
            Method::ConnectionsState => (Reply::ConnectionsState(sample_connections()), false),
            Method::SettingsSummary => (Reply::SettingsSummary(sample_settings()), false),
            Method::Shutdown => (Reply::Status(StatusReply::LeaseHeldStorageNotOpened), true),
            _ => (Reply::StateError(StateError::Denied), false),
        }
    }

    fn wait_state_server(profile: &Path) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match request_status_report(profile, TOKEN) {
                Err(StatusReportError::Connect) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                Ok(report) => return report.reply == StatusReply::LeaseHeldStorageNotOpened,
                Err(_) => return false,
            }
        }
    }

    fn wait_request(
        profile: &Path,
        secret: &str,
        method: Method,
    ) -> Result<StatusReply, RequestError> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match request(profile, secret, method) {
                Err(RequestError::Connect) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                other => return other,
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_round_trip_authenticates_and_stops() {
        let scratch = Scratch::new();
        let challenge = Challenge::from_verified_profile(TOKEN).unwrap();
        let listener = unix::bind_private(&scratch.0).unwrap();
        let server = thread::spawn(move || unix::serve(&listener, &challenge, handler));
        assert_eq!(
            wait_request(&scratch.0, TOKEN, Method::Status),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert_eq!(
            wait_request(&scratch.0, WRONG, Method::Status),
            Ok(StatusReply::Refused)
        );
        assert_eq!(
            wait_request(&scratch.0, TOKEN, Method::Connect),
            Ok(StatusReply::Refused)
        );
        assert_eq!(
            wait_request(&scratch.0, TOKEN, Method::Shutdown),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert!(server.join().unwrap());
        unix::remove_own(&scratch.0).unwrap();
        assert!(!unix::endpoint(&scratch.0).exists());
        assert_eq!(
            request(&scratch.0, TOKEN, Method::Status),
            Err(RequestError::Connect)
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_accepted_stream_reads_a_frame_written_after_accept() {
        use std::io::{Read, Write};
        let scratch = Scratch::new();
        let challenge = Challenge::from_verified_profile(TOKEN).unwrap();
        let listener = unix::bind_private(&scratch.0).unwrap();
        let server = thread::spawn(move || unix::serve(&listener, &challenge, handler));
        let mut stream = unix::connect(&scratch.0).unwrap();
        // macOS/BSD accepted sockets inherit the listener's non-blocking mode;
        // let the server accept and enter its read before the frame arrives.
        thread::sleep(Duration::from_millis(200));
        let mut frame = Vec::new();
        crate::status_client::write_request(TOKEN, Method::Status, &mut frame).unwrap();
        stream.write_all(&frame).unwrap();
        stream.flush().unwrap();
        let mut reply = Vec::new();
        stream.take(128).read_to_end(&mut reply).unwrap();
        assert_eq!(
            crate::status_client::decode_status_reply(&reply),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert_eq!(
            request(&scratch.0, TOKEN, Method::Shutdown),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert!(server.join().unwrap());
        unix::remove_own(&scratch.0).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unix_bind_replaces_only_an_own_stale_socket_and_refuses_other_paths() {
        use std::os::unix::fs::symlink;
        let scratch = Scratch::new();
        let listener = unix::bind_private(&scratch.0).unwrap();
        drop(listener);
        assert!(unix::endpoint(&scratch.0).exists());
        let listener = unix::bind_private(&scratch.0).unwrap();
        drop(listener);
        unix::remove_own(&scratch.0).unwrap();

        let path = unix::endpoint(&scratch.0);
        fs::write(&path, b"not a socket").unwrap();
        assert!(matches!(
            unix::bind_private(&scratch.0),
            Err(TransportError::Refused)
        ));
        assert_eq!(fs::read(&path).unwrap(), b"not a socket");
        fs::remove_file(&path).unwrap();

        let target = scratch.0.join("target");
        fs::write(&target, b"unchanged").unwrap();
        symlink(&target, &path).unwrap();
        assert!(matches!(
            unix::bind_private(&scratch.0),
            Err(TransportError::Refused)
        ));
        assert_eq!(fs::read(&target).unwrap(), b"unchanged");
    }

    #[cfg(windows)]
    #[test]
    fn windows_pipe_round_trip_authenticates_and_stops() {
        let scratch = Scratch::new();
        let challenge = Challenge::from_verified_profile(TOKEN).unwrap();
        let profile = scratch.0.clone();
        let server = thread::spawn(move || windows::serve(&profile, &challenge, handler));
        assert_eq!(
            wait_request(&scratch.0, TOKEN, Method::Status),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert_eq!(
            wait_request(&scratch.0, WRONG, Method::Status),
            Ok(StatusReply::Refused)
        );
        assert_eq!(
            wait_request(&scratch.0, TOKEN, Method::Connect),
            Ok(StatusReply::Refused)
        );
        assert_eq!(
            wait_request(&scratch.0, TOKEN, Method::Shutdown),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert_eq!(server.join().unwrap(), Ok(()));
        assert_eq!(
            request(&scratch.0, TOKEN, Method::Status),
            Err(RequestError::Connect)
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_serves_state_methods_and_refuses_malformed_or_oversized_frames() {
        use crate::FRAME_LIMIT;
        use std::io::{Read, Write};
        let scratch = Scratch::new();
        let challenge = Challenge::from_verified_profile(TOKEN).unwrap();
        let listener = unix::bind_private(&scratch.0).unwrap();
        let server =
            thread::spawn(move || unix::serve_requests(&listener, &challenge, state_handler));
        assert!(wait_state_server(&scratch.0));
        assert_eq!(request_tools_state(&scratch.0, TOKEN), Ok(sample_tools()));
        assert_eq!(
            request_connections_state(&scratch.0, TOKEN),
            Ok(sample_connections())
        );
        assert_eq!(
            request_settings_summary(&scratch.0, TOKEN),
            Ok(sample_settings())
        );
        assert_eq!(
            request_status_report(&scratch.0, TOKEN),
            Ok(StatusReport {
                reply: StatusReply::LeaseHeldStorageNotOpened,
                version: None,
            })
        );
        assert_eq!(
            request_tools_state(&scratch.0, WRONG),
            Err(StateClientError::Refused(StateError::Denied))
        );
        assert_eq!(
            request_connections_state(&scratch.0, WRONG),
            Err(StateClientError::Refused(StateError::Denied))
        );
        assert_eq!(
            request_settings_summary(&scratch.0, WRONG),
            Err(StateClientError::Refused(StateError::Denied))
        );

        let refused = b"{\"ok\":false,\"error\":\"Control request denied\"}\n";
        for frame in [
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"tools.state\",\"id\":\"job-1\"}}\n")
                .into_bytes(),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"tools.state\"}}").into_bytes(),
            vec![b' '; FRAME_LIMIT],
        ] {
            let mut stream = unix::connect(&scratch.0).unwrap();
            // The server refuses a frame without a newline only after its own
            // IO_TIMEOUT, so the client deadline must be strictly longer to
            // avoid racing the refusal on blocking Unix sockets (Linux).
            let deadline = Some(IO_TIMEOUT * 4);
            stream.set_read_timeout(deadline).unwrap();
            stream.set_write_timeout(deadline).unwrap();
            if frame.len() >= FRAME_LIMIT {
                // The server refuses the oversized frame and closes while the
                // client may still be writing; macOS's smaller socket send
                // buffer can surface that close as EPIPE.
                let _ = stream.write_all(&frame);
                let _ = stream.flush();
            } else {
                stream.write_all(&frame).unwrap();
                stream.flush().unwrap();
            }
            let mut reply = Vec::new();
            let mut chunk = [0_u8; 128];
            loop {
                let read = stream.read(&mut chunk).unwrap();
                if read == 0 {
                    break;
                }
                reply.extend_from_slice(&chunk[..read]);
                if reply.contains(&b'\n') {
                    break;
                }
            }
            assert_eq!(reply, refused.as_slice());
        }

        assert_eq!(
            request(&scratch.0, TOKEN, Method::Shutdown),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert!(server.join().unwrap());
        unix::remove_own(&scratch.0).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_pipe_serves_state_methods_and_refuses_wrong_tokens() {
        let scratch = Scratch::new();
        let challenge = Challenge::from_verified_profile(TOKEN).unwrap();
        let profile = scratch.0.clone();
        let server =
            thread::spawn(move || windows::serve_requests(&profile, &challenge, state_handler));
        assert!(wait_state_server(&scratch.0));
        assert_eq!(request_tools_state(&scratch.0, TOKEN), Ok(sample_tools()));
        assert_eq!(
            request_connections_state(&scratch.0, TOKEN),
            Ok(sample_connections())
        );
        assert_eq!(
            request_settings_summary(&scratch.0, TOKEN),
            Ok(sample_settings())
        );
        assert_eq!(
            request_status_report(&scratch.0, TOKEN),
            Ok(StatusReport {
                reply: StatusReply::LeaseHeldStorageNotOpened,
                version: None,
            })
        );
        assert_eq!(
            request_tools_state(&scratch.0, WRONG),
            Err(StateClientError::Refused(StateError::Denied))
        );
        assert_eq!(
            request(&scratch.0, TOKEN, Method::Shutdown),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert_eq!(server.join().unwrap(), Ok(()));
    }

    #[cfg(windows)]
    #[test]
    fn windows_pipe_name_is_deterministic_and_path_specific() {
        let scratch = Scratch::new();
        let other = Scratch::new();
        let first = windows::pipe_name(&scratch.0);
        assert!(first.starts_with(r"\\.\pipe\comgu5-"));
        assert_eq!(first.len(), r"\\.\pipe\comgu5-".len() + 24);
        assert_eq!(first, windows::pipe_name(&scratch.0));
        assert_ne!(first, windows::pipe_name(&other.0));
    }
}
