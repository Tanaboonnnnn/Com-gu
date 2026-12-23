//! One closed status observation on the native pre-WebView worker.
use std::{
    ffi::{OsStr, OsString},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
    },
    ptr::null_mut,
    sync::mpsc::sync_channel,
    thread,
    time::{Duration, Instant},
};

use comgu_windows_owner_fs::qualify_local_home_core_peer;
use windows_sys::Win32::{
    Foundation::{
        ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, GetHandleInformation, GetLastError, HANDLE,
        HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType, ReadFile},
    System::{
        Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Pipes::{
            GetNamedPipeClientProcessId, GetNamedPipeHandleStateW, GetNamedPipeInfo,
            GetNamedPipeServerProcessId, PIPE_NOWAIT, PIPE_READMODE_MESSAGE,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_SERVER_END, PIPE_TYPE_MESSAGE,
        },
        Threading::{
            CreateEventW, GetCurrentProcessId, GetProcessId, INFINITE, WaitForMultipleObjects,
            WaitForSingleObject,
        },
    },
};

use crate::home_status_reply::{STATUS_REPLY_LIMIT, StatusReply, decode_status_reply};

const MARKER: &str = "--comgu-private-home-v1";
const READ_LIMIT: Duration = Duration::from_secs(2);
const START_LIMIT: Duration = Duration::from_millis(2500);

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum StatusDisplay {
    NotConnected,
    SnapshotHeldStorageNotOpened,
    Unavailable,
}

impl StatusDisplay {
    pub(super) const fn title(self) -> &'static str {
        match self {
            Self::NotConnected => "ComGu 5 | Core not connected",
            Self::SnapshotHeldStorageNotOpened => "ComGu 5 | Core observed; storage not opened",
            Self::Unavailable => "ComGu 5 | Core status unavailable",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Startup {
    Standalone,
    Pair { pipe: usize, core: usize },
}

pub(super) fn initial_status() -> Result<StatusDisplay, ()> {
    let Startup::Pair { pipe, core } = parse_launch(std::env::args_os())? else {
        return Ok(StatusDisplay::NotConnected);
    };
    let start = Instant::now();
    let (send, receive) = sync_channel(1);
    let _worker = thread::Builder::new()
        .name("comgu-home-status".into())
        .spawn(move || {
            // The observation is sent only after both original role handles
            // and the peer qualification have been released on this worker.
            let result = observe_pair(pipe as HANDLE, core as HANDLE, start);
            let _ = send.send(result);
        })
        .map_err(|_| ())?;
    // No WebView is constructed on timeout or uncertain drain. The worker
    // may still own outstanding kernel memory until the process exits.
    let remaining = START_LIMIT.saturating_sub(start.elapsed());
    let result = receive.recv_timeout(remaining).map_err(|_| ())?;
    if start.elapsed() > START_LIMIT {
        return Err(());
    }
    result
}

fn parse_launch(mut args: impl Iterator<Item = OsString>) -> Result<Startup, ()> {
    // Windows may qualify argv[0]. Only its presence is required here.
    let _ = args.next().ok_or(())?;
    let Some(marker) = args.next() else {
        return Ok(Startup::Standalone);
    };
    if marker != OsStr::new(MARKER) {
        return Ok(Startup::Standalone);
    }
    let pipe = handle_value(&args.next().ok_or(())?)?;
    let core = handle_value(&args.next().ok_or(())?)?;
    if pipe == core || args.next().is_some() {
        return Err(());
    }
    Ok(Startup::Pair { pipe, core })
}

fn handle_value(raw: &OsStr) -> Result<usize, ()> {
    let mut units = raw.encode_wide();
    let mut value = 0usize;
    for _ in 0..16 {
        let c = units.next().ok_or(())?;
        let nibble = match c {
            0x30..=0x39 => c - 0x30,
            0x61..=0x66 => c - 0x61 + 10,
            _ => return Err(()),
        };
        value = (value << 4) | usize::from(nibble);
    }
    if units.next().is_some() || value == 0 || value > isize::MAX as usize {
        return Err(());
    }
    Ok(value)
}

fn require_inherited_pair(pipe: HANDLE, core: HANDLE) -> Result<(), ()> {
    let mut pipe_flags = 0;
    let mut core_flags = 0;
    // SAFETY: no ownership or close here, only checked output storage and
    // kernel observations of candidate handle values in the current process.
    if unsafe { GetHandleInformation(pipe, &mut pipe_flags) } == 0
        || unsafe { GetHandleInformation(core, &mut core_flags) } == 0
        || pipe_flags != HANDLE_FLAG_INHERIT
        || core_flags != HANDLE_FLAG_INHERIT
    {
        return Err(());
    }
    for kind in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: each constant addresses only its current-process std slot.
        let std_handle = unsafe { GetStdHandle(kind) };
        if pipe == std_handle || core == std_handle {
            return Err(());
        }
    }
    Ok(())
}

fn require_pair_roles(pipe: HANDLE, core: HANDLE) -> Result<(), ()> {
    // SAFETY: these queries inspect candidate handles without acquiring them.
    let pid = unsafe { GetProcessId(core) };
    if pid == 0
        || pid == unsafe { GetCurrentProcessId() }
        || unsafe { WaitForSingleObject(core, 0) } != WAIT_TIMEOUT
        || unsafe { GetFileType(pipe) } != FILE_TYPE_PIPE
    {
        return Err(());
    }
    let mut flags = 0;
    let mut state = 0;
    let mut instances = 0;
    let mut server = 0;
    let mut client = 0;
    // SAFETY: all non-null outputs are bounded live scalars. The username
    // and all optional buffer-size/collection outputs are deliberately omitted.
    // The Core creates this pipe with PIPE_REJECT_REMOTE_CLIENTS, which
    // GetNamedPipeInfo reports alongside the server-end and message bits.
    if unsafe { GetNamedPipeInfo(pipe, &mut flags, null_mut(), null_mut(), &mut instances) } == 0
        || flags != (PIPE_SERVER_END | PIPE_TYPE_MESSAGE | PIPE_REJECT_REMOTE_CLIENTS)
        || instances != 1
        || unsafe {
            GetNamedPipeHandleStateW(
                pipe,
                &mut state,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                0,
            )
        } == 0
        || state & (PIPE_READMODE_MESSAGE | PIPE_NOWAIT) != PIPE_READMODE_MESSAGE
        || unsafe { GetNamedPipeServerProcessId(pipe, &mut server) } == 0
        || unsafe { GetNamedPipeClientProcessId(pipe, &mut client) } == 0
        || server != pid
        || client != pid
        || unsafe { WaitForSingleObject(core, 0) } != WAIT_TIMEOUT
    {
        return Err(());
    }
    Ok(())
}

fn observe_pair(pipe: HANDLE, core: HANDLE, start: Instant) -> Result<StatusDisplay, ()> {
    require_inherited_pair(pipe, core)?;
    require_pair_roles(pipe, core)?;
    let pipe_owner;
    let core_owner;
    let display = {
        // SAFETY: the two distinct process-local candidates have just passed
        // kernel type, live process and both pipe-role checks. This pre-WebView
        // worker is the only application code operating on those handles.
        let candidate = unsafe { BorrowedHandle::borrow_raw(core) };
        let peer = qualify_local_home_core_peer(candidate).map_err(|_| ())?;
        require_pair_roles(pipe, core)?;
        peer.revalidate().map_err(|_| ())?;
        // SAFETY: passed exact inherited roles and held installed-peer checks;
        // only their inherit bit changes, before any possible WebView spawn.
        if unsafe { SetHandleInformation(pipe, HANDLE_FLAG_INHERIT, 0) } == 0
            || unsafe { SetHandleInformation(core, HANDLE_FLAG_INHERIT, 0) } == 0
        {
            return Err(());
        }

        // SAFETY: this release-only launch path takes each original inherited
        // handle once. The verified borrower remains scoped inside those owners.
        pipe_owner = unsafe { OwnedHandle::from_raw_handle(pipe) };
        core_owner = unsafe { OwnedHandle::from_raw_handle(core) };
        let observation = read_one_message(
            pipe_owner.as_raw_handle(),
            core_owner.as_raw_handle(),
            start,
        );
        if observation == Some(StatusReply::LeaseHeldStorageNotOpened)
            && start.elapsed() <= READ_LIMIT
            && require_pair_roles(pipe_owner.as_raw_handle(), core_owner.as_raw_handle()).is_ok()
            && peer.revalidate().is_ok()
            && start.elapsed() <= READ_LIMIT
        {
            StatusDisplay::SnapshotHeldStorageNotOpened
        } else {
            StatusDisplay::Unavailable
        }
    };
    // The peer guard is gone before closing its borrowed process handle.
    drop(core_owner);
    drop(pipe_owner);
    Ok(display)
}

enum Completion {
    Message(u32),
    Pending,
    Refused,
}

fn completion(pipe: HANDLE, overlapped: *const OVERLAPPED) -> Completion {
    let mut size = 0;
    // SAFETY: caller owns the live file, event, and per-request storage until
    // actual terminal completion; this query never initiates another read.
    if unsafe { GetOverlappedResult(pipe, overlapped, &mut size, 0) } != 0 {
        Completion::Message(size)
    } else if unsafe { GetLastError() } == ERROR_IO_INCOMPLETE {
        Completion::Pending
    } else {
        // Includes ERROR_MORE_DATA: never continue or combine fragments.
        Completion::Refused
    }
}

fn read_one_message(pipe: HANDLE, core: HANDLE, start: Instant) -> Option<StatusReply> {
    if start.elapsed() >= READ_LIMIT {
        return None;
    }
    // SAFETY: an unnamed, initially unsignaled manual-reset event with no
    // inherited handle; this call creates the sole event for this one read.
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if event.is_null() {
        return None;
    }
    // SAFETY: CreateEventW returned a fresh owned event handle.
    let event = unsafe { OwnedHandle::from_raw_handle(event) };
    let mut bytes = [0u8; STATUS_REPLY_LIMIT];
    let mut overlapped = OVERLAPPED {
        hEvent: event.as_raw_handle(),
        ..OVERLAPPED::default()
    };
    let request = &raw mut overlapped;
    // SAFETY: this one operation borrows these fixed local addresses and the
    // live event. Every pending path drains or preserves them until process exit.
    let immediate = unsafe {
        ReadFile(pipe, bytes.as_mut_ptr(), STATUS_REPLY_LIMIT as u32, null_mut(), request)
    } != 0;
    let observed = if immediate {
        finish_completed_signal(pipe, event.as_raw_handle(), request)
    } else if unsafe { GetLastError() } == ERROR_IO_PENDING {
        let millis = READ_LIMIT
            .checked_sub(start.elapsed())
            .and_then(|left| u32::try_from(left.as_millis().max(1)).ok());
        let waited = millis.map(|millis| {
            let waits = [event.as_raw_handle(), core];
            // SAFETY: both wait handles are retained until cleanup. A process
            // signal or deadline is a refusal, never a Status observation.
            unsafe { WaitForMultipleObjects(waits.len() as u32, waits.as_ptr(), 0, millis) }
        });
        if waited == Some(WAIT_OBJECT_0) {
            finish_completed_signal(pipe, event.as_raw_handle(), request)
        } else {
            cancel_and_drain(pipe, event.as_raw_handle(), request);
            Completion::Refused
        }
    } else {
        Completion::Refused
    };

    let Completion::Message(len) = observed else {
        return None;
    };
    decode_status_reply(bytes.get(..len as usize)?).ok()
}

fn finish_completed_signal(pipe: HANDLE, event: HANDLE, request: *const OVERLAPPED) -> Completion {
    match completion(pipe, request) {
        Completion::Pending => {
            cancel_and_drain(pipe, event, request);
            Completion::Refused
        }
        terminal => terminal,
    }
}

fn cancel_and_drain(pipe: HANDLE, event: HANDLE, request: *const OVERLAPPED) {
    // SAFETY: pending I/O can still use the buffer, event, and OVERLAPPED.
    // Cancellation (including a completion race) never frees any of them.
    let _ = unsafe { CancelIoEx(pipe, request) };
    // The startup waiter is bounded separately. If a driver fails to deliver
    // terminal completion, keep all memory and handles alive until process exit.
    if unsafe { WaitForSingleObject(event, INFINITE) } != WAIT_OBJECT_0
        || matches!(completion(pipe, request), Completion::Pending)
    {
        loop {
            thread::park();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Startup, ()> {
        parse_launch(args.iter().copied().map(OsString::from))
    }

    #[test]
    fn standalone_and_only_exact_private_shape_project_candidates() {
        assert_eq!(parse(&["C:\\ComGu5Desktop.exe"]), Ok(Startup::Standalone));
        let candidate = Ok(Startup::Pair { pipe: 16, core: 32 });
        for argv0 in ["ComGu5Desktop.exe", "C:\\ComGu5Desktop.exe"] {
            assert_eq!(
                parse(&[argv0, MARKER, "0000000000000010", "0000000000000020"]),
                candidate,
            );
        }
    }

    #[test]
    fn marked_launch_refuses_aliases_bad_values_and_extra_arguments() {
        let ok = "000000000000000a";
        for value in ["000000000000000A", "a", "0000000000000000", "ffffffffffffffff", ok] {
            assert_eq!(parse(&["home", MARKER, ok, value]), Err(()));
        }
        assert_eq!(parse(&["home", MARKER, ok, "000000000000000b", "extra"]), Err(()));
    }
}
