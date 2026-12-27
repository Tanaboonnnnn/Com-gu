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
use std::process::Command;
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

fn state_path(scope: &Path) -> PathBuf {
    scope.join("confinement-capability-v1")
}

fn read_state(scope: &Path) -> String {
    fs::read_to_string(state_path(scope)).expect("read capability state")
}

fn state_sid(scope: &Path) -> Vec<u32> {
    let state = read_state(scope);
    let line = state
        .lines()
        .find(|line| line.starts_with("sid "))
        .expect("sid line");
    let values: Vec<u32> = line
        .split_whitespace()
        .skip(1)
        .map(|value| u32::from_str_radix(value, 16).expect("hex sid"))
        .collect();
    assert_eq!(values.len(), 3, "{state}");
    values
}

fn sid_text(subauthorities: &[u32]) -> String {
    let mut text = String::from("S-1-0");
    for value in subauthorities {
        text.push('-');
        text.push_str(&value.to_string());
    }
    text
}

fn icacls(path: &Path) -> String {
    let output = Command::new("icacls")
        .arg(path)
        .output()
        .expect("run icacls");
    assert!(
        output.status.success(),
        "icacls failed for {}: {}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn acl_contains_sid(path: &Path, sid: &str) -> bool {
    icacls(path).contains(sid)
}

fn remove_sid_from_dacl(path: &Path, subauthorities: &[u32]) {
    use windows_sys::Win32::Security::Authorization::{
        EXPLICIT_ACCESS_W, NO_MULTIPLE_TRUSTEE, REVOKE_ACCESS, SE_FILE_OBJECT, SetEntriesInAclW,
        SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
    };
    use windows_sys::Win32::Security::{
        AllocateAndInitializeSid, FreeSid, PSID, SECURITY_NULL_SID_AUTHORITY,
    };
    assert_eq!(subauthorities.len(), 3);
    let mut sid: PSID = null_mut();
    let ok = unsafe {
        AllocateAndInitializeSid(
            &SECURITY_NULL_SID_AUTHORITY,
            3,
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
    assert_ne!(ok, 0, "allocate capability SID");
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
    assert_eq!(error, ERROR_SUCCESS, "read child DACL");
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: 0,
        grfAccessMode: REVOKE_ACCESS,
        grfInheritance: 0,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_USER,
            ptstrName: sid as *mut u16,
        },
    };
    let mut new_dacl: *mut ACL = null_mut();
    let error = unsafe { SetEntriesInAclW(1, &entry, old_dacl, &mut new_dacl) };
    assert_eq!(
        error, ERROR_SUCCESS,
        "remove capability SID from child DACL"
    );
    assert!(!new_dacl.is_null());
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
        LocalFree(descriptor as HLOCAL);
        FreeSid(sid);
    }
    assert_eq!(error, ERROR_SUCCESS, "write child DACL");
}

#[test]
fn scoped_prepare_reuses_the_profile_capability_sid_and_keeps_the_grant() {
    let scratch = scratch("scoped-reuse");
    let root = scratch.join("root");
    let outside = scratch.join("outside");
    let scope = scratch.join("scope");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(&scope).unwrap();
    let child = root.join("child.txt");
    fs::write(&child, "x").unwrap();
    let before = ace_count(&root);
    let child_before = ace_count(&child);
    let policy = ConfinementPolicy::new()
        .write_root(&root)
        .unwrap()
        .with_limits(limits(4, 256 * 1024 * 1024))
        .unwrap();
    let prepared =
        PreparedConfinement::prepare_scoped(&policy, &scope).expect("prepare scoped confinement");
    let sid_values = state_sid(&scope);
    assert_eq!(sid_values[0], 0x4347_5535);
    let sid = sid_text(&sid_values);
    assert!(acl_contains_sid(&root, &sid), "{}", icacls(&root));
    assert!(acl_contains_sid(&child, &sid), "{}", icacls(&child));
    let during = ace_count(&root);
    let child_during = ace_count(&child);
    assert!(during > before, "grant ACE should be present on the root");
    assert!(
        child_during > child_before,
        "grant ACE should propagate to existing children"
    );
    drop(prepared);
    assert_eq!(
        ace_count(&root),
        during,
        "scoped drop must not revoke the grant"
    );
    assert_eq!(
        ace_count(&child),
        child_during,
        "scoped drop must not revoke the inherited grant"
    );
    assert!(acl_contains_sid(&root, &sid));
    let prepared = PreparedConfinement::prepare_scoped(&policy, &scope)
        .expect("prepare scoped confinement again");
    assert_eq!(
        state_sid(&scope),
        sid_values,
        "the same scope must reuse its capability SID"
    );
    assert_eq!(
        ace_count(&root),
        during,
        "second prepare must not add a duplicate ACE"
    );
    assert_eq!(
        ace_count(&child),
        child_during,
        "second prepare must not add a duplicate ACE"
    );
    let inside = root.join("inside.txt");
    assert_eq!(
        spawn_confined(&prepared, &["write", inside.to_str().unwrap(), "ok"], &root),
        0
    );
    assert_eq!(fs::read_to_string(&inside).unwrap(), "ok");
    let escape = outside.join("escape.txt");
    assert_eq!(
        spawn_confined(&prepared, &["write", escape.to_str().unwrap(), "no"], &root),
        3
    );
    assert!(!escape.exists());
    drop(prepared);
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn scoped_prepare_uses_a_distinct_sid_per_scope() {
    let scratch = scratch("scoped-distinct");
    let root_a = scratch.join("root-a");
    let root_b = scratch.join("root-b");
    let scope_a = scratch.join("scope-a");
    let scope_b = scratch.join("scope-b");
    for path in [&root_a, &root_b, &scope_a, &scope_b] {
        fs::create_dir_all(path).unwrap();
    }
    let policy_a = ConfinementPolicy::new().write_root(&root_a).unwrap();
    let policy_b = ConfinementPolicy::new().write_root(&root_b).unwrap();
    let prepared_a = PreparedConfinement::prepare_scoped(&policy_a, &scope_a).unwrap();
    let prepared_b = PreparedConfinement::prepare_scoped(&policy_b, &scope_b).unwrap();
    let sid_a = state_sid(&scope_a);
    let sid_b = state_sid(&scope_b);
    assert_eq!(sid_a[0], 0x4347_5535);
    assert_eq!(sid_b[0], 0x4347_5535);
    assert_ne!(
        sid_a, sid_b,
        "each profile scope must get its own random capability SID"
    );
    assert!(acl_contains_sid(&root_a, &sid_text(&sid_a)));
    assert!(acl_contains_sid(&root_b, &sid_text(&sid_b)));
    assert!(!acl_contains_sid(&root_a, &sid_text(&sid_b)));
    assert!(!acl_contains_sid(&root_b, &sid_text(&sid_a)));
    drop(prepared_a);
    drop(prepared_b);
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn reconcile_revokes_the_grant_when_a_root_is_no_longer_approved() {
    let scratch = scratch("scoped-reconcile");
    let root_a = scratch.join("root-a");
    let root_b = scratch.join("root-b");
    let scope = scratch.join("scope");
    for path in [&root_a, &root_b, &scope] {
        fs::create_dir_all(path).unwrap();
    }
    let child_a = root_a.join("child.txt");
    fs::write(&child_a, "x").unwrap();
    let before_a = ace_count(&root_a);
    let child_before_a = ace_count(&child_a);
    let before_b = ace_count(&root_b);
    let policy_a = ConfinementPolicy::new().write_root(&root_a).unwrap();
    let prepared = PreparedConfinement::prepare_scoped(&policy_a, &scope).unwrap();
    let sid = sid_text(&state_sid(&scope));
    drop(prepared);
    assert!(acl_contains_sid(&root_a, &sid));
    assert!(acl_contains_sid(&child_a, &sid));
    comgu_confinement::reconcile_write_roots(
        &scope,
        std::slice::from_ref(&root_b),
        std::slice::from_ref(&root_b),
    )
    .expect("reconcile approved roots");
    assert!(!acl_contains_sid(&root_a, &sid), "{}", icacls(&root_a));
    assert!(!acl_contains_sid(&child_a, &sid), "{}", icacls(&child_a));
    assert_eq!(ace_count(&root_a), before_a);
    assert_eq!(ace_count(&child_a), child_before_a);
    assert!(acl_contains_sid(&root_b, &sid));
    let during_b = ace_count(&root_b);
    assert!(during_b > before_b);
    comgu_confinement::reconcile_write_roots(
        &scope,
        std::slice::from_ref(&root_b),
        std::slice::from_ref(&root_b),
    )
    .expect("reconcile again");
    assert_eq!(
        ace_count(&root_b),
        during_b,
        "reconcile must not duplicate the ACE"
    );
    comgu_confinement::reconcile_write_roots(&scope, &[], &[]).expect("revoke all");
    assert!(!acl_contains_sid(&root_b, &sid));
    assert_eq!(ace_count(&root_b), before_b);
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn pending_grant_is_repropagated_after_an_interrupted_grant() {
    let scratch = scratch("scoped-pending");
    let root = scratch.join("root");
    let scope = scratch.join("scope");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&scope).unwrap();
    let child = root.join("child.txt");
    fs::write(&child, "x").unwrap();
    let policy = ConfinementPolicy::new().write_root(&root).unwrap();
    let prepared = PreparedConfinement::prepare_scoped(&policy, &scope).unwrap();
    let sid_values = state_sid(&scope);
    let sid = sid_text(&sid_values);
    drop(prepared);
    assert!(acl_contains_sid(&root, &sid));
    assert!(acl_contains_sid(&child, &sid));
    remove_sid_from_dacl(&root, &sid_values);
    assert!(!acl_contains_sid(&root, &sid));
    assert!(!acl_contains_sid(&child, &sid));
    let state = read_state(&scope);
    let pending = state.replace("granted ", "pending ");
    assert_ne!(pending, state, "state should contain a granted root");
    fs::write(state_path(&scope), pending).unwrap();
    let prepared = PreparedConfinement::prepare_scoped(&policy, &scope).unwrap();
    assert!(acl_contains_sid(&root, &sid), "{}", icacls(&root));
    assert!(
        acl_contains_sid(&child, &sid),
        "pending grant must re-propagate to existing children: {}",
        icacls(&child)
    );
    drop(prepared);
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn pending_grant_with_existing_root_ace_keeps_the_grant() {
    let scratch = scratch("scoped-pending-existing");
    let root = scratch.join("root");
    let scope = scratch.join("scope");
    let child = root.join("protected");
    fs::create_dir_all(&child).unwrap();
    fs::create_dir_all(&scope).unwrap();
    let user = std::env::var("USERNAME").expect("USERNAME");
    let status = Command::new("icacls")
        .arg(&child)
        .arg("/inheritance:r")
        .arg("/grant:r")
        .arg(format!("{user}:(OI)(CI)F"))
        .arg("/grant:r")
        .arg("SYSTEM:(OI)(CI)F")
        .status()
        .expect("run icacls on protected child");
    assert!(status.success(), "protect child directory from inheritance");
    let policy = ConfinementPolicy::new().write_root(&root).unwrap();
    let prepared = PreparedConfinement::prepare_scoped(&policy, &scope).unwrap();
    let sid = sid_text(&state_sid(&scope));
    drop(prepared);
    assert!(acl_contains_sid(&root, &sid));
    assert!(
        !acl_contains_sid(&child, &sid),
        "protected child must not inherit the root ACE: {}",
        icacls(&child)
    );
    let state = read_state(&scope);
    let pending = state.replace("granted ", "pending ");
    assert_ne!(pending, state, "state should contain a granted root");
    fs::write(state_path(&scope), pending).unwrap();
    let prepared = PreparedConfinement::prepare_scoped(&policy, &scope).unwrap();
    assert!(
        acl_contains_sid(&root, &sid),
        "pending recovery must leave the root granted: {}",
        icacls(&root)
    );
    let status = Command::new("icacls")
        .arg(&child)
        .arg("/inheritance:e")
        .status()
        .expect("run icacls /inheritance:e");
    assert!(status.success(), "re-enable inheritance on child directory");
    assert!(
        acl_contains_sid(&child, &sid),
        "re-enabled inheritance must see the re-granted root ACE: {}",
        icacls(&child)
    );
    drop(prepared);
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn moved_in_file_requires_inheritance_repair() {
    let scratch = scratch("scoped-moved-in");
    let root = scratch.join("root");
    let scope = scratch.join("scope");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&scope).unwrap();
    let outside = scratch.join("outside.txt");
    fs::write(&outside, "x").unwrap();
    let policy = ConfinementPolicy::new().write_root(&root).unwrap();
    let prepared = PreparedConfinement::prepare_scoped(&policy, &scope).unwrap();
    let sid = sid_text(&state_sid(&scope));
    drop(prepared);
    let moved = root.join("moved.txt");
    fs::rename(&outside, &moved).expect("move file into root");
    assert!(
        !acl_contains_sid(&moved, &sid),
        "a same-volume move keeps the old DACL: {}",
        icacls(&moved)
    );
    let prepared = PreparedConfinement::prepare_scoped(&policy, &scope).unwrap();
    assert_eq!(
        spawn_confined(&prepared, &["write", moved.to_str().unwrap(), "no"], &root),
        3,
        "a moved-in file without the capability ACE is not writable"
    );
    comgu_confinement::reconcile_write_roots(&scope, &[], &[]).expect("revoke removed root");
    assert!(!acl_contains_sid(&root, &sid));
    comgu_confinement::reconcile_write_roots(
        &scope,
        std::slice::from_ref(&root),
        std::slice::from_ref(&root),
    )
    .expect("re-approve root");
    assert!(acl_contains_sid(&root, &sid));
    assert!(
        !acl_contains_sid(&moved, &sid),
        "re-approving the root does not repair a moved-in file whose inheritance is disabled: {}",
        icacls(&moved)
    );
    let status = Command::new("icacls")
        .arg(&moved)
        .arg("/inheritance:e")
        .status()
        .expect("run icacls /inheritance:e");
    assert!(status.success(), "re-enable inheritance on moved-in file");
    assert!(
        acl_contains_sid(&moved, &sid),
        "re-enabling inheritance must bring in the root capability ACE: {}",
        icacls(&moved)
    );
    assert_eq!(
        spawn_confined(&prepared, &["write", moved.to_str().unwrap(), "ok"], &root),
        0,
        "the repaired moved-in file must be writable by a confined command"
    );
    assert_eq!(fs::read_to_string(&moved).unwrap(), "ok");
    drop(prepared);
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn corrupt_or_missing_scope_fails_closed() {
    let scratch = scratch("scoped-corrupt");
    let root = scratch.join("root");
    let scope = scratch.join("scope");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&scope).unwrap();
    let policy = ConfinementPolicy::new().write_root(&root).unwrap();
    let before = ace_count(&root);
    assert_eq!(
        PreparedConfinement::prepare_scoped(&policy, &scratch.join("missing")).err(),
        Some(ConfinementError::AclUnavailable)
    );
    let file_scope = scratch.join("file-scope");
    fs::write(&file_scope, "x").unwrap();
    assert_eq!(
        PreparedConfinement::prepare_scoped(&policy, &file_scope).err(),
        Some(ConfinementError::AclUnavailable)
    );
    fs::write(state_path(&scope), "garbage").unwrap();
    assert_eq!(
        PreparedConfinement::prepare_scoped(&policy, &scope).err(),
        Some(ConfinementError::AclUnavailable)
    );
    fs::write(
        state_path(&scope),
        "comgu-confinement-capability-v1\nsid 00000000 00000001 00000002\n",
    )
    .unwrap();
    assert_eq!(
        PreparedConfinement::prepare_scoped(&policy, &scope).err(),
        Some(ConfinementError::AclUnavailable)
    );
    fs::write(
        state_path(&scope),
        "comgu-confinement-capability-v1\nsid 43475535 00000001 00000002\ngranted zz\n",
    )
    .unwrap();
    assert_eq!(
        PreparedConfinement::prepare_scoped(&policy, &scope).err(),
        Some(ConfinementError::AclUnavailable)
    );
    assert_eq!(
        ace_count(&root),
        before,
        "failed prepares must not change the ACL"
    );
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn concurrent_scoped_prepares_share_one_grant() {
    let scratch = scratch("scoped-concurrent");
    let root = scratch.join("root");
    let scope = scratch.join("scope");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&scope).unwrap();
    let before = ace_count(&root);
    let policy = ConfinementPolicy::new().write_root(&root).unwrap();
    let barrier = std::sync::Barrier::new(4);
    std::thread::scope(|threads| {
        let mut handles = Vec::new();
        for _ in 0..4 {
            let policy = &policy;
            let scope = &scope;
            let barrier = &barrier;
            handles.push(threads.spawn(move || {
                barrier.wait();
                let prepared =
                    PreparedConfinement::prepare_scoped(policy, scope).expect("concurrent prepare");
                drop(prepared);
            }));
        }
        for handle in handles {
            handle.join().expect("prepare thread");
        }
    });
    let sid = sid_text(&state_sid(&scope));
    assert!(acl_contains_sid(&root, &sid));
    assert_eq!(
        ace_count(&root),
        before + 1,
        "concurrent prepares must add exactly one capability ACE"
    );
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn scoped_state_file_inherits_a_private_scope_dacl() {
    let scratch = scratch("scoped-private");
    let root = scratch.join("root");
    let scope = scratch.join("scope");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&scope).unwrap();
    let user = std::env::var("USERNAME").expect("USERNAME");
    let status = Command::new("icacls")
        .arg(&scope)
        .arg("/inheritance:r")
        .arg("/grant:r")
        .arg(format!("{user}:(OI)(CI)F"))
        .arg("/grant:r")
        .arg("SYSTEM:(OI)(CI)F")
        .status()
        .expect("run icacls on scope");
    assert!(status.success(), "protect scope directory");
    let policy = ConfinementPolicy::new().write_root(&root).unwrap();
    let prepared = PreparedConfinement::prepare_scoped(&policy, &scope).unwrap();
    drop(prepared);
    let acl = icacls(&state_path(&scope));
    assert!(!acl.contains("Everyone"), "{acl}");
    assert!(!acl.contains("BUILTIN\\Users"), "{acl}");
    assert!(acl.contains("SYSTEM"), "{acl}");
    let _ = fs::remove_dir_all(&scratch);
}
