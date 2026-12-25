use std::{
    ffi::OsStr,
    process::{Command, Output},
};

const PREVIEW: &[u8] = b"5.0.2\n";
const BAD_PROFILE: &[u8] = b"Usage: --profile <path>\n";
const USAGE: &[u8] = b"Usage: comgu <help|version|status|start|stop|channels|tools|activity|profile|settings|doctor|roots|setup|permissions|machine|service|connect|disconnect|tui|dashboard> [--profile <path>] [--json]\n";

fn run<S: AsRef<OsStr>>(args: &[S]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_comgu-v5-cli-foundation"))
        .env_clear()
        .args(args)
        .output()
        .expect("launch the actual native CLI binary")
}

fn run_env<S: AsRef<OsStr>>(args: &[S], envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_comgu-v5-cli-foundation"));
    command.env_clear().args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    command
        .output()
        .expect("launch the actual native CLI binary")
}

fn expect(output: Output, code: i32, stdout: &[u8], stderr: &[u8]) {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert_eq!(output.stdout, stdout);
    assert_eq!(output.stderr, stderr);
}

#[test]
fn version_aliases_print_one_unprefixed_line() {
    for alias in ["version", "--version", "-v"] {
        expect(run(&[alias]), 0, PREVIEW, b"");
    }
}

#[test]
fn legacy_global_flags_are_consumed_but_do_not_change_version() {
    let groups: &[&[&str]] = &[
        &[
            "--json",
            "--profile",
            "relative/PROFILE-DO-NOT-READ",
            "version",
        ],
        &["--version", "--profile", "ไม่ใช่โปรไฟล์จริง", "--json"],
        &["--profile", "-v", "version", "--profile", "-single-dash"],
        &["-v", "--not-an-option-here", "--", "unused"],
    ];
    for args in groups {
        expect(run(args), 0, PREVIEW, b"");
    }
}

#[test]
fn malformed_profile_argument_fails_before_any_partial_version_output() {
    let groups: &[&[&str]] = &[
        &["--profile", "version", "--profile"],
        &["version", "--profile", ""],
        &["version", "--profile", "--json"],
        &["--profile", "--version"],
        &["start", "--profile", "opaque", "--profile", "--json"],
    ];
    for args in groups {
        expect(run(args), 1, b"", BAD_PROFILE);
    }
}

#[test]
fn runtime_commands_without_a_profile_fail_closed_without_echoing_arguments() {
    let groups: &[&[&str]] = &[
        &["status"],
        &["status", "PRIVATE-SYNTHETIC-ARGUMENT-NEVER-ECHO"],
        &["status", "--json"],
        &["start"],
        &["stop"],
        &["channels"],
        &["tools"],
        &["activity"],
        &["activity", "show", "job-1"],
        &["profile"],
        &["settings"],
        &["doctor"],
        &["roots"],
        &["roots", "list"],
    ];
    for args in groups {
        expect(run(args), 1, b"", BAD_PROFILE);
    }
}

#[test]
fn unknown_commands_are_unavailable_and_never_echo_arguments() {
    let groups: &[&[&str]] = &[
        &[],
        &["--", "version"],
        &["", "-v"],
        &["UNKNOWN-SYNTHETIC-ARGUMENT-NEVER-ECHO"],
    ];
    for args in groups {
        expect(run(args), 2, b"", USAGE);
    }
}

#[test]
fn explicit_help_aliases_are_successful_stdout_without_profile_access() {
    let help = run(&["help"]);
    let output = std::str::from_utf8(&help.stdout).unwrap();
    assert_eq!(help.status.code(), Some(0));
    assert!(help.stderr.is_empty());
    assert!(help.stdout.starts_with(USAGE));
    for required in [
        "help, --help, -h",
        "roots [list]",
        "tui, dashboard",
        "Windows: start the installed Desktop",
        "credential health and live desktop tests as NOT_RUN",
        "machine rename/clone",
        "doctor --repair-ownership",
        "Prepare a private native profile offline",
        "history, not a raw log export.",
    ] {
        assert!(output.contains(required), "{required}: {output}");
    }
    for args in [
        &["--help"][..],
        &["-h"],
        &["--help", "version"],
        &["--no-tui", "help"],
        &["--json", "help"],
        &["help", "--profile", "PRIVATE-SYNTHETIC-ARGUMENT-NEVER-ECHO"],
        &["start", "--help", "--profile", "PROFILE-DO-NOT-READ"],
        &["stop", "-h", "--profile", "PROFILE-DO-NOT-READ"],
        &["roots", "add", "--help", "PROFILE-DO-NOT-READ"],
    ] {
        expect(run(args), 0, &help.stdout, b"");
    }
    expect(run(&["help", "--profile"]), 1, b"", BAD_PROFILE);
    expect(run(&["help", "--profile", "--help"]), 1, b"", BAD_PROFILE);
    assert!(!output.contains("PRIVATE-SYNTHETIC"));
    assert!(!output.contains("PROFILE-DO-NOT-READ"));
}

#[test]
fn native_diagnostics_refuse_unsupported_mutations_and_unexpected_operands() {
    for args in [
        &["doctor", "--repair-ownership"][..],
        &["doctor", "bogus"],
        &["roots", "add"],
        &["roots", "remove", "project", "unexpected"],
        &["setup", "--unknown"],
        &["connect", "gemini_gateway"],
        &["permissions", "screen", "maybe"],
        &["machine", "rename", "new"],
        &["service", "install"],
        &["roots", "list", "unexpected"],
    ] {
        let mut invocation = args.to_vec();
        invocation.extend(["--profile", "PROFILE-DO-NOT-READ", "--json"]);
        expect(run(&invocation), 2, b"", USAGE);
    }
}

#[cfg(unix)]
#[test]
fn non_unicode_positional_is_not_an_alias_and_profile_value_is_opaque() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let opaque = OsString::from_vec(vec![0xff, 0xfe]);
    expect(run(&[opaque.clone(), "version".into()]), 2, b"", USAGE);
    expect(
        run(&["--profile".into(), opaque, "version".into()]),
        0,
        PREVIEW,
        b"",
    );
    let starts_with_flag = OsString::from_vec(vec![b'-', b'-', 0xff]);
    expect(
        run(&["version".into(), "--profile".into(), starts_with_flag]),
        1,
        b"",
        BAD_PROFILE,
    );
}

#[test]
fn no_color_is_consumed_globally_and_keeps_plain_bytes() {
    for args in [
        &["--no-color", "version"][..],
        &["version", "--no-color"],
        &["-v", "--json", "--no-color"],
        &["--no-color", "--version"],
    ] {
        expect(run(args), 0, PREVIEW, b"");
    }
    let help = run(&["help"]);
    expect(run(&["--no-color", "help"]), 0, &help.stdout, b"");
    expect(run(&["help", "--no-color"]), 0, &help.stdout, b"");
    expect(run(&["--no-color"]), 2, b"", USAGE);
    expect(run(&["--no-color", "status"]), 1, b"", BAD_PROFILE);
    expect(run(&["status", "--no-color"]), 1, b"", BAD_PROFILE);
    expect(run(&["--no-color", "--profile"]), 1, b"", BAD_PROFILE);
    expect(run(&["--profile", "--no-color"]), 1, b"", BAD_PROFILE);
}

#[test]
fn colour_capable_environment_does_not_change_piped_output() {
    let colour = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")];
    expect(run_env(&["version"], &colour), 0, PREVIEW, b"");
    let help = run(&["help"]);
    expect(run_env(&["help"], &colour), 0, &help.stdout, b"");
    expect(run_env(&["status"], &colour), 1, b"", BAD_PROFILE);
    let no_color = [("NO_COLOR", "1"), ("COLORTERM", "truecolor")];
    expect(run_env(&["version"], &no_color), 0, PREVIEW, b"");
    expect(
        run_env(
            &["version"],
            &[("NO_COLOR", ""), ("COLORTERM", "truecolor")],
        ),
        0,
        PREVIEW,
        b"",
    );
}
