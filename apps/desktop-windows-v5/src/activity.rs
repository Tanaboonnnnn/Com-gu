//! Read-only Activity client for the Windows desktop shell.
//!
//! The webview never touches the local control pipe or the profile token.
//! These Tauri commands read the admitted profile's private token, send one
//! bounded `activity.list` / `activity.detail` request over the deterministic
//! local named pipe, and decode the bounded reply. Every failure is closed.

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

#[path = "../../../native/crates/comgu-local-control/src/activity.rs"]
pub(crate) mod wire;
#[path = "../../../native/crates/comgu-local-control/src/windows_client.rs"]
mod windows_client;

const SECURITY_SQOS_PRESENT: u32 = 0x0010_0000;
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;

#[derive(Clone, Default)]
pub struct ActivityState {
    profile: Option<PathBuf>,
}

impl ActivityState {
    pub fn new(profile: Option<PathBuf>) -> Self {
        Self { profile }
    }
}

/// Parse an optional explicit `--profile <path>` launch argument. The private
/// Core-launched marker shape is left to `home_bootstrap`; a launch that
/// carries `--profile` must carry only that exact pair.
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
    windows_client::admit_profile(path).map_err(|_| ())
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

fn request(profile: &Path, frame: &[u8]) -> Result<Vec<u8>, String> {
    let name = windows_client::pipe_name(profile);
    let mut pipe = OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION)
        .open(&name)
        .map_err(|_| "Core not connected.".to_owned())?;
    pipe.write_all(frame)
        .map_err(|_| "Core control exchange failed.".to_owned())?;
    pipe.flush()
        .map_err(|_| "Core control exchange failed.".to_owned())?;
    let mut reply = Vec::with_capacity(1024);
    let mut chunk = [0_u8; 4096];
    loop {
        if reply.len() > wire::ACTIVITY_REPLY_LIMIT {
            return Err("Activity reply was too large.".to_owned());
        }
        let read = pipe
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
    let token = windows_client::read_token(profile)
        .map_err(|_| "Control token unavailable.".to_owned())?;
    let reply = request(profile, list_frame(&token).as_bytes())?;
    wire::decode_list_reply(&reply).map_err(decode_error)
}

pub fn detail(profile: &Path, id: &str) -> Result<wire::ActivityJobDetail, String> {
    let token = windows_client::read_token(profile)
        .map_err(|_| "Control token unavailable.".to_owned())?;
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

    fn parse(args: &[&str]) -> Result<Option<PathBuf>, ()> {
        parse_profile_arg(args.iter().copied().map(OsString::from))
    }

    #[test]
    fn profile_argument_is_optional_and_exact() {
        assert_eq!(parse(&["ComGu5Desktop.exe"]), Ok(None));
        assert_eq!(
            parse(&["ComGu5Desktop.exe", "--comgu-private-home-v1", "10", "20"]),
            Ok(None)
        );
        assert_eq!(
            parse(&["ComGu5Desktop.exe", "--profile", r"D:\data\comgu5"]),
            Ok(Some(PathBuf::from(r"D:\data\comgu5")))
        );
        for bad in [
            &["ComGu5Desktop.exe", "--profile"][..],
            &["ComGu5Desktop.exe", "--profile", ""],
            &["ComGu5Desktop.exe", "--profile", "--json"],
            &["ComGu5Desktop.exe", "--profile", r"D:\data\comgu5", "extra"],
            &["ComGu5Desktop.exe", "--profile", "a", "--profile", "b"],
            &[
                "ComGu5Desktop.exe",
                "--comgu-private-home-v1",
                "10",
                "20",
                "--profile",
                r"D:\data\comgu5",
            ],
        ] {
            assert_eq!(parse(bad), Err(()), "{bad:?}");
        }
    }

    #[test]
    fn frames_are_exact_and_ids_are_bounded() {
        let token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        assert_eq!(
            list_frame(token),
            format!("{{\"token\":\"{token}\",\"method\":\"activity.list\"}}\n")
        );
        assert_eq!(
            detail_frame(token, "job-12").unwrap(),
            format!("{{\"token\":\"{token}\",\"method\":\"activity.detail\",\"id\":\"job-12\"}}\n")
        );
        assert!(detail_frame(token, "job 12").is_err());
        assert!(detail_frame(token, "").is_err());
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
