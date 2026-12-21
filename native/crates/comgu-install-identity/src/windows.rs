use super::{
    ObservationError,
    evidence::{ObjectFacts, Objects, verify},
};
use std::{
    ffi::c_void,
    mem::{offset_of, size_of, size_of_val},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{ERROR_SUCCESS, GetHandleInformation, HANDLE_FLAG_INHERIT, LocalFree},
    Security::{
        Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
        EqualSid, GetTokenInformation, IsValidSid, OWNER_SECURITY_INFORMATION, PSID, SID,
        TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO, FILE_ID_INFO,
        FILE_STANDARD_INFO, FILE_TYPE_DISK, FileAttributeTagInfo, FileBasicInfo, FileIdInfo,
        FileStandardInfo, GetFileInformationByHandleEx, GetFileType,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

/// Retains the same three owned objects for the lifetime of an observation.
/// No path reopening, byte reads, writes, handle export or privilege changes.
pub struct HeldInstallObjects {
    handles: [OwnedHandle; 3],
    original: Objects,
}

impl HeldInstallObjects {
    /// The caller must be the trusted same-account native installer host. It
    /// must independently establish a supported local filesystem, correct
    /// no-reparse component resolution, ordinary unnamed executable stream,
    /// parent/child relationship, access and share mode, and transaction scope.
    /// Do not consume client-supplied handles or turn this into a path API.
    /// Owner SID means current process token's account, not a DACL/grant,
    /// pathname binding, absence of other opens, or permission to replace.
    pub fn observe(
        parent: OwnedHandle,
        directory: OwnedHandle,
        program: OwnedHandle,
    ) -> Result<Self, ObservationError> {
        let handles = [parent, directory, program];
        let original = inspect(&handles, None)?;
        Ok(Self { handles, original })
    }

    /// Compare two path-free metadata sweeps against the initial sweeps,
    /// while keeping every object held. A match is not atomic, does not pin a
    /// directory entry/name, and cannot detect all intervening changes.
    pub fn reobserve(&self) -> Result<(), ObservationError> {
        inspect(&self.handles, Some(&self.original))?;
        Ok(())
    }
}

fn inspect(
    handles: &[OwnedHandle; 3],
    expected: Option<&Objects>,
) -> Result<Objects, ObservationError> {
    with_current_user_sid(|sid| {
        let observe_all = || {
            Ok::<Objects, ObservationError>([
                observe_one(&handles[0], sid)?,
                observe_one(&handles[1], sid)?,
                observe_one(&handles[2], sid)?,
            ])
        };
        let before = observe_all()?;
        let after = observe_all()?;
        verify(&before, &after, expected)?;
        Ok(after)
    })
}

fn observe_one(object: &OwnedHandle, sid: PSID) -> Result<ObjectFacts, ObservationError> {
    let handle = object.as_raw_handle();
    // Each class is paired with its exact pinned SDK type, not caller input.
    macro_rules! query {
        ($class:ident, $value:ident) => {{
            let mut output = $value::default();
            // SAFETY: object owns a live handle and the matched fixed-size
            // output is writable/aligned for this Win32 information class.
            if unsafe {
                GetFileInformationByHandleEx(
                    handle,
                    $class,
                    (&raw mut output).cast(),
                    size_of::<$value>() as u32,
                )
            } == 0
            {
                return Err(ObservationError::Unavailable);
            }
            output
        }};
    }
    let mut flags = 0;
    // SAFETY: handle is held alive and flags is a writable DWORD.
    if unsafe { GetHandleInformation(handle, &mut flags) } == 0 {
        return Err(ObservationError::Unavailable);
    }
    if flags & HANDLE_FLAG_INHERIT != 0 {
        return Err(ObservationError::Ineligible);
    }
    // SAFETY: borrowed for this call from the live owned handle above.
    let file_type = unsafe { GetFileType(handle) };
    match file_type {
        FILE_TYPE_DISK => {}
        0 => return Err(ObservationError::Unavailable),
        _ => return Err(ObservationError::Ineligible),
    }

    let attr = query!(FileAttributeTagInfo, FILE_ATTRIBUTE_TAG_INFO);
    let info = query!(FileStandardInfo, FILE_STANDARD_INFO);
    let basic = query!(FileBasicInfo, FILE_BASIC_INFO);
    let id = query!(FileIdInfo, FILE_ID_INFO);
    let is_directory = attr.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0;

    Ok(ObjectFacts {
        volume: id.VolumeSerialNumber,
        id: id.FileId.Identifier,
        attributes: attr.FileAttributes,
        directory: info.Directory,
        attributes_consistent: info.Directory == is_directory
            && attr.FileAttributes == basic.FileAttributes,
        reparse_or_special: attr.ReparseTag != 0
            || attr.FileAttributes
                & (FILE_ATTRIBUTE_DEVICE | FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_REPARSE_POINT)
                != 0,
        owner_matches: same_owner(object, sid)?,
        delete_pending: info.DeletePending,
        links: info.NumberOfLinks,
        size: info.EndOfFile,
        created: basic.CreationTime,
        written: basic.LastWriteTime,
        changed: basic.ChangeTime,
    })
}

struct LocalAllocation(*mut c_void);
impl Drop for LocalAllocation {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: sole ownership of the Win32 security descriptor.
            unsafe { LocalFree(self.0) };
        }
    }
}

fn same_owner(object: &OwnedHandle, sid: PSID) -> Result<bool, ObservationError> {
    let mut owner = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: object owns the handle, the out pointers are aligned/writable,
    // and the returned owner is read only while its descriptor is held.
    let status = unsafe {
        GetSecurityInfo(
            object.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(ObservationError::Unavailable);
    }
    let _descriptor = LocalAllocation(descriptor);
    if owner.is_null() || descriptor.is_null() {
        return Err(ObservationError::Unavailable);
    }
    // SAFETY: both SIDs were returned in live query buffers owned by this call
    // chain and are read only for validation and comparison.
    unsafe {
        if IsValidSid(owner) == 0 {
            return Err(ObservationError::Unavailable);
        }
        Ok(EqualSid(sid, owner) != 0)
    }
}

fn with_current_user_sid<T>(
    use_sid: impl FnOnce(PSID) -> Result<T, ObservationError>,
) -> Result<T, ObservationError> {
    let mut token = null_mut();
    // SAFETY: the process pseudo-handle is current and out storage lives here.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0
        || token.is_null()
    {
        return Err(ObservationError::Unavailable);
    }
    // SAFETY: on success Win32 transferred a new query-only token handle.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut buffer = [0usize; 64];
    let mut used = 0u32;
    // SAFETY: buffer is native-aligned/writable with the stated size; the
    // token handle remains live for the complete query.
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut used,
        )
    } == 0
        || (used as usize) < size_of::<TOKEN_USER>()
        || (used as usize) > size_of_val(&buffer)
    {
        return Err(ObservationError::Unavailable);
    }
    // SAFETY: successful TokenUser query initialized this header and a
    // pointer into buffer, which lives until the callback is finished.
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let offset = (sid as usize)
        .checked_sub(buffer.as_ptr() as usize)
        .filter(|&offset| offset >= size_of::<TOKEN_USER>())
        .ok_or(ObservationError::Unavailable)?;
    let available = (used as usize)
        .checked_sub(offset)
        .ok_or(ObservationError::Unavailable)?;
    let header_bytes = offset_of!(SID, SubAuthority);
    if available < header_bytes || !sid.cast::<SID>().is_aligned() {
        return Err(ObservationError::Unavailable);
    }
    // SAFETY: the fixed SID header and its alignment were checked above.
    let count = unsafe {
        sid.cast::<u8>()
            .add(offset_of!(SID, SubAuthorityCount))
            .read()
    };
    if count > 15 || header_bytes + usize::from(count) * size_of::<u32>() > available {
        return Err(ObservationError::Unavailable);
    }
    // SAFETY: the complete variable-length SID is inside the live buffer.
    if unsafe { IsValidSid(sid) } == 0 {
        return Err(ObservationError::Unavailable);
    }
    use_sid(sid)
}

#[cfg(test)]
#[test]
fn links_observer_without_querying_an_object() {
    // Preserve native references through link without opening handles or
    // calling either method. This is not a Win32 runtime test.
    type Observe =
        fn(OwnedHandle, OwnedHandle, OwnedHandle) -> Result<HeldInstallObjects, ObservationError>;
    type Reobserve = fn(&HeldInstallObjects) -> Result<(), ObservationError>;
    let _ = std::hint::black_box(HeldInstallObjects::observe as Observe);
    let _ = std::hint::black_box(HeldInstallObjects::reobserve as Reobserve);
}
