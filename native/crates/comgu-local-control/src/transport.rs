//! Local control transport: Unix domain socket and Windows named pipe.
//!
//! The transport carries the authenticated frames from `status_client` and
//! `read_once`/`read_request`; it does not select a profile, authorize a
//! method or retry an exchange whose outcome is unknown.

use crate::Method;
use crate::activity::{
    ActivityDecodeError, ActivityError, ActivityJobDetail, ActivityListData, decode_detail_reply,
    decode_list_reply,
};
use crate::status_client::{ExchangeError, StatusReply};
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

/// Read the bounded Activity list over the authenticated local control channel.
pub fn request_activity_list(
    profile: &Path,
    secret: &str,
) -> Result<ActivityListData, ActivityClientError> {
    let reply = request_activity_raw(profile, secret, Method::ActivityList, None)?;
    decode_list_reply(&reply).map_err(map_activity_decode)
}

/// Read one bounded Activity detail over the authenticated local control channel.
pub fn request_activity_detail(
    profile: &Path,
    secret: &str,
    id: &str,
) -> Result<ActivityJobDetail, ActivityClientError> {
    let reply = request_activity_raw(profile, secret, Method::ActivityDetail, Some(id))?;
    decode_detail_reply(&reply).map_err(map_activity_decode)
}

fn map_activity_decode(error: ActivityDecodeError) -> ActivityClientError {
    match error {
        ActivityDecodeError::Refused(error) => ActivityClientError::Refused(error),
        _ => ActivityClientError::Decode,
    }
}

fn request_activity_raw(
    profile: &Path,
    secret: &str,
    method: Method,
    id: Option<&str>,
) -> Result<Vec<u8>, ActivityClientError> {
    let mut frame = Vec::new();
    crate::status_client::write_request_with_id(secret, method, id, &mut frame)
        .map_err(|_| ActivityClientError::Invalid)?;
    #[cfg(unix)]
    {
        use crate::activity::ACTIVITY_REPLY_LIMIT;
        use std::io::Write;
        let mut stream = unix::connect(profile).map_err(|_| ActivityClientError::Connect)?;
        stream
            .write_all(&frame)
            .map_err(|_| ActivityClientError::Exchange)?;
        stream.flush().map_err(|_| ActivityClientError::Exchange)?;
        crate::status_client::read_line_bounded(&mut stream, ACTIVITY_REPLY_LIMIT)
            .map_err(|_| ActivityClientError::Decode)
    }
    #[cfg(windows)]
    {
        windows::request_activity_raw(profile, &frame)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (profile, frame);
        Err(ActivityClientError::Connect)
    }
}

#[cfg(unix)]
pub mod unix {
    use super::{IO_TIMEOUT, TransportError};
    use crate::status_client::StatusReply;
    use crate::{Challenge, Method, Reply, Request, read_request};
    use std::fs;
    use std::io::{self, BufReader, Write};
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::thread;
    use std::time::Duration;

    pub const SOCKET_NAME: &str = "control.sock";
    const ACCEPT_POLL: Duration = Duration::from_millis(25);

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
        serve_requests(listener, challenge, |request| {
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
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    if handle(stream, challenge, &mut handler) {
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

    fn handle(
        stream: UnixStream,
        challenge: &Challenge,
        handler: &mut impl FnMut(Request) -> (Reply, bool),
    ) -> bool {
        if !peer_is_owner(&stream) {
            return false;
        }
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        let Ok(mut writer) = stream.try_clone() else {
            return false;
        };
        let mut reader = BufReader::new(stream);
        let (reply, stop) = match read_request(&mut reader, challenge) {
            Ok(request) => handler(request),
            Err(_) => (Reply::Status(StatusReply::Refused), false),
        };
        let _ = writer.write_all(&reply.wire_bytes());
        let _ = writer.flush();
        stop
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
pub mod windows {
    use super::{ActivityClientError, IO_TIMEOUT, RequestError, TransportError};
    use crate::activity::ACTIVITY_REPLY_LIMIT;
    use crate::status_client::{
        ExchangeError, LineReadError, ReplyReadError, STATUS_REPLY_LIMIT, StatusDecodeError,
        StatusReply, StatusWriteError, decode_status_reply, write_request,
    };
    use crate::{Challenge, FRAME_LIMIT, Method, Reply, Request, read_request};
    use std::io::{BufReader, Cursor};
    use std::path::Path;
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};
    use tokio::time::timeout;

    /// Deterministic local pipe name for one profile path. The name is not a
    /// credential; the 64-hex token authenticates every frame.
    pub fn pipe_name(profile: &Path) -> String {
        crate::windows_client::pipe_name(profile)
    }

    fn runtime() -> Result<tokio::runtime::Runtime, ()> {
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
        serve_requests(profile, challenge, |request| {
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
        let name = pipe_name(profile);
        let runtime = runtime().map_err(|_| TransportError::Unavailable)?;
        runtime.block_on(async move {
            let mut server = ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .create(&name)
                .map_err(|_| TransportError::Unavailable)?;
            loop {
                server
                    .connect()
                    .await
                    .map_err(|_| TransportError::Unavailable)?;
                let connected = server;
                server = ServerOptions::new()
                    .reject_remote_clients(true)
                    .create(&name)
                    .map_err(|_| TransportError::Unavailable)?;
                if handle_connection(connected, challenge, &mut handler).await {
                    return Ok(());
                }
            }
        })
    }

    pub(crate) fn request_activity_raw(
        profile: &Path,
        frame: &[u8],
    ) -> Result<Vec<u8>, ActivityClientError> {
        let name = pipe_name(profile);
        let runtime = runtime().map_err(|_| ActivityClientError::Connect)?;
        runtime.block_on(async move {
            let mut client = ClientOptions::new()
                .open(&name)
                .map_err(|_| ActivityClientError::Connect)?;
            timeout(IO_TIMEOUT, async {
                client.write_all(frame).await?;
                client.flush().await
            })
            .await
            .map_err(|_| ActivityClientError::Exchange)?
            .map_err(|_| ActivityClientError::Exchange)?;
            timeout(
                IO_TIMEOUT,
                read_line_bounded_async(&mut client, ACTIVITY_REPLY_LIMIT),
            )
            .await
            .map_err(|_| ActivityClientError::Decode)?
            .map_err(|_| ActivityClientError::Decode)
        })
    }

    async fn handle_connection(
        mut pipe: NamedPipeServer,
        challenge: &Challenge,
        handler: &mut impl FnMut(Request) -> (Reply, bool),
    ) -> bool {
        let frame = match timeout(IO_TIMEOUT, read_frame(&mut pipe)).await {
            Ok(Ok(frame)) => frame,
            _ => Vec::new(),
        };
        let (reply, stop) = match read_request(
            &mut BufReader::new(Cursor::new(frame.as_slice())),
            challenge,
        ) {
            Ok(request) => handler(request),
            Err(_) => (Reply::Status(StatusReply::Refused), false),
        };
        let _ = timeout(IO_TIMEOUT, async {
            pipe.write_all(&reply.wire_bytes()).await?;
            pipe.flush().await
        })
        .await;
        stop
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
    use crate::{Challenge, Method};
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
