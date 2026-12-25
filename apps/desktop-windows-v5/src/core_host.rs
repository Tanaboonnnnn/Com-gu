//! In-process Core host for the single-app Windows desktop.
//!
//! Runs the same owner-start lifecycle as `comgu-windows-core-entry` on a
//! background thread: `run_own_local_core_hosted` qualifies the fixed own-v5
//! profile, acquires the single-instance `ProfileLease`, starts the shared
//! `CoreRuntime` and serves the authenticated local-control named pipe with
//! `ControlHost`. The Tauri window is the only visible window for an existing
//! profile; the native Core window is shown only when a genuinely absent first
//! root needs its explicit native Setup consent. The Tauri commands keep
//! talking to the same pipe and wire contract, and the authenticated
//! `shutdown` request ends the hosted Core session.

use crate::activity::ActivityState;
use comgu_core_runtime::{CoreRuntime, CoreRuntimeConfig};
use comgu_local_control::host::ControlHost;
use comgu_local_control::token::read_token;
use comgu_profile::ProfileLease;
use comgu_windows_owner_fs::{
    LocalCoreDefaults, installed_profile_path, run_own_local_core_hosted,
};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const PIPE_RUNNING: u8 = 0;
const PIPE_STOPPED: u8 = 1;
const PIPE_FAILED: u8 = 2;
const SHUTDOWN_WAIT: Duration = Duration::from_secs(5);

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

fn exit_code(shutdown_completed: bool, handoff_finished: bool, pipe_failed: bool) -> ExitCode {
    if shutdown_completed && handoff_finished && !pipe_failed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

struct Finished {
    done: Mutex<bool>,
    ready: Condvar,
    started: AtomicBool,
    shutdown_completed: AtomicBool,
}

impl Finished {
    fn new() -> Self {
        Self {
            done: Mutex::new(false),
            ready: Condvar::new(),
            started: AtomicBool::new(false),
            shutdown_completed: AtomicBool::new(false),
        }
    }

    fn mark_started(&self) {
        self.started.store(true, Ordering::Release);
        let _done = self
            .done
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.ready.notify_all();
    }

    fn started(&self) -> bool {
        self.started.load(Ordering::Acquire)
    }

    fn mark(&self) {
        let mut done = self
            .done
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *done = true;
        self.ready.notify_all();
    }

    fn wait_started(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut done = self
            .done
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while !*done && !self.started.load(Ordering::Acquire) {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            let (guard, result) = self
                .ready
                .wait_timeout(done, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            done = guard;
            if result.timed_out() && !*done && !self.started.load(Ordering::Acquire) {
                return false;
            }
        }
        true
    }

    fn wait(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut done = self
            .done
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while !*done {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            let (guard, result) = self
                .ready
                .wait_timeout(done, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            done = guard;
            if result.timed_out() && !*done {
                return false;
            }
        }
        true
    }
}

pub(crate) struct CoreHost {
    state: ActivityState,
    finished: Arc<Finished>,
}

impl CoreHost {
    pub fn serving(&self) -> bool {
        self.finished.started()
    }

    pub fn finished(&self) -> bool {
        self.finished.wait(Duration::ZERO)
    }

    pub fn wait_ready(&self) -> bool {
        self.finished.wait_started(SHUTDOWN_WAIT) && self.serving()
    }

    pub fn stop_and_wait(&self) -> Result<(), String> {
        if !self.serving() {
            return Err("Host no longer active.".into());
        }
        let profile = self.state.current_profile().ok_or("Profile unavailable.")?;
        crate::activity::stop(&profile)?;
        if !self.finished.wait(SHUTDOWN_WAIT) {
            return Err("Core is still stopping.".into());
        }
        if !self.finished.shutdown_completed.load(Ordering::Acquire) {
            return Err("Core stopped, but clean shutdown could not be confirmed. Check local core.log before restarting.".into());
        }
        Ok(())
    }

    pub(crate) fn spawn(state: ActivityState) -> Self {
        let finished = Arc::new(Finished::new());
        let thread_finished = Arc::clone(&finished);
        let thread_state = state.clone();
        let thread = thread::Builder::new()
            .name("comgu-core-host".into())
            .spawn(move || {
                let _ = run(thread_state, Arc::clone(&thread_finished));
                thread_finished.mark();
            });
        if thread.is_err() {
            finished.mark();
        }
        Self { state, finished }
    }

    /// Ask the in-process Core to stop over the authenticated local-control
    /// pipe and wait a bounded time for its reverse-order shutdown.
    pub(crate) fn shutdown(self) {
        let profile = self.state.current_profile();
        let mut requested = self.finished.started()
            && profile
                .as_deref()
                .is_some_and(|profile| crate::activity::stop(profile).is_ok());
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        if !requested && !self.finished.started() {
            // The host thread may still be qualifying the profile or starting
            // the runtime. Wait a bounded time for it to start or finish
            // instead of exiting and killing it mid-startup.
            let remaining = deadline.saturating_duration_since(Instant::now());
            let _ = self.finished.wait_started(remaining);
        }
        if !requested && self.finished.started() {
            // The pipe may not have been listening when the first stop was
            // attempted; try once more now that the host has started.
            requested = self
                .state
                .current_profile()
                .as_deref()
                .is_some_and(|profile| crate::activity::stop(profile).is_ok());
        }
        if requested || self.finished.started() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let _ = self.finished.wait(remaining);
        }
    }
}

fn run(state: ActivityState, finished: Arc<Finished>) -> ExitCode {
    run_own_local_core_hosted(move |defaults| {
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
        if let Ok(admitted) = crate::activity::admit_profile(&profile) {
            state.set_profile(Some(admitted));
        }
        let lease = Arc::new(lease);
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
        finished.mark_started();

        let pipe_shared = Arc::clone(&shared);
        let pipe_profile = profile.clone();
        let pipe_outcome_thread = Arc::clone(&pipe_outcome);
        let pipe_finished = Arc::clone(&finished);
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
                let completed = shutdown_runtime(&pipe_shared);
                pipe_finished
                    .shutdown_completed
                    .store(stopped && completed, Ordering::Release);
                pipe_finished.mark();
            });
        let pipe = match pipe {
            Ok(pipe) => pipe,
            Err(_) => {
                let _ = shutdown_runtime(&shared);
                return ExitCode::FAILURE;
            }
        };

        // The authenticated local-control pipe owns the hosted lifetime: an
        // authenticated `shutdown` (or a pipe failure) ends the Core session.
        let pipe_joined = pipe.join().is_ok();
        let shutdown_finished = shutdown_runtime(&shared);
        let pipe_failed = !pipe_joined || pipe_outcome.load(Ordering::Acquire) == PIPE_FAILED;
        exit_code(shutdown_finished, true, pipe_failed)
    })
    .unwrap_or(ExitCode::FAILURE)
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

    #[test]
    fn finished_signal_is_bounded_and_marks_started() {
        let finished = Finished::new();
        assert!(!finished.started());
        assert!(!finished.wait(Duration::from_millis(10)));
        finished.mark_started();
        assert!(finished.started());
        finished.mark();
        assert!(finished.wait(Duration::from_millis(10)));
    }

    #[test]
    fn finished_without_cleanup_confirmation_is_not_successful_shutdown() {
        let finished = Finished::new();
        finished.mark_started();
        finished.mark();
        assert!(finished.wait(Duration::ZERO));
        assert!(!finished.shutdown_completed.load(Ordering::Acquire));
        let confirmed = Finished::new();
        confirmed.mark_started();
        confirmed.shutdown_completed.store(true, Ordering::Release);
        confirmed.mark();
        assert!(confirmed.wait(Duration::ZERO));
        assert!(confirmed.shutdown_completed.load(Ordering::Acquire));
    }

    #[test]
    fn wait_started_wakes_on_start_or_finish_and_is_bounded() {
        let finished = Arc::new(Finished::new());
        assert!(!finished.wait_started(Duration::from_millis(10)));
        let waiter = Arc::clone(&finished);
        let handle = thread::spawn(move || waiter.wait_started(Duration::from_secs(5)));
        finished.mark_started();
        assert!(handle.join().expect("join"));
        let finished = Finished::new();
        finished.mark();
        assert!(finished.wait_started(Duration::from_millis(10)));
    }
}
