#![forbid(unsafe_code)]

mod admin;
mod client;
mod owner;
mod profile;
mod style;
mod tui;

use std::{
    env,
    ffi::OsString,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

enum PositionalCommand {
    Help,
    Version,
    Status,
    Start,
    Stop,
    Channels,
    Tools,
    Activity,
    Profile,
    Settings,
    Doctor,
    Roots,
    Admin,
    Permissions,
    Machine,
    Service,
    Tui,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TuiFlags {
    profile: Option<OsString>,
    json: bool,
    no_tui: bool,
}

enum Invocation {
    Help,
    Version,
    Status {
        profile: OsString,
        json: bool,
    },
    Start {
        profile: OsString,
    },
    Stop {
        profile: OsString,
    },
    Channels {
        profile: OsString,
        json: bool,
    },
    Tools {
        profile: OsString,
        json: bool,
    },
    Activity {
        profile: OsString,
        args: Vec<String>,
        json: bool,
    },
    Profile {
        profile: OsString,
        json: bool,
    },
    Settings {
        profile: OsString,
        json: bool,
    },
    Doctor {
        profile: OsString,
        json: bool,
    },
    Roots {
        profile: OsString,
        json: bool,
    },
    Admin {
        profile: OsString,
        action: admin::Action,
        json: bool,
    },
    Permissions {
        profile: OsString,
        json: bool,
    },
    Machine {
        profile: OsString,
        json: bool,
    },
    Service {
        profile: OsString,
        json: bool,
    },
    /// Bare `comgu` with no arguments: the interactive dashboard on an
    /// interactive colour terminal, today's usage otherwise.
    Default,
    Tui(TuiFlags),
    MissingProfile,
    InvalidProfileOption,
    Unavailable,
}

struct Cli {
    invocation: Invocation,
    no_color: bool,
    json: bool,
}

fn classify(mut args: impl Iterator<Item = OsString>) -> Cli {
    let mut positionals: Vec<OsString> = Vec::new();
    let mut explicit_profile = None;
    let mut json = false;
    let mut no_color = false;
    let mut no_tui = false;
    while let Some(arg) = args.next() {
        if arg == "--json" {
            json = true;
            continue;
        }
        if arg == "--no-color" {
            no_color = true;
            continue;
        }
        if arg == "--no-tui" {
            no_tui = true;
            continue;
        }
        if arg == "--profile" {
            let Some(value) = args.next() else {
                return Cli {
                    invocation: Invocation::InvalidProfileOption,
                    no_color,
                    json,
                };
            };
            // The last valid global override wins. No path is resolved or
            // authorized by parsing it.
            if value.is_empty() || value.as_encoded_bytes().starts_with(b"--") {
                return Cli {
                    invocation: Invocation::InvalidProfileOption,
                    no_color,
                    json,
                };
            }
            explicit_profile = Some(value);
            continue;
        }
        positionals.push(arg);
    }
    let first = positionals.first().map(|arg| match arg.to_str() {
        Some("help" | "--help" | "-h") => PositionalCommand::Help,
        Some("version" | "--version" | "-v") => PositionalCommand::Version,
        Some("status") => PositionalCommand::Status,
        Some("start") => PositionalCommand::Start,
        Some("stop") => PositionalCommand::Stop,
        Some("channels") => PositionalCommand::Channels,
        Some("tools") => PositionalCommand::Tools,
        Some("activity") => PositionalCommand::Activity,
        Some("profile") => PositionalCommand::Profile,
        Some("settings") => PositionalCommand::Settings,
        Some("doctor") => PositionalCommand::Doctor,
        Some("roots") => PositionalCommand::Roots,
        Some("setup" | "connect" | "disconnect") => PositionalCommand::Admin,
        Some("permissions") => PositionalCommand::Permissions,
        Some("machine") => PositionalCommand::Machine,
        Some("service") => PositionalCommand::Service,
        Some("tui" | "dashboard") => PositionalCommand::Tui,
        _ => PositionalCommand::Other,
    });
    // Explicit help flags always win over a runtime command. In particular
    // `start --help --profile ...` must not create a profile or acquire a lease.
    // Profile arguments were consumed above and cannot accidentally be flags.
    let help_flag = positionals.iter().any(|arg| arg == "--help" || arg == "-h");
    let invocation = match first {
        _ if help_flag => Invocation::Help,
        Some(PositionalCommand::Help) => Invocation::Help,
        Some(PositionalCommand::Version) => Invocation::Version,
        Some(PositionalCommand::Status) => match explicit_profile {
            Some(profile) => Invocation::Status { profile, json },
            None => Invocation::MissingProfile,
        },
        Some(PositionalCommand::Start) => match explicit_profile {
            Some(profile) => Invocation::Start { profile },
            None => Invocation::MissingProfile,
        },
        Some(PositionalCommand::Stop) => match explicit_profile {
            Some(profile) => Invocation::Stop { profile },
            None => Invocation::MissingProfile,
        },
        Some(PositionalCommand::Channels) => match explicit_profile {
            Some(profile) => Invocation::Channels { profile, json },
            None => Invocation::MissingProfile,
        },
        Some(PositionalCommand::Tools) => match explicit_profile {
            Some(profile) => Invocation::Tools { profile, json },
            None => Invocation::MissingProfile,
        },
        Some(PositionalCommand::Activity) => match explicit_profile {
            Some(profile) => {
                let mut activity_args = Vec::new();
                let mut valid = true;
                for arg in positionals.iter().skip(1) {
                    match arg.to_str() {
                        Some(value) => activity_args.push(value.to_owned()),
                        None => {
                            valid = false;
                            break;
                        }
                    }
                }
                if valid {
                    Invocation::Activity {
                        profile,
                        args: activity_args,
                        json,
                    }
                } else {
                    Invocation::Unavailable
                }
            }
            None => Invocation::MissingProfile,
        },
        Some(PositionalCommand::Profile) => match explicit_profile {
            Some(profile) => Invocation::Profile { profile, json },
            None => Invocation::MissingProfile,
        },
        Some(PositionalCommand::Settings) => match explicit_profile {
            Some(profile) => Invocation::Settings { profile, json },
            None => Invocation::MissingProfile,
        },
        // Diagnostics deliberately have no ownership-repair path.
        Some(PositionalCommand::Doctor) if positionals.len() == 1 => match explicit_profile {
            Some(profile) => Invocation::Doctor { profile, json },
            None => Invocation::MissingProfile,
        },
        Some(PositionalCommand::Roots)
            if positionals.len() == 1 || (positionals.len() == 2 && positionals[1] == "list") =>
        {
            match explicit_profile {
                Some(profile) => Invocation::Roots { profile, json },
                None => Invocation::MissingProfile,
            }
        }
        Some(PositionalCommand::Permissions) if positionals.len() == 1 => match explicit_profile {
            Some(profile) => Invocation::Permissions { profile, json },
            None => Invocation::MissingProfile,
        },
        Some(PositionalCommand::Machine)
            if positionals.len() == 1 || (positionals.len() == 2 && positionals[1] == "show") =>
        {
            match explicit_profile {
                Some(profile) => Invocation::Machine { profile, json },
                None => Invocation::MissingProfile,
            }
        }
        Some(PositionalCommand::Service)
            if positionals.len() == 2 && positionals[1] == "status" =>
        {
            match explicit_profile {
                Some(profile) => Invocation::Service { profile, json },
                None => Invocation::MissingProfile,
            }
        }
        Some(
            PositionalCommand::Admin | PositionalCommand::Roots | PositionalCommand::Permissions,
        ) => match (admin::parse(&positionals), explicit_profile) {
            (Some(action), Some(profile)) => Invocation::Admin {
                profile,
                action,
                json,
            },
            (Some(_), None) => Invocation::MissingProfile,
            (None, _) => Invocation::Unavailable,
        },
        Some(
            PositionalCommand::Doctor | PositionalCommand::Machine | PositionalCommand::Service,
        ) => Invocation::Unavailable,
        Some(PositionalCommand::Tui) => Invocation::Tui(TuiFlags {
            profile: explicit_profile,
            json,
            no_tui,
        }),
        Some(PositionalCommand::Other) => Invocation::Unavailable,
        // Only a completely bare `comgu` may open the dashboard. Any flag or
        // `--profile <path>` without a subcommand keeps the usage behaviour
        // (`--no-tui` reaches the styled usage screen on a colour terminal).
        None if explicit_profile.is_none() && !json && !no_color && !no_tui => Invocation::Default,
        None => Invocation::Unavailable,
    };
    Cli {
        invocation,
        no_color,
        json,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TerminalFacts {
    stdin_tty: bool,
    stdout_tty: bool,
    no_color_env: bool,
    term_dumb: bool,
}

fn terminal_facts() -> TerminalFacts {
    TerminalFacts {
        stdin_tty: io::stdin().is_terminal(),
        stdout_tty: io::stdout().is_terminal(),
        no_color_env: env::var_os("NO_COLOR").is_some(),
        term_dumb: env::var_os("TERM")
            .and_then(|term| {
                term.to_str()
                    .map(|value| value.eq_ignore_ascii_case("dumb"))
            })
            .unwrap_or(false),
    }
}

/// The bare `comgu` entry opens the interactive dashboard only on an
/// interactive colour terminal. Non-TTY runs, `NO_COLOR` and `TERM=dumb`
/// keep the usage behaviour; `--json`, `--no-color` and `--no-tui` never
/// reach this entry (`--no-tui` is classified as `Unavailable`).
fn default_opens_dashboard(facts: TerminalFacts) -> bool {
    facts.stdin_tty && facts.stdout_tty && !facts.no_color_env && !facts.term_dumb
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TuiRefusal {
    Usage,
    NotTerminal,
}

/// Explicit `comgu tui` forces the dashboard, but still requires a terminal
/// and refuses machine-output or plain-only flag combinations.
fn tui_runs(flags: &TuiFlags, facts: TerminalFacts) -> Result<(), TuiRefusal> {
    if flags.json || flags.no_tui {
        return Err(TuiRefusal::Usage);
    }
    if !(facts.stdin_tty && facts.stdout_tty) {
        return Err(TuiRefusal::NotTerminal);
    }
    Ok(())
}

fn write_stdout(bytes: &[u8]) -> ExitCode {
    match io::stdout().lock().write_all(bytes) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn write_stderr(bytes: &[u8]) -> ExitCode {
    let _ = io::stderr().lock().write_all(bytes);
    ExitCode::FAILURE
}

fn write_usage(no_color: bool, json: bool) -> ExitCode {
    let rendered = if json {
        style::usage(style::ColorDepth::Plain)
    } else {
        style::usage(style::stderr_depth(no_color))
    };
    let _ = io::stderr().lock().write_all(rendered.as_bytes());
    ExitCode::from(2)
}

fn run_default() -> ExitCode {
    let facts = terminal_facts();
    if default_opens_dashboard(facts) {
        return tui::run(None, false);
    }
    let rendered = style::usage(style::stderr_depth(false));
    let _ = io::stderr().lock().write_all(rendered.as_bytes());
    ExitCode::from(2)
}

fn run_tui(flags: TuiFlags, no_color: bool) -> ExitCode {
    let facts = terminal_facts();
    match tui_runs(&flags, facts) {
        Ok(()) => tui::run(flags.profile.map(PathBuf::from), no_color),
        Err(TuiRefusal::Usage) => write_usage(no_color, flags.json),
        Err(TuiRefusal::NotTerminal) => {
            let rendered = style::error(
                style::stderr_depth(no_color),
                "comgu tui requires an interactive terminal.",
            );
            let _ = io::stderr().lock().write_all(rendered.as_bytes());
            ExitCode::from(2)
        }
    }
}

fn main() -> ExitCode {
    let Cli {
        invocation,
        no_color,
        json,
    } = classify(env::args_os().skip(1));
    match invocation {
        Invocation::Help => write_stdout(style::help_text().as_bytes()),
        Invocation::Version => {
            let rendered = style::version(style::stdout_depth(no_color));
            write_stdout(rendered.as_bytes())
        }
        Invocation::InvalidProfileOption | Invocation::MissingProfile => {
            let rendered = style::profile_usage(style::stderr_depth(no_color));
            write_stderr(rendered.as_bytes())
        }
        Invocation::Unavailable => write_usage(no_color, json),
        Invocation::Status { profile, json } => client::status(Path::new(&profile), json, no_color),
        Invocation::Stop { profile } => client::stop(Path::new(&profile), no_color),
        Invocation::Start { profile } => owner::start(Path::new(&profile), no_color),
        Invocation::Channels { profile, json } => {
            client::channels(Path::new(&profile), json, no_color)
        }
        Invocation::Tools { profile, json } => client::tools(Path::new(&profile), json, no_color),
        Invocation::Activity {
            profile,
            args,
            json,
        } => client::activity(Path::new(&profile), &args, json, no_color),
        Invocation::Profile { profile, json } => {
            client::profile(Path::new(&profile), json, no_color)
        }
        Invocation::Settings { profile, json } => {
            client::profile(Path::new(&profile), json, no_color)
        }
        Invocation::Doctor { profile, json } => client::doctor(Path::new(&profile), json, no_color),
        Invocation::Roots { profile, json } => client::roots(Path::new(&profile), json, no_color),
        Invocation::Admin {
            profile,
            action,
            json,
        } => admin::run(Path::new(&profile), action, json, no_color),
        Invocation::Permissions { profile, json } => {
            client::permissions(Path::new(&profile), json, no_color)
        }
        Invocation::Machine { profile, json } => {
            client::machine(Path::new(&profile), json, no_color)
        }
        Invocation::Service { profile, json } => {
            client::service_status(Path::new(&profile), json, no_color)
        }
        Invocation::Default => run_default(),
        Invocation::Tui(flags) => run_tui(flags, no_color),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_cli(args: &[&str]) -> Cli {
        classify(args.iter().copied().map(OsString::from))
    }

    fn parse(args: &[&str]) -> Invocation {
        parse_cli(args).invocation
    }

    fn tty_facts() -> TerminalFacts {
        TerminalFacts {
            stdin_tty: true,
            stdout_tty: true,
            no_color_env: false,
            term_dumb: false,
        }
    }

    fn plain_tui_flags() -> TuiFlags {
        TuiFlags {
            profile: None,
            json: false,
            no_tui: false,
        }
    }

    #[test]
    fn start_preserves_the_last_global_override() {
        let invocation = parse(&[
            "--profile",
            "ignored",
            "--json",
            "start",
            "--",
            "--profile",
            "../synthetic/./profile",
            "version",
        ]);
        assert!(matches!(
            invocation,
            Invocation::Start { profile } if profile.to_str() == Some("../synthetic/./profile")
        ));
        assert!(matches!(
            parse(&["start", "--profile", "-"]),
            Invocation::Start { profile } if profile == "-"
        ));
    }

    #[test]
    fn runtime_commands_require_an_explicit_profile() {
        for args in [
            &["start"][..],
            &["--json", "start", "-v"],
            &["status"],
            &["status", "--json"],
            &["stop"],
            &["channels"],
            &["tools"],
            &["activity"],
            &["activity", "show", "job-1"],
            &["profile"],
            &["settings", "--json"],
        ] {
            assert!(
                matches!(parse(args), Invocation::MissingProfile),
                "{args:?}"
            );
        }
        assert!(matches!(
            parse(&["--json", "status", "--profile", "synthetic"]),
            Invocation::Status { profile, json: true } if profile == "synthetic"
        ));
        assert!(matches!(
            parse(&["stop", "--profile", "synthetic", "--json"]),
            Invocation::Stop { profile } if profile == "synthetic"
        ));
    }

    #[test]
    fn full_app_commands_are_classified_with_their_arguments() {
        assert!(matches!(
            parse(&["channels", "--profile", "synthetic", "--json"]),
            Invocation::Channels { profile, json: true } if profile == "synthetic"
        ));
        assert!(matches!(
            parse(&["tools", "--profile", "synthetic"]),
            Invocation::Tools { profile, json: false } if profile == "synthetic"
        ));
        assert!(matches!(
            parse(&["activity", "--profile", "synthetic"]),
            Invocation::Activity { profile, args, json: false }
                if profile == "synthetic" && args.is_empty()
        ));
        assert!(matches!(
            parse(&["activity", "list", "--profile", "synthetic", "--json"]),
            Invocation::Activity { profile, args, json: true }
                if profile == "synthetic" && args == ["list"]
        ));
        assert!(matches!(
            parse(&["activity", "show", "job-1", "--profile", "synthetic"]),
            Invocation::Activity { profile, args, json: false }
                if profile == "synthetic" && args == ["show", "job-1"]
        ));
        assert!(matches!(
            parse(&["profile", "--profile", "synthetic", "--json"]),
            Invocation::Profile { profile, json: true } if profile == "synthetic"
        ));
        assert!(matches!(
            parse(&["settings", "--profile", "synthetic"]),
            Invocation::Settings { profile, json: false } if profile == "synthetic"
        ));
        // Extra arguments after the command are ignored for commands that take
        // none, matching the existing parser contract.
        assert!(matches!(
            parse(&["tools", "extra", "--profile", "synthetic"]),
            Invocation::Tools { profile, json: false } if profile == "synthetic"
        ));
    }

    #[test]
    fn command_classification_uses_the_first_non_global_argument() {
        for args in [
            &["--", "start"][..],
            &["--profile=synthetic", "start"],
            &["", "start"],
            &["Start"],
            &["--unknown", "start"],
        ] {
            assert!(matches!(parse(args), Invocation::Unavailable));
        }
        for args in [
            &["version", "start"][..],
            &["--profile", "start", "-v", "start"],
        ] {
            assert!(matches!(parse(args), Invocation::Version));
        }
        assert!(matches!(
            parse(&["--profile", "start"]),
            Invocation::Unavailable
        ));
    }

    #[test]
    fn malformed_profile_overrides_outrank_any_parsed_command() {
        for args in [
            &["start", "--profile"][..],
            &["version", "--profile", ""],
            &["--profile", "first", "start", "--profile", "--json"],
            &["status", "--profile", "--json"],
        ] {
            assert!(matches!(parse(args), Invocation::InvalidProfileOption));
        }
    }

    #[test]
    fn no_color_is_consumed_globally_without_changing_the_command() {
        for args in [
            &["--no-color", "version"][..],
            &["version", "--no-color"],
            &["--no-color", "status", "--profile", "synthetic"],
            &["status", "--profile", "synthetic", "--no-color"],
            &["stop", "--no-color", "--profile", "synthetic"],
        ] {
            assert!(parse_cli(args).no_color, "{args:?}");
        }
        assert!(!parse_cli(&["version"]).no_color);
        assert!(matches!(
            parse(&["--no-color", "status", "--profile", "synthetic"]),
            Invocation::Status { profile, json: false } if profile == "synthetic"
        ));
        assert!(matches!(
            parse(&["status", "--profile", "synthetic", "--no-color"]),
            Invocation::Status { profile, json: false } if profile == "synthetic"
        ));
        assert!(matches!(
            parse(&["stop", "--no-color", "--profile", "synthetic"]),
            Invocation::Stop { profile } if profile == "synthetic"
        ));
        assert!(matches!(parse(&["--no-color"]), Invocation::Unavailable));
        assert!(matches!(parse(&["--no-color", "help"]), Invocation::Help));
        assert!(matches!(
            parse(&["--profile", "--no-color"]),
            Invocation::InvalidProfileOption
        ));
        assert!(!parse_cli(&["--profile", "--no-color"]).no_color);
    }

    #[test]
    fn bare_and_tui_invocations_are_classified_without_changing_commands() {
        assert!(matches!(parse(&[]), Invocation::Default));
        // Flags without a subcommand keep the usage behaviour.
        for args in [
            &["--no-tui"][..],
            &["--json"],
            &["--no-color"],
            &["--profile", "synthetic"],
            &["--no-tui", "--json"],
        ] {
            assert!(matches!(parse(args), Invocation::Unavailable), "{args:?}");
        }
        assert!(matches!(
            parse(&["tui"]),
            Invocation::Tui(flags) if flags == plain_tui_flags()
        ));
        assert!(matches!(
            parse(&["tui", "--profile", "synthetic"]),
            Invocation::Tui(flags)
                if flags.profile == Some(OsString::from("synthetic"))
                    && !flags.json
                    && !flags.no_tui
        ));
        assert!(matches!(
            parse(&["tui", "--no-tui"]),
            Invocation::Tui(flags) if flags.no_tui
        ));
        assert!(matches!(
            parse(&["tui", "--json"]),
            Invocation::Tui(flags) if flags.json
        ));
        let cli = parse_cli(&["tui", "--no-color", "--profile", "synthetic"]);
        assert!(cli.no_color);
        assert!(matches!(
            cli.invocation,
            Invocation::Tui(flags) if flags.profile.is_some()
        ));
        assert!(matches!(parse(&["version", "tui"]), Invocation::Version));
        assert!(matches!(
            parse(&["tui", "--profile"]),
            Invocation::InvalidProfileOption
        ));
        assert!(matches!(
            parse(&["tui", "--profile", "--no-color"]),
            Invocation::InvalidProfileOption
        ));
        // Plain commands still ignore `--no-tui` and `tui` is only the first
        // non-global positional.
        assert!(matches!(
            parse(&["--no-tui", "version"]),
            Invocation::Version
        ));
        assert!(matches!(
            parse(&["--no-tui", "status", "--profile", "synthetic"]),
            Invocation::Status { profile, json: false } if profile == "synthetic"
        ));
        assert!(matches!(
            parse(&["--no-tui", "tui"]),
            Invocation::Tui(flags) if flags.no_tui
        ));
    }

    #[test]
    fn help_flags_never_dispatch_runtime_commands_and_dashboard_reuses_tui() {
        for args in [
            &["help"][..],
            &["--help"],
            &["-h"],
            &["start", "--help", "--profile", "synthetic"],
            &["--profile", "synthetic", "stop", "-h"],
        ] {
            assert!(matches!(parse(args), Invocation::Help), "{args:?}");
        }
        assert!(matches!(
            parse(&["dashboard", "--profile", "synthetic"]),
            Invocation::Tui(flags)
                if flags.profile == Some(OsString::from("synthetic"))
                    && !flags.json
                    && !flags.no_tui
        ));
        // A single-dash profile operand (even "-h") remains a path.
        assert!(matches!(
            parse(&["status", "--profile", "-h"]),
            Invocation::Status { profile, json: false } if profile == "-h"
        ));
    }

    #[test]
    fn default_entry_opens_the_dashboard_only_on_an_interactive_colour_terminal() {
        assert!(default_opens_dashboard(tty_facts()));
        for facts in [
            TerminalFacts {
                stdin_tty: false,
                ..tty_facts()
            },
            TerminalFacts {
                stdout_tty: false,
                ..tty_facts()
            },
            TerminalFacts {
                no_color_env: true,
                ..tty_facts()
            },
            TerminalFacts {
                term_dumb: true,
                ..tty_facts()
            },
        ] {
            assert!(!default_opens_dashboard(facts), "{facts:?}");
        }
    }

    #[test]
    fn explicit_tui_requires_a_terminal_and_refuses_conflicting_flags() {
        let flags = plain_tui_flags();
        assert_eq!(tui_runs(&flags, tty_facts()), Ok(()));
        assert_eq!(
            tui_runs(
                &flags,
                TerminalFacts {
                    stdin_tty: false,
                    ..tty_facts()
                }
            ),
            Err(TuiRefusal::NotTerminal)
        );
        assert_eq!(
            tui_runs(
                &flags,
                TerminalFacts {
                    stdout_tty: false,
                    ..tty_facts()
                }
            ),
            Err(TuiRefusal::NotTerminal)
        );
        assert_eq!(
            tui_runs(
                &TuiFlags {
                    json: true,
                    ..plain_tui_flags()
                },
                tty_facts()
            ),
            Err(TuiRefusal::Usage)
        );
        assert_eq!(
            tui_runs(
                &TuiFlags {
                    no_tui: true,
                    ..plain_tui_flags()
                },
                tty_facts()
            ),
            Err(TuiRefusal::Usage)
        );
        // Explicit `comgu tui` still runs monochrome with NO_COLOR/--no-color
        // or TERM=dumb on a real terminal.
        assert_eq!(
            tui_runs(
                &flags,
                TerminalFacts {
                    term_dumb: true,
                    no_color_env: true,
                    ..tty_facts()
                }
            ),
            Ok(())
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_profile_operand_keeps_non_utf8_bytes() {
        use std::os::unix::ffi::OsStringExt;

        let value = OsString::from_vec(vec![b'x', 0xff]);
        let input = ["start".into(), "--profile".into(), value.clone()];
        assert!(matches!(
            classify(input.into_iter()).invocation,
            Invocation::Start { profile } if profile == value
        ));
        let input = ["tui".into(), "--profile".into(), value.clone()];
        assert!(matches!(
            classify(input.into_iter()).invocation,
            Invocation::Tui(flags) if flags.profile == Some(value)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn windows_profile_operand_keeps_unpaired_utf16() {
        use std::os::windows::ffi::OsStringExt;

        let value = OsString::from_wide(&[0x78, 0xd800]);
        let input = ["start".into(), "--profile".into(), value.clone()];
        assert!(matches!(
            classify(input.into_iter()).invocation,
            Invocation::Start { profile } if profile == value
        ));
        let input = ["tui".into(), "--profile".into(), value.clone()];
        assert!(matches!(
            classify(input.into_iter()).invocation,
            Invocation::Tui(flags) if flags.profile == Some(value)
        ));
    }
}
