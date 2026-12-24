use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::model::{JobRecord, JobState};
use crate::runtime::{Clock, JobRuntime};

pub struct TempProfile(pub PathBuf);

impl TempProfile {
    pub fn new() -> Self {
        Self::new_under(&std::env::temp_dir())
    }

    pub fn new_under(base: &Path) -> Self {
        #[cfg(unix)]
        let base = base.canonicalize().unwrap();
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = base.join(format!(
            "comgu-jobs-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder.create(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempProfile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone)]
pub struct ManualClock(Arc<AtomicU64>);

impl ManualClock {
    pub fn new(start: u64) -> Self {
        Self(Arc::new(AtomicU64::new(start)))
    }

    pub fn clock(&self) -> Clock {
        let inner = Arc::clone(&self.0);
        Arc::new(move || inner.load(Ordering::SeqCst))
    }

    pub fn advance(&self, delta: u64) {
        self.0.fetch_add(delta, Ordering::SeqCst);
    }
}

pub fn wait_for(mut condition: impl FnMut() -> bool, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub fn wait_for_state(runtime: &JobRuntime, id: &str, state: JobState) -> JobRecord {
    let mut found = None;
    let reached = wait_for(
        || {
            if let Ok(Some(job)) = runtime.get(id) {
                if job.state == state {
                    found = Some(job);
                    return true;
                }
            }
            false
        },
        Duration::from_secs(30),
    );
    assert!(reached, "job {id} did not reach {state:?}");
    found.unwrap()
}
