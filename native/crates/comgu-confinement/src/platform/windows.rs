#![allow(unsafe_code)]

//! Windows backend: write-restricted token + Job Object.
//!
//! Enforced by the OS:
//!
//! - Privileges are stripped (`DISABLE_MAX_PRIVILEGE`).
//! - Writes require a SID from the restricting list (`WRITE_RESTRICTED`). A
//!   capability SID is granted an inheritable ACE on each write root; the
//!   restricting list also carries Everyone and the logon SID so child-created
//!   kernel objects and per-session objects remain accessible.
//! - Scoped sessions (`prepare_scoped`) use one stable, random capability SID
//!   per profile, stored in the private profile directory together with the
//!   ledger of granted roots. Each write root is granted once and reused by
//!   later sessions; dropping a session does not revoke the grant.
//!   `reconcile_write_roots` revokes the ACE from roots that are no longer
//!   approved. The SID is a random NULL-authority SID (64 random bits) stored
//!   in the private profile directory. It is visible in the approved roots'
//!   DACLs, but knowing it does not grant access: the restricted token's
//!   normal access check still requires the caller's own token to have access
//!   to the object. Unscoped `prepare` keeps the per-session capability SID
//!   and revokes on drop.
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
use std::ffi::{OsStr, OsString, c_void};
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, GENERIC_ALL, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW, NO_MULTIPLE_TRUSTEE, REVOKE_ACCESS,
    SE_FILE_OBJECT, SET_ACCESS, SetEntriesInAclW, SetNamedSecurityInfoW, TRUSTEE_IS_SID,
    TRUSTEE_IS_USER, TRUSTEE_W,
};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation,
    AllocateAndInitializeSid, CopySid, CreateRestrictedToken, DACL_SECURITY_INFORMATION,
    DISABLE_MAX_PRIVILEGE, EqualSid, FreeSid, GetAce, GetAclInformation, GetLengthSid,
    GetTokenInformation, INHERITED_ACE, PSECURITY_DESCRIPTOR, PSID, SECURITY_NULL_SID_AUTHORITY,
    SECURITY_WORLD_SID_AUTHORITY, SID_AND_ATTRIBUTES, SUB_CONTAINERS_AND_OBJECTS_INHERIT,
    SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY, TOKEN_DEFAULT_DACL,
    TOKEN_DUPLICATE, TOKEN_GROUPS, TOKEN_QUERY, TokenDefaultDacl, TokenGroups, WRITE_RESTRICTED,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DELETE_CHILD, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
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
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const CAPABILITY_SID_MAGIC: u32 = 0x4347_5535;
const CAPABILITY_SID_SUBAUTHORITIES: u8 = 3;
const CAPABILITY_STATE_FILE: &str = "confinement-capability-v1";
const CAPABILITY_STATE_TEMP_PREFIX: &str = "confinement-capability-v1.tmp";
const CAPABILITY_STATE_HEADER: &str = "comgu-confinement-capability-v1";
const CAPABILITY_STATE_MAX_BYTES: u64 = 1024 * 1024;
const CAPABILITY_LEDGER_MAX: usize = 256;
const CAPABILITY_PATH_MAX_UNITS: usize = 1024;

const UI_RESTRICTIONS: u32 = JOB_OBJECT_UILIMIT_HANDLES
    | JOB_OBJECT_UILIMIT_READCLIPBOARD
    | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
    | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
    | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
    | JOB_OBJECT_UILIMIT_GLOBALATOMS
    | JOB_OBJECT_UILIMIT_DESKTOP
    | JOB_OBJECT_UILIMIT_EXITWINDOWS;

static NEXT_SID: AtomicU64 = AtomicU64::new(1);
static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);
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

#[derive(Clone, Debug, Eq, PartialEq)]
struct CapabilityState {
    sid: [u32; 3],
    roots: Vec<LedgerRoot>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct LedgerRoot {
    path: PathBuf,
    granted: bool,
}

struct AclGrant {
    path: PathBuf,
}

pub struct PreparedConfinement {
    token: OwnedHandle,
    job: OwnedHandle,
    grants: Vec<AclGrant>,
    sid: OwnedSid,
    revoke_on_drop: bool,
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
            revoke_on_drop: true,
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

    /// Prepares confinement with the profile's stable capability SID.
    ///
    /// `scope` is the private profile directory that stores the capability SID
    /// and its grant ledger; the state file inherits the scope directory's
    /// DACL. Each write root's ACE is granted once and reused across sessions;
    /// dropping the returned value does not revoke it.
    /// `reconcile_write_roots` revokes grants for roots that are no longer
    /// approved. The policy's write roots are expected to be the profile's
    /// approved roots; callers with a narrower explicit policy should use
    /// `prepare` so grants shared across sessions do not widen it.
    pub fn prepare_scoped(
        policy: &ConfinementPolicy,
        scope: &Path,
    ) -> Result<Self, ConfinementError> {
        policy
            .validate()
            .map_err(|_| ConfinementError::InvalidPolicy)?;
        validate_scope(scope)?;
        let _guard = ACL_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let mut state = load_or_create_capability_state(scope)?;
        let sid = allocate_capability_sid(state.sid)?;
        let everyone = everyone_sid()?;
        let (token, logon_sid) = create_restricted_token(sid.0, everyone.0)?;
        set_default_dacl(token.raw(), sid.0, logon_sid.as_deref())?;
        let job = create_job(policy.limits())?;
        ensure_write_roots_locked(scope, &mut state, sid.0, policy.write_roots())?;
        Ok(Self {
            token,
            job,
            grants: Vec::new(),
            sid,
            revoke_on_drop: false,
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
        // SAFETY: `self.job` is an owned Job Object handle created by
        // `CreateJobObjectW` and kept alive by `OwnedHandle` until after this
        // `Drop` body returns. `TerminateJobObject` accepts any live job handle
        // and an exit code; it does not transfer ownership or retain the
        // handle.
        unsafe {
            TerminateJobObject(self.job.raw(), 1);
        }
        // Scoped grants persist across sessions and are revoked by
        // `reconcile_write_roots` when a root is no longer approved.
        if self.revoke_on_drop {
            let _guard = ACL_LOCK.lock().unwrap_or_else(|error| error.into_inner());
            for grant in &self.grants {
                let _ = revoke_write_root(&grant.path, self.sid.0);
            }
        }
    }
}

pub(crate) fn reconcile_write_roots(
    scope: &Path,
    approved_roots: &[PathBuf],
    write_roots: &[PathBuf],
) -> Result<(), ConfinementError> {
    validate_scope(scope)?;
    let _guard = ACL_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let mut state = load_or_create_capability_state(scope)?;
    let sid = allocate_capability_sid(state.sid)?;
    let mut approved = Vec::with_capacity(approved_roots.len());
    for root in approved_roots {
        approved.push(canonical_root(root)?);
    }
    let mut canonical_write = Vec::with_capacity(write_roots.len());
    for root in write_roots {
        canonical_write.push(canonical_root(root)?);
    }
    let mut retained = Vec::with_capacity(state.roots.len());
    let mut revoked = false;
    let roots = std::mem::take(&mut state.roots);
    for entry in roots {
        if approved.iter().any(|root| same_root(root, &entry.path))
            || canonical_write
                .iter()
                .any(|root| same_root(root, &entry.path))
        {
            retained.push(entry);
            continue;
        }
        match std::fs::symlink_metadata(&entry.path) {
            Ok(metadata)
                if !metadata.file_type().is_symlink()
                    && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 =>
            {
                revoke_write_root(&entry.path, sid.0)?;
                revoked = true;
            }
            Ok(_) => retained.push(entry),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => retained.push(entry),
            Err(_) => return Err(ConfinementError::AclUnavailable),
        }
    }
    state.roots = retained;
    if revoked {
        save_capability_state(scope, &state)?;
    }
    ensure_write_roots_locked(scope, &mut state, sid.0, &canonical_write)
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

fn same_root(left: &Path, right: &Path) -> bool {
    let mut left = left.as_os_str().encode_wide();
    let mut right = right.as_os_str().encode_wide();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if fold_ascii(a) == fold_ascii(b) => {}
            _ => return false,
        }
    }
}

fn fold_ascii(unit: u16) -> u16 {
    if (b'A' as u16..=b'Z' as u16).contains(&unit) {
        unit + (b'a' - b'A') as u16
    } else {
        unit
    }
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

fn validate_scope(scope: &Path) -> Result<(), ConfinementError> {
    if !scope.is_absolute() {
        return Err(ConfinementError::AclUnavailable);
    }
    let metadata =
        std::fs::symlink_metadata(scope).map_err(|_| ConfinementError::AclUnavailable)?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(ConfinementError::AclUnavailable);
    }
    Ok(())
}

fn capability_state_path(scope: &Path) -> PathBuf {
    scope.join(CAPABILITY_STATE_FILE)
}

fn load_capability_state(scope: &Path) -> Result<Option<CapabilityState>, ConfinementError> {
    let path = capability_state_path(scope);
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ConfinementError::AclUnavailable),
    };
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(ConfinementError::AclUnavailable);
    }
    if metadata.len() > CAPABILITY_STATE_MAX_BYTES {
        return Err(ConfinementError::AclUnavailable);
    }
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)
        .map_err(|_| ConfinementError::AclUnavailable)?;
    let metadata = file
        .metadata()
        .map_err(|_| ConfinementError::AclUnavailable)?;
    if !metadata.is_file()
        || metadata.len() > CAPABILITY_STATE_MAX_BYTES
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(ConfinementError::AclUnavailable);
    }
    let mut bytes = Vec::new();
    Read::take(&mut file, CAPABILITY_STATE_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ConfinementError::AclUnavailable)?;
    if bytes.len() as u64 > CAPABILITY_STATE_MAX_BYTES {
        return Err(ConfinementError::AclUnavailable);
    }
    parse_capability_state(&bytes).map(Some)
}

fn load_or_create_capability_state(scope: &Path) -> Result<CapabilityState, ConfinementError> {
    if let Some(state) = load_capability_state(scope)? {
        return Ok(state);
    }
    let state = CapabilityState {
        sid: new_capability_sid()?,
        roots: Vec::new(),
    };
    save_capability_state(scope, &state)?;
    Ok(state)
}

fn new_capability_sid() -> Result<[u32; 3], ConfinementError> {
    let mut bytes = [0u8; 8];
    // SAFETY: `BCryptGenRandom` with `BCRYPT_USE_SYSTEM_PREFERRED_RNG` accepts a
    // null algorithm handle and writes `cbbuffer` random bytes into `pbbuffer`.
    // `bytes` is a live, writable 8-byte array; `bytes.as_mut_ptr()` is valid
    // for exactly 8 bytes and `bytes.len() as u32` is 8. The call does not
    // retain the pointer. A non-negative NTSTATUS means success; the buffer is
    // only read after that check.
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(ConfinementError::TokenUnavailable);
    }
    let hi = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let lo = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if hi == 0 && lo == 0 {
        return Err(ConfinementError::TokenUnavailable);
    }
    Ok([CAPABILITY_SID_MAGIC, hi, lo])
}

fn allocate_capability_sid(subauthorities: [u32; 3]) -> Result<OwnedSid, ConfinementError> {
    if subauthorities[0] != CAPABILITY_SID_MAGIC {
        return Err(ConfinementError::AclUnavailable);
    }
    let mut sid: PSID = null_mut();
    // SAFETY: `AllocateAndInitializeSid` requires a valid pointer to a
    // `SID_IDENTIFIER_AUTHORITY`, a sub-authority count in `0..=8`, and a valid
    // out-pointer for one `PSID`. `&SECURITY_NULL_SID_AUTHORITY` is a static
    // constant of the expected type, the count is 3 (the remaining
    // sub-authority arguments are ignored by the API for that count), and
    // `&mut sid` is a valid, aligned out-pointer. On success the API allocates
    // a SID owned by the caller; it is wrapped in `OwnedSid`, whose `Drop`
    // calls `FreeSid` exactly once, and the null check below rejects the
    // failure case before ownership is taken.
    let ok = unsafe {
        AllocateAndInitializeSid(
            &SECURITY_NULL_SID_AUTHORITY,
            CAPABILITY_SID_SUBAUTHORITIES,
            subauthorities[0],
            subauthorities[1],
            subauthorities[2],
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

fn parse_capability_state(bytes: &[u8]) -> Result<CapabilityState, ConfinementError> {
    let text = std::str::from_utf8(bytes).map_err(|_| ConfinementError::AclUnavailable)?;
    let mut lines = text.lines();
    if lines.next() != Some(CAPABILITY_STATE_HEADER) {
        return Err(ConfinementError::AclUnavailable);
    }
    let sid_line = lines.next().ok_or(ConfinementError::AclUnavailable)?;
    let mut parts = sid_line.split_whitespace();
    if parts.next() != Some("sid") {
        return Err(ConfinementError::AclUnavailable);
    }
    let magic = parse_hex_u32(parts.next())?;
    let hi = parse_hex_u32(parts.next())?;
    let lo = parse_hex_u32(parts.next())?;
    if parts.next().is_some() || magic != CAPABILITY_SID_MAGIC || (hi == 0 && lo == 0) {
        return Err(ConfinementError::AclUnavailable);
    }
    let mut roots = Vec::new();
    for line in lines {
        if line.is_empty() {
            return Err(ConfinementError::AclUnavailable);
        }
        let mut parts = line.split_whitespace();
        let kind = parts.next().ok_or(ConfinementError::AclUnavailable)?;
        let granted = match kind {
            "granted" => true,
            "pending" => false,
            _ => return Err(ConfinementError::AclUnavailable),
        };
        let hex = parts.next().ok_or(ConfinementError::AclUnavailable)?;
        if parts.next().is_some() {
            return Err(ConfinementError::AclUnavailable);
        }
        let path = decode_path_hex(hex)?;
        if roots.len() >= CAPABILITY_LEDGER_MAX
            || roots
                .iter()
                .any(|root: &LedgerRoot| same_root(&root.path, &path))
        {
            return Err(ConfinementError::AclUnavailable);
        }
        roots.push(LedgerRoot { path, granted });
    }
    Ok(CapabilityState {
        sid: [magic, hi, lo],
        roots,
    })
}

fn parse_hex_u32(value: Option<&str>) -> Result<u32, ConfinementError> {
    let value = value.ok_or(ConfinementError::AclUnavailable)?;
    if value.len() != 8 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ConfinementError::AclUnavailable);
    }
    u32::from_str_radix(value, 16).map_err(|_| ConfinementError::AclUnavailable)
}

fn encode_path_hex(path: &Path) -> String {
    let mut out = String::new();
    for unit in path.as_os_str().encode_wide() {
        out.push_str(&format!("{unit:04x}"));
    }
    out
}

fn decode_path_hex(hex: &str) -> Result<PathBuf, ConfinementError> {
    if hex.is_empty()
        || hex.len() % 4 != 0
        || hex.len() / 4 > CAPABILITY_PATH_MAX_UNITS
        || !hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(ConfinementError::AclUnavailable);
    }
    let mut units = Vec::with_capacity(hex.len() / 4);
    for chunk in hex.as_bytes().chunks_exact(4) {
        let text = std::str::from_utf8(chunk).map_err(|_| ConfinementError::AclUnavailable)?;
        let unit = u16::from_str_radix(text, 16).map_err(|_| ConfinementError::AclUnavailable)?;
        if unit == 0 {
            return Err(ConfinementError::AclUnavailable);
        }
        units.push(unit);
    }
    if matches!(units.last(), Some(unit) if *unit == b'\\' as u16 || *unit == b'/' as u16) {
        return Err(ConfinementError::AclUnavailable);
    }
    let path = PathBuf::from(OsString::from_wide(&units));
    if !path.is_absolute()
        || path.parent().is_none()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
    {
        return Err(ConfinementError::AclUnavailable);
    }
    Ok(path)
}

fn save_capability_state(scope: &Path, state: &CapabilityState) -> Result<(), ConfinementError> {
    let mut text = String::new();
    text.push_str(CAPABILITY_STATE_HEADER);
    text.push('\n');
    text.push_str(&format!(
        "sid {:08x} {:08x} {:08x}\n",
        state.sid[0], state.sid[1], state.sid[2]
    ));
    for root in &state.roots {
        let encoded = encode_path_hex(&root.path);
        if encoded.len() / 4 > CAPABILITY_PATH_MAX_UNITS {
            return Err(ConfinementError::AclUnavailable);
        }
        text.push_str(if root.granted { "granted " } else { "pending " });
        text.push_str(&encoded);
        text.push('\n');
    }
    if text.len() as u64 > CAPABILITY_STATE_MAX_BYTES {
        return Err(ConfinementError::AclUnavailable);
    }
    let mut created = None;
    for _ in 0..16 {
        let name = format!(
            "{CAPABILITY_STATE_TEMP_PREFIX}-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        );
        let path = scope.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => {
                created = Some((path, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(ConfinementError::AclUnavailable),
        }
    }
    let Some((temp_path, mut file)) = created else {
        return Err(ConfinementError::AclUnavailable);
    };
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    if written.is_err() {
        let _ = std::fs::remove_file(&temp_path);
        return Err(ConfinementError::AclUnavailable);
    }
    if std::fs::rename(&temp_path, capability_state_path(scope)).is_err() {
        let _ = std::fs::remove_file(&temp_path);
        return Err(ConfinementError::AclUnavailable);
    }
    Ok(())
}

fn ensure_write_roots_locked(
    scope: &Path,
    state: &mut CapabilityState,
    sid: PSID,
    write_roots: &[PathBuf],
) -> Result<(), ConfinementError> {
    for root in write_roots {
        let canonical = canonical_root(root)?;
        let index = match state
            .roots
            .iter()
            .position(|entry| same_root(&entry.path, &canonical))
        {
            Some(index) => index,
            None => {
                if state.roots.len() >= CAPABILITY_LEDGER_MAX {
                    return Err(ConfinementError::AclUnavailable);
                }
                state.roots.push(LedgerRoot {
                    path: canonical.clone(),
                    granted: false,
                });
                save_capability_state(scope, state)?;
                state.roots.len() - 1
            }
        };
        let has_grant = root_has_grant(&canonical, sid)?;
        if state.roots[index].granted && has_grant {
            continue;
        }
        if state.roots[index].granted {
            state.roots[index].granted = false;
            save_capability_state(scope, state)?;
        }
        if has_grant {
            // A previous attempt may have added the root ACE and then failed
            // before propagation finished. Removing and re-adding the ACE
            // forces the file system to propagate it to existing children.
            revoke_write_root(&canonical, sid)?;
        }
        grant_write_root(&canonical, sid)?;
        state.roots[index].granted = true;
        save_capability_state(scope, state)?;
    }
    Ok(())
}

fn root_has_grant(path: &Path, sid: PSID) -> Result<bool, ConfinementError> {
    let wide = wide_nul(path.as_os_str());
    let mut dacl: *mut ACL = null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: `wide` is a NUL-terminated UTF-16 path; `SE_FILE_OBJECT` selects
    // the file-system object; `DACL_SECURITY_INFORMATION` requests only the
    // DACL; the three null out-pointers are optional for this information
    // class; `&mut dacl` and `&mut descriptor` are valid out-pointers. On
    // `ERROR_SUCCESS` the API allocates the descriptor (and the DACL inside
    // it), owned by `LocalMemory` below and freed exactly once.
    let error = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut descriptor,
        )
    };
    if error != ERROR_SUCCESS {
        return Err(ConfinementError::AclUnavailable);
    }
    let _descriptor = LocalMemory(descriptor);
    if dacl.is_null() {
        return Err(ConfinementError::AclUnavailable);
    }
    let mut info: ACL_SIZE_INFORMATION = unsafe { zeroed() };
    // SAFETY: `dacl` is a non-null DACL pointer returned by
    // `GetNamedSecurityInfoW` and kept alive by `_descriptor`;
    // `ACL_SIZE_INFORMATION` is the documented output layout for
    // `AclSizeInformation`; `&mut info` is a valid out-pointer and the size
    // matches `size_of::<ACL_SIZE_INFORMATION>()`.
    let ok = unsafe {
        GetAclInformation(
            dacl,
            &mut info as *mut ACL_SIZE_INFORMATION as *mut c_void,
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    };
    if ok == 0 {
        return Err(ConfinementError::AclUnavailable);
    }
    for index in 0..info.AceCount {
        let mut ace: *mut c_void = null_mut();
        // SAFETY: `dacl` is a valid DACL pointer; `index` is less than
        // `AceCount`; `&mut ace` is a valid out-pointer. On success `ace`
        // points to an ACE inside the DACL allocation kept alive by
        // `_descriptor`.
        let ok = unsafe { GetAce(dacl, index, &mut ace) };
        if ok == 0 || ace.is_null() {
            return Err(ConfinementError::AclUnavailable);
        }
        // SAFETY: `ace` points to an ACE inside the live DACL allocation;
        // every ACE begins with an `ACE_HEADER`. The reference is only used
        // while `_descriptor` keeps the allocation alive.
        let header = unsafe { &*(ace as *const ACE_HEADER) };
        if header.AceType != ACCESS_ALLOWED_ACE_TYPE
            || header.AceFlags & (INHERITED_ACE as u8) != 0
            || header.AceFlags & (SUB_CONTAINERS_AND_OBJECTS_INHERIT as u8)
                != SUB_CONTAINERS_AND_OBJECTS_INHERIT as u8
        {
            continue;
        }
        let ace_size = header.AceSize as usize;
        if ace_size < 16 {
            continue;
        }
        // SAFETY: ace points to an ACE inside the live DACL allocation and
        // header.AceSize is at least 16, so the ACE covers the 4-byte
        // ACE_HEADER, the 4-byte access mask, and the 8-byte SID header
        // starting at offset 8. The SID's sub-authority count byte is at
        // offset 9 and is read within those bounds.
        let sid_count = unsafe { *((ace as *const u8).add(9)) } as usize;
        if sid_count == 0 || sid_count > 15 || ace_size < 16 + 4 * sid_count {
            continue;
        }
        // SAFETY: header.AceType is ACCESS_ALLOWED_ACE_TYPE and
        // header.AceSize covers the ACCESS_ALLOWED_ACE header plus a SID
        // with sid_count sub-authorities (checked above), so the ACE is an
        // ACCESS_ALLOWED_ACE whose inline SID lies within the ACE; GetAce
        // guarantees the ACE lies within the DACL allocation. The reference is
        // used only while _descriptor keeps the allocation alive.
        let allowed = unsafe { &*(ace as *const ACCESS_ALLOWED_ACE) };
        if allowed.Mask & WRITE_ROOT_ACCESS != WRITE_ROOT_ACCESS {
            continue;
        }
        // SAFETY: ACCESS_ALLOWED_ACE stores the SID inline starting at
        // SidStart; &allowed.SidStart points to that inline SID and is a
        // valid PSID for the live ACE. The SID header and all sid_count
        // sub-authorities are within header.AceSize (checked above), so
        // EqualSid reads only bytes inside the live ACE. sid is a live
        // OwnedSid allocation passed by the caller. EqualSid only reads
        // both SIDs.
        let ace_sid: PSID = &allowed.SidStart as *const u32 as PSID;
        let equal = unsafe { EqualSid(ace_sid, sid) };
        if equal != 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn grant_write_root(path: &Path, sid: PSID) -> Result<(), ConfinementError> {
    let wide = wide_nul(path.as_os_str());
    let mut old_dacl: *mut ACL = null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: `wide` is a NUL-terminated UTF-16 path; `SE_FILE_OBJECT` selects
    // the file-system object; `DACL_SECURITY_INFORMATION` requests only the
    // DACL; the three null out-pointers are optional for this information
    // class; `&mut old_dacl` and `&mut descriptor` are valid out-pointers.
    // On `ERROR_SUCCESS` the API allocates the descriptor (and the DACL
    // inside it), owned by `LocalMemory` below and freed exactly once.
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
    // `SET_ACCESS` replaces any existing ACE for the capability SID with
    // the exact required mask and inheritance, so a retried grant is
    // idempotent and repairs a stale ACE instead of duplicating it.
    let entry = explicit_access(
        sid,
        WRITE_ROOT_ACCESS,
        SET_ACCESS,
        SUB_CONTAINERS_AND_OBJECTS_INHERIT,
    );
    let mut new_dacl: *mut ACL = null_mut();
    // SAFETY: `entry` is one initialized `EXPLICIT_ACCESS_W` whose
    // `Trustee.ptstrName` is the live `sid` passed by the caller; `old_dacl`
    // is the non-null DACL returned by `GetNamedSecurityInfoW` and kept alive
    // by `_descriptor`; `&mut new_dacl` is a valid out-pointer. On success
    // the API allocates the new ACL with `LocalAlloc`, freed exactly once
    // below with `LocalFree` after `SetNamedSecurityInfoW` copies it.
    let error = unsafe { SetEntriesInAclW(1, &entry, old_dacl, &mut new_dacl) };
    if error != ERROR_SUCCESS || new_dacl.is_null() {
        return Err(ConfinementError::AclUnavailable);
    }
    // SAFETY: `wide` is the same NUL-terminated path; `new_dacl` is the
    // non-null ACL allocated by `SetEntriesInAclW` above and not yet freed;
    // `SE_FILE_OBJECT` and `DACL_SECURITY_INFORMATION` match the object and
    // information class; the owner/group/SACL pointers are null because only
    // the DACL is being set. On success the file system copies the DACL and
    // propagates its inheritable ACEs to existing children.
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
    // SAFETY: `new_dacl` was allocated by `SetEntriesInAclW` (which uses
    // `LocalAlloc`) and was checked non-null above; it has not been freed yet
    // and is not used after this call. `LocalFree` accepts the `HLOCAL` cast
    // of a `LocalAlloc` pointer.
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
    // SAFETY: `wide` is a NUL-terminated UTF-16 path; `SE_FILE_OBJECT` selects
    // the file-system object; `DACL_SECURITY_INFORMATION` requests only the
    // DACL; the three null out-pointers are optional for this information
    // class; `&mut old_dacl` and `&mut descriptor` are valid out-pointers.
    // On `ERROR_SUCCESS` the API allocates the descriptor (and the DACL
    // inside it), owned by `LocalMemory` below and freed exactly once.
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
    // SAFETY: `entry` is one initialized `EXPLICIT_ACCESS_W` whose
    // `Trustee.ptstrName` is the live `sid` passed by the caller; `old_dacl`
    // is the non-null DACL returned by `GetNamedSecurityInfoW` and kept alive
    // by `_descriptor`; `&mut new_dacl` is a valid out-pointer. On success
    // the API allocates the new ACL with `LocalAlloc`, freed exactly once
    // below with `LocalFree` after `SetNamedSecurityInfoW` copies it.
    let error = unsafe { SetEntriesInAclW(1, &entry, old_dacl, &mut new_dacl) };
    if error != ERROR_SUCCESS || new_dacl.is_null() {
        return Err(ConfinementError::AclUnavailable);
    }
    // SAFETY: `wide` is the same NUL-terminated path; `new_dacl` is the
    // non-null ACL allocated by `SetEntriesInAclW` above and not yet freed;
    // `SE_FILE_OBJECT` and `DACL_SECURITY_INFORMATION` match the object and
    // information class; the owner/group/SACL pointers are null because only
    // the DACL is being set. On success the file system copies the DACL and
    // propagates the ACE removal to existing children.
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
    // SAFETY: `new_dacl` was allocated by `SetEntriesInAclW` (which uses
    // `LocalAlloc`) and was checked non-null above; it has not been freed yet
    // and is not used after this call. `LocalFree` accepts the `HLOCAL` cast
    // of a `LocalAlloc` pointer.
    unsafe {
        LocalFree(new_dacl as HLOCAL);
    }
    if error != ERROR_SUCCESS {
        return Err(ConfinementError::AclUnavailable);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_text(state: &CapabilityState) -> String {
        let mut text = String::new();
        text.push_str(CAPABILITY_STATE_HEADER);
        text.push('\n');
        text.push_str(&format!(
            "sid {:08x} {:08x} {:08x}\n",
            state.sid[0], state.sid[1], state.sid[2]
        ));
        for root in &state.roots {
            text.push_str(if root.granted { "granted " } else { "pending " });
            text.push_str(&encode_path_hex(&root.path));
            text.push('\n');
        }
        text
    }

    #[test]
    fn capability_state_round_trips_paths_and_flags() {
        let state = CapabilityState {
            sid: [CAPABILITY_SID_MAGIC, 0x1234_5678, 0x9abc_def0],
            roots: vec![
                LedgerRoot {
                    path: PathBuf::from(r"C:\work\project"),
                    granted: true,
                },
                LedgerRoot {
                    path: PathBuf::from(r"C:\work\other"),
                    granted: false,
                },
            ],
        };
        let parsed = parse_capability_state(state_text(&state).as_bytes()).unwrap();
        assert_eq!(parsed, state);
    }

    #[test]
    fn capability_state_rejects_corruption() {
        assert_eq!(
            parse_capability_state(b"garbage").unwrap_err(),
            ConfinementError::AclUnavailable
        );
        let header = format!("{CAPABILITY_STATE_HEADER}\n");
        assert_eq!(
            parse_capability_state(format!("{header}sid 00000000 00000001 00000002\n").as_bytes())
                .unwrap_err(),
            ConfinementError::AclUnavailable
        );
        assert_eq!(
            parse_capability_state(
                format!("{header}sid 43475535 00000001 00000002\ngranted zz\n").as_bytes()
            )
            .unwrap_err(),
            ConfinementError::AclUnavailable
        );
        assert_eq!(
            parse_capability_state(
                format!("{header}sid 43475535 00000001 00000002\nbogus 00\n").as_bytes()
            )
            .unwrap_err(),
            ConfinementError::AclUnavailable
        );
        assert_eq!(
            parse_capability_state(
                format!(
                    "{header}sid 43475535 00000001 00000002\ngranted {}\n",
                    encode_path_hex(Path::new(r"C:\work\..\escape"))
                )
                .as_bytes()
            )
            .unwrap_err(),
            ConfinementError::AclUnavailable
        );
    }

    #[test]
    fn same_root_is_case_insensitive_and_decoding_rejects_trailing_separators() {
        assert!(same_root(
            Path::new(r"C:\work\project"),
            Path::new(r"c:\WORK\Project")
        ));
        assert!(!same_root(
            Path::new(r"C:\work\project"),
            Path::new(r"C:\work\other")
        ));
        let header = format!(
            "{CAPABILITY_STATE_HEADER}
sid 43475535 00000001 00000002
"
        );
        assert_eq!(
            parse_capability_state(
                format!(
                    "{header}granted {}
",
                    encode_path_hex(Path::new(r"C:\work\project\"))
                )
                .as_bytes()
            )
            .unwrap_err(),
            ConfinementError::AclUnavailable
        );
        assert_eq!(
            parse_capability_state(
                format!(
                    "{header}granted {}
granted {}
",
                    encode_path_hex(Path::new(r"C:\work\project")),
                    encode_path_hex(Path::new(r"c:\WORK\Project"))
                )
                .as_bytes()
            )
            .unwrap_err(),
            ConfinementError::AclUnavailable
        );
    }

    #[test]
    fn new_capability_sids_are_random_and_tagged() {
        let first = new_capability_sid().unwrap();
        let second = new_capability_sid().unwrap();
        assert_eq!(first[0], CAPABILITY_SID_MAGIC);
        assert_eq!(second[0], CAPABILITY_SID_MAGIC);
        assert!(first[1] != 0 || first[2] != 0);
        assert_ne!(first, second);
    }
}
