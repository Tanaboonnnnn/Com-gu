#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
fn main() -> ExitCode {
    use comgu_profile::ProfileLease;
    use comgu_runtime_owner::{MailboxCapacity, StatusHost};
    use comgu_windows_owner_fs::run_own_local_core_activation;

    let Ok(capacity) = MailboxCapacity::new(8) else {
        return ExitCode::FAILURE;
    };
    // This private target only uses an already established own-v5 record.
    // A missing or incomplete setup does not run the first-run writer.
    run_own_local_core_activation(move |defaults, stop| {
        let lease = ProfileLease::from_windows_existing_local_defaults(defaults);
        let Ok(host) = StatusHost::start(lease, capacity) else {
            return ExitCode::FAILURE;
        };
        // This closure runs on the same private background owner thread that
        // verified the record. No listener, bearer, provider or Ready claim.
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
