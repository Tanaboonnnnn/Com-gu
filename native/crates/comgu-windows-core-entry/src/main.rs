#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
fn main() -> ExitCode {
    use comgu_profile::{
        DisabledConnectorOutcome, DisabledConnectorWriteError, PrepareLocalMcpError, ProfileLease,
    };
    use comgu_runtime_owner::{LeaseState, MailboxCapacity, StatusHost, StorageState};
    use comgu_windows_owner_fs::{
        ConnectorSaveNotice, HomeCoreObservation, LocalCoreDefaults, PrepareCoreMcpNotice,
        VerifyCoreMcpNotice, run_own_local_core_with_home,
    };
    use std::time::Duration;

    let Ok(capacity) = MailboxCapacity::new(8) else {
        return ExitCode::FAILURE;
    };
    run_own_local_core_with_home(move |defaults, stop, home| {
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
        // Observe actual bounded status after the one interactive request;
        // keep the same runtime lease through the independent close/join.
        let attempt = home.dispatch_with_local_mcp_verification_until_close(
            stop,
            || {
                let health = host.try_health().ok()?.wait(Duration::from_secs(1)).ok()?;
                match (health.lease, health.storage) {
                    (LeaseState::Held, StorageState::NotOpened) => {
                        Some(HomeCoreObservation::LeaseHeldStorageNotOpened)
                    }
                }
            },
            |permit| {
                let Ok(pending) = host.try_save_disabled_connector(permit) else {
                    return ConnectorSaveNotice::NotSaved;
                };
                match pending.wait(Duration::from_secs(2)) {
                    Ok(Ok(DisabledConnectorOutcome::Saved)) => ConnectorSaveNotice::Saved,
                    Ok(Ok(DisabledConnectorOutcome::AlreadyDisabled)) => {
                        ConnectorSaveNotice::AlreadyDisabled
                    }
                    Ok(Err(DisabledConnectorWriteError::NotPublished(_))) => {
                        ConnectorSaveNotice::NotSaved
                    }
                    _ => ConnectorSaveNotice::Unconfirmed,
                }
            },
            |permit| {
                let Ok(pending) = host.try_prepare_local_core_mcp(permit) else {
                    return PrepareCoreMcpNotice::NotPrepared;
                };
                match pending.wait(Duration::from_secs(2)) {
                    Ok(Ok(())) => PrepareCoreMcpNotice::Prepared,
                    Ok(Err(PrepareLocalMcpError::Occupied)) => PrepareCoreMcpNotice::Occupied,
                    Ok(Err(PrepareLocalMcpError::NotPublished(_))) => {
                        PrepareCoreMcpNotice::NotPrepared
                    }
                    _ => PrepareCoreMcpNotice::Unconfirmed,
                }
            },
            |permit| {
                let Ok(pending) = host.try_verify_local_core_mcp(permit) else {
                    return VerifyCoreMcpNotice::NotVerified;
                };
                match pending.wait(Duration::from_secs(2)) {
                    Ok(Ok(())) => VerifyCoreMcpNotice::Verified,
                    Ok(Err(_)) => VerifyCoreMcpNotice::NotVerified,
                    Err(_) => VerifyCoreMcpNotice::Unconfirmed,
                }
            },
        );
        let shutdown_finished = host.shutdown().is_ok();
        let handoff_finished = attempt.finish_after_close();
        if !shutdown_finished || !handoff_finished {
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
