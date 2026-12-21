//! Test-only presentation seam. The status socket never carries this payload.
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fd::AsFd;
use rustix::fs::{self, FileType, OFlags};
use rustix::io::Errno;
use serde::Serialize;
use std::io;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub const OPT_IN: &str = "COMGU_DEV_MIGRATION_VIEW_FIXTURE";
type R<T> = Result<T, &'static str>;
const WIRE_LEN: usize = 4;
pub const HANDOFF: Duration = Duration::from_secs(10);
const REAP_GRACE: Duration = Duration::from_millis(1500);
const OWNER_READY: &[u8] = b"ready:pair\n";
const PAIR_VERIFIED: &[u8] = b"status:verified\n";
const STOPPED: &[u8] = b"stopped\n";
const SWITCH: &[u8] = b"read\n";

#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Light,
    Dark,
}
#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Locale {
    En,
    Th,
}
#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Presentation {
    pub theme: Theme,
    pub locale: Locale,
    pub minimize_to_tray: bool,
}
impl Presentation {
    fn frame(self) -> [u8; WIRE_LEN] {
        [
            1,
            match self.theme {
                Theme::Light => 0,
                Theme::Dark => 1,
            },
            match self.locale {
                Locale::En => 0,
                Locale::Th => 1,
            },
            u8::from(self.minimize_to_tray),
        ]
    }
    fn decode(raw: [u8; WIRE_LEN]) -> Option<Self> {
        let [1, theme @ (0 | 1), locale @ (0 | 1), minimize @ (0 | 1)] = raw else {
            return None;
        };
        Some(Self {
            theme: if theme == 0 {
                Theme::Light
            } else {
                Theme::Dark
            },
            locale: if locale == 0 { Locale::En } else { Locale::Th },
            minimize_to_tray: minimize == 1,
        })
    }
}

pub fn owner_id_valid(value: &str) -> bool {
    value.strip_prefix("dev-").is_some_and(|tail| {
        tail.len() == 16
            && tail
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}
fn anonymous_pipe(fd: impl AsFd, wanted: OFlags) -> bool {
    fs::fstat(&fd).is_ok_and(|s| FileType::from_raw_mode(s.st_mode) == FileType::Fifo)
        && fs::fstatfs(&fd).is_ok_and(|s| s.f_type == 0x5049_5045)
        && fs::fcntl_getfl(&fd).is_ok_and(|f| f & OFlags::ACCMODE == wanted)
}
fn read_exact_at(fd: impl AsFd, bytes: &mut [u8], end: Instant) -> R<()> {
    let mut filled = 0;
    while filled < bytes.len() {
        let left = end
            .checked_duration_since(Instant::now())
            .filter(|value| !value.is_zero())
            .ok_or("view-timeout")?;
        let ts = Timespec {
            tv_sec: left.as_secs() as _,
            tv_nsec: left.subsec_nanos() as _,
        };
        let mut fds = [PollFd::new(&fd, PollFlags::IN)];
        if poll(&mut fds, Some(&ts)).map_err(|_| "view-pipe-unavailable")? == 0 {
            return Err("view-timeout");
        }
        let count =
            rustix::io::read(&fd, &mut bytes[filled..]).map_err(|_| "view-pipe-unavailable")?;
        if count == 0 {
            return Err("view-pipe-closed");
        }
        filled += count;
    }
    Ok(())
}

const SAFE_PIPE_FRAME: usize = 512; // at most portable PIPE_BUF
pub struct Output(io::Stdout);
impl Output {
    pub fn checked() -> R<Self> {
        let out = io::stdout();
        if !anonymous_pipe(&out, OFlags::WRONLY) {
            return Err("view-private-pipe-required");
        }
        let flags = fs::fcntl_getfl(&out).map_err(|_| "view-pipe-unavailable")?;
        fs::fcntl_setfl(&out, flags | OFlags::NONBLOCK).map_err(|_| "view-pipe-unavailable")?;
        Ok(Self(out))
    }
    pub fn publish(&self, frame: &[u8], end: Instant) -> R<()> {
        if frame.is_empty() || frame.len() > SAFE_PIPE_FRAME {
            return Err("view-invalid-frame");
        }
        loop {
            let left = end
                .checked_duration_since(Instant::now())
                .filter(|value| !value.is_zero())
                .ok_or("view-timeout")?;
            // A nonblocking anonymous pipe write of <= PIPE_BUF is atomic:
            // all bytes become available to the reader, or none were sent.
            match rustix::io::write(&self.0, frame) {
                Ok(bytes) if bytes == frame.len() => return Ok(()),
                Err(Errno::INTR) => continue,
                Err(Errno::AGAIN) => (),
                Err(Errno::PIPE) => return Err("view-pipe-closed"),
                _ => return Err("view-pipe-unavailable"),
            }
            let ts = Timespec {
                tv_sec: left.as_secs() as _,
                tv_nsec: left.subsec_nanos() as _,
            };
            let mut fds = [PollFd::new(&self.0, PollFlags::OUT)];
            match poll(&mut fds, Some(&ts)) {
                Ok(0) => return Err("view-timeout"),
                Ok(_) | Err(Errno::INTR) => (),
                _ => return Err("view-pipe-unavailable"),
            }
        }
    }
}

pub fn echo_display_only() -> R<()> {
    // No migration path, mode, profile ID, raw JSON, or engine options in this message.
    // This side never labels bytes as migrated; the lock-holding supervisor does.
    let stdin = io::stdin();
    if !anonymous_pipe(&stdin, OFlags::RDONLY) {
        return Err("view-private-pipe-required");
    }
    let out = Output::checked()?;
    let mut raw = [0; WIRE_LEN];
    let end = Instant::now() + Duration::from_secs(2);
    read_exact_at(&stdin, &mut raw, end)?;
    let allowed = Presentation::decode(raw).ok_or("view-invalid-frame")?;
    out.publish(&allowed.frame(), end)
}

struct ChildView {
    child: Child,
    write_to: Option<ChildStdin>,
    read_from: ChildStdout,
}
impl ChildView {
    fn write(&mut self, frame: &[u8]) -> R<()> {
        let pipe = self.write_to.as_ref().ok_or("view-pipe-unavailable")?;
        // All writes are smaller than PIPE_BUF; this private descriptor is nonblocking.
        if rustix::io::write(pipe, frame).ok() != Some(frame.len()) {
            return Err("view-pipe-unavailable");
        }
        Ok(())
    }
    fn expect(&self, want: &[u8], end: Instant) -> R<()> {
        let mut buf = [0; 32];
        let frame = buf.get_mut(..want.len()).ok_or("view-invalid-frame")?;
        read_exact_at(&self.read_from, frame, end)?;
        if frame != want {
            return Err("view-protocol-refused");
        }
        Ok(())
    }
    fn line(&self, end: Instant) -> R<Vec<u8>> {
        let mut line = Vec::with_capacity(26);
        while line.len() < 26 {
            let mut byte = [0; 1];
            read_exact_at(&self.read_from, &mut byte, end)?;
            line.push(byte[0]);
            if byte[0] == b'\n' {
                return Ok(line);
            }
        }
        Err("view-protocol-refused")
    }
    fn wait_exit(&mut self, end: Instant) -> R<bool> {
        loop {
            if let Some(status) = self
                .child
                .try_wait()
                .map_err(|_| "view-child-unavailable")?
            {
                return Ok(status.success());
            }
            if Instant::now() >= end {
                return Err("view-timeout");
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}
impl Drop for ChildView {
    fn drop(&mut self) {
        self.write_to.take(); // revokes control, owner joins on ordinary EOF
        if self.wait_exit(Instant::now() + REAP_GRACE).is_err()
            && matches!(self.child.try_wait(), Ok(None))
        {
            let _ = self.child.kill(); // exclusively this owned child, no PID lookup
            let _ = self.child.wait();
        }
    }
}

pub fn present(
    id: &str,
    verified: Presentation,
    downstream: &Output,
    end: Instant,
) -> R<Presentation> {
    let upstream = io::stdin();
    if !anonymous_pipe(&upstream, OFlags::RDONLY) {
        return Err("view-private-pipe-required");
    }
    // Linux self-exec names the exact running build even if its pathname is
    // renamed. This uses no profile path, launcher-supplied executable, or PID.
    let mut raw = Command::new("/proc/self/exe")
        .args(["_owner", "start-presentation", id])
        .env_clear()
        .env("COMGU_DEV_HEADLESS_FIXTURE", "1")
        .env(OPT_IN, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "view-child-unavailable")?;
    let (Some(write), Some(read)) = (raw.stdin.take(), raw.stdout.take()) else {
        let _ = raw.kill();
        let _ = raw.wait();
        return Err("view-child-unavailable");
    };
    let mut child = ChildView {
        child: raw,
        write_to: Some(write),
        read_from: read,
    };
    let handle = child.write_to.as_ref().ok_or("view-pipe-unavailable")?;
    if !anonymous_pipe(handle, OFlags::WRONLY) || !anonymous_pipe(&child.read_from, OFlags::RDONLY)
    {
        return Err("view-private-pipe-required");
    }
    let flags = fs::fcntl_getfl(handle).map_err(|_| "view-pipe-unavailable")?;
    fs::fcntl_setfl(handle, flags | OFlags::NONBLOCK).map_err(|_| "view-pipe-unavailable")?;
    match child.line(end)?.as_slice() {
        OWNER_READY => (),
        b"busy\n" => return Err("view-owner-busy"),
        _ => return Err("view-owner-not-ready"),
    }
    downstream.publish(b"ready:owner-view\n", end)?;
    let mut phase = [0; 5];
    read_exact_at(&upstream, &mut phase, end)?;
    if phase.as_slice() != SWITCH {
        return Err("view-protocol-refused");
    }
    child.write(b"probe\n")?;
    child.expect(PAIR_VERIFIED, end)?;
    child.write(&verified.frame())?;
    child.expect(&verified.frame(), end)?;
    child.write(b"stop\n")?;
    child.write_to.take();
    child.expect(STOPPED, end)?;
    if !child.wait_exit(end)? {
        return Err("view-owner-settlement-unconfirmed");
    }
    Ok(verified)
}
