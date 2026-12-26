use std::{
    ffi::OsStr,
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_comgu-v5-cli-foundation");
const VERSION: &[u8] = b"5.0.4\n";
const USAGE: &[u8] = b"Usage: comgu <help|version|status|start|stop|channels|tools|activity|profile|settings|doctor|roots|setup|permissions|machine|service|connect|disconnect|tui|dashboard> [--profile <path>] [--json]\n";
const PROFILE_USAGE: &[u8] = b"Usage: --profile <path>\n";
const TUI_REQUIRES_TTY: &[u8] = b"comgu tui requires an interactive terminal.\n";

fn run<S: AsRef<OsStr>>(args: &[S]) -> Output {
    Command::new(BIN)
        .env_clear()
        .args(args)
        .output()
        .expect("launch the actual native CLI binary")
}

fn expect(output: Output, code: i32, stdout: &[u8], stderr: &[u8]) {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert_eq!(output.stdout, stdout);
    assert_eq!(output.stderr, stderr);
}

#[test]
fn plain_and_non_tty_behaviour_is_unchanged() {
    expect(run(&["version"]), 0, VERSION, b"");
    expect(run(&["--no-tui", "version"]), 0, VERSION, b"");
    expect(run(&["--no-color", "version"]), 0, VERSION, b"");
    expect(run(&[] as &[&str]), 2, b"", USAGE);
    for args in [
        &["--no-tui"][..],
        &["--no-color"],
        &["--json"],
        &["--profile", "synthetic"],
    ] {
        expect(run(args), 2, b"", USAGE);
    }
}

#[test]
fn default_entry_stays_plain_with_no_color_or_dumb_term_on_piped_stdio() {
    for (name, value) in [("NO_COLOR", "1"), ("TERM", "dumb")] {
        let output = Command::new(BIN)
            .env_clear()
            .env(name, value)
            .output()
            .expect("launch CLI with environment");
        expect(output, 2, b"", USAGE);
    }
    let output = Command::new(BIN)
        .env_clear()
        .env("TERM", "dumb")
        .args(["--no-tui"])
        .output()
        .expect("launch CLI with --no-tui");
    expect(output, 2, b"", USAGE);
}

#[test]
fn tui_refuses_to_start_without_an_interactive_terminal() {
    expect(run(&["tui"]), 2, b"", TUI_REQUIRES_TTY);
    expect(run(&["dashboard"]), 2, b"", TUI_REQUIRES_TTY);
    expect(
        run(&["tui", "--profile", "synthetic"]),
        2,
        b"",
        TUI_REQUIRES_TTY,
    );
    expect(run(&["tui", "--no-color"]), 2, b"", TUI_REQUIRES_TTY);
    expect(
        Command::new(BIN)
            .env_clear()
            .env("NO_COLOR", "1")
            .arg("tui")
            .output()
            .expect("launch tui with NO_COLOR"),
        // Still piped stdio, so no terminal even though the dashboard would
        // run monochrome on a real terminal.
        2,
        b"",
        TUI_REQUIRES_TTY,
    );
}

#[test]
fn tui_with_json_or_no_tui_is_a_usage_error() {
    expect(run(&["tui", "--json"]), 2, b"", USAGE);
    expect(run(&["dashboard", "--json"]), 2, b"", USAGE);
    expect(run(&["tui", "--no-tui"]), 2, b"", USAGE);
    expect(run(&["--no-tui", "tui"]), 2, b"", USAGE);
    expect(run(&["tui", "--profile"]), 1, b"", PROFILE_USAGE);
    expect(run(&["tui", "--profile", "--json"]), 1, b"", PROFILE_USAGE);
}

#[test]
fn runtime_commands_keep_their_plain_contract() {
    expect(run(&["status"]), 1, b"", PROFILE_USAGE);
    expect(run(&["start"]), 1, b"", PROFILE_USAGE);
    expect(run(&["stop"]), 1, b"", PROFILE_USAGE);
    expect(run(&["channels"]), 1, b"", PROFILE_USAGE);
    expect(run(&["tools"]), 1, b"", PROFILE_USAGE);
    expect(run(&["activity"]), 1, b"", PROFILE_USAGE);
    expect(run(&["activity", "show", "job-1"]), 1, b"", PROFILE_USAGE);
    expect(run(&["profile"]), 1, b"", PROFILE_USAGE);
    expect(run(&["settings"]), 1, b"", PROFILE_USAGE);
    expect(run(&["--no-color", "status"]), 1, b"", PROFILE_USAGE);
    expect(run(&["--no-tui", "stop"]), 1, b"", PROFILE_USAGE);
}
