#![forbid(unsafe_code)]
#[cfg(not(target_os = "linux"))]
fn main() {
    std::process::exit(78);
}

#[cfg(target_os = "linux")]
mod linux {
    use comgu_legacy_dry_run_candidate::{
        Assessment, ExistingProfile, GeminiStoredMode, InertEvidence, LegacyInput, PairingEvidence,
        RouteEvidence, assess,
    };
    use rustix::fd::OwnedFd;
    use rustix::fs::{
        self, AtFlags, Dir, FileType, FlockOperation, Mode, OFlags, RenameFlags, Stat,
    };
    use rustix::io::Errno;
    use serde::{Deserialize, Serialize};
    use serde_json::{Value, json};
    use std::collections::BTreeMap;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::path::Path;

    const PARENT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/harness/staging-acceptance");
    const PIN: &str = "11bcbf23d30b2332483e78bbcd29b3be6cebdbb6";
    const LIMIT: usize = 512 * 1024;
    const ROUTE: &str = "gemini-zrok-route.json";
    const RESUME: &str = "gemini-zrok-resume.json";
    const INPUTS: [&str; 4] = ["config.json", "activity.jsonl", ROUTE, RESUME];
    const OUTPUTS: [&str; 3] = ["settings.json", "activity.jsonl", "route-evidence.json"];
    const READ_DIR: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::CLOEXEC)
        .union(OFlags::NOFOLLOW);
    const PRIVATE_DIR: Mode = Mode::RUSR.union(Mode::WUSR).union(Mode::XUSR);
    const PRIVATE_FILE: Mode = Mode::RUSR.union(Mode::WUSR);
    type Status = &'static str;
    type R<T> = Result<T, Status>;
    type Snapshot = BTreeMap<&'static str, Vec<u8>>;
    const IO: Status = "invalid-fixture-or-io";

    #[derive(PartialEq, Eq)]
    struct FileStamp {
        dev: u64,
        ino: u64,
        mode: u32,
        links: u64,
        size: i64,
        mtime: i64,
        mtime_ns: u64,
        ctime: i64,
        ctime_ns: u64,
    }
    fn fid(s: &Stat) -> FileStamp {
        FileStamp {
            dev: s.st_dev,
            ino: s.st_ino,
            mode: s.st_mode,
            links: s.st_nlink,
            size: s.st_size,
            mtime: s.st_mtime,
            mtime_ns: s.st_mtime_nsec,
            ctime: s.st_ctime,
            ctime_ns: s.st_ctime_nsec,
        }
    }
    fn fs_ok<T>(op: rustix::io::Result<T>) -> R<T> {
        op.map_err(|_| IO)
    }

    fn owner(s: &Stat) -> bool {
        s.st_uid == rustix::process::geteuid().as_raw()
    }
    fn dir_ok(fd: &OwnedFd) -> R<()> {
        let s = fs_ok(fs::fstat(fd))?;
        if owner(&s)
            && FileType::from_raw_mode(s.st_mode) == FileType::Directory
            && s.st_mode & 0o7777 == PRIVATE_DIR.bits()
        {
            Ok(())
        } else {
            Err("unsafe-fixture-directory")
        }
    }
    fn file_ok(fd: &OwnedFd, bound: usize) -> R<Stat> {
        let s = fs_ok(fs::fstat(fd))?;
        if owner(&s)
            && FileType::from_raw_mode(s.st_mode) == FileType::RegularFile
            && s.st_mode & 0o7777 == PRIVATE_FILE.bits()
            && s.st_nlink == 1
            && usize::try_from(s.st_size).is_ok_and(|n| n <= bound)
        {
            Ok(s)
        } else {
            Err(IO)
        }
    }
    fn dir(parent: &OwnedFd, name: &str) -> R<Option<OwnedFd>> {
        match fs::openat(parent, name, READ_DIR, Mode::empty()) {
            Err(Errno::NOENT) => Ok(None),
            Ok(fd) => {
                dir_ok(&fd)?;
                Ok(Some(fd))
            }
            _ => Err("unsafe-fixture-directory"),
        }
    }
    fn require_dir(parent: &OwnedFd, name: &str) -> R<OwnedFd> {
        dir(parent, name)?.ok_or("missing-fixture-directory")
    }
    fn want_dir(parent: &OwnedFd, name: &str) -> R<OwnedFd> {
        match fs::mkdirat(parent, name, PRIVATE_DIR) {
            Ok(()) => fs_ok(fs::fsync(parent))?,
            Err(Errno::EXIST) => (),
            _ => return Err(IO),
        }
        require_dir(parent, name)
    }
    fn read(parent: &OwnedFd, name: &str, bound: usize) -> R<Option<Vec<u8>>> {
        let fd = match fs::openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW,
            Mode::empty(),
        ) {
            Err(Errno::NOENT) => return Ok(None),
            Ok(fd) => fd,
            _ => return Err(IO),
        };
        let before = file_ok(&fd, bound)?;
        let mut contents = Vec::new();
        let mut handle = File::from(fd);
        (&mut handle)
            .take((bound + 1) as u64)
            .read_to_end(&mut contents)
            .map_err(|_| IO)?;
        let fd: OwnedFd = handle.into();
        let after = file_ok(&fd, bound)?;
        if contents.len() > bound || fid(&before) != fid(&after) {
            return Err(IO);
        }
        Ok(Some(contents))
    }
    fn write(parent: &OwnedFd, name: &str, data: &[u8], fault_short: bool) -> R<()> {
        let fd = fs_ok(fs::openat(
            parent,
            name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW,
            PRIVATE_FILE,
        ))?;
        file_ok(&fd, LIMIT)?;
        let mut f = File::from(fd);
        f.set_len(0).map_err(|_| IO)?;
        if fault_short {
            f.write_all(&data[..7]).map_err(|_| IO)?;
            f.sync_all().map_err(|_| IO)?;
            fs_ok(fs::fsync(parent))?;
            return Err("write-incomplete");
        }
        f.write_all(data).map_err(|_| IO)?;
        f.sync_all().map_err(|_| IO)
    }
    fn inventory_matches(
        parent: &OwnedFd,
        names: impl IntoIterator<Item = &'static str>,
    ) -> R<bool> {
        let mut wanted: std::collections::BTreeSet<_> = names.into_iter().collect();
        let iter = fs_ok(Dir::read_from(parent))?;
        for entry in iter {
            let entry = fs_ok(entry)?;
            let key = entry.file_name().to_str().map_err(|_| IO)?;
            if key != "." && key != ".." && !wanted.remove(key) {
                return Ok(false);
            }
        }
        Ok(wanted.is_empty())
    }
    fn move_generation(parent: &OwnedFd, src: &str, dst: &str) -> R<()> {
        match fs::renameat_with(parent, src, parent, dst, RenameFlags::NOREPLACE) {
            Ok(()) => fs_ok(fs::fsync(parent)),
            Err(Errno::EXIST) => Err("destination-already-exists"),
            _ => Err(IO),
        }
    }
    fn verify(dir: &OwnedFd, expected: &Snapshot) -> R<bool> {
        if !inventory_matches(dir, expected.keys().copied())? {
            return Ok(false);
        }
        for (&name, bytes) in expected {
            if read(dir, name, LIMIT)?.as_ref() != Some(bytes) {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn valid_current_shape(current: &OwnedFd) -> R<bool> {
        if !inventory_matches(current, OUTPUTS)? {
            return Ok(false);
        }
        for name in OUTPUTS {
            if read(current, name, LIMIT)?.is_none() {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn wire(value: &impl Serialize) -> R<Vec<u8>> {
        let mut bytes = serde_json::to_vec(value).map_err(|_| IO)?;
        bytes.push(b'\n');
        Ok(bytes)
    }
    fn crash(fault: &str, point: &str) {
        if fault == point {
            std::process::exit(75);
        }
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Fixture {
        kind: String,
        reference: String,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "kebab-case")]
    enum Phase {
        BackupReady,
        Staged,
        Committed,
        RollingBack,
        RolledBack,
    }
    #[derive(Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Journal {
        schema: u8,
        phase: Phase,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Resume {
        schema: u8,
        active: bool,
    }

    struct Run {
        root: OwnedFd, // flock held on the exact fixture directory inode through entire operation
        legacy_read: OwnedFd,
    }
    impl Run {
        fn open(path: &Path) -> R<Self> {
            if path.parent() != Some(Path::new(PARENT)) {
                return Err("refusing-nonfixture-root");
            }
            let name = path
                .file_name()
                .and_then(|p| p.to_str())
                .filter(|p| p.starts_with(".comgu-acceptance-"))
                .ok_or("refusing-nonfixture-root")?;
            let anchor = fs_ok(fs::open(PARENT, READ_DIR, Mode::empty()))?;
            let a = fs_ok(fs::fstat(&anchor))?;
            if !owner(&a) || a.st_mode & 0o022 != 0 {
                return Err("refusing-nonfixture-root");
            }
            let root = require_dir(&anchor, name)?;
            match fs::flock(&root, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => (),
                Err(Errno::AGAIN) => return Err("test-profile-busy"),
                Err(_) => return Err(IO),
            }
            let raw = read(&root, "fixture.json", 4096)?.ok_or("unsupported-reference")?;
            let f: Fixture = serde_json::from_slice(&raw).map_err(|_| "unsupported-reference")?;
            if f.kind != "synthetic-only" || f.reference != PIN {
                return Err("unsupported-reference");
            }
            let legacy_read = require_dir(&root, "legacy")?;
            Ok(Self { root, legacy_read })
        }
        fn input_files(&self) -> R<Snapshot> {
            let mut result = Snapshot::new();
            for name in INPUTS {
                match read(
                    &self.legacy_read,
                    name,
                    if matches!(name, ROUTE | RESUME) {
                        4096
                    } else {
                        LIMIT
                    },
                ) {
                    Ok(Some(bytes)) => {
                        result.insert(name, bytes);
                    }
                    Ok(None) if name == "config.json" => return Err("missing-existing-settings"),
                    Ok(None) if name == "activity.jsonl" => {
                        return Err("missing-test-event-fixture");
                    }
                    Ok(None) => (),
                    Err(_) if matches!(name, ROUTE | RESUME) => return Err("unreadable-route"),
                    Err(_) => return Err("unreadable-source"),
                }
            }
            Ok(result)
        }
        fn phase(state: &OwnedFd) -> R<Option<Phase>> {
            let Some(bytes) = read(state, "journal.json", 4096)? else {
                return Ok(None);
            };
            let j: Journal = serde_json::from_slice(&bytes).map_err(|_| "invalid-journal")?;
            if j.schema != 1 {
                return Err("invalid-journal");
            }
            Ok(Some(j.phase))
        }
        fn checkpoint(state: &OwnedFd, phase: Phase) -> R<()> {
            let bytes = wire(&Journal { schema: 1, phase })?;
            write(state, "journal.tmp", &bytes, false)?;
            fs_ok(fs::renameat(state, "journal.tmp", state, "journal.json"))?;
            fs_ok(fs::fsync(state))
        }
        fn backup(state: &OwnedFd, inputs: &Snapshot) -> R<()> {
            if let Some(b) = dir(state, "backup")? {
                return if verify(&b, inputs)? {
                    Ok(())
                } else {
                    Err("source-or-backup-changed")
                };
            }
            let stage = want_dir(state, "backup-building")?;
            for (&name, bytes) in inputs {
                write(&stage, name, bytes, false)?;
            }
            if !verify(&stage, inputs)? {
                return Err("source-or-backup-changed");
            }
            fs_ok(fs::fsync(&stage))?;
            move_generation(state, "backup-building", "backup")
        }
        fn project(raw: &Snapshot) -> R<Snapshot> {
            let has_zrok = raw.contains_key(ROUTE);
            let stopped = raw
                .get(RESUME)
                .and_then(|b| serde_json::from_slice::<Resume>(b).ok())
                .is_some_and(|record| record.schema == 1 && !record.active);
            let (route, state) = match (has_zrok, stopped) {
                (false, _) => (RouteEvidence::NoMarker, "missing"),
                (true, true) => (RouteEvidence::ExplicitlyStopped, "saved-stop"),
                (true, false) => (RouteEvidence::SavedOnly, "saved-unverified"),
            };
            let inert = InertEvidence {
                tailscale: RouteEvidence::NoMarker,
                zrok: route,
                gemini_pairing: PairingEvidence::NoArtifactObserved,
            };
            let result = assess(LegacyInput::Existing(ExistingProfile {
                config_json: raw.get("config.json").map(Vec::as_slice),
                inert,
            }));
            let Assessment::Projection(p) = result else {
                return Err("would-need-config-recovery");
            };
            let roots:Vec<Value>=p.roots.iter().map(|r|json!({
                "index":r.input_index, "coreEnabledPreference":r.core_enabled_preference,
                "geminiPreference":match r.gemini_stored {
                    GeminiStoredMode::Off=>"off",GeminiStoredMode::Read=>"read",GeminiStoredMode::Edit=>"edit",
                    GeminiStoredMode::LegacySelectionNeedsVerification=>"legacy-unverified",
                }
            })).collect();
            let normalized = wire(&json!({"schema":1,"inert":true,
                "legacyReadOnlyPreference":p.read_only,"rootLabels":roots}))?;
            let mut output = Snapshot::new();
            output.insert("settings.json", normalized);
            // For this *synthetic* harness prove one known test event can move without
            // duplication. It must not accept/replay unrelated raw production history.
            let history = raw
                .get("activity.jsonl")
                .ok_or("missing-test-event-fixture")?;
            if history != b"{\"eventId\":\"only-synthetic-event\",\"result\":\"interrupted\"}\n" {
                return Err("missing-test-event-fixture");
            }
            output.insert("activity.jsonl", history.clone());
            output.insert(
                "route-evidence.json",
                wire(&json!({"zrok":state,"activation":"none"}))?,
            );
            Ok(output)
        }
        fn migrate(&self, fault: &str) -> R<Status> {
            let initial = dir(&self.root, "state")?;
            let phase = initial.as_ref().map(Self::phase).transpose()?.flatten();
            if let Some(state) = &initial {
                match phase {
                    Some(Phase::RolledBack) => {
                        if dir(state, "current")?.is_some() || dir(state, "retired")?.is_none() {
                            return Err("invalid-rolled-back-generation");
                        }
                        return Ok("already-rolled-back");
                    }
                    Some(Phase::RollingBack) => return Err("rollback-needs-reconciliation"),
                    Some(Phase::Committed) => {
                        let active = dir(state, "current")?.ok_or("invalid-current-generation")?;
                        if !valid_current_shape(&active)? {
                            return Err("invalid-current-generation");
                        }
                        return Ok("already-committed");
                    }
                    _ => (),
                }
            }
            let source = self.input_files()?;
            let projected = Self::project(&source)?;
            let state = match initial {
                Some(s) => s,
                None => want_dir(&self.root, "state")?,
            };
            if let Some(current) = dir(&state, "current")? {
                if phase != Some(Phase::Staged)
                    || dir(&state, "staging")?.is_some()
                    || dir(&state, "backup")?.is_none()
                    || !verify(&current, &projected)?
                {
                    return Err("unverified-already-visible-generation");
                }
                Self::backup(&state, &source)?;
                Self::checkpoint(&state, Phase::Committed)?;
                return Ok("reconciled");
            }
            Self::backup(&state, &source)?;
            Self::checkpoint(&state, Phase::BackupReady)?;
            crash(fault, "after-backup");
            let stage = want_dir(&state, "staging")?;
            if fault == "half-route" {
                let b = source.get(ROUTE).ok_or("unreadable-route")?;
                write(&stage, "route.partial", &b[..b.len() / 2], false)?;
                fs_ok(fs::fsync(&stage))?;
                crash(fault, "half-route");
            }
            if read(&stage, "route.partial", 4096)?.is_some() {
                fs_ok(fs::unlinkat(&stage, "route.partial", AtFlags::empty()))?;
            }
            for name in ["settings.json", "activity.jsonl", "route-evidence.json"] {
                let data = projected.get(name).ok_or(IO)?;
                write(
                    &stage,
                    name,
                    data,
                    fault == "short-settings" && name == "settings.json",
                )?;
            }
            if !verify(&stage, &projected)? {
                return Err(IO);
            }
            if self.input_files()? != source {
                return Err("source-or-backup-changed");
            }
            fs_ok(fs::fsync(&stage))?;
            Self::checkpoint(&state, Phase::Staged)?;
            crash(fault, "after-stage");
            move_generation(&state, "staging", "current")?;
            crash(fault, "after-promotion");
            Self::checkpoint(&state, Phase::Committed)?;
            Ok("committed")
        }
        fn rollback(&self, fault: &str) -> R<Status> {
            let s = require_dir(&self.root, "state")?;
            let phase = Self::phase(&s)?;
            let current = dir(&s, "current")?;
            let retired = dir(&s, "retired")?;
            match phase {
                Some(Phase::RolledBack) if current.is_none() && retired.is_some() => {
                    return Ok("already-rolled-back");
                }
                Some(Phase::RolledBack) => return Err("invalid-rolled-back-generation"),
                Some(Phase::Committed) => {
                    let anticipated = current.as_ref().ok_or("ambiguous-rollback-generation")?;
                    if retired.is_some() || !valid_current_shape(anticipated)? {
                        return Err("ambiguous-rollback-generation");
                    }
                    Self::checkpoint(&s, Phase::RollingBack)?;
                }
                Some(Phase::RollingBack) => (),
                _ => return Err("no-committed-generation"),
            }
            match (current, retired) {
                (Some(_), None) => {
                    move_generation(&s, "current", "retired")?;
                    crash(fault, "after-retire");
                }
                (None, Some(_)) => (),
                _ => return Err("ambiguous-rollback-generation"),
            }
            Self::checkpoint(&s, Phase::RolledBack)?;
            Ok("rolled-back")
        }
    }
    pub fn main() -> i32 {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        let [p, o, f] = args.as_slice() else {
            return 2;
        };
        let (Some(op), Some(fault)) = (o.to_str(), f.to_str()) else {
            return 2;
        };
        if !matches!(
            (op, fault),
            (
                "migrate",
                "none"
                    | "after-backup"
                    | "after-stage"
                    | "after-promotion"
                    | "half-route"
                    | "short-settings"
            ) | ("rollback", "none" | "after-retire")
        ) {
            return 2;
        }
        let status = Run::open(Path::new(p)).and_then(|r| {
            if op == "migrate" {
                r.migrate(fault)
            } else {
                r.rollback(fault)
            }
        });
        let (code, label) = match status {
            Ok(s) => (0, s),
            Err("write-incomplete") => (28, "write-incomplete"),
            Err(s) => (3, s),
        };
        println!("{}", json!({"status":label}));
        code
    }
}

#[cfg(target_os = "linux")]
fn main() {
    std::process::exit(linux::main());
}
