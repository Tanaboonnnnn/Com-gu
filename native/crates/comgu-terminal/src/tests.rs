use crate::command::{CommandScope, CommandSpec, EnvPolicy, TerminalSize};
use crate::output::OutputCursor;
use crate::owner::{OwnerProof, SessionOwner};
use crate::session::{
    CancelOutcome, ExitStatus, Limits, MAX_INPUT_BYTES, MAX_OUTPUT_LIMIT, SessionId, SessionStatus,
    TerminalEngine, TerminalError,
};
use comgu_confinement::ConfinementPolicy;
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const OUTPUT_WAIT: Duration = Duration::from_secs(15);
const EXIT_WAIT: Duration = Duration::from_secs(15);

fn plain_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy().into_owned();
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            let bytes = rest.as_bytes();
            if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                return PathBuf::from(rest);
            }
        }
    }
    path
}

fn fixture_path() -> PathBuf {
    let exe = plain_path(std::env::current_exe().expect("test executable path"));
    let name = format!("comgu-terminal-fixture{}", std::env::consts::EXE_SUFFIX);
    let mut candidates = Vec::new();
    if let Some(parent) = exe.parent() {
        candidates.push(parent.join(&name));
    }
    for ancestor in exe.ancestors() {
        let Some(directory) = ancestor.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        if directory != "debug" && directory != "release" {
            continue;
        }
        candidates.push(ancestor.join(&name));
        let build = ancestor.join("build").join("comgu-terminal");
        if let Ok(entries) = fs::read_dir(&build) {
            for entry in entries.flatten() {
                candidates.push(entry.path().join("out").join(&name));
            }
        }
        break;
    }
    if let Some(path) = candidates.iter().find(|path| path.is_file()) {
        return path.clone();
    }
    panic!(
        "fixture binary missing; looked in {:?}",
        candidates
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
    );
}

fn scratch_dir(name: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut base = fixture_path();
    base.pop();
    let dir = base.join("comgu-terminal-tests").join(format!(
        "{}-{}-{}",
        name,
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).expect("create scratch directory");
    dir
}

#[test]
fn engine_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<TerminalEngine<'static>>();
}

fn make_engine(limits: Limits) -> TerminalEngine<'static> {
    TerminalEngine::new(OwnerProof::synthetic(), limits).expect("engine")
}

fn scope(dir: &std::path::Path) -> CommandScope {
    CommandScope::new(vec![dir.to_path_buf()], dir.to_path_buf()).expect("scope")
}

fn spec(dir: &std::path::Path, args: &[&str]) -> CommandSpec {
    CommandSpec::new(
        fixture_path(),
        args.iter().map(OsString::from).collect(),
        scope(dir),
    )
    .expect("command spec")
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

fn wait_for_output(
    engine: &TerminalEngine<'_>,
    owner: SessionOwner,
    id: SessionId,
    cursor: &mut OutputCursor,
    needle: &str,
    timeout: Duration,
) -> Vec<u8> {
    let deadline = Instant::now() + timeout;
    let mut collected = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let chunk = engine
            .wait_output(
                owner,
                id,
                *cursor,
                4096,
                remaining.min(Duration::from_millis(100)),
            )
            .expect("wait_output");
        *cursor = chunk.next;
        collected.extend_from_slice(&chunk.data);
        if contains(&collected, needle) {
            return collected;
        }
        if chunk.closed {
            panic!(
                "output closed before {needle:?}: {:?}",
                String::from_utf8_lossy(&collected)
            );
        }
        if Instant::now() >= deadline {
            panic!(
                "timed out waiting for {needle:?}: {:?}",
                String::from_utf8_lossy(&collected)
            );
        }
    }
}

fn read_until_closed(
    engine: &TerminalEngine<'_>,
    owner: SessionOwner,
    id: SessionId,
    cursor: &mut OutputCursor,
) -> Vec<u8> {
    let deadline = Instant::now() + OUTPUT_WAIT;
    let mut collected = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let chunk = engine
            .wait_output(
                owner,
                id,
                *cursor,
                4096,
                remaining.min(Duration::from_millis(100)),
            )
            .expect("wait_output");
        *cursor = chunk.next;
        collected.extend_from_slice(&chunk.data);
        if chunk.closed && chunk.data.is_empty() {
            return collected;
        }
        if Instant::now() >= deadline {
            panic!(
                "output did not close: {:?}",
                String::from_utf8_lossy(&collected)
            );
        }
    }
}

fn line_ending() -> &'static [u8] {
    if cfg!(windows) { b"\r" } else { b"\n" }
}

#[test]
fn create_session_runs_command_and_reports_exit_code() {
    let dir = scratch_dir("exit");
    let engine = make_engine(Limits::default());
    let owner = engine.register_owner("conversation:exit").unwrap();
    let id = engine
        .create_session(owner, spec(&dir, &["exit", "7"]))
        .unwrap();
    assert_eq!(engine.status(owner, id), SessionStatus::Running);
    let status = engine.wait_exit(owner, id, EXIT_WAIT).unwrap();
    assert_eq!(status, Some(ExitStatus::Exited(7)));
    assert_eq!(
        engine.status(owner, id),
        SessionStatus::Exited(ExitStatus::Exited(7))
    );
    let mut cursor = OutputCursor::start();
    let output = read_until_closed(&engine, owner, id, &mut cursor);
    assert!(contains(&output, "FIXTURE-EXIT 7"));
    engine.close_session(owner, id).unwrap();
    assert_eq!(engine.status(owner, id), SessionStatus::Unknown);
    assert_eq!(
        engine.read_output(owner, id, cursor, 1024),
        Err(TerminalError::UnknownSession)
    );
}

#[cfg(unix)]
#[test]
fn fast_exiting_commands_keep_output() {
    let dir = scratch_dir("fast-exit");
    let engine = make_engine(Limits::default());
    let owner = engine.register_owner("conversation:fast-exit").unwrap();
    for iteration in 0..32 {
        let spec = CommandSpec::new(
            PathBuf::from("/bin/echo"),
            vec![OsString::from("hello world")],
            scope(&dir),
        )
        .expect("command spec");
        let id = engine.create_session(owner, spec).unwrap();
        assert_eq!(
            engine.wait_exit(owner, id, EXIT_WAIT).unwrap(),
            Some(ExitStatus::Exited(0))
        );
        let mut cursor = OutputCursor::start();
        let output = read_until_closed(&engine, owner, id, &mut cursor);
        assert!(
            contains(&output, "hello world"),
            "iteration {iteration}: output lost: {:?}",
            String::from_utf8_lossy(&output)
        );
        engine.close_session(owner, id).unwrap();
    }
}

#[test]
fn streams_output_and_accepts_input() {
    let dir = scratch_dir("echo");
    let engine = make_engine(Limits::default());
    let owner = engine.register_owner("conversation:echo").unwrap();
    let id = engine.create_session(owner, spec(&dir, &["echo"])).unwrap();
    let mut cursor = OutputCursor::start();
    wait_for_output(&engine, owner, id, &mut cursor, "READY", OUTPUT_WAIT);
    let mut line = b"hello".to_vec();
    line.extend_from_slice(line_ending());
    assert_eq!(engine.send_input(owner, id, &line).unwrap(), line.len());
    wait_for_output(&engine, owner, id, &mut cursor, "GOT:hello", OUTPUT_WAIT);
    let mut quit = b"quit".to_vec();
    quit.extend_from_slice(line_ending());
    engine.send_input(owner, id, &quit).unwrap();
    assert_eq!(
        engine.wait_exit(owner, id, EXIT_WAIT).unwrap(),
        Some(ExitStatus::Exited(0))
    );
    let _ = read_until_closed(&engine, owner, id, &mut cursor);
    engine.close_session(owner, id).unwrap();
}

#[test]
fn cancellation_kills_process_tree() {
    let dir = scratch_dir("tree");
    let heartbeat = dir.join("heartbeat.txt");
    let engine = make_engine(Limits::default());
    let owner = engine.register_owner("conversation:tree").unwrap();
    let id = engine
        .create_session(owner, spec(&dir, &["tree", heartbeat.to_str().unwrap()]))
        .unwrap();
    let mut cursor = OutputCursor::start();
    wait_for_output(&engine, owner, id, &mut cursor, "DESCENDANT:", OUTPUT_WAIT);

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let size = fs::metadata(&heartbeat).map(|meta| meta.len()).unwrap_or(0);
        if size > 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "descendant heartbeat never started"
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    assert_eq!(engine.cancel(owner, id).unwrap(), CancelOutcome::Requested);
    assert_eq!(engine.cancel(owner, id).unwrap(), CancelOutcome::Requested);
    let status = engine.wait_exit(owner, id, EXIT_WAIT).unwrap();
    assert!(
        matches!(
            status,
            Some(ExitStatus::Exited(code)) if code != 0
        ) || matches!(status, Some(ExitStatus::Signaled(_)))
    );
    let size_after_cancel = fs::metadata(&heartbeat).map(|meta| meta.len()).unwrap_or(0);
    std::thread::sleep(Duration::from_millis(400));
    let size_later = fs::metadata(&heartbeat).map(|meta| meta.len()).unwrap_or(0);
    assert_eq!(
        size_after_cancel, size_later,
        "descendant kept writing after cancellation"
    );
    engine.close_session(owner, id).unwrap();
}

#[test]
fn cancel_after_exit_reports_already_exited() {
    let dir = scratch_dir("already-exited");
    let engine = make_engine(Limits::default());
    let owner = engine.register_owner("conversation:already").unwrap();
    let id = engine
        .create_session(owner, spec(&dir, &["exit", "0"]))
        .unwrap();
    assert_eq!(
        engine.wait_exit(owner, id, EXIT_WAIT).unwrap(),
        Some(ExitStatus::Exited(0))
    );
    let expected = CancelOutcome::AlreadyExited(ExitStatus::Exited(0));
    assert_eq!(engine.cancel(owner, id).unwrap(), expected);
    assert_eq!(engine.cancel(owner, id).unwrap(), expected);
    engine.close_session(owner, id).unwrap();
}

#[test]
fn output_limit_bounds_and_reports_omissions() {
    let dir = scratch_dir("flood");
    let limits = Limits {
        output_limit: 4096,
        max_read_bytes: 1024,
        ..Limits::default()
    };
    let engine = make_engine(limits);
    let owner = engine.register_owner("conversation:flood").unwrap();
    let id = engine
        .create_session(owner, spec(&dir, &["flood", "65536"]))
        .unwrap();
    assert_eq!(
        engine.wait_exit(owner, id, EXIT_WAIT).unwrap(),
        Some(ExitStatus::Exited(0))
    );

    let mut cursor = OutputCursor::start();
    loop {
        let chunk = engine
            .wait_output(owner, id, cursor, 1024, OUTPUT_WAIT)
            .unwrap();
        cursor = chunk.next;
        if chunk.closed && chunk.data.is_empty() {
            break;
        }
    }
    let mut retained = Vec::new();
    let mut first_omitted = None;
    let mut dropped_totals = Vec::new();
    let mut cursor = OutputCursor::start();
    loop {
        let chunk = engine.read_output(owner, id, cursor, 1024).unwrap();
        if first_omitted.is_none() {
            first_omitted = Some(chunk.omitted);
        }
        dropped_totals.push(chunk.dropped_total);
        retained.extend_from_slice(&chunk.data);
        cursor = chunk.next;
        if chunk.data.is_empty() {
            assert!(chunk.closed);
            break;
        }
    }
    let dropped_total = *dropped_totals.last().expect("at least one chunk");
    assert_eq!(retained.len(), 4096);
    assert!(dropped_total > 0);
    assert_eq!(first_omitted, Some(dropped_total));
    assert!(contains(&retained, "ENDMARKER"));
    assert!(!contains(&retained, "STARTMARKER"));
    let tail = engine.read_output(owner, id, cursor, 1024).unwrap();
    assert!(tail.data.is_empty());
    assert!(tail.closed);
    assert_eq!(tail.omitted, 0);
    assert_eq!(
        engine.read_output(owner, id, cursor, 0),
        Err(TerminalError::InvalidReadSize)
    );
    assert_eq!(
        engine.read_output(owner, id, cursor, 1025),
        Err(TerminalError::InvalidReadSize)
    );
    engine.close_session(owner, id).unwrap();
}

#[test]
fn noisy_child_does_not_block_on_bounded_output() {
    let dir = scratch_dir("noisy");
    let limits = Limits {
        output_limit: 4096,
        max_read_bytes: 1024,
        ..Limits::default()
    };
    let engine = make_engine(limits);
    let owner = engine.register_owner("conversation:noisy").unwrap();
    let id = engine
        .create_session(owner, spec(&dir, &["flood", "262144"]))
        .unwrap();
    assert_eq!(
        engine
            .wait_exit(owner, id, Duration::from_secs(30))
            .unwrap(),
        Some(ExitStatus::Exited(0))
    );
    engine.close_session(owner, id).unwrap();
}

#[test]
fn session_ids_are_bound_to_owner_and_never_reused() {
    let dir = scratch_dir("ownership");
    let engine = make_engine(Limits::default());
    let owner_a = engine.register_owner("conversation:a").unwrap();
    let owner_b = engine.register_owner("conversation:b").unwrap();
    assert_eq!(owner_a, engine.register_owner("conversation:a").unwrap());
    assert_ne!(owner_a, owner_b);

    let id_a = engine
        .create_session(owner_a, spec(&dir, &["sleep", "5000"]))
        .unwrap();
    assert_eq!(engine.status(owner_b, id_a), SessionStatus::Unknown);
    assert_eq!(
        engine.read_output(owner_b, id_a, OutputCursor::start(), 1024),
        Err(TerminalError::UnknownSession)
    );
    assert_eq!(
        engine.wait_output(
            owner_b,
            id_a,
            OutputCursor::start(),
            1024,
            Duration::from_millis(10)
        ),
        Err(TerminalError::UnknownSession)
    );
    assert_eq!(
        engine.send_input(owner_b, id_a, b"x"),
        Err(TerminalError::UnknownSession)
    );
    assert_eq!(
        engine.cancel(owner_b, id_a),
        Err(TerminalError::UnknownSession)
    );
    assert_eq!(
        engine.wait_exit(owner_b, id_a, Duration::from_millis(10)),
        Err(TerminalError::UnknownSession)
    );
    assert_eq!(
        engine.close_session(owner_b, id_a),
        Err(TerminalError::UnknownSession)
    );
    assert_eq!(engine.status(owner_a, id_a), SessionStatus::Running);
    assert_eq!(
        engine.cancel(owner_a, id_a).unwrap(),
        CancelOutcome::Requested
    );
    assert!(
        engine
            .wait_exit(owner_a, id_a, EXIT_WAIT)
            .unwrap()
            .is_some()
    );
    engine.close_session(owner_a, id_a).unwrap();
    assert_eq!(engine.status(owner_a, id_a), SessionStatus::Unknown);
    assert_eq!(
        engine.close_session(owner_a, id_a),
        Err(TerminalError::UnknownSession)
    );

    let id_b = engine
        .create_session(owner_a, spec(&dir, &["sleep", "5000"]))
        .unwrap();
    assert_ne!(id_a, id_b);
    assert_eq!(engine.status(owner_a, id_a), SessionStatus::Unknown);
    engine.close_session(owner_a, id_b).unwrap();

    let other = make_engine(Limits::default());
    assert_ne!(other.owner_id(), engine.owner_id());
    assert_eq!(
        other.create_session(owner_a, spec(&dir, &["exit", "0"])),
        Err(TerminalError::UnknownOwner)
    );
    assert_eq!(other.status(owner_a, id_b), SessionStatus::Unknown);
    assert_eq!(
        other.read_output(owner_a, id_b, OutputCursor::start(), 1024),
        Err(TerminalError::UnknownSession)
    );
}

#[test]
fn capacity_is_bounded_and_released_on_close() {
    let dir = scratch_dir("capacity");
    let limits = Limits {
        max_sessions: 2,
        ..Limits::default()
    };
    let engine = make_engine(limits);
    let owner = engine.register_owner("conversation:capacity").unwrap();
    let first = engine
        .create_session(owner, spec(&dir, &["sleep", "5000"]))
        .unwrap();
    let second = engine
        .create_session(owner, spec(&dir, &["sleep", "5000"]))
        .unwrap();
    assert_eq!(
        engine.create_session(owner, spec(&dir, &["sleep", "5000"])),
        Err(TerminalError::CapacityExhausted)
    );
    engine.close_session(owner, first).unwrap();
    let third = engine
        .create_session(owner, spec(&dir, &["sleep", "5000"]))
        .unwrap();
    engine.close_session(owner, second).unwrap();
    engine.close_session(owner, third).unwrap();
}

#[test]
fn shutdown_kills_running_sessions() {
    let dir = scratch_dir("shutdown");
    let heartbeat = dir.join("heartbeat.txt");
    let engine = make_engine(Limits::default());
    let owner = engine.register_owner("conversation:shutdown").unwrap();
    let id = engine
        .create_session(owner, spec(&dir, &["tree", heartbeat.to_str().unwrap()]))
        .unwrap();
    let mut cursor = OutputCursor::start();
    wait_for_output(&engine, owner, id, &mut cursor, "DESCENDANT:", OUTPUT_WAIT);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let size = fs::metadata(&heartbeat).map(|meta| meta.len()).unwrap_or(0);
        if size > 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "descendant heartbeat never started"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(engine);
    std::thread::sleep(Duration::from_millis(200));
    let size_after_drop = fs::metadata(&heartbeat).map(|meta| meta.len()).unwrap_or(0);
    std::thread::sleep(Duration::from_millis(400));
    let size_later = fs::metadata(&heartbeat).map(|meta| meta.len()).unwrap_or(0);
    assert_eq!(
        size_after_drop, size_later,
        "descendant kept writing after engine shutdown"
    );
}

#[test]
fn command_contract_rejects_unscoped_or_malformed_commands() {
    let dir = scratch_dir("contract");
    let program = fixture_path();
    let args: Vec<OsString> = Vec::new();

    assert_eq!(
        CommandScope::new(Vec::new(), dir.clone()),
        Err(TerminalError::InvalidCommand)
    );
    assert_eq!(
        CommandScope::new(vec![PathBuf::from("relative")], dir.clone()),
        Err(TerminalError::InvalidCommand)
    );
    assert_eq!(
        CommandScope::new(vec![dir.clone()], PathBuf::from("relative")),
        Err(TerminalError::InvalidCommand)
    );
    let outside = dir.parent().unwrap().join("outside");
    assert_eq!(
        CommandScope::new(vec![dir.clone()], outside),
        Err(TerminalError::InvalidCommand)
    );
    assert_eq!(
        CommandScope::new(vec![dir.clone()], dir.join("..").join("escape")),
        Err(TerminalError::InvalidCommand)
    );
    assert_eq!(
        CommandSpec::new(PathBuf::from("relative-program"), args.clone(), scope(&dir)),
        Err(TerminalError::InvalidCommand)
    );
    assert_eq!(
        CommandSpec::new(
            program.clone(),
            vec![OsString::from("bad\0arg")],
            scope(&dir)
        ),
        Err(TerminalError::InvalidCommand)
    );
    let too_many: Vec<OsString> = (0..=crate::command::MAX_ARGS)
        .map(|index| OsString::from(index.to_string()))
        .collect();
    assert_eq!(
        CommandSpec::new(program.clone(), too_many, scope(&dir)),
        Err(TerminalError::InvalidCommand)
    );
    let spec = CommandSpec::new(program, args, scope(&dir)).unwrap();
    assert_eq!(
        spec.clone().with_env("1BAD", "value"),
        Err(TerminalError::InvalidCommand)
    );
    assert_eq!(
        spec.clone().with_env("BAD-KEY", "value"),
        Err(TerminalError::InvalidCommand)
    );
    assert_eq!(
        spec.clone().with_env("GOOD_KEY", "bad\0value"),
        Err(TerminalError::InvalidCommand)
    );
    let long_path = "C:\\tools;".repeat(600);
    assert!(long_path.len() > 4096);
    let accepted = spec
        .clone()
        .with_env("PATH", long_path)
        .expect("a long Windows PATH is accepted");
    assert_eq!(accepted.env().len(), 1);
    let oversized = "x".repeat(crate::command::MAX_ENV_VALUE_BYTES + 1);
    assert_eq!(
        spec.with_env("PATH", oversized),
        Err(TerminalError::InvalidCommand)
    );
    assert_eq!(TerminalSize::new(0, 24), Err(TerminalError::InvalidSize));
    assert_eq!(TerminalSize::new(80, 0), Err(TerminalError::InvalidSize));
    assert_eq!(TerminalSize::new(1001, 24), Err(TerminalError::InvalidSize));
    assert_eq!(
        TerminalEngine::new(
            OwnerProof::synthetic(),
            Limits {
                max_sessions: 0,
                ..Limits::default()
            }
        )
        .err(),
        Some(TerminalError::InvalidLimits)
    );
    assert_eq!(
        TerminalEngine::new(
            OwnerProof::synthetic(),
            Limits {
                output_limit: 1024,
                ..Limits::default()
            }
        )
        .err(),
        Some(TerminalError::InvalidLimits)
    );
    let engine = make_engine(Limits::default());
    assert_eq!(
        engine.register_owner(""),
        Err(TerminalError::InvalidPrincipal)
    );
    assert_eq!(
        engine.register_owner("has space"),
        Err(TerminalError::InvalidPrincipal)
    );
    assert_eq!(
        engine.register_owner(&"a".repeat(129)),
        Err(TerminalError::InvalidPrincipal)
    );
}

#[test]
fn limits_validate_the_ring_and_input_bounds() {
    assert_eq!(Limits::default().output_limit, 1024 * 1024);
    for limits in [
        Limits {
            output_limit: MAX_OUTPUT_LIMIT + 1,
            ..Limits::default()
        },
        Limits {
            max_read_bytes: Limits::default().output_limit + 1,
            ..Limits::default()
        },
        Limits {
            max_input_bytes: MAX_INPUT_BYTES + 1,
            ..Limits::default()
        },
    ] {
        assert_eq!(
            TerminalEngine::new(OwnerProof::synthetic(), limits).err(),
            Some(TerminalError::InvalidLimits)
        );
    }
}

#[test]
fn environment_is_allowlisted_and_overrides_apply() {
    let source = vec![
        (OsString::from("PATH"), OsString::from("/bin")),
        (OsString::from("SystemRoot"), OsString::from("C:\\Windows")),
        (
            OsString::from("USERPROFILE"),
            OsString::from("C:\\Users\\x"),
        ),
        (OsString::from("LC_ALL"), OsString::from("C")),
        (
            OsString::from("XDG_CONFIG_HOME"),
            OsString::from("/home/x/.config"),
        ),
        (
            OsString::from("SECRET_TOKEN"),
            OsString::from("do-not-leak"),
        ),
        (
            OsString::from("AWS_SECRET_ACCESS_KEY"),
            OsString::from("do-not-leak"),
        ),
    ];
    let windows = EnvPolicy::inherited_from(source.clone(), true);
    let windows_keys: Vec<String> = windows
        .iter()
        .map(|(key, _)| key.to_string_lossy().into_owned())
        .collect();
    assert!(windows_keys.contains(&"PATH".to_owned()));
    assert!(windows_keys.contains(&"SystemRoot".to_owned()));
    assert!(windows_keys.contains(&"USERPROFILE".to_owned()));
    assert!(!windows_keys.contains(&"LC_ALL".to_owned()));
    assert!(!windows_keys.contains(&"XDG_CONFIG_HOME".to_owned()));
    assert!(!windows_keys.contains(&"SECRET_TOKEN".to_owned()));
    assert!(!windows_keys.contains(&"AWS_SECRET_ACCESS_KEY".to_owned()));

    let unix = EnvPolicy::inherited_from(source, false);
    let unix_keys: Vec<String> = unix
        .iter()
        .map(|(key, _)| key.to_string_lossy().into_owned())
        .collect();
    assert!(unix_keys.contains(&"PATH".to_owned()));
    assert!(unix_keys.contains(&"LC_ALL".to_owned()));
    assert!(unix_keys.contains(&"XDG_CONFIG_HOME".to_owned()));
    assert!(!unix_keys.contains(&"SystemRoot".to_owned()));
    assert!(!unix_keys.contains(&"SECRET_TOKEN".to_owned()));

    let overrides = vec![
        (OsString::from("TERM"), OsString::from("xterm-256color")),
        (
            OsString::from("COMGU_TERMINAL_TEST"),
            OsString::from("explicit"),
        ),
    ];
    let child = EnvPolicy::child_environment(
        vec![
            (OsString::from("PATH"), OsString::from("/bin")),
            (
                OsString::from("SECRET_TOKEN"),
                OsString::from("do-not-leak"),
            ),
        ],
        true,
        &overrides,
    );
    let lookup = |name: &str| {
        child
            .iter()
            .find(|(key, _)| key.to_string_lossy().eq_ignore_ascii_case(name))
            .map(|(_, value)| value.to_string_lossy().into_owned())
    };
    assert_eq!(lookup("TERM").as_deref(), Some("xterm-256color"));
    assert_eq!(lookup("NO_COLOR").as_deref(), Some("1"));
    assert_eq!(lookup("COMGU_TERMINAL_TEST").as_deref(), Some("explicit"));
    assert_eq!(lookup("PATH").as_deref(), Some("/bin"));
    assert_eq!(lookup("SECRET_TOKEN"), None);

    let dir = scratch_dir("env");
    let engine = make_engine(Limits::default());
    let owner = engine.register_owner("conversation:env").unwrap();
    let spec = spec(&dir, &["env", "COMGU_TERMINAL_TEST"])
        .with_env("COMGU_TERMINAL_TEST", "explicit")
        .unwrap();
    let id = engine.create_session(owner, spec).unwrap();
    assert_eq!(
        engine.wait_exit(owner, id, EXIT_WAIT).unwrap(),
        Some(ExitStatus::Exited(0))
    );
    let mut cursor = OutputCursor::start();
    let output = read_until_closed(&engine, owner, id, &mut cursor);
    assert!(contains(&output, "ENV:COMGU_TERMINAL_TEST=explicit"));
    engine.close_session(owner, id).unwrap();
}

#[test]
fn cwd_and_args_are_passed_without_shell_parsing() {
    let dir = scratch_dir("args");
    let engine = make_engine(Limits::default());
    let owner = engine.register_owner("conversation:args").unwrap();

    let id = engine
        .create_session(
            owner,
            spec(
                &dir,
                &["args", "hello world", "a\"b", "c\\d", "$HOME", "a&b"],
            ),
        )
        .unwrap();
    assert_eq!(
        engine.wait_exit(owner, id, EXIT_WAIT).unwrap(),
        Some(ExitStatus::Exited(0))
    );
    let mut cursor = OutputCursor::start();
    let output = read_until_closed(&engine, owner, id, &mut cursor);
    assert!(
        contains(&output, "ARGS:hello world|a\"b|c\\d|$HOME|a&b"),
        "unexpected args output: {:?}",
        String::from_utf8_lossy(&output)
    );
    engine.close_session(owner, id).unwrap();

    let id = engine.create_session(owner, spec(&dir, &["cwd"])).unwrap();
    assert_eq!(
        engine.wait_exit(owner, id, EXIT_WAIT).unwrap(),
        Some(ExitStatus::Exited(0))
    );
    let mut cursor = OutputCursor::start();
    let output = read_until_closed(&engine, owner, id, &mut cursor);
    let text = String::from_utf8_lossy(&output).to_ascii_lowercase();
    let expected = dir.to_string_lossy().to_ascii_lowercase();
    assert!(
        text.contains(&expected),
        "cwd output {text:?} did not contain {expected:?}"
    );
    engine.close_session(owner, id).unwrap();
}

#[test]
fn resize_input_limits_and_wait_timeouts() {
    let dir = scratch_dir("limits");
    let limits = Limits {
        max_input_bytes: 16,
        ..Limits::default()
    };
    let engine = make_engine(limits);
    let owner = engine.register_owner("conversation:limits").unwrap();
    let id = engine.create_session(owner, spec(&dir, &["echo"])).unwrap();
    let mut cursor = OutputCursor::start();
    wait_for_output(&engine, owner, id, &mut cursor, "READY", OUTPUT_WAIT);
    engine
        .resize(owner, id, TerminalSize::new(100, 30).unwrap())
        .unwrap();
    assert_eq!(
        engine.resize(owner, id, TerminalSize { cols: 0, rows: 24 }),
        Err(TerminalError::InvalidSize)
    );
    assert_eq!(
        engine.send_input(owner, id, &[b'x'; 17]),
        Err(TerminalError::InputTooLarge)
    );
    assert_eq!(engine.send_input(owner, id, b"").unwrap(), 0);
    let mut quit = b"quit".to_vec();
    quit.extend_from_slice(line_ending());
    engine.send_input(owner, id, &quit).unwrap();
    assert_eq!(
        engine.wait_exit(owner, id, EXIT_WAIT).unwrap(),
        Some(ExitStatus::Exited(0))
    );
    assert_eq!(
        engine.send_input(owner, id, b"x"),
        Err(TerminalError::InputClosed)
    );
    engine.close_session(owner, id).unwrap();

    let id = engine
        .create_session(owner, spec(&dir, &["sleep", "15000"]))
        .unwrap();
    let mut cursor = OutputCursor::start();
    let drain_deadline = Instant::now() + Duration::from_secs(5);
    let mut quiet_since = Instant::now();
    loop {
        let chunk = engine
            .wait_output(owner, id, cursor, 1024, Duration::from_millis(100))
            .unwrap();
        cursor = chunk.next;
        if !chunk.data.is_empty() {
            quiet_since = Instant::now();
        } else if quiet_since.elapsed() >= Duration::from_millis(500)
            || Instant::now() >= drain_deadline
        {
            break;
        }
    }
    let empty = engine
        .wait_output(owner, id, cursor, 1024, Duration::from_millis(50))
        .unwrap();
    assert!(empty.data.is_empty());
    assert!(!empty.closed);
    assert_eq!(
        engine
            .wait_exit(owner, id, Duration::from_millis(50))
            .unwrap(),
        None
    );
    assert_eq!(engine.status(owner, id), SessionStatus::Running);
    assert_eq!(engine.cancel(owner, id).unwrap(), CancelOutcome::Requested);
    assert!(engine.wait_exit(owner, id, EXIT_WAIT).unwrap().is_some());
    engine.close_session(owner, id).unwrap();
}

fn confinement_policy(root: &std::path::Path) -> ConfinementPolicy {
    #[cfg(target_os = "linux")]
    let policy = {
        let mut policy = ConfinementPolicy::new();
        for candidate in ["/usr", "/lib", "/lib64", "/bin", "/sbin", "/etc"] {
            let path = PathBuf::from(candidate);
            if path.exists() {
                policy = policy.read_root(path).unwrap();
            }
        }
        if let Some(parent) = fixture_path().parent() {
            policy = policy.read_root(parent).unwrap();
        }
        policy
    };
    #[cfg(not(target_os = "linux"))]
    let policy = ConfinementPolicy::new();
    policy.write_root(root).unwrap()
}

#[test]
fn confinement_is_opt_in_and_fails_closed_when_unavailable() {
    let dir = scratch_dir("confinement");
    let root = dir.join("root");
    let outside = dir.join("outside");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let engine = make_engine(Limits::default());
    let owner = engine.register_owner("conversation:confinement").unwrap();

    let unconfined = outside.join("unconfined.txt");
    let id = engine
        .create_session(
            owner,
            spec(&dir, &["write", unconfined.to_str().unwrap(), "ok"]),
        )
        .unwrap();
    assert_eq!(
        engine.wait_exit(owner, id, EXIT_WAIT).unwrap(),
        Some(ExitStatus::Exited(0))
    );
    assert_eq!(fs::read_to_string(&unconfined).unwrap(), "ok");
    engine.close_session(owner, id).unwrap();

    let policy = confinement_policy(&root);
    let confined = |args: &[&str]| spec(&root, args).with_confinement(policy.clone());
    #[cfg(target_os = "macos")]
    {
        assert_eq!(
            engine.create_session(owner, confined(&["noop"])).err(),
            Some(TerminalError::ConfinementUnsupported)
        );
    }
    #[cfg(not(target_os = "macos"))]
    {
        let inside = root.join("inside.txt");
        let id = engine
            .create_session(owner, confined(&["write", inside.to_str().unwrap(), "ok"]))
            .unwrap();
        assert_eq!(
            engine.wait_exit(owner, id, EXIT_WAIT).unwrap(),
            Some(ExitStatus::Exited(0))
        );
        assert_eq!(fs::read_to_string(&inside).unwrap(), "ok");
        engine.close_session(owner, id).unwrap();

        let escape = outside.join("escape.txt");
        let id = engine
            .create_session(owner, confined(&["write", escape.to_str().unwrap(), "no"]))
            .unwrap();
        assert_eq!(
            engine.wait_exit(owner, id, EXIT_WAIT).unwrap(),
            Some(ExitStatus::Exited(3))
        );
        assert!(!escape.exists());
        engine.close_session(owner, id).unwrap();
    }
}
