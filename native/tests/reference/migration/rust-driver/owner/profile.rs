//! Developer fixture boundary. Only fixed leaves under the compiled test path.

use comgu_profile::{LeaseError, ProfileLease};
use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags, Stat};
use rustix::io::Errno;
use rustix::rand::{self, GetRandomFlags};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub type R<T> = Result<T, &'static str>;
const BASE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/owner/fixture-cases");
const MARK: &str = ".dev-owner-marker";
const MARK_BYTES: &[u8] = b"ComGu developer-only headless fixture v1\n";
const TOKEN: &str = "challenge.once";
const SOCKET: &str = "s.sock";
const MODE: Mode = Mode::RUSR.union(Mode::WUSR);
const DIR: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
type Identity = (u64, u64);

fn owner(st: &Stat) -> bool {
    st.st_uid == rustix::process::geteuid().as_raw()
}
fn id(st: Stat) -> Identity {
    (st.st_dev, st.st_ino)
}
fn regular(st: &Stat) -> bool {
    owner(st)
        && FileType::from_raw_mode(st.st_mode) == FileType::RegularFile
        && st.st_nlink == 1
        && st.st_mode & 0o7777 == 0o600
}
fn private_dir(st: &Stat) -> bool {
    owner(st)
        && FileType::from_raw_mode(st.st_mode) == FileType::Directory
        && st.st_mode & 0o7777 == 0o700
}
fn private_socket(st: &Stat) -> bool {
    owner(st)
        && FileType::from_raw_mode(st.st_mode) == FileType::Socket
        && st.st_nlink == 1
        && st.st_mode & 0o7777 == 0o600
}

fn base() -> R<OwnedFd> {
    let base = fs::open(BASE, DIR, Mode::empty()).map_err(|_| "fixture-base-unavailable")?;
    let meta = fs::fstat(&base).map_err(|_| "fixture-base-unavailable")?;
    if !owner(&meta) || meta.st_mode & 0o022 != 0 {
        return Err("fixture-base-unavailable");
    }
    Ok(base)
}
fn valid_name(name: &str) -> bool {
    name.strip_prefix("dev-").is_some_and(|n| {
        n.len() == 16
            && n.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}
pub fn fresh_hex<const N: usize>() -> R<String> {
    let mut seed = [0; N];
    let mut filled = 0;
    for _ in 0..8 {
        match rand::getrandom(&mut seed[filled..], GetRandomFlags::NONBLOCK) {
            Ok(read) => {
                filled += read;
                if filled == N {
                    break;
                }
            }
            Err(Errno::INTR) => (),
            Err(_) => return Err("fixture-randomness-unavailable"),
        }
    }
    if filled != N {
        return Err("fixture-randomness-unavailable");
    }
    let mut out = String::with_capacity(N * 2);
    for b in seed {
        write!(&mut out, "{b:02x}").map_err(|_| "fixture-randomness-unavailable")?;
    }
    Ok(out)
}
fn fstat_leaf(dir: &OwnedFd, name: &str) -> R<Stat> {
    fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| "fixture-artifact-unavailable")
}
fn read_leaf(dir: &OwnedFd, name: &str, limit: usize) -> R<Vec<u8>> {
    let fd = fs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| "fixture-artifact-unavailable")?;
    let before = fs::fstat(&fd).map_err(|_| "fixture-artifact-unavailable")?;
    if !regular(&before) || before.st_size != limit as i64 {
        return Err("fixture-artifact-invalid");
    }
    let mut bytes = Vec::with_capacity(limit);
    let mut file = File::from(fd);
    (&mut file)
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "fixture-artifact-unavailable")?;
    let after = fs::fstat(&file).map_err(|_| "fixture-artifact-unavailable")?;
    if bytes.len() != limit
        || !regular(&after)
        || id(before) != id(after)
        || id(fstat_leaf(dir, name)?) != id(after)
    {
        return Err("fixture-artifact-invalid");
    }
    Ok(bytes)
}
fn write_new(dir: &OwnedFd, name: &'static str, bytes: &[u8]) -> R<Identity> {
    let fd = fs::openat(
        dir,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        MODE,
    )
    .map_err(|_| "fixture-artifact-already-exists-or-unavailable")?;
    let before = fs::fstat(&fd).map_err(|_| "fixture-artifact-unavailable")?;
    if !regular(&before) {
        return Err("fixture-artifact-invalid");
    }
    File::from(fd)
        .write_all(bytes)
        .map_err(|_| "fixture-artifact-unavailable")?;
    Ok(id(before))
}

pub fn configure() -> R<String> {
    let base = base()?;
    let name = format!("dev-{}", fresh_hex::<8>()?);
    fs::mkdirat(&base, &name, MODE | Mode::XUSR).map_err(|_| "fixture-creation-failed")?;
    let dir =
        fs::openat(&base, &name, DIR, Mode::empty()).map_err(|_| "fixture-creation-failed")?;
    let st = fs::fstat(&dir).map_err(|_| "fixture-creation-failed")?;
    if !private_dir(&st) {
        return Err("fixture-creation-failed");
    }
    write_new(&dir, MARK, MARK_BYTES)?;
    Ok(name)
}

pub struct Profile {
    parent: OwnedFd,
    dir: OwnedFd,
    name: String,
    path: PathBuf,
    inode: Identity,
}
impl Profile {
    pub fn open(name: &str) -> R<Self> {
        if !valid_name(name) {
            return Err("invalid-fixture");
        }
        let parent = base()?;
        let dir = fs::openat(&parent, name, DIR, Mode::empty()).map_err(|_| "invalid-fixture")?;
        let st = fs::fstat(&dir).map_err(|_| "invalid-fixture")?;
        if !private_dir(&st)
            || read_leaf(&dir, MARK, MARK_BYTES.len()).ok().as_deref() != Some(MARK_BYTES)
        {
            return Err("invalid-fixture");
        }
        let fixture = Self {
            parent,
            dir,
            name: name.into(),
            path: Path::new(BASE).join(name),
            inode: id(st),
        };
        fixture.recheck()?;
        Ok(fixture)
    }
    pub fn recheck(&self) -> R<()> {
        let st = fstat_leaf(&self.parent, &self.name)?;
        if private_dir(&st) && id(st) == self.inode {
            Ok(())
        } else {
            Err("fixture-directory-changed")
        }
    }
    pub fn lease(&self) -> R<ProfileLease> {
        self.recheck()?;
        let lease = ProfileLease::try_acquire(&self.path).map_err(|e| match e {
            LeaseError::Busy => "busy",
            _ => "fixture-lease-unavailable",
        })?;
        self.recheck()?;
        Ok(lease)
    }
    pub fn socket_path(&self) -> R<PathBuf> {
        self.recheck()?;
        let full = self.path.join(SOCKET);
        if full.as_os_str().as_encoded_bytes().len() >= 108 {
            Err("fixture-socket-path-too-long")
        } else {
            Ok(full)
        }
    }
    pub fn socket_absent(&self) -> R<()> {
        match fs::statat(&self.dir, SOCKET, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => Ok(()),
            Ok(_) => Err("fixture-socket-occupied"),
            _ => Err("fixture-socket-unavailable"),
        }
    }
    pub fn socket_checked(&self) -> R<Identity> {
        self.recheck()?;
        let info = fstat_leaf(&self.dir, SOCKET)?;
        if !private_socket(&info) {
            return Err("fixture-socket-not-private");
        }
        Ok(id(info))
    }
    pub fn socket_guard(&self, identity: Identity) -> Artifact<'_> {
        Artifact {
            parent: self,
            name: SOCKET,
            identity,
            kind: Kind::Socket,
            armed: true,
        }
    }
    pub fn nonce(&self) -> R<String> {
        self.recheck()?;
        let raw = read_leaf(&self.dir, TOKEN, 64)?;
        if !raw
            .iter()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        {
            return Err("fixture-artifact-invalid");
        }
        String::from_utf8(raw).map_err(|_| "fixture-artifact-invalid")
    }
    pub fn nonce_new(&self) -> R<(String, Artifact<'_>)> {
        let fresh = fresh_hex::<32>()?;
        let identity = write_new(&self.dir, TOKEN, fresh.as_bytes())?;
        Ok((
            fresh,
            Artifact {
                parent: self,
                name: TOKEN,
                identity,
                kind: Kind::Regular,
                armed: true,
            },
        ))
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Regular,
    Socket,
}
pub struct Artifact<'a> {
    parent: &'a Profile,
    name: &'static str,
    identity: Identity,
    kind: Kind,
    armed: bool,
}
impl Artifact<'_> {
    fn cleanup(&mut self) -> R<()> {
        if !self.armed {
            return Ok(());
        }
        self.parent.recheck()?;
        let entry = fstat_leaf(&self.parent.dir, self.name)?;
        let shape = match self.kind {
            Kind::Regular => regular(&entry),
            Kind::Socket => private_socket(&entry),
        };
        if !shape || id(entry) != self.identity {
            return Err("fixture-artifact-changed");
        }
        fs::unlinkat(&self.parent.dir, self.name, AtFlags::empty())
            .map_err(|_| "fixture-cleanup-unavailable")?;
        self.armed = false;
        Ok(())
    }
    pub fn remove(mut self) -> R<()> {
        self.cleanup()
    }
}
impl Drop for Artifact<'_> {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}
