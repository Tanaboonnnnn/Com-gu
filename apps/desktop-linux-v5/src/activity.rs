//! Read-only Activity client for the Linux desktop shell.
//!
//! The webview never touches the local control socket or the profile token.
//! These Tauri commands read the admitted profile's private token, send one
//! bounded `activity.list` / `activity.detail` request over the same-owner
//! mode-0600 Unix socket, and decode the bounded reply. Every failure is
//! closed.

use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::fs::{FileType, Mode, OFlags, fstat, open};

#[path = "../../../native/crates/comgu-local-control/src/activity.rs"]
pub(crate) mod wire;

const TOKEN_LEN: usize = 64;
const IO_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Default)]
pub struct ActivityState {
    profile: Option<PathBuf>,
}

impl ActivityState {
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

fn request(profile: &Path, frame: &[u8]) -> Result<Vec<u8>, String> {
    let owner = comgu_linux_location::effective_uid()
        .ok_or_else(|| "Core not connected.".to_owned())?;
    let socket = profile.join("control.sock");
    let stat = std::fs::symlink_metadata(&socket)
        .map_err(|_| "Core not connected.".to_owned())?;
    if !stat.file_type().is_socket()
        || stat.uid() != owner
        || stat.mode() & 0o7777 != 0o600
        || stat.nlink() != 1
    {
        return Err("Core not connected.".to_owned());
    }
    let mut stream = UnixStream::connect(&socket).map_err(|_| "Core not connected.".to_owned())?;
    if comgu_linux_location::socket_peer_uid(&stream) != Some(owner) {
        return Err("Core not connected.".to_owned());
    }
    stream
        .set_read_timeout(Some(IO_TIMEOUT))
        .map_err(|_| "Core control exchange failed.".to_owned())?;
    stream
        .set_write_timeout(Some(IO_TIMEOUT))
        .map_err(|_| "Core control exchange failed.".to_owned())?;
    stream
        .write_all(frame)
        .map_err(|_| "Core control exchange failed.".to_owned())?;
    stream
        .flush()
        .map_err(|_| "Core control exchange failed.".to_owned())?;
    let mut reply = Vec::with_capacity(1024);
    let mut chunk = [0_u8; 4096];
    loop {
        if reply.len() > wire::ACTIVITY_REPLY_LIMIT {
            return Err("Activity reply was too large.".to_owned());
        }
        let read = stream
            .read(&mut chunk)
            .map_err(|_| "Core control exchange failed.".to_owned())?;
        if read == 0 {
            break;
        }
        reply.extend_from_slice(&chunk[..read]);
        if let Some(position) = reply.iter().position(|byte| *byte == b'\n') {
            if position + 1 != reply.len() {
                return Err("Activity reply was invalid.".to_owned());
            }
            return Ok(reply);
        }
    }
    Ok(reply)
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
            parse(&["comgu5-desktop", "--profile", "/home/user/.local/share/comgu5"]),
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
}
