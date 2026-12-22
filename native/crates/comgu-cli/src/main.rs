#![forbid(unsafe_code)]

use std::{
    env,
    ffi::OsString,
    io::{self, Write},
    process::ExitCode,
};

const VERSION_LINE: &[u8] = concat!(env!("CARGO_PKG_VERSION"), "\n").as_bytes();
const PROFILE_USAGE: &[u8] = b"Usage: --profile <path>\n";
const UNAVAILABLE: &[u8] = b"Only version reporting is available in the native CLI foundation.\n";

enum PositionalCommand {
    Version,
    Start,
    Other,
}

enum Invocation {
    Version,
    Start { explicit_profile: Option<OsString> },
    InvalidProfileOption,
    Unavailable,
}

fn classify(mut args: impl Iterator<Item = OsString>) -> Invocation {
    let mut first = None;
    let mut explicit_profile = None;
    while let Some(arg) = args.next() {
        if arg == "--json" {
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
                Some("start") => PositionalCommand::Start,
                _ => PositionalCommand::Other,
            });
        }
    }
    match first {
        Some(PositionalCommand::Version) => Invocation::Version,
        Some(PositionalCommand::Start) => Invocation::Start { explicit_profile },
        Some(PositionalCommand::Other) | None => Invocation::Unavailable,
    }
}

fn unavailable() -> ExitCode {
    let _ = io::stderr().lock().write_all(UNAVAILABLE);
    ExitCode::from(2)
}

fn main() -> ExitCode {
    match classify(env::args_os().skip(1)) {
        Invocation::Version => match io::stdout().lock().write_all(VERSION_LINE) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        },
        Invocation::InvalidProfileOption => {
            let _ = io::stderr().lock().write_all(PROFILE_USAGE);
            ExitCode::FAILURE
        }
        Invocation::Start { explicit_profile } => {
            // This operand is only launch intent, not authority to open a
            // v5 profile or to migrate existing state. Do not echo it.
            drop(explicit_profile);
            unavailable()
        }
        Invocation::Unavailable => unavailable(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Invocation {
        classify(args.iter().copied().map(OsString::from))
    }

    #[test]
    fn start_preserves_the_last_global_override_or_its_absence() {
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
        let Invocation::Start { explicit_profile } = invocation else {
            panic!("start intent expected");
        };
        assert_eq!(
            explicit_profile,
            Some(OsString::from("../synthetic/./profile"))
        );
        assert!(matches!(
            parse(&["--json", "start", "-v"]),
            Invocation::Start {
                explicit_profile: None
            }
        ));
        assert!(matches!(
            parse(&["start", "--profile", "-"]),
            Invocation::Start {
                explicit_profile: Some(value)
            } if value == "-"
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
            Invocation::Start {
                explicit_profile: Some(actual)
            } if actual == value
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
            Invocation::Start {
                explicit_profile: Some(actual)
            } if actual == value
        ));
    }
}
