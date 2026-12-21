use super::*;
use rustix::fs::{mkfifoat, open};
use std::{
    env,
    fs::{self, DirBuilder, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, symlink},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        for _ in 0..32 {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!("comgu-read-{}-{id}", std::process::id()));
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => panic!("could not create owned synthetic fixture: {e}"),
            }
        }
        panic!("fixture names exhausted")
    }
    fn root(&self) -> ApprovedRoot {
        self.approve(".")
    }
    fn approve(&self, dir: &str) -> ApprovedRoot {
        let fd = open(
            self.0.join(dir),
            OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .expect("trusted fixture directory");
        ApprovedRoot::from_trusted_directory(fd).expect("native Linux openat2 and procfs required")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("delete owned synthetic fixture only");
    }
}

#[test]
fn plain_file_under_approved_root_and_exact_limit() {
    let fx = Fixture::new();
    fs::create_dir(fx.0.join("nested")).unwrap();
    fs::write(fx.0.join("nested/ไทย.txt"), b"hello").unwrap();
    let root = fx.root();
    assert_eq!(root.read_bounded("nested/ไทย.txt", 5).unwrap(), b"hello");
    assert_eq!(
        root.read_bounded("nested/ไทย.txt", 4),
        Err(ReadError::TooLarge)
    );
    assert_eq!(
        root.read_bounded("nested/missing", 4),
        Err(ReadError::NotFound)
    );
}

#[test]
fn malformed_paths_rejected_before_fs_lookup() {
    let fx = Fixture::new();
    let root = fx.root();
    for path in [
        "",
        ".",
        "..",
        "/synthetic",
        "nested/..",
        "./file",
        "nested/./file",
        "nested//file",
        "nested/file/",
        "nested\\file",
        "x\0x",
    ] {
        assert_eq!(
            root.read_bounded(path, 64),
            Err(ReadError::InvalidRelativePath)
        );
    }
    assert_eq!(
        root.read_bounded(&"x".repeat(256), 64),
        Err(ReadError::InvalidRelativePath)
    );
    assert_eq!(
        root.read_bounded(&vec!["x"; 33].join("/"), 64),
        Err(ReadError::InvalidRelativePath)
    );
    assert_eq!(
        root.read_bounded("valid", MAX_READ_BYTES + 1),
        Err(ReadError::InvalidLimit)
    );
}

#[test]
fn intermediate_and_final_symlinks_including_internal_target_are_denied() {
    let fx = Fixture::new();
    fs::create_dir(fx.0.join("ok")).unwrap();
    fs::write(fx.0.join("ok/plain"), b"fixture").unwrap();
    symlink("ok", fx.0.join("dir-alias")).unwrap();
    symlink("ok/plain", fx.0.join("file-alias")).unwrap();
    let root = fx.root();
    assert_eq!(
        root.read_bounded("dir-alias/plain", 64),
        Err(ReadError::Denied)
    );
    assert_eq!(root.read_bounded("file-alias", 64), Err(ReadError::Denied));
    assert_eq!(root.read_bounded("ok/plain", 64).unwrap(), b"fixture");
}

#[test]
fn directory_fifo_and_hardlinks_are_refused() {
    let fx = Fixture::new();
    fs::create_dir(fx.0.join("dir")).unwrap();
    fs::write(fx.0.join("original"), b"fixture").unwrap();
    fs::hard_link(fx.0.join("original"), fx.0.join("alias")).unwrap();
    mkfifoat(CWD, fx.0.join("pipe"), Mode::RUSR | Mode::WUSR).unwrap();
    let root = fx.root();
    for path in ["dir", "pipe", "original", "alias"] {
        assert_eq!(
            root.read_bounded(path, 64),
            Err(ReadError::NotSingleLinkRegular)
        );
    }
}

#[test]
fn raw_regular_fd_cannot_be_approved_as_a_root() {
    let fx = Fixture::new();
    let path = fx.0.join("regular");
    fs::write(&path, b"test").unwrap();
    assert!(matches!(
        ApprovedRoot::from_trusted_directory(File::open(path).unwrap().into()),
        Err(ReadError::InvalidRoot)
    ));
}

#[test]
fn root_fd_does_not_follow_a_replacement_directory_name() {
    let fx = Fixture::new();
    fs::create_dir(fx.0.join("root")).unwrap();
    fs::write(fx.0.join("root/file"), b"original").unwrap();
    let root = fx.approve("root");
    fs::rename(fx.0.join("root"), fx.0.join("retained")).unwrap();
    fs::create_dir(fx.0.join("root")).unwrap();
    fs::write(fx.0.join("root/file"), b"replacement").unwrap();
    assert_eq!(root.read_bounded("file", 64).unwrap(), b"original");
}

#[test]
fn zero_limit_and_absolute_maximum() {
    let fx = Fixture::new();
    File::create(fx.0.join("empty")).unwrap();
    let max = File::create(fx.0.join("large")).unwrap();
    max.set_len(MAX_READ_BYTES as u64).unwrap();
    let root = fx.root();
    assert_eq!(root.read_bounded("empty", 0).unwrap(), b"");
    assert_eq!(root.read_bounded("large", 0), Err(ReadError::TooLarge));
    assert_eq!(
        root.read_bounded("large", MAX_READ_BYTES).unwrap().len(),
        MAX_READ_BYTES
    );
    max.set_len(MAX_READ_BYTES as u64 + 1).unwrap();
    assert_eq!(
        root.read_bounded("large", MAX_READ_BYTES),
        Err(ReadError::TooLarge)
    );
}

#[test]
fn actual_growth_past_prechecked_metadata_fails_without_partial_data() {
    let fx = Fixture::new();
    let path = fx.0.join("growing");
    fs::write(&path, b"1234").unwrap();
    let data = File::open(&path).unwrap();
    require_regular(&fstat(&data).unwrap(), 4).unwrap();
    OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"56")
        .unwrap();
    assert_eq!(read_limited(data, 4), Err(ReadError::TooLarge));
}

#[test]
fn at_most_one_extra_byte_is_consumed_and_errors_hide_paths() {
    struct Source(usize);
    impl Read for Source {
        fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
            self.0 += output.len();
            output.fill(1);
            Ok(output.len())
        }
    }
    let mut source = Source(0);
    assert_eq!(read_limited(&mut source, 9000), Err(ReadError::TooLarge));
    assert_eq!(source.0, 9001);
    assert_eq!(ReadError::Denied.to_string(), "file access denied");
    assert!(ReadError::NotFound.source().is_none());
}
