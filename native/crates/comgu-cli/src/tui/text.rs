//! Pure text helpers for the interactive dashboard: display width,
//! sanitisation of untrusted job content, wrapping/truncation, the welcome
//! banner and the scrollable detail/help content builders.
//!
//! Job commands and output are arbitrary bounded text. Everything that
//! reaches the terminal buffer is sanitised here first: control characters
//! (including ESC) are replaced so recorded output can never inject terminal
//! escape sequences.

use super::model::{
    ConnectionsState, JobDetail, RemoteState, SettingsState, StatusState, ToolsState,
};
use comgu_local_control::state::CapabilityGrants;
use std::path::Path;

/// COMG-34 welcome banner glyphs, shared with the plain CLI presentation so
/// the pill and blocky wordmark have a single source of truth.
pub use crate::style::{
    BANNER_PILL_AFTER_DOT, BANNER_PILL_BEFORE_DOT, BANNER_PILL_BOTTOM, BANNER_PILL_TOP,
    BANNER_WORDMARK,
};
pub const BANNER_PILL_DOT: char = '●';
pub const BANNER_PILL_WIDTH: usize = 26;
pub const BANNER_WORDMARK_WIDTH: usize = 47;

/// Display width of one character in terminal cells.
///
/// This covers combining marks (zero width) and East Asian wide/emoji
/// ranges (two cells) closely enough for dashboard layout without pulling in
/// a Unicode width crate.
pub fn char_width(ch: char) -> usize {
    let cp = ch as u32;
    if ch.is_control() || (0x80..=0x9F).contains(&cp) {
        return 0;
    }
    if is_combining(cp) {
        return 0;
    }
    if is_wide(cp) { 2 } else { 1 }
}

pub fn text_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

fn is_combining(cp: u32) -> bool {
    matches!(
        cp,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x05BF
            | 0x05C1..=0x05C2
            | 0x05C4..=0x05C5
            | 0x05C7
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x06DF..=0x06E4
            | 0x06E7..=0x06E8
            | 0x06EA..=0x06ED
            | 0x0711
            | 0x0730..=0x074A
            | 0x07A6..=0x07B0
            | 0x07EB..=0x07F3
            | 0x0816..=0x0819
            | 0x081B..=0x0823
            | 0x0825..=0x0827
            | 0x0829..=0x082D
            | 0x0859..=0x085B
            | 0x08D3..=0x08E1
            | 0x08E3..=0x0902
            | 0x093A
            | 0x093C
            | 0x0941..=0x0948
            | 0x094D
            | 0x0951..=0x0957
            | 0x0962..=0x0963
            | 0x0981
            | 0x09BC
            | 0x09C1..=0x09C4
            | 0x09CD
            | 0x09E2..=0x09E3
            | 0x0A01..=0x0A02
            | 0x0A3C
            | 0x0A41..=0x0A42
            | 0x0A47..=0x0A48
            | 0x0A4B..=0x0A4D
            | 0x0A70..=0x0A71
            | 0x0A81..=0x0A82
            | 0x0ABC
            | 0x0AC1..=0x0AC5
            | 0x0AC7..=0x0AC8
            | 0x0ACD
            | 0x0AE2..=0x0AE3
            | 0x0B01
            | 0x0B3C
            | 0x0B3F
            | 0x0B41..=0x0B44
            | 0x0B4D
            | 0x0B56
            | 0x0B62..=0x0B63
            | 0x0B82
            | 0x0BC0
            | 0x0BCD
            | 0x0C00
            | 0x0C3E..=0x0C40
            | 0x0C46..=0x0C48
            | 0x0C4A..=0x0C4D
            | 0x0C55..=0x0C56
            | 0x0C62..=0x0C63
            | 0x0C81
            | 0x0CBC
            | 0x0CBF
            | 0x0CC6
            | 0x0CCC..=0x0CCD
            | 0x0CE2..=0x0CE3
            | 0x0D00..=0x0D01
            | 0x0D3B..=0x0D3C
            | 0x0D41..=0x0D44
            | 0x0D4D
            | 0x0D62..=0x0D63
            | 0x0DCA
            | 0x0DD2..=0x0DD4
            | 0x0DD6
            | 0x0E31
            | 0x0E34..=0x0E3A
            | 0x0E47..=0x0E4E
            | 0x0EB1
            | 0x0EB4..=0x0EBC
            | 0x0EC8..=0x0ECD
            | 0x0F18..=0x0F19
            | 0x0F35
            | 0x0F37
            | 0x0F39
            | 0x0F71..=0x0F7E
            | 0x0F80..=0x0F84
            | 0x0F86..=0x0F87
            | 0x0F8D..=0x0F97
            | 0x0F99..=0x0FBC
            | 0x135D..=0x135F
            | 0x1712..=0x1714
            | 0x1732..=0x1734
            | 0x1752..=0x1753
            | 0x1772..=0x1773
            | 0x17B4..=0x17B5
            | 0x17B7..=0x17BD
            | 0x17C6
            | 0x17C9..=0x17D3
            | 0x17DD
            | 0x180B..=0x180D
            | 0x1885..=0x1886
            | 0x18A9
            | 0x1920..=0x1922
            | 0x1927..=0x1928
            | 0x1932
            | 0x1939..=0x193B
            | 0x1A17..=0x1A18
            | 0x1A1B
            | 0x1A56
            | 0x1A58..=0x1A5E
            | 0x1A60
            | 0x1A62
            | 0x1A65..=0x1A6C
            | 0x1A73..=0x1A7C
            | 0x1A7F
            | 0x1AB0..=0x1AFF
            | 0x1B00..=0x1B03
            | 0x1B34
            | 0x1B36..=0x1B3A
            | 0x1B3C
            | 0x1B42
            | 0x1B6B..=0x1B73
            | 0x1B80..=0x1B81
            | 0x1BA2..=0x1BA5
            | 0x1BA8..=0x1BA9
            | 0x1BAB..=0x1BAD
            | 0x1BE6
            | 0x1BE8..=0x1BE9
            | 0x1BED
            | 0x1BEF..=0x1BF1
            | 0x1C2C..=0x1C33
            | 0x1C36..=0x1C37
            | 0x1CD0..=0x1CD2
            | 0x1CD4..=0x1CE0
            | 0x1CE2..=0x1CE8
            | 0x1CED
            | 0x1CF4
            | 0x1CF8..=0x1CF9
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200F
            | 0x20D0..=0x20F0
            | 0x2CEF..=0x2CF1
            | 0x2D7F
            | 0x2DE0..=0x2DFF
            | 0x302A..=0x302D
            | 0x3099..=0x309A
            | 0xA66F..=0xA672
            | 0xA674..=0xA67D
            | 0xA69E..=0xA69F
            | 0xA6F0..=0xA6F1
            | 0xA802
            | 0xA806
            | 0xA80B
            | 0xA825..=0xA826
            | 0xA8C4..=0xA8C5
            | 0xA8E0..=0xA8F1
            | 0xA926..=0xA92D
            | 0xA947..=0xA951
            | 0xA980..=0xA982
            | 0xA9B3
            | 0xA9B6..=0xA9B9
            | 0xA9BC
            | 0xA9E5
            | 0xAA29..=0xAA2E
            | 0xAA31..=0xAA32
            | 0xAA35..=0xAA36
            | 0xAA43
            | 0xAA4C
            | 0xAA7C
            | 0xAAB0
            | 0xAAB2..=0xAAB4
            | 0xAAB7..=0xAAB8
            | 0xAABE..=0xAABF
            | 0xAAC1
            | 0xAAEC..=0xAAED
            | 0xAAF6
            | 0xABE5
            | 0xABE8
            | 0xABED
            | 0xFB1E
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xFEFF
            | 0xE0100..=0xE01EF
    )
}

fn is_wide(cp: u32) -> bool {
    matches!(
        cp,
        0x1100..=0x115F
            | 0x2329..=0x232A
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x16FE0..=0x16FE4
            | 0x17000..=0x187F7
            | 0x18800..=0x18CD5
            | 0x1B000..=0x1B2FB
            | 0x1F004
            | 0x1F0CF
            | 0x1F18E
            | 0x1F191..=0x1F19A
            | 0x1F200..=0x1F320
            | 0x1F32D..=0x1F335
            | 0x1F337..=0x1F37C
            | 0x1F37E..=0x1F393
            | 0x1F3A0..=0x1F3CA
            | 0x1F3CF..=0x1F3D3
            | 0x1F3E0..=0x1F3F0
            | 0x1F3F4
            | 0x1F3F8..=0x1F43E
            | 0x1F440
            | 0x1F442..=0x1F4FC
            | 0x1F4FF..=0x1F53D
            | 0x1F54B..=0x1F54E
            | 0x1F550..=0x1F567
            | 0x1F57A
            | 0x1F595..=0x1F596
            | 0x1F5A4
            | 0x1F5FB..=0x1F64F
            | 0x1F680..=0x1F6C5
            | 0x1F6CC
            | 0x1F6D0..=0x1F6D2
            | 0x1F6D5..=0x1F6D7
            | 0x1F6EB..=0x1F6EC
            | 0x1F6F4..=0x1F6FC
            | 0x1F7E0..=0x1F7EB
            | 0x1F90C..=0x1F93A
            | 0x1F93C..=0x1F945
            | 0x1F947..=0x1F9FF
            | 0x1FA70..=0x1FAFF
            | 0x20000..=0x3FFFD
    )
}

fn is_disallowed_control(ch: char) -> bool {
    let cp = ch as u32;
    ch.is_control()
        || (0x80..=0x9F).contains(&cp)
        || matches!(cp, 0x202A..=0x202E | 0x2066..=0x2069)
}

/// Normalise arbitrary job text for display: CRLF/CR become LF, tabs become
/// four spaces, and control/escape/bidi-control characters become U+FFFD.
pub fn sanitize_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    continue;
                }
                out.push('\n');
            }
            '\n' => out.push('\n'),
            '\t' => out.push_str("    "),
            ch if is_disallowed_control(ch) => out.push('\u{FFFD}'),
            ch => out.push(ch),
        }
    }
    out
}

/// Single-line summary text: whitespace and control characters collapse to
/// single spaces.
pub fn inline(text: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        if is_disallowed_control(ch) {
            out.push('\u{FFFD}');
        } else {
            out.push(ch);
        }
    }
    out
}

/// Single-line path text: keeps spaces, replaces control characters.
pub fn inline_path(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch.is_whitespace() || is_disallowed_control(ch) {
                ' '
            } else {
                ch
            }
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Truncate a single-line string to `width` cells, appending `…` when cut.
pub fn truncate_to_width(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if text_width(text) <= width {
        return text.to_owned();
    }
    let budget = width - 1;
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let cw = char_width(ch);
        if used + cw > budget {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push('…');
    out
}

/// Keep the tail of a long single-line string (paths, editor input) within
/// `width` cells, prefixing `…` when the head is dropped.
pub fn fit_tail(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if text_width(text) <= width {
        return text.to_owned();
    }
    let budget = width - 1;
    let mut tail: Vec<char> = Vec::new();
    let mut used = 0;
    for ch in text.chars().rev() {
        let cw = char_width(ch);
        if used + cw > budget {
            break;
        }
        tail.push(ch);
        used += cw;
    }
    tail.reverse();
    let mut out = String::from("…");
    out.extend(tail);
    out
}

/// Sanitise and wrap text to `width` cells. Breaks at spaces when possible
/// and hard-wraps words longer than the width. Preserves blank lines.
pub fn wrap_lines(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let sanitized = sanitize_text(text);
    let mut out = Vec::new();
    for logical in sanitized.split('\n') {
        wrap_logical(logical, width, &mut out);
    }
    out
}

fn wrap_logical(logical: &str, width: usize, out: &mut Vec<String>) {
    if logical.is_empty() {
        out.push(String::new());
        return;
    }
    let mut current: Vec<char> = Vec::new();
    let mut used = 0usize;
    let mut last_space: Option<usize> = None;
    for ch in logical.chars() {
        let cw = char_width(ch);
        if ch == ' ' && cw > 0 && used + cw > width && !current.is_empty() {
            out.push(current.iter().collect());
            current.clear();
            used = 0;
            last_space = None;
            continue;
        }
        while cw > 0 && used + cw > width && !current.is_empty() {
            match last_space {
                Some(idx) if idx > 0 => {
                    let prefix: String = current[..idx].iter().collect();
                    let remainder: Vec<char> = current[idx + 1..].to_vec();
                    out.push(prefix);
                    current = remainder;
                    used = current.iter().map(|c| char_width(*c)).sum();
                    last_space = None;
                    for (i, c) in current.iter().enumerate() {
                        if *c == ' ' && i > 0 {
                            last_space = Some(i);
                        }
                    }
                }
                _ => {
                    out.push(current.iter().collect());
                    current.clear();
                    used = 0;
                    last_space = None;
                }
            }
        }
        if ch == ' ' && !current.is_empty() {
            last_space = Some(current.len());
        }
        current.push(ch);
        used += cw;
    }
    out.push(current.iter().collect());
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailKind {
    Header,
    Section,
    Body,
    Placeholder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetailLine {
    pub text: String,
    pub kind: DetailKind,
}

impl DetailLine {
    fn new(text: impl Into<String>, kind: DetailKind) -> Self {
        Self {
            text: text.into(),
            kind,
        }
    }
}

/// Build the scrollable job detail lines (header, command, output) wrapped
/// to `width` cells.
pub fn detail_lines(detail: &JobDetail, width: usize) -> Vec<DetailLine> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut header = format!(
        "{} · {} · {}",
        inline(&detail.id),
        inline(&detail.kind),
        inline(&detail.state)
    );
    if let Some(code) = &detail.outcome_code {
        let code = inline(code);
        if !code.is_empty() && code != detail.state {
            header.push_str(" · ");
            header.push_str(&code);
        }
    }
    lines.push(DetailLine::new(
        truncate_to_width(&header, width),
        DetailKind::Header,
    ));
    lines.push(DetailLine::new(String::new(), DetailKind::Body));
    let command_label = if detail.command_truncated {
        "Command (truncated)"
    } else {
        "Command"
    };
    lines.push(DetailLine::new(command_label, DetailKind::Section));
    let command = wrap_lines(&detail.command, width);
    if command.iter().all(|line| line.trim().is_empty()) {
        lines.push(DetailLine::new("(no command)", DetailKind::Placeholder));
    } else {
        lines.extend(
            command
                .into_iter()
                .map(|l| DetailLine::new(l, DetailKind::Body)),
        );
    }
    lines.push(DetailLine::new(String::new(), DetailKind::Body));
    lines.push(DetailLine::new("Output", DetailKind::Section));
    let output = wrap_lines(&detail.output, width);
    if output.iter().all(|line| line.trim().is_empty()) {
        lines.push(DetailLine::new("(no output)", DetailKind::Placeholder));
    } else {
        lines.extend(
            output
                .into_iter()
                .map(|l| DetailLine::new(l, DetailKind::Body)),
        );
    }
    lines
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfoKind {
    Title,
    Subtitle,
    Section,
    Entry,
    Body,
    Dim,
    Ok,
    Warn,
    Error,
    Blank,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InfoLine {
    pub text: String,
    pub kind: InfoKind,
}

impl InfoLine {
    fn new(text: impl Into<String>, kind: InfoKind) -> Self {
        Self {
            text: text.into(),
            kind,
        }
    }

    fn blank() -> Self {
        Self::new(String::new(), InfoKind::Blank)
    }
}

fn push_wrapped(out: &mut Vec<InfoLine>, text: &str, width: usize, kind: InfoKind, indent: usize) {
    let indent = indent.min(width.saturating_sub(8));
    let body_width = width.saturating_sub(indent).max(8);
    for line in wrap_lines(text, body_width) {
        let mut text = " ".repeat(indent);
        text.push_str(&line);
        out.push(InfoLine::new(text, kind));
    }
}

fn push_core_reading(out: &mut Vec<InfoLine>, status: &StatusState, width: usize) {
    match status {
        StatusState::Unknown => push_wrapped(
            out,
            "Core status has not been read yet; it refreshes while this view is open.",
            width,
            InfoKind::Dim,
            2,
        ),
        StatusState::NoProfile => push_wrapped(
            out,
            "No profile set; Core status is unavailable until a profile is chosen (press p).",
            width,
            InfoKind::Warn,
            2,
        ),
        StatusState::Running => push_wrapped(
            out,
            "Core running · Lease held · Storage not_opened",
            width,
            InfoKind::Ok,
            2,
        ),
        StatusState::NotRunning(message) => {
            push_wrapped(
                out,
                "Core not running · Lease — · Storage —",
                width,
                InfoKind::Dim,
                2,
            );
            push_wrapped(out, message, width, InfoKind::Dim, 2);
        }
        StatusState::Error(message) => {
            push_wrapped(out, "Core unavailable", width, InfoKind::Error, 2);
            push_wrapped(out, message, width, InfoKind::Error, 2);
        }
    }
}

const HELP_SECTIONS: &[(&str, &[(&str, &str)])] = &[
    (
        "Menu",
        &[
            ("↑ / ↓, k / j", "Move between menu items"),
            ("Home / End", "Jump to the first or last menu item"),
            (
                "Enter / Space",
                "Open the highlighted item or run the action",
            ),
            (
                "Left click",
                "Select and activate an item, job row or button",
            ),
            ("Right click", "Go back to the main menu"),
            (
                "Mouse wheel",
                "Scroll the Jobs list, job output or any info screen",
            ),
            ("p", "Set or change the v5 profile path"),
            ("r", "Refresh the current view immediately"),
            (
                "c / d",
                "On Channels: request connect (c) or disconnect (d) through the Core",
            ),
            ("?", "Open or close this help"),
            ("Esc", "Go back; quit from the main menu"),
            ("q", "Quit the dashboard"),
            ("Ctrl+C", "Quit immediately and restore the terminal"),
        ],
    ),
    (
        "Screens",
        &[
            (
                "Status",
                "Live Core, Lease, Storage and Core version values; refreshes every second while open.",
            ),
            (
                "Start Core / Stop Core",
                "Runs the same owner start path as comgu start and the same shutdown request as comgu stop for the profile.",
            ),
            (
                "Jobs",
                "Running jobs first (newest first), then finished History (newest first), read through activity.list; selecting a job loads command and output through activity.detail.",
            ),
            (
                "Tools",
                "Live MCP tool surface reported by Core through tools.state: per-surface exposed tools, live or disabled state, capability grants and serverInfo.name, refreshed while open. The documented surface stays as a static reference.",
            ),
            (
                "Channels",
                "ChatGPT Core and Desktop surfaces, Dotmai, Gemini combined gateway, OpenAI tunnel, Tailscale and zrok2, reported by Core through connections.state; state only, with no secrets or addresses. c requests connect and d requests disconnect through the same authenticated wire methods as comgu connect and comgu disconnect.",
            ),
            (
                "Profile",
                "Profile path, admission from the last status reading, settings.summary from Core, plain CLI commands and flags, and the current local-control wire methods.",
            ),
            (
                "Version / Help",
                "Show the CLI version or this keyboard and mouse reference.",
            ),
        ],
    ),
    (
        "Profile",
        &[
            (
                "--profile <path>",
                "Pass the explicit v5 profile directory to comgu or comgu tui.",
            ),
            (
                "p",
                "Type or paste the path in the dashboard: Enter saves, Esc cancels, Ctrl+U clears.",
            ),
            (
                "v5 only",
                "The profile must be an existing private v5 location; the CLI never discovers, creates or falls back to a legacy location.",
            ),
        ],
    ),
    (
        "Terminal",
        &[
            (
                "comgu",
                "With no arguments on an interactive colour terminal, opens this dashboard.",
            ),
            (
                "comgu tui",
                "Forces the interactive dashboard on a terminal; requires a TTY and refuses pipes.",
            ),
            (
                "--no-tui",
                "Forces the plain CLI behaviour even on a terminal.",
            ),
            (
                "NO_COLOR, TERM=dumb",
                "On the default entry these keep the plain non-interactive behaviour. The terminal is always restored on exit, error and panic.",
            ),
        ],
    ),
];

/// Build the wrapped help lines for a content width of `width` cells.
pub fn help_lines(width: usize) -> Vec<InfoLine> {
    let width = width.max(16);
    let key_col = 20usize.min(width.saturating_sub(8)).max(8);
    let desc_width = width.saturating_sub(key_col).max(8);
    let mut lines = Vec::new();
    lines.push(InfoLine::new("ComGu-CLI dashboard", InfoKind::Title));
    lines.push(InfoLine::new(
        "Keyboard and mouse reference",
        InfoKind::Subtitle,
    ));
    for (title, entries) in HELP_SECTIONS {
        lines.push(InfoLine::blank());
        lines.push(InfoLine::new(*title, InfoKind::Section));
        for (key, description) in *entries {
            let mut desc_lines = wrap_lines(description, desc_width).into_iter();
            let first = desc_lines.next().unwrap_or_default();
            let prefix = format!("  {key}");
            let prefix_width = text_width(&prefix);
            if prefix_width < key_col {
                let mut line = prefix;
                line.push_str(&" ".repeat(key_col - prefix_width));
                line.push_str(&first);
                lines.push(InfoLine::new(line, InfoKind::Entry));
            } else {
                lines.push(InfoLine::new(prefix, InfoKind::Entry));
                let mut line = " ".repeat(key_col);
                line.push_str(&first);
                lines.push(InfoLine::new(line, InfoKind::Entry));
            }
            for extra in desc_lines {
                let mut line = " ".repeat(key_col);
                line.push_str(&extra);
                lines.push(InfoLine::new(line, InfoKind::Entry));
            }
        }
    }
    lines
}

fn surface_label(surface: &str) -> &'static str {
    match surface {
        "core" => "Core",
        "desktop" => "Desktop",
        "gemini" => "Gemini combined",
        _ => "Surface",
    }
}

fn grant_lists(grants: &CapabilityGrants) -> (String, String) {
    let mut on = Vec::new();
    let mut off = Vec::new();
    for (name, granted) in [
        ("browse", grants.browse),
        ("search", grants.search),
        ("read", grants.read),
        ("metadata", grants.metadata),
        ("create", grants.create),
        ("edit", grants.edit),
        ("move_file", grants.move_file),
        ("delete_file", grants.delete_file),
        ("command", grants.command),
        ("screen", grants.screen),
        ("control", grants.control),
        ("clipboard_read", grants.clipboard_read),
        ("clipboard_write", grants.clipboard_write),
    ] {
        if granted {
            on.push(name);
        } else {
            off.push(name);
        }
    }
    let on_text = if on.is_empty() {
        "none".to_owned()
    } else {
        on.join(", ")
    };
    (on_text, off.join(", "))
}

/// MCP tool surface. The live section renders the real `tools.state` reply
/// from Core; only when the wire has not reported it yet does the screen say
/// "not reported by Core yet". The documented surface stays as a static
/// reference without hardcoded counts.
pub fn tools_lines(width: usize, tools: &ToolsState) -> Vec<InfoLine> {
    let width = width.max(16);
    let mut out = vec![
        InfoLine::new("ComGu-CLI · Tools", InfoKind::Title),
        InfoLine::new("MCP tool surface exposed by Core", InfoKind::Subtitle),
        InfoLine::blank(),
        InfoLine::new("Live tool surface (from Core)", InfoKind::Section),
    ];
    match tools {
        RemoteState::Unknown => {
            push_wrapped(
                &mut out,
                "not reported by Core yet",
                width,
                InfoKind::Warn,
                2,
            );
            push_wrapped(
                &mut out,
                "Waiting for the Core to answer tools.state; it refreshes while this view is open.",
                width,
                InfoKind::Dim,
                2,
            );
        }
        RemoteState::Error(message) => {
            push_wrapped(
                &mut out,
                "not reported by Core yet",
                width,
                InfoKind::Warn,
                2,
            );
            push_wrapped(&mut out, message, width, InfoKind::Error, 2);
        }
        RemoteState::Reported(data) => {
            for surface in &data.surfaces {
                push_wrapped(
                    &mut out,
                    &format!(
                        "{} · {}",
                        surface_label(&surface.surface),
                        inline(&surface.server_name)
                    ),
                    width,
                    InfoKind::Entry,
                    2,
                );
                if surface.tools.is_empty() {
                    push_wrapped(
                        &mut out,
                        "No tools exposed yet — exposure is built by the first admitted MCP request.",
                        width,
                        InfoKind::Dim,
                        4,
                    );
                } else {
                    for tool in &surface.tools {
                        let (state, kind) = if tool.live {
                            ("live", InfoKind::Ok)
                        } else {
                            ("disabled", InfoKind::Warn)
                        };
                        push_wrapped(
                            &mut out,
                            &format!("{} · {state}", inline(&tool.name)),
                            width,
                            kind,
                            4,
                        );
                    }
                }
                let (granted, not_granted) = grant_lists(&surface.capabilities);
                push_wrapped(
                    &mut out,
                    &format!("Grants: {granted}"),
                    width,
                    InfoKind::Body,
                    4,
                );
                if !not_granted.is_empty() {
                    push_wrapped(
                        &mut out,
                        &format!("Not granted: {not_granted}"),
                        width,
                        InfoKind::Dim,
                        4,
                    );
                }
                out.push(InfoLine::blank());
            }
        }
    }
    out.push(InfoLine::new(
        "Documented surface (static reference)",
        InfoKind::Section,
    ));
    push_wrapped(
        &mut out,
        "Static reference compiled into this build from the v5 MCP server contract. Exposure depends on granted capabilities and live guards.",
        width,
        InfoKind::Dim,
        2,
    );
    out.push(InfoLine::blank());
    push_wrapped(
        &mut out,
        "Core surface · capability tools (documented reference)",
        width,
        InfoKind::Entry,
        2,
    );
    for tool in [
        "read",
        "view_image",
        "find",
        "apply_patch",
        "exec_command",
        "write_stdin",
    ] {
        push_wrapped(&mut out, tool, width, InfoKind::Body, 4);
    }
    push_wrapped(
        &mut out,
        "find is the search fallback frozen when command execution is unavailable at first discovery; discovery exposure is monotonic for the lifetime of one listener.",
        width,
        InfoKind::Dim,
        4,
    );
    out.push(InfoLine::blank());
    push_wrapped(
        &mut out,
        "Desktop surface · observe, computer (when present)",
        width,
        InfoKind::Entry,
        2,
    );
    for tool in ["observe", "computer"] {
        push_wrapped(&mut out, tool, width, InfoKind::Body, 4);
    }
    push_wrapped(
        &mut out,
        "ChatGPT keeps the Desktop path separate; the listener's Desktop path lists no tools until a Desktop driver is wired.",
        width,
        InfoKind::Dim,
        4,
    );
    out.push(InfoLine::blank());
    push_wrapped(
        &mut out,
        "Gemini · combined surface",
        width,
        InfoKind::Entry,
        2,
    );
    push_wrapped(
        &mut out,
        "Core capability tools + observe + computer on one tokenized server.",
        width,
        InfoKind::Body,
        4,
    );
    push_wrapped(
        &mut out,
        "serverInfo.name chat-on-steroids-gemini",
        width,
        InfoKind::Dim,
        4,
    );
    push_wrapped(
        &mut out,
        "The combined surface follows each tool's Core or Desktop placement and never widens the separate ChatGPT surfaces.",
        width,
        InfoKind::Dim,
        4,
    );
    out
}

fn channel_label(channel: &str) -> &'static str {
    match channel {
        "chatgpt_core" => "ChatGPT · Core surface",
        "chatgpt_desktop" => "ChatGPT · Desktop surface",
        "dotmai" => "Dotmai · client compatibility",
        "gemini_gateway" => "Gemini · combined gateway",
        "oai_tunnel" => "OpenAI tunnel (OAI)",
        "tailscale" => "Tailscale",
        "zrok2" => "zrok2",
        _ => "Channel",
    }
}

/// Connections and channels. The Core reading comes from the status reply and
/// channel state comes from `connections.state`; only when the wire has not
/// reported channel state yet does each row say "not reported by Core yet".
pub fn channels_lines(
    width: usize,
    status: &StatusState,
    connections: &ConnectionsState,
) -> Vec<InfoLine> {
    let width = width.max(16);
    let mut out = vec![
        InfoLine::new("ComGu-CLI · Channels", InfoKind::Title),
        InfoLine::new("Connections, gateways and tunnels", InfoKind::Subtitle),
        InfoLine::new(
            "Actions: c connect · d disconnect · r refresh",
            InfoKind::Dim,
        ),
        InfoLine::blank(),
        InfoLine::new("Core (live from local control)", InfoKind::Section),
    ];
    push_core_reading(&mut out, status, width);
    match connections {
        RemoteState::Reported(data) => {
            push_wrapped(
                &mut out,
                "Channel state reported by the Core through connections.state; nothing below is inferred or invented.",
                width,
                InfoKind::Dim,
                2,
            );
            out.push(InfoLine::blank());
            out.push(InfoLine::new("Channels", InfoKind::Section));
            for channel in &data.channels {
                push_wrapped(
                    &mut out,
                    channel_label(&channel.channel),
                    width,
                    InfoKind::Entry,
                    2,
                );
                let (state, kind) = match channel.state.as_str() {
                    "listening" => ("listening", InfoKind::Ok),
                    "running" => ("running", InfoKind::Ok),
                    "refused" => ("refused", InfoKind::Error),
                    "stopped" => ("stopped", InfoKind::Dim),
                    _ => ("not_configured", InfoKind::Warn),
                };
                push_wrapped(&mut out, state, width, kind, 4);
                push_wrapped(&mut out, &inline(&channel.detail), width, InfoKind::Dim, 4);
            }
        }
        RemoteState::Unknown | RemoteState::Error(_) => {
            push_wrapped(
                &mut out,
                "The Core has not reported channel state yet; nothing below is inferred or invented.",
                width,
                InfoKind::Dim,
                2,
            );
            out.push(InfoLine::blank());
            out.push(InfoLine::new("Channels", InfoKind::Section));
            for (label, note) in [
                (
                    "ChatGPT · Core surface",
                    "Separate Core MCP surface (chat-on-steroids-core).",
                ),
                (
                    "ChatGPT · Desktop surface",
                    "Separate Desktop MCP surface (chat-on-steroids-desktop).",
                ),
                (
                    "Dotmai · client compatibility",
                    "Separate client compatibility row; no distinct shipped transport verified.",
                ),
                (
                    "Gemini · combined gateway",
                    "Combined Core + Desktop MCP surface (chat-on-steroids-gemini).",
                ),
                (
                    "OpenAI tunnel (OAI)",
                    "OpenAI tunnel provider routing for the existing Core/Desktop URLs.",
                ),
                (
                    "Tailscale",
                    "Gemini setup and private or approved published routing.",
                ),
                (
                    "zrok2",
                    "Gemini/zrok shared routing with owner reservation and persisted Stop/resume intent.",
                ),
            ] {
                push_wrapped(&mut out, label, width, InfoKind::Entry, 2);
                push_wrapped(
                    &mut out,
                    "not reported by Core yet",
                    width,
                    InfoKind::Warn,
                    4,
                );
                push_wrapped(&mut out, note, width, InfoKind::Dim, 4);
            }
            if let RemoteState::Error(message) = connections {
                push_wrapped(&mut out, message, width, InfoKind::Error, 2);
            }
        }
    }
    out
}

/// Profile and settings. The path and admission reading are local facts;
/// settings come from the bounded read-only `settings.summary` reply, and
/// only when the wire has not reported them yet does the screen say
/// "not reported by Core yet".
pub fn profile_lines(
    width: usize,
    profile: Option<&Path>,
    status: &StatusState,
    settings: &SettingsState,
) -> Vec<InfoLine> {
    let width = width.max(16);
    let mut out = vec![
        InfoLine::new("ComGu-CLI · Profile and settings", InfoKind::Title),
        InfoLine::new(
            "Explicit v5 profile · plain CLI · local control wire",
            InfoKind::Subtitle,
        ),
        InfoLine::blank(),
        InfoLine::new("Profile", InfoKind::Section),
    ];
    push_wrapped(&mut out, "Path", width, InfoKind::Entry, 2);
    match profile {
        Some(path) => push_wrapped(
            &mut out,
            &inline_path(&path.to_string_lossy()),
            width,
            InfoKind::Body,
            4,
        ),
        None => push_wrapped(
            &mut out,
            "not set — press p to type or paste the v5 profile path",
            width,
            InfoKind::Warn,
            4,
        ),
    }
    push_wrapped(
        &mut out,
        "Admission (last status reading)",
        width,
        InfoKind::Entry,
        2,
    );
    match status {
        StatusState::Unknown => push_wrapped(
            &mut out,
            "Not checked yet; it refreshes while this view is open.",
            width,
            InfoKind::Dim,
            4,
        ),
        StatusState::NoProfile => {
            push_wrapped(&mut out, "No profile set.", width, InfoKind::Warn, 4)
        }
        StatusState::Running => push_wrapped(
            &mut out,
            "Admitted: the Core answered the authenticated status request.",
            width,
            InfoKind::Ok,
            4,
        ),
        StatusState::NotRunning(_) => push_wrapped(
            &mut out,
            "Admitted: the control endpoint was reached, but no Core owner answered.",
            width,
            InfoKind::Dim,
            4,
        ),
        StatusState::Error(message) => {
            push_wrapped(&mut out, "Last request failed:", width, InfoKind::Error, 4);
            push_wrapped(&mut out, message, width, InfoKind::Error, 4);
        }
    }
    push_wrapped(&mut out, "Settings", width, InfoKind::Entry, 2);
    match settings {
        RemoteState::Unknown => {
            push_wrapped(
                &mut out,
                "not reported by Core yet",
                width,
                InfoKind::Warn,
                4,
            );
            push_wrapped(
                &mut out,
                "Waiting for the Core to answer settings.summary; it refreshes while this view is open. Press p to change the profile path only.",
                width,
                InfoKind::Dim,
                4,
            );
        }
        RemoteState::Error(message) => {
            push_wrapped(
                &mut out,
                "not reported by Core yet",
                width,
                InfoKind::Warn,
                4,
            );
            push_wrapped(&mut out, message, width, InfoKind::Error, 4);
        }
        RemoteState::Reported(data) => {
            push_wrapped(
                &mut out,
                &format!("Profile (Core): {}", inline_path(&data.profile)),
                width,
                InfoKind::Body,
                4,
            );
            push_wrapped(
                &mut out,
                &format!("Admission: {}", inline(&data.admission)),
                width,
                InfoKind::Body,
                4,
            );
            push_wrapped(
                &mut out,
                &format!("Lease: {}", inline(&data.lease)),
                width,
                InfoKind::Body,
                4,
            );
            push_wrapped(&mut out, "Approved roots", width, InfoKind::Entry, 4);
            if data.approved_roots.is_empty() {
                push_wrapped(&mut out, "none registered", width, InfoKind::Dim, 6);
            } else {
                for root in &data.approved_roots {
                    push_wrapped(
                        &mut out,
                        &format!("{} → {}", inline(&root.alias), inline_path(&root.path)),
                        width,
                        InfoKind::Body,
                        6,
                    );
                }
            }
            push_wrapped(
                &mut out,
                &format!(
                    "Desktop backend: {}",
                    if data.desktop_backend {
                        "wired"
                    } else {
                        "not wired"
                    }
                ),
                width,
                InfoKind::Body,
                4,
            );
            push_wrapped(
                &mut out,
                &format!("Jobs: max_concurrent {}", data.max_concurrent_jobs),
                width,
                InfoKind::Body,
                4,
            );
            push_wrapped(
                &mut out,
                &format!(
                    "Exec: max_sessions {} · output_limit {} B",
                    data.exec_max_sessions, data.exec_output_limit
                ),
                width,
                InfoKind::Body,
                4,
            );
            push_wrapped(
                &mut out,
                &format!("Log limit: {} B", data.log_limit_bytes),
                width,
                InfoKind::Body,
                4,
            );
        }
    }
    out.push(InfoLine::blank());
    out.push(InfoLine::new(
        "Plain CLI (static reference)",
        InfoKind::Section,
    ));
    push_wrapped(
        &mut out,
        "comgu with no arguments on an interactive colour TTY opens this dashboard. comgu tui forces the dashboard; comgu --no-tui and non-TTY runs keep the plain CLI.",
        width,
        InfoKind::Body,
        2,
    );
    push_wrapped(&mut out, "Commands", width, InfoKind::Entry, 2);
    for command in [
        "version",
        "status --profile <path>",
        "start --profile <path>",
        "stop --profile <path>",
        "connect --profile <path>",
        "disconnect --profile <path>",
        "channels --profile <path>",
        "tools --profile <path>",
        "activity [list|show <id>] --profile <path>",
        "profile --profile <path>",
        "settings --profile <path>",
        "tui --profile <path>",
    ] {
        push_wrapped(&mut out, command, width, InfoKind::Body, 4);
    }
    push_wrapped(&mut out, "Flags", width, InfoKind::Entry, 2);
    for flag in ["--profile <path>", "--json", "--no-color", "--no-tui"] {
        push_wrapped(&mut out, flag, width, InfoKind::Body, 4);
    }
    push_wrapped(
        &mut out,
        "--json prints the machine-readable reply and never opens the dashboard; non-TTY bytes and exit codes are unchanged.",
        width,
        InfoKind::Dim,
        4,
    );
    out.push(InfoLine::blank());
    out.push(InfoLine::new(
        "Local control wire (current)",
        InfoKind::Section,
    ));
    push_wrapped(
        &mut out,
        "status · shutdown · connect · disconnect · activity.list · activity.detail · tools.state · connections.state · settings.summary",
        width,
        InfoKind::Body,
        2,
    );
    push_wrapped(
        &mut out,
        "Authenticated single-frame requests over the profile's private local endpoint (Unix control.sock; Windows named pipe).",
        width,
        InfoKind::Dim,
        2,
    );
    push_wrapped(
        &mut out,
        "tools.state, connections.state and settings.summary are bounded read-only replies; they never carry secrets, tokens, internal addresses or credentials.",
        width,
        InfoKind::Dim,
        2,
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detail() -> JobDetail {
        JobDetail {
            id: "job-7".to_owned(),
            kind: "exec".to_owned(),
            state: "succeeded".to_owned(),
            command: "echo hello".to_owned(),
            command_truncated: false,
            output: "hello\nworld\n".to_owned(),
            outcome_code: Some("succeeded".to_owned()),
        }
    }

    #[test]
    fn banner_constants_match_the_agreed_widths() {
        assert_eq!(text_width(BANNER_PILL_TOP), BANNER_PILL_WIDTH);
        assert_eq!(text_width(BANNER_PILL_BOTTOM), BANNER_PILL_WIDTH);
        let middle = format!("{BANNER_PILL_BEFORE_DOT}{BANNER_PILL_DOT}{BANNER_PILL_AFTER_DOT}");
        assert_eq!(text_width(&middle), BANNER_PILL_WIDTH);
        assert!(
            BANNER_WORDMARK
                .iter()
                .all(|line| text_width(line) <= BANNER_WORDMARK_WIDTH)
        );
        assert!(
            BANNER_WORDMARK
                .iter()
                .any(|line| text_width(line) == BANNER_WORDMARK_WIDTH)
        );
        assert_eq!(BANNER_WORDMARK.len(), 4);
    }

    #[test]
    fn control_characters_tabs_and_crlf_are_sanitised() {
        let raw = "a\r\nb\rc\td\x1b[31mred\x1b[0m\x07\u{202E}";
        let clean = sanitize_text(raw);
        assert_eq!(
            clean,
            "a\nb\nc    d\u{FFFD}[31mred\u{FFFD}[0m\u{FFFD}\u{FFFD}"
        );
        assert!(!clean.contains('\x1b'));
        assert!(!clean.contains('\x07'));
        assert!(!clean.contains('\t'));
        assert!(!clean.contains('\r'));
    }

    #[test]
    fn inline_collapses_whitespace_but_paths_keep_spaces() {
        assert_eq!(inline("  echo \n\t hello  "), "echo hello");
        assert_eq!(inline("a\x1b[31mb"), "a\u{FFFD}[31mb");
        assert_eq!(
            inline_path("  D:\\comgu5\\my profile\t "),
            "D:\\comgu5\\my profile"
        );
    }

    #[test]
    fn truncation_and_tail_fitting_respect_display_width() {
        assert_eq!(truncate_to_width("abcdef", 4), "abc…");
        assert_eq!(truncate_to_width("abc", 4), "abc");
        assert_eq!(truncate_to_width("abc", 0), "");
        assert_eq!(truncate_to_width("abc", 1), "…");
        assert_eq!(truncate_to_width("日本語", 5), "日本…");
        assert_eq!(fit_tail("abcdef", 4), "…def");
        assert_eq!(fit_tail("abc", 4), "abc");
        assert_eq!(fit_tail("日本語", 4), "…語");
    }

    #[test]
    fn wide_and_combining_characters_have_expected_widths() {
        assert_eq!(char_width('a'), 1);
        assert_eq!(char_width('日'), 2);
        assert_eq!(char_width('の'), 2);
        assert_eq!(char_width('\u{0E31}'), 0);
        assert_eq!(char_width('\u{0301}'), 0);
        assert_eq!(char_width('ก'), 1);
        assert_eq!(char_width('\u{200B}'), 0);
        assert_eq!(char_width('\x1b'), 0);
        assert_eq!(text_width("日本a"), 5);
    }

    #[test]
    fn wrap_lines_hard_wraps_and_preserves_blank_lines() {
        assert_eq!(
            wrap_lines("abcdef", 3),
            vec!["abc".to_owned(), "def".to_owned()]
        );
        assert_eq!(
            wrap_lines("ab\n\ncd", 5),
            vec!["ab".to_owned(), String::new(), "cd".to_owned()]
        );
        assert_eq!(wrap_lines("", 4), vec![String::new()]);
        assert_eq!(
            wrap_lines("日本語", 2),
            vec!["日".to_owned(), "本".to_owned(), "語".to_owned()]
        );
        assert_eq!(wrap_lines("a\tb", 10), vec!["a    b".to_owned()]);
    }

    #[test]
    fn detail_lines_show_command_and_output_with_placeholders_and_truncation() {
        let lines = detail_lines(&detail(), 30);
        let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "job-7 · exec · succeeded",
                "",
                "Command",
                "echo hello",
                "",
                "Output",
                "hello",
                "world",
                "",
            ]
        );
        assert_eq!(lines[0].kind, DetailKind::Header);
        assert_eq!(lines[2].kind, DetailKind::Section);
        assert_eq!(lines[3].kind, DetailKind::Body);

        let empty = JobDetail {
            command: "  ".to_owned(),
            command_truncated: true,
            output: String::new(),
            outcome_code: Some("failed".to_owned()),
            state: "failed".to_owned(),
            ..detail()
        };
        let texts: Vec<String> = detail_lines(&empty, 20)
            .into_iter()
            .map(|l| l.text)
            .collect();
        assert!(!texts.contains(&"job-7 · exec · failed · failed".to_owned()));
        assert!(texts.contains(&"Command (truncated)".to_owned()));
        assert!(texts.contains(&"(no command)".to_owned()));
        assert!(texts.contains(&"(no output)".to_owned()));

        let wrapped = detail_lines(&detail(), 10);
        assert!(wrapped.iter().all(|line| text_width(&line.text) <= 10));
        assert!(wrapped.iter().any(|line| line.text == "echo hello"));
    }

    #[test]
    fn detail_lines_never_emit_escape_sequences() {
        let hostile = JobDetail {
            command: "echo \x1b[2J".to_owned(),
            output: "\x1b]0;title\x07ok".to_owned(),
            ..detail()
        };
        let joined: String = detail_lines(&hostile, 40)
            .into_iter()
            .map(|line| line.text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!joined.contains('\x1b'));
        assert!(!joined.contains('\x07'));
        assert!(joined.contains("\u{FFFD}[2J"));
    }

    #[test]
    fn help_lines_cover_keys_mouse_and_profile_within_width() {
        for width in [40usize, 60, 100] {
            let lines = help_lines(width);
            assert!(
                lines
                    .iter()
                    .all(|line| text_width(&line.text) <= width.max(16))
            );
            let joined: String = lines
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            for needle in [
                "Keyboard and mouse reference",
                "Left click",
                "Right click",
                "Mouse wheel",
                "Ctrl+C",
                "activity.detail",
                "--profile <path>",
                "comgu tui",
                "--no-tui",
            ] {
                assert!(joined.contains(needle), "missing {needle} at width {width}");
            }
        }
        assert_eq!(help_lines(80)[0].kind, InfoKind::Title);
    }

    fn joined(lines: &[InfoLine]) -> String {
        lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn tools_lines_are_honest_about_live_state_and_list_the_documented_surface() {
        for width in [40usize, 60, 100] {
            let lines = tools_lines(width, &RemoteState::Unknown);
            assert!(
                lines
                    .iter()
                    .all(|line| text_width(&line.text) <= width.max(16))
            );
            let content = joined(&lines);
            for needle in [
                "Live tool surface",
                "not reported by Core yet",
                "Documented surface (static reference)",
                "read",
                "view_image",
                "find",
                "apply_patch",
                "exec_command",
                "write_stdin",
                "observe",
                "computer",
                "chat-on-steroids-gemini",
            ] {
                assert!(
                    content.contains(needle),
                    "missing {needle:?} at width {width}"
                );
            }
            let live_warn = lines
                .iter()
                .find(|line| line.text.trim() == "not reported by Core yet")
                .expect("live warning line");
            assert_eq!(live_warn.kind, InfoKind::Warn);
        }
    }

    #[test]
    fn channels_lines_show_live_core_reading_and_honest_channel_states() {
        let running = channels_lines(60, &StatusState::Running, &RemoteState::Unknown);
        let content = joined(&running);
        assert!(content.contains("Core running · Lease held · Storage not_opened"));
        for channel in [
            "ChatGPT · Core surface",
            "ChatGPT · Desktop surface",
            "Dotmai · client compatibility",
            "Gemini · combined gateway",
            "OpenAI tunnel (OAI)",
            "Tailscale",
            "zrok2",
        ] {
            assert!(content.contains(channel), "missing {channel}");
        }
        assert_eq!(
            running
                .iter()
                .filter(|line| line.text.trim() == "not reported by Core yet")
                .count(),
            7
        );
        assert!(running.iter().all(|line| text_width(&line.text) <= 60));

        let unavailable = joined(&channels_lines(
            60,
            &StatusState::NotRunning("No ComGu Core owns this profile.".to_owned()),
            &RemoteState::Unknown,
        ));
        assert!(unavailable.contains("Core not running"));
        assert!(unavailable.contains("No ComGu Core owns this profile."));

        let refused = joined(&channels_lines(
            60,
            &StatusState::Error("ComGu control token refused.".to_owned()),
            &RemoteState::Unknown,
        ));
        assert!(refused.contains("Core unavailable"));
        assert!(refused.contains("ComGu control token refused."));

        let no_profile = joined(&channels_lines(
            60,
            &StatusState::NoProfile,
            &RemoteState::Unknown,
        ));
        assert!(no_profile.contains("No profile set"));
    }

    #[test]
    fn profile_lines_show_path_admission_cli_reference_and_wire_methods() {
        let path = Path::new("/synthetic/comgu5");
        let running = profile_lines(60, Some(path), &StatusState::Running, &RemoteState::Unknown);
        let content = joined(&running);
        let flat = content.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("/synthetic/comgu5"));
        assert!(flat.contains("Admitted: the Core answered the authenticated status request."));
        assert!(content.contains("Settings"));
        assert!(content.contains("not reported by Core yet"));
        for command in [
            "version",
            "status --profile <path>",
            "start --profile <path>",
            "stop --profile <path>",
            "connect --profile <path>",
            "disconnect --profile <path>",
            "channels --profile <path>",
            "tools --profile <path>",
            "activity [list|show <id>] --profile <path>",
            "profile --profile <path>",
            "settings --profile <path>",
            "tui --profile <path>",
        ] {
            assert!(content.contains(command), "missing {command}");
        }
        for flag in ["--profile <path>", "--json", "--no-color", "--no-tui"] {
            assert!(content.contains(flag), "missing {flag}");
        }
        assert!(flat.contains(
            "status · shutdown · connect · disconnect · activity.list · activity.detail"
        ));
        assert!(running.iter().all(|line| text_width(&line.text) <= 60));

        let missing = joined(&profile_lines(
            60,
            None,
            &StatusState::NoProfile,
            &RemoteState::Unknown,
        ));
        assert!(missing.contains("not set"));
        assert!(missing.contains("No profile set."));

        let refused = joined(&profile_lines(
            60,
            Some(path),
            &StatusState::Error("ComGu profile location refused.".to_owned()),
            &RemoteState::Unknown,
        ));
        assert!(refused.contains("Last request failed:"));
        assert!(refused.contains("ComGu profile location refused."));
    }
}
