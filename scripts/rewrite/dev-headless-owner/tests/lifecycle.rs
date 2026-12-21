#![cfg(target_os = "linux")]

use comgu_profile::{LeaseError, ProfileLease};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::{fs::PermissionsExt, net::UnixStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const EXE: &str = env!("CARGO_BIN_EXE_comgu-dev-headless-owner");
const OPT_IN: &str = "COMGU_DEV_HEADLESS_FIXTURE";
const BASE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fixture-cases");
const NAMED: &str = "COMGU_DEV_NAMED_STATUS_FIXTURE";
const NONCE: &str = "challenge.once";
const HELD: &str = "{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\"}}\n";

fn command() -> Command {
    let mut c = Command::new(EXE);
    c.env_clear().env(OPT_IN, "1");
    c
}
struct Case {
    profile: PathBuf,
    key: String,
}
impl Case {
    fn configure() -> Self {
        let output = command().arg("configure").output().unwrap();
        assert_eq!(output.status.code(), Some(0));
        let key = String::from_utf8(output.stdout)
            .unwrap()
            .trim_end()
            .strip_prefix("configured:")
            .unwrap()
            .to_owned();
        assert_eq!(key.len(), 20);
        assert!(key.starts_with("dev-") && key[4..].bytes().all(|b| b.is_ascii_hexdigit()));
        let profile = PathBuf::from(BASE).join(&key);
        let st = fs::symlink_metadata(&profile).unwrap();
        assert!(st.is_dir() && st.permissions().mode() & 0o7777 == 0o700);
        Self { profile, key }
    }
    fn child(&self, verb: &str) -> Owner {
        let mut cmd = command();
        if verb == "start-named" {
            cmd.env(NAMED, "1");
        }
        let mut child = cmd
            .args([verb, &self.key])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let reader = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::sync_channel(6);
        let join = std::thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            for _ in 0..6 {
                let mut bytes = String::new();
                if !reader
                    .read_line(&mut bytes)
                    .is_ok_and(|n| n > 0 && n <= 128)
                {
                    break;
                }
                if tx.send(bytes).is_err() {
                    break;
                }
            }
        });
        Owner {
            child,
            lines,
            reader: Some(join),
        }
    }
    fn released(&self) {
        assert!(!self.profile.join(NONCE).exists());
        assert!(ProfileLease::try_acquire(&self.profile).is_ok());
    }
}
// The profile's lock is intentionally left intact. This disposable candidate
// does not guess ownership or unlink a lock that another process could open.

struct Owner {
    child: Child,
    lines: mpsc::Receiver<String>,
    reader: Option<std::thread::JoinHandle<()>>,
}
impl Owner {
    fn expect(&self, text: &str) {
        assert_eq!(
            self.lines.recv_timeout(Duration::from_secs(6)).unwrap(),
            text
        );
    }
    fn control(&mut self, fixed: &[u8]) {
        self.child.stdin.as_mut().unwrap().write_all(fixed).unwrap();
    }
    fn stop(mut self) {
        self.control(b"stop\n");
        self.expect("stopped\n");
        assert!(self.child.wait().unwrap().success());
        self.reader.take().unwrap().join().unwrap();
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill(); // only our own fixture subprocess on test failure
            let _ = self.child.wait();
        }
    }
}

#[test]
fn owner_process_and_client_process_on_socketpair_restart_without_challenge_file() {
    let f = Case::configure();
    let mut first = f.child("start-pair");
    first.expect("ready:pair\n");
    assert!(!f.profile.join(NONCE).exists());
    assert!(matches!(
        ProfileLease::try_acquire(&f.profile),
        Err(LeaseError::Busy)
    ));
    let double = command()
        .args(["start-pair", &f.key])
        .stdin(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(double.status.code(), Some(3));
    assert_eq!(double.stdout, b"busy\n");
    first.control(b"probe\n");
    first.expect("status:verified\n");
    assert!(matches!(
        ProfileLease::try_acquire(&f.profile),
        Err(LeaseError::Busy)
    ));
    assert!(!f.profile.join(NONCE).exists());
    first.stop();
    f.released();

    let mut next = f.child("start-pair");
    next.expect("ready:pair\n");
    assert!(
        matches!(
            next.lines.recv_timeout(Duration::ZERO),
            Err(mpsc::RecvTimeoutError::Timeout)
        ),
        "no dispatch before owned control handoff"
    );
    assert!(!f.profile.join(NONCE).exists());
    next.control(b"probe\n");
    next.expect("status:verified\n");
    next.stop();
    f.released();
}

#[test]
fn opt_in_and_known_fixture_id_are_required_and_no_mutation_verb() {
    let disabled = Command::new(EXE)
        .env_clear()
        .arg("configure")
        .output()
        .unwrap();
    assert_eq!(disabled.status.code(), Some(3));
    assert_eq!(disabled.stdout, b"dev-opt-in-required\n");
    let invalid = command()
        .env(NAMED, "1")
        .args(["status", "../not-a-profile"])
        .output()
        .unwrap();
    assert_eq!(invalid.status.code(), Some(3));
    assert_eq!(invalid.stdout, b"invalid-fixture\n");
    let forbidden = command().args(["stop", "somewhere"]).output().unwrap();
    assert_eq!(forbidden.status.code(), Some(2));
}

#[test]
#[ignore = "explicit hosted Linux pathname qualification; no product data"]
fn separate_named_status_process_then_owned_pipe_stop() {
    let f = Case::configure();
    let owner = f.child("start-named");
    owner.expect("ready:named\n");
    let response = command()
        .env(NAMED, "1")
        .args(["status", &f.key])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(response.status.code(), Some(0));
    assert_eq!(response.stdout, HELD.as_bytes());
    owner.expect("exchange:closed\n");
    assert!(matches!(
        ProfileLease::try_acquire(&f.profile),
        Err(LeaseError::Busy)
    ));
    owner.stop();
    f.released();
}

#[test]
fn a_filesystem_fifo_is_not_the_owners_trusted_control_pipe() {
    use rustix::fs::{self as rfs, Mode, OFlags};
    let f = Case::configure();
    let dir = rfs::open(
        &f.profile,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .unwrap();
    let name = "inert-not-an-owner-pipe";
    rfs::mkfifoat(&dir, name, Mode::RUSR | Mode::WUSR).unwrap();
    let fifo = rfs::openat(
        &dir,
        name,
        OFlags::RDWR | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .unwrap();
    let called = command()
        .args(["start-pair", &f.key])
        .stdin(Stdio::from(fifo))
        .output()
        .unwrap();
    assert_eq!(called.status.code(), Some(3));
    assert_eq!(called.stdout, b"owner-pipe-required\n");
    rfs::unlinkat(&dir, name, rfs::AtFlags::empty()).unwrap();
    assert!(!f.profile.join(NONCE).exists());
}

#[test]
fn authenticated_wire_shutdown_is_denied_and_owner_pipe_still_needed() {
    let f = Case::configure();
    let mut owner = f.child("start-denial-probe");
    owner.expect("ready:pair\n");
    owner.control(b"probe\n");
    owner.expect("status:mutation-denied\n");
    assert!(matches!(
        ProfileLease::try_acquire(&f.profile),
        Err(LeaseError::Busy)
    ));
    owner.stop();
    f.released();
}

#[test]
fn closing_trusted_control_before_probe_cancels_and_releases_owner() {
    let f = Case::configure();
    let mut owner = f.child("start-pair");
    owner.expect("ready:pair\n");
    assert!(!f.profile.join(NONCE).exists());
    drop(owner.child.stdin.take());
    owner.expect("owner-control-denied\n");
    assert_eq!(owner.child.wait().unwrap().code(), Some(3));
    owner.reader.take().unwrap().join().unwrap();
    f.released();
}

#[test]
fn standalone_pair_helpers_refuse_profile_arguments() {
    let f = Case::configure();
    for verb in ["_pair-status-child", "_pair-denial-child"] {
        let result = command().args([verb, &f.key]).output().unwrap();
        assert_eq!(result.status.code(), Some(2));
        assert!(result.stdout.is_empty() && result.stderr.is_empty());
    }
    assert!(!f.profile.join(NONCE).exists());
}

fn expect_silent_handoff_refusal(verb: &str, synthetic: &[u8]) {
    let (mut local, peer) = UnixStream::pair().unwrap();
    local
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let fd: OwnedFd = peer.into();
    let mut child = command()
        .arg(verb)
        .stdin(Stdio::piped())
        .stdout(Stdio::from(fd))
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut writer = child.stdin.take().unwrap();
    writer.write_all(synthetic).unwrap();
    drop(writer);
    let result = child.wait_with_output().unwrap();
    assert_eq!(local.read(&mut [0; 1]).unwrap(), 0);
    assert_eq!(result.status.code(), Some(3));
    assert!(result.stdout.is_empty() && result.stderr.is_empty());
}

#[test]
fn pair_helper_without_owner_handoff_sends_nothing() {
    for verb in ["_pair-status-child", "_pair-denial-child"] {
        expect_silent_handoff_refusal(verb, b"");
    }
}

#[test]
fn bounded_fixture_handoff_refuses_partial_trailing_or_non_hex_bytes() {
    for handoff in [
        [b'a'; 63].as_slice(),
        [b'a'; 65].as_slice(),
        [b'z'; 64].as_slice(),
    ] {
        expect_silent_handoff_refusal("_pair-status-child", handoff);
    }
}

#[test]
fn named_authority_is_explicitly_separate() {
    let f = Case::configure();
    for verb in ["start-named", "status"] {
        let out = command().args([verb, &f.key]).output().unwrap();
        assert_eq!(out.status.code(), Some(3));
        assert_eq!(out.stdout, b"dev-named-opt-in-required\n");
    }
    assert!(!f.profile.join(NONCE).exists());
}
