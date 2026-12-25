//! Lazy-loaded CUA sidecar adapter.
//!
//! One serialized owner thread drives the pure lifecycle coordinator
//! (`comgu-cua-driver-lifecycle`) and owns the single sidecar child process.
//! Requests arrive over a channel, are authorized and capability-checked
//! before any lifecycle effect, and are dispatched only after the driver has
//! reported readiness. The sidecar speaks newline-delimited JSON over private
//! stdio pipes; there is no listener, socket or public endpoint.

use std::ffi::OsString;
use std::io::{BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use comgu_cua_driver_lifecycle::{
    Cause, Completion, Config as LifecycleConfig, DriverLifecycle, Effect, Event, Generation,
    JobId, JobOutcome, Millis, Phase, Rejected,
};
use serde_json::Value;

use crate::capability::{CapabilitySet, GrantTable, GuiRequest, GuiResponse, Refusal};
use crate::protocol::{AdapterFrame, DriverFrame, PROTOCOL_VERSION, read_bounded_line};

/// Why a GUI request did not produce a successful response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CuaError {
    /// Refused before any lifecycle effect (authorization, capability or
    /// payload bound). No driver was started or contacted for this request.
    Refused(Refusal),
    /// The lifecycle rejected the request (closed adapter, full queue or an
    /// unconfirmed previous driver exit).
    Rejected(Rejected),
    /// The request refers to context from a retired sidecar generation.
    StaleGeneration,
    /// The request was accepted but never dispatched to the driver.
    NotStarted(Cause),
    /// The request was dispatched (or in flight) and its outcome is not a
    /// confirmed success.
    Interrupted(Cause),
    /// Cancelled before dispatch, or the driver confirmed cancellation with no
    /// side effect.
    Cancelled,
    /// The driver reported a failure and explicitly confirmed no side effect.
    DriverRejected { code: String, message: String },
    /// The adapter could not confirm that the driver exited.
    StopUnconfirmed,
}

impl std::fmt::Display for CuaError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(refusal) => write!(formatter, "refused: {refusal}"),
            Self::Rejected(rejected) => write!(formatter, "rejected: {rejected:?}"),
            Self::StaleGeneration => {
                formatter.write_str("desktop context came from a previous driver instance")
            }
            Self::NotStarted(cause) => write!(formatter, "not started: {cause:?}"),
            Self::Interrupted(cause) => write!(formatter, "interrupted: {cause:?}"),
            Self::Cancelled => formatter.write_str("cancelled"),
            Self::DriverRejected { code, message } => {
                write!(formatter, "driver rejected ({code}): {message}")
            }
            Self::StopUnconfirmed => formatter.write_str("driver exit could not be confirmed"),
        }
    }
}

impl std::error::Error for CuaError {}

impl std::fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unauthorized => formatter.write_str("unauthorized"),
            Self::MissingGrant(missing) => {
                write!(formatter, "missing grant for {}", capability_list(*missing))
            }
            Self::UnsupportedByDriver(missing) => {
                write!(formatter, "driver lacks {}", capability_list(*missing))
            }
            Self::PayloadTooLarge { limit } => {
                write!(formatter, "payload exceeds {limit} bytes")
            }
        }
    }
}

fn capability_list(set: CapabilitySet) -> String {
    let names: Vec<&str> = set.iter().map(|capability| capability.name()).collect();
    if names.is_empty() {
        "no capabilities".to_string()
    } else {
        names.join(", ")
    }
}

/// Why the adapter could not be constructed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterError {
    InvalidConfig,
    InvalidSidecar,
    ThreadSpawn,
}

impl std::fmt::Display for AdapterError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidConfig => formatter.write_str("invalid adapter configuration"),
            Self::InvalidSidecar => formatter.write_str("invalid sidecar command"),
            Self::ThreadSpawn => formatter.write_str("could not spawn the adapter owner thread"),
        }
    }
}

impl std::error::Error for AdapterError {}

/// Trusted host authorization seam. Called on the serialized owner thread
/// before accepting a request and again immediately before dispatch. It must
/// be local, fast and non-blocking; user approval belongs upstream.
pub trait Authorizer: Send + Sync + 'static {
    fn authorize(&self, request: &GuiRequest) -> Result<(), Refusal>;
}

impl<F> Authorizer for F
where
    F: Fn(&GuiRequest) -> Result<(), Refusal> + Send + Sync + 'static,
{
    fn authorize(&self, request: &GuiRequest) -> Result<(), Refusal> {
        self(request)
    }
}

/// The sidecar executable and its fixed arguments/environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidecarCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, OsString)>,
}

impl SidecarCommand {
    #[must_use]
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            env: Vec::new(),
        }
    }

    #[must_use]
    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    #[must_use]
    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }
}

/// Adapter configuration. The lifecycle defaults keep the 120-second idle
/// timeout, 15-second startup deadline, 60-second job deadline, 5-second
/// cancel grace, 10-second stop deadline, 2-second recovery backoff and a
/// 16-request pending bound.
#[derive(Clone, Debug)]
pub struct AdapterConfig {
    pub lifecycle: LifecycleConfig,
    pub health_interval_ms: Millis,
    pub health_timeout_ms: Millis,
    pub max_payload_bytes: usize,
    pub max_frame_bytes: usize,
    pub poll_interval_ms: Millis,
    pub exit_grace_ms: Millis,
}

impl Default for AdapterConfig {
    fn default() -> Self {
        Self {
            lifecycle: LifecycleConfig::default(),
            health_interval_ms: 5_000,
            health_timeout_ms: 2_000,
            max_payload_bytes: 256 * 1024,
            max_frame_bytes: 8 * 1024 * 1024,
            poll_interval_ms: 25,
            exit_grace_ms: 250,
        }
    }
}

impl AdapterConfig {
    fn validate(&self) -> Result<(), AdapterError> {
        if self.health_interval_ms == 0
            || self.health_timeout_ms == 0
            || self.poll_interval_ms == 0
            || self.exit_grace_ms == 0
            || self.max_payload_bytes == 0
            || self.max_frame_bytes == 0
        {
            return Err(AdapterError::InvalidConfig);
        }
        DriverLifecycle::new(self.lifecycle).map_err(|_| AdapterError::InvalidConfig)?;
        Ok(())
    }
}

/// Cloneable handle to one lazy CUA adapter. Dropping the last handle shuts
/// the adapter down and stops the sidecar.
#[derive(Clone)]
pub struct CuaAdapter {
    inner: Arc<AdapterInner>,
}

struct AdapterInner {
    tx: Mutex<Sender<Message>>,
    join: Mutex<Option<JoinHandle<()>>>,
    phase: Arc<AtomicU8>,
}

fn phase_code(phase: Phase) -> u8 {
    match phase {
        Phase::Stopped => 0,
        Phase::Starting => 1,
        Phase::Ready => 2,
        Phase::Busy => 3,
        Phase::Idle => 4,
        Phase::Stopping => 5,
        Phase::Failed => 6,
        Phase::Recovering => 7,
    }
}

fn phase_from_code(code: u8) -> Phase {
    match code {
        1 => Phase::Starting,
        2 => Phase::Ready,
        3 => Phase::Busy,
        4 => Phase::Idle,
        5 => Phase::Stopping,
        6 => Phase::Failed,
        7 => Phase::Recovering,
        _ => Phase::Stopped,
    }
}

impl CuaAdapter {
    pub fn new(
        config: AdapterConfig,
        sidecar: SidecarCommand,
        authorizer: Arc<dyn Authorizer>,
        grants: Arc<GrantTable>,
    ) -> Result<Self, AdapterError> {
        config.validate()?;
        if sidecar.program.as_os_str().is_empty() {
            return Err(AdapterError::InvalidSidecar);
        }
        let (tx, rx) = mpsc::channel();
        let phase = Arc::new(AtomicU8::new(phase_code(Phase::Stopped)));
        let owner = Owner::new(
            config,
            sidecar,
            authorizer,
            grants,
            tx.clone(),
            Arc::clone(&phase),
        )?;
        let handle = thread::Builder::new()
            .name("comgu-cua-adapter".to_string())
            .spawn(move || owner.run(rx))
            .map_err(|_| AdapterError::ThreadSpawn)?;
        Ok(Self {
            inner: Arc::new(AdapterInner {
                tx: Mutex::new(tx),
                join: Mutex::new(Some(handle)),
                phase,
            }),
        })
    }

    fn send(&self, message: Message) -> bool {
        match self.inner.tx.lock() {
            Ok(tx) => tx.send(message).is_ok(),
            Err(_) => false,
        }
    }

    /// Submits one authorized GUI request. Returns as soon as the request is
    /// accepted (or refused); the driver is started lazily if needed.
    pub fn submit(&self, request: GuiRequest) -> Result<JobHandle, CuaError> {
        let (accepted_tx, accepted_rx) = mpsc::sync_channel(1);
        let (result_tx, result_rx) = mpsc::sync_channel(1);
        if !self.send(Message::Command(AdapterCommand::Submit {
            request,
            accepted: accepted_tx,
            result: result_tx,
        })) {
            return Err(CuaError::Rejected(Rejected::Closed));
        }
        match accepted_rx.recv() {
            Ok(Ok(job)) => Ok(JobHandle {
                inner: Arc::clone(&self.inner),
                job,
                result: result_rx,
            }),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(CuaError::Rejected(Rejected::Closed)),
        }
    }

    /// Submits a request and waits for its response, including driver startup
    /// and readiness when the adapter is stopped.
    pub fn execute(&self, request: GuiRequest) -> Result<GuiResponse, CuaError> {
        self.submit(request)?.wait()
    }

    /// Current lifecycle phase. After shutdown the last known phase is
    /// returned from the cached state.
    pub fn phase(&self) -> Result<Phase, CuaError> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        if self.send(Message::Command(AdapterCommand::Phase { reply: reply_tx })) {
            if let Ok(phase) = reply_rx.recv() {
                return Ok(phase);
            }
        }
        Ok(phase_from_code(self.inner.phase.load(Ordering::SeqCst)))
    }

    /// Stops accepting work, settles active and pending requests and waits for
    /// the driver to exit (killing and reaping it after the stop deadline).
    /// Idempotent.
    pub fn shutdown(&self) -> Result<(), CuaError> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let sent = self.send(Message::Command(AdapterCommand::Shutdown {
            reply: Some(reply_tx),
        }));
        let result = if sent {
            match reply_rx.recv() {
                Ok(result) => result,
                Err(_) => Err(CuaError::StopUnconfirmed),
            }
        } else {
            Ok(())
        };
        if let Ok(mut guard) = self.inner.join.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
        result
    }
}

impl Drop for AdapterInner {
    fn drop(&mut self) {
        let handle = match self.join.lock() {
            Ok(mut guard) => guard.take(),
            Err(_) => None,
        };
        if let Some(handle) = handle {
            if let Ok(tx) = self.tx.lock() {
                let _ = tx.send(Message::Command(AdapterCommand::Shutdown { reply: None }));
            }
            let _ = handle.join();
        }
    }
}

/// Handle to one accepted request.
pub struct JobHandle {
    inner: Arc<AdapterInner>,
    job: JobId,
    result: Receiver<Result<GuiResponse, CuaError>>,
}

impl JobHandle {
    /// Waits for the request to settle.
    pub fn wait(self) -> Result<GuiResponse, CuaError> {
        match self.result.recv() {
            Ok(result) => result,
            Err(_) => Err(CuaError::Rejected(Rejected::Closed)),
        }
    }

    /// Requests cancellation. A pending request is cancelled before dispatch;
    /// an active request asks the driver to cancel and is settled by the
    /// lifecycle's cancel grace deadline.
    pub fn cancel(&self) {
        if let Ok(tx) = self.inner.tx.lock() {
            let _ = tx.send(Message::Command(AdapterCommand::Cancel { job: self.job }));
        }
    }
}

enum Message {
    Command(AdapterCommand),
    Driver(DriverEvent),
}

enum AdapterCommand {
    Submit {
        request: GuiRequest,
        accepted: SyncSender<Result<JobId, CuaError>>,
        result: SyncSender<Result<GuiResponse, CuaError>>,
    },
    Cancel {
        job: JobId,
    },
    Phase {
        reply: SyncSender<Phase>,
    },
    Shutdown {
        reply: Option<SyncSender<Result<(), CuaError>>>,
    },
}

enum DriverEvent {
    Line {
        generation: Generation,
        line: String,
    },
    Closed {
        generation: Generation,
    },
    Violation {
        generation: Generation,
    },
    WriteFailed {
        generation: Generation,
    },
}

enum WriterMsg {
    Line(Vec<u8>),
}

struct PendingJob {
    job: JobId,
    wire_id: Option<u64>,
    request: GuiRequest,
    result: SyncSender<Result<GuiResponse, CuaError>>,
    response: Option<GuiResponse>,
    settlement: Option<CuaError>,
}

struct DriverProcess {
    generation: Generation,
    child: Child,
    writer_tx: Option<Sender<WriterMsg>>,
    reader: Option<JoinHandle<()>>,
    writer: Option<JoinHandle<()>>,
}

impl DriverProcess {
    fn send(&self, frame: &AdapterFrame) -> bool {
        let Some(writer_tx) = &self.writer_tx else {
            return false;
        };
        let Ok(mut bytes) = serde_json::to_vec(frame) else {
            return false;
        };
        bytes.push(b'\n');
        writer_tx.send(WriterMsg::Line(bytes)).is_ok()
    }

    fn close_stdin(&mut self) {
        self.writer_tx.take();
    }

    fn join_threads(&mut self) {
        self.writer_tx.take();
        if let Some(handle) = self.writer.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
    }
}

struct JobResultFields {
    id: u64,
    ok: bool,
    applied: Option<bool>,
    cancelled: bool,
    code: Option<String>,
    error: Option<String>,
    payload: Option<Value>,
}

struct Owner {
    config: AdapterConfig,
    lifecycle: DriverLifecycle,
    started: Instant,
    authorizer: Arc<dyn Authorizer>,
    grants: Arc<GrantTable>,
    sidecar: SidecarCommand,
    tx: Sender<Message>,
    phase: Arc<AtomicU8>,
    jobs: Vec<PendingJob>,
    process: Option<DriverProcess>,
    driver_caps: CapabilitySet,
    next_wire_id: u64,
    next_ping_id: u64,
    pending_ping: Option<(u64, Millis)>,
    next_ping_at: Option<Millis>,
    exit_grace: Option<Millis>,
    closed: bool,
    shutdown_waiters: Vec<SyncSender<Result<(), CuaError>>>,
    finished: bool,
}

impl Owner {
    fn new(
        config: AdapterConfig,
        sidecar: SidecarCommand,
        authorizer: Arc<dyn Authorizer>,
        grants: Arc<GrantTable>,
        tx: Sender<Message>,
        phase: Arc<AtomicU8>,
    ) -> Result<Self, AdapterError> {
        let lifecycle =
            DriverLifecycle::new(config.lifecycle).map_err(|_| AdapterError::InvalidConfig)?;
        Ok(Self {
            config,
            lifecycle,
            started: Instant::now(),
            authorizer,
            grants,
            sidecar,
            tx,
            phase,
            jobs: Vec::new(),
            process: None,
            driver_caps: CapabilitySet::NONE,
            next_wire_id: 0,
            next_ping_id: 0,
            pending_ping: None,
            next_ping_at: None,
            exit_grace: None,
            closed: false,
            shutdown_waiters: Vec::new(),
            finished: false,
        })
    }

    fn now(&self) -> Millis {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn run(mut self, rx: Receiver<Message>) {
        loop {
            let now = self.now();
            let message = match self.next_wake(now) {
                Some(at) => {
                    let wait = at.saturating_sub(now);
                    match rx.recv_timeout(Duration::from_millis(wait)) {
                        Ok(message) => Some(message),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => {
                            self.begin_shutdown(None);
                            None
                        }
                    }
                }
                None => match rx.recv() {
                    Ok(message) => Some(message),
                    Err(_) => {
                        self.begin_shutdown(None);
                        None
                    }
                },
            };
            if let Some(message) = message {
                match message {
                    Message::Command(command) => self.handle_command(command),
                    Message::Driver(event) => self.handle_driver_event(event),
                }
            }
            self.run_timers();
            self.maybe_finish();
            if self.finished {
                break;
            }
        }
    }

    fn next_wake(&self, now: Millis) -> Option<Millis> {
        let mut wake: Option<Millis> = None;
        let mut consider = |at: Millis| {
            wake = Some(wake.map_or(at, |current| current.min(at)));
        };
        if let Some(deadline) = self.lifecycle.next_deadline() {
            consider(deadline);
        }
        if let Some((_, deadline)) = self.pending_ping {
            consider(deadline);
        }
        if let Some(deadline) = self.exit_grace {
            consider(deadline);
        }
        if matches!(self.lifecycle.phase(), Phase::Ready | Phase::Idle) {
            if let Some(at) = self.next_ping_at {
                consider(at);
            }
        }
        if self.process.is_some() {
            consider(now.saturating_add(self.config.poll_interval_ms));
        }
        wake
    }

    fn step(&mut self, now: Millis, event: Event) -> Vec<Effect> {
        self.lifecycle.step(now, event).unwrap_or_default()
    }

    fn step_and_handle(&mut self, now: Millis, event: Event) {
        let effects = self.step(now, event);
        self.handle_effects(effects, now);
    }

    fn handle_effects(&mut self, effects: Vec<Effect>, now: Millis) {
        for effect in effects {
            match effect {
                Effect::Accepted(_) | Effect::Rejected(_) | Effect::DriverIssue { .. } => {}
                Effect::PhaseChanged(phase) => self.on_phase(phase, now),
                Effect::Start { generation } => self.start_driver(generation, now),
                Effect::Dispatch { generation, job } => self.dispatch(generation, job, now),
                Effect::RequestCancel { generation, job } => {
                    self.request_cancel(generation, job, now);
                }
                Effect::RequestStop { generation } => self.begin_stop(generation, now),
                Effect::Report(job, outcome) => self.report(job, outcome),
            }
        }
    }

    fn on_phase(&mut self, phase: Phase, now: Millis) {
        self.phase.store(phase_code(phase), Ordering::SeqCst);
        match phase {
            Phase::Ready | Phase::Idle => {
                if self.next_ping_at.is_none() {
                    self.next_ping_at = Some(now.saturating_add(self.config.health_interval_ms));
                }
            }
            Phase::Busy => {
                self.next_ping_at = None;
            }
            Phase::Stopped
            | Phase::Starting
            | Phase::Stopping
            | Phase::Failed
            | Phase::Recovering => {
                self.next_ping_at = None;
                self.pending_ping = None;
            }
        }
    }

    fn start_driver(&mut self, generation: Generation, now: Millis) {
        if self.process.is_some() {
            self.step_and_handle(now, Event::StartupFailed(generation));
            return;
        }
        let mut command = Command::new(&self.sidecar.program);
        command.args(&self.sidecar.args);
        for (key, value) in &self.sidecar.env {
            command.env(key, value);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        configure_driver_command(&mut command);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(_) => {
                self.step_and_handle(now, Event::StartupFailed(generation));
                return;
            }
        };
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            self.step_and_handle(now, Event::StartupFailed(generation));
            return;
        };
        let (writer_tx, writer_rx) = mpsc::channel::<WriterMsg>();
        let writer = thread::Builder::new()
            .name("comgu-cua-writer".to_string())
            .spawn({
                let tx = self.tx.clone();
                move || writer_loop(stdin, writer_rx, generation, tx)
            });
        let reader = thread::Builder::new()
            .name("comgu-cua-reader".to_string())
            .spawn({
                let tx = self.tx.clone();
                let limit = self.config.max_frame_bytes;
                move || reader_loop(stdout, limit, generation, tx)
            });
        match (writer, reader) {
            (Ok(writer), Ok(reader)) => {
                self.process = Some(DriverProcess {
                    generation,
                    child,
                    writer_tx: Some(writer_tx),
                    reader: Some(reader),
                    writer: Some(writer),
                });
                self.driver_caps = CapabilitySet::NONE;
                self.pending_ping = None;
                self.next_ping_at = None;
            }
            (writer, reader) => {
                drop(writer_tx);
                let _ = child.kill();
                let _ = child.wait();
                if let Ok(handle) = writer {
                    let _ = handle.join();
                }
                if let Ok(handle) = reader {
                    let _ = handle.join();
                }
                self.step_and_handle(now, Event::StartupFailed(generation));
            }
        }
    }

    fn admit(&self, request: &GuiRequest) -> Result<(), Refusal> {
        self.authorizer.authorize(request)?;
        let missing = request
            .required_capabilities()
            .missing_from(self.grants.granted());
        if !missing.is_empty() {
            return Err(Refusal::MissingGrant(missing));
        }
        Ok(())
    }

    fn recheck(&self, request: &GuiRequest) -> Option<Refusal> {
        if let Err(refusal) = self.admit(request) {
            return Some(refusal);
        }
        let missing = request
            .required_capabilities()
            .missing_from(self.driver_caps);
        if !missing.is_empty() {
            return Some(Refusal::UnsupportedByDriver(missing));
        }
        None
    }

    fn dispatch(&mut self, generation: Generation, job: JobId, now: Millis) {
        let Some(index) = self.jobs.iter().position(|pending| pending.job == job) else {
            self.step_and_handle(
                now,
                Event::Completed {
                    generation,
                    job,
                    completion: Completion::CancelledBeforeEffect,
                },
            );
            return;
        };
        if let Some(refusal) = self.recheck(&self.jobs[index].request) {
            self.jobs[index].settlement = Some(CuaError::Refused(refusal));
            self.step_and_handle(
                now,
                Event::Completed {
                    generation,
                    job,
                    completion: Completion::CancelledBeforeEffect,
                },
            );
            return;
        }
        // Check on the owner thread at dispatch, not just at submit: an idle
        // retirement or crash can happen between admission and dispatch.
        if self.jobs[index]
            .request
            .expected_generation
            .is_some_and(|expected| expected != generation.as_u64())
        {
            self.jobs[index].settlement = Some(CuaError::StaleGeneration);
            self.step_and_handle(
                now,
                Event::Completed {
                    generation,
                    job,
                    completion: Completion::CancelledBeforeEffect,
                },
            );
            return;
        }
        let wire_id = self.allocate_wire_id();
        self.jobs[index].wire_id = Some(wire_id);
        let frame = AdapterFrame::Execute {
            id: wire_id,
            op: self.jobs[index].request.operation,
            payload: self.jobs[index].request.payload.clone(),
        };
        let sent = self
            .process
            .as_ref()
            .is_some_and(|process| process.generation == generation && process.send(&frame));
        if !sent {
            self.fault(generation, now);
        }
    }

    fn allocate_wire_id(&mut self) -> u64 {
        loop {
            self.next_wire_id = self.next_wire_id.wrapping_add(1);
            if self.next_wire_id != 0 {
                return self.next_wire_id;
            }
        }
    }

    fn request_cancel(&mut self, generation: Generation, job: JobId, now: Millis) {
        let Some(pending) = self.jobs.iter().find(|pending| pending.job == job) else {
            return;
        };
        let Some(wire_id) = pending.wire_id else {
            return;
        };
        let frame = AdapterFrame::Cancel { id: wire_id };
        let sent = self
            .process
            .as_ref()
            .is_some_and(|process| process.generation == generation && process.send(&frame));
        if !sent {
            self.fault(generation, now);
        }
    }

    fn begin_stop(&mut self, generation: Generation, now: Millis) {
        let Some(process) = self.process.as_mut() else {
            self.step_and_handle(now, Event::ExitConfirmed(generation));
            return;
        };
        if process.generation != generation {
            self.step_and_handle(now, Event::ExitConfirmed(generation));
            return;
        }
        let _ = process.send(&AdapterFrame::Shutdown {});
        process.close_stdin();
        self.pending_ping = None;
        self.next_ping_at = None;
        self.exit_grace = None;
    }

    fn poll_process(&mut self, now: Millis) {
        let Some(process) = self.process.as_mut() else {
            return;
        };
        let generation = process.generation;
        match process.child.try_wait() {
            Ok(Some(_status)) => {
                let mut process = self.process.take().expect("process was present");
                process.join_threads();
                self.on_process_exit(generation, now);
            }
            Ok(None) => {}
            Err(_) => self.fault(generation, now),
        }
    }

    fn on_process_exit(&mut self, generation: Generation, now: Millis) {
        self.pending_ping = None;
        self.next_ping_at = None;
        self.exit_grace = None;
        if matches!(self.lifecycle.phase(), Phase::Starting) {
            self.step_and_handle(now, Event::StartupFailed(generation));
        } else {
            self.step_and_handle(now, Event::ExitConfirmed(generation));
        }
    }

    fn force_stop_process(&mut self, now: Millis) {
        let Some(mut process) = self.process.take() else {
            return;
        };
        let generation = process.generation;
        let _ = process.child.kill();
        match process.child.wait() {
            Ok(_status) => {
                process.join_threads();
                self.pending_ping = None;
                self.next_ping_at = None;
                self.exit_grace = None;
                self.step_and_handle(now, Event::ExitConfirmed(generation));
            }
            Err(_) => {
                self.process = Some(process);
            }
        }
    }

    fn fault(&mut self, generation: Generation, now: Millis) {
        match self.lifecycle.phase() {
            Phase::Starting => self.step_and_handle(now, Event::StartupFailed(generation)),
            Phase::Ready | Phase::Busy | Phase::Idle => {
                self.step_and_handle(now, Event::RuntimeFault(generation));
            }
            Phase::Stopped | Phase::Stopping | Phase::Failed | Phase::Recovering => {}
        }
    }

    fn send_ping(&mut self, now: Millis) {
        let Some(generation) = self.process.as_ref().map(|process| process.generation) else {
            return;
        };
        self.next_ping_id = self.next_ping_id.wrapping_add(1);
        if self.next_ping_id == 0 {
            self.next_ping_id = 1;
        }
        let id = self.next_ping_id;
        let sent = self
            .process
            .as_ref()
            .is_some_and(|process| process.send(&AdapterFrame::Ping { id }));
        if sent {
            self.pending_ping = Some((id, now.saturating_add(self.config.health_timeout_ms)));
            self.next_ping_at = None;
        } else {
            self.fault(generation, now);
        }
    }

    fn report(&mut self, job: JobId, outcome: JobOutcome) {
        let Some(index) = self.jobs.iter().position(|pending| pending.job == job) else {
            return;
        };
        let mut pending = self.jobs.remove(index);
        let result = match outcome {
            JobOutcome::Succeeded => match pending.response.take() {
                Some(response) => Ok(response),
                None => Err(CuaError::Interrupted(Cause::UnknownCompletion)),
            },
            JobOutcome::CancelledBeforeDispatch => Err(CuaError::Cancelled),
            JobOutcome::CancelledBeforeEffect => {
                Err(pending.settlement.take().unwrap_or(CuaError::Cancelled))
            }
            JobOutcome::NotStarted(cause) => Err(CuaError::NotStarted(cause)),
            JobOutcome::Interrupted(cause) => Err(CuaError::Interrupted(cause)),
        };
        let _ = pending.result.send(result);
    }

    fn handle_command(&mut self, command: AdapterCommand) {
        let now = self.now();
        match command {
            AdapterCommand::Submit {
                request,
                accepted,
                result,
            } => self.handle_submit(request, accepted, result, now),
            AdapterCommand::Cancel { job } => {
                let effects = self.step(now, Event::Cancel(job));
                self.handle_effects(effects, now);
            }
            AdapterCommand::Phase { reply } => {
                let _ = reply.send(self.lifecycle.phase());
            }
            AdapterCommand::Shutdown { reply } => self.begin_shutdown(reply),
        }
    }

    fn begin_shutdown(&mut self, reply: Option<SyncSender<Result<(), CuaError>>>) {
        if let Some(reply) = reply {
            self.shutdown_waiters.push(reply);
        }
        if self.closed {
            return;
        }
        self.closed = true;
        let now = self.now();
        let effects = self.step(now, Event::Shutdown);
        self.handle_effects(effects, now);
    }

    fn handle_submit(
        &mut self,
        request: GuiRequest,
        accepted: SyncSender<Result<JobId, CuaError>>,
        result: SyncSender<Result<GuiResponse, CuaError>>,
        now: Millis,
    ) {
        if self.closed {
            let _ = accepted.send(Err(CuaError::Rejected(Rejected::Closed)));
            return;
        }
        let size = serde_json::to_vec(&request.payload)
            .map(|bytes| bytes.len())
            .unwrap_or(usize::MAX);
        if size > self.config.max_payload_bytes {
            let _ = accepted.send(Err(CuaError::Refused(Refusal::PayloadTooLarge {
                limit: self.config.max_payload_bytes,
            })));
            return;
        }
        if let Err(refusal) = self.admit(&request) {
            let _ = accepted.send(Err(CuaError::Refused(refusal)));
            return;
        }
        if request.expected_generation.is_some_and(|expected| {
            self.process
                .as_ref()
                .is_none_or(|process| process.generation.as_u64() != expected)
        }) {
            let _ = accepted.send(Err(CuaError::StaleGeneration));
            return;
        }
        let effects = self.step(now, Event::Submit);
        let mut accepted_job = None;
        let mut rejected = None;
        for effect in &effects {
            match effect {
                Effect::Accepted(job) => accepted_job = Some(*job),
                Effect::Rejected(reason) => rejected = Some(*reason),
                _ => {}
            }
        }
        if let Some(reason) = rejected {
            let _ = accepted.send(Err(CuaError::Rejected(reason)));
            return;
        }
        let Some(job) = accepted_job else {
            let _ = accepted.send(Err(CuaError::Rejected(Rejected::Closed)));
            return;
        };
        self.jobs.push(PendingJob {
            job,
            wire_id: None,
            request,
            result,
            response: None,
            settlement: None,
        });
        let _ = accepted.send(Ok(job));
        self.handle_effects(effects, now);
    }

    fn handle_driver_event(&mut self, event: DriverEvent) {
        let now = self.now();
        match event {
            DriverEvent::Line { generation, line } => self.handle_line(generation, &line, now),
            DriverEvent::Closed { generation } => self.handle_closed(generation, now),
            DriverEvent::Violation { generation } => self.handle_violation(generation, now),
            DriverEvent::WriteFailed { generation } => self.handle_closed(generation, now),
        }
    }

    fn current_process(&self, generation: Generation) -> bool {
        self.process
            .as_ref()
            .is_some_and(|process| process.generation == generation)
    }

    fn handle_line(&mut self, generation: Generation, line: &str, now: Millis) {
        if !self.current_process(generation) {
            return;
        }
        let frame: DriverFrame = match serde_json::from_str(line) {
            Ok(frame) => frame,
            Err(_) => {
                self.fault(generation, now);
                return;
            }
        };
        match frame {
            DriverFrame::Ready {
                protocol,
                capabilities,
            } => {
                if !matches!(self.lifecycle.phase(), Phase::Starting)
                    || protocol != PROTOCOL_VERSION
                {
                    self.fault(generation, now);
                    return;
                }
                self.driver_caps = capabilities;
                self.step_and_handle(now, Event::Ready(generation));
            }
            DriverFrame::Pong { id } => match self.pending_ping {
                Some((expected, _)) if expected == id => {
                    self.pending_ping = None;
                    if matches!(self.lifecycle.phase(), Phase::Ready | Phase::Idle) {
                        self.next_ping_at =
                            Some(now.saturating_add(self.config.health_interval_ms));
                    }
                }
                _ => self.fault(generation, now),
            },
            DriverFrame::JobResult {
                id,
                ok,
                applied,
                cancelled,
                code,
                error,
                payload,
            } => self.handle_result(
                generation,
                JobResultFields {
                    id,
                    ok,
                    applied,
                    cancelled,
                    code,
                    error,
                    payload,
                },
                now,
            ),
        }
    }

    fn handle_result(&mut self, generation: Generation, result: JobResultFields, now: Millis) {
        let Some(active) = self.lifecycle.active_job() else {
            self.fault(generation, now);
            return;
        };
        let Some(index) = self
            .jobs
            .iter()
            .position(|pending| pending.job == active && pending.wire_id == Some(result.id))
        else {
            self.fault(generation, now);
            return;
        };
        let completion = if result.ok {
            if result.applied == Some(false) || result.cancelled || result.error.is_some() {
                self.fault(generation, now);
                return;
            }
            self.jobs[index].response = Some(GuiResponse {
                generation: generation.as_u64(),
                payload: result.payload.unwrap_or(Value::Null),
            });
            Completion::Succeeded
        } else if result.applied == Some(false) {
            if result.cancelled {
                self.jobs[index].settlement = Some(CuaError::Cancelled);
            } else {
                self.jobs[index].settlement = Some(CuaError::DriverRejected {
                    code: truncate(
                        result.code.unwrap_or_else(|| "DRIVER_ERROR".to_string()),
                        64,
                    ),
                    message: truncate(
                        result
                            .error
                            .unwrap_or_else(|| "driver rejected the request".to_string()),
                        512,
                    ),
                });
            }
            Completion::CancelledBeforeEffect
        } else {
            Completion::Unknown
        };
        self.step_and_handle(
            now,
            Event::Completed {
                generation,
                job: active,
                completion,
            },
        );
    }

    fn handle_closed(&mut self, generation: Generation, now: Millis) {
        if !self.current_process(generation) {
            return;
        }
        self.poll_process(now);
        if self.current_process(generation) {
            self.exit_grace = Some(now.saturating_add(self.config.exit_grace_ms));
        }
    }

    fn handle_violation(&mut self, generation: Generation, now: Millis) {
        if !self.current_process(generation) {
            return;
        }
        self.fault(generation, now);
    }

    fn run_timers(&mut self) {
        let now = self.now();
        if self.process.is_some() {
            self.poll_process(now);
        }
        if let Some(deadline) = self.lifecycle.next_deadline() {
            if now >= deadline {
                let effects = self.step(now, Event::Tick);
                self.handle_effects(effects, now);
            }
        }
        let now = self.now();
        if let Some(deadline) = self.exit_grace {
            if self.process.is_none() {
                self.exit_grace = None;
            } else if now >= deadline {
                self.exit_grace = None;
                if let Some(generation) = self.process.as_ref().map(|process| process.generation) {
                    self.fault(generation, now);
                }
            }
        }
        if let Some((_, deadline)) = self.pending_ping {
            if now >= deadline {
                self.pending_ping = None;
                if let Some(generation) = self.process.as_ref().map(|process| process.generation) {
                    self.fault(generation, now);
                }
            }
        }
        if matches!(self.lifecycle.phase(), Phase::Ready | Phase::Idle)
            && self.pending_ping.is_none()
        {
            let at = *self
                .next_ping_at
                .get_or_insert(now.saturating_add(self.config.health_interval_ms));
            if now >= at {
                self.send_ping(now);
            }
        }
        if matches!(self.lifecycle.phase(), Phase::Failed) && self.process.is_some() {
            self.force_stop_process(now);
        }
    }

    fn maybe_finish(&mut self) {
        if !self.closed {
            return;
        }
        match self.lifecycle.phase() {
            Phase::Stopped => {
                self.finished = true;
                for waiter in self.shutdown_waiters.drain(..) {
                    let _ = waiter.send(Ok(()));
                }
            }
            Phase::Failed if self.process.is_none() => {
                self.finished = true;
                for waiter in self.shutdown_waiters.drain(..) {
                    let _ = waiter.send(Err(CuaError::StopUnconfirmed));
                }
            }
            _ => {}
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        if let Some(mut process) = self.process.take() {
            let _ = process.child.kill();
            let _ = process.child.wait();
            process.join_threads();
        }
    }
}

fn writer_loop(
    mut stdin: ChildStdin,
    rx: Receiver<WriterMsg>,
    generation: Generation,
    tx: Sender<Message>,
) {
    while let Ok(WriterMsg::Line(bytes)) = rx.recv() {
        if stdin
            .write_all(&bytes)
            .and_then(|()| stdin.flush())
            .is_err()
        {
            let _ = tx.send(Message::Driver(DriverEvent::WriteFailed { generation }));
            break;
        }
    }
}

fn reader_loop(stdout: ChildStdout, limit: usize, generation: Generation, tx: Sender<Message>) {
    let mut reader = BufReader::new(stdout);
    loop {
        match read_bounded_line(&mut reader, limit) {
            Ok(Some(bytes)) => {
                let trimmed = trim_line(&bytes);
                match String::from_utf8(trimmed.to_vec()) {
                    Ok(line) => {
                        if tx
                            .send(Message::Driver(DriverEvent::Line { generation, line }))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(_) => {
                        let _ = tx.send(Message::Driver(DriverEvent::Violation { generation }));
                        break;
                    }
                }
            }
            Ok(None) => {
                let _ = tx.send(Message::Driver(DriverEvent::Closed { generation }));
                break;
            }
            Err(_) => {
                let _ = tx.send(Message::Driver(DriverEvent::Violation { generation }));
                break;
            }
        }
    }
}

fn trim_line(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    if end > 0 && bytes[end - 1] == b'\n' {
        end -= 1;
    }
    if end > 0 && bytes[end - 1] == b'\r' {
        end -= 1;
    }
    &bytes[..end]
}

fn truncate(mut text: String, limit: usize) -> String {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

/// The driver is a console-subsystem stdio sidecar; a console-less host would
/// otherwise flash a console window for it. Its stdio are pipes/null, so it
/// never needs a console of its own.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
fn configure_driver_command(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn configure_driver_command(_command: &mut Command) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn driver_command_suppresses_a_console_window() {
        assert_eq!(CREATE_NO_WINDOW, 0x0800_0000);
        let mut command = Command::new("cmd");
        command.args(["/c", "exit", "0"]);
        configure_driver_command(&mut command);
        let status = command.status().expect("spawn with creation flags");
        assert!(status.success());
    }

    fn authorizer() -> Arc<dyn Authorizer> {
        Arc::new(|_: &GuiRequest| Ok(()))
    }

    #[test]
    fn default_config_keeps_the_120_second_idle_timeout() {
        let config = AdapterConfig::default();
        assert_eq!(config.lifecycle.idle_ms, 120_000);
        assert_eq!(config.lifecycle.startup_ms, 15_000);
        assert_eq!(config.lifecycle.job_ms, 60_000);
        assert_eq!(config.lifecycle.cancel_grace_ms, 5_000);
        assert_eq!(config.lifecycle.stop_ms, 10_000);
        assert_eq!(config.lifecycle.recovery_backoff_ms, 2_000);
        assert_eq!(config.lifecycle.max_pending, 16);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn invalid_configs_and_sidecars_are_rejected() {
        let grants = Arc::new(GrantTable::new(CapabilitySet::ALL));
        let config = AdapterConfig {
            health_interval_ms: 0,
            ..AdapterConfig::default()
        };
        assert_eq!(
            CuaAdapter::new(
                config,
                SidecarCommand::new("driver"),
                authorizer(),
                Arc::clone(&grants)
            )
            .err(),
            Some(AdapterError::InvalidConfig)
        );
        let config = AdapterConfig {
            lifecycle: LifecycleConfig {
                idle_ms: 0,
                ..LifecycleConfig::default()
            },
            ..AdapterConfig::default()
        };
        assert_eq!(
            CuaAdapter::new(
                config,
                SidecarCommand::new("driver"),
                authorizer(),
                Arc::clone(&grants)
            )
            .err(),
            Some(AdapterError::InvalidConfig)
        );
        assert_eq!(
            CuaAdapter::new(
                AdapterConfig::default(),
                SidecarCommand::new(""),
                authorizer(),
                grants
            )
            .err(),
            Some(AdapterError::InvalidSidecar)
        );
    }

    #[test]
    fn adapter_handle_is_send_sync_and_cloneable() {
        fn assert_send_sync_clone<T: Send + Sync + Clone>() {}
        fn assert_send<T: Send>() {}
        assert_send_sync_clone::<CuaAdapter>();
        assert_send::<JobHandle>();
    }
}
