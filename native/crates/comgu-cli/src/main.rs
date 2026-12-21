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

enum Invocation {
    Version,
    InvalidProfileOption,
    Unavailable,
}

fn classify(mut args: impl Iterator<Item = OsString>) -> Invocation {
    let mut is_version = None;
    while let Some(arg) = args.next() {
        if arg == "--json" {
            continue;
        }
        if arg == "--profile" {
            let Some(value) = args.next() else {
                return Invocation::InvalidProfileOption;
            };
            // The v4 global option rejects an empty or flag-like value. This
            // value has no authority and is never interpreted as a pathname.
            if value.is_empty() || value.as_encoded_bytes().starts_with(b"--") {
                return Invocation::InvalidProfileOption;
            }
            continue;
        }
        if is_version.is_none() {
            is_version = Some(matches!(arg.to_str(), Some("version" | "--version" | "-v")));
        }
    }
    if is_version == Some(true) {
        Invocation::Version
    } else {
        Invocation::Unavailable
    }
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
        Invocation::Unavailable => {
            let _ = io::stderr().lock().write_all(UNAVAILABLE);
            ExitCode::from(2)
        }
    }
}
