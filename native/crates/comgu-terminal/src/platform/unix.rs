#![allow(unsafe_code)]

use crate::command::TerminalSize;
use crate::platform::SpawnRequest;
use crate::session::{ExitStatus, TerminalError};
use comgu_confinement::PreparedConfinement;
use rustix::fs::{Mode, OFlags, open};
use rustix::io::{Errno, FdFlags, fcntl_setfd};
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, WaitOptions, ioctl_tiocsctty, kill_process_group, setsid,
    waitid, waitpid,
};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, BorrowedFd};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) struct PlatformSession {
    pid: Pid,
    pgid: Pid,
    writer: Mutex<Option<File>>,
    resize: File,
    reaped: AtomicBool,
}

impl PlatformSession {
    pub(crate) fn spawn(
        request: SpawnRequest,
    ) -> Result<(Self, Box<dyn Read + Send>), TerminalError> {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)
            .map_err(|_| TerminalError::Unsupported)?;
        fcntl_setfd(&master, FdFlags::CLOEXEC).map_err(|_| TerminalError::Unavailable)?;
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

        let prepared = match &request.confinement {
            Some(policy) => Some(
                PreparedConfinement::prepare(policy)
                    .map_err(|_| TerminalError::ConfinementUnavailable)?,
            ),
            None => None,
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
        drop(slave);
        let pid = Pid::from_raw(child.id() as i32).ok_or(TerminalError::SpawnFailed)?;
        drop(child);

        let reader_file = File::from(master.try_clone().map_err(|_| TerminalError::Unavailable)?);
        let writer_file = File::from(master);
        let resize_file = writer_file
            .try_clone()
            .map_err(|_| TerminalError::Unavailable)?;
        Ok((
            Self {
                pid,
                pgid: pid,
                writer: Mutex::new(Some(writer_file)),
                resize: resize_file,
                reaped: AtomicBool::new(false),
            },
            Box::new(reader_file),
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
        match file.write_all(data) {
            Ok(()) => Ok(data.len()),
            Err(_) => Err(TerminalError::InputClosed),
        }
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
        loop {
            match waitid(
                WaitId::Pid(self.pid),
                WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
            ) {
                Ok(Some(status)) => {
                    if let Some(code) = status.exit_status() {
                        return ExitStatus::Exited(code);
                    }
                    if let Some(signal) = status.terminating_signal() {
                        return ExitStatus::Signaled(signal);
                    }
                    return ExitStatus::Unknown;
                }
                Ok(None) => continue,
                Err(Errno::INTR) => continue,
                Err(_) => return ExitStatus::Unknown,
            }
        }
    }

    pub(crate) fn reap(&self) {
        if !self.reaped.swap(true, Ordering::AcqRel) {
            let _ = waitpid(Some(self.pid), WaitOptions::empty());
        }
    }

    pub(crate) fn close(&self) {
        self.close_input();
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
