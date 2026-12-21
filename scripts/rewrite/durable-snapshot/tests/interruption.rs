#![cfg(target_os = "linux")]
use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags, Stat};
use rustix::io::Errno;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, Output, Stdio};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use std::time::Duration;

const EXE: &str = env!("CARGO_BIN_EXE_comgu-snapshot-fixture");
const BASE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fixture-cases");
const MARK: &str = ".synthetic-owner";
const WHY: &[u8] = b"comgu nonsecret snapshot fixture v1\n";
const STATE: &str = "snapshot.bin";
const STAGE: &str = "stage.bin";
const PRIVATE: Mode = Mode::RUSR.union(Mode::WUSR);
const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC);
fn id(st: Stat) -> (u64, u64) {
    (st.st_dev, st.st_ino)
}
fn same_owner(s: &Stat) -> bool {
    s.st_uid == rustix::process::geteuid().as_raw()
}
fn regular(s: &Stat) -> bool {
    same_owner(s)
        && FileType::from_raw_mode(s.st_mode) == FileType::RegularFile
        && s.st_nlink == 1
        && s.st_mode & 0o7777 == 0o600
}

struct Fixture {
    parent: OwnedFd,
    dir: OwnedFd,
    name: String,
    identity: (u64, u64),
    marker: (u64, u64),
}
impl Fixture {
    fn new() -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let parent = fs::open(BASE, DIRECTORY, Mode::empty()).unwrap();
        let p = fs::fstat(&parent).unwrap();
        assert!(same_owner(&p) && p.st_mode & 0o022 == 0);
        let name = format!(
            "snap-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        fs::mkdirat(&parent, &name, PRIVATE | Mode::XUSR).unwrap();
        let dir = fs::openat(&parent, &name, DIRECTORY, Mode::empty()).unwrap();
        let found = fs::fstat(&dir).unwrap();
        assert!(same_owner(&found) && found.st_mode & 0o7777 == 0o700);
        let fd = fs::openat(
            &dir,
            MARK,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            PRIVATE,
        )
        .unwrap();
        let checked = fs::fstat(&fd).unwrap();
        assert!(regular(&checked));
        File::from(fd).write_all(WHY).unwrap();
        Self {
            parent,
            dir,
            name,
            identity: id(found),
            marker: id(checked),
        }
    }
    fn call(&self, args: &[&str]) -> Output {
        Command::new(EXE)
            .arg(&self.name)
            .args(args)
            .env_clear()
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .unwrap()
    }
    fn expect(&self, args: &[&str], code: i32, line: &str) {
        let p = self.call(args);
        assert_eq!(p.status.code(), Some(code));
        assert_eq!(p.stdout, line.as_bytes());
    }
    fn initialize(&self) {
        self.expect(&["read"], 0, "absent\n");
        self.expect(&["commit", "absent", "21", "0", "none"], 0, "committed:1\n");
        self.expect(&["read"], 0, "snapshot:1:21:0\n");
    }
    fn update<'f>(&self, fault: &'f str) -> [&'f str; 5] {
        ["commit", "1", "22", "1", fault]
    }
    fn pause_and_terminate_owned_child(&self, fault: &str, expect: &str, initial: bool) {
        let mut command = Command::new(EXE);
        command
            .arg(&self.name)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if initial {
            command.args(["commit", "absent", "21", "0", fault]);
        } else {
            command.args(self.update(fault));
        }
        let mut child = OwnedChild(command.spawn().unwrap());
        let output = child.0.stdout.take().unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        let reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let parsed = BufReader::new(output.take(96)).read_until(b'\n', &mut bytes);
            let _ = tx.send(parsed.map(|_| bytes));
        });
        let barrier = rx.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();
        assert_eq!(barrier, expect.as_bytes());
        self.expect(&["read"], 3, "busy\n"); // same directory lease, child still owns the transaction
        child.0.kill().unwrap(); // exactly this process created by the fixture
        let stopped = child.0.wait().unwrap();
        assert_eq!(
            stopped.signal(),
            Some(9),
            "fixture intentionally terminated its owned child"
        );
        reader.join().unwrap();
    }
    fn bytes(&self, name: &str) -> Vec<u8> {
        let f = fs::openat(
            &self.dir,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap();
        assert!(regular(&fs::fstat(&f).unwrap()));
        let mut bytes = Vec::new();
        File::from(f).take(128).read_to_end(&mut bytes).unwrap();
        bytes
    }
    fn inject_bad_state(&self, mut contents: Vec<u8>, wrong_version: bool) {
        if wrong_version {
            contents[9] = 99;
        }
        let fd = fs::openat(
            &self.dir,
            STATE,
            OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap();
        assert!(regular(&fs::fstat(&fd).unwrap()));
        let mut out = File::from(fd);
        out.set_len(0).unwrap();
        out.write_all(&contents).unwrap();
    }
    fn cleanup(&self) -> Result<(), Errno> {
        let named = fs::statat(&self.parent, &self.name, AtFlags::SYMLINK_NOFOLLOW)?;
        if !same_owner(&named) || id(named) != self.identity {
            return Err(Errno::INVAL);
        }
        fs::flock(&self.dir, fs::FlockOperation::NonBlockingLockExclusive)?;
        let marker = fs::statat(&self.dir, MARK, AtFlags::SYMLINK_NOFOLLOW)?;
        if !regular(&marker) || id(marker) != self.marker {
            return Err(Errno::INVAL);
        }
        let mut known = Vec::new();
        for ent in Dir::read_from(&self.dir)? {
            let ent = ent?;
            let name = ent.file_name().to_str().map_err(|_| Errno::INVAL)?;
            if matches!(name, "." | "..") {
                continue;
            }
            if !matches!(name, MARK | STATE | STAGE) {
                return Err(Errno::INVAL);
            }
            let st = fs::statat(&self.dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
            if !regular(&st) {
                return Err(Errno::INVAL);
            }
            known.push((name.to_owned(), id(st)));
        }
        for (n, witness) in known {
            if id(fs::statat(&self.dir, &n, AtFlags::SYMLINK_NOFOLLOW)?) != witness {
                return Err(Errno::INVAL);
            }
            fs::unlinkat(&self.dir, &n, AtFlags::empty())?;
        }
        if id(fs::statat(
            &self.parent,
            &self.name,
            AtFlags::SYMLINK_NOFOLLOW,
        )?) != self.identity
        {
            return Err(Errno::INVAL);
        }
        fs::unlinkat(&self.parent, &self.name, AtFlags::REMOVEDIR)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if self.cleanup().is_err() {
            eprintln!("synthetic snapshot fixture cleanup refused");
        }
    }
}
struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[test]
fn exact_schema_file_and_generation_cas() {
    let f = Fixture::new();
    f.initialize();
    assert_eq!(
        f.bytes(STATE),
        b"CGSNAP01\0\x01\0\x20\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0\x15\0\0\0\0"
    );
    f.expect(
        &["commit", "absent", "99", "1", "none"],
        3,
        "generation-conflict\n",
    );
    f.expect(&f.update("none"), 0, "committed:2\n");
    f.expect(&["read"], 0, "snapshot:2:22:1\n");
    f.expect(&f.update("none"), 3, "generation-conflict\n");
    f.expect(&["read"], 0, "snapshot:2:22:1\n");
}
#[test]
fn pre_rename_process_loss_keeps_complete_old_generation() {
    let f = Fixture::new();
    f.initialize();
    let old = f.bytes(STATE);
    f.pause_and_terminate_owned_child("before-rename", "barrier:before-rename\n", false);
    f.expect(&["read"], 0, "snapshot:1:21:0\n");
    assert_eq!(f.bytes(STATE), old);
    assert_eq!(f.bytes(STAGE).len(), 32);
    f.expect(&f.update("none"), 3, "stage-present\n"); // never promote/reuse an abandoned stage
}
#[test]
fn first_create_keeps_absent_even_if_synced_stage_exists() {
    let f = Fixture::new();
    f.pause_and_terminate_owned_child("before-rename", "barrier:before-rename\n", true);
    assert_eq!(f.bytes(STAGE).len(), 32);
    f.expect(&["read"], 0, "absent\n");
    f.expect(
        &["commit", "absent", "21", "0", "none"],
        3,
        "stage-present\n",
    );
}
#[test]
fn post_rename_process_loss_reopens_complete_new_generation() {
    let f = Fixture::new();
    f.initialize();
    let previous = f.bytes(STATE);
    f.pause_and_terminate_owned_child("after-rename", "barrier:after-rename\n", false);
    f.expect(&["read"], 0, "snapshot:2:22:1\n"); // same mounted kernel, no power loss
    assert_eq!(f.bytes(STATE).len(), previous.len());
    assert_ne!(f.bytes(STATE), previous);
    assert!(matches!(
        fs::statat(&f.dir, STAGE, AtFlags::SYMLINK_NOFOLLOW),
        Err(Errno::NOENT)
    ));
    f.expect(&f.update("none"), 3, "generation-conflict\n");
}
#[test]
fn directory_sync_then_lost_reply_is_resolved_by_generation_not_replay() {
    let f = Fixture::new();
    f.initialize();
    f.pause_and_terminate_owned_child("after-dir-sync", "barrier:after-dir-sync\n", false);
    f.expect(&["read"], 0, "snapshot:2:22:1\n");
    let once = f.bytes(STATE);
    f.expect(&f.update("none"), 3, "generation-conflict\n");
    assert_eq!(f.bytes(STATE), once);
}
#[test]
fn unconfirmed_directory_sync_does_not_acknowledge_commit() {
    let f = Fixture::new();
    f.initialize();
    f.expect(
        &f.update("unconfirmed-sync"),
        4,
        "durability-unconfirmed:2\n",
    );
    f.expect(&["read"], 0, "snapshot:2:22:1\n");
    f.expect(&f.update("none"), 3, "generation-conflict\n");
}
#[test]
fn oversized_or_future_version_is_not_absence_or_overwritten() {
    for wrong_version in [true, false] {
        let f = Fixture::new();
        f.initialize();
        let tamper = if wrong_version {
            f.bytes(STATE)
        } else {
            vec![0; 33]
        };
        f.inject_bad_state(tamper, wrong_version);
        let malformed = f.bytes(STATE);
        f.expect(&["read"], 3, "invalid-format\n");
        f.expect(&f.update("none"), 3, "invalid-format\n");
        assert_eq!(f.bytes(STATE), malformed);
        assert!(matches!(
            fs::statat(&f.dir, STAGE, AtFlags::SYMLINK_NOFOLLOW),
            Err(Errno::NOENT)
        ));
    }
}

#[test]
fn same_owner_without_exact_synthetic_marker_cannot_write() {
    let f = Fixture::new();
    let fd = fs::openat(
        &f.dir,
        MARK,
        OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .unwrap();
    let st = fs::fstat(&fd).unwrap();
    assert!(regular(&st) && id(st) == f.marker);
    let mut wrong = File::from(fd);
    wrong.set_len(0).unwrap();
    wrong.write_all(b"not the required fixture marker").unwrap();
    f.expect(
        &["commit", "absent", "21", "0", "none"],
        3,
        "unsafe-fixture\n",
    );
    for leaf in [STATE, STAGE] {
        assert!(matches!(
            fs::statat(&f.dir, leaf, AtFlags::SYMLINK_NOFOLLOW),
            Err(Errno::NOENT)
        ));
    }
}
