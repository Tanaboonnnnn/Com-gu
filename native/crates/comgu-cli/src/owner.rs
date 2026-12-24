//! Explicit ordinary-user owner start (`start`).
//!
//! The owner acquires the per-profile lease before any mutable operation,
//! composes and runs the in-process Core (durable jobs, approved-root files,
//! terminal process manager, loopback MCP listener and authenticated local
//! control), and releases the lease only after the endpoint is retired and the
//! runtime has shut down in reverse order.

use crate::style;
use comgu_profile::{LeaseError, ProfileLease};
use std::path::Path;
use std::process::ExitCode;

const REFUSED_EXIT: u8 = 78;

#[cfg(unix)]
mod unix {
    use super::*;
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig, RuntimeError, Settings};
    use comgu_local_control::transport;
    #[cfg(not(target_os = "linux"))]
    use std::fs;
    #[cfg(not(target_os = "linux"))]
    use std::os::unix::fs::MetadataExt;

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
        let settings = match Settings::load(&admitted) {
            Ok(settings) => settings,
            Err(_) => return refuse(depth, "ComGu settings refused."),
        };
        let config = CoreRuntimeConfig::new(admitted.clone()).with_settings(settings);
        let runtime = match CoreRuntime::start(config, lease) {
            Ok(runtime) => runtime,
            Err(RuntimeError::ControlToken) => {
                return refuse(depth, "ComGu control token refused.");
            }
            Err(RuntimeError::Settings) => return refuse(depth, "ComGu settings refused."),
            Err(_) => return refuse(depth, "ComGu Core runtime refused."),
        };
        let listener = match transport::unix::bind_private(&admitted) {
            Ok(listener) => listener,
            Err(_) => {
                let _ = runtime.shutdown();
                return refuse(depth, "ComGu control socket refused.");
            }
        };
        let served = runtime.serve_control_unix(&listener);
        drop(listener);
        let _ = transport::unix::remove_own(&admitted);
        let report = runtime.shutdown();
        if served && report.completed() {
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
