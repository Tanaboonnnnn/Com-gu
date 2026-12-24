#![cfg(target_os = "linux")]
#![allow(unsafe_code)]

use comgu_confinement::{
    ConfinementError, ConfinementPolicy, Enforcement, Platform, PreparedConfinement, ResourceLimits,
};
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

static PROCESS_SPAWN_LOCK: Mutex<()> = Mutex::new(());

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

fn system_read_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for candidate in ["/usr", "/lib", "/lib64", "/bin", "/sbin", "/etc"] {
        let path = PathBuf::from(candidate);
        if path.exists() {
            roots.push(path);
        }
    }
    if let Some(parent) = probe_path().parent() {
        roots.push(parent.to_path_buf());
    }
    roots
}

fn policy_for(root: &Path, limits: ResourceLimits) -> ConfinementPolicy {
    let mut policy = ConfinementPolicy::new();
    for read in system_read_roots() {
        policy = policy.read_root(read).unwrap();
    }
    policy
        .write_root(root)
        .unwrap()
        .with_limits(limits)
        .unwrap()
}

fn limits(max_processes: u32, max_memory_bytes: u64) -> ResourceLimits {
    ResourceLimits {
        max_processes,
        max_memory_bytes,
    }
}

fn run_confined(
    prepared: &Arc<PreparedConfinement>,
    args: &[&str],
    cwd: &Path,
) -> std::process::Output {
    let prepared = Arc::clone(prepared);
    let mut command = Command::new(probe_path());
    command.args(args).current_dir(cwd);
    unsafe {
        command.pre_exec(move || {
            prepared.apply_in_child().map_err(|error| match error {
                ConfinementError::ApplyFailed(errno) => std::io::Error::from_raw_os_error(errno),
                _ => std::io::Error::from_raw_os_error(1),
            })
        });
    }
    command.output().expect("spawn confined probe")
}

#[test]
fn landlock_and_seccomp_enforce_the_policy() {
    let _guard = PROCESS_SPAWN_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let scratch = scratch("policy");
    let root = scratch.join("root");
    let readonly = scratch.join("readonly");
    let outside = scratch.join("outside");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&readonly).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let existing_inside = root.join("existing.txt");
    fs::write(&existing_inside, "before").unwrap();
    let existing_readonly = readonly.join("file.txt");
    fs::write(&existing_readonly, "readonly").unwrap();
    let existing_outside = outside.join("existing.txt");
    fs::write(&existing_outside, "before").unwrap();
    let policy = policy_for(&root, limits(4, 256 * 1024 * 1024))
        .read_root(&readonly)
        .unwrap();
    let prepared = match PreparedConfinement::prepare(&policy) {
        Ok(prepared) => Arc::new(prepared),
        Err(ConfinementError::UnsupportedKernel) => {
            eprintln!("kernel lacks Landlock or seccomp; fail-closed refusal verified");
            let _ = fs::remove_dir_all(&scratch);
            return;
        }
        Err(error) => panic!("unexpected prepare error: {error:?}"),
    };
    assert_eq!(
        prepared.enforcement(),
        Enforcement {
            platform: Platform::Linux,
            filesystem_read: true,
            filesystem_write: true,
            network_denied: true,
            process_limit: unsafe { libc::geteuid() } != 0,
            memory_limit: true,
            privileges_stripped: true,
            ui_restricted: false,
        }
    );

    let inside_new = root.join("new.txt");
    let output = run_confined(
        &prepared,
        &["write", inside_new.to_str().unwrap(), "ok"],
        &root,
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(fs::read_to_string(&inside_new).unwrap(), "ok");

    let output = run_confined(
        &prepared,
        &["write", existing_inside.to_str().unwrap(), "updated"],
        &root,
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(fs::read_to_string(&existing_inside).unwrap(), "updated");

    let outside_new = outside.join("escape.txt");
    let output = run_confined(
        &prepared,
        &["write", outside_new.to_str().unwrap(), "no"],
        &root,
    );
    assert_eq!(output.status.code(), Some(3));
    assert!(!outside_new.exists());

    let output = run_confined(
        &prepared,
        &["write", existing_outside.to_str().unwrap(), "no"],
        &root,
    );
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(fs::read_to_string(&existing_outside).unwrap(), "before");

    let output = run_confined(
        &prepared,
        &["read", existing_inside.to_str().unwrap()],
        &root,
    );
    assert_eq!(output.status.code(), Some(0));

    let output = run_confined(
        &prepared,
        &["read", existing_readonly.to_str().unwrap()],
        &root,
    );
    assert_eq!(output.status.code(), Some(0));

    let output = run_confined(
        &prepared,
        &["write", existing_readonly.to_str().unwrap(), "no"],
        &root,
    );
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(fs::read_to_string(&existing_readonly).unwrap(), "readonly");

    let readonly_new = readonly.join("new.txt");
    let output = run_confined(
        &prepared,
        &["write", readonly_new.to_str().unwrap(), "no"],
        &root,
    );
    assert_eq!(output.status.code(), Some(3));
    assert!(!readonly_new.exists());

    let output = run_confined(
        &prepared,
        &["read", existing_outside.to_str().unwrap()],
        &root,
    );
    assert_eq!(output.status.code(), Some(3));

    let output = run_confined(&prepared, &["socket"], &root);
    assert_eq!(output.status.code(), Some(3));

    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn process_limit_is_enforced_for_non_root() {
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("root bypasses RLIMIT_NPROC; process limit is not enforced for root");
        return;
    }
    let _guard = PROCESS_SPAWN_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let scratch = scratch("process");
    let root = scratch.join("root");
    fs::create_dir_all(&root).unwrap();
    let policy = policy_for(&root, limits(1, 256 * 1024 * 1024));
    let prepared = match PreparedConfinement::prepare(&policy) {
        Ok(prepared) => Arc::new(prepared),
        Err(ConfinementError::UnsupportedKernel) => {
            eprintln!("kernel lacks Landlock or seccomp; fail-closed refusal verified");
            let _ = fs::remove_dir_all(&scratch);
            return;
        }
        Err(error) => panic!("unexpected prepare error: {error:?}"),
    };
    let output = run_confined(&prepared, &["spawn", "1"], &root);
    assert_eq!(output.status.code(), Some(1));
    let prepared = match PreparedConfinement::prepare(&policy) {
        Ok(prepared) => Arc::new(prepared),
        Err(error) => panic!("unexpected prepare error: {error:?}"),
    };
    let output = run_confined(&prepared, &["spawn", "3"], &root);
    assert_eq!(output.status.code(), Some(1));
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn memory_limit_is_enforced() {
    let _guard = PROCESS_SPAWN_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let scratch = scratch("memory");
    let root = scratch.join("root");
    fs::create_dir_all(&root).unwrap();
    let policy = policy_for(&root, limits(4, 128 * 1024 * 1024));
    let prepared = match PreparedConfinement::prepare(&policy) {
        Ok(prepared) => Arc::new(prepared),
        Err(ConfinementError::UnsupportedKernel) => {
            eprintln!("kernel lacks Landlock or seccomp; fail-closed refusal verified");
            let _ = fs::remove_dir_all(&scratch);
            return;
        }
        Err(error) => panic!("unexpected prepare error: {error:?}"),
    };
    let request = (1024usize * 1024 * 1024).to_string();
    let output = run_confined(&prepared, &["alloc", &request], &root);
    assert_eq!(output.status.code(), Some(5));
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
