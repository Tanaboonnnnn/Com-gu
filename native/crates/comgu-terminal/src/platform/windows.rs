#![allow(unsafe_code)]

use crate::command::TerminalSize;
use crate::platform::{SpawnRequest, confinement_error};
use crate::session::{ExitStatus, TerminalError};
use comgu_confinement::PreparedConfinement;
use std::ffi::{OsStr, OsString, c_void};
use std::fs::File;
use std::io::{Read, Write};
use std::mem::{forget, size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, CreateProcessW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

struct OwnedHandle(HANDLE);

// Win32 kernel handles are thread-safe to use and close; every handle here is
// owned by exactly one wrapper and guarded by the session's synchronization.
unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    fn new(handle: HANDLE) -> Option<Self> {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            None
        } else {
            Some(Self(handle))
        }
    }

    fn raw(&self) -> HANDLE {
        self.0
    }

    fn into_raw(self) -> HANDLE {
        let handle = self.0;
        forget(self);
        handle
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

struct HpcGuard(HPCON);

impl HpcGuard {
    fn disarm(self) -> HPCON {
        let value = self.0;
        forget(self);
        value
    }
}

impl Drop for HpcGuard {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe {
                ClosePseudoConsole(self.0);
            }
        }
    }
}

pub(crate) struct PlatformSession {
    process: OwnedHandle,
    job: Mutex<Option<OwnedHandle>>,
    confinement: Mutex<Option<PreparedConfinement>>,
    pseudo_console: Mutex<Option<HPCON>>,
    input: Mutex<Option<File>>,
}

impl PlatformSession {
    pub(crate) fn spawn(
        request: SpawnRequest,
    ) -> Result<(Self, Box<dyn Read + Send>), TerminalError> {
        let prepared = match (&request.confinement, &request.confinement_scope) {
            (Some(policy), Some(scope)) => Some(
                PreparedConfinement::prepare_scoped(policy, scope).map_err(confinement_error)?,
            ),
            (Some(policy), None) => {
                Some(PreparedConfinement::prepare(policy).map_err(confinement_error)?)
            }
            (None, _) => None,
        };
        let (in_read, in_write) = create_pipe()?;
        let (out_read, out_write) = create_pipe()?;
        let mut hpc: HPCON = 0;
        let hr = unsafe {
            CreatePseudoConsole(
                coord(request.size),
                in_read.raw(),
                out_write.raw(),
                0,
                &mut hpc,
            )
        };
        drop(in_read);
        drop(out_write);
        if hr < 0 || hpc == 0 {
            return Err(TerminalError::Unsupported);
        }
        let hpc_guard = HpcGuard(hpc);

        let job = if prepared.is_none() {
            let job = OwnedHandle::new(unsafe { CreateJobObjectW(null(), null()) })
                .ok_or(TerminalError::Unavailable)?;
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = unsafe {
                SetInformationJobObject(
                    job.raw(),
                    JobObjectExtendedLimitInformation,
                    &limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION as *const c_void,
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if set == 0 {
                return Err(TerminalError::Unavailable);
            }
            Some(job)
        } else {
            None
        };

        let mut attr_size = 0usize;
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut attr_size);
        }
        if attr_size == 0 {
            return Err(TerminalError::Unavailable);
        }
        let mut attr_storage = vec![0usize; attr_size.div_ceil(size_of::<usize>())];
        let attr_list = attr_storage.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        let mut initialized_size = attr_size;
        if unsafe { InitializeProcThreadAttributeList(attr_list, 1, 0, &mut initialized_size) } == 0
        {
            return Err(TerminalError::Unavailable);
        }
        let attr_ok = unsafe {
            UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                hpc as *const c_void,
                size_of::<HPCON>(),
                null_mut(),
                null_mut(),
            )
        };
        if attr_ok == 0 {
            unsafe {
                DeleteProcThreadAttributeList(attr_list);
            }
            return Err(TerminalError::Unavailable);
        }

        let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // Without STARTF_USESTDHANDLES, CreateProcessW duplicates the parent's
        // redirected standard handles into the child even with bInheritHandles
        // FALSE, and the child writes to the parent's stdout instead of the
        // pseudo console. Null standard handles let ConPTY attach the child.
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.lpAttributeList = attr_list;
        let app_name = wide_nul(request.program.as_os_str());
        let mut command_line = build_command_line(&request.program, &request.args);
        let cwd = wide_nul(request.cwd.as_os_str());
        let env_block = build_env_block(&request.env);
        let mut process_info: PROCESS_INFORMATION = unsafe { zeroed() };
        let created = match &prepared {
            Some(prepared) => unsafe {
                CreateProcessAsUserW(
                    prepared.token_handle(),
                    app_name.as_ptr(),
                    command_line.as_mut_ptr(),
                    null(),
                    null(),
                    0,
                    CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                    env_block.as_ptr() as *const c_void,
                    cwd.as_ptr(),
                    &startup.StartupInfo,
                    &mut process_info,
                )
            },
            None => unsafe {
                CreateProcessW(
                    app_name.as_ptr(),
                    command_line.as_mut_ptr(),
                    null(),
                    null(),
                    0,
                    CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                    env_block.as_ptr() as *const c_void,
                    cwd.as_ptr(),
                    &startup.StartupInfo,
                    &mut process_info,
                )
            },
        };
        unsafe {
            DeleteProcThreadAttributeList(attr_list);
        }
        if created == 0 {
            return Err(TerminalError::SpawnFailed);
        }
        let process = OwnedHandle(process_info.hProcess);
        let thread = OwnedHandle(process_info.hThread);
        let assigned = match (&prepared, &job) {
            (Some(prepared), _) => unsafe { prepared.assign_process(process.raw()).is_ok() },
            (None, Some(job)) => unsafe { AssignProcessToJobObject(job.raw(), process.raw()) != 0 },
            (None, None) => false,
        };
        if !assigned {
            unsafe {
                TerminateProcess(process.raw(), 1);
            }
            return Err(TerminalError::SpawnFailed);
        }
        if unsafe { ResumeThread(thread.raw()) } == u32::MAX {
            match (&prepared, &job) {
                (Some(prepared), _) => {
                    prepared.terminate_tree();
                }
                (None, Some(job)) => unsafe {
                    TerminateJobObject(job.raw(), 1);
                },
                (None, None) => {}
            }
            return Err(TerminalError::SpawnFailed);
        }
        drop(thread);

        let reader = unsafe { File::from_raw_handle(out_read.into_raw() as RawHandle) };
        let writer = unsafe { File::from_raw_handle(in_write.into_raw() as RawHandle) };
        let hpc = hpc_guard.disarm();
        Ok((
            Self {
                process,
                job: Mutex::new(job),
                confinement: Mutex::new(prepared),
                pseudo_console: Mutex::new(Some(hpc)),
                input: Mutex::new(Some(writer)),
            },
            Box::new(reader),
        ))
    }

    pub(crate) fn write_input(&self, data: &[u8]) -> Result<usize, TerminalError> {
        let mut guard = self.input.lock().unwrap_or_else(|error| error.into_inner());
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
            .input
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
    }

    pub(crate) fn resize(&self, size: TerminalSize) -> Result<(), TerminalError> {
        let guard = self
            .pseudo_console
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let Some(hpc) = *guard else {
            return Err(TerminalError::Unavailable);
        };
        let hr = unsafe { ResizePseudoConsole(hpc, coord(size)) };
        if hr < 0 {
            Err(TerminalError::Unavailable)
        } else {
            Ok(())
        }
    }

    pub(crate) fn terminate_tree(&self) -> bool {
        let confinement = self
            .confinement
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(prepared) = confinement.as_ref() {
            return prepared.terminate_tree();
        }
        drop(confinement);
        let guard = self.job.lock().unwrap_or_else(|error| error.into_inner());
        let Some(job) = guard.as_ref() else {
            return false;
        };
        unsafe { TerminateJobObject(job.raw(), 1) != 0 }
    }

    pub(crate) fn wait_for_exit(&self) -> ExitStatus {
        let wait = unsafe { WaitForSingleObject(self.process.raw(), INFINITE) };
        let mut code: u32 = 0;
        let status = if wait == WAIT_OBJECT_0
            && unsafe { GetExitCodeProcess(self.process.raw(), &mut code) } != 0
        {
            ExitStatus::Exited(code as i32)
        } else {
            ExitStatus::Unknown
        };
        self.close_pseudo_console();
        status
    }

    pub(crate) fn reap(&self) {}

    pub(crate) fn stop_reader(&self) {
        self.close_pseudo_console();
    }

    pub(crate) fn close(&self) {
        self.close_input();
        let confinement = self
            .confinement
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        drop(confinement);
        let job = self
            .job
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        drop(job);
        self.close_pseudo_console();
    }

    fn close_pseudo_console(&self) {
        let hpc = self
            .pseudo_console
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(hpc) = hpc {
            unsafe {
                ClosePseudoConsole(hpc);
            }
        }
    }
}

fn create_pipe() -> Result<(OwnedHandle, OwnedHandle), TerminalError> {
    let mut read: HANDLE = null_mut();
    let mut write: HANDLE = null_mut();
    let ok = unsafe { CreatePipe(&mut read, &mut write, null(), 0) };
    if ok == 0 {
        return Err(TerminalError::Unavailable);
    }
    match (OwnedHandle::new(read), OwnedHandle::new(write)) {
        (Some(read), Some(write)) => Ok((read, write)),
        _ => Err(TerminalError::Unavailable),
    }
}

fn coord(size: TerminalSize) -> COORD {
    COORD {
        X: size.cols as i16,
        Y: size.rows as i16,
    }
}

fn wide_nul(value: &OsStr) -> Vec<u16> {
    let mut wide: Vec<u16> = value.encode_wide().collect();
    wide.push(0);
    wide
}

fn build_command_line(program: &std::path::Path, args: &[OsString]) -> Vec<u16> {
    let mut line = quote_arg(program.as_os_str());
    for arg in args {
        line.push(b' ' as u16);
        line.extend(quote_arg(arg));
    }
    line.push(0);
    line
}

fn quote_arg(arg: &OsStr) -> Vec<u16> {
    let wide: Vec<u16> = arg.encode_wide().collect();
    let needs_quotes = wide.is_empty()
        || wide
            .iter()
            .any(|unit| *unit == b' ' as u16 || *unit == b'\t' as u16 || *unit == b'"' as u16);
    if !needs_quotes {
        return wide;
    }
    let mut out = Vec::with_capacity(wide.len() + 2);
    out.push(b'"' as u16);
    let mut backslashes = 0usize;
    for unit in wide {
        if unit == b'\\' as u16 {
            backslashes += 1;
        } else if unit == b'"' as u16 {
            for _ in 0..backslashes * 2 + 1 {
                out.push(b'\\' as u16);
            }
            out.push(unit);
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push(b'\\' as u16);
            }
            backslashes = 0;
            out.push(unit);
        }
    }
    for _ in 0..backslashes * 2 {
        out.push(b'\\' as u16);
    }
    out.push(b'"' as u16);
    out
}

fn build_env_block(env: &[(OsString, OsString)]) -> Vec<u16> {
    let mut entries: Vec<&(OsString, OsString)> = env.iter().collect();
    entries.sort_by(|left, right| {
        left.0
            .to_string_lossy()
            .to_ascii_uppercase()
            .cmp(&right.0.to_string_lossy().to_ascii_uppercase())
    });
    let mut block = Vec::new();
    for (key, value) in entries {
        block.extend(key.encode_wide());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}
