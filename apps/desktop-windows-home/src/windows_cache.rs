//! A fresh Windows WebView working directory, not a ComGu or browser profile import.
use std::{
    ffi::{OsStr, c_void},
    fmt::Write,
    fs::{self, File},
    io,
    mem::{offset_of, size_of, size_of_val},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::null_mut,
    slice,
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, HANDLE, LocalFree,
    },
    Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
        ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SE_FILE_OBJECT,
    },
    Security::{
        DACL_SECURITY_INFORMATION, EqualSid, GetSecurityDescriptorOwner, GetTokenInformation,
        IsValidSid, OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, SID, TOKEN_QUERY,
        TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        CreateDirectoryW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW,
    },
    System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
        RegCloseKey, RegOpenKeyExW,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

const ACL: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;OW)";
const ACCESS_ATTRIBUTES: u32 = 0x0080; // FILE_READ_ATTRIBUTES
const ACCESS_SECURITY: u32 = 0x0002_0000; // READ_CONTROL
const DRIVE_FIXED: u32 = 3;

pub struct PrivateWebCache {
    path: PathBuf,
    // Do not release ancestor/leaf no-delete handles before the app ends.
    _held_directories: Vec<File>,
}

impl PrivateWebCache {
    pub fn create(os_cache_base: &Path) -> io::Result<Self> {
        crate::origin::after_webview_prerequisites(
            || {
                let allowed = no_webview_overrides();
                if !allowed {
                    report_refusal("WEBVIEW_OVERRIDE_CHECK_REFUSED");
                }
                allowed
            },
            || {
                let available = tauri::webview_version().is_ok();
                if !available {
                    report_refusal("WEBVIEW_RUNTIME_UNAVAILABLE");
                }
                available
            },
            || Self::create_after_prerequisites(os_cache_base),
        )
    }

    fn create_after_prerequisites(os_cache_base: &Path) -> io::Result<Self> {
        // Use the OS-known LocalAppData result only; do not take TEMP or a caller path.
        // No existing application directory is opened. Only a new subdirectory of
        // the standard cache/Temp base acts as this WebView instance's data root.
        let parent = os_cache_base.join("Temp");
        let mut held = observe(
            hold_normal_local_ancestry(&parent),
            "CACHE_ANCESTRY_REFUSED",
        )?;
        let mut nonce = [0u8; 16];
        observe(
            getrandom::fill(&mut nonce).map_err(|_| denied()),
            "CACHE_NONCE_FAILED",
        )?;
        let mut name = String::from("ComGu-native-home-");
        for b in nonce {
            write!(&mut name, "{b:02x}").map_err(|_| denied())?;
        }
        let path = parent.join(name);
        let path_wide = observe(terminated(path.as_os_str()), "CACHE_PATH_REFUSED")?;
        // An elevated token may default the owner to an administrative
        // group. Explicitly provide this process's exact TokenUser SID at
        // creation, never take ownership of an existing filesystem object.
        let acl = observe(cache_descriptor(), "CACHE_ACL_DESCRIPTOR_REFUSED")?;
        observe(
            create_fresh_directory(&path_wide, &acl),
            "CACHE_CREATE_REFUSED",
        )?;
        let leaf = observe(
            hold_directory(&path, ACCESS_ATTRIBUTES | ACCESS_SECURITY),
            "CACHE_LEAF_OPEN_REFUSED",
        )?;
        // No trust in the path alone: check the opened leaf's actual owner, exact
        // protected DACL and emptiness before naming it to WebView2.
        observe(
            verify_fresh_leaf(&leaf, &acl),
            "CACHE_IDENTITY_OR_ACL_REFUSED",
        )?;
        observe(
            fs::read_dir(&path)
                .map_err(|_| denied())
                .and_then(|mut entries| require(entries.next().is_none())),
            "CACHE_NOT_EMPTY_OR_UNREADABLE",
        )?;
        held.push(leaf);
        Ok(Self {
            path,
            _held_directories: held,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

// Only fixed stage identifiers are emitted. Paths, SIDs, ACLs, registry
// values and underlying errors are never logged; a broken stderr must not
// alter admission or prevent the same fail-closed result.
pub(crate) fn report_refusal(stage: &'static str) {
    use std::io::Write as _;
    let _ = writeln!(io::stderr().lock(), "COMGU_STARTUP_REFUSED:{stage}");
}

fn observe<T>(result: io::Result<T>, stage: &'static str) -> io::Result<T> {
    result.inspect_err(|_| report_refusal(stage))
}

fn denied() -> io::Error {
    io::Error::other("Local Home cache unavailable")
}
fn require(ok: bool) -> io::Result<()> {
    if ok { Ok(()) } else { Err(denied()) }
}
fn terminated(s: &OsStr) -> io::Result<Vec<u16>> {
    let mut u: Vec<_> = s.encode_wide().collect();
    require(!u.is_empty() && u.len() < 260 && !u.contains(&0))?;
    u.push(0);
    Ok(u)
}

fn hold_normal_local_ancestry(parent: &Path) -> io::Result<Vec<File>> {
    let mut parts = parent.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(denied());
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return Err(denied());
    };
    let Some(Component::RootDir) = parts.next() else {
        return Err(denied());
    };
    let drive = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: three ASCII path code units and a terminating zero.
    require(unsafe { GetDriveTypeW(drive.as_ptr()) } == DRIVE_FIXED)?;
    let mut cur = PathBuf::from(prefix.as_os_str());
    cur.push(OsStr::new("\\"));
    let mut held = vec![hold_directory(&cur, ACCESS_ATTRIBUTES)?];
    for part in parts {
        let Component::Normal(name) = part else {
            return Err(denied());
        };
        require(regular_component(name))?;
        cur.push(name);
        held.push(hold_directory(&cur, ACCESS_ATTRIBUTES)?);
    }
    // Reject alternate spellings that Path::components normalized away.
    require(
        cur.as_os_str()
            .encode_wide()
            .eq(parent.as_os_str().encode_wide()),
    )?;
    Ok(held)
}

fn regular_component(name: &OsStr) -> bool {
    let Some(s) = name.to_str() else { return false };
    if s.is_empty()
        || s.ends_with(['.', ' '])
        || s.chars()
            .any(|ch| ch.is_control() || ":*?\"<>|/\\".contains(ch))
    {
        return false;
    }
    let upper = s.split('.').next().unwrap_or_default().to_ascii_uppercase();
    !matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

fn hold_directory(path: &Path, access: u32) -> io::Result<File> {
    let dir = fs::OpenOptions::new()
        .access_mode(access)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE) // deliberately omit delete sharing
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| denied())?;
    let meta = dir.metadata().map_err(|_| denied())?;
    require(meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)?;
    Ok(dir)
}

struct LocalAllocation(*mut c_void);
impl Drop for LocalAllocation {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: allocation returned by an API documented to use LocalFree.
            unsafe { LocalFree(self.0) };
        }
    }
}
struct Token(HANDLE);
impl Drop for Token {
    fn drop(&mut self) {
        // SAFETY: sole owned query-only handle from OpenProcessToken.
        unsafe { CloseHandle(self.0) };
    }
}

/// Bind the descriptor to the actual process user, rather than the
/// potentially group-valued default owner of its primary access token.
fn cache_descriptor() -> io::Result<LocalAllocation> {
    with_current_user_sid(|sid| {
        let mut result = null_mut::<u16>();
        // SAFETY: the caller keeps the validated, aligned token SID alive
        // through conversion. The API returns a NUL-terminated allocation.
        let ok = unsafe { ConvertSidToStringSidW(sid, &mut result) };
        let _allocated = LocalAllocation(result.cast());
        require(ok != 0 && !result.is_null())?;
        let mut units = Vec::new();
        for offset in 0..192 {
            // SAFETY: successful ConvertSidToStringSidW returns a complete
            // terminated UTF-16 string. Maximum: "S-1-" (4) + authority
            // (15 digits) + 15 × (dash + 10-digit subauthority) = 184
            // UTF-16 units, plus NUL = 185 <= 192. Stop at the first NUL.
            let unit = unsafe { *result.add(offset) };
            if unit == 0 {
                let text = String::from_utf16(&units).map_err(|_| denied())?;
                let sddl = terminated(OsStr::new(&explicit_owner_sddl(&text)?))?;
                let descriptor = convert_sddl(&sddl)?;
                let mut parsed_owner = null_mut();
                let mut defaulted = 1;
                // SAFETY: a Win32-parsed descriptor, live token SID and
                // writable owner/defaulted outputs. No on-disk ACL is edited.
                require(unsafe {
                    GetSecurityDescriptorOwner(descriptor.0, &mut parsed_owner, &mut defaulted) != 0
                        && defaulted == 0
                        && !parsed_owner.is_null()
                        && IsValidSid(parsed_owner) != 0
                        && EqualSid(sid, parsed_owner) != 0
                })?;
                return Ok(descriptor);
            }
            units.push(unit);
        }
        Err(denied())
    })
}

fn explicit_owner_sddl(sid: &str) -> io::Result<String> {
    // Only the canonical numeric SID form can enter this fixed SDDL template.
    // Even a malformed API result cannot insert an ACL or alternate owner.
    let remainder = sid.strip_prefix("S-1-").ok_or_else(denied)?;
    let mut fields = remainder.split('-');
    let numeric = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let authority = fields.next().ok_or_else(denied)?;
    require(numeric(authority) && authority.parse::<u64>().is_ok_and(|v| v < (1u64 << 48)))?;
    let mut count = 0;
    for field in fields {
        require(numeric(field) && field.parse::<u32>().is_ok())?;
        count += 1;
        require(count <= 15)?;
    }
    require(count > 0)?;
    Ok(format!("O:{sid}{ACL}"))
}

fn convert_sddl(terminated_sddl: &[u16]) -> io::Result<LocalAllocation> {
    let mut raw = null_mut();
    // SAFETY: the call-local SDDL is NUL-terminated, and the descriptor out
    // pointer is writable. A successful allocation is freed with LocalFree.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            terminated_sddl.as_ptr(),
            1,
            &mut raw,
            null_mut(),
        )
    };
    let descriptor = LocalAllocation(raw);
    require(ok != 0 && !descriptor.0.is_null())?;
    Ok(descriptor)
}

fn create_fresh_directory(path_wide: &[u16], descriptor: &LocalAllocation) -> io::Result<()> {
    let attrs = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    // SAFETY: caller provides a bounded, terminated new path and the live
    // descriptor with exact TokenUser owner and protected owner/SYSTEM DACL.
    // CreateDirectoryW fails if the leaf exists; never adopt or modify it.
    require(unsafe { CreateDirectoryW(path_wide.as_ptr(), &attrs) } != 0)
}

fn verify_fresh_leaf(dir: &File, expected_acl: &LocalAllocation) -> io::Result<()> {
    let mut owner = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: the held Win32 file handle is valid and out pointers are writable.
    // GetSecurityInfo owns the descriptor allocation that also contains owner.
    let result = unsafe {
        GetSecurityInfo(
            dir.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        )
    };
    let descriptor = LocalAllocation(descriptor);
    require(result == ERROR_SUCCESS && !owner.is_null() && !descriptor.0.is_null())?;
    observe(
        with_current_user_sid(|sid| {
            // SAFETY: exact current-user SID and actual owner are held by their
            // live validated token buffer/security descriptor respectively.
            require(unsafe { IsValidSid(owner) != 0 && EqualSid(sid, owner) != 0 })
        }),
        "CACHE_OWNER_MISMATCH",
    )?;
    observe(
        require(canonical_dacl(&descriptor)? == canonical_dacl(expected_acl)?),
        "CACHE_DACL_MISMATCH",
    )
}

fn with_current_user_sid<T>(inspect: impl FnOnce(PSID) -> io::Result<T>) -> io::Result<T> {
    let mut token = null_mut();
    // SAFETY: GetCurrentProcess returns the current-process pseudo-handle and the
    // out-pointer can receive a query-only token.
    require(
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } != 0
            && !token.is_null(),
    )?;
    let token = Token(token);
    let mut user_buffer = [0usize; 256];
    let mut len = 0u32;
    // SAFETY: the buffer is writable and has native pointer alignment.
    require(
        unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                user_buffer.as_mut_ptr().cast(),
                size_of_val(&user_buffer) as u32,
                &mut len,
            )
        } != 0,
    )?;
    let used = len as usize;
    require((size_of::<TOKEN_USER>()..=size_of_val(&user_buffer)).contains(&used))?;
    // SAFETY: the successful read initialized a complete aligned TOKEN_USER.
    // The SID pointer is not dereferenced here.
    let sid = unsafe { (*user_buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    require(!sid.is_null() && sid.cast::<SID>().is_aligned())?;
    let offset = sid
        .addr()
        .checked_sub(user_buffer.as_ptr().addr())
        .ok_or_else(denied)?;
    // SAFETY: the byte slice remains inside the initialized backing array,
    // and ends at the checked length reported by GetTokenInformation.
    let bytes = unsafe { slice::from_raw_parts(user_buffer.as_ptr().cast::<u8>(), used) };
    require(token_sid_fits(bytes, offset))?;
    // SAFETY: complete aligned SID extent is proven inside the live token
    // buffer. Only the callback may borrow it; neither pointer nor raw SID
    // is retained or logged.
    require(unsafe { IsValidSid(sid) != 0 })?;
    inspect(sid)
}

fn token_sid_fits(bytes: &[u8], offset: usize) -> bool {
    let Some(tail) = bytes.get(offset..) else {
        return false;
    };
    let header = offset_of!(SID, SubAuthority);
    if offset < size_of::<TOKEN_USER>() || tail.len() < header {
        return false;
    }
    let count = usize::from(tail[offset_of!(SID, SubAuthorityCount)]);
    count <= 15 && header + count * size_of::<u32>() <= tail.len()
}

#[cfg(test)]
#[test]
fn token_sid_extent_starts_after_token_user_and_has_a_complete_header() {
    let offset = size_of::<TOKEN_USER>();
    let bytes = [0u8; size_of::<TOKEN_USER>() + offset_of!(SID, SubAuthority)];
    assert!(token_sid_fits(&bytes, offset));
    assert!(!token_sid_fits(&bytes, offset - 1));
    assert!(!token_sid_fits(&bytes[..bytes.len() - 1], offset));
    assert!(!token_sid_fits(&bytes, bytes.len() + 1));
}

#[cfg(test)]
#[test]
fn token_sid_extent_checks_variable_length_and_subauthority_ceiling() {
    const OFFSET: usize = size_of::<TOKEN_USER>();
    const COUNT: usize = OFFSET + offset_of!(SID, SubAuthorityCount);
    const MAX_BYTES: usize = OFFSET + offset_of!(SID, SubAuthority) + 15 * size_of::<u32>();
    let mut bytes = [0u8; MAX_BYTES + size_of::<u32>()];
    bytes[COUNT] = 15;
    assert!(token_sid_fits(&bytes[..MAX_BYTES], OFFSET));
    assert!(!token_sid_fits(&bytes[..MAX_BYTES - 1], OFFSET));
    bytes[COUNT] = 16;
    assert!(!token_sid_fits(&bytes, OFFSET));
}

#[cfg(test)]
#[test]
fn explicit_owner_template_keeps_the_existing_protected_dacl() {
    let sid = "S-1-5-21-111-222-333-1001";
    assert_eq!(explicit_owner_sddl(sid).unwrap(), format!("O:{sid}{ACL}"));
    for malformed in [
        "BA",
        "S-1-5",
        "S-1-5-",
        "S-1-5-1D:(A;;FA;;;WD)",
        "S-1-5-4294967296",
    ] {
        assert!(explicit_owner_sddl(malformed).is_err());
    }
}

#[cfg(test)]
#[test]
fn fresh_private_leaf_is_owned_by_token_user_under_the_current_token() {
    // A disposable unique test directory only. This works with either the
    // ordinary or elevated hosted-runner token, without changing TokenOwner
    // or requesting privileges. No existing directory is adopted or edited.
    let parent = std::env::temp_dir();
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).unwrap();
    let mut name = String::from("comgu-cache-owner-test-");
    for byte in nonce {
        write!(&mut name, "{byte:02x}").unwrap();
    }
    let path = parent.join(name);
    let wide = terminated(path.as_os_str()).unwrap();
    let descriptor = cache_descriptor().unwrap();
    let original = convert_sddl(&terminated(OsStr::new(ACL)).unwrap()).unwrap();
    assert_eq!(
        canonical_dacl(&descriptor).unwrap(),
        canonical_dacl(&original).unwrap()
    );
    create_fresh_directory(&wide, &descriptor).unwrap();
    struct FreshLeaf(PathBuf);
    impl Drop for FreshLeaf {
        fn drop(&mut self) {
            let _ = fs::remove_dir(&self.0);
        }
    }
    let _fresh = FreshLeaf(path.clone());
    let leaf = hold_directory(&path, ACCESS_ATTRIBUTES | ACCESS_SECURITY).unwrap();
    verify_fresh_leaf(&leaf, &descriptor).unwrap();
    assert!(fs::read_dir(&path).unwrap().next().is_none());
    assert!(create_fresh_directory(&wide, &descriptor).is_err());
    verify_fresh_leaf(&leaf, &descriptor).unwrap();
}

fn canonical_dacl(sd: &LocalAllocation) -> io::Result<Vec<u16>> {
    let mut result = null_mut::<u16>();
    let mut len = 0u32;
    // SAFETY: caller holds a validated Win32 descriptor; the return allocation is
    // owned by us until LocalFree. The returned length includes its terminator.
    let ok = unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            sd.0,
            1,
            DACL_SECURITY_INFORMATION,
            &mut result,
            &mut len,
        )
    };
    let _owned = LocalAllocation(result.cast());
    require(ok != 0 && !result.is_null() && len > 1 && len <= 512)?;
    // SAFETY: the Win32 result contains exactly the reported UTF-16 units.
    Ok(unsafe { slice::from_raw_parts(result, len as usize) }.to_vec())
}

fn no_webview_overrides() -> bool {
    // Never unset or modify managed controls. A deployment with any override
    // needs its own reviewed compatibility qualification, not a guessing fallback.
    if [
        "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER",
        "WEBVIEW2_USER_DATA_FOLDER",
        "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
        "WEBVIEW2_CHANNEL_SEARCH_KIND",
        "WEBVIEW2_RELEASE_CHANNELS",
        "WEBVIEW2_RELEASE_CHANNEL_PREFERENCE",
        "WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER",
        "WEBVIEW2_WAIT_FOR_SCRIPT_DEBUGGER",
        "TAURI_WEBVIEW_AUTOMATION",
    ]
    .iter()
    .any(|key| std::env::var_os(key).is_some())
    {
        return false;
    }
    let Ok(key) = terminated(OsStr::new(r"Software\Policies\Microsoft\Edge\WebView2")) else {
        return false;
    };
    for hive in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let mut found = null_mut();
            // SAFETY: key is terminated and the out-pointer can receive a read-only
            // key handle. No settings/values are read, written or reported.
            let status =
                unsafe { RegOpenKeyExW(hive, key.as_ptr(), 0, KEY_QUERY_VALUE | view, &mut found) };
            if status == ERROR_SUCCESS {
                if !found.is_null() {
                    // SAFETY: this handle was just acquired by RegOpenKeyExW.
                    unsafe { RegCloseKey(found) };
                }
                return false;
            }
            if status != ERROR_FILE_NOT_FOUND && status != ERROR_PATH_NOT_FOUND {
                return false;
            }
        }
    }
    true
}
