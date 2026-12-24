#![forbid(unsafe_code)]
//! Dedicated test-only process. No arguments can select profiles or paths.

#[cfg(not(target_os = "linux"))]
fn main() {
    std::process::exit(78);
}

#[cfg(target_os = "linux")]
#[path = "../../tests/support/mod.rs"]
mod support;

#[cfg(target_os = "linux")]
mod linux {
    use super::support;

    use comgu_local_control::Challenge;
    use comgu_profile::{LeaseError, ProfileLease};
    use comgu_status_composition::serve_once;
    use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
    use rustix::io::Errno;
    use std::{fs::File, io::Write, time::Duration};
    use support::{Fixture, Identity, KEY, WRONG, frame, id, same_uid};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{UnixListener, UnixStream};
    use tokio::time::timeout;

    const SOCKET: &str = "s.sock";
    impl Fixture {
        fn fd(&self) -> &rustix::fd::OwnedFd {
            &self.directory
        }
    }

    const ACCEPT: Duration = Duration::from_secs(2);
    const CLIENT: Duration = Duration::from_secs(4);
    const BIRTH_MASK: Mode = Mode::XUSR.union(Mode::RWXG).union(Mode::RWXO);
    type Result<T> = std::result::Result<T, String>;

    fn stat(f: &Fixture, name: &str) -> std::result::Result<fs::Stat, Errno> {
        fs::statat(f.fd(), name, AtFlags::SYMLINK_NOFOLLOW)
    }
    fn socket_node(s: &fs::Stat) -> bool {
        same_uid(s) && FileType::from_raw_mode(s.st_mode) == FileType::Socket && s.st_nlink == 1
    }
    fn exact_private_socket(s: &fs::Stat, id_on_bind: Identity) -> bool {
        socket_node(s) && id(*s) == id_on_bind && s.st_mode & 0o7777 == 0o600
    }
    fn regular(s: &fs::Stat, kind: FileType) -> bool {
        same_uid(s)
            && FileType::from_raw_mode(s.st_mode) == kind
            && s.st_nlink == 1
            && s.st_mode & 0o7777 == 0o600
    }
    fn private_open(f: &Fixture, name: &str) -> Result<OwnedMarker> {
        let mode = Mode::RWXU | Mode::RWXG | Mode::RWXO;
        let fd = fs::openat(
            f.fd(),
            name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            mode,
        )
        .map_err(|e| format!("fixture mode probe open errno {}", e.raw_os_error()))?;
        let node = fs::fstat(&fd).map_err(|_| "fixture probe metadata")?;
        if !regular(&node, FileType::RegularFile) {
            return Err("fixture probe was not born 0600".into());
        }
        Ok(OwnedMarker {
            identity: id(node),
            file: File::from(fd),
        })
    }
    struct OwnedMarker {
        identity: Identity,
        file: File,
    }
    fn remove_regular(f: &Fixture, name: &str, expected: Identity) -> Result<()> {
        let s = stat(f, name).map_err(|_| "known fixture marker missing")?;
        if !f.same_inode() || !regular(&s, FileType::RegularFile) || id(s) != expected {
            return Err("refusing to remove changed fixture marker".into());
        }
        fs::unlinkat(f.fd(), name, AtFlags::empty()).map_err(|_| "fixture marker cleanup".into())
    }
    fn remove_socket(f: &Fixture, witness: Identity, strict_mode: bool) -> Result<()> {
        let s = stat(f, SOCKET).map_err(|_| "known fixture socket missing")?;
        if !f.same_inode()
            || !socket_node(&s)
            || id(s) != witness
            || (strict_mode && !exact_private_socket(&s, witness))
        {
            return Err("refusing to remove another socket".into());
        }
        fs::unlinkat(f.fd(), SOCKET, AtFlags::empty()).map_err(|_| "known socket cleanup".into())
    }

    fn bound(f: &Fixture) -> Result<(UnixListener, Identity)> {
        if !f.same_inode() {
            return Err("fixture namespace changed".into());
        }
        let address = f.path().join(SOCKET);
        if address.as_os_str().as_encoded_bytes().len() >= 108 {
            return Err("fixture path too long".into());
        }
        match stat(f, SOCKET) {
            Ok(_) => return Err("fixture pathname already occupied".into()),
            Err(Errno::NOENT) => (),
            Err(e) => return Err(format!("fixture path lookup errno {}", e.raw_os_error())),
        }
        let listener = UnixListener::bind(address)
            .map_err(|e| format!("AF_UNIX pathname bind errno {:?}", e.raw_os_error()))?;
        let first = stat(f, SOCKET).map_err(|_| "bound fixture node missing")?;
        if !socket_node(&first) {
            return Err("bound node is not an owned fixture socket".into());
        }
        let witness = id(first);
        let now = stat(f, SOCKET).map_err(|_| "bound fixture node no longer present")?;
        if !f.same_inode()
            || !exact_private_socket(&first, witness)
            || !exact_private_socket(&now, witness)
        {
            drop(listener);
            let _ = remove_socket(f, witness, false); // no accepted peer, known own failed node only
            return Err("socket was not born private or identity changed".into());
        }
        Ok((listener, witness))
    }
    async fn exchange(f: &Fixture, correct: bool) -> Result<String> {
        let h = f.host();
        if !matches!(ProfileLease::try_acquire(f.path()), Err(LeaseError::Busy)) {
            return Err("status did not retain the fixture lease".into());
        }
        let (listener, witness) = bound(f)?;
        let node = f.path().join(SOCKET);
        let challenge =
            Challenge::from_verified_profile(KEY).map_err(|_| "invalid synthetic challenge")?;
        let owner = async {
            let before_accept = stat(f, SOCKET).map_err(|_| "socket missing before accept")?;
            if !f.same_inode() || !exact_private_socket(&before_accept, witness) {
                return Err("private socket identity changed before accept".to_owned());
            }
            let (stream, _) = timeout(ACCEPT, listener.accept())
                .await
                .map_err(|_| "fixture accept timeout")?
                .map_err(|_| "fixture accept unavailable")?;
            drop(listener);
            let peer = stream
                .peer_cred()
                .map_err(|_| "fixture peer UID unavailable")?;
            if peer.uid() != rustix::process::geteuid().as_raw() {
                return Err("wrong fixture UID".into());
            }
            serve_once(stream, &challenge, &h)
                .await
                .map_err(|_| "fixture exchange failed".into())
        };
        let client = async {
            timeout(CLIENT, async {
                let mut stream = UnixStream::connect(&node)
                    .await
                    .map_err(|_| "fixture client connect")?;
                if stream
                    .peer_cred()
                    .map_err(|_| "fixture server UID unavailable")?
                    .uid()
                    != rustix::process::geteuid().as_raw()
                {
                    return Err("wrong fixture server UID".to_owned());
                }
                let req = if correct {
                    frame(KEY, "status") + &frame(KEY, "status")
                } else {
                    frame(WRONG, "status")
                };
                stream
                    .write_all(req.as_bytes())
                    .await
                    .map_err(|_| "fixture client write")?;
                let mut out = String::new();
                stream
                    .take(256)
                    .read_to_string(&mut out)
                    .await
                    .map_err(|_| "fixture client read")?;
                Ok(out)
            })
            .await
            .map_err(|_| "fixture client deadline")?
        };
        let (served, out) = tokio::join!(owner, client);
        remove_socket(f, witness, true)?;
        if !matches!(stat(f, SOCKET), Err(Errno::NOENT))
            || !matches!(ProfileLease::try_acquire(f.path()), Err(LeaseError::Busy))
        {
            return Err("fixture socket cleanup or lease reconciliation failed".into());
        }
        h.shutdown().map_err(|_| "fixture local shutdown")?;
        ProfileLease::try_acquire(f.path()).map_err(|_| "fixture lease did not release")?;
        served?;
        out
    }

    pub fn run() -> Result<String> {
        let args: Vec<_> = std::env::args().skip(1).collect();
        let [mode] = args.as_slice() else {
            return Err("expected one fixed fixture mode".into());
        };
        if !matches!(
            mode.as_str(),
            "mode-check" | "correct" | "wrong" | "occupied"
        ) {
            return Err("unknown fixture mode".into());
        }
        let fixture = Fixture::new();
        if !fixture.same_inode() {
            return Err("owner-only fixture not established".into());
        }
        // main is still single threaded: no Tokio runtime, status worker or
        // test harness threads exist in this executable before this call.
        // The test parent never changes its mask. Keep this mask through exit.
        rustix::process::umask(BIRTH_MASK);
        match mode.as_str() {
            "mode-check" => {
                let marker = private_open(&fixture, "mode-probe")?;
                remove_regular(&fixture, "mode-probe", marker.identity)?;
                Ok("MODE_0600\n".into())
            }
            "occupied" => {
                let mut marker = private_open(&fixture, SOCKET)?;
                marker
                    .file
                    .write_all(b"known inert synthetic sentinel")
                    .map_err(|_| "fixture marker write")?;
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| "fixture runtime")?;
                let before = stat(&fixture, SOCKET).map_err(|_| "fixture marker absent")?;
                let failed = rt
                    .block_on(async { bound(&fixture) })
                    .is_err_and(|e| e == "fixture pathname already occupied");
                let after = stat(&fixture, SOCKET).map_err(|_| "occupied node disappeared")?;
                if !failed
                    || id(before) != marker.identity
                    || id(after) != marker.identity
                    || std::fs::read(fixture.path().join(SOCKET))
                        .map_err(|_| "fixture marker read")?
                        != b"known inert synthetic sentinel"
                {
                    return Err("occupied fixture was changed".into());
                }
                remove_regular(&fixture, SOCKET, marker.identity)?;
                Ok("OCCUPIED_UNCHANGED\n".into())
            }
            "correct" | "wrong" => {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| "fixture runtime")?;
                rt.block_on(exchange(&fixture, mode == "correct"))
            }
            _ => Err("unknown fixture mode".into()),
        }
    }
}

#[cfg(target_os = "linux")]
fn main() {
    match linux::run() {
        Ok(value) => print!("{value}"),
        Err(reason) => {
            eprintln!("{reason}");
            std::process::exit(3);
        }
    }
}
