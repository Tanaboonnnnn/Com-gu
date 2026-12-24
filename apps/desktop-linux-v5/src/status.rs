use crate::status_reply::{STATUS_REPLY_LIMIT, StatusReply, decode_status_reply};
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SOCKET_ENV: &str = "COMGU_V5_STATUS_SOCKET";
const TOKEN_ENV: &str = "COMGU_V5_STATUS_TOKEN";
const TOKEN_LEN: usize = 64;
const SOCKET_PATH_LIMIT: usize = 107;
const IO_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusDisplay {
    Hosted,
    NotConnected,
    SnapshotHeldStorageNotOpened,
    Unavailable,
}

impl StatusDisplay {
    pub const fn title(self) -> &'static str {
        match self {
            Self::Hosted => "ComGu 5",
            Self::NotConnected => "ComGu 5 | Core not connected",
            Self::SnapshotHeldStorageNotOpened => "ComGu 5 | Core observed; storage not opened",
            Self::Unavailable => "ComGu 5 | Core status unavailable",
        }
    }
}

pub fn hosted() -> StatusDisplay {
    StatusDisplay::Hosted
}

pub fn observe() -> StatusDisplay {
    let socket = std::env::var_os(SOCKET_ENV);
    let token = std::env::var_os(TOKEN_ENV);
    match (socket, token) {
        (None, None) => StatusDisplay::NotConnected,
        (Some(socket), Some(token)) => observe_pair(&socket, &token),
        _ => StatusDisplay::Unavailable,
    }
}

fn observe_pair(socket: &OsStr, token: &OsStr) -> StatusDisplay {
    let Some(socket) = valid_socket(socket) else {
        return StatusDisplay::Unavailable;
    };
    let Some(token) = token.to_str().filter(|value| valid_token(value)) else {
        return StatusDisplay::Unavailable;
    };
    match request(&socket, token) {
        Ok(StatusReply::LeaseHeldStorageNotOpened) => StatusDisplay::SnapshotHeldStorageNotOpened,
        Ok(StatusReply::Refused) | Err(()) => StatusDisplay::Unavailable,
    }
}

fn valid_socket(raw: &OsStr) -> Option<PathBuf> {
    let bytes = raw.as_encoded_bytes();
    if bytes.is_empty() || bytes.len() > SOCKET_PATH_LIMIT || bytes[0] != b'/' {
        return None;
    }
    let parts: Vec<&[u8]> = bytes[1..].split(|byte| *byte == b'/').collect();
    if parts
        .iter()
        .any(|part| part.is_empty() || *part == b"." || *part == b"..")
    {
        return None;
    }
    if !parts.iter().any(|part| *part == b"comgu5") {
        return None;
    }
    if parts.iter().any(|part| part.eq_ignore_ascii_case(b"comgu")) {
        return None;
    }
    Some(PathBuf::from(raw))
}

fn valid_token(token: &str) -> bool {
    token.len() == TOKEN_LEN && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn request(socket: &Path, token: &str) -> Result<StatusReply, ()> {
    let owner = comgu_linux_location::effective_uid().ok_or(())?;
    let stat = std::fs::symlink_metadata(socket).map_err(|_| ())?;
    if !stat.file_type().is_socket()
        || stat.uid() != owner
        || stat.mode() & 0o7777 != 0o600
        || stat.nlink() != 1
    {
        return Err(());
    }
    let mut stream = UnixStream::connect(socket).map_err(|_| ())?;
    if comgu_linux_location::socket_peer_uid(&stream) != Some(owner) {
        return Err(());
    }
    stream.set_read_timeout(Some(IO_TIMEOUT)).map_err(|_| ())?;
    stream.set_write_timeout(Some(IO_TIMEOUT)).map_err(|_| ())?;
    let frame = format!("{{\"token\":\"{token}\",\"method\":\"status\"}}\n");
    stream.write_all(frame.as_bytes()).map_err(|_| ())?;
    let mut reply = Vec::with_capacity(STATUS_REPLY_LIMIT + 1);
    stream
        .take(STATUS_REPLY_LIMIT as u64 + 1)
        .read_to_end(&mut reply)
        .map_err(|_| ())?;
    decode_status_reply(&reply).map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_v5_socket_paths_and_hex_tokens_are_admitted() {
        assert!(valid_socket(OsStr::new("/home/user/.local/share/comgu5/control.sock")).is_some());
        for bad in [
            "",
            "relative/comgu5/control.sock",
            "/home/user/.local/share/comgu5/",
            "/home/user/.local/share/comgu5/../control.sock",
            "/home/user/.local/share/comgu/control.sock",
            "/home/user/.local/share/comgu5-old/control.sock",
            "/home/user/.local/share/comgu5/control.sock/",
        ] {
            assert!(valid_socket(OsStr::new(bad)).is_none(), "{bad}");
        }
        assert!(valid_token(&"a".repeat(64)));
        assert!(!valid_token(&"a".repeat(63)));
        assert!(!valid_token(&"z".repeat(64)));
    }

    #[test]
    fn display_titles_are_fixed_and_never_report_readiness() {
        assert_eq!(StatusDisplay::Hosted.title(), "ComGu 5");
        assert_eq!(
            StatusDisplay::NotConnected.title(),
            "ComGu 5 | Core not connected"
        );
        assert_eq!(
            StatusDisplay::SnapshotHeldStorageNotOpened.title(),
            "ComGu 5 | Core observed; storage not opened"
        );
        assert_eq!(
            StatusDisplay::Unavailable.title(),
            "ComGu 5 | Core status unavailable"
        );
    }
}
