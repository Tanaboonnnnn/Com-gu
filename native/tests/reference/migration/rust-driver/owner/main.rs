#![forbid(unsafe_code)]
#[cfg(target_os = "linux")]
#[path = "profile.rs"]
mod profile;
#[cfg(target_os = "linux")]
mod linux {
    use super::profile::{self, Artifact, Profile, R};
    use comgu_local_control::Challenge;
    use comgu_status_composition::serve_once;
    use comgu_status_host_candidate::{MailboxCapacity, StatusHost};
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::fd::{AsFd, OwnedFd};
    use rustix::fs::{self, FileType, Mode, OFlags};
    use rustix::net::{
        AddressFamily, SocketType,
        sockopt::{socket_domain, socket_peercred, socket_type},
    };
    use std::{
        io::{self, Read, Write},
        os::unix::net::UnixStream as StdUnixStream,
        process::{Child, Command, Stdio},
        time::{Duration, Instant},
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{UnixListener, UnixStream},
        time::{sleep, timeout},
    };

    const OPT_IN: &str = "COMGU_DEV_HEADLESS_FIXTURE";
    const NAMED_OPT_IN: &str = "COMGU_DEV_NAMED_STATUS_FIXTURE";
    const CHALLENGE_LEN: usize = 64;
    const HELD: &[u8] = b"{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\"}}\n";
    const DENIED: &[u8] = b"{\"ok\":false,\"error\":\"Control request denied\"}\n";
    const ACCEPT: Duration = Duration::from_secs(3);
    const CLIENT: Duration = Duration::from_secs(4);
    const OWNER_PIPE: Duration = Duration::from_secs(5);
    const BIRTH_MASK: Mode = Mode::XUSR.union(Mode::RWXG).union(Mode::RWXO);
    #[derive(Clone, Copy)]
    enum ModeKind {
        Pair,
        WireDenial,
        Presentation,
        Named,
    }

    fn emit(bytes: &[u8]) -> R<()> {
        let mut out = io::stdout().lock();
        out.write_all(bytes)
            .and_then(|_| out.flush())
            .map_err(|_| "fixture-result-unavailable")
    }
    fn anonymous_pipe(fd: impl AsFd, access: OFlags) -> bool {
        // PIPEFS_MAGIC distinguishes a kernel anonymous pipe from a pathname FIFO.
        fs::fstat(&fd).is_ok_and(|s| FileType::from_raw_mode(s.st_mode) == FileType::Fifo)
            && fs::fstatfs(&fd).is_ok_and(|mount| mount.f_type == 0x5049_5045)
            && fs::fcntl_getfl(&fd).is_ok_and(|flags| flags & OFlags::ACCMODE == access)
    }
    fn read_until(input: impl AsFd, buffer: &mut [u8], deadline: Instant) -> R<usize> {
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or("fixture-pipe-timeout")?;
        let mut watch = [PollFd::new(&input, PollFlags::IN)];
        let wait = Timespec {
            tv_sec: left.as_secs() as _,
            tv_nsec: left.subsec_nanos() as _,
        };
        if poll(&mut watch, Some(&wait)).map_err(|_| "fixture-pipe-unavailable")? == 0 {
            return Err("fixture-pipe-timeout");
        }
        rustix::io::read(input, buffer).map_err(|_| "fixture-pipe-unavailable")
    }
    fn control(expected: &[u8]) -> R<()> {
        control_within(expected, OWNER_PIPE)
    }
    fn control_within(expected: &[u8], allowed: Duration) -> R<()> {
        let stdin = io::stdin();
        let deadline = Instant::now() + allowed;
        for byte in expected {
            let mut next = [0];
            let got = read_until(&stdin, &mut next, deadline).map_err(|e| {
                if e == "fixture-pipe-timeout" {
                    "owner-control-timeout"
                } else {
                    "owner-control-unavailable"
                }
            })?;
            if got != 1 || next[0] != *byte {
                return Err("owner-control-denied");
            }
        }
        Ok(())
    }
    fn handoff() -> R<[u8; CHALLENGE_LEN]> {
        let input = io::stdin();
        if !anonymous_pipe(&input, OFlags::RDONLY) {
            return Err("fixture-handoff-required");
        }
        let deadline = Instant::now() + CLIENT;
        let mut value = [0; CHALLENGE_LEN];
        let mut filled = 0;
        while filled < value.len() {
            let got = read_until(&input, &mut value[filled..], deadline)?;
            if got == 0 {
                return Err("fixture-handoff-invalid");
            }
            filled += got;
        }
        // One value and EOF only; no additional commands, fields or values.
        if read_until(&input, &mut [0; 1], deadline)? != 0
            || !value
                .iter()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        {
            return Err("fixture-handoff-invalid");
        }
        Ok(value)
    }
    fn frame(nonce: &str, probe_denial: bool) -> String {
        let method = if probe_denial { "shutdown" } else { "status" };
        format!("{{\"token\":\"{nonce}\",\"method\":\"{method}\"}}\n")
    }
    fn matching_uid(s: &UnixStream) -> R<()> {
        let actual = s.peer_cred().map_err(|_| "fixture-peer-unavailable")?.uid();
        if actual != rustix::process::geteuid().as_raw() {
            return Err("fixture-peer-denied");
        }
        Ok(())
    }
    struct OwnedChild(Child);
    impl OwnedChild {
        async fn confirm(&mut self) -> R<()> {
            timeout(CLIENT, async {
                loop {
                    if let Some(out) = self
                        .0
                        .try_wait()
                        .map_err(|_| "fixture-client-wait-failed")?
                    {
                        return if out.success() {
                            Ok(())
                        } else {
                            Err("fixture-client-rejected")
                        };
                    }
                    sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .map_err(|_| "fixture-client-timeout")?
        }
    }
    impl Drop for OwnedChild {
        fn drop(&mut self) {
            if matches!(self.0.try_wait(), Ok(None)) {
                // This is exclusively the process just spawned with our paired
                // socket descriptors, never PID lookup or a wire-level action.
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }

    async fn pair_status(h: &StatusHost, probe_denial: bool) -> R<()> {
        // Created after the owner's trusted probe, with no on-disk representation.
        let nonce = profile::fresh_hex::<32>()?;
        let challenge =
            Challenge::from_verified_profile(&nonce).map_err(|_| "fixture-challenge-invalid")?;
        let (server, client) =
            StdUnixStream::pair().map_err(|_| "fixture-socketpair-unavailable")?;
        server
            .set_nonblocking(true)
            .map_err(|_| "fixture-socketpair-unavailable")?;
        let server = UnixStream::from_std(server).map_err(|_| "fixture-socketpair-unavailable")?;
        matching_uid(&server)?;
        let duplex: OwnedFd = client.into();
        let exe = std::env::current_exe().map_err(|_| "fixture-binary-unavailable")?;
        let child = Command::new(exe)
            .arg("_owner")
            .arg(if probe_denial {
                "_pair-denial-child"
            } else {
                "_pair-status-child"
            })
            .env_clear()
            .env(OPT_IN, "1")
            .stdin(Stdio::piped()) // dedicated owner-to-child handoff; not owner stdin
            .stdout(Stdio::from(duplex)) // fixed child fd role: private duplex socket
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "fixture-client-unavailable")?;
        let mut owned = OwnedChild(child);
        let mut writer = owned.0.stdin.take().ok_or("fixture-handoff-unavailable")?;
        if !anonymous_pipe(&writer, OFlags::WRONLY) {
            return Err("fixture-handoff-unavailable");
        }
        writer
            .write_all(nonce.as_bytes())
            .map_err(|_| "fixture-handoff-unavailable")?;
        drop(writer); // the handoff is consumed once, then closed before serving
        serve_once(server, &challenge, h)
            .await
            .map_err(|_| "fixture-status-exchange-failed")?;
        owned.confirm().await
    }

    async fn presentation_status(h: &StatusHost) -> R<()> {
        // Use the existing authenticated one-status transport, but keep its
        // synthetic peer in this same owner child (no grandchild to orphan).
        // No presentation fields travel over this status wire.
        let nonce = profile::fresh_hex::<32>()?;
        let challenge =
            Challenge::from_verified_profile(&nonce).map_err(|_| "fixture-challenge-invalid")?;
        let (server, client) =
            StdUnixStream::pair().map_err(|_| "fixture-socketpair-unavailable")?;
        server
            .set_nonblocking(true)
            .map_err(|_| "fixture-socketpair-unavailable")?;
        client
            .set_nonblocking(true)
            .map_err(|_| "fixture-socketpair-unavailable")?;
        let server = UnixStream::from_std(server).map_err(|_| "fixture-socketpair-unavailable")?;
        let mut client =
            UnixStream::from_std(client).map_err(|_| "fixture-socketpair-unavailable")?;
        matching_uid(&server)?;
        matching_uid(&client)?;
        let exchange = async {
            let status = async {
                client.write_all(frame(&nonce, false).as_bytes()).await?;
                let mut bytes = Vec::with_capacity(128);
                client.take(128).read_to_end(&mut bytes).await?;
                Ok::<_, io::Error>(bytes)
            };
            tokio::join!(serve_once(server, &challenge, h), status)
        };
        let (served, status) = timeout(ACCEPT, exchange)
            .await
            .map_err(|_| "fixture-status-exchange-failed")?;
        served.map_err(|_| "fixture-status-exchange-failed")?;
        if status.map_err(|_| "fixture-status-exchange-failed")? != HELD {
            return Err("fixture-client-status-unverified");
        }
        Ok(())
    }

    fn pair_status_client(probe_denial: bool) -> R<()> {
        // This helper has no profile argument, profile open, or credential reader.
        // fd 1 is only a private connected socket here and never used for diagnostics.
        let fd = rustix::io::dup(io::stdout()).map_err(|_| "fixture-client-stream-unavailable")?;
        let st = fs::fstat(&fd).map_err(|_| "fixture-client-stream-unavailable")?;
        if FileType::from_raw_mode(st.st_mode) != FileType::Socket
            || socket_domain(&fd).ok() != Some(AddressFamily::UNIX)
            || socket_type(&fd).ok() != Some(SocketType::STREAM)
            || socket_peercred(&fd)
                .map_err(|_| "fixture-peer-unavailable")?
                .uid
                .as_raw()
                != rustix::process::geteuid().as_raw()
        {
            return Err("fixture-peer-denied");
        }
        let token = handoff()?;
        let token = std::str::from_utf8(&token).map_err(|_| "fixture-handoff-invalid")?;
        let mut stream = StdUnixStream::from(fd);
        stream
            .set_read_timeout(Some(CLIENT))
            .map_err(|_| "fixture-client-timeout-unavailable")?;
        stream
            .set_write_timeout(Some(CLIENT))
            .map_err(|_| "fixture-client-timeout-unavailable")?;
        stream
            .write_all(frame(token, probe_denial).as_bytes())
            .map_err(|_| "fixture-client-write-unavailable")?;
        let mut reply = Vec::with_capacity(256);
        let read_deadline = Instant::now() + CLIENT;
        let mut block = [0; 64];
        while reply.len() < 256 {
            let remaining = read_deadline
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero())
                .ok_or("fixture-client-timeout")?;
            stream
                .set_read_timeout(Some(remaining))
                .map_err(|_| "fixture-client-timeout-unavailable")?;
            let limit = block.len().min(256 - reply.len());
            let received = stream
                .read(&mut block[..limit])
                .map_err(|_| "fixture-client-read-unavailable")?;
            if received == 0 {
                break;
            }
            reply.extend_from_slice(&block[..received]);
        }
        let expected = if probe_denial { DENIED } else { HELD };
        if reply != expected {
            return Err("fixture-client-status-unverified");
        }
        Ok(())
    }

    fn bind(profile: &Profile) -> R<(UnixListener, Artifact<'_>)> {
        profile.socket_absent()?;
        let address = profile.socket_path()?;
        let listener = UnixListener::bind(address).map_err(|error| {
            if error.raw_os_error() == Some(1) {
                "named-bind-eperm"
            } else {
                "named-bind-unavailable"
            }
        })?;
        let witness = profile.socket_checked()?;
        if profile.socket_checked()? != witness {
            return Err("fixture-socket-identity-changed");
        }
        Ok((listener, profile.socket_guard(witness)))
    }

    async fn named_status(profile: &Profile) -> R<()> {
        let before = profile.socket_checked()?;
        let token = profile.nonce()?;
        let path = profile.socket_path()?;
        let response = timeout(CLIENT, async {
            let mut peer = UnixStream::connect(path)
                .await
                .map_err(|_| "fixture-client-connect-unavailable")?;
            if profile.socket_checked()? != before {
                return Err("fixture-socket-identity-changed");
            }
            matching_uid(&peer)?;
            peer.write_all(frame(&token, false).as_bytes())
                .await
                .map_err(|_| "fixture-client-write-unavailable")?;
            let mut reply = Vec::new();
            peer.take(256)
                .read_to_end(&mut reply)
                .await
                .map_err(|_| "fixture-client-read-unavailable")?;
            Ok::<_, &'static str>(reply)
        })
        .await
        .map_err(|_| "fixture-client-absolute-timeout")??;
        if response != HELD {
            return Err("fixture-client-status-unverified");
        }
        emit(&response)
    }
    fn runtime() -> R<tokio::runtime::Runtime> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "fixture-runtime-unavailable")
    }
    fn start(id: &str, kind: ModeKind) -> R<()> {
        if !anonymous_pipe(io::stdin(), OFlags::RDONLY) {
            return Err("owner-pipe-required");
        }
        let profile = Profile::open(id)?;
        profile.recheck()?;
        // Dedicated developer process only. Scope an owner-only birth mask
        // before constructing any Tokio runtime, worker or socket.
        rustix::process::umask(BIRTH_MASK);
        let lease = profile.lease()?;
        let host = StatusHost::start(
            lease,
            MailboxCapacity::new(1).map_err(|_| "fixture-host-capacity")?,
        )
        .map_err(|_| "fixture-host-unavailable")?;
        let rt = runtime()?;
        match kind {
            ModeKind::Pair | ModeKind::WireDenial => {
                let probe_denial = matches!(kind, ModeKind::WireDenial);
                emit(b"ready:pair\n")?;
                control(b"probe\n")?;
                rt.block_on(pair_status(&host, probe_denial))?;
            }
            ModeKind::Presentation => {
                emit(b"ready:pair\n")?;
                control_within(b"probe\n", crate::view::HANDOFF + Duration::from_secs(1))?;
                rt.block_on(presentation_status(&host))?;
            }
            ModeKind::Named => rt.block_on(async {
                let (nonce, artifact) = profile.nonce_new()?;
                let c = Challenge::from_verified_profile(&nonce)
                    .map_err(|_| "fixture-challenge-invalid")?;
                let (listener, node) = bind(&profile)?;
                let expected = profile.socket_checked()?;
                emit(b"ready:named\n")?;
                if profile.socket_checked()? != expected {
                    return Err("fixture-socket-identity-changed");
                }
                let (stream, _) = timeout(ACCEPT, listener.accept())
                    .await
                    .map_err(|_| "fixture-accept-timeout")?
                    .map_err(|_| "fixture-accept-unavailable")?;
                drop(listener); // exactly one accepted peer
                matching_uid(&stream)?;
                let served = serve_once(stream, &c, &host)
                    .await
                    .map_err(|_| "fixture-status-exchange-failed");
                node.remove()?;
                artifact.remove()?;
                served
            })?,
        }
        emit(match kind {
            ModeKind::Pair | ModeKind::Presentation => b"status:verified\n",
            ModeKind::WireDenial => b"status:mutation-denied\n",
            ModeKind::Named => b"exchange:closed\n",
        })?;
        if matches!(kind, ModeKind::Presentation) {
            crate::view::echo_display_only()?;
        }
        control(b"stop\n")?; // private owner stdin, never through any status socket
        host.shutdown().map_err(|_| "fixture-join-failed")?;
        emit(b"stopped\n")
    }
    pub fn main(args: Vec<std::ffi::OsString>) -> i32 {
        let enabled = std::env::var(OPT_IN).ok().as_deref() == Some("1");
        let Some(decoded) = args
            .iter()
            .map(|arg| arg.to_str())
            .collect::<Option<Vec<_>>>()
        else {
            return 2;
        };
        if matches!(
            decoded.first(),
            Some(&"_pair-status-child" | &"_pair-denial-child")
        ) {
            // A direct helper invocation never selects a profile or prints errors.
            return match decoded.as_slice() {
                [verb] if enabled => {
                    if pair_status_client(*verb == "_pair-denial-child").is_ok() {
                        0
                    } else {
                        3
                    }
                }
                [_verb] => 3,
                _ => 2,
            };
        }
        if !enabled {
            let _ = emit(b"dev-opt-in-required\n");
            return 3;
        }
        let named_enabled = std::env::var(NAMED_OPT_IN).ok().as_deref() == Some("1");
        let outcome =
            match decoded.as_slice() {
                ["configure"] => profile::configure()
                    .and_then(|id| emit(format!("configured:{id}\n").as_bytes())),
                ["start-pair", id] => start(id, ModeKind::Pair),
                ["start-presentation", id]
                    if std::env::var(crate::view::OPT_IN).ok().as_deref() == Some("1") =>
                {
                    start(id, ModeKind::Presentation)
                }
                ["start-presentation", _] => Err("view-opt-in-required"),
                ["start-denial-probe", id] => start(id, ModeKind::WireDenial),
                ["start-named", _] | ["status", _] if !named_enabled => {
                    Err("dev-named-opt-in-required")
                }
                ["start-named", id] => start(id, ModeKind::Named),
                ["status", id] => Profile::open(id)
                    .and_then(|profile| runtime()?.block_on(named_status(&profile))),
                _ => return 2,
            };
        match outcome {
            Ok(()) => 0,
            Err(e) => {
                let _ = emit(format!("{e}\n").as_bytes());
                3
            }
        }
    }
}
#[cfg(target_os = "linux")]
pub fn run(args: Vec<std::ffi::OsString>) -> i32 {
    linux::main(args)
}
