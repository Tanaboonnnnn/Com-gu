#![cfg(target_os = "linux")]

use comgu_profile::{LeaseError, ProfileLease};
use comgu_status_host_candidate::{
    Health, HostError, LeaseState, MailboxCapacity, StatusHost, StorageState,
};
use rustix::fd::OwnedFd;
use rustix::fs::{self as rfs, AtFlags, Dir, FileType, Mode, OFlags, RenameFlags, Stat};
use rustix::io::Errno;
use std::cell::Cell;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const PREFIX: &str = "status-host-";
const MARKER: &str = ".status-host-fixture";
const CONTENT: &[u8] = b"synthetic status lease, no database";
const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fixture-cases");

const LOCK: &str = ".v5-profile.lock";
const DB_LOOKALIKE: &str = "v5-run-projection.sqlite3";
const INERT: &str = "inert.txt";
const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const PRIVATE_DIR: Mode = Mode::RUSR.union(Mode::WUSR).union(Mode::XUSR);
const PRIVATE_FILE: Mode = Mode::RUSR.union(Mode::WUSR);
type Id = (u64, u64);

fn identity(st: Stat) -> Id {
    (st.st_dev, st.st_ino)
}
fn owned(st: &Stat) -> bool {
    st.st_uid == rustix::process::geteuid().as_raw()
}
fn expected_file(st: &Stat) -> bool {
    owned(st)
        && FileType::from_raw_mode(st.st_mode) == FileType::RegularFile
        && st.st_nlink == 1
        && st.st_mode & 0o7777 == 0o600
}
fn expected_dir(st: &Stat) -> bool {
    owned(st)
        && FileType::from_raw_mode(st.st_mode) == FileType::Directory
        && st.st_mode & 0o7777 == 0o700
}
fn metadata(fd: &OwnedFd, name: &str) -> Result<Stat, Errno> {
    rfs::statat(fd, name, AtFlags::SYMLINK_NOFOLLOW)
}
fn add_file(fd: &OwnedFd, name: &str, payload: &[u8]) -> Id {
    let new = rfs::openat(
        fd,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        PRIVATE_FILE,
    )
    .unwrap();
    let stat = rfs::fstat(&new).unwrap();
    assert!(expected_file(&stat));
    fs::File::from(new).write_all(payload).unwrap();
    identity(stat)
}
fn contains_only(fd: &OwnedFd, allowed: &[&str]) -> Result<(), Errno> {
    for entry in Dir::read_from(fd)? {
        let entry = entry?;
        let name = entry.file_name().to_str().map_err(|_| Errno::INVAL)?;
        if !matches!(name, "." | "..") && !allowed.contains(&name) {
            return Err(Errno::INVAL);
        }
    }
    Ok(())
}

struct Fixture {
    dir: PathBuf,
    parent: OwnedFd,
    directory: OwnedFd,
    owned_id: Id,
    marker: Id,
    lock: Cell<Option<Id>>,
    mock_db: Option<(Id, Id)>,
}
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = Path::new(FIXTURES);
        let parent = rfs::open(base, DIR_FLAGS, Mode::empty()).unwrap();
        let base_stat = rfs::fstat(&parent).unwrap();
        assert!(owned(&base_stat) && base_stat.st_mode & 0o022 == 0);
        let name = format!(
            "{PREFIX}{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        rfs::mkdirat(&parent, &name, PRIVATE_DIR).unwrap();
        let directory = rfs::openat(&parent, &name, DIR_FLAGS, Mode::empty()).unwrap();
        let st = rfs::fstat(&directory).unwrap();
        assert!(expected_dir(&st));
        let marker = add_file(&directory, MARKER, CONTENT);
        Self {
            dir: base.join(name),
            parent,
            directory,
            owned_id: identity(st),
            marker,
            lock: Cell::new(None),
            mock_db: None,
        }
    }
    fn name(&self) -> &str {
        self.dir.file_name().unwrap().to_str().unwrap()
    }
    fn recheck_directory(&self) -> Result<(), Errno> {
        let present = metadata(&self.parent, self.name())?;
        if !expected_dir(&present) || identity(present) != self.owned_id {
            return Err(Errno::INVAL);
        }
        Ok(())
    }
    fn remember_lock(&self) {
        let st = metadata(&self.directory, LOCK).unwrap();
        assert!(expected_file(&st));
        if let Some(old) = self.lock.get() {
            assert_eq!(old, identity(st));
        }
        self.lock.set(Some(identity(st)));
    }
    fn move_to_old_authority_name(&mut self) -> Result<(), Errno> {
        self.recheck_directory()?;
        let name = self.name();
        let moved = format!("{name}-moved");
        rfs::renameat_with(
            &self.parent,
            name,
            &self.parent,
            &moved,
            RenameFlags::NOREPLACE,
        )?;
        assert!(matches!(metadata(&self.parent, name), Err(Errno::NOENT)));
        self.dir.set_file_name(moved);
        self.recheck_directory()
    }
    fn add_mock_database(&mut self) -> PathBuf {
        rfs::mkdirat(&self.directory, DB_LOOKALIKE, PRIVATE_DIR).unwrap();
        let fd = rfs::openat(&self.directory, DB_LOOKALIKE, DIR_FLAGS, Mode::empty()).unwrap();
        let st = rfs::fstat(&fd).unwrap();
        assert!(expected_dir(&st));
        let sentinel = add_file(&fd, INERT, b"unchanged synthetic contents");
        self.mock_db = Some((identity(st), sentinel));
        self.dir.join(DB_LOOKALIKE).join(INERT)
    }
    fn statuses(&self) -> Vec<String> {
        let mut entries: Vec<_> = Dir::read_from(&self.directory)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_str().unwrap().to_owned())
            .filter(|s| !matches!(s.as_str(), "." | ".."))
            .collect();
        entries.sort();
        entries
    }
    fn cleanup_owned_entries(&self) -> Result<(), Errno> {
        self.recheck_directory()?;
        let mark = metadata(&self.directory, MARKER)?;
        if !expected_file(&mark) || identity(mark) != self.marker {
            return Err(Errno::INVAL);
        }
        let mut allowed = vec![MARKER];
        let mut still_locked = None;
        if let Some(id) = self.lock.get() {
            let verified = rfs::openat(
                &self.directory,
                LOCK,
                OFlags::RDWR | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )?;
            let st = rfs::fstat(&verified)?;
            if !expected_file(&st) || identity(st) != id {
                return Err(Errno::INVAL);
            }
            rfs::flock(&verified, rfs::FlockOperation::NonBlockingLockExclusive)?;
            allowed.push(LOCK);
            still_locked = Some(verified);
        }
        let mut mock = None;
        if let Some((id, sentinel)) = self.mock_db {
            let db = rfs::openat(&self.directory, DB_LOOKALIKE, DIR_FLAGS, Mode::empty())?;
            let identified = rfs::fstat(&db)?;
            let marker = metadata(&db, INERT)?;
            if !expected_dir(&identified)
                || identity(identified) != id
                || !expected_file(&marker)
                || identity(marker) != sentinel
            {
                return Err(Errno::INVAL);
            }
            contains_only(&db, &[INERT])?;
            allowed.push(DB_LOOKALIKE);
            mock = Some(db);
        }
        contains_only(&self.directory, &allowed)?;
        if let Some(mock) = mock {
            rfs::unlinkat(&mock, INERT, AtFlags::empty())?;
            rfs::unlinkat(&self.directory, DB_LOOKALIKE, AtFlags::REMOVEDIR)?;
        }
        if still_locked.is_some() {
            rfs::unlinkat(&self.directory, LOCK, AtFlags::empty())?;
        }
        rfs::unlinkat(&self.directory, MARKER, AtFlags::empty())?;
        self.recheck_directory()?;
        rfs::unlinkat(&self.parent, self.name(), AtFlags::REMOVEDIR)?;
        drop(still_locked);
        Ok(())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // No recursive removal: preserve unknown or replaced fixture entries.
        if self.cleanup_owned_entries().is_err() {
            eprintln!("synthetic fixture cleanup refused");
        }
    }
}

fn host(f: &Fixture, capacity: usize) -> StatusHost {
    let capacity = MailboxCapacity::new(capacity).unwrap();
    let lease = ProfileLease::try_acquire(&f.dir).unwrap();
    f.remember_lock();
    StatusHost::start(lease, capacity).unwrap()
}
fn real_status(h: &StatusHost) -> Health {
    h.try_health()
        .unwrap()
        .wait(Duration::from_secs(2))
        .unwrap()
}
fn cross_process_probe(f: &Fixture) -> String {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "lease_contender_probe",
            "--nocapture",
        ])
        .env_clear()
        .env("COMGU_SYNTHETIC_STATUS_CASE", f.dir.file_name().unwrap())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if start.elapsed() > Duration::from_secs(3) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("synthetic cross-process contender stalled");
        }
        thread::sleep(Duration::from_millis(5));
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "fixture contender failed");
    let text = String::from_utf8(out.stdout).unwrap();
    text.lines()
        .find(|line| line.starts_with("PROBE_"))
        .unwrap()
        .into()
}

#[test]
#[ignore = "only invoked by parent on a known disposable fixture"]
fn lease_contender_probe() {
    let name = std::env::var("COMGU_SYNTHETIC_STATUS_CASE").unwrap();
    let fields: Vec<_> = name.split('-').collect();
    assert!(
        (fields.len() == 4 || (fields.len() == 5 && fields[4] == "moved"))
            && fields[..2] == ["status", "host"]
            && fields[2..4].iter().all(|field| !field.is_empty()
                && field.len() <= 20
                && field.bytes().all(|b| b.is_ascii_digit()))
    );
    let profile = Path::new(FIXTURES).join(name);
    let metadata = fs::symlink_metadata(&profile).unwrap();
    assert!(metadata.is_dir() && metadata.permissions().mode() & 0o777 == 0o700);
    let marker = profile.join(MARKER);
    let meta = fs::symlink_metadata(&marker).unwrap();
    assert!(meta.is_file() && meta.len() == CONTENT.len() as u64);
    let mut bytes = Vec::new();
    fs::File::open(marker)
        .unwrap()
        .take(128)
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, CONTENT);
    match ProfileLease::try_acquire(&profile) {
        Ok(held) => {
            println!("PROBE_ACQUIRED");
            drop(held);
        }
        Err(LeaseError::Busy) => {
            println!("PROBE_BUSY");
        }
        Err(unexpected) => panic!("unexpected candidate lease outcome: {unexpected:?}"),
    };
}

#[test]
fn actual_worker_keeps_same_profile_authority_and_releases_for_child() {
    let f = Fixture::new();
    let h = host(&f, 4);
    assert_eq!(
        real_status(&h),
        Health {
            lease: LeaseState::Held,
            storage: StorageState::NotOpened
        }
    );
    assert_eq!(cross_process_probe(&f), "PROBE_BUSY");
    h.shutdown().unwrap();
    assert_eq!(cross_process_probe(&f), "PROBE_ACQUIRED");
    assert_eq!(f.statuses(), [MARKER, ".v5-profile.lock"]);
}

#[test]
fn only_status_works_on_held_inode_after_disposable_directory_rename() {
    let mut f = Fixture::new();
    let authority = ProfileLease::try_acquire(&f.dir).unwrap();
    f.remember_lock();
    f.move_to_old_authority_name().unwrap();
    let h = StatusHost::start(authority, MailboxCapacity::new(1).unwrap()).unwrap();
    assert_eq!(cross_process_probe(&f), "PROBE_BUSY");
    assert_eq!(real_status(&h).storage, StorageState::NotOpened);
    drop(h);
    assert_eq!(cross_process_probe(&f), "PROBE_ACQUIRED");
}

#[test]
fn outstanding_status_tickets_are_bounded_even_if_worker_has_answered() {
    let f = Fixture::new();
    let h = host(&f, 2);
    let one = h.try_health().unwrap();
    let two = h.try_health().unwrap();
    assert!(matches!(h.try_health(), Err(HostError::Overloaded)));
    assert_eq!(
        one.wait(Duration::from_secs(1)).unwrap().lease,
        LeaseState::Held
    );
    let next = h.try_health().unwrap();
    assert_eq!(
        two.wait(Duration::from_secs(1)).unwrap().storage,
        StorageState::NotOpened
    );
    assert_eq!(
        next.wait(Duration::from_secs(1)).unwrap().storage,
        StorageState::NotOpened
    );
    h.shutdown().unwrap();
}

#[test]
fn database_lookalike_is_not_touched_or_reported_as_an_empty_store() {
    let mut f = Fixture::new();
    let sentinel = f.add_mock_database();
    let h = host(&f, 3);
    assert_eq!(real_status(&h).storage, StorageState::NotOpened);
    let reply = h.try_health().unwrap();
    drop(h); // must join, release kernel ownership, and not detach a worker
    assert_eq!(
        reply.wait(Duration::from_secs(1)).unwrap().storage,
        StorageState::NotOpened
    );
    assert!(ProfileLease::try_acquire(&f.dir).is_ok());
    assert_eq!(
        fs::read(&sentinel).unwrap(),
        b"unchanged synthetic contents"
    );
    assert_eq!(
        f.statuses(),
        [MARKER, ".v5-profile.lock", "v5-run-projection.sqlite3"]
    );
}

#[test]
fn invalid_capacity_is_explicit_and_timeout_validation_is_bounded() {
    assert!(matches!(
        MailboxCapacity::new(0),
        Err(HostError::InvalidCapacity)
    ));
    assert!(matches!(
        MailboxCapacity::new(65),
        Err(HostError::InvalidCapacity)
    ));
    let f = Fixture::new();
    let h = host(&f, 1);
    let reply = h.try_health().unwrap();
    assert!(matches!(
        reply.wait(Duration::from_secs(61)),
        Err(HostError::InvalidTimeout)
    ));
    h.shutdown().unwrap();
    assert!(ProfileLease::try_acquire(&f.dir).is_ok());
}

#[test]
fn concurrent_callers_cannot_bypass_outstanding_ticket_budget() {
    const CALLERS: usize = 12;
    const CAPACITY: usize = 3;
    let f = Fixture::new();
    let h = host(&f, CAPACITY);
    let together = std::sync::Barrier::new(CALLERS);
    let accepted = AtomicU64::new(0);
    std::thread::scope(|scope| {
        for _ in 0..CALLERS {
            scope.spawn(|| {
                together.wait();
                let tried = h.try_health();
                if tried.is_ok() {
                    accepted.fetch_add(1, Ordering::Relaxed);
                }
                // Hold every admitted ticket until all callers have submitted.
                together.wait();
                match tried {
                    Ok(reply) => assert_eq!(
                        reply.wait(Duration::from_secs(1)).unwrap().storage,
                        StorageState::NotOpened
                    ),
                    Err(err) => assert_eq!(err, HostError::Overloaded),
                }
            });
        }
    });
    assert!((1..=CAPACITY as u64).contains(&accepted.load(Ordering::Relaxed)));
    assert_eq!(real_status(&h).storage, StorageState::NotOpened);
    h.shutdown().unwrap();
}

#[test]
fn fixture_move_never_replaces_an_existing_empty_destination() {
    let mut f = Fixture::new();
    let name = format!("{}-moved", f.name());
    rfs::mkdirat(&f.parent, &name, PRIVATE_DIR).unwrap();
    let previous = identity(metadata(&f.parent, &name).unwrap());
    assert_eq!(f.move_to_old_authority_name(), Err(Errno::EXIST));
    assert_eq!(identity(metadata(&f.parent, &name).unwrap()), previous);
    assert!(f.recheck_directory().is_ok());
    rfs::unlinkat(&f.parent, &name, AtFlags::REMOVEDIR).unwrap();
}

#[test]
fn fixture_cleanup_refuses_unknown_members_without_removing_them() {
    let f = Fixture::new();
    let unknown = add_file(
        &f.directory,
        "synthetic-unowned.txt",
        b"not tracked by this fixture guard",
    );
    assert_eq!(f.cleanup_owned_entries(), Err(Errno::INVAL));
    assert_eq!(
        identity(metadata(&f.directory, "synthetic-unowned.txt").unwrap()),
        unknown
    );
    assert_eq!(identity(metadata(&f.directory, MARKER).unwrap()), f.marker);
    rfs::unlinkat(&f.directory, "synthetic-unowned.txt", AtFlags::empty()).unwrap();
}
