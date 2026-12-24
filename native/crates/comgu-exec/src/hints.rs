//! Reading a model-issued shell command well enough to stop punishing it for Windows.
//!
//! Ports v4 `src/main/exec-hints.ts`: PowerShell quoting repair, benign
//! non-zero exit classification, PowerShell glob/brace normalization, bundled
//! ripgrep binding, recovery hints and advisory notes.

use crate::shell::ShellType;
use std::cell::Cell;

const NO_MATCH_MEANS_EXIT_1: &[&str] = &["rg", "ripgrep", "grep", "egrep", "fgrep", "findstr"];
const RIPGREP_NAMES: &[&str] = &["rg", "ripgrep"];

const RG_VALUE_FLAGS: &[&str] = &[
    "--after-context",
    "--before-context",
    "--color",
    "--colors",
    "--context",
    "--context-separator",
    "--dfa-size-limit",
    "--encoding",
    "--engine",
    "--field-context-separator",
    "--field-match-separator",
    "--file",
    "--generate",
    "--glob",
    "--hostname-bin",
    "--hyperlink-format",
    "--iglob",
    "--ignore-file",
    "--max-columns",
    "--max-count",
    "--max-depth",
    "--max-filesize",
    "--path-separator",
    "--pre",
    "--pre-glob",
    "--regex-size-limit",
    "--regexp",
    "--replace",
    "--sort",
    "--sortr",
    "--threads",
    "--type",
    "--type-add",
    "--type-clear",
    "--type-not",
    "-A",
    "-B",
    "-C",
    "-E",
    "-M",
    "-T",
    "-d",
    "-e",
    "-f",
    "-g",
    "-j",
    "-m",
    "-r",
    "-t",
];

const RG_BOOLEAN_FLAGS: &[&str] = &[
    "--auto-hybrid-regex",
    "--binary",
    "--block-buffered",
    "--byte-offset",
    "--case-sensitive",
    "--column",
    "--count",
    "--count-matches",
    "--crlf",
    "--debug",
    "--files",
    "--files-with-matches",
    "--files-without-match",
    "--fixed-strings",
    "--follow",
    "--glob-case-insensitive",
    "--heading",
    "--help",
    "--hidden",
    "--ignore-case",
    "--ignore-file-case-insensitive",
    "--include-zero",
    "--invert-match",
    "--json",
    "--line-buffered",
    "--line-number",
    "--line-regexp",
    "--max-columns-preview",
    "--mmap",
    "--multiline",
    "--multiline-dotall",
    "--no-config",
    "--no-filename",
    "--no-ignore",
    "--no-ignore-dot",
    "--no-ignore-exclude",
    "--no-ignore-files",
    "--no-ignore-global",
    "--no-ignore-messages",
    "--no-ignore-parent",
    "--no-ignore-vcs",
    "--no-line-number",
    "--no-messages",
    "--no-pcre2-unicode",
    "--no-require-git",
    "--no-unicode",
    "--null",
    "--null-data",
    "--one-file-system",
    "--only-matching",
    "--passthru",
    "--pcre2",
    "--pcre2-version",
    "--pretty",
    "--quiet",
    "--search-zip",
    "--smart-case",
    "--sort-files",
    "--stats",
    "--stop-on-nonmatch",
    "--text",
    "--trace",
    "--trim",
    "--type-list",
    "--unrestricted",
    "--version",
    "--vimgrep",
    "--with-filename",
    "--word-regexp",
    "-.",
    "-0",
    "-F",
    "-H",
    "-I",
    "-L",
    "-N",
    "-P",
    "-S",
    "-U",
    "-V",
    "-a",
    "-b",
    "-c",
    "-h",
    "-i",
    "-l",
    "-n",
    "-o",
    "-p",
    "-q",
    "-s",
    "-u",
    "-v",
    "-w",
    "-x",
    "-z",
];

const RG_PATTERN_FLAGS: &[&str] = &["-e", "--regexp", "-f", "--file"];
const RG_NO_PATTERN_FLAGS: &[&str] = &["--files", "--type-list"];

const CMDLET_ALIASES: &[&str] = &[
    "select", "where", "foreach", "sort", "measure", "group", "tee", "ft", "fl", "fw", "gc", "gci",
    "gi", "ls", "dir", "cat", "echo", "write", "sls", "ogv", "%", "?",
];

const KNOWN_CMDLETS: &[&str] = &[
    "add-content",
    "add-member",
    "clear-content",
    "compare-object",
    "convertfrom-csv",
    "convertfrom-json",
    "convertfrom-stringdata",
    "convertto-csv",
    "convertto-html",
    "convertto-json",
    "copy-item",
    "export-clixml",
    "export-csv",
    "format-custom",
    "format-list",
    "format-table",
    "format-wide",
    "get-childitem",
    "get-command",
    "get-content",
    "get-date",
    "get-filehash",
    "get-item",
    "get-itemproperty",
    "get-location",
    "get-member",
    "get-process",
    "get-random",
    "get-unique",
    "group-object",
    "import-csv",
    "join-path",
    "measure-object",
    "move-item",
    "new-item",
    "new-object",
    "out-file",
    "out-gridview",
    "out-host",
    "out-null",
    "out-string",
    "remove-item",
    "rename-item",
    "resolve-path",
    "select-object",
    "select-string",
    "select-xml",
    "set-content",
    "set-location",
    "sort-object",
    "split-path",
    "tee-object",
    "test-path",
    "where-object",
    "write-error",
    "write-host",
    "write-output",
    "write-warning",
    "foreach-object",
];

const GIT_SUBCOMMANDS_THAT_ONLY_REPORT: &[&str] = &["diff", "log", "show", "status", "blame"];

#[derive(Clone, Debug, Eq, PartialEq)]
struct Token {
    raw: String,
    value: String,
    quoted: bool,
}

fn tokenize(segment: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut raw = String::new();
    let mut value = String::new();
    let mut quoted = false;
    let mut quote: Option<char> = None;
    let flush =
        |tokens: &mut Vec<Token>, raw: &mut String, value: &mut String, quoted: &mut bool| {
            if raw.is_empty() {
                return;
            }
            tokens.push(Token {
                raw: std::mem::take(raw),
                value: std::mem::take(value),
                quoted: *quoted,
            });
            *quoted = false;
        };
    for ch in segment.chars() {
        if let Some(active) = quote {
            raw.push(ch);
            if ch == active {
                quote = None;
            } else {
                value.push(ch);
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            quoted = true;
            raw.push(ch);
            continue;
        }
        if ch.is_whitespace() {
            flush(&mut tokens, &mut raw, &mut value, &mut quoted);
            continue;
        }
        raw.push(ch);
        value.push(ch);
    }
    flush(&mut tokens, &mut raw, &mut value, &mut quoted);
    tokens
}

fn has_unsupported_shell_lexemes(command: &str) -> bool {
    if command.contains('`') || command.contains("@\"") || command.contains("@'") {
        return true;
    }
    let mut quote: Option<char> = None;
    for ch in command.chars() {
        if let Some(active) = quote {
            if ch == active {
                quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            continue;
        }
        if ch == '#' {
            return true;
        }
    }
    false
}

fn split_top_level(command: &str, seps: &[&str]) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut depth = 0usize;
    let mut index = 0usize;
    while index < command.len() {
        let ch = command[index..].chars().next().expect("char boundary");
        let ch_len = ch.len_utf8();
        if let Some(active) = quote {
            current.push(ch);
            if ch == active {
                quote = None;
            }
            index += ch_len;
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            current.push(ch);
            index += ch_len;
            continue;
        }
        if ch == '(' || ch == '{' {
            depth += 1;
        } else if ch == ')' || ch == '}' {
            depth = depth.saturating_sub(1);
        }
        if depth == 0
            && let Some(sep) = seps.iter().find(|sep| command[index..].starts_with(**sep))
        {
            parts.push(std::mem::take(&mut current));
            index += sep.len();
            continue;
        }
        current.push(ch);
        index += ch_len;
    }
    parts.push(current);
    parts
        .into_iter()
        .filter(|part| !part.trim().is_empty())
        .collect()
}

fn rebuild(text: &str, seps: &[&str], map: &mut dyn FnMut(&str) -> String) -> String {
    let mut pieces: Vec<String> = Vec::new();
    let mut separators: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut depth = 0usize;
    let mut index = 0usize;
    while index < text.len() {
        let ch = text[index..].chars().next().expect("char boundary");
        let ch_len = ch.len_utf8();
        if let Some(active) = quote {
            current.push(ch);
            if ch == active {
                quote = None;
            }
            index += ch_len;
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            current.push(ch);
            index += ch_len;
            continue;
        }
        if ch == '(' || ch == '{' {
            depth += 1;
        } else if ch == ')' || ch == '}' {
            depth = depth.saturating_sub(1);
        }
        if depth == 0
            && let Some(sep) = seps.iter().find(|sep| text[index..].starts_with(**sep))
        {
            pieces.push(std::mem::take(&mut current));
            separators.push((*sep).to_owned());
            index += sep.len();
            continue;
        }
        current.push(ch);
        index += ch_len;
    }
    pieces.push(current);
    let mut out = String::new();
    for (position, piece) in pieces.iter().enumerate() {
        if position > 0 {
            out.push_str(&separators[position - 1]);
        }
        out.push_str(&map(piece));
    }
    out
}

fn program_name(token: Option<&Token>) -> String {
    let Some(token) = token else {
        return String::new();
    };
    let tail = token
        .value
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    tail.strip_suffix(".exe").unwrap_or(&tail).to_owned()
}

fn looks_like_cmdlet(token: Option<&Token>) -> bool {
    let Some(token) = token else {
        return false;
    };
    if token.value.contains('/') || token.value.contains('\\') {
        return false;
    }
    let lower = token.value.to_ascii_lowercase();
    if [".exe", ".cmd", ".bat", ".com", ".ps1"]
        .iter()
        .any(|extension| lower.ends_with(extension))
    {
        return false;
    }
    CMDLET_ALIASES.contains(&lower.as_str()) || KNOWN_CMDLETS.contains(&lower.as_str())
}

fn stage_is_passive(segment: &str) -> bool {
    let lower = segment.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "sort-object" | "sort" | "measure-object" | "measure" | "out-null"
    ) {
        return true;
    }
    let parts: Vec<&str> = lower.split_whitespace().collect();
    parts.len() == 3
        && matches!(parts[0], "select-object" | "select")
        && matches!(parts[1], "-first" | "-last")
        && !parts[2].is_empty()
        && parts[2].bytes().all(|byte| byte.is_ascii_digit())
}

fn is_truncating_stage(segment: &str) -> bool {
    let lower = segment.trim().to_ascii_lowercase();
    let parts: Vec<&str> = lower.split_whitespace().collect();
    parts.len() == 3
        && matches!(parts[0], "select-object" | "select")
        && parts[1] == "-first"
        && !parts[2].is_empty()
        && parts[2].bytes().all(|byte| byte.is_ascii_digit())
}

fn stage_program_token(segment: &str) -> Option<Token> {
    let tokens = tokenize(segment);
    let first = tokens.first()?;
    if first.value != "&" {
        return Some(first.clone());
    }
    let target = tokens.get(1)?;
    if !target.value.contains('/') && !target.value.contains('\\') {
        return None;
    }
    Some(target.clone())
}

fn status_determining_token(command: &str) -> Option<Token> {
    if has_unsupported_shell_lexemes(command) {
        return None;
    }
    if split_top_level(command, &["&&", "||"]).len() > 1 {
        return None;
    }
    let statements = split_top_level(command, &[";", "\n"]);
    let last = statements.last()?;
    let segments = split_top_level(last, &["|"]);
    for index in (1..segments.len()).rev() {
        let segment = segments[index].trim();
        if stage_is_passive(segment) {
            continue;
        }
        let first = stage_program_token(segment);
        return if looks_like_cmdlet(first.as_ref()) {
            None
        } else {
            first
        };
    }
    let generator = segments.first()?;
    stage_program_token(generator)
}

pub fn status_determining_program(command: &str) -> String {
    program_name(status_determining_token(command).as_ref())
}

fn pipeline_stop_candidate(command: &str) -> Option<Token> {
    if has_unsupported_shell_lexemes(command) {
        return None;
    }
    if split_top_level(command, &["&&", "||"]).len() > 1 {
        return None;
    }
    let statements = split_top_level(command, &[";", "\n"]);
    let last = statements.last()?;
    let segments = split_top_level(last, &["|"]);
    if segments.len() < 2 {
        return None;
    }
    let mut truncates = false;
    for segment in &segments[1..] {
        let segment = segment.trim();
        if !stage_is_passive(segment) {
            return None;
        }
        if is_truncating_stage(segment) {
            truncates = true;
        }
    }
    if !truncates {
        return None;
    }
    stage_program_token(segments.first()?)
}

fn git_flag_makes_exit_mean_something(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    matches!(lower.as_str(), "--exit-code" | "--quiet" | "--check")
}

fn cut_pipeline_generator_only_reports(command: &str) -> bool {
    let Some(token) = pipeline_stop_candidate(command) else {
        return false;
    };
    if program_name(Some(&token)) != "git" {
        return false;
    }
    let statements = split_top_level(command, &[";", "\n"]);
    let Some(last) = statements.last() else {
        return false;
    };
    let segments = split_top_level(last, &["|"]);
    let Some(generator) = segments.first() else {
        return false;
    };
    let tokens = tokenize(generator);
    let Some(subcommand) = tokens.get(1) else {
        return false;
    };
    if !GIT_SUBCOMMANDS_THAT_ONLY_REPORT.contains(&subcommand.value.to_ascii_lowercase().as_str()) {
        return false;
    }
    !tokens
        .iter()
        .any(|argument| git_flag_makes_exit_mean_something(&argument.value))
}

fn line_starts_with_any(output: &str, prefixes: &[&str]) -> bool {
    output.lines().any(|line| {
        let trimmed = line.trim_start().to_ascii_lowercase();
        prefixes.iter().any(|prefix| trimmed.starts_with(prefix))
    })
}

fn shell_refused(output: &str) -> bool {
    let lower = output.to_ascii_lowercase();
    let at_line = output.lines().any(|line| {
        let trimmed = line.trim_start().to_ascii_lowercase();
        let Some(rest) = trimmed.strip_prefix("at line:") else {
            return false;
        };
        let Some((line_number, rest)) = rest.split_once(" char:") else {
            return false;
        };
        let digits =
            |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
        let line_number = line_number.trim_end();
        let char_number = rest.split_whitespace().next().unwrap_or("");
        digits(line_number) && digits(char_number)
    });
    if at_line {
        return true;
    }
    if lower.contains("the token '") && lower.contains("' is not a valid statement separator") {
        return true;
    }
    if lower.contains("parsererror")
        || lower.contains("commandnotfoundexception")
        || lower.contains("parameterbindingexception")
    {
        return true;
    }
    if lower.contains("is not recognized as the name of a cmdlet")
        || lower.contains("is not recognized as a cmdlet")
        || lower.contains("is not recognized as a command")
        || lower.contains("is not recognized as an internal or external command")
    {
        return true;
    }
    if lower.contains("the string is missing the terminator")
        || lower.contains("the string starting:")
    {
        return true;
    }
    if lower.contains("missing argument")
        || lower.contains("missing expression")
        || lower.contains("missing closing")
        || lower.contains("missing )")
    {
        return true;
    }
    false
}

/// Whether a non-zero exit is a reported result rather than a failure.
pub fn non_zero_exit_is_benign(command: &str, exit_code: Option<i32>, output_text: &str) -> bool {
    if exit_code != Some(1) {
        return false;
    }
    if shell_refused(output_text) {
        return false;
    }
    if cut_pipeline_generator_only_reports(command)
        && !output_text.trim().is_empty()
        && !line_starts_with_any(output_text, &["fatal:", "error:"])
    {
        return true;
    }
    let token = status_determining_token(command);
    let program = program_name(token.as_ref());
    if !NO_MATCH_MEANS_EXIT_1.contains(&program.as_str()) {
        return false;
    }
    let path_qualified = token
        .as_ref()
        .is_some_and(|token| token.value.contains('/') || token.value.contains('\\'));
    if !path_qualified {
        return false;
    }
    !line_starts_with_any(
        output_text,
        &["rg:", "ripgrep:", "grep:", "egrep:", "fgrep:", "findstr:"],
    )
}

/// What to say about a non-zero exit that was a reported result rather than a failure.
pub fn benign_exit_note(command: &str, shell_type: ShellType) -> String {
    if shell_type == ShellType::PowerShell && cut_pipeline_generator_only_reports(command) {
        let program = program_name(pipeline_stop_candidate(command).as_ref());
        return format!(
            "Exit code 1 here is `Select-Object -First` stopping the pipeline, not a failure: it \
closes the pipe while `{program}` is still writing, and `{program}` has no other way to exit \
non-zero once it has printed. The output above is the first N objects and is complete for that \
window, so the command does not need to be run again. Add `-Wait` to the same stage to keep the \
exit code meaningful, at the cost of letting the command run to the end."
        );
    }
    let program = status_determining_program(command);
    if shell_type != ShellType::PowerShell {
        return format!(
            "Exit code 1 from `{program}` is a result, not a failure: this search program uses it \
when it finds no matches. Nothing went wrong, and the command does not need to be run again."
        );
    }
    format!(
        "Exit code 1 from `{program}` is a result, not a failure: it is what a search reports when \
it finds no matches, and also what it reports when a later stage such as `Select-Object -First` \
stops the pipeline early. Nothing went wrong, and the command does not need to be run again."
    )
}

/// Binds a bare PowerShell/POSIX `rg`/`ripgrep` invocation to the binary the app ships.
pub fn bind_bundled_ripgrep(
    command: &str,
    shell_type: ShellType,
    executable: Option<&str>,
) -> String {
    let Some(executable) = executable else {
        return command.to_owned();
    };
    if shell_type == ShellType::Cmd || has_unsupported_shell_lexemes(command) {
        return command.to_owned();
    }
    let changed = Cell::new(false);
    let bound = rebuild(command, &[";", "&&", "||", "\n"], &mut |statement| {
        rebuild(statement, &["|"], &mut |segment| {
            let trimmed_start = segment.trim_start();
            let lead_len = segment.len() - trimmed_start.len();
            let trimmed = trimmed_start.trim_end();
            let trail_len = trimmed_start.len() - trimmed.len();
            let lead = &segment[..lead_len];
            let body = trimmed;
            let trail = &segment[segment.len() - trail_len..];
            let tokens = tokenize(body);
            let Some(first) = tokens.first() else {
                return segment.to_owned();
            };
            if first.raw != first.value {
                return segment.to_owned();
            }
            let lower = first.value.to_ascii_lowercase();
            if !matches!(lower.as_str(), "rg" | "rg.exe" | "ripgrep" | "ripgrep.exe") {
                return segment.to_owned();
            }
            if first.value.contains('/') || first.value.contains('\\') {
                return segment.to_owned();
            }
            let Some(at) = body.find(&first.raw) else {
                return segment.to_owned();
            };
            changed.set(true);
            let replacement = if shell_type == ShellType::PowerShell {
                format!("& {}", quote_argument(executable))
            } else {
                quote_posix_argument(executable)
            };
            format!(
                "{lead}{}{replacement}{}{trail}",
                &body[..at],
                &body[at + first.raw.len()..]
            )
        })
    });
    if changed.get() {
        bound
    } else {
        command.to_owned()
    }
}

fn quote_posix_argument(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn quote_argument(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct QuotedRegion {
    open: usize,
    close: usize,
    body: String,
}

fn powershell_quoting_terminates(command: &str) -> bool {
    let chars: Vec<char> = command.chars().collect();
    let mut quote: Option<char> = None;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        match quote {
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                }
            }
            Some(active) => {
                if active == '"' && ch == '`' {
                    index += 2;
                    continue;
                }
                if ch == active {
                    if chars.get(index + 1) == Some(&active) {
                        index += 2;
                        continue;
                    }
                    quote = None;
                }
            }
        }
        index += 1;
    }
    quote.is_none()
}

fn bash_double_quoted_regions(command: &str) -> Option<Vec<QuotedRegion>> {
    let chars: Vec<(usize, char)> = command.char_indices().collect();
    let mut regions = Vec::new();
    let mut quote: Option<char> = None;
    let mut open = 0usize;
    let mut index = 0usize;
    while index < chars.len() {
        let (offset, ch) = chars[index];
        if quote.is_none() {
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == '"' {
                quote = Some('"');
                open = offset;
            } else if ch == '\'' {
                quote = Some('\'');
            }
            index += 1;
            continue;
        }
        if quote == Some('"') {
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == '"' {
                regions.push(QuotedRegion {
                    open,
                    close: offset,
                    body: command[open + 1..offset].to_owned(),
                });
                quote = None;
            }
            index += 1;
            continue;
        }
        if ch == '\'' {
            quote = None;
        }
        index += 1;
    }
    if quote.is_none() { Some(regions) } else { None }
}

fn bash_segment_prefix(command: &str, end: usize) -> Option<String> {
    let chars: Vec<(usize, char)> = command
        .char_indices()
        .take_while(|(offset, _)| *offset < end)
        .collect();
    let mut quote: Option<char> = None;
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut index = 0usize;
    while index < chars.len() {
        let (offset, ch) = chars[index];
        if quote == Some('"') {
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == '"' {
                quote = None;
            }
            index += 1;
            continue;
        }
        if quote == Some('\'') {
            if ch == '\'' {
                quote = None;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            index += 2;
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            index += 1;
            continue;
        }
        if ch == '(' || ch == '{' {
            depth += 1;
            index += 1;
            continue;
        }
        if ch == ')' || ch == '}' {
            depth = depth.saturating_sub(1);
            index += 1;
            continue;
        }
        if depth != 0 {
            index += 1;
            continue;
        }
        if ch == ';' || ch == '|' || ch == '\n' || ch == '\r' {
            let next = chars.get(index + 1).copied();
            start = offset + ch.len_utf8();
            if (ch == '|' && next.is_some_and(|(_, next_ch)| next_ch == '|'))
                || (ch == '\r' && next.is_some_and(|(_, next_ch)| next_ch == '\n'))
            {
                if let Some((next_offset, next_ch)) = next {
                    start = next_offset + next_ch.len_utf8();
                    index += 1;
                }
            }
            index += 1;
            continue;
        }
        if ch == '&'
            && chars
                .get(index + 1)
                .is_some_and(|(_, next_ch)| *next_ch == '&')
        {
            if let Some((next_offset, next_ch)) = chars.get(index + 1) {
                start = next_offset + next_ch.len_utf8();
                index += 1;
            }
        }
        index += 1;
    }
    if quote.is_none() && depth == 0 {
        Some(command[start..end].to_owned())
    } else {
        None
    }
}

fn next_ripgrep_argument_is_pattern(tokens: &[Token]) -> bool {
    if !RIPGREP_NAMES.contains(&program_name(tokens.first()).as_str()) {
        return false;
    }
    let mut seen_pattern = false;
    let mut options_ended = false;
    let mut pending_value: Option<&'static str> = None;
    for token in &tokens[1..] {
        if let Some(pending) = pending_value.take() {
            if pending == "pattern" {
                seen_pattern = true;
            }
            continue;
        }
        if !options_ended && token.value == "--" {
            options_ended = true;
            continue;
        }
        if !options_ended && token.value.starts_with('-') {
            let flag = token.value.split('=').next().unwrap_or("");
            if !RG_VALUE_FLAGS.contains(&flag) && !RG_BOOLEAN_FLAGS.contains(&flag) {
                return false;
            }
            if RG_NO_PATTERN_FLAGS.contains(&flag) {
                seen_pattern = true;
            }
            if RG_VALUE_FLAGS.contains(&flag) {
                if token.value.contains('=') {
                    if RG_PATTERN_FLAGS.contains(&flag) {
                        seen_pattern = true;
                    }
                } else {
                    pending_value = Some(if RG_PATTERN_FLAGS.contains(&flag) {
                        "pattern"
                    } else {
                        "other"
                    });
                }
            }
            continue;
        }
        if !seen_pattern {
            seen_pattern = true;
        }
    }
    match pending_value {
        Some(pending) => pending == "pattern",
        None => !seen_pattern,
    }
}

fn is_ripgrep_pattern_region(command: &str, region: &QuotedRegion) -> bool {
    let before = command[..region.open].chars().next_back();
    let after = command[region.close + 1..].chars().next();
    if before.is_some_and(|ch| !ch.is_whitespace()) {
        return false;
    }
    if after.is_some_and(|ch| {
        !(ch.is_whitespace() || matches!(ch, ';' | '|' | '&' | '\r' | '\n' | ')'))
    }) {
        return false;
    }
    let Some(prefix) = bash_segment_prefix(command, region.open) else {
        return false;
    };
    next_ripgrep_argument_is_pattern(&tokenize(&prefix))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NormalizedCommand {
    pub cmd: String,
    pub notes: Vec<String>,
}

fn unchanged(cmd: &str) -> NormalizedCommand {
    NormalizedCommand {
        cmd: cmd.to_owned(),
        notes: Vec::new(),
    }
}

/// Re-quotes a bash-style escaped-quote argument into the one form that survives PowerShell.
pub fn repair_powershell_quoting(cmd: &str, shell_type: ShellType) -> NormalizedCommand {
    if shell_type != ShellType::PowerShell {
        return unchanged(cmd);
    }
    if !cmd.contains("\\\"") {
        return unchanged(cmd);
    }
    let power_shell_balanced = powershell_quoting_terminates(cmd);
    if power_shell_balanced && has_unsupported_shell_lexemes(cmd) {
        return unchanged(cmd);
    }
    let Some(regions) = bash_double_quoted_regions(cmd) else {
        return unchanged(cmd);
    };
    let mut out = String::new();
    let mut cursor = 0usize;
    let mut repaired = 0usize;
    for region in &regions {
        if !region.body.contains("\\\"") {
            continue;
        }
        if power_shell_balanced && !is_ripgrep_pattern_region(cmd, region) {
            continue;
        }
        if region.body.contains('$') || region.body.contains('`') || region.body.contains("\\\\") {
            continue;
        }
        out.push_str(&cmd[cursor..region.open]);
        out.push('\'');
        out.push_str(&region.body.replace('\'', "''"));
        out.push('\'');
        cursor = region.close + 1;
        repaired += 1;
    }
    if repaired == 0 {
        return unchanged(cmd);
    }
    out.push_str(&cmd[cursor..]);
    if !powershell_quoting_terminates(&out) {
        return unchanged(cmd);
    }
    NormalizedCommand {
        cmd: out,
        notes: vec![
            "A backslash does not escape a quote in PowerShell, only a backtick does, so the \
double-quoted argument ended at that backslash and would have been split, parsed as PowerShell \
code, or sent to the native program with a corrupted value. The argument was re-quoted with \
single quotes, which is the spelling that works here. The backslash before the quote is correct \
and has been kept: a literal quote only survives the trip to a native program if it arrives \
backslash-escaped, and the two escapes PowerShell accepts inside double quotes deliver it \
stripped and swallow the argument after it. Write patterns containing quotes in single quotes."
                .to_owned(),
        ],
    }
}

fn is_expandable_glob(token: &Token) -> bool {
    if token.quoted {
        return false;
    }
    if !token.value.contains('*') && !token.value.contains('?') {
        return false;
    }
    if token.value.starts_with('-') {
        return false;
    }
    if token.value.contains('[') || token.value.contains(']') {
        return false;
    }
    !token.value.contains('$')
}

struct GlobLocation {
    directory: String,
    prefix: String,
    leaf: String,
}

fn glob_location(pattern: &str) -> Option<GlobLocation> {
    let slash = pattern.rfind(['/', '\\']);
    let Some(slash) = slash else {
        return Some(GlobLocation {
            directory: ".".to_owned(),
            prefix: String::new(),
            leaf: pattern.to_owned(),
        });
    };
    let prefix = pattern[..slash + 1].to_owned();
    let raw_directory = &pattern[..slash];
    let leaf = pattern[slash + 1..].to_owned();
    let bytes = pattern.as_bytes();
    if (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        || pattern.starts_with('/')
        || pattern.starts_with('\\')
    {
        return None;
    }
    if leaf.is_empty() || leaf.contains('/') || leaf.contains('\\') {
        return None;
    }
    let segments: Vec<&str> = raw_directory.split(['/', '\\']).collect();
    if segments.is_empty()
        || segments.iter().any(|segment| {
            segment.is_empty()
                || *segment == ".."
                || segment.chars().any(|ch| {
                    matches!(
                        ch,
                        '*' | '?' | '[' | ']' | '{' | '}' | '$' | ':' | '\'' | '"' | '`'
                    )
                })
        })
    {
        return None;
    }
    let directory = segments
        .into_iter()
        .filter(|segment| *segment != ".")
        .collect::<Vec<_>>()
        .join("/");
    Some(GlobLocation {
        directory: if directory.is_empty() {
            ".".to_owned()
        } else {
            directory
        },
        prefix,
        leaf,
    })
}

fn glob_match(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.to_lowercase().chars().collect();
    let name: Vec<char> = name.to_lowercase().chars().collect();
    let mut dp = vec![vec![false; name.len() + 1]; pattern.len() + 1];
    dp[0][0] = true;
    for i in 0..pattern.len() {
        if pattern[i] == '*' {
            dp[i + 1][0] = dp[i][0];
        }
        for j in 0..name.len() {
            dp[i + 1][j + 1] = match pattern[i] {
                '*' => dp[i][j + 1] || dp[i + 1][j],
                '?' => dp[i][j] && name[j] != '/' && name[j] != '\\',
                ch => dp[i][j] && ch == name[j],
            };
        }
    }
    dp[pattern.len()][name.len()]
}

fn expand_glob(pattern: &str, list: &dyn Fn(&str) -> Vec<String>) -> Option<(Vec<String>, String)> {
    let location = glob_location(pattern)?;
    let entries = list(&location.directory);
    let hidden = location.leaf.starts_with('.');
    let mut hits: Vec<String> = entries
        .into_iter()
        .filter(|entry| {
            !entry.contains('/')
                && !entry.contains('\\')
                && (hidden || !entry.starts_with('.'))
                && glob_match(&location.leaf, entry)
        })
        .map(|entry| format!("{}{entry}", location.prefix))
        .collect();
    hits.sort();
    if hits.is_empty() || hits.len() > MAX_EXPANDED_NAMES {
        return None;
    }
    Some((hits, location.directory))
}

const MAX_EXPANDED_NAMES: usize = 48;

fn brace_alternatives(token: &Token) -> Option<(String, Vec<String>, String)> {
    if token.quoted || token.value.starts_with('-') {
        return None;
    }
    let value = &token.value;
    let open = value.find('{')?;
    let close = value.rfind('}')?;
    if close <= open {
        return None;
    }
    let prefix = &value[..open];
    let body = &value[open + 1..close];
    let suffix = &value[close + 1..];
    let forbidden = |text: &str| {
        text.chars()
            .any(|ch| matches!(ch, '{' | '}' | '$' | '\'' | '"' | '`' | '|' | ';'))
    };
    if forbidden(prefix) || forbidden(body) || forbidden(suffix) {
        return None;
    }
    if !body.contains(',') {
        return None;
    }
    let parts: Vec<&str> = body.split(',').collect();
    if parts.len() < 2 || parts.len() > MAX_EXPANDED_NAMES {
        return None;
    }
    let names: Vec<String> = parts
        .iter()
        .map(|part| format!("{prefix}{part}{suffix}"))
        .collect();
    if names
        .iter()
        .any(|name| name.contains('*') || name.contains('?') || name.contains('['))
    {
        return None;
    }
    Some((prefix.to_owned(), names, suffix.to_owned()))
}

fn normalize_ripgrep_segment(
    segment: &str,
    list: &dyn Fn(&str) -> Vec<String>,
    allow_glob: bool,
) -> (String, Vec<String>) {
    let tokens = tokenize(segment);
    if !RIPGREP_NAMES.contains(&program_name(tokens.first()).as_str()) {
        return (segment.to_owned(), Vec::new());
    }
    let mut notes = Vec::new();
    let mut out: Vec<String> = vec![tokens[0].raw.clone()];
    let mut seen_pattern = false;
    let mut skip_value = false;
    let mut options_ended = false;
    for token in &tokens[1..] {
        if skip_value {
            skip_value = false;
            out.push(token.raw.clone());
            continue;
        }
        if !options_ended && token.value == "--" {
            options_ended = true;
            out.push(token.raw.clone());
            continue;
        }
        if !options_ended && token.value.starts_with('-') {
            let flag = token.value.split('=').next().unwrap_or("");
            if !RG_VALUE_FLAGS.contains(&flag) && !RG_BOOLEAN_FLAGS.contains(&flag) {
                return (segment.to_owned(), Vec::new());
            }
            if RG_VALUE_FLAGS.contains(&token.value.as_str()) && !token.value.contains('=') {
                skip_value = true;
            }
            if RG_PATTERN_FLAGS.contains(&flag) || RG_NO_PATTERN_FLAGS.contains(&flag) {
                seen_pattern = true;
            }
            out.push(token.raw.clone());
            continue;
        }
        if !seen_pattern {
            seen_pattern = true;
            out.push(token.raw.clone());
            continue;
        }
        if let Some((_, names, _)) = brace_alternatives(token) {
            out.extend(names.iter().map(|name| quote_argument(name)));
            notes.push(format!(
                "PowerShell has no brace expansion, so `{}` reached ripgrep as one literal name. It was expanded here to the {} paths bash would have produced: {}.",
                token.value,
                names.len(),
                names.join(", ")
            ));
            continue;
        }
        if allow_glob
            && is_expandable_glob(token)
            && let Some((hits, directory)) = expand_glob(&token.value, list)
        {
            out.extend(hits.iter().map(|hit| quote_argument(hit)));
            notes.push(format!(
                "PowerShell does not expand globs for native programs, so `{}` was expanded here to {} of the {} matching it: {}. Sub-directories were not searched, exactly as the glob asked; use `-g '{}'` if a recursive match was what you meant.",
                token.value,
                if hits.len() == 1 {
                    "the one entry".to_owned()
                } else {
                    format!("the {} entries", hits.len())
                },
                if directory == "." {
                    "working directory".to_owned()
                } else {
                    format!("relative directory {directory}")
                },
                hits.join(", "),
                token.value
            ));
            continue;
        }
        out.push(token.raw.clone());
    }
    (out.join(" "), notes)
}

/// Lists one validated relative directory's immediate entry names for glob expansion.
pub type DirectoryLister<'a> = &'a dyn Fn(&str) -> Vec<String>;

/// Rewrites what can be rewritten losslessly, and leaves everything else exactly as written.
pub fn normalize_shell_command(
    cmd: &str,
    shell_type: ShellType,
    list: Option<DirectoryLister<'_>>,
) -> NormalizedCommand {
    if shell_type != ShellType::PowerShell {
        return unchanged(cmd);
    }
    if !cmd.contains('*') && !cmd.contains('?') && !cmd.contains('{') {
        return unchanged(cmd);
    }
    if has_unsupported_shell_lexemes(cmd) {
        return unchanged(cmd);
    }
    let empty = |_: &str| Vec::new();
    let entries: DirectoryLister<'_> = list.unwrap_or(&empty);
    let notes = std::cell::RefCell::new(Vec::<String>::new());
    let changed = Cell::new(false);
    let mut statement_index = 0usize;
    let rebuilt = rebuild(cmd, &[";", "&&", "||", "\n"], &mut |statement| {
        let first = statement_index == 0;
        statement_index += 1;
        rebuild(statement, &["|"], &mut |segment| {
            let trimmed = segment.trim();
            let (normalized, segment_notes) = normalize_ripgrep_segment(trimmed, entries, first);
            if segment_notes.is_empty() {
                return segment.to_owned();
            }
            changed.set(true);
            notes.borrow_mut().extend(segment_notes);
            let lead_len = segment.len() - segment.trim_start().len();
            let trail_len = segment.trim_start().len() - trimmed.len();
            format!(
                "{}{normalized}{}",
                &segment[..lead_len],
                &segment[segment.len() - trail_len..]
            )
        })
    });
    if !changed.get() {
        return unchanged(cmd);
    }
    let mut deduped: Vec<String> = Vec::new();
    for note in notes.into_inner() {
        if !deduped.contains(&note) {
            deduped.push(note);
        }
    }
    NormalizedCommand {
        cmd: rebuilt,
        notes: deduped,
    }
}

fn search_error_line(output: &str, predicate: impl Fn(&str) -> bool) -> bool {
    output.lines().any(|line| {
        let trimmed = line.trim_start();
        let lower = trimmed.to_ascii_lowercase();
        let Some(rest) = ["rg:", "ripgrep:", "grep:", "egrep:", "fgrep:", "findstr:"]
            .iter()
            .find_map(|prefix| lower.strip_prefix(prefix))
        else {
            return false;
        };
        predicate(rest)
    })
}

/// What to try next, for failures whose cause is unambiguous in the output.
pub fn exec_recovery_hints(command: &str, output_text: &str, shell_type: ShellType) -> Vec<String> {
    let mut hints = Vec::new();
    let powershell = shell_type == ShellType::PowerShell;
    let cmd = shell_type == ShellType::Cmd;
    let lower = output_text.to_ascii_lowercase();

    if lower.contains("fatal: not a git repository") {
        hints.push(
            "That folder is not a git repository, so no git command that needs one will work there. \
Check with `git rev-parse --show-toplevel`, or set workdir to the folder that actually contains .git. \
The server instructions list which approved roots are repositories."
                .to_owned(),
        );
    }

    if powershell
        && (command.contains('?') || command.contains('*'))
        && (lower.contains("os error 123")
            || output_text.lines().any(|line| {
                let line = line.to_ascii_lowercase();
                line.contains("io error for operation on ")
                    && line
                        .split_once("io error for operation on ")
                        .is_some_and(|(_, rest)| rest.contains('*') || rest.contains('?'))
            }))
    {
        hints.push(
            "PowerShell does not expand `*` or `?` for native programs, so the pattern reached the program literally. \
For ripgrep pass the filename pattern as `-g '<glob>'`; otherwise expand it first, e.g. \
`Get-ChildItem -Path '<glob>' | ForEach-Object FullName`."
                .to_owned(),
        );
    }

    if search_error_line(output_text, |rest| {
        let os_error_2 = rest.find("os error 2").is_some_and(|at| {
            !rest[at + "os error 2".len()..].starts_with(|ch: char| ch.is_ascii_digit())
        });
        os_error_2
            || rest.contains("no such file or directory")
            || rest.contains("cannot find the file specified")
            || rest.contains("cannot find the path specified")
    }) {
        let check_path = if powershell {
            "`Get-ChildItem -LiteralPath '<path>'`"
        } else if cmd {
            "`dir \"<path>\"`"
        } else {
            "`ls -ld -- '<path>'`"
        };
        hints.push(format!(
            "The search exited non-zero because a path it was given does not exist — the error line \
above names it, and the rest of the output is a complete answer for the paths that do. \
Confirm the spelling with {check_path} before re-running, and re-run only the \
missing path rather than the whole search."
        ));
    }

    if powershell
        && command.contains("\\\"")
        && (lower.contains("the string is missing the terminator")
            || lower.contains("the string starting:"))
    {
        hints.push(
            "PowerShell refused that line at a quote and ran none of it, including any earlier \
statement on the same line. A backslash is not an escape character in PowerShell, so \
a backslash-quote inside a double-quoted argument ends the argument there. Put a \
pattern that contains a quote in single quotes and keep the backslash before the \
quote, doubling any apostrophe: a literal quote reaches a native program only when it \
arrives backslash-escaped. Passing each alternative as its own -e argument avoids the \
question entirely."
                .to_owned(),
        );
    }

    let invalid_operator = extract_invalid_operator(&lower);
    if powershell
        && let Some(operator) = invalid_operator
        && command.contains(operator)
    {
        hints.push(
            "Windows PowerShell 5.1 has no `&&` or `||`, so it refused the whole line and ran nothing. \
These are not the same as `;`, which would run the second command even when the first failed: \
write `A; if ($?) { B }` for `A && B`, and `A; if (-not $?) { B }` for `A || B`. \
Chain longer runs by nesting inside the block rather than repeating the guard."
                .to_owned(),
        );
    }

    let bash_quote_failure = command.contains("\\\"")
        && (lower.contains("the string is missing the terminator")
            || lower.contains("the string starting:"));
    let parser_failure = lower.contains("parsererror") || fully_qualified_parser_error(&lower);
    if powershell && parser_failure && invalid_operator.is_none() && !bash_quote_failure {
        let correction = if lower.contains("terminatorexpectedatendofstring")
            || lower.contains("missing the terminator")
        {
            "Balance the quoted argument; for literal regexes and paths, prefer one single-quoted PowerShell argument."
        } else if lower.contains("missingargument") || lower.contains("missing an argument") {
            "Supply the missing value after the named parameter or comma, quoting it as one argument when it contains shell punctuation."
        } else if lower.contains("missingfilespecification")
            || lower.contains("redirectionnotsupported")
            || lower.contains("redirection operator")
        {
            "PowerShell does not support Bash heredocs such as `<<EOF`; use a PowerShell here-string piped to the program, or write the content with Set-Content."
        } else {
            "Use the reported line and character to correct the unexpected or incomplete token; split unrelated checks into `exec_command.cmds`."
        };
        hints.push(format!(
            "PowerShell parsed none of the command, so no statement ran. {correction} Correct the syntax and rerun the command."
        ));
    }

    if lower.contains("java_home is not set") {
        let example = if powershell {
            "`$env:JAVA_HOME='C:\\path\\to\\jdk'; $env:Path=\"$env:JAVA_HOME\\bin;$env:Path\"`"
        } else if cmd {
            "`set \"JAVA_HOME=C:\\path\\to\\jdk\" && set \"PATH=%JAVA_HOME%\\bin;%PATH%\"`"
        } else {
            "`export JAVA_HOME=/path/to/jdk; export PATH=\"$JAVA_HOME/bin:$PATH\"`"
        };
        hints.push(format!(
            "No Java could be found automatically. Point JAVA_HOME at a JDK for this command, e.g. {example}."
        ));
    }

    if lower.contains("cannot find goroot") {
        let executable = if powershell || cmd {
            "bin\\go.exe"
        } else {
            "bin/go"
        };
        let example = if powershell {
            "`$env:GOROOT='C:\\path\\to\\go'; $env:Path=\"$env:GOROOT\\bin;$env:Path\"`"
        } else if cmd {
            "`set \"GOROOT=C:\\path\\to\\go\" && set \"PATH=%GOROOT%\\bin;%PATH%\"`"
        } else {
            "`export GOROOT=/path/to/go; export PATH=\"$GOROOT/bin:$PATH\"`"
        };
        hints.push(format!(
            "The go binary was found but GOROOT was not set and could not be inferred. Set GOROOT to the \
toolchain directory that contains {executable} before invoking it, e.g. {example}."
        ));
    }

    hints
}

fn extract_invalid_operator(lower: &str) -> Option<&'static str> {
    let marker = "the token '";
    let suffix = "' is not a valid statement separator";
    let mut search_from = 0usize;
    while let Some(at) = lower[search_from..].find(marker) {
        let start = search_from + at + marker.len();
        let end = lower[start..].find(suffix)?;
        let token = &lower[start..start + end];
        if token == "&&" {
            return Some("&&");
        }
        if token == "||" {
            return Some("||");
        }
        search_from = start + end + suffix.len();
    }
    None
}

fn fully_qualified_parser_error(lower: &str) -> bool {
    const IDS: &[&str] = &[
        "terminatorexpectedatendofstring",
        "missingargument",
        "missingexpressionaftertoken",
        "missingfilespecification",
        "redirectionnotsupported",
        "unexpectedtoken",
        "emptypipeelement",
    ];
    let Some(at) = lower.find("fullyqualifiederrorid") else {
        return false;
    };
    let rest = &lower[at..];
    IDS.iter().any(|id| rest.contains(id))
}

/// Appends advisory notes to an exec result without disturbing the parity-formatted body.
pub fn with_exec_notes(response_text: &str, notes: &[String]) -> String {
    if notes.is_empty() {
        return response_text.to_owned();
    }
    let rendered = notes
        .iter()
        .map(|note| format!("Note: {note}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("{response_text}\n\n{rendered}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_determining_program_reads_through_cmdlets_and_pipelines() {
        assert_eq!(
            status_determining_program("rg -n foo src | Select-Object -First 80"),
            "rg"
        );
        assert_eq!(
            status_determining_program("cmd /c exit 1 | cmd /c exit 0"),
            "cmd"
        );
        assert_eq!(
            status_determining_program("rg -n foo src | C:\\tools\\rg.exe -n bar"),
            "rg"
        );
        assert_eq!(
            status_determining_program("Write-Output hi; rg foo src"),
            "rg"
        );
        assert_eq!(
            status_determining_program("Write-Output 'a; b'; C:\\tools\\rg.exe foo"),
            "rg"
        );
        assert_eq!(
            status_determining_program("C:\\tools\\rg.exe -n foo src"),
            "rg"
        );
        assert_eq!(status_determining_program("git status"), "git");
        assert_eq!(
            status_determining_program("rg foo | git diff --exit-code"),
            "git"
        );
    }

    #[test]
    fn benign_exit_classification_matches_v4() {
        let rg = "C:\\tools\\rg.exe foo";
        assert!(non_zero_exit_is_benign(rg, Some(1), ""));
        assert!(!non_zero_exit_is_benign(rg, Some(2), ""));
        assert!(!non_zero_exit_is_benign(rg, Some(1), "rg: foo: IO error"));
        assert!(!non_zero_exit_is_benign("rg.exe foo", Some(1), ""));
        assert!(non_zero_exit_is_benign(".\\rg.exe foo", Some(1), ""));
        assert!(non_zero_exit_is_benign(
            "C:\\tools\\rg.exe foo",
            Some(1),
            ""
        ));
        assert!(!non_zero_exit_is_benign("cmd /c exit 1", Some(1), ""));
        assert!(!non_zero_exit_is_benign(
            "C:\\tools\\rg.exe foo",
            Some(1),
            "ParserError: unexpected token"
        ));
        assert!(!non_zero_exit_is_benign(
            "C:\\tools\\rg.exe foo && C:\\tools\\rg.exe bar",
            Some(1),
            ""
        ));
        assert!(!non_zero_exit_is_benign(
            "C:\\tools\\rg.exe foo | git diff --exit-code",
            Some(1),
            ""
        ));
        assert!(non_zero_exit_is_benign(
            "git diff -- CHANGELOG.md | Select-Object -First 5",
            Some(1),
            "diff --git a/x b/x"
        ));
        assert!(!non_zero_exit_is_benign(
            "git diff -- CHANGELOG.md | Select-Object -First 5",
            Some(1),
            "fatal: bad revision"
        ));
        assert!(!non_zero_exit_is_benign(
            "git diff --exit-code | Select-Object -First 5",
            Some(1),
            "diff"
        ));
    }

    #[test]
    fn benign_exit_note_names_the_program() {
        let note = benign_exit_note("C:\\tools\\rg.exe foo", ShellType::PowerShell);
        assert!(note.contains("`rg`"), "{note}");
        assert!(note.contains("result, not a failure"), "{note}");
        let posix = benign_exit_note("'C:/tools/rg' foo", ShellType::Bash);
        assert!(posix.contains("`rg`"), "{posix}");
        let cut = benign_exit_note(
            "git diff -- CHANGELOG.md | Select-Object -First 5",
            ShellType::PowerShell,
        );
        assert!(cut.contains("Select-Object -First"), "{cut}");
        assert!(cut.contains("`git`"), "{cut}");
    }

    #[test]
    fn ripgrep_binding_touches_only_bare_top_level_invocations() {
        let bundled = "C:\\Program Files\\Chat On Steroids\\resources\\rg\\rg.exe";
        assert_eq!(
            bind_bundled_ripgrep("rg -n foo src", ShellType::PowerShell, Some(bundled)),
            "& 'C:\\Program Files\\Chat On Steroids\\resources\\rg\\rg.exe' -n foo src"
        );
        assert_eq!(
            bind_bundled_ripgrep(
                "rg foo | Select-Object -First 5",
                ShellType::PowerShell,
                Some(bundled)
            ),
            "& 'C:\\Program Files\\Chat On Steroids\\resources\\rg\\rg.exe' foo | Select-Object -First 5"
        );
        assert_eq!(
            bind_bundled_ripgrep(
                "Write-Output x; rg foo",
                ShellType::PowerShell,
                Some(bundled)
            ),
            "Write-Output x; & 'C:\\Program Files\\Chat On Steroids\\resources\\rg\\rg.exe' foo"
        );
        assert_eq!(
            bind_bundled_ripgrep(".\\tools\\rg.exe foo", ShellType::PowerShell, Some(bundled)),
            ".\\tools\\rg.exe foo"
        );
        assert_eq!(
            bind_bundled_ripgrep("rg foo", ShellType::Cmd, Some(bundled)),
            "rg foo"
        );
        assert_eq!(
            bind_bundled_ripgrep("rg foo", ShellType::Bash, Some("/opt/rg/rg")),
            "'/opt/rg/rg' foo"
        );
        assert_eq!(
            bind_bundled_ripgrep("rg foo", ShellType::PowerShell, None),
            "rg foo"
        );
    }

    #[test]
    fn powershell_quoting_repair_requotes_bash_escaped_quotes() {
        let repaired = repair_powershell_quoting(
            "rg -n \"a|state === \\\"starting\" src",
            ShellType::PowerShell,
        );
        assert_eq!(repaired.cmd, "rg -n 'a|state === \\\"starting' src");
        assert_eq!(repaired.notes.len(), 1);
        assert!(repaired.notes[0].contains("re-quoted with single quotes"));

        let untouched = repair_powershell_quoting("rg -n 'a\\\"b' src", ShellType::PowerShell);
        assert_eq!(untouched.cmd, "rg -n 'a\\\"b' src");
        assert!(untouched.notes.is_empty());

        let posix = repair_powershell_quoting("rg -n \"a\\\"b\" src", ShellType::Bash);
        assert_eq!(posix.cmd, "rg -n \"a\\\"b\" src");
        assert!(posix.notes.is_empty());

        let interpolation =
            repair_powershell_quoting("Write-Output \"$env:X\\\"y\"", ShellType::PowerShell);
        assert_eq!(interpolation.cmd, "Write-Output \"$env:X\\\"y\"");
        assert!(interpolation.notes.is_empty());
    }

    #[test]
    fn glob_and_brace_normalization_matches_v4() {
        let list = |directory: &str| -> Vec<String> {
            match directory {
                "." => vec![
                    "main.ts".to_owned(),
                    "test.ts".to_owned(),
                    ".hidden.ts".to_owned(),
                    "sub".to_owned(),
                ],
                "src" => vec!["a.ts".to_owned(), "b.ts".to_owned()],
                _ => Vec::new(),
            }
        };
        let expanded = normalize_shell_command("rg foo *.ts", ShellType::PowerShell, Some(&list));
        assert_eq!(expanded.cmd, "rg foo 'main.ts' 'test.ts'");
        assert_eq!(expanded.notes.len(), 1);

        let child = normalize_shell_command("rg foo src/*.ts", ShellType::PowerShell, Some(&list));
        assert_eq!(child.cmd, "rg foo 'src/a.ts' 'src/b.ts'");

        let braces =
            normalize_shell_command("rg foo src/{a,b}.ts", ShellType::PowerShell, Some(&list));
        assert_eq!(braces.cmd, "rg foo 'src/a.ts' 'src/b.ts'");

        let no_dir = normalize_shell_command("rg foo src/{a,b}.ts", ShellType::PowerShell, None);
        assert_eq!(no_dir.cmd, "rg foo 'src/a.ts' 'src/b.ts'");

        let pattern = normalize_shell_command("rg foo.* src", ShellType::PowerShell, Some(&list));
        assert_eq!(pattern.cmd, "rg foo.* src");
        assert!(pattern.notes.is_empty());

        let flag_value =
            normalize_shell_command("rg -g *.ts foo src", ShellType::PowerShell, Some(&list));
        assert_eq!(flag_value.cmd, "rg -g *.ts foo src");

        let quoted = normalize_shell_command("rg foo '*.ts'", ShellType::PowerShell, Some(&list));
        assert_eq!(quoted.cmd, "rg foo '*.ts'");

        let later =
            normalize_shell_command("cd sub; rg foo *.ts", ShellType::PowerShell, Some(&list));
        assert_eq!(later.cmd, "cd sub; rg foo *.ts");

        let later_braces = normalize_shell_command(
            "cd sub; rg foo src/{a,b}.ts",
            ShellType::PowerShell,
            Some(&list),
        );
        assert_eq!(later_braces.cmd, "cd sub; rg foo 'src/a.ts' 'src/b.ts'");

        let posix = normalize_shell_command("rg foo *.ts", ShellType::Bash, Some(&list));
        assert_eq!(posix.cmd, "rg foo *.ts");

        let unmatched = normalize_shell_command("rg foo *.rs", ShellType::PowerShell, Some(&list));
        assert_eq!(unmatched.cmd, "rg foo *.rs");

        let script_block = normalize_shell_command(
            "Get-ChildItem | Where-Object { $_ -eq 1 }",
            ShellType::PowerShell,
            Some(&list),
        );
        assert_eq!(
            script_block.cmd,
            "Get-ChildItem | Where-Object { $_ -eq 1 }"
        );
    }

    #[test]
    fn recovery_hints_cover_the_recorded_failures() {
        let git = exec_recovery_hints(
            "git status",
            "fatal: not a git repository",
            ShellType::PowerShell,
        );
        assert_eq!(git.len(), 1);
        assert!(git[0].contains("not a git repository"));

        let glob = exec_recovery_hints(
            "rg foo *.go",
            "rg: *.go: IO error for operation on *.go: The filename, directory name, or volume label syntax is incorrect. (os error 123)",
            ShellType::PowerShell,
        );
        assert!(
            glob.iter().any(|hint| hint.contains("-g '<glob>'")),
            "{glob:?}"
        );

        let missing = exec_recovery_hints(
            "rg foo src/nope.ts",
            "rg: src/nope.ts: No such file or directory (os error 2)",
            ShellType::Bash,
        );
        assert!(
            missing.iter().any(|hint| hint.contains("ls -ld")),
            "{missing:?}"
        );

        let operator = exec_recovery_hints(
            "gradlew test && gradlew publish",
            "The token '&&' is not a valid statement separator in this version.",
            ShellType::PowerShell,
        );
        assert!(
            operator.iter().any(|hint| hint.contains("if ($?)")),
            "{operator:?}"
        );

        let java = exec_recovery_hints(
            "gradlew build",
            "ERROR: JAVA_HOME is not set and no 'java' command could be found",
            ShellType::PowerShell,
        );
        assert!(
            java.iter().any(|hint| hint.contains("JAVA_HOME")),
            "{java:?}"
        );

        let healthy = exec_recovery_hints("echo hi", "hi", ShellType::PowerShell);
        assert!(healthy.is_empty(), "{healthy:?}");
    }

    #[test]
    fn notes_append_without_touching_the_body() {
        assert_eq!(with_exec_notes("body", &[]), "body");
        assert_eq!(
            with_exec_notes("body", &["one".to_owned(), "two".to_owned()]),
            "body\n\nNote: one\nNote: two"
        );
    }
}
