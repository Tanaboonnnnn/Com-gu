//! `apply_patch` shell interception for `exec_command`.
//!
//! Ports v4 `src/main/codex/apply-patch/invocation.ts` (`maybeParseApplyPatchForExec`)
//! and the `runParsedPatch` flow in `src/main/mcp/tools-core.ts`: an explicit
//! `apply_patch <<'EOF' ... EOF` (optionally prefixed with `cd <path> &&`)
//! shell invocation is recognized before spawning the shell and applied through
//! the approved-root patch engine. A script that is itself a patch without an
//! explicit `apply_patch` call is refused with the implicit-invocation error.
//!
//! The v4 parser used tree-sitter-bash for the two accepted heredoc shapes;
//! this port recognizes exactly those shapes with a narrow line parser and
//! leaves everything else to the shell.

use crate::ExecResponse;
use crate::command::{ResolvedWorkdir, resolve_workdir};
use crate::text::{DEFAULT_MAX_OUTPUT_TOKENS, MAX_OUTPUT_TOKENS_CEILING, truncated_output};
use comgu_files::{ApprovedRoots, FileEngine};
use comgu_patch::{Capabilities, apply_patch_authorized, parse_patch};
use serde_json::json;
use std::path::Path;
use std::sync::Arc;

const APPLY_PATCH_COMMANDS: &[&str] = &["apply_patch", "applypatch"];
const IMPLICIT_INVOCATION: &str =
    "patch detected without explicit call to apply_patch. Rerun as [\"apply_patch\", \"<patch>\"]";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ApplyPatchShell {
    Unix,
    PowerShell,
    Cmd,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InterceptParse {
    NotApplyPatch,
    CorrectnessError(String),
    Body {
        patch: String,
        workdir: Option<String>,
    },
}

fn uses_windows_convention(cwd: &Path) -> bool {
    let text = cwd.to_string_lossy();
    let bytes = text.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/'))
        || text.starts_with("\\\\")
}

fn classify_shell_name(shell: &str, cwd: &Path) -> Option<String> {
    let windows = uses_windows_convention(cwd);
    let basename = if windows {
        shell.rsplit(['\\', '/']).next().unwrap_or("")
    } else {
        shell.rsplit('/').next().unwrap_or("")
    };
    if basename.is_empty() {
        return None;
    }
    let stem = match basename.rfind('.') {
        Some(index) if index > 0 => &basename[..index],
        _ => basename,
    };
    Some(stem.to_ascii_lowercase())
}

fn classify_shell(shell: &str, flag: &str, cwd: &Path) -> Option<ApplyPatchShell> {
    let name = classify_shell_name(shell, cwd)?;
    if matches!(name.as_str(), "bash" | "zsh" | "sh") && matches!(flag, "-lc" | "-c") {
        return Some(ApplyPatchShell::Unix);
    }
    if matches!(name.as_str(), "pwsh" | "powershell") && flag.eq_ignore_ascii_case("-command") {
        return Some(ApplyPatchShell::PowerShell);
    }
    if name == "cmd" && flag.eq_ignore_ascii_case("/c") {
        return Some(ApplyPatchShell::Cmd);
    }
    None
}

fn can_skip_flag(shell: &str, flag: &str, cwd: &Path) -> bool {
    classify_shell_name(shell, cwd)
        .is_some_and(|name| matches!(name.as_str(), "pwsh" | "powershell"))
        && flag.eq_ignore_ascii_case("-noprofile")
}

fn parse_shell_script(argv: &[String], cwd: &Path) -> Option<(ApplyPatchShell, String)> {
    match argv {
        [shell, flag, script] => {
            let shell_type = classify_shell(shell, flag, cwd)?;
            Some((shell_type, script.clone()))
        }
        [shell, skip_flag, flag, script] => {
            if !can_skip_flag(shell, skip_flag, cwd) {
                return None;
            }
            let shell_type = classify_shell(shell, flag, cwd)?;
            Some((shell_type, script.clone()))
        }
        _ => None,
    }
}

fn split_cd_prefix(first_line: &str) -> Option<(Option<String>, &str)> {
    let trimmed = first_line.trim_start();
    let Some(rest) = trimmed.strip_prefix("cd") else {
        return Some((None, first_line));
    };
    if !rest.starts_with(char::is_whitespace) {
        return Some((None, first_line));
    }
    let rest = rest.trim_start();
    let (path, after) = if let Some(inner) = rest.strip_prefix('\'') {
        let end = inner.find('\'')?;
        (inner[..end].to_owned(), &inner[end + 1..])
    } else if let Some(inner) = rest.strip_prefix('"') {
        let end = inner.find('"')?;
        (inner[..end].to_owned(), &inner[end + 1..])
    } else {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        (rest[..end].to_owned(), &rest[end..])
    };
    let after = after.trim_start();
    let command = after.strip_prefix("&&")?.trim_start();
    if path.is_empty() || command.is_empty() {
        return None;
    }
    Some((Some(path), command))
}

fn parse_heredoc_start(redirect: &str) -> Option<String> {
    let rest = redirect.strip_prefix("<<")?;
    if rest.starts_with('<') {
        return None;
    }
    let rest = rest.trim_start();
    let (delimiter, after) = if let Some(inner) = rest.strip_prefix('\'') {
        let end = inner.find('\'')?;
        (inner[..end].to_owned(), &inner[end + 1..])
    } else if let Some(inner) = rest.strip_prefix('"') {
        let end = inner.find('"')?;
        (inner[..end].to_owned(), &inner[end + 1..])
    } else {
        let end = rest
            .find(|ch: char| {
                ch.is_whitespace() || matches!(ch, ';' | '|' | '&' | '<' | '>' | '(' | ')')
            })
            .unwrap_or(rest.len());
        (rest[..end].to_owned(), &rest[end..])
    };
    if delimiter.is_empty() || !after.trim().is_empty() {
        return None;
    }
    Some(delimiter)
}

fn extract_apply_patch_from_bash(script: &str) -> Option<(String, Option<String>)> {
    let trimmed = script.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut lines = trimmed.split('\n');
    let first_line = lines.next()?.trim_end_matches('\r');
    let rest: Vec<&str> = lines
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let (workdir, command_part) = split_cd_prefix(first_line)?;
    let command_part = command_part.trim();
    let name_end = command_part
        .find(char::is_whitespace)
        .unwrap_or(command_part.len());
    let name = &command_part[..name_end];
    if !APPLY_PATCH_COMMANDS.contains(&name) {
        return None;
    }
    let redirect = command_part[name_end..].trim();
    let delimiter = parse_heredoc_start(redirect)?;
    let mut body_lines = Vec::new();
    let mut found = false;
    for line in rest {
        if line == delimiter {
            found = true;
            break;
        }
        body_lines.push(line);
    }
    if !found {
        return None;
    }
    let body = body_lines.join("\n");
    Some((body.trim_end_matches('\n').to_owned(), workdir))
}

/// `maybe_parse_apply_patch_verified_with_mode`'s parse half.
pub fn maybe_parse_apply_patch_for_exec(argv: &[String], cwd: &Path) -> InterceptParse {
    if argv.len() == 1 && parse_patch(&argv[0]).is_ok() {
        return InterceptParse::CorrectnessError(IMPLICIT_INVOCATION.to_owned());
    }
    if let Some((_, script)) = parse_shell_script(argv, cwd)
        && parse_patch(&script).is_ok()
    {
        return InterceptParse::CorrectnessError(IMPLICIT_INVOCATION.to_owned());
    }
    if argv.len() == 2 && APPLY_PATCH_COMMANDS.contains(&argv[0].as_str()) {
        return match parse_patch(&argv[1]) {
            Ok(_) => InterceptParse::Body {
                patch: argv[1].clone(),
                workdir: None,
            },
            Err(error) => InterceptParse::CorrectnessError(error.message().to_owned()),
        };
    }
    let Some((_, script)) = parse_shell_script(argv, cwd) else {
        return InterceptParse::NotApplyPatch;
    };
    let Some((body, workdir)) = extract_apply_patch_from_bash(&script) else {
        return InterceptParse::NotApplyPatch;
    };
    match parse_patch(&body) {
        Ok(_) => InterceptParse::Body {
            patch: body,
            workdir,
        },
        Err(error) => InterceptParse::CorrectnessError(error.message().to_owned()),
    }
}

fn is_relative_path(spelled: &str) -> bool {
    let trimmed = spelled.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return false;
    }
    #[cfg(windows)]
    {
        let bytes = trimmed.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/')
        {
            return false;
        }
        if trimmed.starts_with(r"\\") {
            return false;
        }
    }
    true
}

/// Rewrites relative hunk paths onto the effective base virtual path so the
/// patch engine resolves them against the command's working directory.
fn rewrite_relative_paths(patch: &str, base_virtual: &str) -> String {
    const MARKERS: &[&str] = &[
        "*** Add File: ",
        "*** Delete File: ",
        "*** Update File: ",
        "*** Move to: ",
    ];
    let base = base_virtual.trim_end_matches('/');
    let mut out = Vec::new();
    for line in patch.split('\n') {
        let trimmed = line.trim();
        if let Some(marker) = MARKERS.iter().find(|marker| trimmed.starts_with(**marker)) {
            let path = &trimmed[marker.len()..];
            if is_relative_path(path) {
                out.push(format!(
                    "{marker}{base}/{}",
                    path.trim_start_matches(['/', '\\'])
                ));
                continue;
            }
        }
        out.push(line.to_owned());
    }
    out.join("\n")
}

fn resolve_cd_workdir(
    roots: &ApprovedRoots,
    base: &ResolvedWorkdir,
    cd: &str,
) -> Result<ResolvedWorkdir, String> {
    let cd = cd.trim();
    if cd.is_empty() {
        return Err("apply_patch workdir must be an existing folder".to_owned());
    }
    let path = Path::new(cd);
    let resolved = if path.is_absolute() || cd.starts_with('/') {
        resolve_workdir(roots, Some(cd))
    } else {
        let joined = base.physical.join(cd);
        resolve_workdir(roots, Some(&joined.to_string_lossy()))
    };
    resolved.map_err(|error| {
        if error == "workdir is not a directory" {
            "apply_patch workdir must be an existing folder".to_owned()
        } else {
            error
        }
    })
}

/// Runs the intercepted patch when the command is an explicit `apply_patch`
/// shell invocation. Returns `None` when the command is not intercepted.
pub fn intercept_exec_patch(
    roots: &Arc<ApprovedRoots>,
    workdir: &ResolvedWorkdir,
    argv: &[String],
    max_output_tokens: Option<u64>,
) -> Option<Result<ExecResponse, String>> {
    intercept_exec_patch_authorized(roots, workdir, argv, max_output_tokens, &|| true)
}

pub(crate) fn intercept_exec_patch_authorized(
    roots: &Arc<ApprovedRoots>,
    workdir: &ResolvedWorkdir,
    argv: &[String],
    max_output_tokens: Option<u64>,
    authority: &dyn Fn() -> bool,
) -> Option<Result<ExecResponse, String>> {
    let (patch, cd) = match maybe_parse_apply_patch_for_exec(argv, &workdir.physical) {
        InterceptParse::NotApplyPatch => return None,
        InterceptParse::CorrectnessError(message) => {
            return Some(Err(format!("apply_patch verification failed: {message}")));
        }
        InterceptParse::Body { patch, workdir } => (patch, workdir),
    };
    let base = match cd {
        None => workdir.clone(),
        Some(cd) => match resolve_cd_workdir(roots, workdir, &cd) {
            Ok(resolved) => resolved,
            Err(error) => return Some(Err(error)),
        },
    };
    let rewritten = rewrite_relative_paths(&patch, &base.display);
    let engine = FileEngine::new(Arc::clone(roots));
    let capabilities = Capabilities {
        create: true,
        edit: true,
        move_file: true,
        delete_file: true,
    };
    let result = apply_patch_authorized(&engine, &rewritten, capabilities, authority);
    if result.is_error {
        return Some(Err(result.text));
    }
    let max_tokens = max_output_tokens
        .map(|value| value.min(usize::MAX as u64) as usize)
        .unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS)
        .min(MAX_OUTPUT_TOKENS_CEILING);
    let content = truncated_output(&result.text, 0, max_tokens);
    let text = format!("Wall time: 0.0000 seconds\nOutput:\n{content}");
    let structured = json!({
        "wall_time_seconds": 0.0,
        "output": content,
    });
    Some(Ok(ExecResponse { text, structured }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pwsh(script: &str) -> Vec<String> {
        vec![
            "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe".to_owned(),
            "-NoProfile".to_owned(),
            "-Command".to_owned(),
            script.to_owned(),
        ]
    }

    fn bash(script: &str) -> Vec<String> {
        vec!["/bin/bash".to_owned(), "-lc".to_owned(), script.to_owned()]
    }

    const PATCH: &str = "*** Begin Patch\n*** Add File: hello.txt\n+hi\n*** End Patch";

    #[test]
    fn explicit_heredoc_invocation_is_recognized_for_each_shell() {
        let script = format!("apply_patch <<'EOF'\n{PATCH}\nEOF");
        let parsed = maybe_parse_apply_patch_for_exec(&pwsh(&script), Path::new("C:\\project"));
        assert_eq!(
            parsed,
            InterceptParse::Body {
                patch: PATCH.to_owned(),
                workdir: None
            }
        );
        let parsed = maybe_parse_apply_patch_for_exec(&bash(&script), Path::new("/project"));
        assert_eq!(
            parsed,
            InterceptParse::Body {
                patch: PATCH.to_owned(),
                workdir: None
            }
        );
        let cmd = vec!["cmd.exe".to_owned(), "/c".to_owned(), script.clone()];
        assert!(matches!(
            maybe_parse_apply_patch_for_exec(&cmd, Path::new("C:\\project")),
            InterceptParse::Body { .. }
        ));
    }

    #[test]
    fn cd_prefix_sets_the_patch_workdir() {
        let script = format!("cd sub && apply_patch <<'EOF'\n{PATCH}\nEOF");
        assert_eq!(
            maybe_parse_apply_patch_for_exec(&bash(&script), Path::new("/project")),
            InterceptParse::Body {
                patch: PATCH.to_owned(),
                workdir: Some("sub".to_owned())
            }
        );
        let quoted = format!("cd 'my dir' && apply_patch <<EOF\n{PATCH}\nEOF");
        assert_eq!(
            maybe_parse_apply_patch_for_exec(&bash(&quoted), Path::new("/project")),
            InterceptParse::Body {
                patch: PATCH.to_owned(),
                workdir: Some("my dir".to_owned())
            }
        );
    }

    #[test]
    fn ordinary_commands_and_implicit_patches_are_classified() {
        assert_eq!(
            maybe_parse_apply_patch_for_exec(&bash("echo hi"), Path::new("/project")),
            InterceptParse::NotApplyPatch
        );
        let implicit = bash(PATCH);
        assert_eq!(
            maybe_parse_apply_patch_for_exec(&implicit, Path::new("/project")),
            InterceptParse::CorrectnessError(IMPLICIT_INVOCATION.to_owned())
        );
        let broken = bash("apply_patch <<'EOF'\nnot a patch\nEOF");
        match maybe_parse_apply_patch_for_exec(&broken, Path::new("/project")) {
            InterceptParse::CorrectnessError(message) => {
                assert!(message.contains("invalid patch"), "{message}");
            }
            other => panic!("expected correctness error, got {other:?}"),
        }
        let with_args = bash("apply_patch foo <<'EOF'\n*** Begin Patch\n*** End Patch\nEOF");
        assert_eq!(
            maybe_parse_apply_patch_for_exec(&with_args, Path::new("/project")),
            InterceptParse::NotApplyPatch
        );
    }

    #[test]
    fn relative_paths_are_rebased_onto_the_workdir() {
        let patch = "*** Begin Patch\n*** Add File: hello.txt\n+hi\n*** Update File: src/a.rs\n*** Move to: src/b.rs\n@@\n-a\n+b\n*** Delete File: old.txt\n*** End Patch";
        let rewritten = rewrite_relative_paths(patch, "/project/sub");
        assert!(
            rewritten.contains("*** Add File: /project/sub/hello.txt"),
            "{rewritten}"
        );
        assert!(
            rewritten.contains("*** Update File: /project/sub/src/a.rs"),
            "{rewritten}"
        );
        assert!(
            rewritten.contains("*** Move to: /project/sub/src/b.rs"),
            "{rewritten}"
        );
        assert!(
            rewritten.contains("*** Delete File: /project/sub/old.txt"),
            "{rewritten}"
        );
        let absolute = rewrite_relative_paths(patch, "/project");
        assert!(absolute.contains("*** Add File: /project/hello.txt"));
        let untouched = rewrite_relative_paths(
            "*** Begin Patch\n*** Update File: /other/a.rs\n@@\n-a\n+b\n*** End Patch",
            "/project",
        );
        assert!(
            untouched.contains("*** Update File: /other/a.rs"),
            "{untouched}"
        );
    }
}
