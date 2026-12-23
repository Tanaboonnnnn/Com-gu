#![forbid(unsafe_code)]

mod client;
mod owner;
mod profile;

use std::{
    env,
    ffi::OsString,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

const VERSION_LINE: &[u8] = concat!(env!("CARGO_PKG_VERSION"), "\n").as_bytes();
const PROFILE_USAGE: &[u8] = b"Usage: --profile <path>\n";
const USAGE: &[u8] = b"Usage: comgu <version|status|start|stop> [--profile <path>] [--json]\n";

enum PositionalCommand {
    Version,
    Status,
    Start,
    Stop,
    Other,
}

enum Invocation {
    Version,
    Status { profile: OsString, json: bool },
    Start { profile: OsString },
    Stop { profile: OsString },
    MissingProfile,
    InvalidProfileOption,
    Unavailable,
}

fn classify(mut args: impl Iterator<Item = OsString>) -> Invocation {
    let mut first = None;
    let mut explicit_profile = None;
    let mut json = false;
    while let Some(arg) = args.next() {
        if arg == "--json" {
            json = true;
            continue;
        }
        if arg == "--profile" {
            let Some(value) = args.next() else {
                return Invocation::InvalidProfileOption;
            };
            // The last valid global override wins. No path is resolved or
            // authorized by parsing it.
            if value.is_empty() || value.as_encoded_bytes().starts_with(b"--") {
                return Invocation::InvalidProfileOption;
            }
            explicit_profile = Some(value);
            continue;
        }
        if first.is_none() {
            first = Some(match arg.to_str() {
                Some("version" | "--version" | "-v") => PositionalCommand::Version,
                Some("status") => PositionalCommand::Status,
                Some("start") => PositionalCommand::Start,
                Some("stop") => PositionalCommand::Stop,
                _ => PositionalCommand::Other,
            });
        }
    }
    match first {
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
        Some(PositionalCommand::Other) | None => Invocation::Unavailable,
    }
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

fn main() -> ExitCode {
    match classify(env::args_os().skip(1)) {
        Invocation::Version => write_stdout(VERSION_LINE),
        Invocation::InvalidProfileOption | Invocation::MissingProfile => {
            write_stderr(PROFILE_USAGE)
        }
        Invocation::Unavailable => {
            let _ = io::stderr().lock().write_all(USAGE);
            ExitCode::from(2)
        }
        Invocation::Status { profile, json } => client::status(Path::new(&profile), json),
        Invocation::Stop { profile } => client::stop(Path::new(&profile)),
        Invocation::Start { profile } => owner::start(Path::new(&profile)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Invocation {
        classify(args.iter().copied().map(OsString::from))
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

    #[cfg(unix)]
    #[test]
    fn unix_profile_operand_keeps_non_utf8_bytes() {
        use std::os::unix::ffi::OsStringExt;

        let value = OsString::from_vec(vec![b'x', 0xff]);
        let input = ["start".into(), "--profile".into(), value.clone()];
        assert!(matches!(
            classify(input.into_iter()),
            Invocation::Start { profile } if profile == value
        ));
    }

    #[cfg(windows)]
    #[test]
    fn windows_profile_operand_keeps_unpaired_utf16() {
        use std::os::windows::ffi::OsStringExt;

        let value = OsString::from_wide(&[0x78, 0xd800]);
        let input = ["start".into(), "--profile".into(), value.clone()];
        assert!(matches!(
            classify(input.into_iter()),
            Invocation::Start { profile } if profile == value
        ));
    }
}
