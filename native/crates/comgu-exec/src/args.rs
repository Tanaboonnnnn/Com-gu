//! Strict argument validation for `exec_command` and `write_stdin`.
//!
//! The descriptors are pinned to the v4.1.7 Core surface, so unknown
//! properties, wrong types, out-of-range numbers and status-mode combinations
//! are refused before any process or session work happens.

use serde_json::Value;

pub const MAX_COMMANDS: usize = 20;
pub const MAX_COMMAND_BYTES: usize = 64 * 1024;
pub const MAX_WORKDIR_BYTES: usize = 4096;
pub const MAX_CHARS_BYTES: usize = 64 * 1024;
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecCommandArgs {
    pub commands: Vec<String>,
    pub is_batch: bool,
    pub workdir: Option<String>,
    pub yield_time_ms: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub tty: bool,
    pub shell: Option<String>,
    pub login: Option<bool>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WriteMode {
    Input,
    Status,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WriteStdinArgs {
    pub session_id: i64,
    pub mode: WriteMode,
    pub status_handle: Option<String>,
    pub terminal_handle: Option<String>,
    pub chars: Option<String>,
    pub yield_time_ms: Option<u64>,
    pub max_output_tokens: Option<u64>,
}

pub fn parse_exec_command_args(value: &Value) -> Result<ExecCommandArgs, String> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid("exec_command", "arguments must be an object"))?;
    for key in object.keys() {
        if !matches!(
            key.as_str(),
            "cmd"
                | "cmds"
                | "workdir"
                | "tty"
                | "yield_time_ms"
                | "max_output_tokens"
                | "shell"
                | "login"
        ) {
            return Err(invalid(
                "exec_command",
                &format!("unexpected property {key}"),
            ));
        }
    }
    let cmd = match object.get("cmd") {
        Some(value) => Some(string_field(
            "exec_command",
            "cmd",
            value,
            MAX_COMMAND_BYTES,
        )?),
        None => None,
    };
    let cmds = match object.get("cmds") {
        Some(value) => Some(commands_field(value)?),
        None => None,
    };
    let (commands, is_batch) = match (cmd, cmds) {
        (Some(cmd), None) => {
            if cmd.trim().is_empty() {
                return Err(invalid("exec_command", "cmd must not be empty"));
            }
            (vec![cmd], false)
        }
        (None, Some(cmds)) => (cmds, true),
        _ => {
            return Err(invalid(
                "exec_command",
                "exec_command requires exactly one of cmd or cmds",
            ));
        }
    };
    let shell = match object.get("shell") {
        Some(value) => Some(string_field(
            "exec_command",
            "shell",
            value,
            MAX_WORKDIR_BYTES,
        )?),
        None => None,
    };
    let workdir = match object.get("workdir") {
        Some(value) => Some(string_field(
            "exec_command",
            "workdir",
            value,
            MAX_WORKDIR_BYTES,
        )?),
        None => None,
    };
    let yield_time_ms = match object.get("yield_time_ms") {
        Some(value) => Some(unsigned_field("exec_command", "yield_time_ms", value)?),
        None => None,
    };
    let max_output_tokens = match object.get("max_output_tokens") {
        Some(value) => Some(unsigned_field("exec_command", "max_output_tokens", value)?),
        None => None,
    };
    let tty = match object.get("tty") {
        Some(value) => bool_field("exec_command", "tty", value)?,
        None => false,
    };
    let login = match object.get("login") {
        Some(value) => Some(bool_field("exec_command", "login", value)?),
        None => None,
    };
    Ok(ExecCommandArgs {
        commands,
        is_batch,
        workdir,
        yield_time_ms,
        max_output_tokens,
        tty,
        shell,
        login,
    })
}

pub fn parse_write_stdin_args(value: &Value) -> Result<WriteStdinArgs, String> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid("write_stdin", "arguments must be an object"))?;
    for key in object.keys() {
        if !matches!(
            key.as_str(),
            "session_id"
                | "mode"
                | "status_handle"
                | "terminal_handle"
                | "chars"
                | "yield_time_ms"
                | "max_output_tokens"
        ) {
            return Err(invalid(
                "write_stdin",
                &format!("unexpected property {key}"),
            ));
        }
    }
    let session_id = match object.get("session_id") {
        Some(value) => int32_field("write_stdin", "session_id", value)?,
        None => return Err(invalid("write_stdin", "session_id is required")),
    };
    let mode = match object.get("mode") {
        Some(value) => match value.as_str() {
            Some("status") => WriteMode::Status,
            Some(_) => return Err(invalid("write_stdin", "mode must be status")),
            None => return Err(invalid("write_stdin", "mode must be a string")),
        },
        None => WriteMode::Input,
    };
    let status_handle = match object.get("status_handle") {
        Some(value) => Some(uuid_field("write_stdin", "status_handle", value)?),
        None => None,
    };
    let terminal_handle = match object.get("terminal_handle") {
        Some(value) => Some(uuid_field("write_stdin", "terminal_handle", value)?),
        None => None,
    };
    let chars = match object.get("chars") {
        Some(value) => Some(string_field(
            "write_stdin",
            "chars",
            value,
            MAX_CHARS_BYTES,
        )?),
        None => None,
    };
    let yield_time_ms = match object.get("yield_time_ms") {
        Some(value) => Some(unsigned_field("write_stdin", "yield_time_ms", value)?),
        None => None,
    };
    let max_output_tokens = match object.get("max_output_tokens") {
        Some(value) => Some(unsigned_field("write_stdin", "max_output_tokens", value)?),
        None => None,
    };
    if mode == WriteMode::Status {
        if status_handle.is_none() {
            return Err(invalid("write_stdin", "status mode requires status_handle"));
        }
        for (field, present) in [
            ("chars", chars.is_some()),
            ("yield_time_ms", yield_time_ms.is_some()),
            ("max_output_tokens", max_output_tokens.is_some()),
            ("terminal_handle", terminal_handle.is_some()),
        ] {
            if present {
                return Err(invalid(
                    "write_stdin",
                    &format!("{field} is not used in status mode"),
                ));
            }
        }
    } else if status_handle.is_some() {
        return Err(invalid("write_stdin", "status_handle requires status mode"));
    }
    Ok(WriteStdinArgs {
        session_id,
        mode,
        status_handle,
        terminal_handle,
        chars,
        yield_time_ms,
        max_output_tokens,
    })
}

fn invalid(tool: &str, detail: &str) -> String {
    format!("Invalid arguments for {tool}: {detail}")
}

fn string_field(tool: &str, name: &str, value: &Value, max_bytes: usize) -> Result<String, String> {
    let Some(text) = value.as_str() else {
        return Err(invalid(tool, &format!("{name} must be a string")));
    };
    if text.len() > max_bytes {
        return Err(invalid(tool, &format!("{name} is too long")));
    }
    if text.contains('\0') {
        return Err(invalid(tool, &format!("{name} contains a null byte")));
    }
    Ok(text.to_owned())
}

fn commands_field(value: &Value) -> Result<Vec<String>, String> {
    let Some(items) = value.as_array() else {
        return Err(invalid("exec_command", "cmds must be an array of strings"));
    };
    if items.is_empty() || items.len() > MAX_COMMANDS {
        return Err(invalid(
            "exec_command",
            &format!("cmds must contain 1 to {MAX_COMMANDS} entries"),
        ));
    }
    let mut commands = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let command = string_field(
            "exec_command",
            &format!("cmds[{}]", index + 1),
            item,
            MAX_COMMAND_BYTES,
        )?;
        if command.trim().is_empty() {
            return Err(invalid(
                "exec_command",
                &format!("cmds[{}] must not be empty", index + 1),
            ));
        }
        commands.push(command);
    }
    Ok(commands)
}

fn bool_field(tool: &str, name: &str, value: &Value) -> Result<bool, String> {
    value
        .as_bool()
        .ok_or_else(|| invalid(tool, &format!("{name} must be a boolean")))
}

fn unsigned_field(tool: &str, name: &str, value: &Value) -> Result<u64, String> {
    if let Some(number) = value.as_u64() {
        return Ok(number);
    }
    if let Some(number) = value.as_f64()
        && number.is_finite()
        && number.fract() == 0.0
        && (0.0..=MAX_SAFE_INTEGER).contains(&number)
    {
        return Ok(number as u64);
    }
    Err(invalid(
        tool,
        &format!("{name} must be a non-negative integer"),
    ))
}

fn int32_field(tool: &str, name: &str, value: &Value) -> Result<i64, String> {
    let number = if let Some(number) = value.as_i64() {
        number
    } else if let Some(number) = value.as_f64()
        && number.is_finite()
        && number.fract() == 0.0
        && (-2_147_483_648.0..=2_147_483_647.0).contains(&number)
    {
        number as i64
    } else {
        return Err(invalid(tool, &format!("{name} must be an integer")));
    };
    if !(-2_147_483_648..=2_147_483_647).contains(&number) {
        return Err(invalid(tool, &format!("{name} is out of range")));
    }
    Ok(number)
}

fn uuid_field(tool: &str, name: &str, value: &Value) -> Result<String, String> {
    let Some(text) = value.as_str() else {
        return Err(invalid(tool, &format!("{name} must be a string")));
    };
    if !is_uuid(text) {
        return Err(invalid(tool, &format!("{name} must be a UUID")));
    }
    Ok(text.to_owned())
}

pub fn is_uuid(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate() {
        match index {
            8 | 13 | 18 | 23 => {
                if *byte != b'-' {
                    return false;
                }
            }
            _ => {
                if !byte.is_ascii_hexdigit() {
                    return false;
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exec_command_requires_exactly_one_of_cmd_or_cmds() {
        assert!(parse_exec_command_args(&json!({})).is_err());
        assert!(parse_exec_command_args(&json!({ "cmd": "a", "cmds": ["b"] })).is_err());
        assert!(parse_exec_command_args(&json!({ "cmd": "" })).is_err());
        assert!(parse_exec_command_args(&json!({ "cmds": [] })).is_err());
        assert!(parse_exec_command_args(&json!({ "cmds": ["a", ""] })).is_err());
        let single = parse_exec_command_args(&json!({ "cmd": "/bin/echo hi" })).unwrap();
        assert!(!single.is_batch);
        assert_eq!(single.commands, vec!["/bin/echo hi"]);
        let batch = parse_exec_command_args(&json!({ "cmds": ["a", "b"] })).unwrap();
        assert!(batch.is_batch);
        assert_eq!(batch.commands, vec!["a", "b"]);
    }

    #[test]
    fn exec_command_rejects_unknown_properties_and_bad_types() {
        assert!(parse_exec_command_args(&json!({ "cmd": "a", "extra": 1 })).is_err());
        assert!(parse_exec_command_args(&json!({ "cmd": "a", "shell": 1 })).is_err());
        let with_shell =
            parse_exec_command_args(&json!({ "cmd": "a", "shell": "bash", "login": true }))
                .unwrap();
        assert_eq!(with_shell.shell.as_deref(), Some("bash"));
        assert_eq!(with_shell.login, Some(true));
        let defaults = parse_exec_command_args(&json!({ "cmd": "a" })).unwrap();
        assert_eq!(defaults.shell, None);
        assert_eq!(defaults.login, None);
        assert!(parse_exec_command_args(&json!({ "cmd": 1 })).is_err());
        assert!(parse_exec_command_args(&json!({ "cmd": "a", "tty": "yes" })).is_err());
        assert!(parse_exec_command_args(&json!({ "cmd": "a", "yield_time_ms": -1 })).is_err());
        assert!(parse_exec_command_args(&json!({ "cmd": "a", "yield_time_ms": 1.5 })).is_err());
        assert!(parse_exec_command_args(&json!({ "cmd": "a", "yield_time_ms": 250.0 })).is_ok());
        assert!(parse_exec_command_args(&json!({ "cmd": "a", "max_output_tokens": "x" })).is_err());
        assert!(parse_exec_command_args(&json!({ "cmd": "a", "workdir": 3 })).is_err());
        assert!(parse_exec_command_args(&json!([1])).is_err());
    }

    #[test]
    fn write_stdin_status_mode_rules_are_enforced() {
        let handle = "123e4567-e89b-12d3-a456-426614174000";
        assert!(parse_write_stdin_args(&json!({})).is_err());
        assert!(parse_write_stdin_args(&json!({ "session_id": "x" })).is_err());
        assert!(parse_write_stdin_args(&json!({ "session_id": 1000, "mode": "other" })).is_err());
        assert!(parse_write_stdin_args(&json!({ "session_id": 1000, "mode": "status" })).is_err());
        assert!(
            parse_write_stdin_args(
                &json!({ "session_id": 1000, "mode": "status", "status_handle": "nope" })
            )
            .is_err()
        );
        assert!(
            parse_write_stdin_args(&json!({
                "session_id": 1000, "mode": "status", "status_handle": handle, "chars": "x"
            }))
            .is_err()
        );
        assert!(
            parse_write_stdin_args(&json!({
                "session_id": 1000, "status_handle": handle
            }))
            .is_err()
        );
        let status = parse_write_stdin_args(&json!({
            "session_id": 1000, "mode": "status", "status_handle": handle
        }))
        .unwrap();
        assert_eq!(status.mode, WriteMode::Status);
        let input = parse_write_stdin_args(&json!({
            "session_id": 1000, "chars": "hi\n", "terminal_handle": handle
        }))
        .unwrap();
        assert_eq!(input.mode, WriteMode::Input);
        assert_eq!(input.chars.as_deref(), Some("hi\n"));
    }

    #[test]
    fn uuid_validation_matches_the_schema_shape() {
        assert!(is_uuid("123e4567-e89b-12d3-a456-426614174000"));
        assert!(is_uuid("123E4567-E89B-12D3-A456-426614174000"));
        assert!(!is_uuid("123e4567e89b12d3a456426614174000"));
        assert!(!is_uuid("123e4567-e89b-12d3-a456-42661417400g"));
        assert!(!is_uuid(""));
    }
}
