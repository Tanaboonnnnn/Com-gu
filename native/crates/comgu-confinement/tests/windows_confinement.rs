#![cfg(windows)]
#![allow(unsafe_code)]

use comgu_confinement::{
    ConfinementError, ConfinementPolicy, Enforcement, Platform, PreparedConfinement, ResourceLimits,
};
use std::ffi::{OsStr, c_void};
use std::fs;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU64, Ordering};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, HLOCAL, LocalFree, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    ACL, ACL_SIZE_INFORMATION, AclSizeInformation, DACL_SECURITY_INFORMATION, GetAclInformation,
    PSECURITY_DESCRIPTOR,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, GetExitCodeProcess,
    INFINITE, PROCESS_INFORMATION, STARTUPINFOW, WaitForSingleObject,
};

fn probe_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_comgu-confinement-probe"))
}

fn scratch(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let base = match std::env::var_os("COMGU_TEST_TMP") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => std::env::temp_dir(),
    };
    fs::create_dir_all(&base).unwrap();
    let path = base.join(format!(
        "comgu-confinement-{label}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

fn wide_nul(value: &OsStr) -> Vec<u16> {
    let mut wide: Vec<u16> = value.encode_wide().collect();
    wide.push(0);
    wide
}

fn quote_arg(arg: &OsStr) -> String {
    let text = arg.to_string_lossy();
    if !text.is_empty() && !text.chars().any(|ch| ch == ' ' || ch == '\t' || ch == '"') {
        return text.into_owned();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0usize;
    for ch in text.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..backslashes * 2 + 1 {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..backslashes * 2 {
        out.push('\\');
    }
    out.push('"');
    out
}

fn spawn_confined(prepared: &PreparedConfinement, args: &[&str], cwd: &Path) -> u32 {
    spawn_confined_program(prepared, &probe_path(), args, cwd)
}

fn spawn_confined_program(
    prepared: &PreparedConfinement,
    program: &Path,
    args: &[&str],
    cwd: &Path,
) -> u32 {
    let mut command_line = quote_arg(program.as_os_str());
    for arg in args {
        command_line.push(' ');
        command_line.push_str(&quote_arg(OsStr::new(arg)));
    }
    let mut command_line_wide: Vec<u16> = command_line.encode_utf16().collect();
    command_line_wide.push(0);
    let app_name = wide_nul(program.as_os_str());
    let cwd_wide = wide_nul(cwd.as_os_str());
    let mut startup: STARTUPINFOW = unsafe { zeroed() };
    startup.cb = size_of::<STARTUPINFOW>() as u32;
    let mut info: PROCESS_INFORMATION = unsafe { zeroed() };
    let created = unsafe {
        CreateProcessAsUserW(
            prepared.token_handle(),
            app_name.as_ptr(),
            command_line_wide.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            null(),
            cwd_wide.as_ptr(),
            &startup,
            &mut info,
        )
    };
    assert_ne!(
        created,
        0,
        "CreateProcessAsUserW failed: {}",
        std::io::Error::last_os_error()
    );
    let process = info.hProcess;
    let thread = info.hThread;
    unsafe {
        prepared
            .assign_process(process)
            .expect("assign process to confinement job");
    }
    unsafe {
        CloseHandle(thread);
    }
    let wait = unsafe { WaitForSingleObject(process, INFINITE) };
    assert_eq!(wait, WAIT_OBJECT_0);
    let mut code: u32 = 0;
    let ok = unsafe { GetExitCodeProcess(process, &mut code) };
    assert_ne!(ok, 0);
    unsafe {
        CloseHandle(process);
    }
    code
}

fn ace_count(path: &Path) -> u32 {
    let wide = wide_nul(path.as_os_str());
    let mut dacl: *mut ACL = null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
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
    assert_eq!(error, ERROR_SUCCESS);
    let mut info: ACL_SIZE_INFORMATION = unsafe { zeroed() };
    let ok = unsafe {
        GetAclInformation(
            dacl,
            &mut info as *mut ACL_SIZE_INFORMATION as *mut c_void,
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    };
    assert_ne!(ok, 0);
    unsafe {
        LocalFree(descriptor as HLOCAL);
    }
    info.AceCount
}

fn limits(max_processes: u32, max_memory_bytes: u64) -> ResourceLimits {
    ResourceLimits {
        max_processes,
        max_memory_bytes,
    }
}

#[test]
fn powershell_runs_confined_and_write_roots_are_enforced() {
    let powershell = PathBuf::from(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
    if !powershell.exists() {
        eprintln!("powershell.exe not present; skipping");
        return;
    }
    let scratch = scratch("powershell");
    let root = scratch.join("root");
    let outside = scratch.join("outside");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let policy = ConfinementPolicy::new()
        .write_root(&root)
        .unwrap()
        .with_limits(limits(16, 1024 * 1024 * 1024))
        .unwrap();
    let prepared = PreparedConfinement::prepare(&policy).expect("prepare confinement");

    let code = spawn_confined_program(
        &prepared,
        &powershell,
        &["-NoProfile", "-NonInteractive", "-Command", "exit 7"],
        &root,
    );
    assert_eq!(code, 7, "powershell exit code {code:#x}");

    let inside = root.join("inside.txt");
    let code = spawn_confined_program(
        &prepared,
        &powershell,
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!("Set-Content -Path '{}' -Value ok", inside.display()),
        ],
        &root,
    );
    assert_eq!(code, 0, "powershell exit code {code:#x}");
    assert_eq!(fs::read_to_string(&inside).unwrap().trim(), "ok");

    let outside_file = outside.join("escape.txt");
    let code = spawn_confined_program(
        &prepared,
        &powershell,
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!(
                "Set-Content -Path '{}' -Value no -ErrorAction Stop",
                outside_file.display()
            ),
        ],
        &root,
    );
    assert_ne!(code, 0, "powershell must not write outside the write root");
    assert!(!outside_file.exists());

    drop(prepared);
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn write_roots_are_enforced_and_reads_follow_the_caller_token() {
    let scratch = scratch("write");
    let root = scratch.join("root");
    let outside = scratch.join("outside");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let existing_inside = root.join("existing.txt");
    fs::write(&existing_inside, "before").unwrap();
    let existing_outside = outside.join("existing.txt");
    fs::write(&existing_outside, "before").unwrap();
    let policy = ConfinementPolicy::new()
        .read_root(&root)
        .unwrap()
        .write_root(&root)
        .unwrap()
        .with_limits(limits(4, 256 * 1024 * 1024))
        .unwrap();
    let prepared = PreparedConfinement::prepare(&policy).expect("prepare confinement");
    assert_eq!(
        prepared.enforcement(),
        Enforcement {
            platform: Platform::Windows,
            filesystem_read: false,
            filesystem_write: true,
            network_denied: false,
            process_limit: true,
            memory_limit: true,
            privileges_stripped: true,
            ui_restricted: true,
        }
    );

    let inside_new = root.join("new.txt");
    assert_eq!(
        spawn_confined(
            &prepared,
            &["write", inside_new.to_str().unwrap(), "ok"],
            &root
        ),
        0
    );
    assert_eq!(fs::read_to_string(&inside_new).unwrap(), "ok");

    assert_eq!(
        spawn_confined(
            &prepared,
            &["write", existing_inside.to_str().unwrap(), "updated"],
            &root
        ),
        0
    );
    assert_eq!(fs::read_to_string(&existing_inside).unwrap(), "updated");

    let outside_new = outside.join("escape.txt");
    assert_eq!(
        spawn_confined(
            &prepared,
            &["write", outside_new.to_str().unwrap(), "no"],
            &root
        ),
        3
    );
    assert!(!outside_new.exists());

    assert_eq!(
        spawn_confined(
            &prepared,
            &["write", existing_outside.to_str().unwrap(), "no"],
            &root
        ),
        3
    );
    assert_eq!(fs::read_to_string(&existing_outside).unwrap(), "before");

    assert_eq!(
        spawn_confined(
            &prepared,
            &["read", existing_outside.to_str().unwrap()],
            &root
        ),
        0,
        "read roots are not enforced on Windows in this slice"
    );

    drop(prepared);
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn everyone_writable_directory_outside_roots_is_writable() {
    let scratch = scratch("everyone");
    let root = scratch.join("root");
    let outside = scratch.join("outside");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let status = std::process::Command::new("icacls")
        .arg(&outside)
        .arg("/grant")
        .arg("*S-1-1-0:(OI)(CI)F")
        .status()
        .expect("run icacls");
    assert!(
        status.success(),
        "grant Everyone full control on outside dir"
    );
    let policy = ConfinementPolicy::new()
        .write_root(&root)
        .unwrap()
        .with_limits(limits(4, 256 * 1024 * 1024))
        .unwrap();
    let prepared = PreparedConfinement::prepare(&policy).expect("prepare confinement");
    let outside_file = outside.join("everyone.txt");
    assert_eq!(
        spawn_confined(
            &prepared,
            &["write", outside_file.to_str().unwrap(), "ok"],
            &root
        ),
        0,
        "Everyone in the restricting list allows writing objects that grant Everyone write"
    );
    assert_eq!(fs::read_to_string(&outside_file).unwrap(), "ok");
    drop(prepared);
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn process_limit_is_enforced_by_the_job_object() {
    let scratch = scratch("process");
    let root = scratch.join("root");
    fs::create_dir_all(&root).unwrap();
    let policy = ConfinementPolicy::new()
        .write_root(&root)
        .unwrap()
        .with_limits(limits(2, 256 * 1024 * 1024))
        .unwrap();
    let prepared = PreparedConfinement::prepare(&policy).expect("prepare confinement");
    let code = spawn_confined(&prepared, &["spawn", "3"], &root);
    assert_eq!(code, 1, "the child itself counts as one of two processes");
    drop(prepared);
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn memory_limit_is_enforced_by_the_job_object() {
    let scratch = scratch("memory");
    let root = scratch.join("root");
    fs::create_dir_all(&root).unwrap();
    let policy = ConfinementPolicy::new()
        .write_root(&root)
        .unwrap()
        .with_limits(limits(4, 128 * 1024 * 1024))
        .unwrap();
    let prepared = PreparedConfinement::prepare(&policy).expect("prepare confinement");
    let request = (1024usize * 1024 * 1024).to_string();
    let code = spawn_confined(&prepared, &["alloc", &request], &root);
    assert_eq!(code, 5, "allocation beyond the job memory limit must fail");
    drop(prepared);
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn prepare_fails_closed_for_a_missing_root() {
    let scratch = scratch("missing");
    let missing = scratch.join("missing");
    let policy = ConfinementPolicy::new().write_root(&missing).unwrap();
    assert_eq!(
        PreparedConfinement::prepare(&policy).err(),
        Some(ConfinementError::RootUnavailable)
    );
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn drop_revokes_the_acl_grant() {
    let scratch = scratch("acl");
    let root = scratch.join("root");
    fs::create_dir_all(&root).unwrap();
    let child = root.join("child.txt");
    fs::write(&child, "x").unwrap();
    let before = ace_count(&root);
    let child_before = ace_count(&child);
    let policy = ConfinementPolicy::new()
        .write_root(&root)
        .unwrap()
        .with_limits(limits(4, 256 * 1024 * 1024))
        .unwrap();
    let prepared = PreparedConfinement::prepare(&policy).expect("prepare confinement");
    let during = ace_count(&root);
    let child_during = ace_count(&child);
    assert!(during > before, "grant ACE should be present on the root");
    assert!(
        child_during > child_before,
        "grant ACE should propagate to existing children"
    );
    drop(prepared);
    let after = ace_count(&root);
    let child_after = ace_count(&child);
    assert_eq!(after, before, "grant ACE should be revoked on drop");
    assert_eq!(
        child_after, child_before,
        "inherited grant ACE should be removed from existing children"
    );
    let _ = fs::remove_dir_all(&scratch);
}
