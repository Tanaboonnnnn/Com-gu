//! Read-only preliminary facts for a future explicitly approved foreground flow.

use crate::policy::AccountSid;
use std::{
    mem::{size_of, size_of_val},
    os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
    slice,
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_NO_TOKEN, GetLastError, HANDLE, INVALID_HANDLE_VALUE, LUID, S_OK},
        Security::{
            GetTokenInformation, TOKEN_ELEVATION, TOKEN_INFORMATION_CLASS, TOKEN_QUERY,
            TOKEN_STATISTICS, TOKEN_USER, TokenElevation, TokenPrimary, TokenSessionId,
            TokenStatistics, TokenUser,
        },
        System::{
            Com::CoTaskMemFree,
            Threading::{GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken},
        },
        UI::Shell::{
            FOLDERID_LocalAppData, FOLDERID_RoamingAppData, GetUserProfileDirectoryW,
            KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath,
        },
    },
    core::{GUID, PWSTR},
};

const MAX_PATH_UNITS: usize = 4096;
const SID_HEADER_BYTES: usize = 8;

/// A one-shot permission for the foreground coordinator to query observations.
///
/// There is no current issuer. This grants neither opening these directories
/// nor creating a profile. A cache, argument, renderer action, token, task,
/// or service can never construct it by supplying a claim to this crate.
///
/// ```compile_fail
/// use comgu_windows_owner_fs::ApprovedForegroundEvidenceRead;
/// let _ = ApprovedForegroundEvidenceRead { _private: () };
/// ```
pub struct ApprovedForegroundEvidenceRead {
    _private: (),
}

/// An exact, scoped account/folder observation, not a grant or a directory.
///
/// No raw paths, SID or handle are exported. In particular the two Shell
/// roles do not prove existence, filesystem identity, disjointness, active
/// foreground consent, or old-owner quiescence. A later local binder must
/// requalify the account and both physical anchors without deriving authority
/// from this snapshot alone.
pub struct ForegroundFolderEvidence {
    _subject: Subject,
    _local_candidate: Box<[u16]>,
    _roaming_candidate: Box<[u16]>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForegroundFolderRefusal {
    Unavailable,
    UnqualifiedSubject,
    SubjectChanged,
    UnsupportedFolderShape,
}

#[derive(Eq, PartialEq)]
struct AccountStamp {
    token: (u32, i32),
    logon: (u32, i32),
    modified: (u32, i32),
    session: u32,
}

pub(super) struct Subject {
    query_only: OwnedHandle,
    stamp: AccountStamp,
    sid: AccountSid,
}

impl Subject {
    pub(super) fn session_id(&self) -> u32 {
        self.stamp.session
    }

    pub(super) fn user_profile_path(&self) -> Result<Box<[u16]>, ForegroundFolderRefusal> {
        let mut path = [0_u16; MAX_PATH_UNITS];
        let mut size = path.len() as u32;
        let token = self.query_only.as_raw_handle();
        // SAFETY: this is the original held TOKEN_QUERY subject; the fixed
        // buffer and output count remain live. No environment or file opened.
        let observed = unsafe { GetUserProfileDirectoryW(token, path.as_mut_ptr(), &mut size) };
        if observed == 0 {
            return Err(ForegroundFolderRefusal::Unavailable);
        }
        let Some(end) = (size as usize).checked_sub(1) else {
            return Err(ForegroundFolderRefusal::UnsupportedFolderShape);
        };
        if end == 0 || path.get(end) != Some(&0) || path[..end].contains(&0) {
            return Err(ForegroundFolderRefusal::UnsupportedFolderShape);
        }
        Ok(path[..end].into())
    }

    pub(super) fn same_observation(&self, other: &Self) -> Result<bool, ForegroundFolderRefusal> {
        Ok(self.stamp == other.stamp && sid_bytes(&self.sid)? == sid_bytes(&other.sid)?)
    }

    pub(super) fn copy_account(&self) -> Result<AccountSid, ForegroundFolderRefusal> {
        AccountSid::from_observed_bytes(sid_bytes(&self.sid)?)
            .map_err(|_| ForegroundFolderRefusal::UnqualifiedSubject)
    }
}

/// Observe the current process account around two read-only Shell lookups.
///
/// Never opens a user directory or talks to an existing owner. No partial
/// result is issued, and no selector, lease, launcher or migration starts.
pub fn observe_foreground_folders(
    _approval: ApprovedForegroundEvidenceRead,
) -> Result<ForegroundFolderEvidence, ForegroundFolderRefusal> {
    let before = subject()?;
    let local = folder(&FOLDERID_LocalAppData)?;
    let roaming = folder(&FOLDERID_RoamingAppData)?;
    let after = subject()?;
    if before.stamp != after.stamp || sid_bytes(&before.sid)? != sid_bytes(&after.sid)? {
        return Err(ForegroundFolderRefusal::SubjectChanged);
    }
    Ok(ForegroundFolderEvidence {
        _subject: after,
        _local_candidate: local,
        _roaming_candidate: roaming,
    })
}

fn sid_bytes(sid: &AccountSid) -> Result<&[u8], ForegroundFolderRefusal> {
    sid.checked_bytes()
        .map_err(|_| ForegroundFolderRefusal::UnqualifiedSubject)
}

fn stamp_part(value: LUID) -> (u32, i32) {
    (value.LowPart, value.HighPart)
}

pub(super) fn subject() -> Result<Subject, ForegroundFolderRefusal> {
    require_no_thread_token()?;
    // SAFETY: this pseudo-handle denotes only the current process.
    let current = unsafe { GetCurrentProcess() };
    let result = query_primary_subject(current)?;
    require_no_thread_token()?;
    Ok(result)
}

// This checks a retained process object passed by the owning launcher, never
// an ambient PID. A child can have a different token ID and ModifiedId; the
// actual user, logon, seat and ordinary primary token must agree instead.
pub(super) fn verify_local_child_subject(
    owner: &Subject,
    child: BorrowedHandle<'_>,
) -> Result<(), ForegroundFolderRefusal> {
    require_no_thread_token()?;
    let observed = query_primary_subject(child.as_raw_handle())?;
    require_no_thread_token()?;
    if owner.stamp.logon != observed.stamp.logon
        || owner.stamp.session != observed.stamp.session
        || sid_bytes(&owner.sid)? != sid_bytes(&observed.sid)?
    {
        return Err(ForegroundFolderRefusal::SubjectChanged);
    }
    Ok(())
}

fn query_primary_subject(process: HANDLE) -> Result<Subject, ForegroundFolderRefusal> {
    let mut raw = null_mut();
    // SAFETY: both callers keep the documented process object live. The
    // local out slot may receive only a new explicitly TOKEN_QUERY handle.
    let ok = unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut raw) };
    if ok == 0 {
        return Err(ForegroundFolderRefusal::Unavailable);
    }
    // SAFETY: this is the documented successful transferred token output.
    let handle = unsafe { own_successful_token(raw)? };
    let stats: TOKEN_STATISTICS = fixed_token_information(&handle)?;
    let elevation: TOKEN_ELEVATION = fixed_token_information(&handle)?;
    let session: u32 = fixed_token_information(&handle)?;
    if stats.TokenType != TokenPrimary || elevation.TokenIsElevated != 0 || session == 0 {
        return Err(ForegroundFolderRefusal::UnqualifiedSubject);
    }
    let sid = token_sid(&handle)?;
    Ok(Subject {
        query_only: handle,
        stamp: AccountStamp {
            token: stamp_part(stats.TokenId),
            logon: stamp_part(stats.AuthenticationId),
            modified: stamp_part(stats.ModifiedId),
            session,
        },
        sid,
    })
}

fn require_no_thread_token() -> Result<(), ForegroundFolderRefusal> {
    let mut raw = null_mut();
    // SAFETY: current-thread pseudo-handle and writable token out slot.
    // OpenAsSelf changes only the access-check context for this TOKEN_QUERY
    // probe. It does not impersonate a user or create an identity.
    let ok = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut raw) };
    if ok != 0 {
        // SAFETY: only successful Win32 calls transfer this token handle.
        let handle = unsafe { own_successful_token(raw)? };
        drop(handle);
        return Err(ForegroundFolderRefusal::UnqualifiedSubject);
    }
    // SAFETY: retrieve the failed call's error immediately on this thread.
    if unsafe { GetLastError() } != ERROR_NO_TOKEN {
        return Err(ForegroundFolderRefusal::Unavailable);
    }
    Ok(())
}

/// raw must be the out handle transferred by a documented successful open.
unsafe fn own_successful_token(raw: HANDLE) -> Result<OwnedHandle, ForegroundFolderRefusal> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(ForegroundFolderRefusal::Unavailable);
    }
    // SAFETY: called only for a live returned owned token, never a pseudo-handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

trait FixedTokenInfo: Default {
    const CLASS: TOKEN_INFORMATION_CLASS;
}

impl FixedTokenInfo for TOKEN_STATISTICS {
    const CLASS: TOKEN_INFORMATION_CLASS = TokenStatistics;
}

impl FixedTokenInfo for TOKEN_ELEVATION {
    const CLASS: TOKEN_INFORMATION_CLASS = TokenElevation;
}

impl FixedTokenInfo for u32 {
    const CLASS: TOKEN_INFORMATION_CLASS = TokenSessionId;
}

fn fixed_token_information<T: FixedTokenInfo>(
    handle: &OwnedHandle,
) -> Result<T, ForegroundFolderRefusal> {
    let mut info = T::default();
    let mut used = 0;
    // SAFETY: internal trait impls bind each Windows call to the exact output
    // shape. Both output slots and the query-only token are live.
    let ok = unsafe {
        GetTokenInformation(
            handle.as_raw_handle(),
            T::CLASS,
            (&mut info as *mut T).cast(),
            size_of::<T>() as u32,
            &mut used,
        )
    };
    if ok == 0 || used as usize != size_of::<T>() {
        return Err(ForegroundFolderRefusal::Unavailable);
    }
    Ok(info)
}

/// Test-only account observation for a disposable private file fixture. This
/// deliberately does not issue an ordinary installed-profile Subject.
#[cfg(test)]
pub(super) fn fixture_account() -> Result<AccountSid, ForegroundFolderRefusal> {
    let mut raw = null_mut();
    // SAFETY: query-only current process token and writable out handle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0 {
        return Err(ForegroundFolderRefusal::Unavailable);
    }
    let handle = unsafe { own_successful_token(raw)? };
    token_sid(&handle)
}

fn token_sid(handle: &OwnedHandle) -> Result<AccountSid, ForegroundFolderRefusal> {
    let mut storage = [0usize; 64];
    let mut used = 0;
    // SAFETY: native-aligned initialized storage and length are writable.
    let ok = unsafe {
        GetTokenInformation(
            handle.as_raw_handle(),
            TokenUser,
            storage.as_mut_ptr().cast(),
            size_of_val(&storage) as u32,
            &mut used,
        )
    };
    let used = used as usize;
    if ok == 0 || !(size_of::<TOKEN_USER>()..=size_of_val(&storage)).contains(&used) {
        return Err(ForegroundFolderRefusal::Unavailable);
    }
    // SAFETY: the reported extent contains one complete aligned TOKEN_USER.
    // Read the pointer only, not the SID to which it refers.
    let raw = unsafe { (*storage.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let offset = raw
        .addr()
        .checked_sub(storage.as_ptr().addr())
        .ok_or(ForegroundFolderRefusal::UnqualifiedSubject)?;
    if raw.is_null() || !raw.cast::<u32>().is_aligned() || offset < size_of::<TOKEN_USER>() {
        return Err(ForegroundFolderRefusal::UnqualifiedSubject);
    }
    // SAFETY: only the initialized backing array is viewed, bounded by the
    // verified Windows length. Never dereference the returned SID pointer.
    let bytes = unsafe { slice::from_raw_parts(storage.as_ptr().cast::<u8>(), used) };
    let candidate = bytes
        .get(offset..)
        .ok_or(ForegroundFolderRefusal::UnqualifiedSubject)?;
    if candidate.len() < SID_HEADER_BYTES || candidate[1] > 15 {
        return Err(ForegroundFolderRefusal::UnqualifiedSubject);
    }
    let end = SID_HEADER_BYTES + 4 * usize::from(candidate[1]);
    let sid = candidate
        .get(..end)
        .ok_or(ForegroundFolderRefusal::UnqualifiedSubject)?;
    let account = AccountSid::from_observed_bytes(sid);
    account.map_err(|_| ForegroundFolderRefusal::UnqualifiedSubject)
}

struct ShellAllocation(PWSTR);

impl Drop for ShellAllocation {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Shell documents CoTaskMemFree for this output on both
            // success and failure.
            unsafe { CoTaskMemFree(self.0.cast()) };
        }
    }
}

pub(super) fn folder(role: &GUID) -> Result<Box<[u16]>, ForegroundFolderRefusal> {
    folder_at(role, false)
}

pub(super) fn default_folder(role: &GUID) -> Result<Box<[u16]>, ForegroundFolderRefusal> {
    folder_at(role, true)
}

fn folder_at(role: &GUID, default_location: bool) -> Result<Box<[u16]>, ForegroundFolderRefusal> {
    let mut returned = null_mut();
    // SAFETY: the two internal role constants and the out slot are valid.
    // NULL chooses the current user, with no impersonation token. Verify
    // or create no directory, and never fall back to an ambient path.
    let mut flags = KF_FLAG_DONT_VERIFY as u32;
    if default_location {
        flags |= windows_sys::Win32::UI::Shell::KF_FLAG_DEFAULT_PATH as u32;
    }
    let result = unsafe { SHGetKnownFolderPath(role, flags, null_mut(), &mut returned) };
    let allocation = ShellAllocation(returned);
    if result != S_OK || allocation.0.is_null() || !allocation.0.is_aligned() {
        return Err(ForegroundFolderRefusal::Unavailable);
    }
    let mut copied = Vec::with_capacity(128);
    for i in 0..=MAX_PATH_UNITS {
        // SAFETY: on success Shell supplies a NUL-terminated UTF-16 array.
        // Stop at its first terminator; never read a subsequent element.
        let unit = unsafe { allocation.0.add(i).read() };
        if unit == 0 {
            if drive_candidate(&copied) {
                return Ok(copied.into_boxed_slice());
            }
            return Err(ForegroundFolderRefusal::UnsupportedFolderShape);
        }
        if i == MAX_PATH_UNITS {
            break;
        }
        copied.push(unit);
    }
    Err(ForegroundFolderRefusal::UnsupportedFolderShape)
}

fn drive_candidate(units: &[u16]) -> bool {
    units.len() > 3
        && u8::try_from(units[0]).is_ok_and(|byte| byte.is_ascii_alphabetic())
        && units[1] == u16::from(b':')
        && units[2] == u16::from(b'\\')
        && units[3] != u16::from(b'\\')
}

#[cfg(test)]
#[test]
fn only_drive_shaped_shell_observations_advance_to_future_binding() {
    let candidate: Vec<u16> = r"C:\Users\Synthetic\AppData\Local".encode_utf16().collect();
    assert!(drive_candidate(&candidate));
    for unsupported in [r"C:\", r"\\server\share", r"\\?\C:\Users", r"C:relative"] {
        let units: Vec<u16> = unsupported.encode_utf16().collect();
        assert!(!drive_candidate(&units));
    }
}
