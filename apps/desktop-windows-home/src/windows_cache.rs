//! A fresh Windows WebView working directory, not a ComGu or browser profile import.
use std::{
    ffi::{OsStr, c_void},
    fmt::Write,
    fs::{self, File},
    io,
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
        ConvertSecurityDescriptorToStringSecurityDescriptorW,
        ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SE_FILE_OBJECT,
    },
    Security::{
        DACL_SECURITY_INFORMATION, EqualSid, GetTokenInformation, IsValidSid,
        OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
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
            no_webview_overrides,
            || tauri::webview_version().is_ok(),
            || Self::create_after_prerequisites(os_cache_base),
        )
    }

    fn create_after_prerequisites(os_cache_base: &Path) -> io::Result<Self> {
        // Use the OS-known LocalAppData result only; do not take TEMP or a caller path.
        // No existing application directory is opened. Only a new subdirectory of
        // the standard cache/Temp base acts as this WebView instance's data root.
        let parent = os_cache_base.join("Temp");
        let mut held = hold_normal_local_ancestry(&parent)?;
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|_| denied())?;
        let mut name = String::from("ComGu-native-home-");
        for b in nonce {
            write!(&mut name, "{b:02x}").map_err(|_| denied())?;
        }
        let path = parent.join(name);
        let path_wide = terminated(path.as_os_str())?;
        let acl_wide = terminated(OsStr::new(ACL))?;
        let mut raw_acl = null_mut();
        // SAFETY: the literal SDDL is terminated, the descriptor out pointer is valid,
        // and successful allocation remains owned until LocalFree on drop.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                acl_wide.as_ptr(),
                1,
                &mut raw_acl,
                null_mut(),
            )
        };
        let acl = LocalAllocation(raw_acl);
        require(ok != 0 && !acl.0.is_null())?;
        let attrs = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: acl.0,
            bInheritHandle: 0,
        };
        // SAFETY: both the path and security attributes are call-local/valid; the
        // Windows runtime applies the protected owner/SYSTEM DACL at creation.
        require(unsafe { CreateDirectoryW(path_wide.as_ptr(), &attrs) } != 0)?;
        let leaf = hold_directory(&path, ACCESS_ATTRIBUTES | ACCESS_SECURITY)?;
        // No trust in the path alone: check the opened leaf's actual owner, exact
        // protected DACL and emptiness before naming it to WebView2.
        verify_fresh_leaf(&leaf, &acl)?;
        require(fs::read_dir(&path).map_err(|_| denied())?.next().is_none())?;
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
    let mut token = null_mut();
    // SAFETY: GetCurrentProcess returns the current-process pseudo-handle and the
    // out-pointer can receive a query-only token.
    require(
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } != 0
            && !token.is_null(),
    )?;
    let token = Token(token);
    // Native-aligned buffer; TokenUser's returned SID stays within the live buffer.
    let mut user_buffer = [0usize; 256];
    let mut len = 0u32;
    // SAFETY: the buffer is writable and has native pointer alignment.
    require(
        unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                user_buffer.as_mut_ptr().cast(),
                std::mem::size_of_val(&user_buffer) as u32,
                &mut len,
            )
        } != 0,
    )?;
    require(
        (len as usize) >= std::mem::size_of::<TOKEN_USER>()
            && (len as usize) <= std::mem::size_of_val(&user_buffer),
    )?;
    // SAFETY: successful TokenUser query initialized the aligned struct and SID.
    // Both pointer owners (security descriptor and token buffer) are still live.
    let same = unsafe {
        let sid = (*user_buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        !sid.is_null()
            && IsValidSid(sid) != 0
            && IsValidSid(owner) != 0
            && EqualSid(sid, owner) != 0
    };
    require(same && canonical_dacl(&descriptor)? == canonical_dacl(expected_acl)?)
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
