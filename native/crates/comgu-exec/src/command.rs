//! Shell command preparation and scoped working-directory resolution.
//!
//! `exec_command` runs model-issued command strings through the host shell
//! (v4 parity): PowerShell quoting is repaired, PowerShell globs and braces
//! are normalized, bare `rg` is bound to the bundled ripgrep, `cmds` are
//! composed into one shell program, and the shell argv is derived from the
//! detected shell. The working directory must resolve inside one of the
//! host-approved roots and is passed to the terminal engine as a
//! [`CommandScope`].

use crate::args::ExecCommandArgs;
use crate::batch::compose_command_batch;
use crate::env::{ensure_usable_path, env_value, prepend_path};
use crate::hints::{bind_bundled_ripgrep, normalize_shell_command, repair_powershell_quoting};
use crate::ripgrep::{locate_bundled_ripgrep, locate_ripgrep};
use crate::shell::{
    DetectedShell, ShellType, default_user_shell, derive_exec_args,
    get_shell_by_model_provided_path, prefix_powershell_script_with_utf8, which,
};
use crate::toolchain::{RealProbe, ensure_dev_toolchain};
use comgu_files::{ApprovedRoots, RootAuthority};
use comgu_terminal::{CommandScope, CommandSpec, MAX_ROOTS};
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

const MAX_WORKDIR_BYTES: usize = 4096;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedWorkdir {
    pub physical: PathBuf,
    pub display: String,
    pub roots: Vec<PathBuf>,
}

/// One `exec_command` call after shell selection and command rewriting.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PreparedExec {
    pub shell: DetectedShell,
    pub raw_commands: Vec<String>,
    pub bound_commands: Vec<String>,
    pub bound_command: String,
    /// Shell argv used for `apply_patch` interception (no UTF-8 prefix).
    pub argv: Vec<String>,
    /// Shell argv handed to the terminal engine.
    pub spawn_argv: Vec<String>,
    pub display_command: String,
    pub notes: Vec<String>,
    pub is_batch: bool,
}

/// Resolves the shell for one call: the explicitly requested shell, or the
/// host default. An explicit shell that cannot be resolved is refused rather
/// than silently replaced by another shell.
pub fn select_shell(
    args: &ExecCommandArgs,
    workdir: &ResolvedWorkdir,
) -> Result<DetectedShell, String> {
    match &args.shell {
        None => Ok(default_user_shell()),
        Some(requested) => get_shell_by_model_provided_path(requested, &workdir.physical)
            .ok_or_else(|| {
                let quoted =
                    serde_json::to_string(requested).unwrap_or_else(|_| format!("\"{requested}\""));
                format!(
                    "SHELL_NOT_FOUND: the explicitly requested shell {quoted} could not be resolved. \
No command was run. Omit shell to use the configured default, or provide an existing recognised shell binary."
                )
            }),
    }
}

fn os_strings_to_strings(values: &[OsString]) -> Vec<String> {
    values
        .iter()
        .map(|value| value.to_string_lossy().into_owned())
        .collect()
}

/// Repairs, normalizes, binds and composes the commands, then derives the
/// shell argv for the interception pass and the real spawn.
pub fn prepare_exec(
    args: &ExecCommandArgs,
    workdir: &ResolvedWorkdir,
    shell: &DetectedShell,
) -> PreparedExec {
    let is_batch = args.is_batch;
    let ripgrep = locate_ripgrep().map(|path| path.to_string_lossy().into_owned());
    let lister = |relative: &str| -> Vec<String> {
        fs::read_dir(workdir.physical.join(relative))
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut bound_commands = Vec::with_capacity(args.commands.len());
    let mut notes = Vec::new();
    for (index, raw) in args.commands.iter().enumerate() {
        let repaired = repair_powershell_quoting(raw, shell.shell_type);
        let normalized = normalize_shell_command(&repaired.cmd, shell.shell_type, Some(&lister));
        let prefix = |note: &str| {
            if is_batch {
                format!("Command {}: {note}", index + 1)
            } else {
                note.to_owned()
            }
        };
        notes.extend(repaired.notes.iter().map(|note| prefix(note)));
        notes.extend(normalized.notes.iter().map(|note| prefix(note)));
        let bound = bind_bundled_ripgrep(
            &normalized.cmd,
            shell.shell_type,
            if shell.shell_type == ShellType::Cmd {
                None
            } else {
                ripgrep.as_deref()
            },
        );
        bound_commands.push(bound);
    }
    let bound_command = if is_batch {
        compose_command_batch(&bound_commands, shell.shell_type)
    } else {
        bound_commands[0].clone()
    };
    let use_login = args.login.unwrap_or(!cfg!(windows));
    let argv = os_strings_to_strings(&derive_exec_args(shell, &bound_command, use_login, None));
    let packaged_tool_dir = if !cfg!(windows) && use_login {
        locate_bundled_ripgrep()
            .and_then(|path| path.parent().map(|dir| dir.to_string_lossy().into_owned()))
    } else {
        None
    };
    let mut spawn_argv = derive_exec_args(
        shell,
        &bound_command,
        use_login,
        packaged_tool_dir.as_deref(),
    );
    if shell.shell_type == ShellType::PowerShell {
        spawn_argv = prefix_powershell_script_with_utf8(&spawn_argv);
    }
    let display_command = if is_batch {
        format!(
            "[batch {}] {}",
            args.commands.len(),
            args.commands.join(" ; ")
        )
    } else {
        args.commands[0].clone()
    };
    PreparedExec {
        shell: shell.clone(),
        raw_commands: args.commands.clone(),
        bound_commands,
        bound_command,
        argv,
        spawn_argv: os_strings_to_strings(&spawn_argv),
        display_command,
        notes,
        is_batch,
    }
}

/// Builds the child environment overrides: the inherited PATH with the bundled
/// ripgrep directory first, discovered JAVA_HOME/GOROOT when the tool would
/// otherwise be unreachable, and the Windows system path repair.
pub fn build_child_env() -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = Vec::new();
    for key in ["PATH", "JAVA_HOME", "GOROOT", "SystemRoot", "windir"] {
        if let Some(value) = std::env::var_os(key) {
            env.push((OsString::from(key), value));
        }
    }
    if let Some(ripgrep) = locate_ripgrep()
        && let Some(dir) = ripgrep.parent()
    {
        prepend_path(&mut env, &dir.to_string_lossy());
    }
    let _ = ensure_dev_toolchain(&mut env, &RealProbe);
    ensure_usable_path(&mut env);
    let mut overrides = Vec::new();
    for key in ["PATH", "JAVA_HOME", "GOROOT"] {
        if let Some(value) = env_value(&env, key) {
            overrides.push((OsString::from(key), OsString::from(value)));
        }
    }
    overrides
}

fn resolve_program_path(program: &str, cwd: &Path) -> Option<PathBuf> {
    let path = Path::new(program);
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    if program.contains('/') || program.contains('\\') {
        return Some(cwd.join(path));
    }
    which(program)
}

/// Builds the terminal `CommandSpec` for one shell invocation.
pub fn build_shell_spec(
    argv: &[String],
    workdir: &ResolvedWorkdir,
    env: &[(OsString, OsString)],
) -> Result<CommandSpec, String> {
    let Some(program) = argv.first() else {
        return Err("command is empty".to_owned());
    };
    let program = resolve_program_path(program, &workdir.physical)
        .ok_or_else(|| format!("shell not found: {program}"))?;
    let scope = CommandScope::new(workdir.roots.clone(), workdir.physical.clone())
        .map_err(|_| "workdir is outside the approved folders".to_owned())?;
    let args: Vec<OsString> = argv[1..].iter().map(OsString::from).collect();
    let mut spec = CommandSpec::new(program, args, scope)
        .map_err(|_| "command is invalid or exceeds the argument bounds".to_owned())?;
    for (key, value) in env {
        match spec.clone().with_env(key.clone(), value.clone()) {
            Ok(next) => spec = next,
            // A Windows PATH routinely exceeds the terminal engine's per-value
            // bound; the child still inherits the parent PATH, and bare `rg` is
            // already bound to the absolute bundled path by the command rewrite.
            Err(_) if key == "PATH" => continue,
            Err(_) => {
                return Err("command is invalid or exceeds the environment bounds".to_owned());
            }
        }
    }
    spec.with_env("CODEX_CI", "1")
        .map_err(|_| "command is invalid or exceeds the environment bounds".to_owned())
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
    use crate::args::parse_exec_command_args;
    use serde_json::json;

    fn workdir() -> ResolvedWorkdir {
        ResolvedWorkdir {
            physical: if cfg!(windows) {
                PathBuf::from(r"C:\project")
            } else {
                PathBuf::from("/project")
            },
            display: "/project".to_owned(),
            roots: vec![if cfg!(windows) {
                PathBuf::from(r"C:\project")
            } else {
                PathBuf::from("/project")
            }],
        }
    }

    fn shell(shell_type: ShellType, path: &str) -> DetectedShell {
        DetectedShell {
            shell_type,
            shell_path: PathBuf::from(path),
        }
    }

    #[test]
    fn prepare_exec_derives_shell_argv_for_single_and_batch_commands() {
        let default_flag = if cfg!(windows) { "-c" } else { "-lc" };
        let args = parse_exec_command_args(&json!({ "cmd": "echo hi" })).unwrap();
        let bash = shell(ShellType::Bash, "/bin/bash");
        let prepared = prepare_exec(&args, &workdir(), &bash);
        assert_eq!(prepared.argv, vec!["/bin/bash", default_flag, "echo hi"]);
        assert_eq!(prepared.spawn_argv, prepared.argv);
        assert_eq!(prepared.display_command, "echo hi");
        assert!(!prepared.is_batch);

        let args = parse_exec_command_args(&json!({ "cmd": "echo hi", "login": true })).unwrap();
        let prepared = prepare_exec(&args, &workdir(), &bash);
        assert_eq!(prepared.argv, vec!["/bin/bash", "-lc", "echo hi"]);

        let args = parse_exec_command_args(&json!({ "cmd": "echo hi", "login": false })).unwrap();
        let prepared = prepare_exec(&args, &workdir(), &bash);
        assert_eq!(prepared.argv, vec!["/bin/bash", "-c", "echo hi"]);

        let args = parse_exec_command_args(&json!({ "cmds": ["echo one", "exit 3"] })).unwrap();
        let prepared = prepare_exec(&args, &workdir(), &bash);
        assert!(prepared.is_batch);
        assert_eq!(prepared.bound_commands, vec!["echo one", "exit 3"]);
        assert!(
            prepared.bound_command.contains("__cos_batch_exit=0"),
            "{}",
            prepared.bound_command
        );
        assert_eq!(prepared.argv[0], "/bin/bash");
        assert_eq!(prepared.argv[1], default_flag);
        assert_eq!(prepared.display_command, "[batch 2] echo one ; exit 3");
    }

    #[test]
    fn prepare_exec_repairs_powershell_quoting_and_prefixes_utf8_on_spawn() {
        let args = parse_exec_command_args(&json!({
            "cmd": "Write-Output \"a\\\"b\"",
            "login": false
        }))
        .unwrap();
        let pwsh = shell(ShellType::PowerShell, r"C:\pwsh.exe");
        let prepared = prepare_exec(&args, &workdir(), &pwsh);
        assert_eq!(prepared.bound_command, "Write-Output 'a\\\"b'");
        assert_eq!(prepared.notes.len(), 1);
        assert_eq!(prepared.argv[0], r"C:\pwsh.exe");
        assert_eq!(prepared.argv[1], "-NoProfile");
        assert_eq!(prepared.argv[2], "-Command");
        assert_eq!(prepared.argv[3], prepared.bound_command);
        assert!(prepared.spawn_argv[3].starts_with(crate::shell::UTF8_OUTPUT_PREFIX));
        assert!(prepared.spawn_argv[3].ends_with(&prepared.bound_command));
    }

    #[test]
    fn select_shell_refuses_unknown_explicit_shells() {
        let args = parse_exec_command_args(&json!({ "cmd": "echo hi", "shell": "fish" })).unwrap();
        let error = select_shell(&args, &workdir()).unwrap_err();
        assert!(error.starts_with("SHELL_NOT_FOUND:"), "{error}");
        assert!(error.contains("\"fish\""), "{error}");
    }
}
