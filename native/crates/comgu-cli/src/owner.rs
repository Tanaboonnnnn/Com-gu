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

    enum NativeStateFailure {
        Refused,
        Unavailable,
    }

    impl NativeStateFailure {
        fn message(self) -> &'static str {
            match self {
                Self::Refused => "ComGu existing native state refused.",
                Self::Unavailable => "ComGu native state could not be created.",
            }
        }
    }

    pub(super) fn start(profile: &Path, no_color: bool) -> ExitCode {
        let depth = style::stderr_depth(no_color);
        let admitted = match crate::profile::admit_or_create(profile) {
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
        let settings = match Settings::load(&admitted) {
            Ok(settings) => settings,
            Err(_) => return refuse(depth, "ComGu settings refused."),
        };
        if let Err(failure) = ensure_native_state(&lease, &admitted) {
            return refuse(depth, failure.message());
        }
        let mut config = CoreRuntimeConfig::new(admitted.clone())
            .with_settings(settings)
            .with_capabilities(comgu_core_runtime::desktop_capabilities());
        if let Some(backend) = comgu_core_runtime::cua_desktop_backend() {
            config = config.with_desktop_backend(backend);
        }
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

    #[cfg(target_os = "linux")]
    pub(super) fn offline_admin(
        profile: &Path,
        action: crate::admin::Action,
    ) -> Result<(), &'static str> {
        use crate::admin::Action;
        use comgu_core_runtime::SettingsEdit;
        let setup = matches!(&action, Action::Setup(_));
        let admitted = if setup {
            crate::profile::admit_or_create(profile)
        } else {
            crate::profile::admit(profile)
        }
        .map_err(|_| "ComGu profile location refused.")?;
        let lease = ProfileLease::try_acquire(&admitted).map_err(|error| match error {
            LeaseError::Busy => {
                "ComGu profile already has an owner; stop it or use its Desktop settings."
            }
            _ => "ComGu profile ownership could not be proven.",
        })?;
        // Read and validate settings while exclusively leased, before any
        // bootstrap or edit. Never repair or overwrite malformed state.
        Settings::load(&admitted).map_err(|_| "ComGu settings refused.")?;
        if setup {
            ensure_native_state(&lease, &admitted).map_err(NativeStateFailure::message)?;
        } else if !matches!(lease.open_existing_native_state(), Ok(Some(_))) {
            return Err("ComGu native state refused. Run setup on an unconfigured profile.");
        }
        let edit = match action {
            Action::Setup(None) => return Ok(()),
            Action::Setup(Some(root)) | Action::AddRoot(root) => SettingsEdit::Add(root),
            Action::RemoveRoot(alias) => SettingsEdit::Remove(alias),
            Action::Permission(name, enabled) if name == "read-only" => {
                SettingsEdit::ReadOnly(enabled)
            }
            Action::Permission(name, enabled) => SettingsEdit::Permission { name, enabled },
            Action::Provider(name, enabled) => SettingsEdit::ProviderEnabled { name, enabled },
        };
        Settings::edit(&admitted, edit).map_err(|_| "ComGu settings change refused.")
    }

    /// A fresh admitted profile has no `native-state-v5` directory yet; the
    /// owner creates the private state directory and default settings through
    /// `comgu-linux-location` under the held lease. An existing directory is
    /// still verified strictly and never repaired or replaced.
    #[cfg(target_os = "linux")]
    fn ensure_native_state(lease: &ProfileLease, profile: &Path) -> Result<(), NativeStateFailure> {
        match lease.open_existing_native_state() {
            Ok(Some(_)) => Ok(()),
            Ok(None) => {
                comgu_linux_location::create_fresh_profile_state(profile)
                    .map_err(|_| NativeStateFailure::Unavailable)?;
                match lease.open_existing_native_state() {
                    Ok(Some(_)) => Ok(()),
                    _ => Err(NativeStateFailure::Refused),
                }
            }
            Err(_) => Err(NativeStateFailure::Refused),
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn ensure_native_state(
        _lease: &ProfileLease,
        profile: &Path,
    ) -> Result<(), NativeStateFailure> {
        let path = profile.join(comgu_linux_location::NATIVE_STATE_DIR);
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                if valid_state_dir(&meta) {
                    Ok(())
                } else {
                    Err(NativeStateFailure::Refused)
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                comgu_linux_location::create_fresh_profile_state(profile)
                    .map_err(|_| NativeStateFailure::Unavailable)?;
                let meta = fs::symlink_metadata(&path).map_err(|_| NativeStateFailure::Refused)?;
                if valid_state_dir(&meta) {
                    Ok(())
                } else {
                    Err(NativeStateFailure::Refused)
                }
            }
            Err(_) => Err(NativeStateFailure::Refused),
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn valid_state_dir(meta: &fs::Metadata) -> bool {
        let Some(owner) = comgu_linux_location::effective_uid() else {
            return false;
        };
        meta.is_dir()
            && !meta.file_type().is_symlink()
            && meta.uid() == owner
            && meta.mode() & 0o7777 == 0o700
    }
}

#[cfg(target_os = "linux")]
pub fn offline_admin(profile: &Path, action: crate::admin::Action) -> Result<(), &'static str> {
    unix::offline_admin(profile, action)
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
