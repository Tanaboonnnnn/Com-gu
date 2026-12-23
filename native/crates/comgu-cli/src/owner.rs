//! Explicit ordinary-user owner start (`start`).
//!
//! The owner acquires the per-profile lease before any mutable operation,
//! serves authenticated status and shutdown on the private local control
//! endpoint, and releases the lease only after the endpoint is retired.

use crate::style;
use comgu_profile::{LeaseError, ProfileLease};
use std::path::Path;
use std::process::ExitCode;

const REFUSED_EXIT: u8 = 78;

#[cfg(unix)]
mod unix {
    use super::*;
    use comgu_local_control::status_client::StatusReply;
    use comgu_local_control::token::{ControlToken, ensure_token};
    use comgu_local_control::transport;
    use comgu_local_control::{Method, Reply};
    use comgu_runtime_owner::{Health, LeaseState, MailboxCapacity, StatusHost, StorageState};
    #[cfg(not(target_os = "linux"))]
    use std::fs;
    #[cfg(not(target_os = "linux"))]
    use std::os::unix::fs::MetadataExt;
    use std::time::Duration;

    #[cfg(target_os = "linux")]
    const ADMISSION_TIMEOUT: Duration = Duration::from_secs(5);
    const HEALTH_TIMEOUT: Duration = Duration::from_secs(1);

    pub(super) fn start(profile: &Path, no_color: bool) -> ExitCode {
        let depth = style::stderr_depth(no_color);
        let admitted = match crate::profile::admit(profile) {
            Ok(admitted) => admitted,
            Err(()) => return refuse(depth, "ComGu profile location refused."),
        };
        let lease = match ProfileLease::try_acquire(&admitted) {
            Ok(lease) => lease,
            Err(LeaseError::Busy) => return refuse(depth, "ComGu profile already has an owner."),
            Err(LeaseError::UnsafeProfile) => {
                return refuse(depth, "ComGu profile ownership could not be proven.");
            }
            Err(LeaseError::Unavailable) => {
                return refuse(depth, "ComGu profile ownership is unavailable.");
            }
            Err(LeaseError::Unsupported) => {
                return refuse(depth, "ComGu profile ownership is unsupported.");
            }
        };
        if !existing_state_present(&lease, &admitted) {
            return refuse(depth, "ComGu existing native state refused.");
        }
        let token: ControlToken = match ensure_token(&admitted) {
            Ok(token) => token,
            Err(_) => return refuse(depth, "ComGu control token refused."),
        };
        let challenge = match token.challenge() {
            Ok(challenge) => challenge,
            Err(_) => return refuse(depth, "ComGu control token refused."),
        };
        let capacity = match MailboxCapacity::new(8) {
            Ok(capacity) => capacity,
            Err(_) => return refuse(depth, "ComGu runtime capacity refused."),
        };
        let host = match prepare_host(lease, capacity) {
            Ok(host) => host,
            Err(()) => return refuse(depth, "ComGu existing native state refused."),
        };
        let listener = match transport::unix::bind_private(&admitted) {
            Ok(listener) => listener,
            Err(_) => {
                let _ = host.shutdown();
                return refuse(depth, "ComGu control socket refused.");
            }
        };
        let served =
            transport::unix::serve_requests(&listener, &challenge, |request| {
                match request.method {
                    Method::Status => (Reply::Status(status_reply(&host)), false),
                    Method::Shutdown => {
                        (Reply::Status(StatusReply::LeaseHeldStorageNotOpened), true)
                    }
                    Method::ActivityList | Method::ActivityDetail => {
                        (comgu_activity::handle(&admitted, &request), false)
                    }
                    _ => (Reply::Status(StatusReply::Refused), false),
                }
            });
        drop(listener);
        let _ = transport::unix::remove_own(&admitted);
        let stopped = host.shutdown().is_ok();
        if served && stopped {
            ExitCode::SUCCESS
        } else {
            refuse(depth, "ComGu Core stopped with an error.")
        }
    }

    fn existing_state_present(lease: &ProfileLease, profile: &Path) -> bool {
        #[cfg(target_os = "linux")]
        {
            let _ = profile;
            matches!(lease.open_existing_native_state(), Ok(Some(_)))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = lease;
            let Ok(meta) = fs::symlink_metadata(profile.join("native-state-v5")) else {
                return false;
            };
            let Some(owner) = comgu_linux_location::effective_uid() else {
                return false;
            };
            meta.is_dir()
                && !meta.file_type().is_symlink()
                && meta.uid() == owner
                && meta.mode() & 0o7777 == 0o700
        }
    }

    fn prepare_host(lease: ProfileLease, capacity: MailboxCapacity) -> Result<StatusHost, ()> {
        #[cfg(target_os = "linux")]
        {
            let pending = StatusHost::prepare_existing_state(lease, capacity).map_err(|_| ())?;
            match pending.wait(ADMISSION_TIMEOUT) {
                Ok(host) => Ok(host),
                Err(unstarted) => {
                    let (_, draining) = unstarted.into_parts();
                    let _ = draining.join();
                    Err(())
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            StatusHost::start(lease, capacity).map_err(|_| ())
        }
    }

    fn status_reply(host: &StatusHost) -> StatusReply {
        let Ok(ticket) = host.try_health() else {
            return StatusReply::Refused;
        };
        match ticket.wait(HEALTH_TIMEOUT) {
            Ok(Health {
                lease: LeaseState::Held,
                storage: StorageState::NotOpened,
            }) => StatusReply::LeaseHeldStorageNotOpened,
            _ => StatusReply::Refused,
        }
    }
}

#[cfg(unix)]
pub fn start(profile: &Path, no_color: bool) -> ExitCode {
    unix::start(profile, no_color)
}

#[cfg(not(unix))]
pub fn start(profile: &Path, no_color: bool) -> ExitCode {
    let depth = style::stderr_depth(no_color);
    let admitted = match crate::profile::admit(profile) {
        Ok(admitted) => admitted,
        Err(()) => return refuse(depth, "ComGu profile location refused."),
    };
    match ProfileLease::try_acquire(&admitted) {
        Err(LeaseError::Unsupported) => refuse(
            depth,
            "ComGu profile ownership is not available on this platform.",
        ),
        Err(_) => refuse(depth, "ComGu profile ownership could not be proven."),
        Ok(_lease) => refuse(
            depth,
            "ComGu profile ownership is not available on this platform.",
        ),
    }
}

fn refuse(depth: style::ColorDepth, message: &str) -> ExitCode {
    use std::io::Write;
    let rendered = style::error(depth, message);
    let mut stderr = std::io::stderr().lock();
    let _ = stderr.write_all(rendered.as_bytes());
    ExitCode::from(REFUSED_EXIT)
}
