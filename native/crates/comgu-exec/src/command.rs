//! Structured command parsing and scoped working-directory resolution.
//!
//! `exec_command` never invokes a shell. The command string is split into an
//! absolute program path plus bounded argv tokens; quotes group whitespace and
//! nothing is expanded. The working directory must resolve inside one of the
//! host-approved roots and is passed to the terminal engine as a
//! [`CommandScope`].

use comgu_files::{ApprovedRoots, RootAuthority};
use comgu_terminal::{CommandScope, CommandSpec, MAX_ROOTS};
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

pub const MAX_COMMAND_LINE_BYTES: usize = 64 * 1024;
const MAX_WORKDIR_BYTES: usize = 4096;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParsedCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedWorkdir {
    pub physical: PathBuf,
    pub display: String,
    pub roots: Vec<PathBuf>,
}

/// Splits one command line into an absolute program and literal argv tokens.
///
/// Single and double quotes group whitespace; there are no escape sequences,
/// variable expansions, globs, pipes or redirections. Unquoted shell control
/// operators are refused instead of being passed to the program as arguments.
pub fn parse_command_line(input: &str) -> Result<ParsedCommand, String> {
    if input.len() > MAX_COMMAND_LINE_BYTES {
        return Err("command is too long".to_owned());
    }
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        match ch {
            ' ' | '\t' => {
                if has_token {
                    tokens.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            '"' => {
                has_token = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some(other) => current.push(other),
                        None => return Err("unterminated double quote in command".to_owned()),
                    }
                }
            }
            '\'' => {
                has_token = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(other) => current.push(other),
                        None => return Err("unterminated single quote in command".to_owned()),
                    }
                }
            }
            '|' | '&' | ';' | '<' | '>' | '`' | '\n' | '\r' => {
                return Err(format!(
                    "shell syntax is not supported: unexpected `{ch}`; pass an absolute program and arguments"
                ));
            }
            other => {
                has_token = true;
                current.push(other);
            }
        }
    }
    if has_token {
        tokens.push(current);
    }
    if tokens.is_empty() {
        return Err("command is empty".to_owned());
    }
    let program = tokens.remove(0);
    let path = PathBuf::from(&program);
    if !path.is_absolute() {
        return Err(format!("program must be an absolute path: `{program}`"));
    }
    Ok(ParsedCommand {
        program: path,
        args: tokens.into_iter().map(OsString::from).collect(),
    })
}

/// Resolves `workdir` (virtual `/alias[/sub]` or a native absolute path) to a
/// canonical directory inside an approved root, plus its virtual display path.
pub fn resolve_workdir(
    roots: &ApprovedRoots,
    workdir: Option<&str>,
) -> Result<ResolvedWorkdir, String> {
    let snapshot = roots.snapshot();
    let aliases = snapshot.aliases();
    if aliases.is_empty() {
        return Err("no approved folder is available as a working directory".to_owned());
    }
    let mut physical_roots: Vec<PathBuf> = Vec::new();
    for alias in &aliases {
        if let Some(path) = snapshot.root_path(alias) {
            physical_roots.push(path.to_path_buf());
        }
    }
    let Some(raw) = workdir else {
        let alias = &aliases[0];
        let physical = snapshot
            .root_path(alias)
            .ok_or_else(|| "no approved folder is available as a working directory".to_owned())?
            .to_path_buf();
        let roots = scope_roots(&physical_roots, &physical);
        return Ok(ResolvedWorkdir {
            physical,
            display: format!("/{alias}"),
            roots,
        });
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("workdir is empty".to_owned());
    }
    if trimmed.len() > MAX_WORKDIR_BYTES || trimmed.contains('\0') {
        return Err("workdir is invalid".to_owned());
    }
    let virtual_path = is_virtual_path(&snapshot, trimmed);
    if virtual_path {
        let mut parts = trimmed.split('/').filter(|part| !part.is_empty());
        let alias = parts
            .next()
            .ok_or_else(|| "workdir is outside the approved folders".to_owned())?;
        let root = snapshot
            .root_path(alias)
            .ok_or_else(|| "workdir is outside the approved folders".to_owned())?
            .to_path_buf();
        let mut physical = root.clone();
        let mut display = format!("/{alias}");
        for part in parts {
            if part == "." || part == ".." {
                return Err("workdir must not contain `.` or `..` components".to_owned());
            }
            if part.contains('\\') || part.contains(':') {
                return Err("workdir is invalid".to_owned());
            }
            physical.push(part);
            display.push('/');
            display.push_str(part);
        }
        let canonical = canonical_directory(&physical)?;
        if !path_within(&root, &canonical) {
            return Err("workdir is outside the approved folders".to_owned());
        }
        let roots = scope_roots(&physical_roots, &canonical);
        return Ok(ResolvedWorkdir {
            physical: canonical,
            display,
            roots,
        });
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err("workdir must be an absolute path or a virtual /folder path".to_owned());
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
    {
        return Err("workdir must not contain `.` or `..` components".to_owned());
    }
    let canonical = canonical_directory(&path)?;
    let mut containing: Option<(String, PathBuf)> = None;
    for alias in &aliases {
        if let Some(root) = snapshot.root_path(alias)
            && path_within(root, &canonical)
        {
            containing = Some((alias.clone(), root.to_path_buf()));
            break;
        }
    }
    let Some((alias, root)) = containing else {
        return Err("workdir is outside the approved folders".to_owned());
    };
    let display = virtual_display(&alias, &root, &canonical);
    let roots = scope_roots(&physical_roots, &canonical);
    Ok(ResolvedWorkdir {
        physical: canonical,
        display,
        roots,
    })
}

pub fn build_spec(
    parsed: &ParsedCommand,
    workdir: &ResolvedWorkdir,
) -> Result<CommandSpec, String> {
    let scope = CommandScope::new(workdir.roots.clone(), workdir.physical.clone())
        .map_err(|_| "workdir is outside the approved folders".to_owned())?;
    let spec = CommandSpec::new(parsed.program.clone(), parsed.args.clone(), scope)
        .map_err(|_| "command is invalid or exceeds the argument bounds".to_owned())?;
    spec.with_env("CODEX_CI", "1")
        .map_err(|_| "command is invalid or exceeds the environment bounds".to_owned())
}

fn scope_roots(physical_roots: &[PathBuf], cwd: &Path) -> Vec<PathBuf> {
    if physical_roots.len() <= MAX_ROOTS {
        return physical_roots.to_vec();
    }
    physical_roots
        .iter()
        .filter(|root| path_within(root, cwd))
        .cloned()
        .collect()
}

fn is_virtual_path(snapshot: &comgu_files::RootSnapshot, trimmed: &str) -> bool {
    if !trimmed.starts_with('/') {
        return false;
    }
    if cfg!(windows) {
        return true;
    }
    match trimmed.split('/').find(|part| !part.is_empty()) {
        Some(first) => snapshot
            .aliases()
            .iter()
            .any(|alias| alias.eq_ignore_ascii_case(first)),
        None => false,
    }
}

fn canonical_directory(path: &Path) -> Result<PathBuf, String> {
    let canonical = fs::canonicalize(path).map_err(|_| "workdir is not available".to_owned())?;
    let canonical = normalize_verbatim(canonical);
    let metadata = fs::metadata(&canonical).map_err(|_| "workdir is not available".to_owned())?;
    if !metadata.is_dir() {
        return Err("workdir is not a directory".to_owned());
    }
    Ok(canonical)
}

fn virtual_display(alias: &str, root: &Path, canonical: &Path) -> String {
    let root_text = root.to_string_lossy();
    let canonical_text = canonical.to_string_lossy();
    let relative = if cfg!(windows) {
        canonical_text
            .strip_prefix(root_text.as_ref())
            .map(|rest| rest.trim_start_matches(['\\', '/']))
    } else {
        canonical_text
            .strip_prefix(root_text.as_ref())
            .map(|rest| rest.trim_start_matches('/'))
    };
    match relative {
        Some(rest) if !rest.is_empty() => format!("/{alias}/{}", rest.replace('\\', "/")),
        _ => format!("/{alias}"),
    }
}

fn normalize_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

pub(crate) fn path_within(root: &Path, child: &Path) -> bool {
    #[cfg(windows)]
    {
        let root = windows_key(root);
        let child = windows_key(child);
        if child.len() < root.len() || !child[..root.len()].eq_ignore_ascii_case(&root) {
            return false;
        }
        if child.len() == root.len() {
            return true;
        }
        root.last() == Some(&b'\\') || child[root.len()] == b'\\'
    }
    #[cfg(unix)]
    {
        let root = unix_key(root);
        let child = unix_key(child);
        if child.len() < root.len() || child[..root.len()] != root[..] {
            return false;
        }
        if child.len() == root.len() {
            return true;
        }
        root.last() == Some(&b'/') || child[root.len()] == b'/'
    }
    #[cfg(not(any(unix, windows)))]
    {
        child.starts_with(root)
    }
}

#[cfg(windows)]
fn windows_key(path: &Path) -> Vec<u8> {
    let mut text = path.to_string_lossy().replace('/', "\\");
    while text.len() > 3 && text.ends_with('\\') {
        text.pop();
    }
    text.to_ascii_lowercase().into_bytes()
}

#[cfg(unix)]
fn unix_key(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    while bytes.len() > 1 && bytes.ends_with(b"/") {
        bytes.pop();
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizer_groups_quotes_and_refuses_shell_syntax() {
        let program = if cfg!(windows) {
            r"C:\Windows\System32\echo.exe"
        } else {
            "/bin/echo"
        };
        let parsed =
            parse_command_line(&format!(r#""{program}" "hello world" 'a b' plain"#)).unwrap();
        assert_eq!(parsed.program, PathBuf::from(program));
        assert_eq!(
            parsed.args,
            vec![
                OsString::from("hello world"),
                OsString::from("a b"),
                OsString::from("plain")
            ]
        );
        let spaced_program = if cfg!(windows) {
            r"C:\Program Files\tool.exe"
        } else {
            "/opt/Program Files/tool"
        };
        let spaced = parse_command_line(&format!("\"{spaced_program}\" arg")).unwrap();
        assert_eq!(spaced.program, PathBuf::from(spaced_program));
        assert_eq!(spaced.args, vec![OsString::from("arg")]);
        assert!(parse_command_line("echo hi").is_err());
        assert!(parse_command_line(&format!("{program} hi | cat")).is_err());
        assert!(parse_command_line(&format!("{program} hi > out")).is_err());
        assert!(parse_command_line(&format!("{program} \"unterminated")).is_err());
        assert!(parse_command_line("   ").is_err());
    }
}
