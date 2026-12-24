//! Host shell detection and command derivation.
//!
//! Ports v4 `src/main/codex/shell.ts` (itself a port of Codex's
//! `shell_detect.rs`, `derive_exec_args` and the PowerShell UTF-8 prefix):
//! default shell selection per platform, explicit `shell` resolution, the
//! argv handed to the operating system, and shlex quoting for error text.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShellType {
    Zsh,
    Bash,
    PowerShell,
    Sh,
    Cmd,
}

impl ShellType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Zsh => "zsh",
            Self::Bash => "bash",
            Self::PowerShell => "powershell",
            Self::Sh => "sh",
            Self::Cmd => "cmd",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DetectedShell {
    pub shell_type: ShellType,
    pub shell_path: PathBuf,
}

/// Rust `Path::file_stem` as Node's `path.basename` + `path.extname` pair.
fn file_stem(candidate: &str) -> Option<String> {
    let base = candidate.rsplit(['/', '\\']).next().unwrap_or("");
    if base.is_empty() || base == "." || base == ".." {
        return None;
    }
    match base.rfind('.') {
        Some(index) if index > 0 => Some(base[..index].to_owned()),
        _ => Some(base.to_owned()),
    }
}

pub fn detect_shell_type(shell_path: &str) -> Option<ShellType> {
    match shell_path {
        "zsh" => Some(ShellType::Zsh),
        "sh" => Some(ShellType::Sh),
        "cmd" => Some(ShellType::Cmd),
        "bash" => Some(ShellType::Bash),
        "pwsh" | "powershell" => Some(ShellType::PowerShell),
        _ => {
            let stem = file_stem(shell_path)?;
            if stem != shell_path {
                detect_shell_type(&stem)
            } else {
                None
            }
        }
    }
}

fn file_exists(candidate: &Path) -> Option<PathBuf> {
    let metadata = fs::metadata(candidate).ok()?;
    if !metadata.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return None;
        }
    }
    Some(candidate.to_path_buf())
}

fn path_value() -> String {
    if cfg!(windows) {
        env::var("PATH")
            .or_else(|_| env::var("Path"))
            .unwrap_or_default()
    } else {
        env::var("PATH").unwrap_or_default()
    }
}

/// Stand-in for the `which` crate: PATH plus PATHEXT on Windows.
pub(crate) fn which(binary_name: &str) -> Option<PathBuf> {
    let raw_path = path_value();
    let separator = if cfg!(windows) { ';' } else { ':' };
    let extensions: Vec<String> = if cfg!(windows) {
        let pathext = env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned());
        let mut extensions = vec![String::new()];
        extensions.extend(
            pathext
                .split(';')
                .filter(|extension| !extension.is_empty())
                .map(str::to_owned),
        );
        extensions
    } else {
        vec![String::new()]
    };
    for dir in raw_path.split(separator) {
        if dir.is_empty() {
            continue;
        }
        let dir = dir.trim_matches('"');
        for extension in &extensions {
            let candidate = Path::new(dir).join(format!("{binary_name}{extension}"));
            if candidate.exists() && file_exists(&candidate).is_some() {
                return Some(candidate);
            }
        }
    }
    None
}

fn user_shell_path() -> Option<String> {
    if cfg!(windows) {
        return None;
    }
    env::var("SHELL").ok().filter(|shell| !shell.is_empty())
}

fn get_shell_path(
    shell_type: ShellType,
    provided_path: Option<&str>,
    binary_name: &str,
    fallback_paths: &[&str],
) -> Option<PathBuf> {
    if let Some(provided) = provided_path
        && let Some(found) = file_exists(Path::new(provided))
    {
        return Some(found);
    }
    if let Some(default_shell) = user_shell_path()
        && detect_shell_type(&default_shell) == Some(shell_type)
        && let Some(found) = file_exists(Path::new(&default_shell))
    {
        return Some(found);
    }
    if let Some(found) = which(binary_name) {
        return Some(found);
    }
    for candidate in fallback_paths {
        if let Some(found) = file_exists(Path::new(candidate)) {
            return Some(found);
        }
    }
    None
}

fn pwsh_fallback_paths() -> &'static [&'static str] {
    if cfg!(windows) {
        &["C:\\Program Files\\PowerShell\\7\\pwsh.exe"]
    } else if cfg!(target_os = "macos") {
        &["/opt/homebrew/bin/pwsh", "/usr/local/bin/pwsh"]
    } else {
        &["/usr/local/bin/pwsh"]
    }
}

fn powershell_fallback_paths() -> &'static [&'static str] {
    if cfg!(windows) {
        &["C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"]
    } else {
        &[]
    }
}

pub fn get_shell(shell_type: ShellType, path: Option<&str>) -> Option<DetectedShell> {
    let resolve = |binary: &str, fallbacks: &[&str]| {
        get_shell_path(shell_type, path, binary, fallbacks).map(|shell_path| DetectedShell {
            shell_type,
            shell_path,
        })
    };
    match shell_type {
        ShellType::Zsh => resolve("zsh", &["/bin/zsh"]),
        ShellType::Bash => resolve("bash", &["/bin/bash", "/usr/bin/bash"]),
        ShellType::Sh => resolve("sh", &["/bin/sh"]),
        ShellType::Cmd => resolve("cmd", &[]),
        ShellType::PowerShell => resolve("pwsh", pwsh_fallback_paths())
            .or_else(|| resolve("powershell", powershell_fallback_paths())),
    }
}

pub fn ultimate_fallback_shell() -> DetectedShell {
    if cfg!(windows) {
        DetectedShell {
            shell_type: ShellType::Cmd,
            shell_path: PathBuf::from("cmd.exe"),
        }
    } else {
        DetectedShell {
            shell_type: ShellType::Sh,
            shell_path: PathBuf::from("/bin/sh"),
        }
    }
}

/// Resolves a shell the model named explicitly.
///
/// A path-like value means exactly that file (relative paths resolve against
/// the command's working directory). Bare recognised names resolve through
/// PATH, with `pwsh` and `powershell` kept distinct so a missing PowerShell 7
/// never silently runs under Windows PowerShell 5.1.
pub fn get_shell_by_model_provided_path(shell_path: &str, cwd: &Path) -> Option<DetectedShell> {
    let shell_type = detect_shell_type(shell_path)?;
    let path_like = Path::new(shell_path).is_absolute()
        || shell_path.contains('/')
        || shell_path.contains('\\');
    if path_like {
        let resolved = if Path::new(shell_path).is_absolute() {
            PathBuf::from(shell_path)
        } else {
            cwd.join(shell_path)
        };
        return file_exists(&resolved).map(|shell_path| DetectedShell {
            shell_type,
            shell_path,
        });
    }
    let stem = file_stem(shell_path).map(|stem| stem.to_ascii_lowercase());
    if stem.as_deref() == Some("pwsh") {
        let resolved = which("pwsh").or_else(|| {
            pwsh_fallback_paths()
                .iter()
                .find_map(|candidate| file_exists(Path::new(candidate)))
        });
        return resolved.map(|shell_path| DetectedShell {
            shell_type: ShellType::PowerShell,
            shell_path,
        });
    }
    if stem.as_deref() == Some("powershell") {
        let resolved = which("powershell").or_else(|| {
            powershell_fallback_paths()
                .iter()
                .find_map(|candidate| file_exists(Path::new(candidate)))
        });
        return resolved.map(|shell_path| DetectedShell {
            shell_type: ShellType::PowerShell,
            shell_path,
        });
    }
    get_shell(shell_type, Some(shell_path))
}

/// POSIX default-shell preference: a configured supported login shell wins;
/// only the fallback differs by platform convention.
pub fn posix_shell_preference(platform: &str, configured: Option<ShellType>) -> Vec<ShellType> {
    let mut order = Vec::new();
    if let Some(configured) = configured {
        order.push(configured);
    }
    let fallback = if platform == "macos" {
        [ShellType::Zsh, ShellType::Bash]
    } else {
        [ShellType::Bash, ShellType::Zsh]
    };
    for shell_type in fallback {
        if !order.contains(&shell_type) {
            order.push(shell_type);
        }
    }
    order
}

pub fn default_user_shell() -> DetectedShell {
    if cfg!(windows) {
        return get_shell(ShellType::PowerShell, None).unwrap_or_else(ultimate_fallback_shell);
    }
    let configured = user_shell_path();
    let detected = configured.as_deref().and_then(detect_shell_type);
    posix_shell_preference(env::consts::OS, detected)
        .into_iter()
        .find_map(|shell_type| get_shell(shell_type, None))
        .unwrap_or_else(ultimate_fallback_shell)
}

/// `Shell::derive_exec_args`: the argv handed to the operating system.
pub fn derive_exec_args(
    shell: &DetectedShell,
    command: &str,
    use_login_shell: bool,
    packaged_tool_dir: Option<&str>,
) -> Vec<OsString> {
    let path = shell.shell_path.as_os_str().to_os_string();
    match shell.shell_type {
        ShellType::Zsh | ShellType::Bash | ShellType::Sh => {
            let flag = if use_login_shell { "-lc" } else { "-c" };
            match packaged_tool_dir {
                Some(dir) if use_login_shell && !dir.contains(':') => {
                    let dir = shlex_quote(dir);
                    let restore = format!(
                        "case \"${{PATH-}}\" in {dir}|{dir}:*) ;; *) export PATH={dir}\"${{PATH:+:$PATH}}\";; esac\n"
                    );
                    vec![
                        path,
                        OsString::from(flag),
                        OsString::from(format!("{restore}{command}")),
                    ]
                }
                _ => vec![path, OsString::from(flag), OsString::from(command)],
            }
        }
        ShellType::PowerShell => {
            let mut args = vec![path];
            if !use_login_shell {
                args.push(OsString::from("-NoProfile"));
            }
            args.push(OsString::from("-Command"));
            args.push(OsString::from(command));
            args
        }
        ShellType::Cmd => vec![path, OsString::from("/c"), OsString::from(command)],
    }
}

/// Prefixed command for PowerShell calls to restore the shell's own built-in
/// module root and request UTF-8 console output.
pub const UTF8_OUTPUT_PREFIX: &str = "try { $env:PSModulePath=[IO.Path]::Combine($PSHOME,'Modules')+[IO.Path]::PathSeparator+$env:PSModulePath } catch {}\n\
try { [Console]::OutputEncoding=[System.Text.Encoding]::UTF8 } catch {}\n";

const POWERSHELL_FLAGS: &[&str] = &["-nologo", "-noprofile", "-command", "-c"];

/// Splits a PowerShell invocation into (shell, script), or null when it is not one.
pub fn extract_powershell_command(command: &[OsString]) -> Option<(String, String)> {
    if command.len() < 3 {
        return None;
    }
    let shell = command[0].to_string_lossy().into_owned();
    if detect_shell_type(&shell) != Some(ShellType::PowerShell) {
        return None;
    }
    let mut index = 1;
    while index + 1 < command.len() {
        let flag = command[index].to_string_lossy().to_ascii_lowercase();
        if !POWERSHELL_FLAGS.contains(&flag.as_str()) {
            return None;
        }
        if flag == "-command" || flag == "-c" {
            let script = command[index + 1].to_string_lossy().into_owned();
            return Some((shell, script));
        }
        index += 1;
    }
    None
}

/// Makes a PowerShell child write UTF-8, which it otherwise only does at a real console.
pub fn prefix_powershell_script_with_utf8(command: &[OsString]) -> Vec<OsString> {
    let Some((_, script)) = extract_powershell_command(command) else {
        return command.to_vec();
    };
    let script = if script.trim_start().starts_with(UTF8_OUTPUT_PREFIX) {
        script
    } else {
        format!("{UTF8_OUTPUT_PREFIX}{script}")
    };
    let mut out = command[..command.len() - 1].to_vec();
    out.push(OsString::from(script));
    out
}

const SHLEX_SAFE: &[u8] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789,._+:@%/-";

pub fn shlex_quote(token: &str) -> String {
    if token.is_empty() {
        return "''".to_owned();
    }
    if token.bytes().all(|byte| SHLEX_SAFE.contains(&byte)) {
        return token.to_owned();
    }
    format!("'{}'", token.replace('\'', "'\\''"))
}

pub fn shlex_join(tokens: &[String]) -> String {
    if tokens.iter().any(|token| token.contains('\0')) {
        return "<command included NUL byte>".to_owned();
    }
    tokens
        .iter()
        .map(|token| shlex_quote(token))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_types_are_detected_from_names_and_paths() {
        assert_eq!(detect_shell_type("bash"), Some(ShellType::Bash));
        assert_eq!(detect_shell_type("/bin/zsh"), Some(ShellType::Zsh));
        assert_eq!(detect_shell_type("pwsh"), Some(ShellType::PowerShell));
        assert_eq!(detect_shell_type("powershell"), Some(ShellType::PowerShell));
        assert_eq!(
            detect_shell_type(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"),
            Some(ShellType::PowerShell)
        );
        assert_eq!(detect_shell_type("cmd.exe"), Some(ShellType::Cmd));
        assert_eq!(detect_shell_type("/usr/bin/sh"), Some(ShellType::Sh));
        assert_eq!(detect_shell_type("fish"), None);
        assert_eq!(detect_shell_type(""), None);
    }

    #[test]
    fn posix_preference_keeps_configured_shell_first() {
        assert_eq!(
            posix_shell_preference("linux", None),
            vec![ShellType::Bash, ShellType::Zsh]
        );
        assert_eq!(
            posix_shell_preference("macos", None),
            vec![ShellType::Zsh, ShellType::Bash]
        );
        assert_eq!(
            posix_shell_preference("linux", Some(ShellType::Zsh)),
            vec![ShellType::Zsh, ShellType::Bash]
        );
        assert_eq!(
            posix_shell_preference("macos", Some(ShellType::Bash)),
            vec![ShellType::Bash, ShellType::Zsh]
        );
    }

    #[test]
    fn derive_exec_args_matches_v4_shapes() {
        let bash = DetectedShell {
            shell_type: ShellType::Bash,
            shell_path: PathBuf::from("/bin/bash"),
        };
        assert_eq!(
            derive_exec_args(&bash, "echo hi", false, None),
            vec![
                OsString::from("/bin/bash"),
                OsString::from("-c"),
                OsString::from("echo hi")
            ]
        );
        assert_eq!(
            derive_exec_args(&bash, "echo hi", true, None),
            vec![
                OsString::from("/bin/bash"),
                OsString::from("-lc"),
                OsString::from("echo hi")
            ]
        );
        let restored = derive_exec_args(&bash, "rg foo", true, Some("/opt/rg dir"));
        assert_eq!(restored[1], OsString::from("-lc"));
        let script = restored[2].to_string_lossy().into_owned();
        assert!(script.starts_with("case \"${PATH-}\" in '/opt/rg dir'|'/opt/rg dir':*) ;; *) export PATH='/opt/rg dir'\"${PATH:+:$PATH}\";; esac\nrg foo"), "{script}");

        let pwsh = DetectedShell {
            shell_type: ShellType::PowerShell,
            shell_path: PathBuf::from("pwsh"),
        };
        assert_eq!(
            derive_exec_args(&pwsh, "Get-ChildItem", false, None),
            vec![
                OsString::from("pwsh"),
                OsString::from("-NoProfile"),
                OsString::from("-Command"),
                OsString::from("Get-ChildItem")
            ]
        );
        assert_eq!(
            derive_exec_args(&pwsh, "Get-ChildItem", true, None),
            vec![
                OsString::from("pwsh"),
                OsString::from("-Command"),
                OsString::from("Get-ChildItem")
            ]
        );
        let cmd = DetectedShell {
            shell_type: ShellType::Cmd,
            shell_path: PathBuf::from("cmd.exe"),
        };
        assert_eq!(
            derive_exec_args(&cmd, "dir", false, None),
            vec![
                OsString::from("cmd.exe"),
                OsString::from("/c"),
                OsString::from("dir")
            ]
        );
    }

    #[test]
    fn powershell_scripts_get_the_utf8_prefix_once() {
        let command = vec![
            OsString::from("pwsh"),
            OsString::from("-NoProfile"),
            OsString::from("-Command"),
            OsString::from("Write-Output hi"),
        ];
        let prefixed = prefix_powershell_script_with_utf8(&command);
        let script = prefixed[3].to_string_lossy().into_owned();
        assert!(script.starts_with(UTF8_OUTPUT_PREFIX), "{script}");
        assert!(script.ends_with("Write-Output hi"), "{script}");
        let again = prefix_powershell_script_with_utf8(&prefixed);
        assert_eq!(again, prefixed);
        let bash = vec![
            OsString::from("/bin/bash"),
            OsString::from("-c"),
            OsString::from("echo hi"),
        ];
        assert_eq!(prefix_powershell_script_with_utf8(&bash), bash);
    }

    #[test]
    fn shlex_quoting_matches_the_rust_crate() {
        assert_eq!(shlex_quote("plain"), "plain");
        assert_eq!(shlex_quote(""), "''");
        assert_eq!(shlex_quote("a b"), "'a b'");
        assert_eq!(shlex_quote("it's"), "'it'\\''s'");
        assert_eq!(shlex_join(&["rg".to_owned(), "a b".to_owned()]), "rg 'a b'");
        assert_eq!(
            shlex_join(&["a\0b".to_owned()]),
            "<command included NUL byte>"
        );
    }
}
