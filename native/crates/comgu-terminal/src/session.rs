use crate::command::{CommandSpec, EnvPolicy, TerminalSize};
use crate::output::{OutputBuffer, OutputChunk, OutputCursor};
use crate::owner::{OwnerId, OwnerProof, SessionOwner};
use crate::platform::{PlatformSession, SpawnRequest};
use comgu_profile::ProfileLease;
use std::collections::HashMap;
use std::io::Read;
use std::marker::PhantomData;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const DEFAULT_MAX_SESSIONS: usize = 64;
pub const DEFAULT_OUTPUT_LIMIT: usize = 1024 * 1024;
pub const MIN_OUTPUT_LIMIT: usize = 4 * 1024;
pub const MAX_OUTPUT_LIMIT: usize = 4 * 1024 * 1024;
pub const DEFAULT_MAX_READ_BYTES: usize = 64 * 1024;
pub const DEFAULT_MAX_INPUT_BYTES: usize = 64 * 1024;
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;
pub const MAX_PRINCIPAL_BYTES: usize = 128;
pub const MAX_OWNERS: usize = 256;
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    pub max_sessions: usize,
    pub output_limit: usize,
    pub max_read_bytes: usize,
    pub max_input_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_sessions: DEFAULT_MAX_SESSIONS,
            output_limit: DEFAULT_OUTPUT_LIMIT,
            max_read_bytes: DEFAULT_MAX_READ_BYTES,
            max_input_bytes: DEFAULT_MAX_INPUT_BYTES,
        }
    }
}

impl Limits {
    fn validate(&self) -> Result<(), TerminalError> {
        if self.max_sessions == 0 || self.max_sessions > DEFAULT_MAX_SESSIONS {
            return Err(TerminalError::InvalidLimits);
        }
        if !(MIN_OUTPUT_LIMIT..=MAX_OUTPUT_LIMIT).contains(&self.output_limit) {
            return Err(TerminalError::InvalidLimits);
        }
        if self.max_read_bytes == 0 || self.max_read_bytes > self.output_limit {
            return Err(TerminalError::InvalidLimits);
        }
        if self.max_input_bytes == 0 || self.max_input_bytes > MAX_INPUT_BYTES {
            return Err(TerminalError::InvalidLimits);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExitStatus {
    Exited(i32),
    Signaled(i32),
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionStatus {
    Running,
    Exited(ExitStatus),
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CancelOutcome {
    AlreadyExited(ExitStatus),
    Requested,
    Unconfirmed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalError {
    InvalidLimits,
    InvalidPrincipal,
    InvalidCommand,
    InvalidSize,
    InvalidReadSize,
    InputTooLarge,
    UnknownOwner,
    UnknownSession,
    CapacityExhausted,
    SpawnFailed,
    InputClosed,
    Unsupported,
    Unavailable,
    ConfinementUnavailable,
    ConfinementUnsupported,
}

/// Opaque, stable session identity bound to the engine owner. Serial values
/// are never reused, so a closed id can never name a later session.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub struct SessionId {
    owner: OwnerId,
    serial: u64,
}

impl std::fmt::Display for SessionId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "term-{}-{}", self.owner.get(), self.serial)
    }
}

struct EngineState {
    sessions: HashMap<SessionId, Arc<SessionShared>>,
    owners: HashMap<SessionOwner, ()>,
    principals: HashMap<String, SessionOwner>,
    next_owner: u64,
    next_serial: u64,
}

struct OutputSignal {
    buffer: Mutex<OutputBuffer>,
    ready: Condvar,
}

struct SessionState {
    status: SessionStatus,
    cancel: Option<CancelOutcome>,
}

struct StateSignal {
    state: Mutex<SessionState>,
    changed: Condvar,
}

struct Threads {
    reader: Option<JoinHandle<()>>,
    waiter: Option<JoinHandle<()>>,
}

struct SessionShared {
    owner: SessionOwner,
    output: Arc<OutputSignal>,
    state: Arc<StateSignal>,
    process_lock: Arc<Mutex<()>>,
    platform: Arc<PlatformSession>,
    threads: Mutex<Threads>,
}

impl SessionShared {
    fn shutdown(&self) {
        {
            let _process = self
                .process_lock
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let guard = self
                .state
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if matches!(guard.status, SessionStatus::Running) {
                let _ = self.platform.terminate_tree();
            }
        }
        self.platform.close_input();
        self.platform.close();

        let deadline = Instant::now() + SHUTDOWN_WAIT;
        let mut guard = self
            .state
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        while matches!(guard.status, SessionStatus::Running) {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (next, _) = self
                .state
                .changed
                .wait_timeout(guard, deadline - now)
                .unwrap_or_else(|error| error.into_inner());
            guard = next;
        }
        drop(guard);

        let mut threads = self
            .threads
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(waiter) = threads.waiter.take()
            && waiter.is_finished()
        {
            let _ = waiter.join();
        }
        if let Some(reader) = threads.reader.take()
            && reader.is_finished()
        {
            let _ = reader.join();
        }
    }
}

fn reader_loop(mut reader: Box<dyn Read + Send>, output: Arc<OutputSignal>) {
    let mut buffer = [0u8; 4096];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                let mut guard = output
                    .buffer
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                guard.push(&buffer[..count]);
                output.ready.notify_all();
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let mut guard = output
        .buffer
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    guard.close();
    output.ready.notify_all();
}

fn waiter_loop(
    platform: Arc<PlatformSession>,
    state: Arc<StateSignal>,
    process_lock: Arc<Mutex<()>>,
) {
    let status = platform.wait_for_exit();
    let _process = process_lock
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    platform.reap();
    let mut guard = state
        .state
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if matches!(guard.status, SessionStatus::Running) {
        guard.status = SessionStatus::Exited(status);
    }
    state.changed.notify_all();
}

/// Owns native terminal sessions for one live profile lease.
pub struct TerminalEngine<'lease> {
    owner: OwnerId,
    _lease: PhantomData<&'lease ProfileLease>,
    limits: Limits,
    state: Mutex<EngineState>,
}

impl<'lease> TerminalEngine<'lease> {
    /// Creates an engine bound to the supplied proven owner. There is no
    /// constructor without an [`OwnerProof`].
    pub fn new(proof: OwnerProof<'lease>, limits: Limits) -> Result<Self, TerminalError> {
        limits.validate()?;
        Ok(Self {
            owner: proof.id(),
            _lease: PhantomData,
            limits,
            state: Mutex::new(EngineState {
                sessions: HashMap::new(),
                owners: HashMap::new(),
                principals: HashMap::new(),
                next_owner: 1,
                next_serial: 1,
            }),
        })
    }

    pub fn owner_id(&self) -> OwnerId {
        self.owner
    }

    /// Registers a proven caller principal (for example a proven conversation
    /// or a namespaced transport principal) and returns the handle required to
    /// create and continue its sessions. Registering the same principal again
    /// returns the same handle.
    pub fn register_owner(&self, principal: &str) -> Result<SessionOwner, TerminalError> {
        if principal.is_empty()
            || principal.len() > MAX_PRINCIPAL_BYTES
            || !principal.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
        {
            return Err(TerminalError::InvalidPrincipal);
        }
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(owner) = state.principals.get(principal) {
            return Ok(*owner);
        }
        if state.owners.len() >= MAX_OWNERS {
            return Err(TerminalError::CapacityExhausted);
        }
        let slot = state.next_owner;
        state.next_owner = state
            .next_owner
            .checked_add(1)
            .ok_or(TerminalError::CapacityExhausted)?;
        let owner = SessionOwner {
            engine: self.owner,
            slot,
        };
        state.owners.insert(owner, ());
        state.principals.insert(principal.to_owned(), owner);
        Ok(owner)
    }

    /// Launches one structured command in a new pseudo-terminal session.
    pub fn create_session(
        &self,
        owner: SessionOwner,
        spec: CommandSpec,
    ) -> Result<SessionId, TerminalError> {
        let size = TerminalSize::new(spec.size().cols, spec.size().rows)?;
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if owner.engine != self.owner || !state.owners.contains_key(&owner) {
            return Err(TerminalError::UnknownOwner);
        }
        if state.sessions.len() >= self.limits.max_sessions {
            return Err(TerminalError::CapacityExhausted);
        }
        let serial = state.next_serial;
        state.next_serial = state
            .next_serial
            .checked_add(1)
            .ok_or(TerminalError::CapacityExhausted)?;
        let id = SessionId {
            owner: self.owner,
            serial,
        };
        let request = SpawnRequest {
            program: spec.program().to_path_buf(),
            args: spec.args().to_vec(),
            cwd: spec.scope().cwd().to_path_buf(),
            env: EnvPolicy::child_environment(std::env::vars_os(), cfg!(windows), spec.env()),
            size,
            confinement: spec.confinement().cloned(),
            confinement_scope: spec.confinement_scope().map(|path| path.to_path_buf()),
        };
        let (platform, reader) = PlatformSession::spawn(request)?;
        let platform = Arc::new(platform);
        let output = Arc::new(OutputSignal {
            buffer: Mutex::new(OutputBuffer::new(self.limits.output_limit)),
            ready: Condvar::new(),
        });
        let session_state = Arc::new(StateSignal {
            state: Mutex::new(SessionState {
                status: SessionStatus::Running,
                cancel: None,
            }),
            changed: Condvar::new(),
        });
        let process_lock = Arc::new(Mutex::new(()));

        let reader_handle = match thread::Builder::new()
            .name(format!("comgu-term-read-{serial}"))
            .spawn({
                let output = Arc::clone(&output);
                move || reader_loop(reader, output)
            }) {
            Ok(handle) => handle,
            Err(_) => {
                platform.close();
                return Err(TerminalError::Unavailable);
            }
        };
        let waiter_handle = match thread::Builder::new()
            .name(format!("comgu-term-wait-{serial}"))
            .spawn({
                let platform = Arc::clone(&platform);
                let session_state = Arc::clone(&session_state);
                let process_lock = Arc::clone(&process_lock);
                move || waiter_loop(platform, session_state, process_lock)
            }) {
            Ok(handle) => handle,
            Err(_) => {
                platform.close();
                platform.stop_reader();
                let _ = reader_handle.join();
                return Err(TerminalError::Unavailable);
            }
        };

        let session = Arc::new(SessionShared {
            owner,
            output,
            state: session_state,
            process_lock,
            platform,
            threads: Mutex::new(Threads {
                reader: Some(reader_handle),
                waiter: Some(waiter_handle),
            }),
        });
        state.sessions.insert(id, session);
        Ok(id)
    }

    /// Non-draining status query. Missing, closed or foreign sessions are
    /// intentionally `Unknown` and never disclose presence.
    pub fn status(&self, owner: SessionOwner, id: SessionId) -> SessionStatus {
        match self.lookup(owner, id) {
            Ok(session) => {
                let guard = session
                    .state
                    .state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                guard.status
            }
            Err(_) => SessionStatus::Unknown,
        }
    }

    pub fn read_output(
        &self,
        owner: SessionOwner,
        id: SessionId,
        cursor: OutputCursor,
        max_bytes: usize,
    ) -> Result<OutputChunk, TerminalError> {
        if max_bytes == 0 || max_bytes > self.limits.max_read_bytes {
            return Err(TerminalError::InvalidReadSize);
        }
        let session = self.lookup(owner, id)?;
        let guard = session
            .output
            .buffer
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        Ok(guard.read(cursor, max_bytes))
    }

    /// Waits up to `timeout` for output after `cursor`, or returns early when
    /// the output stream closes. A timeout returns an empty, open chunk.
    pub fn wait_output(
        &self,
        owner: SessionOwner,
        id: SessionId,
        cursor: OutputCursor,
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<OutputChunk, TerminalError> {
        if max_bytes == 0 || max_bytes > self.limits.max_read_bytes {
            return Err(TerminalError::InvalidReadSize);
        }
        let session = self.lookup(owner, id)?;
        let deadline = Instant::now().checked_add(timeout);
        let mut guard = session
            .output
            .buffer
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        loop {
            let chunk = guard.read(cursor, max_bytes);
            if !chunk.data.is_empty() || chunk.closed {
                return Ok(chunk);
            }
            let Some(deadline) = deadline else {
                guard = session
                    .output
                    .ready
                    .wait(guard)
                    .unwrap_or_else(|error| error.into_inner());
                continue;
            };
            let now = Instant::now();
            if now >= deadline {
                return Ok(chunk);
            }
            let (next, _) = session
                .output
                .ready
                .wait_timeout(guard, deadline - now)
                .unwrap_or_else(|error| error.into_inner());
            guard = next;
        }
    }

    /// Writes bounded input to the session's pseudo-terminal.
    pub fn send_input(
        &self,
        owner: SessionOwner,
        id: SessionId,
        data: &[u8],
    ) -> Result<usize, TerminalError> {
        if data.len() > self.limits.max_input_bytes {
            return Err(TerminalError::InputTooLarge);
        }
        let session = self.lookup(owner, id)?;
        {
            let guard = session
                .state
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if !matches!(guard.status, SessionStatus::Running) {
                return Err(TerminalError::InputClosed);
            }
        }
        if data.is_empty() {
            return Ok(0);
        }
        session.platform.write_input(data)
    }

    pub fn resize(
        &self,
        owner: SessionOwner,
        id: SessionId,
        size: TerminalSize,
    ) -> Result<(), TerminalError> {
        let size = TerminalSize::new(size.cols, size.rows)?;
        let session = self.lookup(owner, id)?;
        session.platform.resize(size)
    }

    /// Requests termination of the session's owned process tree. The first
    /// call returns the receipt; repeats return the same receipt without
    /// issuing another kill.
    pub fn cancel(
        &self,
        owner: SessionOwner,
        id: SessionId,
    ) -> Result<CancelOutcome, TerminalError> {
        let session = self.lookup(owner, id)?;
        let _process = session
            .process_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut guard = session
            .state
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(receipt) = guard.cancel {
            return Ok(receipt);
        }
        let outcome = match guard.status {
            SessionStatus::Running => {
                if session.platform.terminate_tree() {
                    CancelOutcome::Requested
                } else {
                    CancelOutcome::Unconfirmed
                }
            }
            SessionStatus::Exited(status) => CancelOutcome::AlreadyExited(status),
            SessionStatus::Unknown => CancelOutcome::Unconfirmed,
        };
        guard.cancel = Some(outcome);
        Ok(outcome)
    }

    /// Waits up to `timeout` for the session's exit status.
    pub fn wait_exit(
        &self,
        owner: SessionOwner,
        id: SessionId,
        timeout: Duration,
    ) -> Result<Option<ExitStatus>, TerminalError> {
        let session = self.lookup(owner, id)?;
        let deadline = Instant::now().checked_add(timeout);
        let mut guard = session
            .state
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        loop {
            if let SessionStatus::Exited(status) = guard.status {
                return Ok(Some(status));
            }
            let Some(deadline) = deadline else {
                guard = session
                    .state
                    .changed
                    .wait(guard)
                    .unwrap_or_else(|error| error.into_inner());
                continue;
            };
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            let (next, _) = session
                .state
                .changed
                .wait_timeout(guard, deadline - now)
                .unwrap_or_else(|error| error.into_inner());
            guard = next;
        }
    }

    /// Terminates any running process tree, closes handles and retires the
    /// session id. The id is never reused.
    pub fn close_session(&self, owner: SessionOwner, id: SessionId) -> Result<(), TerminalError> {
        let session = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if owner.engine != self.owner || id.owner != self.owner {
                return Err(TerminalError::UnknownSession);
            }
            let Some(session) = state.sessions.get(&id) else {
                return Err(TerminalError::UnknownSession);
            };
            if session.owner != owner {
                return Err(TerminalError::UnknownSession);
            }
            state
                .sessions
                .remove(&id)
                .expect("session was just observed")
        };
        session.shutdown();
        Ok(())
    }

    /// Terminates every running process tree and retires every session.
    pub fn shutdown(&self) {
        let sessions: Vec<Arc<SessionShared>> = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.sessions.drain().map(|(_, session)| session).collect()
        };
        for session in sessions {
            session.shutdown();
        }
    }

    fn lookup(
        &self,
        owner: SessionOwner,
        id: SessionId,
    ) -> Result<Arc<SessionShared>, TerminalError> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if owner.engine != self.owner || id.owner != self.owner {
            return Err(TerminalError::UnknownSession);
        }
        let Some(session) = state.sessions.get(&id) else {
            return Err(TerminalError::UnknownSession);
        };
        if session.owner != owner {
            return Err(TerminalError::UnknownSession);
        }
        Ok(Arc::clone(session))
    }
}

impl Drop for TerminalEngine<'_> {
    fn drop(&mut self) {
        self.shutdown();
    }
}
