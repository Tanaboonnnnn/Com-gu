//! Explicit native owner configuration, only while a Linux profile has no
//! other owner. This is not an IPC permission mutation or a second runtime.

use crate::style;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::ExitCode,
};

#[derive(Debug)]
pub enum Action {
    Setup(Option<PathBuf>),
    AddRoot(PathBuf),
    RemoveRoot(String),
    Permission(String, bool),
    Provider(String, bool),
}

pub fn parse(args: &[OsString]) -> Option<Action> {
    fn operand(v: &OsString) -> bool {
        !v.is_empty() && !v.as_encoded_bytes().starts_with(b"-")
    }
    fn on_off(v: &OsString) -> Option<bool> {
        match v.to_str()? {
            "on" => Some(true),
            "off" => Some(false),
            _ => None,
        }
    }
    match args {
        [cmd] if cmd == "setup" => Some(Action::Setup(None)),
        [cmd, flag, path] if cmd == "setup" && flag == "--root" && operand(path) => {
            Some(Action::Setup(Some(PathBuf::from(path))))
        }
        [cmd, sub, path] if cmd == "roots" && sub == "add" && operand(path) => {
            Some(Action::AddRoot(PathBuf::from(path)))
        }
        [cmd, sub, alias] if cmd == "roots" && sub == "remove" && operand(alias) => {
            Some(Action::RemoveRoot(alias.to_str()?.to_owned()))
        }
        [cmd, name, value] if cmd == "permissions" && operand(name) => Some(Action::Permission(
            name.to_str()?.to_owned(),
            on_off(value)?,
        )),
        [cmd, name]
            if (cmd == "connect" || cmd == "disconnect")
                && matches!(name.to_str()?, "openai_tunnel" | "tailscale" | "zrok2") =>
        {
            Some(Action::Provider(
                name.to_str()?.to_owned(),
                cmd == "connect",
            ))
        }
        _ => None,
    }
}

pub fn run(profile: &Path, action: Action, json: bool, no_color: bool) -> ExitCode {
    #[cfg(target_os = "linux")]
    {
        match crate::owner::offline_admin(profile, action) {
            Ok(_) if json => crate::write_stdout(b"{\"saved\":true,\"runtime\":\"not_started\"}\n"),
            Ok(_) => crate::write_stdout(b"Settings saved offline. No Core started.\n"),
            Err(message) => refuse(no_color, message),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        // Consume fields on platforms where the actual owner activation and
        // private settings boundary are not available to the standalone CLI.
        let _ = (profile, json);
        match action {
            Action::Setup(root) => drop(root),
            Action::AddRoot(path) => drop(path),
            Action::RemoveRoot(alias) => drop(alias),
            Action::Permission(name, enabled) | Action::Provider(name, enabled) => {
                drop((name, enabled))
            }
        }
        refuse(
            no_color,
            "Use the installed Desktop owner; offline CLI settings are supported only on Linux.",
        )
    }
}

fn refuse(no_color: bool, message: &str) -> ExitCode {
    let rendered = style::error(style::stderr_depth(no_color), message);
    let _ = crate::write_stderr(rendered.as_bytes());
    ExitCode::from(78)
}
