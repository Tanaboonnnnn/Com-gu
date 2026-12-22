use std::{
    ffi::OsStr,
    process::{Command, Output},
};

const PREVIEW: &[u8] = b"5.0.0-dev.0\n";
const BAD_PROFILE: &[u8] = b"Usage: --profile <path>\n";
const UNAVAILABLE: &[u8] = b"Only version reporting is available in the native CLI foundation.\n";

fn run<S: AsRef<OsStr>>(args: &[S]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_comgu-v5-cli-foundation"))
        .env_clear()
        .args(args)
        .output()
        .expect("launch the actual native foundation binary")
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
fn does_not_dispatch_help_status_or_owner_commands_or_echo_arguments() {
    let groups: &[&[&str]] = &[
        &[],
        &["help"],
        &["--help", "version"],
        &["status", "PRIVATE-SYNTHETIC-ARGUMENT-NEVER-ECHO"],
        &["start"],
        &[
            "--profile",
            "PRIVATE-SYNTHETIC-FIRST",
            "start",
            "--profile",
            "PRIVATE-SYNTHETIC-SECOND",
            "--json",
            "version",
        ],
        &["connect", "version"],
        &["--", "version"],
        &["", "-v"],
        &["UNKNOWN-SYNTHETIC-ARGUMENT-NEVER-ECHO"],
    ];
    for args in groups {
        expect(run(args), 2, b"", UNAVAILABLE);
    }
}

#[cfg(unix)]
#[test]
fn non_unicode_positional_is_not_an_alias_and_profile_value_is_opaque() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let opaque = OsString::from_vec(vec![0xff, 0xfe]);
    expect(
        run(&[opaque.clone(), "version".into()]),
        2,
        b"",
        UNAVAILABLE,
    );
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
