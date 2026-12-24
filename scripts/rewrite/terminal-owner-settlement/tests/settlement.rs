#[path = "../src/owner.rs"]
mod owner;

use owner::{CancelReceipt, Capture, ObservedExit, Owner, ProcessObservation, View};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
enum Fixture {
    Success,
    Nonzero,
    Burst,
    Exact,
    #[cfg(target_os = "linux")]
    Hold,
}

fn inert_child(fixture: Fixture) -> Child {
    spawn_inert(fixture, true)
}

fn spawn_inert(fixture: Fixture, capture_stderr: bool) -> Child {
    let label = match fixture {
        Fixture::Success => "success",
        Fixture::Nonzero => "nonzero",
        Fixture::Burst => "burst",
        Fixture::Exact => "exact",
        #[cfg(target_os = "linux")]
        Fixture::Hold => "hold",
    };
    // Fixed Cargo-built binary, no arguments, no shell, private synthetic mode.
    Command::new(env!("CARGO_BIN_EXE_comgu-terminal-inert-child"))
        .env_clear()
        .env("COMGU_TEST_INERT_MODE", label)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(if capture_stderr {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .spawn()
        .expect("start fixed native test fixture")
}

fn complete(owner: &mut Owner, check: impl FnOnce(View<'_>)) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let view = owner.poll();
        assert_ne!(view.process, ProcessObservation::Unavailable);
        if matches!(view.process, ProcessObservation::Exited(_))
            && !matches!(view.stdout, Capture::Pending)
            && !matches!(view.stderr, Capture::Pending)
        {
            check(view);
            return;
        }
        assert!(
            Instant::now() < deadline,
            "fixture did not settle: {view:?}"
        );
        thread::sleep(Duration::from_millis(4));
    }
}

#[test]
fn zero_and_nonzero_codes_are_native_evidence() {
    for (fixture, code, stdout, stderr) in [
        (
            Fixture::Success,
            0,
            b"fixture-ok\n".as_slice(),
            b"".as_slice(),
        ),
        (
            Fixture::Nonzero,
            23,
            b"".as_slice(),
            b"fixture-err\n".as_slice(),
        ),
    ] {
        let mut terminal = Owner::adopt(inert_child(fixture));
        complete(&mut terminal, |view| {
            assert_eq!(
                view.process,
                ProcessObservation::Exited(ObservedExit::Code(code))
            );
            assert_eq!(
                view.stdout,
                Capture::Complete {
                    prefix: stdout,
                    truncated: false
                }
            );
            assert_eq!(
                view.stderr,
                Capture::Complete {
                    prefix: stderr,
                    truncated: false
                }
            );
        });
        assert_eq!(
            terminal.poll().process,
            ProcessObservation::Exited(ObservedExit::Code(code))
        );
    }
}

#[test]
fn both_pipes_are_drained_but_each_retains_only_4096_bytes() {
    let mut terminal = Owner::adopt(inert_child(Fixture::Burst));
    complete(&mut terminal, |view| {
        assert_eq!(
            view.process,
            ProcessObservation::Exited(ObservedExit::Code(0))
        );
        assert_eq!(
            view.stdout,
            Capture::Complete {
                prefix: &[b'o'; 4096],
                truncated: true
            }
        );
        assert_eq!(
            view.stderr,
            Capture::Complete {
                prefix: &[b'e'; 4096],
                truncated: true
            }
        );
    });
}

#[test]
fn exactly_full_capture_is_not_marked_truncated() {
    let mut terminal = Owner::adopt(inert_child(Fixture::Exact));
    complete(&mut terminal, |view| {
        assert_eq!(
            view.process,
            ProcessObservation::Exited(ObservedExit::Code(0))
        );
        assert_eq!(
            view.stdout,
            Capture::Complete {
                prefix: &[b'x'; 4096],
                truncated: false
            }
        );
    });
}

#[test]
fn absent_capture_is_not_fabricated_as_empty_captured_output() {
    let mut terminal = Owner::adopt(spawn_inert(Fixture::Nonzero, false));
    complete(&mut terminal, |view| {
        assert_eq!(
            view.process,
            ProcessObservation::Exited(ObservedExit::Code(23))
        );
        assert_eq!(view.stderr, Capture::Unavailable);
        assert_eq!(
            view.stdout,
            Capture::Complete {
                prefix: b"",
                truncated: false
            }
        );
    });
}

#[test]
fn already_observed_exit_does_not_become_cancellation() {
    let mut terminal = Owner::adopt(inert_child(Fixture::Success));
    complete(&mut terminal, |_| {});
    let expected = CancelReceipt::AlreadyExited(ObservedExit::Code(0));
    assert_eq!(terminal.request_cancel(), expected);
    assert_eq!(terminal.request_cancel(), expected);
    assert_eq!(
        terminal.poll().process,
        ProcessObservation::Exited(ObservedExit::Code(0))
    );
}

#[cfg(target_os = "linux")]
fn start_identity(id: u32) -> Option<u64> {
    // Process owned by this test only. Field 22 distinguishes reuse of the numeric PID.
    let stat = match std::fs::read_to_string(format!("/proc/{id}/stat")) {
        Ok(stat) => stat,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => panic!("cannot inspect fixture process identity: {err}"),
    };
    Some(
        stat.rsplit_once(") ")
            .unwrap()
            .1
            .split_whitespace()
            .nth(19)
            .unwrap()
            .parse()
            .unwrap(),
    )
}

#[cfg(target_os = "linux")]
#[test]
fn cancel_kills_only_its_owned_child_and_records_signal_not_success() {
    let first = inert_child(Fixture::Hold);
    let id = first.id();
    let identity = start_identity(id).expect("first fixture alive");
    let mut first = Owner::adopt(first);
    let mut second = Owner::adopt(inert_child(Fixture::Hold));
    assert_eq!(first.poll().process, ProcessObservation::Pending);
    assert_eq!(second.poll().process, ProcessObservation::Pending);
    assert_eq!(first.request_cancel(), CancelReceipt::KillRequested);
    assert_eq!(first.request_cancel(), CancelReceipt::KillRequested);
    complete(&mut first, |view| {
        assert_eq!(
            view.process,
            ProcessObservation::Exited(ObservedExit::Signal(9))
        );
    });
    assert_eq!(first.request_cancel(), CancelReceipt::KillRequested);
    assert_ne!(
        start_identity(id),
        Some(identity),
        "first fixture not reaped"
    );
    assert_eq!(second.poll().process, ProcessObservation::Pending);
    assert_eq!(second.request_cancel(), CancelReceipt::KillRequested);
    complete(&mut second, |view| {
        assert_eq!(
            view.process,
            ProcessObservation::Exited(ObservedExit::Signal(9))
        );
    });
}

#[cfg(target_os = "linux")]
#[test]
fn dropping_unfinished_owner_kills_and_reaps_test_fixture() {
    let child = inert_child(Fixture::Hold);
    let id = child.id();
    let identity = start_identity(id).expect("fixture alive before drop");
    let mut terminal = Owner::adopt(child);
    assert_eq!(terminal.poll().process, ProcessObservation::Pending);
    drop(terminal);
    assert_ne!(
        start_identity(id),
        Some(identity),
        "unfinished fixture was not reaped"
    );
}
