#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

#[cfg(any(all(windows, target_arch = "x86_64", target_env = "msvc"), test))]
fn exit_code(shutdown_completed: bool, handoff_finished: bool, pipe_failed: bool) -> ExitCode {
    if shutdown_completed && handoff_finished && !pipe_failed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
fn main() -> ExitCode {
    windows_entry::run()
}

#[cfg(not(all(windows, target_arch = "x86_64", target_env = "msvc")))]
fn main() -> ExitCode {
    ExitCode::FAILURE
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
mod windows_entry {
    use super::exit_code;
    use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig};
    use comgu_local_control::host::ControlHost;
    use comgu_local_control::token::read_token;
    use comgu_profile::{
        DisabledConnectorOutcome, DisabledConnectorWriteError, PrepareLocalMcpError, ProfileLease,
    };
    use comgu_windows_owner_fs::{
        ConnectorSaveNotice, HeldLocalWorkspaceQualification, HomeCoreObservation,
        LocalCoreDefaults, LocalWorkspaceIntent, LocalWorkspaceResult, PrepareCoreMcpNotice,
        VerifyCoreMcpNotice, installed_profile_path, run_own_local_core_with_preview,
    };
    use std::process::ExitCode;
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;

    const PIPE_RUNNING: u8 = 0;
    const PIPE_STOPPED: u8 = 1;
    const PIPE_FAILED: u8 = 2;

    struct RuntimeSlot {
        runtime: Option<CoreRuntime>,
        shutdown_completed: bool,
    }

    fn shutdown_runtime(shared: &Mutex<RuntimeSlot>) -> bool {
        let mut slot = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match slot.runtime.take() {
            Some(runtime) => {
                let completed = runtime.shutdown().completed();
                slot.shutdown_completed = completed;
                completed
            }
            None => slot.shutdown_completed,
        }
    }

    pub(super) fn run() -> ExitCode {
        run_own_local_core_with_preview(move |defaults, stop, home| {
            let lease = match defaults {
                LocalCoreDefaults::Existing(defaults) => {
                    ProfileLease::from_windows_existing_local_defaults(defaults)
                }
                LocalCoreDefaults::Fresh(defaults) => {
                    ProfileLease::from_windows_committed_fresh(defaults)
                }
            };
            let Ok(profile) = installed_profile_path() else {
                return ExitCode::FAILURE;
            };
            let lease = Arc::new(lease);
            let lease_weak = Arc::downgrade(&lease);
            let mut config = CoreRuntimeConfig::new(&profile)
                .with_capabilities(comgu_core_runtime::desktop_capabilities());
            if let Some(backend) = comgu_core_runtime::cua_desktop_backend() {
                config = config.with_desktop_backend(backend);
            }
            let runtime = match CoreRuntime::start_shared(config, lease) {
                Ok(runtime) => runtime,
                Err(_) => return ExitCode::FAILURE,
            };
            let dispatch = runtime.dispatch();
            let shared = Arc::new(Mutex::new(RuntimeSlot {
                runtime: Some(runtime),
                shutdown_completed: false,
            }));
            let pipe_outcome = Arc::new(AtomicU8::new(PIPE_RUNNING));

            let pipe_shared = Arc::clone(&shared);
            let pipe_profile = profile.clone();
            let pipe_outcome_thread = Arc::clone(&pipe_outcome);
            let pipe = thread::Builder::new()
                .name("comgu-local-control".into())
                .spawn(move || {
                    let stopped = match read_token(&pipe_profile) {
                        Ok(token) => match token.challenge() {
                            Ok(challenge) => ControlHost::new(&challenge, dispatch)
                                .serve_windows(&pipe_profile)
                                .is_ok(),
                            Err(_) => false,
                        },
                        Err(_) => false,
                    };
                    pipe_outcome_thread.store(
                        if stopped { PIPE_STOPPED } else { PIPE_FAILED },
                        Ordering::Release,
                    );
                    let _ = shutdown_runtime(&pipe_shared);
                });
            if pipe.is_err() {
                let _ = shutdown_runtime(&shared);
                return ExitCode::FAILURE;
            }

            let observe_lease = lease_weak.clone();
            let save_lease = lease_weak.clone();
            let prepare_lease = lease_weak.clone();
            let verify_lease = lease_weak.clone();
            let preview_lease = lease_weak;
            let mut disabled_record = None;
            let mut prepared_record = None;
            let mut pending_workspace: Option<HeldLocalWorkspaceQualification> = None;

            let attempt = home.dispatch_with_workspace_preview_until_close(
                stop,
                || {
                    observe_lease
                        .upgrade()
                        .map(|_| HomeCoreObservation::LeaseHeldStorageNotOpened)
                },
                |permit| {
                    let Some(lease) = save_lease.upgrade() else {
                        return ConnectorSaveNotice::NotSaved;
                    };
                    match lease.save_disabled_connector_defaults(permit) {
                        Ok(record) => {
                            let outcome = record.outcome();
                            let _previous = disabled_record.replace(record);
                            match outcome {
                                DisabledConnectorOutcome::Saved => ConnectorSaveNotice::Saved,
                                DisabledConnectorOutcome::AlreadyDisabled => {
                                    ConnectorSaveNotice::AlreadyDisabled
                                }
                            }
                        }
                        Err(DisabledConnectorWriteError::NotPublished(_)) => {
                            ConnectorSaveNotice::NotSaved
                        }
                        Err(
                            DisabledConnectorWriteError::StageMayRemain(_)
                            | DisabledConnectorWriteError::PublicationUnknown(_),
                        ) => ConnectorSaveNotice::Unconfirmed,
                    }
                },
                |permit| {
                    let Some(lease) = prepare_lease.upgrade() else {
                        return PrepareCoreMcpNotice::NotPrepared;
                    };
                    if prepared_record.is_some() {
                        return PrepareCoreMcpNotice::Occupied;
                    }
                    match lease.prepare_local_core_mcp(permit) {
                        Ok(prepared) => {
                            prepared_record = Some(prepared);
                            PrepareCoreMcpNotice::Prepared
                        }
                        Err(PrepareLocalMcpError::Occupied) => PrepareCoreMcpNotice::Occupied,
                        Err(PrepareLocalMcpError::NotPublished(_)) => {
                            PrepareCoreMcpNotice::NotPrepared
                        }
                        Err(
                            PrepareLocalMcpError::StageMayRemain(_)
                            | PrepareLocalMcpError::PublicationUnknown(_),
                        ) => PrepareCoreMcpNotice::Unconfirmed,
                    }
                },
                |permit| {
                    let Some(lease) = verify_lease.upgrade() else {
                        return VerifyCoreMcpNotice::NotVerified;
                    };
                    match lease.verify_local_core_mcp(permit) {
                        Ok(observed) => match observed.completion() {
                            Ok(()) => VerifyCoreMcpNotice::Verified,
                            Err(_) => VerifyCoreMcpNotice::NotVerified,
                        },
                        Err(_) => VerifyCoreMcpNotice::NotVerified,
                    }
                },
                |request| {
                    let Some(lease) = preview_lease.upgrade() else {
                        return match request {
                            LocalWorkspaceIntent::Inspect(_) => {
                                LocalWorkspaceResult::Qualified(None)
                            }
                            LocalWorkspaceIntent::Read(_) => LocalWorkspaceResult::Snapshot(None),
                            LocalWorkspaceIntent::Discard(_) => LocalWorkspaceResult::Discarded,
                        };
                    };
                    if pending_workspace
                        .as_ref()
                        .is_some_and(|held| held.remaining().is_none())
                    {
                        pending_workspace = None;
                    }
                    match request {
                        LocalWorkspaceIntent::Inspect(permit) => {
                            if pending_workspace.is_some() {
                                return LocalWorkspaceResult::Qualified(None);
                            }
                            match lease.inspect_local_workspace(permit) {
                                Ok((qualified, offer)) if qualified.remaining().is_some() => {
                                    pending_workspace = Some(qualified);
                                    LocalWorkspaceResult::Qualified(Some(offer))
                                }
                                _ => LocalWorkspaceResult::Qualified(None),
                            }
                        }
                        LocalWorkspaceIntent::Read(permit) => {
                            let matches = pending_workspace
                                .as_ref()
                                .is_some_and(|held| held.matches_content(&permit));
                            if !matches {
                                return LocalWorkspaceResult::Snapshot(None);
                            }
                            let Some(qualified) = pending_workspace.take() else {
                                return LocalWorkspaceResult::Snapshot(None);
                            };
                            match lease.preview_local_workspace(qualified, permit) {
                                Ok(completed) => match completed.for_reply() {
                                    Some((view, hold)) => {
                                        drop(hold);
                                        LocalWorkspaceResult::Snapshot(Some(view))
                                    }
                                    None => LocalWorkspaceResult::Snapshot(None),
                                },
                                Err(_) => LocalWorkspaceResult::Snapshot(None),
                            }
                        }
                        LocalWorkspaceIntent::Discard(offer) => {
                            if pending_workspace
                                .as_ref()
                                .is_some_and(|held| held.matches_offer(&offer))
                            {
                                pending_workspace = None;
                            }
                            LocalWorkspaceResult::Discarded
                        }
                    }
                },
            );
            let shutdown_finished = shutdown_runtime(&shared);
            let handoff_finished = attempt.finish_after_close();
            let pipe_failed = pipe_outcome.load(Ordering::Acquire) == PIPE_FAILED;
            exit_code(shutdown_finished, handoff_finished, pipe_failed)
        })
        .unwrap_or(ExitCode::FAILURE)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn shutdown_runtime_reuses_the_recorded_result_when_already_stopped() {
            let completed = Mutex::new(RuntimeSlot {
                runtime: None,
                shutdown_completed: true,
            });
            assert!(shutdown_runtime(&completed));
            let incomplete = Mutex::new(RuntimeSlot {
                runtime: None,
                shutdown_completed: false,
            });
            assert!(!shutdown_runtime(&incomplete));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_code_requires_completed_shutdown_handoff_and_pipe() {
        assert_eq!(exit_code(true, true, false), ExitCode::SUCCESS);
        assert_eq!(exit_code(false, true, false), ExitCode::FAILURE);
        assert_eq!(exit_code(true, false, false), ExitCode::FAILURE);
        assert_eq!(exit_code(true, true, true), ExitCode::FAILURE);
    }
}
