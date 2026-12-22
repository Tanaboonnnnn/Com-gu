//! Private one-way status carrier; no listener loop, profile or command reader.
//! The Core's live parent/child launch handler must retain this through full
//! transport completion. This module implements only the producer.

use super::{InstalledActivationPlacement, home_child::LiveHomeChild};
use crate::{
    FirstRunRefusal::{self, Unavailable, Unsafe},
    policy::{ExactDacl, Role},
    windows::{foreground_evidence::Subject, prepare_descriptor},
};
use std::{
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{addr_of_mut, null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_IO_PENDING, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    },
    Security::{
        Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
        SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_WRITE_DATA,
        OPEN_EXISTING, PIPE_ACCESS_INBOUND, SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT, SYNCHRONIZE,
        WriteFile,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Pipes::{
            CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId,
            PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT,
        },
        Threading::{
            CreateEventW, GetCurrentProcess, GetCurrentProcessId,
            PROCESS_QUERY_LIMITED_INFORMATION, WaitForMultipleObjects,
        },
    },
};

pub(super) const OFFER_LIMIT: u32 = 256;
const OFFER_WAIT_MS: u32 = 2_000;
const OBSERVED: &[u8] = b"{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\"}}\n";

// Holds the only writer after its one possible complete frame. Keeping it
// open lets the Home verify actual live process identities before and after
// its one message read. This is never a liveness/health ticker.
pub(super) struct PublishedStatusPipe {
    _writer: OwnedHandle,
}

pub(super) fn send_observed_health_once(
    writer: OwnedHandle,
    parent: &InstalledActivationPlacement,
    child: &LiveHomeChild,
) -> Result<PublishedStatusPipe, FirstRunRefusal> {
    parent.require_open()?;
    if !child.observed_live() {
        return Err(Unavailable);
    }
    // SAFETY: new unnamed non-inheritable manual-reset event, initially clear.
    let signal = take_kernel_handle(unsafe { CreateEventW(null(), 1, 0, null()) })?;
    let mut overlapped = OVERLAPPED {
        hEvent: signal.as_raw_handle(),
        ..OVERLAPPED::default()
    };
    let request = addr_of_mut!(overlapped);

    parent.require_open()?;
    // SAFETY: both connection and event are owned here. This fixed input is
    // static. The request storage and handle stay through terminal result.
    let accept = unsafe {
        WriteFile(
            writer.as_raw_handle(),
            OBSERVED.as_ptr(),
            OBSERVED.len() as u32,
            null_mut(),
            request,
        )
    };
    if accept == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
        return Err(Unavailable);
    }

    let mut within_wait = true;
    if accept == 0 {
        let targets = [signal.as_raw_handle(), child.process_handle()];
        // SAFETY: these are the live event and exact returned Home process.
        let reason = unsafe {
            WaitForMultipleObjects(targets.len() as u32, targets.as_ptr(), 0, OFFER_WAIT_MS)
        };
        within_wait = reason == WAIT_OBJECT_0;
        if !within_wait {
            // SAFETY: cancellation requests this one exact pending operation.
            // A request is not a drain or proof of zero bytes observed.
            let _ = unsafe { CancelIoEx(writer.as_raw_handle(), request) };
        }
    }
    let mut size = 0;
    // SAFETY: a terminal read of this accepted same HANDLE/request pair.
    // With bWait=TRUE the OVERLAPPED structure stays in scope until complete,
    // including after CancelIoEx. This is not a hard kernel response bound.
    let completed = unsafe { GetOverlappedResult(writer.as_raw_handle(), request, &mut size, 1) };
    if !within_wait || completed == 0 || size as usize != OBSERVED.len() || !child.observed_live() {
        return Err(Unavailable);
    }
    parent.require_open()?;
    Ok(PublishedStatusPipe { _writer: writer })
}

// These are passed in a fixed order and never turned into independent access
// to the profile or Windows token. Both are inheritable only on the dedicated
// worker with no other concurrent process creation.
pub(super) struct InheritedStatusInputs {
    read: OwnedHandle,
    live_core: OwnedHandle,
}

impl InheritedStatusInputs {
    pub(super) fn handle_list(&self) -> [HANDLE; 2] {
        [self.read.as_raw_handle(), self.live_core.as_raw_handle()]
    }
}

pub(super) struct ConnectedStatusPipe {
    read: OwnedHandle,
    write: OwnedHandle,
}

impl ConnectedStatusPipe {
    pub(super) fn connect_local_self(owner: &Subject) -> Result<Self, FirstRunRefusal> {
        let account = owner.copy_account().map_err(|_| Unsafe)?;
        let bytes = account.checked_bytes()?;
        let dacl = ExactDacl::for_object(&account, Role::Lock)?;
        let mut descriptor = SECURITY_DESCRIPTOR::default();
        prepare_descriptor(&mut descriptor, bytes, &dacl)?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: (&mut descriptor as *mut SECURITY_DESCRIPTOR).cast(),
            bInheritHandle: 0,
        };
        let name = private_pipe_name()?;
        // SAFETY: local fixed prefix, bounded NUL-terminated name, protected
        // fixed account/SYSTEM ACL; both inputs live through synchronous create.
        let server = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                0,
                OFFER_LIMIT,
                100,
                &sa,
            )
        };
        let read = take_kernel_handle(server)?;

        // CreateFileW connects the only client immediately; there is no
        // ConnectNamedPipe wait, reconnect, probing or returned pipe name.
        // Anonymous SQOS denies server-side impersonation of the Core writer.
        // SAFETY: the name is the same still-held newly created local instance.
        let client = unsafe {
            CreateFileW(
                name.as_ptr(),
                FILE_WRITE_DATA | SYNCHRONIZE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS,
                null_mut(),
            )
        };
        let write = take_kernel_handle(client)?;
        let result = Self { read, write };
        result.verify_self_connected()?;
        Ok(result)
    }

    // Consume the sole original receive end. The parent closes its extra
    // child copies after creation; the writer stays on the Core side only.
    pub(super) fn into_launch_parts(
        self,
    ) -> Result<(InheritedStatusInputs, OwnedHandle), FirstRunRefusal> {
        self.verify_self_connected()?;
        let read = duplicate_inheritable(self.read.as_raw_handle(), 0, DUPLICATE_SAME_ACCESS)?;
        // SAFETY: the source pseudo-handle denotes this very process;
        // DuplicateHandle returns a real, narrowed handle, never the pseudo.
        let core = unsafe { GetCurrentProcess() };
        let limited = PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE;
        let live_core = duplicate_inheritable(core, limited, 0)?;
        Ok((InheritedStatusInputs { read, live_core }, self.write))
    }

    fn verify_self_connected(&self) -> Result<(), FirstRunRefusal> {
        let endpoint = self.read.as_raw_handle();
        let mut server = 0;
        let mut client = 0;
        // SAFETY: this is the same live CreateNamedPipeW server handle, and
        // both PID outputs are writable. It is not a proof about all writes.
        let agreed = unsafe {
            GetNamedPipeServerProcessId(endpoint, &mut server) != 0
                && GetNamedPipeClientProcessId(endpoint, &mut client) != 0
        };
        // SAFETY: this getter only returns the current process identifier.
        let current = unsafe { GetCurrentProcessId() };
        if !agreed || current == 0 || server != current || client != current {
            return Err(Unsafe);
        }
        Ok(())
    }
}

fn duplicate_inheritable(
    source: HANDLE,
    access: u32,
    options: u32,
) -> Result<OwnedHandle, FirstRunRefusal> {
    let mut output = null_mut();
    // SAFETY: source is a retained local handle or the current pseudo-handle;
    // source/target process are this exact process. The output is owned.
    let ok = unsafe {
        let this = GetCurrentProcess();
        DuplicateHandle(this, source, this, &mut output, access, 1, options)
    };
    if ok == 0 {
        return Err(Unavailable);
    }
    take_kernel_handle(output)
}

fn take_kernel_handle(raw: HANDLE) -> Result<OwnedHandle, FirstRunRefusal> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(Unavailable);
    }
    // SAFETY: every caller passes only an owned kernel HANDLE returned by a
    // successful new CreateNamedPipeW/CreateFileW/DuplicateHandle operation.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn private_pipe_name() -> Result<Vec<u16>, FirstRunRefusal> {
    const PREFIX: &str = r"\\.\pipe\ComGu5.Home.Status.";
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut suffix = [0u8; 16];
    // SAFETY: system-owned RNG; the only output is this fixed local array.
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            suffix.as_mut_ptr(),
            suffix.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(Unavailable);
    }
    // Name entropy minimizes accidental collisions; authority comes from the
    // first instance, explicit ACL and kernel connection/launch checks.
    let mut name = Vec::with_capacity(PREFIX.len() + suffix.len() * 2 + 1);
    name.extend(PREFIX.encode_utf16());
    for byte in suffix {
        name.push(u16::from(HEX[(byte >> 4) as usize]));
        name.push(u16::from(HEX[(byte & 15) as usize]));
    }
    name.push(0);
    Ok(name)
}
