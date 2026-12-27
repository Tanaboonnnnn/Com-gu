#![allow(unsafe_code)]

use crate::command::TerminalSize;
use crate::platform::{SpawnRequest, confinement_error};
use crate::session::{ExitStatus, TerminalError};
use comgu_confinement::PreparedConfinement;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{Mode, OFlags, fcntl_getfl, fcntl_setfl, open};
use rustix::io::{Errno, FdFlags, fcntl_setfd};
use rustix::pipe::pipe;
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, WaitOptions, ioctl_tiocsctty, kill_process_group, setsid,
    waitid, waitpid,
};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_DRAIN_AFTER_EXIT: usize = 64 * 1024;
const POLL_TIMEOUT: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 100_000_000,
};

pub(crate) struct PlatformSession {
    pid: Pid,
    pgid: Pid,
    writer: Mutex<Option<File>>,
    resize: File,
    reaped: AtomicBool,
    child_exited: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    wake_write: OwnedFd,
}

impl PlatformSession {
    pub(crate) fn spawn(
        request: SpawnRequest,
    ) -> Result<(Self, Box<dyn Read + Send>), TerminalError> {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)
            .map_err(|_| TerminalError::Unsupported)?;
        fcntl_setfd(&master, FdFlags::CLOEXEC).map_err(|_| TerminalError::Unavailable)?;
        let master_flags = fcntl_getfl(&master).map_err(|_| TerminalError::Unavailable)?;
        fcntl_setfl(&master, master_flags | OFlags::NONBLOCK)
            .map_err(|_| TerminalError::Unavailable)?;
        grantpt(&master).map_err(|_| TerminalError::Unavailable)?;
        unlockpt(&master).map_err(|_| TerminalError::Unavailable)?;
        let slave_name = ptsname(&master, Vec::new()).map_err(|_| TerminalError::Unavailable)?;
        let slave = open(
            slave_name.as_c_str(),
            OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| TerminalError::Unavailable)?;
        let _ = tcsetwinsize(&master, winsize(request.size));

        let stdin_fd = slave.try_clone().map_err(|_| TerminalError::Unavailable)?;
        let stdout_fd = slave.try_clone().map_err(|_| TerminalError::Unavailable)?;
        let stderr_fd = slave.try_clone().map_err(|_| TerminalError::Unavailable)?;
        let slave_raw = slave.as_raw_fd();

        let mut command = Command::new(&request.program);
        command
            .args(&request.args)
            .current_dir(&request.cwd)
            .env_clear();
        for (key, value) in &request.env {
            command.env(key, value);
        }
        command
            .stdin(Stdio::from(stdin_fd))
            .stdout(Stdio::from(stdout_fd))
            .stderr(Stdio::from(stderr_fd));

        let prepared = match (&request.confinement, &request.confinement_scope) {
            (Some(policy), Some(scope)) => Some(
                PreparedConfinement::prepare_scoped(policy, scope).map_err(confinement_error)?,
            ),
            (Some(policy), None) => {
                Some(PreparedConfinement::prepare(policy).map_err(confinement_error)?)
            }
            (None, _) => None,
        };

        // SAFETY: the closure runs in the forked child before exec and only
        // calls async-signal-safe rustix syscalls and the confinement apply
        // step (raw syscalls, no allocation). The child becomes a session
        // leader with the PTY slave as its controlling terminal so cancellation
        // can signal the whole process group.
        unsafe {
            command.pre_exec(move || {
                setsid().map_err(errno_to_io)?;
                ioctl_tiocsctty(BorrowedFd::borrow_raw(slave_raw)).map_err(errno_to_io)?;
                if let Some(prepared) = &prepared {
                    prepared.apply_in_child().map_err(|error| match error {
                        comgu_confinement::ConfinementError::ApplyFailed(errno) => {
                            std::io::Error::from_raw_os_error(errno)
                        }
                        _ => std::io::Error::from_raw_os_error(1),
                    })?;
                }
                Ok(())
            });
        }

        let child = command.spawn().map_err(|_| TerminalError::SpawnFailed)?;
        let pid = Pid::from_raw(child.id() as i32).ok_or(TerminalError::SpawnFailed)?;
        drop(child);

        let (wake_read, wake_write) = pipe().map_err(|_| TerminalError::Unavailable)?;
        fcntl_setfd(&wake_read, FdFlags::CLOEXEC).map_err(|_| TerminalError::Unavailable)?;
        fcntl_setfd(&wake_write, FdFlags::CLOEXEC).map_err(|_| TerminalError::Unavailable)?;

        let reader_file = File::from(master.try_clone().map_err(|_| TerminalError::Unavailable)?);
        let writer_file = File::from(master);
        let resize_file = writer_file
            .try_clone()
            .map_err(|_| TerminalError::Unavailable)?;
        let child_exited = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let reader = PtyReader {
            master: reader_file,
            wake_read,
            slave: Arc::new(Mutex::new(Some(slave))),
            child_exited: Arc::clone(&child_exited),
            stop: Arc::clone(&stop),
            pending: VecDeque::new(),
            slave_closed: false,
            wake_closed: false,
            eof: false,
        };
        Ok((
            Self {
                pid,
                pgid: pid,
                writer: Mutex::new(Some(writer_file)),
                resize: resize_file,
                reaped: AtomicBool::new(false),
                child_exited,
                stop,
                wake_write,
            },
            Box::new(reader),
        ))
    }

    pub(crate) fn write_input(&self, data: &[u8]) -> Result<usize, TerminalError> {
        let mut guard = self
            .writer
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let Some(file) = guard.as_mut() else {
            return Err(TerminalError::InputClosed);
        };
        let mut written = 0usize;
        while written < data.len() {
            match file.write(&data[written..]) {
                Ok(0) => return Err(TerminalError::InputClosed),
                Ok(count) => written += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    let mut fds = [PollFd::from_borrowed_fd(file.as_fd(), PollFlags::OUT)];
                    match poll(&mut fds, Some(&POLL_TIMEOUT)) {
                        Ok(_) => continue,
                        Err(Errno::INTR) => continue,
                        Err(_) => return Err(TerminalError::InputClosed),
                    }
                }
                Err(_) => return Err(TerminalError::InputClosed),
            }
        }
        Ok(written)
    }

    pub(crate) fn close_input(&self) {
        let _ = self
            .writer
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
    }

    pub(crate) fn resize(&self, size: TerminalSize) -> Result<(), TerminalError> {
        tcsetwinsize(&self.resize, winsize(size)).map_err(|_| TerminalError::Unavailable)
    }

    pub(crate) fn terminate_tree(&self) -> bool {
        kill_process_group(self.pgid, Signal::KILL).is_ok()
    }

    pub(crate) fn wait_for_exit(&self) -> ExitStatus {
        let status = loop {
            match waitid(
                WaitId::Pid(self.pid),
                WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
            ) {
                Ok(Some(status)) => {
                    if let Some(code) = status.exit_status() {
                        break ExitStatus::Exited(code);
                    }
                    if let Some(signal) = status.terminating_signal() {
                        break ExitStatus::Signaled(signal);
                    }
                    break ExitStatus::Unknown;
                }
                Ok(None) => continue,
                Err(Errno::INTR) => continue,
                Err(_) => break ExitStatus::Unknown,
            }
        };
        self.child_exited.store(true, Ordering::Release);
        let _ = rustix::io::write(&self.wake_write, b"x");
        status
    }

    pub(crate) fn reap(&self) {
        if !self.reaped.swap(true, Ordering::AcqRel) {
            let _ = waitpid(Some(self.pid), WaitOptions::empty());
        }
    }

    pub(crate) fn close(&self) {
        self.close_input();
    }

    pub(crate) fn stop_reader(&self) {
        self.stop.store(true, Ordering::Release);
        let _ = rustix::io::write(&self.wake_write, b"x");
    }
}

/// Reads the PTY master while the parent keeps its slave descriptor open.
///
/// On XNU, closing the last slave descriptor flushes the PTY output queue, so
/// a fast-exiting child's output can be discarded before the reader observes
/// it. The parent therefore retains its slave descriptor until the child has
/// exited and all currently buffered output has been drained into `pending`.
struct PtyReader {
    master: File,
    wake_read: OwnedFd,
    slave: Arc<Mutex<Option<OwnedFd>>>,
    child_exited: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    pending: VecDeque<u8>,
    slave_closed: bool,
    wake_closed: bool,
    eof: bool,
}

impl PtyReader {
    fn close_slave(&mut self) {
        if !self.slave_closed {
            self.slave_closed = true;
            let _ = self
                .slave
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take();
        }
    }

    fn drain_after_exit(&mut self) -> io::Result<()> {
        let mut buffer = [0u8; 4096];
        let mut drained = 0usize;
        while drained < MAX_DRAIN_AFTER_EXIT {
            match self.master.read(&mut buffer) {
                Ok(0) => {
                    self.eof = true;
                    break;
                }
                Ok(count) => {
                    self.pending.extend(buffer[..count].iter().copied());
                    drained += count;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.raw_os_error() == Some(Errno::IO.raw_os_error()) => {
                    self.eof = true;
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

impl Read for PtyReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if !self.pending.is_empty() {
                let count = buf.len().min(self.pending.len());
                for slot in &mut buf[..count] {
                    *slot = self.pending.pop_front().expect("pending length checked");
                }
                return Ok(count);
            }
            if self.eof {
                return Ok(0);
            }
            if self.stop.load(Ordering::Acquire) {
                self.close_slave();
                self.eof = true;
                return Ok(0);
            }
            if self.child_exited.load(Ordering::Acquire) && !self.slave_closed {
                let drained = self.drain_after_exit();
                self.close_slave();
                drained?;
                continue;
            }
            match self.master.read(buf) {
                Ok(0) => {
                    self.eof = true;
                    return Ok(0);
                }
                Ok(count) => return Ok(count),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) if error.raw_os_error() == Some(Errno::IO.raw_os_error()) => {
                    self.eof = true;
                    return Ok(0);
                }
                Err(error) => return Err(error),
            }
            let mut fds = [
                PollFd::from_borrowed_fd(self.master.as_fd(), PollFlags::IN),
                PollFd::from_borrowed_fd(self.wake_read.as_fd(), PollFlags::IN),
            ];
            let count = if self.wake_closed { 1 } else { 2 };
            let ready = match poll(&mut fds[..count], Some(&POLL_TIMEOUT)) {
                Ok(ready) => ready,
                Err(Errno::INTR) => continue,
                Err(error) => return Err(errno_to_io(error)),
            };
            if ready == 0 {
                continue;
            }
            if count == 2 {
                let wake = fds[1].revents();
                if wake.intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR) {
                    let mut scratch = [0u8; 64];
                    match rustix::io::read(&self.wake_read, &mut scratch) {
                        Ok(0) => {
                            self.wake_closed = true;
                            if !self.child_exited.load(Ordering::Acquire) {
                                self.stop.store(true, Ordering::Release);
                            }
                        }
                        Ok(_) | Err(Errno::INTR) => {}
                        Err(_) => {
                            self.wake_closed = true;
                            if !self.child_exited.load(Ordering::Acquire) {
                                self.stop.store(true, Ordering::Release);
                            }
                        }
                    }
                    continue;
                }
            }
        }
    }
}

fn errno_to_io(error: Errno) -> std::io::Error {
    std::io::Error::from_raw_os_error(error.raw_os_error())
}

fn winsize(size: TerminalSize) -> Winsize {
    Winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
    use std::time::{Duration, Instant};

    fn read_all(mut reader: Box<dyn Read + Send>, sender: &Sender<&'static str>) -> Vec<u8> {
        let mut output = Vec::new();
        let mut buffer = [0u8; 1024];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    output.extend_from_slice(&buffer[..count]);
                    let _ = sender.send("read");
                }
                Err(error) => panic!("read failed: {error}"),
            }
        }
        let _ = sender.send("eof");
        output
    }

    #[test]
    fn fast_exiting_child_output_survives_until_reader_drains() {
        let (sender, receiver) = channel();
        let worker = std::thread::spawn(move || {
            let request = SpawnRequest {
                program: PathBuf::from("/bin/echo"),
                args: vec![OsString::from("hello world")],
                cwd: std::env::temp_dir(),
                env: Vec::new(),
                size: TerminalSize::default(),
                confinement: None,
                confinement_scope: None,
            };
            let (platform, reader) = PlatformSession::spawn(request).expect("spawn");
            let _ = sender.send("spawned");
            // XNU completes a PTY session leader's exit only after its terminal
            // output drains, so macOS must read the master while waiting for
            // exit. Linux exits without waiting for the drain, which keeps the
            // child-exits-before-reader-drains path covered there.
            #[cfg(target_os = "macos")]
            let output = {
                let reader_sender = sender.clone();
                let reader_thread = std::thread::spawn(move || read_all(reader, &reader_sender));
                assert_eq!(platform.wait_for_exit(), ExitStatus::Exited(0));
                let _ = sender.send("exited");
                reader_thread.join().expect("reader panicked")
            };
            #[cfg(not(target_os = "macos"))]
            let output = {
                assert_eq!(platform.wait_for_exit(), ExitStatus::Exited(0));
                let _ = sender.send("exited");
                read_all(reader, &sender)
            };
            platform.reap();
            let _ = sender.send("reaped");
            assert!(
                String::from_utf8_lossy(&output).contains("hello world"),
                "output lost: {:?}",
                String::from_utf8_lossy(&output)
            );
            let _ = sender.send("done");
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut stage = "start";
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match receiver.recv_timeout(remaining) {
                Ok(message) => {
                    stage = message;
                    if stage == "done" {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    panic!("timed out waiting for reader EOF (last stage: {stage})");
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        worker.join().expect("worker panicked");
    }
}
