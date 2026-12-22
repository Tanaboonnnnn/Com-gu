#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
fn main() -> ExitCode {
    use comgu_profile::ProfileLease;
    use comgu_runtime_owner::{MailboxCapacity, StatusHost};
    use comgu_windows_owner_fs::{LocalCoreDefaults, run_own_local_core_start_or_setup};

    let Ok(capacity) = MailboxCapacity::new(8) else {
        return ExitCode::FAILURE;
    };
    run_own_local_core_start_or_setup(move |defaults, stop| {
        let lease = match defaults {
            LocalCoreDefaults::Existing(defaults) => {
                ProfileLease::from_windows_existing_local_defaults(defaults)
            }
            LocalCoreDefaults::Fresh(defaults) => {
                ProfileLease::from_windows_committed_fresh(defaults)
            }
        };
        let Ok(host) = StatusHost::start(lease, capacity) else {
            return ExitCode::FAILURE;
        };
        // This closure runs on the same private background owner thread that
        // verified or committed the record. No listener, bearer or Ready claim.
        stop.wait();
        if host.shutdown().is_err() {
            return ExitCode::FAILURE;
        }
        ExitCode::SUCCESS
    })
    .unwrap_or(ExitCode::FAILURE)
}

#[cfg(not(all(windows, target_arch = "x86_64", target_env = "msvc")))]
fn main() -> ExitCode {
    ExitCode::FAILURE
}
