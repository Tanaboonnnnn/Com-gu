//! Owner/settlement candidate, included only by the synthetic integration tests.
use std::io::{self, Read};
use std::process::{Child, ExitStatus};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

const PREFIX_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ObservedExit {
    Code(i32),
    #[cfg(unix)]
    Signal(i32),
    Opaque,
}

impl From<ExitStatus> for ObservedExit {
    fn from(status: ExitStatus) -> Self {
        if let Some(code) = status.code() {
            return Self::Code(code);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            if let Some(signal) = status.signal() {
                return Self::Signal(signal);
            }
        }
        Self::Opaque
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcessObservation {
    Pending,
    Exited(ObservedExit),
    Unavailable,
}

/// Receipt for a request, never a job result or evidence of termination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CancelReceipt {
    KillRequested,
    Unconfirmed,
    AlreadyExited(ObservedExit),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Capture<'a> {
    Pending,
    Complete { prefix: &'a [u8], truncated: bool },
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct View<'a> {
    pub(crate) process: ProcessObservation,
    pub(crate) stdout: Capture<'a>,
    pub(crate) stderr: Capture<'a>,
}

struct Output {
    prefix: Vec<u8>,
    truncated: bool,
}

enum Drain {
    Pending(Receiver<io::Result<Output>>),
    Complete(Output),
    Unavailable,
}

impl Drain {
    fn start(pipe: Option<impl Read + Send + 'static>) -> Self {
        let Some(pipe) = pipe else {
            return Self::Unavailable;
        };
        let (send, receive) = mpsc::sync_channel(1);
        // This reader owns only its pipe; it cannot signal or wait for a process.
        match thread::Builder::new()
            .name("comgu-fixture-drain".into())
            .spawn(move || {
                let _ = send.send(Self::read_pipe(pipe));
            }) {
            Ok(_) => Self::Pending(receive),
            Err(_) => Self::Unavailable,
        }
    }

    fn read_pipe(mut pipe: impl Read) -> io::Result<Output> {
        let mut output = Output {
            prefix: Vec::with_capacity(PREFIX_BYTES),
            truncated: false,
        };
        let mut chunk = [0; 2048];
        loop {
            let count = match pipe.read(&mut chunk) {
                Ok(0) => return Ok(output),
                Ok(count) => count,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            };
            let retained = (PREFIX_BYTES - output.prefix.len()).min(count);
            output.prefix.extend_from_slice(&chunk[..retained]);
            output.truncated |= retained < count;
        }
    }

    fn poll(&mut self) -> Capture<'_> {
        if let Self::Pending(receive) = self {
            match receive.try_recv() {
                Ok(Ok(output)) => *self = Self::Complete(output),
                Ok(Err(_)) | Err(TryRecvError::Disconnected) => *self = Self::Unavailable,
                Err(TryRecvError::Empty) => {}
            }
        }
        match self {
            Self::Pending(_) => Capture::Pending,
            Self::Complete(output) => Capture::Complete {
                prefix: &output.prefix,
                truncated: output.truncated,
            },
            Self::Unavailable => Capture::Unavailable,
        }
    }
}

pub(crate) struct Owner {
    child: Child,
    exit: Option<ObservedExit>,
    cancel: Option<CancelReceipt>,
    stdout: Drain,
    stderr: Drain,
}

impl Owner {
    /// Transfer the only wait/kill rights for one already-started, direct fixture child.
    /// This module provides no process creation or stdin/PTY interface.
    pub(crate) fn adopt(mut child: Child) -> Self {
        let stdout = Drain::start(child.stdout.take());
        let stderr = Drain::start(child.stderr.take());
        Self {
            child,
            exit: None,
            cancel: None,
            stdout,
            stderr,
        }
    }

    fn observe(&mut self) -> ProcessObservation {
        if let Some(exit) = self.exit {
            return ProcessObservation::Exited(exit);
        }
        match self.child.try_wait() {
            Ok(None) => ProcessObservation::Pending,
            Ok(Some(native)) => {
                let exit = native.into();
                self.exit = Some(exit);
                ProcessObservation::Exited(exit)
            }
            Err(_) => ProcessObservation::Unavailable,
        }
    }

    pub(crate) fn poll(&mut self) -> View<'_> {
        View {
            process: self.observe(),
            stdout: self.stdout.poll(),
            stderr: self.stderr.poll(),
        }
    }

    pub(crate) fn request_cancel(&mut self) -> CancelReceipt {
        if let Some(receipt) = self.cancel {
            return receipt;
        }
        let receipt = match self.observe() {
            ProcessObservation::Exited(exit) => CancelReceipt::AlreadyExited(exit),
            ProcessObservation::Pending if self.child.kill().is_ok() => {
                CancelReceipt::KillRequested
            }
            // No PID fallback, no replay, no invented exit or successful cancellation.
            ProcessObservation::Pending | ProcessObservation::Unavailable => {
                CancelReceipt::Unconfirmed
            }
        };
        self.cancel = Some(receipt);
        receipt
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        // Only suitable for a controlled direct fixture, with no inherited pipe
        // writers or stuck-child guarantees. Wait only after accepting a kill.
        // No cross-owner raw PID or process-tree operation.
        if !matches!(self.observe(), ProcessObservation::Exited(_))
            && self.request_cancel() == CancelReceipt::KillRequested
        {
            let _ = self.child.wait();
        }
    }
}
