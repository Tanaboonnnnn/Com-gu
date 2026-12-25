//! Local control client for the Linux desktop shell.
//!
//! The webview never touches the local control socket or the profile token.
//! These Tauri commands read the admitted profile's private token, send one
//! bounded `activity.list` / `activity.detail` / `status` / `shutdown` /
//! `tools.state` / `connections.state` / `settings.summary` request over the
//! same-owner mode-0600 Unix socket, and decode the bounded reply. Every
//! failure is closed.

use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::fs::{FileType, Mode, OFlags, fstat, open};

use crate::status_reply::{STATUS_REPLY_LIMIT, StatusReply, StatusReport, decode_status_report};

pub(crate) use comgu_local_control::activity as wire;
pub(crate) use comgu_local_control::state;

const TOKEN_LEN: usize = 64;
const IO_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Default)]
pub struct ActivityState {
    profile: Option<PathBuf>,
}

impl ActivityState {
    pub(crate) fn current_profile(&self) -> Option<PathBuf> {
        self.profile.clone()
    }
    pub fn new(profile: Option<PathBuf>) -> Self {
        Self { profile }
    }
}

/// Parse an optional explicit `--profile <path>` launch argument. A launch
/// that carries `--profile` must carry only that exact pair.
pub fn parse_profile_arg(args: impl Iterator<Item = OsString>) -> Result<Option<PathBuf>, ()> {
    let mut args = args;
    let _ = args.next().ok_or(())?;
    let rest: Vec<OsString> = args.collect();
    if !rest.iter().any(|arg| arg == "--profile") {
        return Ok(None);
    }
    if rest.len() != 2 || rest[0] != "--profile" {
        return Err(());
    }
    let value = &rest[1];
    if value.is_empty() || value.as_encoded_bytes().starts_with(b"--") {
        return Err(());
    }
    Ok(Some(PathBuf::from(value)))
}

pub fn admit_profile(path: &Path) -> Result<PathBuf, ()> {
    comgu_linux_location::admit_profile(path)
        .map(|admitted| admitted.path().to_path_buf())
        .map_err(|_| ())
}

fn list_frame(token: &str) -> String {
    format!("{{\"token\":\"{token}\",\"method\":\"activity.list\"}}\n")
}

fn detail_frame(token: &str, id: &str) -> Result<String, String> {
    if !wire::valid_job_id(id) {
        return Err("Invalid job id.".to_owned());
    }
    Ok(format!(
        "{{\"token\":\"{token}\",\"method\":\"activity.detail\",\"id\":\"{id}\"}}\n"
    ))
}

fn status_frame(token: &str) -> String {
    format!("{{\"token\":\"{token}\",\"method\":\"status\"}}\n")
}

fn stop_frame(token: &str) -> String {
    format!("{{\"token\":\"{token}\",\"method\":\"shutdown\"}}\n")
}

fn tools_state_frame(token: &str) -> String {
    format!("{{\"token\":\"{token}\",\"method\":\"tools.state\"}}\n")
}

fn connections_state_frame(token: &str) -> String {
    format!("{{\"token\":\"{token}\",\"method\":\"connections.state\"}}\n")
}

fn settings_summary_frame(token: &str) -> String {
    format!("{{\"token\":\"{token}\",\"method\":\"settings.summary\"}}\n")
}

fn read_token(profile: &Path) -> Result<String, ()> {
    let owner = comgu_linux_location::effective_uid().ok_or(())?;
    let fd = open(
        profile.join("control.token"),
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .map_err(|_| ())?;
    let before = fstat(&fd).map_err(|_| ())?;
    if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile
        || before.st_uid != owner
        || before.st_mode & 0o7777 != 0o600
        || before.st_nlink != 1
        || !(TOKEN_LEN as i64..=TOKEN_LEN as i64 + 1).contains(&before.st_size)
    {
        return Err(());
    }
    let mut file = File::from(fd);
    let mut bytes = Vec::with_capacity(TOKEN_LEN + 1);
    Read::take(&mut file, TOKEN_LEN as u64 + 2)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    let after = fstat(&file).map_err(|_| ())?;
    if (
        before.st_dev,
        before.st_ino,
        before.st_size,
        before.st_mtime,
        before.st_mtime_nsec,
        before.st_ctime,
        before.st_ctime_nsec,
    ) != (
        after.st_dev,
        after.st_ino,
        after.st_size,
        after.st_mtime,
        after.st_mtime_nsec,
        after.st_ctime,
        after.st_ctime_nsec,
    ) {
        return Err(());
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| ())?;
    let text = text.strip_suffix('\n').unwrap_or(text);
    if text.len() != TOKEN_LEN || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(());
    }
    Ok(text.to_owned())
}

enum OpenError {
    NotConnected,
    Exchange,
}

enum ExchangeError {
    Io,
    TooLarge,
    Invalid,
}

fn open_socket(profile: &Path) -> Result<UnixStream, OpenError> {
    let owner = comgu_linux_location::effective_uid().ok_or(OpenError::NotConnected)?;
    let socket = profile.join("control.sock");
    let stat = std::fs::symlink_metadata(&socket).map_err(|_| OpenError::NotConnected)?;
    if !stat.file_type().is_socket()
        || stat.uid() != owner
        || stat.mode() & 0o7777 != 0o600
        || stat.nlink() != 1
    {
        return Err(OpenError::NotConnected);
    }
    let stream = UnixStream::connect(&socket).map_err(|_| OpenError::NotConnected)?;
    if comgu_linux_location::socket_peer_uid(&stream) != Some(owner) {
        return Err(OpenError::NotConnected);
    }
    stream
        .set_read_timeout(Some(IO_TIMEOUT))
        .map_err(|_| OpenError::Exchange)?;
    stream
        .set_write_timeout(Some(IO_TIMEOUT))
        .map_err(|_| OpenError::Exchange)?;
    Ok(stream)
}

fn exchange(stream: &mut UnixStream, frame: &[u8], limit: usize) -> Result<Vec<u8>, ExchangeError> {
    stream.write_all(frame).map_err(|_| ExchangeError::Io)?;
    stream.flush().map_err(|_| ExchangeError::Io)?;
    let mut reply = Vec::with_capacity(1024);
    let mut chunk = [0_u8; 4096];
    loop {
        if reply.len() > limit {
            return Err(ExchangeError::TooLarge);
        }
        let read = stream.read(&mut chunk).map_err(|_| ExchangeError::Io)?;
        if read == 0 {
            break;
        }
        reply.extend_from_slice(&chunk[..read]);
        if let Some(position) = reply.iter().position(|byte| *byte == b'\n') {
            if position + 1 != reply.len() {
                return Err(ExchangeError::Invalid);
            }
            return Ok(reply);
        }
    }
    Ok(reply)
}

fn request(profile: &Path, frame: &[u8]) -> Result<Vec<u8>, String> {
    let mut stream = open_socket(profile).map_err(|error| match error {
        OpenError::NotConnected => "Core not connected.".to_owned(),
        OpenError::Exchange => "Core control exchange failed.".to_owned(),
    })?;
    exchange(&mut stream, frame, wire::ACTIVITY_REPLY_LIMIT).map_err(|error| match error {
        ExchangeError::Io => "Core control exchange failed.".to_owned(),
        ExchangeError::TooLarge => "Activity reply was too large.".to_owned(),
        ExchangeError::Invalid => "Activity reply was invalid.".to_owned(),
    })
}

fn decode_error(error: wire::ActivityDecodeError) -> String {
    match error {
        wire::ActivityDecodeError::Refused(wire::ActivityError::Denied) => {
            "Core refused the activity request.".to_owned()
        }
        wire::ActivityDecodeError::Refused(wire::ActivityError::NotFound) => {
            "Job not found.".to_owned()
        }
        wire::ActivityDecodeError::Refused(wire::ActivityError::Unavailable) => {
            "Activity unavailable.".to_owned()
        }
        wire::ActivityDecodeError::Refused(wire::ActivityError::Invalid) => {
            "Invalid request.".to_owned()
        }
        _ => "Activity reply was invalid.".to_owned(),
    }
}

pub fn list(profile: &Path) -> Result<wire::ActivityListData, String> {
    let token = read_token(profile).map_err(|_| "Control token unavailable.".to_owned())?;
    let reply = request(profile, list_frame(&token).as_bytes())?;
    wire::decode_list_reply(&reply).map_err(decode_error)
}

pub fn detail(profile: &Path, id: &str) -> Result<wire::ActivityJobDetail, String> {
    let token = read_token(profile).map_err(|_| "Control token unavailable.".to_owned())?;
    let frame = detail_frame(&token, id)?;
    let reply = request(profile, frame.as_bytes())?;
    wire::decode_detail_reply(&reply).map_err(decode_error)
}

fn state_request(profile: &Path, frame: &str) -> Result<Vec<u8>, String> {
    let mut stream = open_socket(profile).map_err(|error| match error {
        OpenError::NotConnected => "Core not connected.".to_owned(),
        OpenError::Exchange => "Core control exchange failed.".to_owned(),
    })?;
    exchange(&mut stream, frame.as_bytes(), state::STATE_REPLY_LIMIT).map_err(|error| match error {
        ExchangeError::Io => "Core control exchange failed.".to_owned(),
        ExchangeError::TooLarge => "Core state reply was too large.".to_owned(),
        ExchangeError::Invalid => "Core state reply was invalid.".to_owned(),
    })
}

fn state_error(error: state::StateDecodeError) -> String {
    match error {
        state::StateDecodeError::Refused(state::StateError::Denied) => {
            "Core refused the state request.".to_owned()
        }
        state::StateDecodeError::Refused(state::StateError::Unavailable) => {
            "Core state unavailable.".to_owned()
        }
        state::StateDecodeError::Refused(state::StateError::Invalid) => {
            "Invalid request.".to_owned()
        }
        state::StateDecodeError::TooLarge => "Core state reply was too large.".to_owned(),
        _ => "Core state reply was invalid.".to_owned(),
    }
}

fn decode_tools_state_reply(reply: &[u8]) -> Result<state::ToolsStateData, String> {
    state::decode_tools_state_reply(reply).map_err(state_error)
}

fn decode_connections_state_reply(reply: &[u8]) -> Result<state::ConnectionsStateData, String> {
    state::decode_connections_state_reply(reply).map_err(state_error)
}

fn decode_settings_summary_reply(reply: &[u8]) -> Result<state::SettingsSummaryData, String> {
    state::decode_settings_summary_reply(reply).map_err(state_error)
}

pub fn tools_state_for(profile: &Path) -> Result<state::ToolsStateData, String> {
    let token = read_token(profile).map_err(|_| "Control token unavailable.".to_owned())?;
    let reply = state_request(profile, &tools_state_frame(&token))?;
    decode_tools_state_reply(&reply)
}

pub fn connections_state_for(profile: &Path) -> Result<state::ConnectionsStateData, String> {
    let token = read_token(profile).map_err(|_| "Control token unavailable.".to_owned())?;
    let reply = state_request(profile, &connections_state_frame(&token))?;
    decode_connections_state_reply(&reply)
}

pub fn settings_summary_for(profile: &Path) -> Result<state::SettingsSummaryData, String> {
    let token = read_token(profile).map_err(|_| "Control token unavailable.".to_owned())?;
    let reply = state_request(profile, &settings_summary_frame(&token))?;
    decode_settings_summary_reply(&reply)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StatusFailure {
    TokenUnavailable,
    NotConnected,
    Exchange,
    Invalid,
}

impl StatusFailure {
    fn message(self) -> &'static str {
        match self {
            Self::TokenUnavailable => "Control token unavailable.",
            Self::NotConnected => "Core not connected.",
            Self::Exchange => "Core control exchange failed.",
            Self::Invalid => "Core status reply was invalid.",
        }
    }

    fn state(self) -> &'static str {
        match self {
            Self::TokenUnavailable => "token_unavailable",
            Self::NotConnected => "not_connected",
            Self::Exchange | Self::Invalid => "unavailable",
        }
    }
}

fn status_reply(profile: &Path, frame: &str) -> Result<StatusReport, StatusFailure> {
    let mut stream = open_socket(profile).map_err(|error| match error {
        OpenError::NotConnected => StatusFailure::NotConnected,
        OpenError::Exchange => StatusFailure::Exchange,
    })?;
    status_exchange(&mut stream, frame)
}

fn status_exchange(stream: &mut UnixStream, frame: &str) -> Result<StatusReport, StatusFailure> {
    let reply =
        exchange(stream, frame.as_bytes(), STATUS_REPLY_LIMIT).map_err(|error| match error {
            ExchangeError::Io => StatusFailure::Exchange,
            ExchangeError::TooLarge | ExchangeError::Invalid => StatusFailure::Invalid,
        })?;
    decode_status_report(&reply).map_err(|_| StatusFailure::Invalid)
}

fn status(profile: &Path) -> Result<StatusReport, StatusFailure> {
    let token = read_token(profile).map_err(|_| StatusFailure::TokenUnavailable)?;
    status_reply(profile, &status_frame(&token))
}

pub(crate) fn stop(profile: &Path, begin_write: impl FnOnce() -> bool) -> Result<(), String> {
    let token = read_token(profile).map_err(|_| "Control token unavailable.".to_owned())?;
    let mut stream = open_socket(profile).map_err(|error| {
        match error {
            OpenError::NotConnected => StatusFailure::NotConnected,
            OpenError::Exchange => StatusFailure::Exchange,
        }
        .message()
        .to_owned()
    })?;
    // No bytes were sent before token + authenticated socket admission. Mark
    // immediately before the first possible write, not after a reply: a
    // partial/failed write can leave execution ambiguous.
    if !begin_write() {
        return Err("Core stop already requested or no longer authorized.".into());
    }
    match status_exchange(&mut stream, &stop_frame(&token)) {
        Ok(report) if report.reply == StatusReply::LeaseHeldStorageNotOpened => Ok(()),
        Ok(_) => Err("Core refused the stop request.".to_owned()),
        Err(failure) => Err(failure.message().to_owned()),
    }
}

#[derive(serde::Serialize)]
pub struct CoreStatus {
    pub profile: Option<String>,
    pub admitted: bool,
    pub core: &'static str,
    pub lease: Option<&'static str>,
    pub storage: Option<&'static str>,
    pub message: String,
    pub version: &'static str,
    pub core_version: Option<String>,
    pub platform: &'static str,
}

fn core_status_for(profile: Option<&Path>) -> CoreStatus {
    let version = env!("CARGO_PKG_VERSION");
    let platform = std::env::consts::OS;
    let Some(profile) = profile else {
        return CoreStatus {
            profile: None,
            admitted: false,
            core: "no_profile",
            lease: None,
            storage: None,
            message: "No profile admitted. Launch with --profile <path>.".to_owned(),
            version,
            core_version: None,
            platform,
        };
    };
    let profile_text = Some(profile.to_string_lossy().into_owned());
    match status(profile) {
        Ok(report) if report.reply == StatusReply::LeaseHeldStorageNotOpened => CoreStatus {
            profile: profile_text,
            admitted: true,
            core: "running",
            lease: Some("held"),
            storage: Some("not_opened"),
            message: "Core running — lease held, storage not opened.".to_owned(),
            version,
            core_version: report.version,
            platform,
        },
        Ok(_) => CoreStatus {
            profile: profile_text,
            admitted: true,
            core: "refused",
            lease: None,
            storage: None,
            message: "Core refused the status request.".to_owned(),
            version,
            core_version: None,
            platform,
        },
        Err(failure) => CoreStatus {
            profile: profile_text,
            admitted: true,
            core: failure.state(),
            lease: None,
            storage: None,
            message: failure.message().to_owned(),
            version,
            core_version: None,
            platform,
        },
    }
}

#[tauri::command]
pub async fn activity_list(
    state: tauri::State<'_, ActivityState>,
) -> Result<wire::ActivityListData, String> {
    let profile = state
        .profile
        .clone()
        .ok_or_else(|| "Core not connected.".to_owned())?;
    tauri::async_runtime::spawn_blocking(move || list(&profile))
        .await
        .map_err(|_| "Activity request failed.".to_owned())?
}

#[tauri::command]
pub async fn activity_detail(
    state: tauri::State<'_, ActivityState>,
    id: String,
) -> Result<wire::ActivityJobDetail, String> {
    let profile = state
        .profile
        .clone()
        .ok_or_else(|| "Core not connected.".to_owned())?;
    tauri::async_runtime::spawn_blocking(move || detail(&profile, &id))
        .await
        .map_err(|_| "Activity request failed.".to_owned())?
}

use crate::lifecycle::Lifecycle;

#[derive(serde::Serialize)]
pub struct DesktopStatus {
    #[serde(flatten)]
    status: CoreStatus,
    owned: bool,
    can_start: bool,
    owner_busy: bool,
}

#[tauri::command]
pub async fn core_status(
    state: tauri::State<'_, ActivityState>,
    lifecycle: tauri::State<'_, Lifecycle>,
) -> Result<DesktopStatus, String> {
    let profile = state.profile.clone();
    let status = tauri::async_runtime::spawn_blocking(move || core_status_for(profile.as_deref()))
        .await
        .map_err(|_| "Core status request failed.".to_owned())?;
    let (owned, can_start, owner_busy) = lifecycle.controls_with_busy();
    Ok(DesktopStatus {
        status,
        owned,
        can_start,
        owner_busy,
    })
}

#[tauri::command]
pub async fn core_start(lifecycle: tauri::State<'_, Lifecycle>) -> Result<(), String> {
    lifecycle.request(false, true).await
}

#[tauri::command]
pub async fn core_stop(lifecycle: tauri::State<'_, Lifecycle>) -> Result<(), String> {
    lifecycle.request(true, false).await
}

#[tauri::command]
pub async fn core_restart(lifecycle: tauri::State<'_, Lifecycle>) -> Result<(), String> {
    lifecycle.request(true, true).await
}

#[tauri::command]
pub async fn tools_state(
    app_state: tauri::State<'_, ActivityState>,
) -> Result<state::ToolsStateData, String> {
    let profile = app_state
        .profile
        .clone()
        .ok_or_else(|| "Core not connected.".to_owned())?;
    tauri::async_runtime::spawn_blocking(move || tools_state_for(&profile))
        .await
        .map_err(|_| "Core state request failed.".to_owned())?
}

#[tauri::command]
pub async fn connections_state(
    app_state: tauri::State<'_, ActivityState>,
) -> Result<state::ConnectionsStateData, String> {
    let profile = app_state
        .profile
        .clone()
        .ok_or_else(|| "Core not connected.".to_owned())?;
    tauri::async_runtime::spawn_blocking(move || connections_state_for(&profile))
        .await
        .map_err(|_| "Core state request failed.".to_owned())?
}

#[tauri::command]
pub async fn settings_summary(
    app_state: tauri::State<'_, ActivityState>,
) -> Result<state::SettingsSummaryData, String> {
    let profile = app_state
        .profile
        .clone()
        .ok_or_else(|| "Core not connected.".to_owned())?;
    tauri::async_runtime::spawn_blocking(move || settings_summary_for(&profile))
        .await
        .map_err(|_| "Core state request failed.".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
    use std::sync::atomic::{AtomicU64, Ordering};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let base = std::env::temp_dir().canonicalize().unwrap();
            let path = base.join(format!(
                "comgu5-desktop-activity-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn parse(args: &[&str]) -> Result<Option<PathBuf>, ()> {
        parse_profile_arg(args.iter().copied().map(OsString::from))
    }

    #[test]
    fn profile_argument_is_optional_and_exact() {
        assert_eq!(parse(&["comgu5-desktop"]), Ok(None));
        assert_eq!(
            parse(&[
                "comgu5-desktop",
                "--profile",
                "/home/user/.local/share/comgu5"
            ]),
            Ok(Some(PathBuf::from("/home/user/.local/share/comgu5")))
        );
        for bad in [
            &["comgu5-desktop", "--profile"][..],
            &["comgu5-desktop", "--profile", ""],
            &["comgu5-desktop", "--profile", "--json"],
            &["comgu5-desktop", "--profile", "/a/comgu5", "extra"],
            &["comgu5-desktop", "--profile", "a", "--profile", "b"],
        ] {
            assert_eq!(parse(bad), Err(()), "{bad:?}");
        }
    }

    #[test]
    fn frames_are_exact_and_ids_are_bounded() {
        assert_eq!(
            list_frame(TOKEN),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"activity.list\"}}\n")
        );
        assert_eq!(
            detail_frame(TOKEN, "job-12").unwrap(),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"activity.detail\",\"id\":\"job-12\"}}\n")
        );
        assert_eq!(
            status_frame(TOKEN),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"status\"}}\n")
        );
        assert_eq!(
            stop_frame(TOKEN),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"shutdown\"}}\n")
        );
        assert_eq!(
            tools_state_frame(TOKEN),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"tools.state\"}}\n")
        );
        assert_eq!(
            connections_state_frame(TOKEN),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"connections.state\"}}\n")
        );
        assert_eq!(
            settings_summary_frame(TOKEN),
            format!("{{\"token\":\"{TOKEN}\",\"method\":\"settings.summary\"}}\n")
        );
        assert!(detail_frame(TOKEN, "job 12").is_err());
        assert!(detail_frame(TOKEN, "").is_err());
    }

    #[test]
    fn token_requires_private_owned_regular_hex_file() {
        let scratch = Scratch::new();
        assert!(read_token(&scratch.0).is_err());
        let path = scratch.0.join("control.token");
        fs::write(&path, format!("{TOKEN}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read_token(&scratch.0).unwrap(), TOKEN);
        fs::write(&path, TOKEN).unwrap();
        assert_eq!(read_token(&scratch.0).unwrap(), TOKEN);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_token(&scratch.0).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&path, format!("{TOKEN}\n\n")).unwrap();
        assert!(read_token(&scratch.0).is_err());
        fs::remove_file(&path).unwrap();
        let other = scratch.0.join("other");
        fs::write(&other, format!("{TOKEN}\n")).unwrap();
        fs::set_permissions(&other, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&other, &path).unwrap();
        assert!(read_token(&scratch.0).is_err());
    }

    #[test]
    fn stop_marks_only_once_the_first_write_is_possible() {
        let scratch = Scratch::new();
        let attempted = std::cell::Cell::new(false);
        let begin = || {
            attempted.set(true);
            true
        };
        assert!(stop(&scratch.0, begin).is_err());
        assert!(!attempted.get());
        let path = scratch.0.join("control.token");
        fs::write(&path, TOKEN).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(stop(&scratch.0, begin).is_err()); // no listening socket
        assert!(!attempted.get());
        let socket = scratch.0.join("control.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut frame = Vec::new();
            // Receive the actual stop, then close with no answer: ambiguous.
            std::io::BufRead::read_until(&mut std::io::BufReader::new(stream), b'\n', &mut frame)
                .unwrap();
            assert_eq!(frame, stop_frame(TOKEN).as_bytes());
        });
        assert!(stop(&scratch.0, begin).is_err());
        assert!(attempted.get());
        server.join().unwrap();
    }

    #[test]
    fn refusal_messages_are_fixed() {
        assert_eq!(
            decode_error(wire::ActivityDecodeError::Refused(
                wire::ActivityError::Denied
            )),
            "Core refused the activity request."
        );
        assert_eq!(
            decode_error(wire::ActivityDecodeError::Refused(
                wire::ActivityError::NotFound
            )),
            "Job not found."
        );
        assert_eq!(
            decode_error(wire::ActivityDecodeError::InvalidReply),
            "Activity reply was invalid."
        );
    }

    #[test]
    fn status_failure_messages_are_fixed() {
        assert_eq!(
            StatusFailure::TokenUnavailable.message(),
            "Control token unavailable."
        );
        assert_eq!(StatusFailure::NotConnected.message(), "Core not connected.");
        assert_eq!(
            StatusFailure::Exchange.message(),
            "Core control exchange failed."
        );
        assert_eq!(
            StatusFailure::Invalid.message(),
            "Core status reply was invalid."
        );
        assert_eq!(StatusFailure::NotConnected.state(), "not_connected");
        assert_eq!(StatusFailure::TokenUnavailable.state(), "token_unavailable");
        assert_eq!(StatusFailure::Exchange.state(), "unavailable");
        assert_eq!(StatusFailure::Invalid.state(), "unavailable");
    }

    #[test]
    fn state_failure_messages_are_fixed() {
        assert_eq!(
            state_error(state::StateDecodeError::Refused(state::StateError::Denied)),
            "Core refused the state request."
        );
        assert_eq!(
            state_error(state::StateDecodeError::Refused(
                state::StateError::Unavailable
            )),
            "Core state unavailable."
        );
        assert_eq!(
            state_error(state::StateDecodeError::Refused(state::StateError::Invalid)),
            "Invalid request."
        );
        assert_eq!(
            state_error(state::StateDecodeError::TooLarge),
            "Core state reply was too large."
        );
        assert_eq!(
            state_error(state::StateDecodeError::Truncated),
            "Core state reply was invalid."
        );
        assert_eq!(
            state_error(state::StateDecodeError::TrailingData),
            "Core state reply was invalid."
        );
        assert_eq!(
            state_error(state::StateDecodeError::InvalidReply),
            "Core state reply was invalid."
        );
    }

    #[test]
    fn state_decoders_use_the_shared_codec_and_refuse_bad_replies() {
        let denied = b"{\"ok\":false,\"error\":\"Control request denied\"}\n";
        assert_eq!(
            decode_tools_state_reply(denied),
            Err("Core refused the state request.".to_owned())
        );
        assert_eq!(
            decode_connections_state_reply(denied),
            Err("Core refused the state request.".to_owned())
        );
        assert_eq!(
            decode_settings_summary_reply(denied),
            Err("Core refused the state request.".to_owned())
        );
        let unavailable = b"{\"ok\":false,\"error\":\"state unavailable\"}\n";
        assert_eq!(
            decode_tools_state_reply(unavailable),
            Err("Core state unavailable.".to_owned())
        );
        assert_eq!(
            decode_connections_state_reply(unavailable),
            Err("Core state unavailable.".to_owned())
        );
        assert_eq!(
            decode_settings_summary_reply(unavailable),
            Err("Core state unavailable.".to_owned())
        );
        let invalid = b"{\"ok\":true,\"data\":{}}\n";
        assert_eq!(
            decode_tools_state_reply(invalid),
            Err("Core state reply was invalid.".to_owned())
        );
        assert_eq!(
            decode_connections_state_reply(invalid),
            Err("Core state reply was invalid.".to_owned())
        );
        assert_eq!(
            decode_settings_summary_reply(invalid),
            Err("Core state reply was invalid.".to_owned())
        );
    }

    #[test]
    fn core_status_without_a_profile_is_honest_and_fixed() {
        let status = core_status_for(None);
        assert_eq!(status.profile, None);
        assert!(!status.admitted);
        assert_eq!(status.core, "no_profile");
        assert_eq!(status.lease, None);
        assert_eq!(status.storage, None);
        assert_eq!(status.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(status.core_version, None);
        assert_eq!(status.platform, std::env::consts::OS);
        assert_eq!(
            status.message,
            "No profile admitted. Launch with --profile <path>."
        );
    }
}
