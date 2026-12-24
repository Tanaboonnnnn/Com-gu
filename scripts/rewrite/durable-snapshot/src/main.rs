#![forbid(unsafe_code)]

//! Nonsecret disposable Linux snapshot executable. No exported runtime interface.

#[cfg(not(target_os = "linux"))]
fn main() {
    std::process::exit(78);
}

#[cfg(target_os = "linux")]
mod fixture {
    use rustix::fd::OwnedFd;
    use rustix::fs::{self, AtFlags, FileType, FlockOperation, Mode, OFlags, RenameFlags, Stat};
    use rustix::io::Errno;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::num::NonZeroU64;

    const BASE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fixture-cases");
    const MARK: &str = ".synthetic-owner";
    const MARK_BYTES: &[u8] = b"comgu nonsecret snapshot fixture v1\n";
    const STATE: &str = "snapshot.bin";
    const STAGE: &str = "stage.bin";
    const MAGIC: &[u8; 8] = b"CGSNAP01";
    const VERSION: u16 = 1;
    const BYTES: usize = 32;
    const MAX_COUNTER: u64 = 1_000_000;
    const DIRECTORY: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);
    const PRIVATE: Mode = Mode::RUSR.union(Mode::WUSR);
    type R<T> = Result<T, Failure>;
    type Id = (u64, u64);

    #[derive(Clone, Copy, Debug)]
    enum Failure {
        Unsafe,
        Busy,
        Io,
        Invalid,
        Conflict,
        AbandonedStage,
    }
    impl Failure {
        fn label(self) -> &'static str {
            match self {
                Self::Unsafe => "unsafe-fixture",
                Self::Busy => "busy",
                Self::Io => "io-unavailable",
                Self::Invalid => "invalid-format",
                Self::Conflict => "generation-conflict",
                Self::AbandonedStage => "stage-present",
            }
        }
    }
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Variant {
        Zero,
        One,
    }
    impl Variant {
        const fn value(self) -> u8 {
            match self {
                Self::Zero => 0,
                Self::One => 1,
            }
        }
        fn from_byte(value: u8) -> R<Self> {
            match value {
                0 => Ok(Self::Zero),
                1 => Ok(Self::One),
                _ => Err(Failure::Invalid),
            }
        }
    }
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct Snapshot {
        generation: NonZeroU64,
        counter: u64,
        variant: Variant,
    }
    impl Snapshot {
        fn encode(self) -> [u8; BYTES] {
            let mut b = [0; BYTES];
            b[..8].copy_from_slice(MAGIC);
            b[8..10].copy_from_slice(&VERSION.to_be_bytes());
            b[10..12].copy_from_slice(&(BYTES as u16).to_be_bytes());
            b[12..20].copy_from_slice(&self.generation.get().to_be_bytes());
            b[20..28].copy_from_slice(&self.counter.to_be_bytes());
            b[28] = self.variant.value();
            b
        }
        fn decode(b: &[u8]) -> R<Self> {
            if b.len() != BYTES
                || &b[..8] != MAGIC
                || b[8..10] != VERSION.to_be_bytes()
                || b[10..12] != (BYTES as u16).to_be_bytes()
                || b[29..] != [0, 0, 0]
            {
                return Err(Failure::Invalid);
            }
            let g = u64::from_be_bytes(b[12..20].try_into().map_err(|_| Failure::Invalid)?);
            let generation = NonZeroU64::new(g).ok_or(Failure::Invalid)?;
            let counter = u64::from_be_bytes(b[20..28].try_into().map_err(|_| Failure::Invalid)?);
            if counter > MAX_COUNTER {
                return Err(Failure::Invalid);
            }
            let variant = Variant::from_byte(b[28])?;
            Ok(Self {
                generation,
                counter,
                variant,
            })
        }
    }
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Expected {
        Absent,
        Generation(NonZeroU64),
    }
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Fault {
        None,
        BeforeRename,
        AfterRename,
        AfterDirSync,
        UnconfirmedSync,
    }
    impl Fault {
        fn parse(value: &str) -> Option<Self> {
            Some(match value {
                "none" => Self::None,
                "before-rename" => Self::BeforeRename,
                "after-rename" => Self::AfterRename,
                "after-dir-sync" => Self::AfterDirSync,
                "unconfirmed-sync" => Self::UnconfirmedSync,
                _ => return None,
            })
        }
        fn barrier(self, when: Self, label: &'static str) -> R<()> {
            if self != when {
                return Ok(());
            }
            let mut stdout = std::io::stdout().lock();
            writeln!(stdout, "barrier:{label}").map_err(|_| Failure::Io)?;
            stdout.flush().map_err(|_| Failure::Io)?;
            drop(stdout);
            let mut marker = [0];
            std::io::stdin()
                .lock()
                .read_exact(&mut marker)
                .map_err(|_| Failure::Io)?;
            if marker != *b"G" {
                return Err(Failure::Io);
            }
            Ok(())
        }
    }
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Outcome {
        Committed(NonZeroU64),
        Unconfirmed(NonZeroU64),
    }

    fn id(st: &Stat) -> Id {
        (st.st_dev, st.st_ino)
    }
    fn owner(st: &Stat) -> bool {
        st.st_uid == rustix::process::geteuid().as_raw()
    }
    fn safe_name(name: &str) -> bool {
        name.strip_prefix("snap-")
            .and_then(|s| s.split_once('-'))
            .is_some_and(|(pid, nonce)| {
                [pid, nonce].iter().all(|piece| {
                    (1..=20).contains(&piece.len()) && piece.bytes().all(|b| b.is_ascii_digit())
                })
            })
    }
    fn descriptor_state(st: &Stat) -> (Id, i64, i64, u64, i64, u64) {
        (
            id(st),
            st.st_size,
            st.st_mtime,
            st.st_mtime_nsec,
            st.st_ctime,
            st.st_ctime_nsec,
        )
    }
    fn fs_ok<T>(value: rustix::io::Result<T>) -> R<T> {
        value.map_err(|_| Failure::Io)
    }
    fn private_file(s: &Stat) -> bool {
        owner(s)
            && FileType::from_raw_mode(s.st_mode) == FileType::RegularFile
            && s.st_nlink == 1
            && s.st_mode & 0o7777 == 0o600
    }
    fn read_relative(dir: &OwnedFd, name: &str, ceiling: usize) -> R<Option<(Id, Vec<u8>)>> {
        let f = match fs::openat(
            dir,
            name,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        ) {
            Ok(fd) => fd,
            Err(Errno::NOENT) => return Ok(None),
            Err(_) => return Err(Failure::Unsafe),
        };
        let before = fs_ok(fs::fstat(&f))?;
        if !private_file(&before) {
            return Err(Failure::Unsafe);
        }
        if !usize::try_from(before.st_size).is_ok_and(|size| size <= ceiling) {
            return Err(Failure::Invalid);
        }
        let mut file = File::from(f);
        let mut bytes = Vec::with_capacity(ceiling);
        (&mut file)
            .take((ceiling + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| Failure::Io)?;
        let after = fs_ok(fs::fstat(&file))?;
        if !private_file(&after) || descriptor_state(&before) != descriptor_state(&after) {
            return Err(Failure::Io);
        }
        if bytes.len() > ceiling {
            return Err(Failure::Invalid);
        }
        Ok(Some((id(&after), bytes)))
    }

    /// The fixture binary's entire authority. A cooperative flock belongs to
    /// this exact opened directory inode, also used for every subsequent I/O.
    /// Not the product's ProfileLease protocol or a way to select user paths.
    struct FixtureOwner {
        dir: OwnedFd,
    }
    impl FixtureOwner {
        fn acquire(name: &str) -> R<Self> {
            if !safe_name(name) {
                return Err(Failure::Unsafe);
            }
            let base = fs::open(BASE, DIRECTORY, Mode::empty()).map_err(|_| Failure::Unsafe)?;
            let b = fs_ok(fs::fstat(&base))?;
            if !owner(&b) || b.st_mode & 0o022 != 0 {
                return Err(Failure::Unsafe);
            }
            let dir =
                fs::openat(&base, name, DIRECTORY, Mode::empty()).map_err(|_| Failure::Unsafe)?;
            let st = fs_ok(fs::fstat(&dir))?;
            if !owner(&st) || st.st_mode & 0o7777 != 0o700 {
                return Err(Failure::Unsafe);
            }
            match fs::flock(&dir, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => (),
                Err(Errno::AGAIN) => return Err(Failure::Busy),
                _ => return Err(Failure::Io),
            }
            let marker = read_relative(&dir, MARK, MARK_BYTES.len())?.ok_or(Failure::Unsafe)?;
            if marker.1 != MARK_BYTES {
                return Err(Failure::Unsafe);
            }
            Ok(Self { dir })
        }
        fn current(&self) -> R<Option<(Id, Snapshot)>> {
            read_relative(&self.dir, STATE, BYTES)?
                .map(|(witness, bytes)| Snapshot::decode(&bytes).map(|data| (witness, data)))
                .transpose()
        }
        fn commit(
            &self,
            expected: Expected,
            counter: u64,
            variant: Variant,
            fault: Fault,
        ) -> R<Outcome> {
            if counter > MAX_COUNTER {
                return Err(Failure::Invalid);
            }
            let prior = self.current()?;
            let generation = match (expected, prior) {
                (Expected::Absent, None) => NonZeroU64::MIN,
                (Expected::Generation(g), Some((_, old))) if g == old.generation => g
                    .get()
                    .checked_add(1)
                    .and_then(NonZeroU64::new)
                    .ok_or(Failure::Conflict)?,
                _ => return Err(Failure::Conflict),
            };
            let next = Snapshot {
                generation,
                counter,
                variant,
            };
            let data = next.encode();
            let fd = match fs::openat(
                &self.dir,
                STAGE,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                PRIVATE,
            ) {
                Ok(owned) => owned,
                Err(Errno::EXIST) => return Err(Failure::AbandonedStage),
                _ => return Err(Failure::Io),
            };
            let st = fs_ok(fs::fstat(&fd))?;
            if !private_file(&st) {
                return Err(Failure::Unsafe);
            }
            let staged = id(&st);
            let mut staged_file = File::from(fd);
            staged_file.write_all(&data).map_err(|_| Failure::Io)?;
            staged_file.sync_all().map_err(|_| Failure::Io)?;
            fault.barrier(Fault::BeforeRename, "before-rename")?;
            if self.current()? != prior {
                return Err(Failure::Conflict);
            }
            let temp = fs_ok(fs::statat(&self.dir, STAGE, AtFlags::SYMLINK_NOFOLLOW))?;
            if !private_file(&temp) || id(&temp) != staged || temp.st_size != BYTES as i64 {
                return Err(Failure::Unsafe);
            }
            // Both names are fixed single leaves of exactly the held fd.
            // This fixture assumes cooperating writers and does not claim
            // lock/compare semantics against hostile same-account changes.
            let publish = if prior.is_none() {
                fs::renameat_with(&self.dir, STAGE, &self.dir, STATE, RenameFlags::NOREPLACE)
            } else {
                fs::renameat(&self.dir, STAGE, &self.dir, STATE)
            };
            let unconfirmed = Outcome::Unconfirmed(generation);
            if publish.is_err() {
                return Ok(unconfirmed);
            }
            if fault.barrier(Fault::AfterRename, "after-rename").is_err()
                || self.current().ok().flatten() != Some((staged, next))
            {
                return Ok(unconfirmed);
            }
            // Injection represents absence of a successful sync; never calls
            // it success or claims the device genuinely returned an I/O error.
            if fault == Fault::UnconfirmedSync || fs::fsync(&self.dir).is_err() {
                return Ok(unconfirmed);
            }
            if fault
                .barrier(Fault::AfterDirSync, "after-dir-sync")
                .is_err()
            {
                return Ok(unconfirmed);
            }
            Ok(Outcome::Committed(generation))
        }
    }

    pub fn run() -> i32 {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        let values: Option<Vec<&str>> = args.iter().map(|arg| arg.to_str()).collect();
        let Some(values) = values else { return 2 };
        let (name, command) = match values.as_slice() {
            [name, "read"] => (*name, None),
            [name, "commit", generation, count, variant, fault] => {
                let expected = if *generation == "absent" {
                    Expected::Absent
                } else if let Ok(g) = generation.parse::<NonZeroU64>() {
                    Expected::Generation(g)
                } else {
                    return 2;
                };
                let Ok(n) = count.parse::<u64>() else {
                    return 2;
                };
                let variant = match *variant {
                    "0" => Variant::Zero,
                    "1" => Variant::One,
                    _ => return 2,
                };
                let Some(fault) = Fault::parse(fault) else {
                    return 2;
                };
                (*name, Some((expected, n, variant, fault)))
            }
            _ => return 2,
        };
        let action = FixtureOwner::acquire(name).and_then(|owner| {
            if let Some((g, n, v, fault)) = command {
                match owner.commit(g, n, v, fault)? {
                    Outcome::Committed(seq) => {
                        println!("committed:{seq}");
                        Ok(0)
                    }
                    Outcome::Unconfirmed(seq) => {
                        println!("durability-unconfirmed:{seq}");
                        Ok(4)
                    }
                }
            } else {
                match owner.current()? {
                    Some((_, s)) => println!(
                        "snapshot:{}:{}:{}",
                        s.generation,
                        s.counter,
                        s.variant.value()
                    ),
                    None => println!("absent"),
                }
                Ok(0)
            }
        });
        match action {
            Ok(code) => code,
            Err(e) => {
                println!("{}", e.label());
                3
            }
        }
    }
}
#[cfg(target_os = "linux")]
fn main() {
    std::process::exit(fixture::run());
}
