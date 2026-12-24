use super::*;
use rustix::fs::open;
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

struct AppData(PathBuf);

impl AppData {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let index = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir();
        let path = root.join(format!("comgu-v417-source-{}-{index}", std::process::id()));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }

    fn make_dir(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        path
    }

    fn fd(&self) -> OwnedFd {
        open(
            &self.0,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap()
    }
}

impl Drop for AppData {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn write_new(path: &Path, bytes: &[u8]) {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(bytes).unwrap();
}

#[test]
fn current_source_and_absence_stay_distinct() {
    let fixture = AppData::new();
    let read = || with_v417_linux_cli_config(fixture.fd(), <[u8]>::len);
    assert_eq!(read(), Ok(ExistingV417Input::NoDirectoryObserved));
    let current = fixture.make_dir(CURRENT);
    assert_eq!(read(), Ok(ExistingV417Input::ExistingWithoutConfig));
    write_new(&current.join(CONFIG), b"current-only");
    assert_eq!(read(), Ok(ExistingV417Input::Projected(12)));
}

#[test]
fn legacy_cli_priority_uses_only_metadata_for_nonconfig_markers() {
    let fixture = AppData::new();
    let current = fixture.make_dir(CURRENT);
    let old = fixture.make_dir(HISTORICAL);
    write_new(&current.join(CONFIG), b"current");
    let marker = old.join("secrets.bin");
    write_new(&marker, b"inert placeholder");
    fs::set_permissions(&marker, fs::Permissions::from_mode(0o000)).unwrap();

    let read = || with_v417_linux_cli_config(fixture.fd(), |bytes| bytes.to_vec());
    assert_eq!(read(), Ok(ExistingV417Input::ExistingWithoutConfig));
    write_new(&old.join(CONFIG), b"old preferences");
    let expected = ExistingV417Input::Projected(b"old preferences".to_vec());
    assert_eq!(read(), Ok(expected));
}

#[test]
fn unsafe_legacy_marker_is_not_missing_and_unsafe_current_config_is_not_read() {
    let fixture = AppData::new();
    let current = fixture.make_dir(CURRENT);
    let old = fixture.make_dir(HISTORICAL);
    let current_config = current.join(CONFIG);
    write_new(&current_config, b"current");
    let local_state = old.join("Local State");
    symlink(&current_config, &local_state).unwrap();
    fn must_not_project(_: &[u8]) {
        panic!("must not project unsafe selection");
    }
    let rejected = with_v417_linux_cli_config(fixture.fd(), must_not_project);
    assert_eq!(rejected, Err(V417SourceError::Unsafe));

    fs::remove_file(local_state).unwrap();
    fs::set_permissions(current_config, fs::Permissions::from_mode(0o666)).unwrap();
    let rejected = with_v417_linux_cli_config(fixture.fd(), must_not_project);
    assert_eq!(rejected, Err(V417SourceError::Unsafe));
}

#[test]
fn opened_scope_and_both_profile_leaves_check_the_effective_owner() {
    let fixture = AppData::new();
    fixture.make_dir(HISTORICAL);
    fixture.make_dir(CURRENT);
    let fd = fixture.fd();
    let other_owner = geteuid().as_raw() ^ 1;
    let root = stat_version(&fd, other_owner, FileType::Directory);
    assert_eq!(root, Err(V417SourceError::Unsafe));
    for name in [HISTORICAL, CURRENT] {
        let source = pin(&fd, name, other_owner, FileType::Directory);
        assert!(matches!(source, Err(V417SourceError::Unsafe)));
    }
}

#[test]
fn exact_config_limit_and_overflow() {
    let fixture = AppData::new();
    let current = fixture.make_dir(CURRENT);
    let config = current.join(CONFIG);
    write_new(&config, &vec![b'x'; MAX_CONFIG_BYTES]);
    let read = || with_v417_linux_cli_config(fixture.fd(), <[u8]>::len);
    assert_eq!(read(), Ok(ExistingV417Input::Projected(MAX_CONFIG_BYTES)));
    let mut file = OpenOptions::new().append(true).open(config).unwrap();
    file.write_all(b"!").unwrap();
    drop(file);
    assert_eq!(read(), Err(V417SourceError::TooLarge));
}

#[test]
fn selected_directory_replacement_and_in_place_stale_read_are_refused() {
    let fixture = AppData::new();
    let current = fixture.make_dir(CURRENT);
    let original = current.join(CONFIG);
    write_new(&original, b"fixed");
    let root = ApprovedRoot::from_trusted_directory(fixture.fd()).unwrap();
    let owner = geteuid().as_raw();
    let first = observe(&root.dir, owner).unwrap();
    let pinned = first.config.unwrap();
    let read_fd = root.open_pinned_reader(&pinned.fd).unwrap();

    // Model a changed file after the read identity was established. The final
    // check must reject a matching previously read length against the new file.
    fs::write(&original, b"much different").unwrap();
    let read_file = File::from(read_fd);
    let result = confirm_read(&root, owner, &first.evidence, &read_file, pinned.version, 5);
    assert_eq!(result, Err(V417SourceError::Changed));

    let second = observe(&root.dir, owner).unwrap();
    let held = second.config.unwrap();
    fs::rename(&current, fixture.0.join("retired")).unwrap();
    let replacement = fixture.make_dir(CURRENT);
    write_new(&replacement.join(CONFIG), b"replacement");
    let result = read_config(&root, owner, &second.evidence, held);
    assert_eq!(result, Err(V417SourceError::Changed));
}
