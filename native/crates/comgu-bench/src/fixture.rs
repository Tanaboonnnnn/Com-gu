//! Disposable bench workspace: a ~200-file approved root, a wired
//! `NativeCoreBackend` with a durable job runtime, and a private CLI profile.

use comgu_core_backend::NativeCoreBackend;
use comgu_files::ApprovedRoots;
use comgu_jobs::{HandlerRegistry, JobRuntime, Mode, RuntimeConfig};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub const CORE_TOKEN: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
pub const DESKTOP_TOKEN: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
pub const GEMINI_TOKEN: &str = "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC";
pub const SERVER_VERSION: &str = "5.0.1-dev.0";
pub const CLI_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

const PNG: [u8; 70] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 218, 99, 100, 96, 248, 95, 15, 0, 2,
    135, 1, 128, 235, 71, 186, 146, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

pub struct Fixture {
    pub scratch: PathBuf,
    pub root: PathBuf,
    backend: Option<NativeCoreBackend>,
    runtime: Option<Arc<JobRuntime>>,
    pub jobs_store_profile: PathBuf,
    pub cli_profile: PathBuf,
    pub cli_token: String,
}

impl Fixture {
    pub fn new(base: &Path) -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        fs::create_dir_all(base).map_err(|error| format!("create bench base: {error}"))?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let scratch = base.join(format!(
            "comgu-bench-{}-{}-{stamp}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&scratch).map_err(|error| format!("create scratch: {error}"))?;
        let root = scratch.join("project");
        fs::create_dir(&root).map_err(|error| format!("create project root: {error}"))?;

        let mut small = String::with_capacity(1024);
        for index in 0..64 {
            small.push_str(&format!("line {index:010}\n"));
        }
        write(&root.join("small.txt"), small.as_bytes())?;
        let mut large = String::with_capacity(64 * 1024);
        for index in 0..4096 {
            large.push_str(&format!("line {index:010}\n"));
        }
        write(&root.join("large.txt"), large.as_bytes())?;
        write(&root.join("pic.png"), &PNG)?;
        write(&root.join("patch_target.txt"), b"alpha\nbeta\ngamma\n")?;
        for dir_index in 0..10 {
            let dir = root.join(format!("dir{dir_index:02}"));
            fs::create_dir(&dir).map_err(|error| format!("create dir: {error}"))?;
            for file_index in 0..20 {
                let body = if file_index == 19 {
                    format!("line one\nneedle in file {dir_index:02}-{file_index:02}\nline three\n")
                } else {
                    format!("line one\nplain text {dir_index:02}-{file_index:02}\nline three\n")
                };
                write(
                    &dir.join(format!("file{file_index:02}.txt")),
                    body.as_bytes(),
                )?;
            }
        }

        let roots = Arc::new(ApprovedRoots::new());
        roots
            .add_root("project", &root)
            .map_err(|error| format!("add approved root: {error}"))?;

        let jobs_profile = scratch.join("jobs-profile");
        private_dir(&jobs_profile)?;
        let config = RuntimeConfig::new(2)
            .with_lease_ms(60_000)
            .with_heartbeat_interval_ms(30_000)
            .with_poll_interval_ms(1_000);
        let (runtime, _report) = JobRuntime::open(
            &jobs_profile,
            Mode::CreateNew,
            config,
            HandlerRegistry::new(),
        )
        .map_err(|error| format!("open job runtime: {error:?}"))?;
        let runtime = Arc::new(runtime);
        let backend = NativeCoreBackend::new(Arc::clone(&roots)).with_jobs(Arc::clone(&runtime));

        let jobs_store_profile = scratch.join("jobs-store");
        private_dir(&jobs_store_profile)?;

        let cli_profile = scratch.join("comgu5");
        private_dir(&cli_profile)?;
        let token_path = cli_profile.join("control.token");
        write(&token_path, format!("{CLI_TOKEN}\n").as_bytes())?;
        private_file(&token_path)?;

        Ok(Self {
            scratch,
            root,
            backend: Some(backend),
            runtime: Some(runtime),
            jobs_store_profile,
            cli_profile,
            cli_token: CLI_TOKEN.to_owned(),
        })
    }

    pub fn backend(&self) -> &NativeCoreBackend {
        self.backend.as_ref().expect("backend")
    }

    pub fn reset_patch_target(&self) -> Result<(), String> {
        write(&self.root.join("patch_target.txt"), b"alpha\nbeta\ngamma\n")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown();
        }
        self.backend.take();
        let _ = fs::remove_dir_all(&self.scratch);
    }
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::write(path, bytes).map_err(|error| format!("write {}: {error}", path.display()))
}

#[cfg(unix)]
fn private_dir(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .map_err(|error| format!("create private dir {}: {error}", path.display()))
}

#[cfg(not(unix))]
fn private_dir(path: &Path) -> Result<(), String> {
    fs::create_dir(path).map_err(|error| format!("create private dir {}: {error}", path.display()))
}

#[cfg(unix)]
fn private_file(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|error| format!("chmod {}: {error}", path.display()))
}

#[cfg(not(unix))]
fn private_file(_path: &Path) -> Result<(), String> {
    Ok(())
}
