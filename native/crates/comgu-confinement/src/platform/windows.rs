#![allow(unsafe_code)]

//! Windows backend: write-restricted token + Job Object.
//!
//! Enforced by the OS:
//!
//! - Privileges are stripped (`DISABLE_MAX_PRIVILEGE`).
//! - Writes require a SID from the restricting list (`WRITE_RESTRICTED`). The
//!   per-instance capability SID is granted an inheritable ACE on each write
//!   root while the confinement is alive; the restricting list also carries
//!   Everyone and the logon SID so child-created kernel objects and
//!   per-session objects remain accessible.
//! - The token default DACL grants the capability SID and the logon SID. A
//!   write-restricted token's default DACL must name a SID that is also in
//!   the restricting list; otherwise child-created kernel objects (image
//!   sections, events, pipes) fail the restricted access check and .NET /
//!   PowerShell startup exits with `STATUS_DLL_INIT_FAILED` (0xC0000142).
//!   Everyone in the restricting list lets the child open objects whose DACL
//!   grants Everyone (for example CLR shared objects); the logon SID keeps
//!   per-session objects accessible without adding the user SID, which would
//!   defeat write-root confinement. Tradeoff: an object outside the approved
//!   roots whose DACL grants Everyone write (for example a legacy
//!   `Everyone: Full Control` directory) is writable by the confined child.
//!   This is accepted because Windows read-root and network confinement are
//!   not enforced in this slice; the approved write roots are the enforced
//!   boundary, and removing Everyone from the restricting list breaks
//!   PowerShell/.NET startup (`0xC0000142` / `0x80070005`).
//! - Process count, job/process memory, UI restrictions and kill-on-close are
//!   enforced by the Job Object.
//!
//! Not enforced on Windows in this slice (documented, not silently assumed):
//!
//! - Read roots: reads follow the caller's own token, so a child can read any
//!   file the caller can read.
//! - Network denial: neither a restricted token nor a Job Object blocks
//!   network access.

use crate::platform::{ConfinementError, Enforcement, Platform};
use crate::policy::{ConfinementPolicy, ResourceLimits};
use std::collections::hash_map::RandomState;
use std::ffi::{OsStr, c_void};
use std::hash::{BuildHasher, Hasher};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, GENERIC_ALL, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW, NO_MULTIPLE_TRUSTEE, REVOKE_ACCESS,
    SE_FILE_OBJECT, SetEntriesInAclW, SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_USER,
    TRUSTEE_W,
};
use windows_sys::Win32::Security::{
    ACL, AllocateAndInitializeSid, CopySid, CreateRestrictedToken, DACL_SECURITY_INFORMATION,
    DISABLE_MAX_PRIVILEGE, FreeSid, GetLengthSid, GetTokenInformation, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_NULL_SID_AUTHORITY, SECURITY_WORLD_SID_AUTHORITY, SID_AND_ATTRIBUTES,
    SUB_CONTAINERS_AND_OBJECTS_INHERIT, SetTokenInformation, TOKEN_ADJUST_DEFAULT,
    TOKEN_ASSIGN_PRIMARY, TOKEN_DEFAULT_DACL, TOKEN_DUPLICATE, TOKEN_GROUPS, TOKEN_QUERY,
    TokenDefaultDacl, TokenGroups, WRITE_RESTRICTED,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_DELETE_CHILD, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOB_OBJECT_UILIMIT_DESKTOP,
    JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS,
    JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD,
    JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
    JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation, SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const WRITE_ROOT_ACCESS: u32 =
    FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE | DELETE | FILE_DELETE_CHILD;
const SE_GROUP_LOGON_ID: u32 = 0xC000_0000;

const UI_RESTRICTIONS: u32 = JOB_OBJECT_UILIMIT_HANDLES
    | JOB_OBJECT_UILIMIT_READCLIPBOARD
    | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
    | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
    | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
    | JOB_OBJECT_UILIMIT_GLOBALATOMS
    | JOB_OBJECT_UILIMIT_DESKTOP
    | JOB_OBJECT_UILIMIT_EXITWINDOWS;

static NEXT_SID: AtomicU64 = AtomicU64::new(1);
static ACL_LOCK: Mutex<()> = Mutex::new(());

struct OwnedHandle(HANDLE);

// Win32 kernel handles are thread-safe to use and close; each handle here is
// owned by exactly one wrapper.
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

struct OwnedSid(PSID);

unsafe impl Send for OwnedSid {}
unsafe impl Sync for OwnedSid {}

impl Drop for OwnedSid {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                FreeSid(self.0);
            }
        }
    }
}

struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                LocalFree(self.0 as HLOCAL);
            }
        }
    }
}

struct AclGrant {
    path: PathBuf,
}

pub struct PreparedConfinement {
    token: OwnedHandle,
    job: OwnedHandle,
    grants: Vec<AclGrant>,
    sid: OwnedSid,
    enforcement: Enforcement,
}

impl PreparedConfinement {
    pub fn prepare(policy: &ConfinementPolicy) -> Result<Self, ConfinementError> {
        policy
            .validate()
            .map_err(|_| ConfinementError::InvalidPolicy)?;
        let sid = capability_sid()?;
        let everyone = everyone_sid()?;
        let (token, logon_sid) = create_restricted_token(sid.0, everyone.0)?;
        set_default_dacl(token.raw(), sid.0, logon_sid.as_deref())?;
        let job = create_job(policy.limits())?;
        let mut grants: Vec<AclGrant> = Vec::new();
        {
            let _guard = ACL_LOCK.lock().unwrap_or_else(|error| error.into_inner());
            for root in policy.write_roots() {
                let canonical = canonical_root(root)?;
                if grants.iter().any(|grant| grant.path == canonical) {
                    continue;
                }
                if let Err(error) = grant_write_root(&canonical, sid.0) {
                    for grant in &grants {
                        let _ = revoke_write_root(&grant.path, sid.0);
                    }
                    return Err(error);
                }
                grants.push(AclGrant { path: canonical });
            }
        }
        Ok(Self {
            token,
            job,
            grants,
            sid,
            enforcement: Enforcement {
                platform: Platform::Windows,
                filesystem_read: false,
                filesystem_write: true,
                network_denied: false,
                process_limit: true,
                memory_limit: true,
                privileges_stripped: true,
                ui_restricted: true,
            },
        })
    }

    pub fn enforcement(&self) -> Enforcement {
        self.enforcement
    }

    /// Restricted primary token handle for `CreateProcessAsUserW`.
    pub fn token_handle(&self) -> HANDLE {
        self.token.raw()
    }

    /// Job Object handle carrying the limits and UI restrictions.
    pub fn job_handle(&self) -> HANDLE {
        self.job.raw()
    }

    /// Assigns a suspended child process to the confinement Job Object.
    ///
    /// # Safety
    ///
    /// `process` must be a valid process handle with the access rights
    /// required by `AssignProcessToJobObject` (for example a handle returned
    /// by `CreateProcessAsUserW`).
    pub unsafe fn assign_process(&self, process: HANDLE) -> Result<(), ConfinementError> {
        let ok = unsafe { AssignProcessToJobObject(self.job.raw(), process) };
        if ok == 0 {
            Err(ConfinementError::JobUnavailable)
        } else {
            Ok(())
        }
    }

    pub fn terminate_tree(&self) -> bool {
        unsafe { TerminateJobObject(self.job.raw(), 1) != 0 }
    }
}

impl Drop for PreparedConfinement {
    fn drop(&mut self) {
        unsafe {
            TerminateJobObject(self.job.raw(), 1);
        }
        let _guard = ACL_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        for grant in &self.grants {
            let _ = revoke_write_root(&grant.path, self.sid.0);
        }
    }
}

fn capability_sid() -> Result<OwnedSid, ConfinementError> {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    hasher.write_u64(NEXT_SID.fetch_add(1, Ordering::Relaxed));
    let value = hasher.finish();
    let low = (value & 0xffff_ffff) as u32;
    let high = (value >> 32) as u32;
    let mut sid: PSID = null_mut();
    let ok = unsafe {
        AllocateAndInitializeSid(
            &SECURITY_NULL_SID_AUTHORITY,
            2,
            low,
            high,
            0,
            0,
            0,
            0,
            0,
            0,
            &mut sid,
        )
    };
    if ok == 0 || sid.is_null() {
        return Err(ConfinementError::TokenUnavailable);
    }
    Ok(OwnedSid(sid))
}

fn everyone_sid() -> Result<OwnedSid, ConfinementError> {
    let mut sid: PSID = null_mut();
    // SAFETY: `AllocateAndInitializeSid` requires a valid pointer to a
    // `SID_IDENTIFIER_AUTHORITY`, a sub-authority count in `0..=8`, and a valid
    // out-pointer for one `PSID`. `&SECURITY_WORLD_SID_AUTHORITY` is a static
    // constant of the expected type, the count is 1 (the remaining
    // sub-authority arguments are ignored by the API for that count), and
    // `&mut sid` is a valid, aligned out-pointer. On success the API allocates
    // a SID owned by the caller; it is wrapped in `OwnedSid`, whose `Drop`
    // calls `FreeSid` exactly once, and the null check below rejects the
    // failure case before ownership is taken.
    let ok = unsafe {
        AllocateAndInitializeSid(
            &SECURITY_WORLD_SID_AUTHORITY,
            1,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            &mut sid,
        )
    };
    if ok == 0 || sid.is_null() {
        return Err(ConfinementError::TokenUnavailable);
    }
    Ok(OwnedSid(sid))
}

fn create_restricted_token(
    sid: PSID,
    everyone: PSID,
) -> Result<(OwnedHandle, Option<Vec<u32>>), ConfinementError> {
    let mut primary: HANDLE = null_mut();
    // SAFETY: `GetCurrentProcess()` returns the pseudo-handle for the calling
    // process, which `OpenProcessToken` accepts without ownership; the desired
    // access mask is a valid combination for a process token, and `&mut
    // primary` is a valid out-pointer for one `HANDLE`. On success the API
    // returns an owned token handle, immediately wrapped in `OwnedHandle`
    // (which closes it on drop) and checked for null/`INVALID_HANDLE_VALUE`.
    let ok = unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT,
            &mut primary,
        )
    };
    if ok == 0 {
        return Err(ConfinementError::TokenUnavailable);
    }
    let primary = OwnedHandle::new(primary).ok_or(ConfinementError::TokenUnavailable)?;
    let logon_sid = token_logon_sid(primary.raw())?;
    let mut restricting = vec![
        SID_AND_ATTRIBUTES {
            Sid: sid,
            Attributes: 0,
        },
        SID_AND_ATTRIBUTES {
            Sid: everyone,
            Attributes: 0,
        },
    ];
    if let Some(logon) = &logon_sid {
        restricting.push(SID_AND_ATTRIBUTES {
            Sid: logon.as_ptr() as PSID,
            Attributes: 0,
        });
    }
    let mut restricted: HANDLE = null_mut();
    // SAFETY: `primary.raw()` is a live token handle owned by `primary` with
    // `TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY |
    // TOKEN_ADJUST_DEFAULT` access (requested above). `restricting` is a live
    // `Vec<SID_AND_ATTRIBUTES>` whose `Sid` pointers are valid for the
    // duration of the call: `sid` and `everyone` are live `OwnedSid`
    // allocations, and `logon_sid` (when present) is a live `Vec<u32>` holding
    // the copied SID. The count is `restricting.len()` and the pointer is
    // `restricting.as_ptr()`; the two optional SID arrays are passed as null
    // with count 0, which the API accepts. `&mut restricted` is a valid
    // out-pointer for one `HANDLE`; on success the returned handle is wrapped
    // in `OwnedHandle` and checked.
    let ok = unsafe {
        CreateRestrictedToken(
            primary.raw(),
            DISABLE_MAX_PRIVILEGE | WRITE_RESTRICTED,
            0,
            null(),
            0,
            null(),
            restricting.len() as u32,
            restricting.as_ptr(),
            &mut restricted,
        )
    };
    if ok == 0 {
        return Err(ConfinementError::TokenUnavailable);
    }
    let token = OwnedHandle::new(restricted).ok_or(ConfinementError::TokenUnavailable)?;
    Ok((token, logon_sid))
}

fn token_logon_sid(token: HANDLE) -> Result<Option<Vec<u32>>, ConfinementError> {
    let mut needed: u32 = 0;
    // SAFETY: `token` is a live token handle with `TOKEN_QUERY` access (opened
    // in `create_restricted_token`). Passing a null buffer with length 0 is the
    // documented size-query form; `&mut needed` is a valid out-pointer for the
    // required byte count. The return value is intentionally ignored because
    // only `needed` is used, and a zero `needed` is handled below.
    unsafe {
        GetTokenInformation(token, TokenGroups, null_mut(), 0, &mut needed);
    }
    if needed == 0 {
        return Ok(None);
    }
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: `token` is a live token handle with `TOKEN_QUERY` access.
    // `buffer` is a `Vec<u64>` of `needed.div_ceil(8)` elements, so its
    // allocation is 8-byte aligned and at least `needed` bytes long; the API
    // writes at most `needed` bytes into it. `needed` is the size returned by
    // the preceding query and is passed as the buffer length; `&mut needed` is
    // a valid out-pointer. The call is checked for success before the buffer is
    // read.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenGroups,
            buffer.as_mut_ptr() as *mut c_void,
            needed,
            &mut needed,
        )
    };
    if ok == 0 {
        return Ok(None);
    }
    // SAFETY: `buffer` is 8-byte aligned and at least `needed` bytes long, and
    // `GetTokenInformation` succeeded above, so the first
    // `size_of::<TOKEN_GROUPS>()` bytes are an initialized `TOKEN_GROUPS`
    // written by the API. `TOKEN_GROUPS` contains pointers and requires 8-byte
    // alignment on 64-bit Windows (4 on 32-bit), which `Vec<u64>` satisfies.
    // The reference borrows `buffer` immutably and is not held beyond the loop;
    // `buffer` is not mutated or moved while `groups` is alive.
    let groups = unsafe { &*(buffer.as_ptr() as *const TOKEN_GROUPS) };
    // SAFETY: `groups.Groups` points to the inline first `SID_AND_ATTRIBUTES`
    // element inside the `TOKEN_GROUPS` buffer written by
    // `GetTokenInformation`; the API guarantees `GroupCount` contiguous
    // `SID_AND_ATTRIBUTES` entries starting there, all initialized and within
    // the `needed`-byte buffer. The pointer is non-null and aligned for
    // `SID_AND_ATTRIBUTES` (it is a field of the aligned `TOKEN_GROUPS`), the
    // length is `GroupCount as usize` (a `u32`, so `len * size_of::<T>()`
    // cannot exceed `isize::MAX`), and the slice borrows `buffer` immutably for
    // the duration of the loop with no intervening mutation.
    let entries =
        unsafe { std::slice::from_raw_parts(groups.Groups.as_ptr(), groups.GroupCount as usize) };
    for entry in entries {
        if entry.Attributes & SE_GROUP_LOGON_ID == SE_GROUP_LOGON_ID && !entry.Sid.is_null() {
            // SAFETY: `entry.Sid` is a non-null `PSID` from the initialized
            // `TOKEN_GROUPS` buffer (checked above); `GetLengthSid` only reads
            // the SID header and requires a valid SID pointer, which the API
            // guarantees for entries returned by `GetTokenInformation`.
            let length = unsafe { GetLengthSid(entry.Sid) };
            if length == 0 {
                continue;
            }
            let mut copy = vec![0u32; (length as usize).div_ceil(4)];
            // SAFETY: `entry.Sid` is a valid SID pointer from the token groups
            // buffer and `length` is its byte length returned by `GetLengthSid`
            // (non-zero). `copy` is a `Vec<u32>` of `length.div_ceil(4)`
            // elements, so its allocation is 4-byte aligned (the alignment of
            // a Windows SID) and at least `length` bytes long; `CopySid` writes
            // exactly `length` bytes into it. The destination pointer is valid
            // for writes of `length` bytes and does not alias `entry.Sid`
            // (separate allocation).
            let copied = unsafe { CopySid(length, copy.as_mut_ptr() as PSID, entry.Sid) };
            if copied != 0 {
                return Ok(Some(copy));
            }
        }
    }
    Ok(None)
}

fn set_default_dacl(
    token: HANDLE,
    sid: PSID,
    logon_sid: Option<&[u32]>,
) -> Result<(), ConfinementError> {
    let mut needed: u32 = 0;
    // SAFETY: `token` is a live token handle with `TOKEN_QUERY` access; a null
    // buffer with length 0 is the documented size-query form, and `&mut needed`
    // is a valid out-pointer. The return value is ignored; a zero `needed` is
    // rejected below.
    unsafe {
        GetTokenInformation(token, TokenDefaultDacl, null_mut(), 0, &mut needed);
    }
    if needed == 0 {
        return Err(ConfinementError::TokenUnavailable);
    }
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: `token` is a live token handle with `TOKEN_QUERY` access.
    // `buffer` is a `Vec<u64>` of `needed.div_ceil(8)` elements, so its
    // allocation is 8-byte aligned and at least `needed` bytes long; the API
    // writes at most `needed` bytes. `needed` is the size returned by the
    // preceding query and is passed as the buffer length; `&mut needed` is a
    // valid out-pointer. Success is checked before the buffer is read.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenDefaultDacl,
            buffer.as_mut_ptr() as *mut c_void,
            needed,
            &mut needed,
        )
    };
    if ok == 0 {
        return Err(ConfinementError::TokenUnavailable);
    }
    // SAFETY: `buffer` is 8-byte aligned and at least `needed` bytes long, and
    // `GetTokenInformation` succeeded above, so the first
    // `size_of::<TOKEN_DEFAULT_DACL>()` bytes are an initialized
    // `TOKEN_DEFAULT_DACL` written by the API. `TOKEN_DEFAULT_DACL` contains a
    // pointer and requires 8-byte alignment on 64-bit Windows (4 on 32-bit),
    // which `Vec<u64>` satisfies. The reference borrows `buffer` immutably and
    // is used only before `buffer` is dropped; `buffer` is not mutated or moved
    // while `old` is alive.
    let old = unsafe { &*(buffer.as_ptr() as *const TOKEN_DEFAULT_DACL) };
    let mut entries = vec![explicit_access(sid, GENERIC_ALL, GRANT_ACCESS, 0)];
    if let Some(logon) = logon_sid {
        entries.push(explicit_access(
            logon.as_ptr() as PSID,
            GENERIC_ALL,
            GRANT_ACCESS,
            0,
        ));
    }
    let mut new_acl: *mut ACL = null_mut();
    // SAFETY: `entries` is a live `Vec<EXPLICIT_ACCESS_W>` of `entries.len()`
    // initialized entries; `entries.as_ptr()` is valid for that count. Each
    // `Trustee.ptstrName` is a valid SID pointer: `sid` is a live `OwnedSid`,
    // and `logon` (when present) is a live `&[u32]` SID copy for the duration
    // of the call. `old.DefaultDacl` is the DACL pointer from the
    // `TOKEN_DEFAULT_DACL` buffer read above (valid for the duration of the
    // call; the API accepts a null DACL as "no existing DACL" too).
    // `&mut new_acl` is a valid out-pointer for one `*mut ACL`; on success the
    // API allocates the new ACL with `LocalAlloc`, which is freed exactly once
    // below with `LocalFree` after `SetTokenInformation` copies it.
    let error = unsafe {
        SetEntriesInAclW(
            entries.len() as u32,
            entries.as_ptr(),
            old.DefaultDacl,
            &mut new_acl,
        )
    };
    if error != ERROR_SUCCESS || new_acl.is_null() {
        return Err(ConfinementError::TokenUnavailable);
    }
    let new_default = TOKEN_DEFAULT_DACL {
        DefaultDacl: new_acl,
    };
    // SAFETY: `token` is a live token handle with `TOKEN_ADJUST_DEFAULT`
    // access (requested in `create_restricted_token`). `&new_default` is a
    // valid, aligned `TOKEN_DEFAULT_DACL` whose `DefaultDacl` is the non-null
    // ACL allocated by `SetEntriesInAclW` above; the size passed is
    // `size_of::<TOKEN_DEFAULT_DACL>()`. The API copies the DACL into the token
    // before returning, so freeing `new_acl` afterwards is sound.
    let ok = unsafe {
        SetTokenInformation(
            token,
            TokenDefaultDacl,
            &new_default as *const TOKEN_DEFAULT_DACL as *const c_void,
            size_of::<TOKEN_DEFAULT_DACL>() as u32,
        )
    };
    // SAFETY: `new_acl` was allocated by `SetEntriesInAclW` (which uses
    // `LocalAlloc`) and was checked non-null above; it has not been freed yet
    // and is not used after this call. `LocalFree` accepts the `HLOCAL` cast of
    // a `LocalAlloc` pointer.
    unsafe {
        LocalFree(new_acl as HLOCAL);
    }
    if ok == 0 {
        return Err(ConfinementError::TokenUnavailable);
    }
    Ok(())
}

fn create_job(limits: ResourceLimits) -> Result<OwnedHandle, ConfinementError> {
    let job = OwnedHandle::new(unsafe { CreateJobObjectW(null(), null()) })
        .ok_or(ConfinementError::JobUnavailable)?;
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_JOB_MEMORY
        | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
    info.BasicLimitInformation.ActiveProcessLimit = limits.max_processes;
    info.JobMemoryLimit = limits.max_memory_bytes as usize;
    info.ProcessMemoryLimit = limits.max_memory_bytes as usize;
    let ok = unsafe {
        SetInformationJobObject(
            job.raw(),
            JobObjectExtendedLimitInformation,
            &info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION as *const c_void,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if ok == 0 {
        return Err(ConfinementError::JobUnavailable);
    }
    let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
        UIRestrictionsClass: UI_RESTRICTIONS,
    };
    let ok = unsafe {
        SetInformationJobObject(
            job.raw(),
            JobObjectBasicUIRestrictions,
            &ui as *const JOBOBJECT_BASIC_UI_RESTRICTIONS as *const c_void,
            size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
        )
    };
    if ok == 0 {
        return Err(ConfinementError::JobUnavailable);
    }
    Ok(job)
}

fn explicit_access(sid: PSID, mask: u32, mode: i32, inheritance: u32) -> EXPLICIT_ACCESS_W {
    EXPLICIT_ACCESS_W {
        grfAccessPermissions: mask,
        grfAccessMode: mode,
        grfInheritance: inheritance,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_USER,
            ptstrName: sid as *mut u16,
        },
    }
}

fn canonical_root(root: &Path) -> Result<PathBuf, ConfinementError> {
    let canonical = std::fs::canonicalize(root).map_err(|_| ConfinementError::RootUnavailable)?;
    let metadata = std::fs::metadata(&canonical).map_err(|_| ConfinementError::RootUnavailable)?;
    if !metadata.is_dir() {
        return Err(ConfinementError::RootUnavailable);
    }
    Ok(normalize_verbatim(canonical))
}

fn normalize_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

fn wide_nul(value: &OsStr) -> Vec<u16> {
    let mut wide: Vec<u16> = value.encode_wide().collect();
    wide.push(0);
    wide
}

fn grant_write_root(path: &Path, sid: PSID) -> Result<(), ConfinementError> {
    let wide = wide_nul(path.as_os_str());
    let mut old_dacl: *mut ACL = null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    let error = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut old_dacl,
            null_mut(),
            &mut descriptor,
        )
    };
    if error != ERROR_SUCCESS {
        return Err(ConfinementError::AclUnavailable);
    }
    let _descriptor = LocalMemory(descriptor);
    if old_dacl.is_null() {
        return Err(ConfinementError::AclUnavailable);
    }
    let entry = explicit_access(
        sid,
        WRITE_ROOT_ACCESS,
        GRANT_ACCESS,
        SUB_CONTAINERS_AND_OBJECTS_INHERIT,
    );
    let mut new_dacl: *mut ACL = null_mut();
    let error = unsafe { SetEntriesInAclW(1, &entry, old_dacl, &mut new_dacl) };
    if error != ERROR_SUCCESS || new_dacl.is_null() {
        return Err(ConfinementError::AclUnavailable);
    }
    let error = unsafe {
        SetNamedSecurityInfoW(
            wide.as_ptr() as *mut u16,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            new_dacl,
            null_mut(),
        )
    };
    unsafe {
        LocalFree(new_dacl as HLOCAL);
    }
    if error != ERROR_SUCCESS {
        return Err(ConfinementError::AclUnavailable);
    }
    Ok(())
}

fn revoke_write_root(path: &Path, sid: PSID) -> Result<(), ConfinementError> {
    let wide = wide_nul(path.as_os_str());
    let mut old_dacl: *mut ACL = null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    let error = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut old_dacl,
            null_mut(),
            &mut descriptor,
        )
    };
    if error != ERROR_SUCCESS {
        return Err(ConfinementError::AclUnavailable);
    }
    let _descriptor = LocalMemory(descriptor);
    if old_dacl.is_null() {
        return Err(ConfinementError::AclUnavailable);
    }
    let entry = explicit_access(sid, 0, REVOKE_ACCESS, 0);
    let mut new_dacl: *mut ACL = null_mut();
    let error = unsafe { SetEntriesInAclW(1, &entry, old_dacl, &mut new_dacl) };
    if error != ERROR_SUCCESS || new_dacl.is_null() {
        return Err(ConfinementError::AclUnavailable);
    }
    let error = unsafe {
        SetNamedSecurityInfoW(
            wide.as_ptr() as *mut u16,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            new_dacl,
            null_mut(),
        )
    };
    unsafe {
        LocalFree(new_dacl as HLOCAL);
    }
    if error != ERROR_SUCCESS {
        return Err(ConfinementError::AclUnavailable);
    }
    Ok(())
}
