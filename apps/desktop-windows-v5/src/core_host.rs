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
pub(crate) const SHUTDOWN_WAIT: Duration = Duration::from_secs(5);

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
    ever_owned: AtomicBool,
    stop_attempted: AtomicBool,
    shutdown_completed: AtomicBool,
    hosted_zrok: Mutex<Option<comgu_core_runtime::HostedZrokOwner>>,
    hosted_tailscale: Mutex<Option<comgu_core_runtime::HostedTailscaleOwner>>,
    manual_origin: Mutex<Option<comgu_core_runtime::SharedOriginAccess>>,
    cloudflared: Mutex<Option<comgu_core_runtime::CloudflaredAccess>>,
    observations: Mutex<Option<comgu_core_runtime::OwnerObservations>>,
    owner_session: Arc<()>,
    desktop_backend_available: AtomicBool,
}

impl Finished {
    fn new() -> Self {
        Self {
            done: Mutex::new(false),
            ready: Condvar::new(),
            started: AtomicBool::new(false),
            ever_owned: AtomicBool::new(false),
            stop_attempted: AtomicBool::new(false),
            shutdown_completed: AtomicBool::new(false),
            hosted_zrok: Mutex::new(None),
            hosted_tailscale: Mutex::new(None),
            manual_origin: Mutex::new(None),
            cloudflared: Mutex::new(None),
            observations: Mutex::new(None),
            owner_session: Arc::new(()),
            desktop_backend_available: AtomicBool::new(false),
        }
    }

    fn mark_started(&self) {
        self.ever_owned.store(true, Ordering::Release);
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

    fn can_request_stop(&self) -> bool {
        !self.stop_attempted.load(Ordering::Acquire)
    }

    fn begin_stop_write(&self) -> bool {
        // Only reserve at the first possible write. A previous write may
        // have reached the Core despite an ambiguous reply; never repeat it.
        !self.stop_attempted.swap(true, Ordering::AcqRel)
    }

    fn shutdown_confirmed(&self) -> bool {
        self.wait(Duration::ZERO)
            && (!self.ever_owned.load(Ordering::Acquire)
                || self.shutdown_completed.load(Ordering::Acquire))
    }

    fn mark(&self) {
        self.started.store(false, Ordering::Release);
        // Never retain this runtime's in-process owner authority after its
        // hosted lifetime ends. A replacement gets a fresh session marker.
        if let Ok(mut feed) = self.observations.lock() {
            *feed = None;
        }
        if let Ok(mut owner) = self.hosted_zrok.lock() {
            *owner = None;
        }
        if let Ok(mut owner) = self.hosted_tailscale.lock() {
            *owner = None;
        }
        if let Ok(mut origin) = self.manual_origin.lock() {
            *origin = None;
        }
        if let Ok(mut worker) = self.cloudflared.lock() {
            *worker = None;
        }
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

    /// Only reports that the owned runtime admitted the lazy CUA adapter;
    /// this does not start the driver or claim screen/input was tested.
    pub(crate) fn desktop_backend_available(&self) -> bool {
        self.serving()
            && self
                .finished
                .desktop_backend_available
                .load(Ordering::Acquire)
    }

    pub(crate) fn owner_marker(&self) -> Option<Arc<()>> {
        self.serving()
            .then(|| Arc::clone(&self.finished.owner_session))
    }

    pub(crate) fn hosted_zrok_owner(
        &self,
    ) -> Option<(Arc<()>, comgu_core_runtime::HostedZrokOwner)> {
        if !self.serving() {
            return None;
        }
        let owner = self.finished.hosted_zrok.lock().ok()?.as_ref()?.clone();
        if !self.serving() {
            return None;
        }
        Some((Arc::clone(&self.finished.owner_session), owner))
    }

    pub(crate) fn hosted_tailscale_owner(
        &self,
    ) -> Option<(Arc<()>, comgu_core_runtime::HostedTailscaleOwner)> {
        if !self.serving() {
            return None;
        }
        let owner = self
            .finished
            .hosted_tailscale
            .lock()
            .ok()?
            .as_ref()?
            .clone();
        if !self.serving() {
            return None;
        }
        Some((Arc::clone(&self.finished.owner_session), owner))
    }

    pub(crate) fn owner_observations(&self) -> Option<comgu_core_runtime::OwnerObservations> {
        if !self.serving() {
            return None;
        }
        let feed = self.finished.observations.lock().ok()?.as_ref()?.clone();
        self.serving().then_some(feed)
    }

    pub(crate) fn manual_origin_access(&self) -> Option<comgu_core_runtime::SharedOriginAccess> {
        if !self.serving() {
            return None;
        }
        let access = self.finished.manual_origin.lock().ok()?.as_ref()?.clone();
        self.serving().then_some(access)
    }

    pub(crate) fn cloudflared_access(&self) -> Option<comgu_core_runtime::CloudflaredAccess> {
        if !self.serving() {
            return None;
        }
        let access = self.finished.cloudflared.lock().ok()?.as_ref()?.clone();
        self.serving().then_some(access)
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
        let mut send_error = None;
        if self.finished.can_request_stop()
            && let Err(error) = crate::activity::stop(&profile, || {
                self.finished.started() && self.finished.begin_stop_write()
            })
        {
            if self.finished.can_request_stop() {
                return Err(error); // definitely never reached the write boundary
            }
            send_error = Some(error); // ambiguous; reconcile from actual host completion
        }
        if !self.finished.wait(SHUTDOWN_WAIT) {
            return Err(send_error.unwrap_or_else(|| "Core is still stopping.".into()));
        }
        if !self.finished.shutdown_completed.load(Ordering::Acquire) {
            return Err("Core stopped, but clean shutdown could not be confirmed. Check local core.log before restarting.".into());
        }
        Ok(())
    }

    pub(crate) fn spawn(
        state: ActivityState,
        approval: Option<comgu_core_runtime::CloudflaredStartApproval>,
    ) -> Self {
        let finished = Arc::new(Finished::new());
        let thread_finished = Arc::clone(&finished);
        let thread_state = state.clone();
        let thread = thread::Builder::new()
            .name("comgu-core-host".into())
            .spawn(move || {
                let completed =
                    run(thread_state, Arc::clone(&thread_finished), approval) == ExitCode::SUCCESS;
                if !completed {
                    thread_finished
                        .shutdown_completed
                        .store(false, Ordering::Release);
                }
                thread_finished.mark();
            });
        if thread.is_err() {
            finished.mark();
        }
        Self { state, finished }
    }

    /// Ask the in-process Core to stop over the authenticated local-control
    /// pipe and wait a bounded time for its reverse-order shutdown.
    pub(crate) fn shutdown(&mut self) -> bool {
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        if !self.finished.wait(Duration::ZERO) && !self.finished.started() {
            // Startup may still acquire ownership. Wait for readiness or
            // terminal refusal before deciding whether this host needs stop.
            let _ = self.finished.wait_started(SHUTDOWN_WAIT);
        }
        let stop_worker = if !self.finished.wait(Duration::ZERO)
            && self.finished.started()
            && Instant::now() < deadline
            && let Some(profile) = self.state.current_profile()
            && self.finished.can_request_stop()
        {
            let finished = Arc::clone(&self.finished);
            // Named-pipe reads may block. Supervise exactly one stop request
            // and never wait beyond the shutdown budget for its reply.
            thread::Builder::new()
                .name("comgu-host-close".into())
                .spawn(move || {
                    if Instant::now() < deadline
                        && !finished.wait(Duration::ZERO)
                        && finished.started()
                    {
                        let _ = crate::activity::stop(&profile, || {
                            Instant::now() < deadline
                                && finished.started()
                                && finished.begin_stop_write()
                        });
                    }
                })
                .ok()
        } else {
            None
        };
        let host_closed = self
            .finished
            .wait(deadline.saturating_duration_since(Instant::now()))
            && self.finished.shutdown_confirmed();
        let worker_closed = stop_worker.is_none_or(|worker| {
            while !worker.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            worker.is_finished() && worker.join().is_ok()
        });
        host_closed && worker_closed
    }
}

fn run(
    state: ActivityState,
    finished: Arc<Finished>,
    approval: Option<comgu_core_runtime::CloudflaredStartApproval>,
) -> ExitCode {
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
            .with_capabilities(comgu_core_runtime::desktop_capabilities())
            .with_cloudflared_start_approval(approval);
        if let Some(backend) = comgu_core_runtime::cua_desktop_backend() {
            config = config.with_desktop_backend(backend);
            finished
                .desktop_backend_available
                .store(true, Ordering::Release);
        }
        let runtime = match CoreRuntime::start_shared(config, lease) {
            Ok(runtime) => runtime,
            Err(_) => return ExitCode::FAILURE,
        };
        if let Ok(mut owner) = finished.hosted_zrok.lock() {
            *owner = runtime.hosted_zrok_owner();
        }
        if let Ok(mut owner) = finished.hosted_tailscale.lock() {
            *owner = runtime.hosted_tailscale_owner();
        }
        if let Ok(mut feed) = finished.observations.lock() {
            *feed = Some(runtime.log().observations().clone());
        }
        if let Ok(mut origin) = finished.manual_origin.lock() {
            *origin = runtime.manual_origin_access();
        }
        if let Ok(mut worker) = finished.cloudflared.lock() {
            *worker = runtime.cloudflared_access();
        }
        let dispatch = runtime.dispatch();
        let shared = Arc::new(Mutex::new(RuntimeSlot {
            runtime: Some(runtime),
            shutdown_completed: false,
        }));
        let pipe_outcome = Arc::new(AtomicU8::new(PIPE_RUNNING));
        // Runtime ownership already exists, but the control endpoint is
        // not ready until the exclusive named-pipe listener actually binds.
        finished.ever_owned.store(true, Ordering::Release);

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
                            .serve_windows_with_ready(&pipe_profile, || {
                                pipe_finished.mark_started()
                            })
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
                // The outer host joins this pipe and completes its handoff
                // before marking the entire hosted lifetime finished.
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
    fn close_does_not_repeat_a_previously_attempted_stop() {
        let finished = Finished::new();
        // Looking for a usable transport is not a write attempt.
        assert!(finished.can_request_stop());
        assert!(finished.can_request_stop());
        assert!(finished.begin_stop_write());
        assert!(!finished.can_request_stop());
        assert!(!finished.begin_stop_write());
    }

    #[test]
    fn finished_without_cleanup_confirmation_is_not_successful_shutdown() {
        let unowned = Finished::new();
        assert!(!unowned.shutdown_confirmed());
        unowned.mark();
        assert!(unowned.shutdown_confirmed());
        let finished = Finished::new();
        finished.mark_started();
        assert!(!finished.shutdown_confirmed());
        finished.mark();
        assert!(!finished.shutdown_confirmed());
        let confirmed = Finished::new();
        confirmed.mark_started();
        confirmed.shutdown_completed.store(true, Ordering::Release);
        confirmed.mark();
        assert!(confirmed.shutdown_confirmed());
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
