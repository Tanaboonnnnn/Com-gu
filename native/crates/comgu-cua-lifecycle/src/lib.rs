//! Pure CUA lifecycle coordinator. No process, GUI, platform, or OS API.
#![forbid(unsafe_code)]

use std::collections::VecDeque;

pub type Millis = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobId(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Generation(u64);

impl Generation {
    #[must_use]
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub idle_ms: Millis,
    pub startup_ms: Millis,
    pub job_ms: Millis,
    pub cancel_grace_ms: Millis,
    pub stop_ms: Millis,
    pub recovery_backoff_ms: Millis,
    pub max_pending: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            idle_ms: 120_000,
            startup_ms: 15_000,
            job_ms: 60_000,
            cancel_grace_ms: 5_000,
            stop_ms: 10_000,
            recovery_backoff_ms: 2_000,
            max_pending: 16,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidConfig;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockRegression;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Stopped,
    Starting,
    Ready,
    Busy,
    Idle,
    Stopping,
    Failed,
    Recovering,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Completion {
    Succeeded,
    /// Trusted backend confirms cancellation with no side effect.
    CancelledBeforeEffect,
    /// No safe conclusion about whether an action was applied.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Caller only sends already-admitted GUI submissions. Non-GUI work does not
    /// enter this coordinator. Request-id deduplication belongs to the caller.
    Submit,
    Cancel(JobId),
    Tick,
    Ready(Generation),
    StartupFailed(Generation),
    /// The trusted owner detected a runtime/health fault, but has not proved
    /// exit. A matching ready, idle or busy generation must be quarantined.
    RuntimeFault(Generation),
    /// Only the trusted owner may produce this after it has verified all work
    /// and process ownership for this generation is gone (or never started).
    ExitConfirmed(Generation),
    Completed {
        generation: Generation,
        job: JobId,
        completion: Completion,
    },
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    DriverExited,
    RuntimeFault,
    StartupFailed,
    StartupTimeout,
    JobTimeout,
    CancelUnconfirmed,
    UnknownCompletion,
    StopUnconfirmed,
    Shutdown,
    GenerationExhausted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobOutcome {
    Succeeded,
    CancelledBeforeDispatch,
    CancelledBeforeEffect,
    NotStarted(Cause),
    Interrupted(Cause),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejected {
    QueueFull,
    UnconfirmedOwnerExit,
    Closed,
    JobIdExhausted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Accepted(JobId),
    Rejected(Rejected),
    Start {
        generation: Generation,
    },
    Dispatch {
        generation: Generation,
        job: JobId,
    },
    RequestCancel {
        generation: Generation,
        job: JobId,
    },
    RequestStop {
        generation: Generation,
    },
    Report(JobId, JobOutcome),
    DriverIssue {
        generation: Generation,
        cause: Cause,
    },
    PhaseChanged(Phase),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Retirement {
    Idle,
    Fault,
    Shutdown,
}

#[derive(Clone, Copy, Debug)]
struct Active {
    job: JobId,
    deadline: Millis,
    cancelling: Option<Cause>,
}

#[derive(Clone, Copy, Debug)]
enum State {
    Stopped,
    Starting {
        generation: Generation,
        deadline: Millis,
    },
    Ready(Generation),
    Busy(Generation, Active),
    Idle {
        generation: Generation,
        deadline: Millis,
    },
    Stopping {
        generation: Generation,
        deadline: Millis,
        reason: Retirement,
    },
    Failed(Generation),
    Recovering {
        after: Millis,
    },
}

impl State {
    const fn phase(self) -> Phase {
        match self {
            Self::Stopped => Phase::Stopped,
            Self::Starting { .. } => Phase::Starting,
            Self::Ready(_) => Phase::Ready,
            Self::Busy(_, _) => Phase::Busy,
            Self::Idle { .. } => Phase::Idle,
            Self::Stopping { .. } => Phase::Stopping,
            Self::Failed(_) => Phase::Failed,
            Self::Recovering { .. } => Phase::Recovering,
        }
    }

    const fn generation(self) -> Option<Generation> {
        match self {
            Self::Starting { generation, .. }
            | Self::Ready(generation)
            | Self::Busy(generation, _)
            | Self::Idle { generation, .. }
            | Self::Stopping { generation, .. }
            | Self::Failed(generation) => Some(generation),
            Self::Stopped | Self::Recovering { .. } => None,
        }
    }
}

#[derive(Debug)]
pub struct DriverLifecycle {
    config: Config,
    state: State,
    pending: VecDeque<JobId>,
    clock: Millis,
    last_job: u64,
    last_generation: u64,
    closed: bool,
}

impl DriverLifecycle {
    pub fn new(config: Config) -> Result<Self, InvalidConfig> {
        if !matches!(config.max_pending, 1..=1024)
            || [
                config.idle_ms,
                config.startup_ms,
                config.job_ms,
                config.cancel_grace_ms,
                config.stop_ms,
                config.recovery_backoff_ms,
            ]
            .contains(&0)
        {
            return Err(InvalidConfig);
        }
        Ok(Self {
            config,
            state: State::Stopped,
            pending: VecDeque::new(),
            clock: 0,
            last_job: 0,
            last_generation: 0,
            closed: false,
        })
    }

    #[must_use]
    pub const fn phase(&self) -> Phase {
        self.state.phase()
    }

    #[must_use]
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    #[must_use]
    pub const fn active_job(&self) -> Option<JobId> {
        if let State::Busy(_, active) = self.state {
            Some(active.job)
        } else {
            None
        }
    }

    /// Future clock deadline for the owner to schedule a Tick. No heartbeat
    /// or busy polling is needed when this is None. Clock unit: monotonic ms.
    #[must_use]
    pub const fn next_deadline(&self) -> Option<Millis> {
        match self.state {
            State::Starting { deadline, .. }
            | State::Idle { deadline, .. }
            | State::Stopping { deadline, .. } => Some(deadline),
            State::Busy(_, active) => Some(active.deadline),
            State::Recovering { after } => Some(after),
            State::Ready(_) | State::Stopped | State::Failed(_) => None,
        }
    }

    /// Serialize calls through one owner. Replay only safe *state queries*, not
    /// returned start/dispatch effects. The caller must enqueue Tick at or after
    /// each next_deadline; callbacks and timers are resolved in owner event
    /// order, including same-time stop-versus-submit races.
    pub fn step(&mut self, now: Millis, event: Event) -> Result<Vec<Effect>, ClockRegression> {
        if now < self.clock {
            return Err(ClockRegression);
        }
        self.clock = now;
        let mut out = Vec::new();
        match event {
            Event::Submit => self.accept(&mut out),
            Event::Cancel(job) => self.cancel(job, &mut out),
            Event::Tick => self.tick(&mut out),
            Event::Ready(generation) => {
                if let State::Starting {
                    generation: current,
                    deadline,
                } = self.state
                {
                    if current == generation {
                        // A delayed timer cannot make late readiness usable.
                        if now >= deadline {
                            self.fail_and_retire(generation, Cause::StartupTimeout, &mut out);
                        } else {
                            self.transition(State::Ready(generation), &mut out);
                            self.pump(&mut out);
                        }
                    }
                }
            }
            Event::StartupFailed(generation) => {
                if matches!(self.state, State::Starting { generation: current, .. } if current == generation)
                {
                    self.fail_and_retire(generation, Cause::StartupFailed, &mut out);
                }
            }
            Event::RuntimeFault(generation) => {
                if matches!(
                    self.state,
                    State::Ready(current) | State::Busy(current, _)
                        | State::Idle { generation: current, .. }
                    if current == generation
                ) {
                    self.fail_and_retire(generation, Cause::RuntimeFault, &mut out);
                }
            }
            Event::ExitConfirmed(generation) => self.exit_confirmed(generation, &mut out),
            Event::Completed {
                generation,
                job,
                completion,
            } => self.completed(generation, job, completion, &mut out),
            Event::Shutdown => self.shutdown(&mut out),
        }
        Ok(out)
    }

    fn transition(&mut self, next: State, out: &mut Vec<Effect>) {
        let phase = next.phase();
        if self.state.phase() != phase {
            out.push(Effect::PhaseChanged(phase));
        }
        self.state = next;
    }

    fn deadline(&self, after: Millis) -> Millis {
        self.clock.saturating_add(after)
    }

    fn accept(&mut self, out: &mut Vec<Effect>) {
        let reject = if self.closed {
            Some(Rejected::Closed)
        } else if matches!(self.state, State::Failed(_)) {
            Some(Rejected::UnconfirmedOwnerExit)
        } else if self.pending.len() >= self.config.max_pending {
            Some(Rejected::QueueFull)
        } else if self.last_job == u64::MAX {
            Some(Rejected::JobIdExhausted)
        } else {
            None
        };
        if let Some(reject) = reject {
            out.push(Effect::Rejected(reject));
            return;
        }
        self.last_job += 1;
        let job = JobId(self.last_job);
        self.pending.push_back(job);
        out.push(Effect::Accepted(job));
        self.pump(out);
    }

    fn pump(&mut self, out: &mut Vec<Effect>) {
        match self.state {
            State::Stopped if !self.pending.is_empty() && !self.closed => {
                let Some(next) = self.last_generation.checked_add(1) else {
                    self.flush(Cause::GenerationExhausted, out);
                    return;
                };
                self.last_generation = next;
                let generation = Generation(next);
                self.transition(
                    State::Starting {
                        generation,
                        deadline: self.deadline(self.config.startup_ms),
                    },
                    out,
                );
                out.push(Effect::Start { generation });
            }
            State::Ready(generation) | State::Idle { generation, .. } => {
                if let Some(job) = self.pending.pop_front() {
                    self.transition(
                        State::Busy(
                            generation,
                            Active {
                                job,
                                deadline: self.deadline(self.config.job_ms),
                                cancelling: None,
                            },
                        ),
                        out,
                    );
                    out.push(Effect::Dispatch { generation, job });
                } else if matches!(self.state, State::Ready(_)) {
                    self.transition(
                        State::Idle {
                            generation,
                            deadline: self.deadline(self.config.idle_ms),
                        },
                        out,
                    );
                }
            }
            _ => {}
        }
    }

    fn cancel(&mut self, job: JobId, out: &mut Vec<Effect>) {
        if let Some(index) = self.pending.iter().position(|&id| id == job) {
            self.pending.remove(index);
            out.push(Effect::Report(job, JobOutcome::CancelledBeforeDispatch));
            // Remove the last source of demand during startup. An in-flight
            // Start may already have created resources; wait for confirmed exit.
            if self.pending.is_empty() {
                if let State::Starting { generation, .. } = self.state {
                    self.stop(generation, Retirement::Idle, out);
                }
            }
            return;
        }
        if let State::Busy(generation, active) = self.state {
            if active.job == job && active.cancelling.is_none() {
                self.request_cancel(generation, active, Cause::CancelUnconfirmed, out);
            }
        }
    }

    fn request_cancel(
        &mut self,
        generation: Generation,
        mut active: Active,
        reason: Cause,
        out: &mut Vec<Effect>,
    ) {
        active.deadline = self.deadline(self.config.cancel_grace_ms);
        active.cancelling = Some(reason);
        self.transition(State::Busy(generation, active), out);
        out.push(Effect::RequestCancel {
            generation,
            job: active.job,
        });
    }

    fn completed(
        &mut self,
        generation: Generation,
        job: JobId,
        completion: Completion,
        out: &mut Vec<Effect>,
    ) {
        let State::Busy(current, active) = self.state else {
            return;
        };
        if current != generation || active.job != job {
            return;
        }
        // Hard grace deadline. Event time, not delivery of a separate Tick,
        // decides whether a matching callback can settle a cancelled job.
        if let Some(cause) = active.cancelling.filter(|_| self.clock >= active.deadline) {
            self.fail_and_retire(generation, cause, out);
            return;
        }
        match completion {
            Completion::Succeeded => out.push(Effect::Report(job, JobOutcome::Succeeded)),
            Completion::CancelledBeforeEffect => {
                out.push(Effect::Report(job, JobOutcome::CancelledBeforeEffect))
            }
            Completion::Unknown => {
                self.fail_and_retire(generation, Cause::UnknownCompletion, out);
                return;
            }
        }
        self.transition(State::Ready(generation), out);
        self.pump(out);
    }

    fn flush(&mut self, cause: Cause, out: &mut Vec<Effect>) {
        for job in self.pending.drain(..) {
            out.push(Effect::Report(job, JobOutcome::NotStarted(cause)));
        }
    }

    fn fail_and_retire(&mut self, generation: Generation, cause: Cause, out: &mut Vec<Effect>) {
        if let State::Busy(_, active) = self.state {
            out.push(Effect::Report(active.job, JobOutcome::Interrupted(cause)));
        }
        self.flush(cause, out);
        out.push(Effect::DriverIssue { generation, cause });
        self.stop(generation, Retirement::Fault, out);
    }

    fn stop(&mut self, generation: Generation, reason: Retirement, out: &mut Vec<Effect>) {
        self.transition(
            State::Stopping {
                generation,
                deadline: self.deadline(self.config.stop_ms),
                reason,
            },
            out,
        );
        out.push(Effect::RequestStop { generation });
    }

    fn recover(&mut self, out: &mut Vec<Effect>) {
        self.transition(
            State::Recovering {
                after: self.deadline(self.config.recovery_backoff_ms),
            },
            out,
        );
    }

    fn exit_confirmed(&mut self, generation: Generation, out: &mut Vec<Effect>) {
        if self.state.generation() != Some(generation) {
            return;
        }
        match self.state {
            State::Stopping {
                reason: Retirement::Idle,
                ..
            } if !self.closed => {
                self.transition(State::Stopped, out);
                self.pump(out);
            }
            State::Stopping { .. } | State::Failed(_) => {
                if self.closed {
                    self.transition(State::Stopped, out);
                } else {
                    self.recover(out);
                }
            }
            other => {
                if let State::Busy(_, active) = other {
                    out.push(Effect::Report(
                        active.job,
                        JobOutcome::Interrupted(Cause::DriverExited),
                    ));
                }
                self.flush(Cause::DriverExited, out);
                out.push(Effect::DriverIssue {
                    generation,
                    cause: Cause::DriverExited,
                });
                self.recover(out);
            }
        }
    }

    fn tick(&mut self, out: &mut Vec<Effect>) {
        if self.next_deadline().is_none_or(|due| self.clock < due) {
            return;
        }
        match self.state {
            State::Starting { generation, .. } => {
                self.fail_and_retire(generation, Cause::StartupTimeout, out)
            }
            State::Busy(generation, active) => {
                if let Some(cause) = active.cancelling {
                    self.fail_and_retire(generation, cause, out);
                } else {
                    self.request_cancel(generation, active, Cause::JobTimeout, out);
                }
            }
            State::Idle { generation, .. } => self.stop(generation, Retirement::Idle, out),
            State::Stopping { generation, .. } => {
                self.flush(Cause::StopUnconfirmed, out);
                out.push(Effect::DriverIssue {
                    generation,
                    cause: Cause::StopUnconfirmed,
                });
                self.transition(State::Failed(generation), out);
            }
            State::Recovering { .. } => {
                self.transition(State::Stopped, out);
                self.pump(out);
            }
            _ => {}
        }
    }

    fn shutdown(&mut self, out: &mut Vec<Effect>) {
        if self.closed {
            return;
        }
        self.closed = true;
        if let State::Busy(_, active) = self.state {
            out.push(Effect::Report(
                active.job,
                JobOutcome::Interrupted(Cause::Shutdown),
            ));
        }
        self.flush(Cause::Shutdown, out);
        match self.state {
            State::Stopping { .. } | State::Failed(_) => {}
            State::Stopped | State::Recovering { .. } => self.transition(State::Stopped, out),
            other => {
                if let Some(generation) = other.generation() {
                    self.stop(generation, Retirement::Shutdown, out);
                }
            }
        }
    }
}
