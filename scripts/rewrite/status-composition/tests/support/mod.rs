use comgu_profile::ProfileLease;
use comgu_status_host_candidate::{MailboxCapacity, StatusHost};
use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags, Stat};
use rustix::io::Errno;
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub const KEY: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub const WRONG: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const NAME: &str = ".v5-profile.lock";
pub const SOCKET: &str = "s.sock";
const PARENT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fixture-cases");
const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const PRIVATE: Mode = Mode::RUSR.union(Mode::WUSR).union(Mode::XUSR);
pub type Identity = (u64, u64);

pub fn id(st: Stat) -> Identity {
    (st.st_dev, st.st_ino)
}
pub fn same_uid(st: &Stat) -> bool {
    st.st_uid == rustix::process::geteuid().as_raw()
}
fn private_dir(st: &Stat) -> bool {
    same_uid(st)
        && FileType::from_raw_mode(st.st_mode) == FileType::Directory
        && st.st_mode & 0o7777 == 0o700
}
fn private_regular(st: &Stat) -> bool {
    same_uid(st)
        && FileType::from_raw_mode(st.st_mode) == FileType::RegularFile
        && st.st_nlink == 1
        && st.st_mode & 0o7777 == 0o600
}

pub struct Fixture {
    parent: OwnedFd,
    directory: OwnedFd,
    name: String,
    path: PathBuf,
    identity: Identity,
    lock: Cell<Option<Identity>>,
}

impl Fixture {
    pub fn new() -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let parent = fs::open(PARENT, DIRECTORY, Mode::empty()).unwrap();
        let st = fs::fstat(&parent).unwrap();
        assert!(same_uid(&st) && st.st_mode & 0o022 == 0);
        let name = format!(
            "f{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let path = Path::new(PARENT).join(&name);
        fs::mkdirat(&parent, &name, PRIVATE).unwrap();
        let directory = fs::openat(&parent, &name, DIRECTORY, Mode::empty()).unwrap();
        let s = fs::fstat(&directory).unwrap();
        assert!(private_dir(&s));
        Self {
            parent,
            directory,
            name,
            path,
            identity: id(s),
            lock: Cell::new(None),
        }
    }
    pub fn fd(&self) -> &OwnedFd {
        &self.directory
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn same_inode(&self) -> bool {
        fs::statat(&self.parent, &self.name, AtFlags::SYMLINK_NOFOLLOW)
            .is_ok_and(|s| private_dir(&s) && id(s) == self.identity)
    }
    pub fn host(&self) -> StatusHost {
        assert!(self.same_inode());
        let lease = ProfileLease::try_acquire(&self.path).unwrap();
        let st = fs::statat(&self.directory, NAME, AtFlags::SYMLINK_NOFOLLOW).unwrap();
        assert!(private_regular(&st));
        self.lock.set(Some(id(st)));
        StatusHost::start(lease, MailboxCapacity::new(1).unwrap()).unwrap()
    }
    fn clean(&self) -> Result<(), Errno> {
        if !self.same_inode() {
            return Err(Errno::INVAL);
        }
        let lock = self.lock.get();
        for item in Dir::read_from(&self.directory)? {
            let item = item?;
            let name = item.file_name().to_str().map_err(|_| Errno::INVAL)?;
            if !matches!(name, "." | "..") && !(name == NAME && lock.is_some()) {
                return Err(Errno::INVAL);
            }
        }
        // Never remove an active lock, or anything besides our recorded fixture inode.
        let exclusive = if let Some(expected) = lock {
            let fd = fs::openat(
                &self.directory,
                NAME,
                OFlags::RDWR | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?;
            let st = fs::fstat(&fd)?;
            if !private_regular(&st) || id(st) != expected {
                return Err(Errno::INVAL);
            }
            fs::flock(&fd, fs::FlockOperation::NonBlockingLockExclusive)?;
            fs::unlinkat(&self.directory, NAME, AtFlags::empty())?;
            Some(fd)
        } else {
            None
        };
        if !self.same_inode() {
            return Err(Errno::INVAL);
        }
        fs::unlinkat(&self.parent, &self.name, AtFlags::REMOVEDIR)?;
        drop(exclusive);
        Ok(())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if self.clean().is_err() {
            eprintln!("scoped synthetic status fixture cleanup refused");
        }
    }
}

pub fn frame(token: &str, method: &str) -> String {
    format!("{{\"token\":\"{token}\",\"method\":\"{method}\"}}\n")
}
