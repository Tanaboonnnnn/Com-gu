//! One admitted owned Home launch. No external arguments, paths or managed job.
//! A separately reviewed native Open Home decision and the actual status
//! handler must drive this after their same installed Core lease is live.

use super::{
    InstalledActivationPlacement,
    home_intent::OpenHome,
    status_pipe::InheritedStatusInputs,
};
use crate::{
    FirstRunRefusal::{self, Unavailable, Unsafe},
    windows::fresh_setup::{local_parts, query_local_volume},
};
use std::{
    fs::File,
    mem::{size_of, size_of_val},
    os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_INSUFFICIENT_BUFFER, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    },
    System::{
        SystemInformation::GetSystemWindowsDirectoryW,
        Threading::{
            CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
            InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST, ResumeThread, STARTUPINFOEXW, STARTUPINFOW,
            TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

const ATTR_LIMIT: usize = 64 * 1024;
const ENV_PATH_LIMIT: usize = 4096;
const CLEANUP_OBSERVE_MS: u32 = 2_000;

pub(super) enum HomeLaunchError {
    NotCreated(FirstRunRefusal),
    ChildClosed(FirstRunRefusal),
    // The actual owned handle remains available to the coordinator. This is
    // not success, an absent process, or permission to try a second launch.
    CleanupPending(CleanupPendingHome),
}

pub(super) struct LiveHomeChild {
    process: OwnedHandle,
    _home_image: File,
}

impl LiveHomeChild {
    pub(super) fn process_handle(&self) -> HANDLE {
        self.process.as_raw_handle()
    }

    pub(super) fn observed_live(&self) -> bool {
        // SAFETY: query the retained child kernel object; no new process open.
        unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }
}

pub(super) struct CleanupPendingHome {
    child: PendingHome,
}

impl CleanupPendingHome {
    pub(super) fn wait_for_cleanup(self) -> Result<(), Self> {
        if self.child.observe(CLEANUP_OBSERVE_MS) {
            Ok(())
        } else {
            Err(self)
        }
    }
}

struct PendingHome {
    process: Option<OwnedHandle>,
    thread: Option<OwnedHandle>,
    termination_attempted: bool,
}

impl PendingHome {
    fn observe(&self, milliseconds: u32) -> bool {
        self.process.as_ref().is_some_and(|process| {
            // SAFETY: wait only on the same retained child process handle.
            unsafe { WaitForSingleObject(process.as_raw_handle(), milliseconds) == WAIT_OBJECT_0 }
        })
    }

    fn request_termination(&mut self) {
        if self.termination_attempted || self.observe(0) {
            return;
        }
        if let Some(process) = &self.process {
            // SAFETY: stock CreateProcess supplied this exact new child; no
            // ambient/PID-based access or termination of other processes.
            self.termination_attempted = true;
            let _ = unsafe { TerminateProcess(process.as_raw_handle(), 1) };
        }
    }

    fn refuse(mut self, why: FirstRunRefusal) -> HomeLaunchError {
        self.request_termination();
        if self.observe(CLEANUP_OBSERVE_MS) {
            HomeLaunchError::ChildClosed(why)
        } else {
            HomeLaunchError::CleanupPending(CleanupPendingHome { child: self })
        }
    }
}

impl Drop for PendingHome {
    fn drop(&mut self) {
        // Only a last-resort safety request for an uncommitted child on a
        // failed/panic exit. Coordinator must observe the real terminal state
        // before it can report cleanup; Drop does not assert one.
        self.request_termination();
    }
}

pub(super) fn create_verified_home(
    reservation: &InstalledActivationPlacement,
    _choice: OpenHome,
    inputs: InheritedStatusInputs,
) -> Result<LiveHomeChild, HomeLaunchError> {
    use HomeLaunchError::NotCreated;

    let installed = reservation.hold_home_sibling().map_err(NotCreated)?;
    let application = installed.checked_application_name().map_err(NotCreated)?;
    let mut cwd = application[..application.len() - 1].to_vec();
    let separator = cwd
        .iter()
        .rposition(|unit| *unit == u16::from(b'\\'))
        .ok_or(NotCreated(Unsafe))?;
    cwd.truncate(separator);
    cwd.push(0);

    let mut handles = inputs.handle_list();
    let mut command = fixed_child_command(handles).map_err(NotCreated)?;
    let env = scoped_child_environment(reservation).map_err(NotCreated)?;
    let mut attrs = HandleAttributes::new(&mut handles).map_err(NotCreated)?;
    let info = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            ..STARTUPINFOW::default()
        },
        lpAttributeList: attrs.as_mut_ptr(),
    };
    let mut created = PROCESS_INFORMATION::default();

    installed.checked_application_name().map_err(NotCreated)?;
    reservation.require_open().map_err(NotCreated)?;
    // SAFETY: application and cwd are the exact retained fixed sibling and
    // its directory. Command is mutable, bounded and NUL-terminated. Handle
    // list owns only the admitted two inherited roles and lives through call.
    // The explicit Unicode child environment is a bounded OS-role value block.
    // The StartupInfo pointer is derived from the full extended object.
    // The returned process starts suspended; no status is sent at this stage.
    let accepted = unsafe {
        CreateProcessW(
            application.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
            env.as_ptr().cast(),
            cwd.as_ptr(),
            (&raw const info).cast::<STARTUPINFOW>(),
            &mut created,
        )
    };
    drop(attrs);
    drop(inputs);
    if accepted == 0 {
        return Err(NotCreated(Unavailable));
    }

    // SAFETY: after the successful call, each valid returned handle is owned
    // by this scope, and was not made inheritable.
    let mut child = PendingHome {
        process: unsafe { take_returned(created.hProcess) },
        thread: unsafe { take_returned(created.hThread) },
        termination_attempted: false,
    };

    let (Some(process), Some(thread)) = (&child.process, &child.thread) else {
        return Err(child.refuse(Unavailable));
    };
    if let Err(reason) = installed.check_returned_home(process.as_handle(), created.dwProcessId) {
        return Err(child.refuse(reason));
    }
    if let Err(reason) = reservation.require_open() {
        return Err(child.refuse(reason));
    }

    // SAFETY: this is the actual new suspended primary thread, after the
    // process/placement checks and last cheap Close check. This call may
    // already have taken effect before later close is observed.
    if unsafe { ResumeThread(thread.as_raw_handle()) } != 1 {
        return Err(child.refuse(Unavailable));
    }
    let Some(process) = child.process.take() else {
        return Err(child.refuse(Unavailable));
    };
    Ok(LiveHomeChild {
        process,
        _home_image: installed.into_held_image(),
    })
}

fn scoped_child_environment(
    reservation: &InstalledActivationPlacement,
) -> Result<Vec<u16>, FirstRunRefusal> {
    let approval = &reservation.approval;
    approval.revalidate()?;
    let local = approval.local.as_ref();
    let profile = approval.owner.user_profile_path().map_err(|_| Unsafe)?;
    let mut windows = [0_u16; ENV_PATH_LIMIT];
    let capacity = windows.len() as u32;
    // SAFETY: the OS writes only this bounded caller-owned buffer.
    let written = unsafe { GetSystemWindowsDirectoryW(windows.as_mut_ptr(), capacity) };
    let size = written as usize;
    if size == 0 || windows.get(size) != Some(&0) {
        return Err(Unavailable);
    }
    let windows = &windows[..size];

    // These paths are OS-produced role values, not an inherited environment,
    // overridable command argument or permission to touch the paths. Refuse
    // an unqualified drive before including it in this narrow block.
    for entry in [local, profile.as_ref(), windows] {
        let (drive, _) = local_parts(entry)?;
        query_local_volume(drive)?;
    }
    let entries = [
        ("LOCALAPPDATA=", local),
        ("SystemRoot=", windows),
        ("USERPROFILE=", profile.as_ref()),
        ("windir=", windows),
    ];
    let cap = entries
        .iter()
        .map(|(key, value)| key.len() + value.len() + 1)
        .sum::<usize>()
        + 1;
    // Sorted unique ASCII keys, nonempty qualified UTF-16 values, no current
    // process VAR/PATH/WEBVIEW2 copy, and the Win32 Unicode double NUL.
    let mut block = Vec::with_capacity(cap);
    for (key, value) in entries {
        block.extend(key.encode_utf16());
        block.extend_from_slice(value);
        block.push(0);
    }
    block.push(0);
    approval.revalidate()?;
    Ok(block)
}

fn fixed_child_command(handles: [HANDLE; 2]) -> Result<Vec<u16>, FirstRunRefusal> {
    if handles[0].is_null()
        || handles[1].is_null()
        || handles[0] == INVALID_HANDLE_VALUE
        || handles[1] == INVALID_HANDLE_VALUE
        || handles[0] == handles[1]
    {
        return Err(Unsafe);
    }
    // lpApplicationName selects the image; only the exact admitted handle
    // hints remain on the command line. No secret/pipe name/path is passed.
    let command = format!(
        "ComGu5Desktop.exe --comgu-private-home-v1 {:016x} {:016x}",
        handles[0].addr(),
        handles[1].addr(),
    );
    let mut wide = command.encode_utf16().collect::<Vec<_>>();
    wide.push(0);
    Ok(wide)
}

unsafe fn take_returned(raw: HANDLE) -> Option<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: caller owns this valid new OS process or thread handle from
    // the same successful CreateProcessW call, and transfers it exactly once.
    Some(unsafe { OwnedHandle::from_raw_handle(raw) })
}

struct HandleAttributes<'handles> {
    storage: Vec<usize>,
    _handles: &'handles mut [HANDLE; 2],
}

impl<'handles> HandleAttributes<'handles> {
    fn new(handles: &'handles mut [HANDLE; 2]) -> Result<Self, FirstRunRefusal> {
        let mut bytes = 0;
        // SAFETY: documented sizing call with local out slot and null entry.
        let sized = unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes) };
        if sized != 0
            || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER
            || bytes == 0
            || bytes > ATTR_LIMIT
        {
            return Err(Unavailable);
        }
        let mut storage = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
        // SAFETY: aligned private stable buffer with at least requested bytes.
        let initialized = unsafe {
            InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), 1, 0, &mut bytes)
        };
        if initialized == 0 {
            return Err(Unavailable);
        }
        let mut result = Self {
            storage,
            _handles: handles,
        };
        // SAFETY: handle array stays borrowed and unmodified through deletion.
        // There are exactly two real inheritable handles (no pseudo-handle).
        let update = unsafe {
            UpdateProcThreadAttribute(
                result.as_mut_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                result._handles.as_mut_ptr().cast(),
                size_of_val(result._handles),
                null_mut(),
                null_mut(),
            )
        };
        if update == 0 {
            return Err(Unavailable);
        }
        Ok(result)
    }

    fn as_mut_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.storage.as_mut_ptr().cast()
    }
}

impl Drop for HandleAttributes<'_> {
    fn drop(&mut self) {
        // SAFETY: exact successfully initialized list, then owned backing is
        // released; the borrowed handle array is still in scope.
        unsafe { DeleteProcThreadAttributeList(self.as_mut_ptr()) };
    }
}
