//! One shell program from several model-visible commands.
//!
//! Ports v4 `src/main/codex/command-batch.ts`: every item runs sequentially in
//! the same shell, so variables, environment changes and the working directory
//! survive between sections. The wrapper keeps going after a normal non-zero
//! result, labels each section with a random framing marker, and exits with
//! the first non-zero code after all commands have had a chance to run.

use crate::shell::ShellType;

const BATCH_MARKER_BYTES: usize = 12;

fn batch_marker() -> String {
    let mut bytes = [0u8; BATCH_MARKER_BYTES];
    crate::manager::random_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn command_banner(index: usize, count: usize, marker: &str) -> String {
    format!("--- command {index}/{count} --- [clf-batch:{marker}]")
}

fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn base64_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((triple >> 18) & 0x3f) as usize] as char);
        out.push(ALPHABET[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn powershell_batch(commands: &[String], marker: &str) -> String {
    let encoded: Vec<String> = commands
        .iter()
        .map(|command| format!("'{}'", base64_encode(command.as_bytes())))
        .collect();
    [
        format!("$__cos_batch_commands = @({})", encoded.join(", ")),
        "$__cos_batch_exit = 0".to_owned(),
        "for ($__cos_batch_index = 0; $__cos_batch_index -lt $__cos_batch_commands.Count; $__cos_batch_index++) {".to_owned(),
        format!(
            "  [Console]::Out.WriteLine((\"--- command {{0}}/{{1}} --- [clf-batch:{marker}]\" -f ($__cos_batch_index + 1), $__cos_batch_commands.Count))"
        ),
        "  $global:LASTEXITCODE = 0".to_owned(),
        "  try {".to_owned(),
        "    $__cos_batch_text = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($__cos_batch_commands[$__cos_batch_index]))".to_owned(),
        "    . ([ScriptBlock]::Create($__cos_batch_text))".to_owned(),
        "    $__cos_batch_succeeded = $?".to_owned(),
        "    $__cos_batch_code = if ($LASTEXITCODE -ne 0) { [int]$LASTEXITCODE } elseif ($__cos_batch_succeeded) { 0 } else { 1 }".to_owned(),
        "  } catch {".to_owned(),
        "    [Console]::Error.WriteLine($_.ToString())".to_owned(),
        "    $__cos_batch_code = 1".to_owned(),
        "  }".to_owned(),
        "  [Console]::Out.WriteLine()".to_owned(),
        format!(
            "  [Console]::Out.WriteLine((\"--- exit code {{0}} --- [clf-batch:{marker}]\" -f $__cos_batch_code))"
        ),
        "  if ($__cos_batch_code -ne 0 -and $__cos_batch_exit -eq 0) { $__cos_batch_exit = $__cos_batch_code }".to_owned(),
        "}".to_owned(),
        "exit $__cos_batch_exit".to_owned(),
    ]
    .join("\n")
}

fn posix_batch(commands: &[String], marker: &str) -> String {
    let mut lines = vec!["__cos_batch_exit=0".to_owned()];
    for (index, command) in commands.iter().enumerate() {
        lines.push(format!(
            "printf '%s\\n' {}",
            shell_single_quote(&command_banner(index + 1, commands.len(), marker))
        ));
        lines.push(format!("eval {}", shell_single_quote(command)));
        lines.push("__cos_batch_code=$?".to_owned());
        lines.push(format!(
            "printf '\\n%s\\n' \"--- exit code $__cos_batch_code --- [clf-batch:{marker}]\""
        ));
        lines.push(
            "if [ \"$__cos_batch_code\" -ne 0 ] && [ \"$__cos_batch_exit\" -eq 0 ]; then __cos_batch_exit=$__cos_batch_code; fi"
                .to_owned(),
        );
    }
    lines.push("exit \"$__cos_batch_exit\"".to_owned());
    lines.join("\n")
}

fn cmd_batch(commands: &[String], marker: &str) -> String {
    let mut lines = vec![
        "@echo off".to_owned(),
        "set \"__cos_batch_exit=0\"".to_owned(),
    ];
    for (index, command) in commands.iter().enumerate() {
        lines.push(format!(
            "echo {}",
            command_banner(index + 1, commands.len(), marker)
        ));
        lines.push(format!("call {command}"));
        lines.push("set \"__cos_batch_code=%errorlevel%\"".to_owned());
        lines.push("echo(".to_owned());
        lines.push(format!(
            "echo --- exit code %__cos_batch_code% --- [clf-batch:{marker}]"
        ));
        lines.push(
            "if not \"%__cos_batch_code%\"==\"0\" if \"%__cos_batch_exit%\"==\"0\" set \"__cos_batch_exit=%__cos_batch_code%\""
                .to_owned(),
        );
    }
    lines.push("exit /b %__cos_batch_exit%".to_owned());
    lines.join("\r\n")
}

pub fn compose_command_batch(commands: &[String], shell_type: ShellType) -> String {
    let marker = batch_marker();
    match shell_type {
        ShellType::PowerShell => powershell_batch(commands, &marker),
        ShellType::Cmd => cmd_batch(commands, &marker),
        ShellType::Bash | ShellType::Zsh | ShellType::Sh => posix_batch(commands, &marker),
    }
}

/// One command's slice of a batch result, recovered from the markers written above.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandBatchSection {
    /// 1-based position, as the marker states it.
    pub index: usize,
    pub exit_code: i32,
    /// Output between this command's banner and its exit-code marker.
    pub text: String,
}

/// Reads the sections back out of a batch result.
///
/// Sections are returned only when a banner and its exit-code marker were both
/// seen, so a truncated tail yields fewer sections rather than a section with
/// an invented status.
pub fn parse_command_batch_sections(output: &str) -> Vec<CommandBatchSection> {
    let mut sections = Vec::new();
    let lines: Vec<&str> = output
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let first_pattern = |line: &str| -> Option<(usize, String)> {
        let rest = line.strip_prefix("--- command 1/")?;
        let (count, rest) = rest.split_once(" --- [clf-batch:")?;
        let marker = rest.strip_suffix(']')?;
        if count.is_empty()
            || !count.bytes().all(|byte| byte.is_ascii_digit())
            || marker.len() != BATCH_MARKER_BYTES * 2
            || !marker
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return None;
        }
        Some((count.parse().ok()?, marker.to_owned()))
    };
    let Some(first_index) = lines.iter().position(|line| first_pattern(line).is_some()) else {
        return sections;
    };
    let Some((count, marker)) = first_pattern(lines[first_index]) else {
        return sections;
    };
    let banner_prefix = "--- command ";
    let banner_suffix = format!("/{count} --- [clf-batch:{marker}]");
    let exit_prefix = "--- exit code ";
    let exit_suffix = format!(" --- [clf-batch:{marker}]");
    let mut open: Option<(usize, Vec<&str>)> = None;
    for line in &lines[first_index..] {
        if let Some(rest) = line.strip_prefix(banner_prefix)
            && let Some(index_text) = rest.strip_suffix(&banner_suffix)
            && !index_text.is_empty()
            && index_text.bytes().all(|byte| byte.is_ascii_digit())
        {
            if let Ok(index) = index_text.parse::<usize>() {
                open = Some((index, Vec::new()));
                continue;
            }
        }
        let Some((index, body)) = open.as_mut() else {
            continue;
        };
        if let Some(rest) = line.strip_prefix(exit_prefix)
            && let Some(code_text) = rest.strip_suffix(&exit_suffix)
            && let Ok(code) = code_text.parse::<i32>()
        {
            sections.push(CommandBatchSection {
                index: *index,
                exit_code: code,
                text: body.join("\n"),
            });
            open = None;
            continue;
        }
        body.push(line);
    }
    sections
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_batch_round_trips_sections() {
        let commands = vec![
            "echo one".to_owned(),
            "exit 3".to_owned(),
            "echo two".to_owned(),
        ];
        let script = compose_command_batch(&commands, ShellType::Bash);
        assert!(script.starts_with("__cos_batch_exit=0\n"), "{script}");
        assert!(script.contains("eval 'echo one'"), "{script}");
        assert!(script.contains("exit \"$__cos_batch_exit\""), "{script}");
        let marker = script
            .split("[clf-batch:")
            .nth(1)
            .and_then(|rest| rest.split(']').next())
            .expect("marker")
            .to_owned();
        assert_eq!(marker.len(), 24);
        let output = format!(
            "--- command 1/3 --- [clf-batch:{marker}]\none\n--- exit code 0 --- [clf-batch:{marker}]\n--- command 2/3 --- [clf-batch:{marker}]\n--- exit code 3 --- [clf-batch:{marker}]\n--- command 3/3 --- [clf-batch:{marker}]\ntwo\n--- exit code 0 --- [clf-batch:{marker}]\n"
        );
        let sections = parse_command_batch_sections(&output);
        assert_eq!(sections.len(), 3);
        assert_eq!(sections[0].index, 1);
        assert_eq!(sections[0].exit_code, 0);
        assert_eq!(sections[0].text, "one");
        assert_eq!(sections[1].index, 2);
        assert_eq!(sections[1].exit_code, 3);
        assert_eq!(sections[2].text, "two");
    }

    #[test]
    fn powershell_batch_encodes_commands_as_base64() {
        let script = compose_command_batch(&["Write-Output hi".to_owned()], ShellType::PowerShell);
        assert!(
            script.contains("$__cos_batch_commands = @('V3JpdGUtT3V0cHV0IGhp')"),
            "{script}"
        );
        assert!(
            script.contains("[ScriptBlock]::Create($__cos_batch_text)"),
            "{script}"
        );
        assert!(script.ends_with("exit $__cos_batch_exit"), "{script}");
    }

    #[test]
    fn cmd_batch_uses_call_and_errorlevel() {
        let script = compose_command_batch(&["echo hi".to_owned()], ShellType::Cmd);
        assert!(script.contains("@echo off\r\n"), "{script}");
        assert!(script.contains("call echo hi\r\n"), "{script}");
        assert!(script.contains("exit /b %__cos_batch_exit%"), "{script}");
    }

    #[test]
    fn truncated_or_forged_output_yields_no_invented_sections() {
        assert!(parse_command_batch_sections("no markers here").is_empty());
        let marker = "0123456789abcdef01234567";
        let truncated = format!("--- command 1/2 --- [clf-batch:{marker}]\npartial");
        assert!(parse_command_batch_sections(&truncated).is_empty());
        let forged = "--- command 1/2 --- [clf-batch:0123456789abcdef01234567]\n--- exit code 0 --- [clf-batch:ffffffffffffffffffffffff]\n";
        assert!(parse_command_batch_sections(forged).is_empty());
    }
}
