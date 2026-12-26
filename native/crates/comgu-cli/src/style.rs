//! Presentation for the CLI's human-facing output (ComGu-CLI theme).
//!
//! Rich output (hand-written ANSI SGR colour and a few text glyphs) is used
//! only when the stream is a terminal, `--no-color` is absent, `NO_COLOR` is
//! unset and `TERM` is not `dumb`. The colour depth follows the terminal:
//! 24-bit when `COLORTERM` is `truecolor`/`24bit`, then 256-colour when `TERM`
//! names a 256-colour terminal, then 16-colour. Every other path renders the
//! byte-stable plain contract that scripts and model consumers already rely on.
//!
//! The theme is designed for dark terminals and painted foreground-first:
//! teal accent `#1FC8A9`, near-white text `#F4F5F5`, dim grey `#8B949E` and
//! error red `#F2555A`. No background fills are emitted.

use comgu_local_control::activity::{ActivityJobDetail, ActivityListData};
use comgu_local_control::state::{ConnectionsStateData, SettingsSummaryData, ToolsStateData};
use std::env;
use std::ffi::OsStr;
use std::io::{self, IsTerminal};

const RESET: &str = "\x1b[0m";

const LABEL_WIDTH: usize = 7;
const COMMAND_WIDTH: usize = 10;
const FLAG_WIDTH: usize = 16;
const BADGE_WIDTH: usize = 24;

const WORDMARK: [&str; 4] = [
    "▄▀▀▀▄ ▄▀▀▀▄ █▄ ▄█ ▄▀▀▀▄ █   █   ▄▀▀▀▄ █     ▀█▀",
    "█     █   █ █ █ █ █ ▄▄▄ █   █   █     █      █",
    "█   ▄ █   █ █   █ █   █ █   █   █   ▄ █      █",
    " ▀▀▀   ▀▀▀  ▀   ▀  ▀▀▀   ▀▀▀     ▀▀▀  ▀▀▀▀▀ ▀▀▀",
];

/// Palette shared with the interactive dashboard (COMG-35).
pub const PALETTE_BRAND: (u8, u8, u8) = (0x1F, 0xC8, 0xA9);
pub const PALETTE_TITLE: (u8, u8, u8) = (0xF4, 0xF5, 0xF5);
pub const PALETTE_DIM: (u8, u8, u8) = (0x8B, 0x94, 0x9E);
pub const PALETTE_WARN: (u8, u8, u8) = (0xF5, 0xA5, 0x24);
pub const PALETTE_ERROR: (u8, u8, u8) = (0xF2, 0x55, 0x5A);

/// Welcome banner glyphs shared with the interactive dashboard: the rounded
/// pill (same 26-column layout as the usage banner) and the 4-line blocky
/// wordmark.
pub const BANNER_WORDMARK: [&str; 4] = WORDMARK;
pub const BANNER_PILL_TOP: &str = "╭────────────────────────╮";
pub const BANNER_PILL_BOTTOM: &str = "╰────────────────────────╯";
pub const BANNER_PILL_BEFORE_DOT: &str = "│ ";
pub const BANNER_PILL_AFTER_DOT: &str = " Welcome to ComGu-CLI │";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ColorDepth {
    Plain,
    Ansi16,
    Ansi256,
    TrueColor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tone {
    /// Bold teal `#1FC8A9`: the ComGu-CLI wordmark.
    Brand,
    /// Bold near-white `#F4F5F5`: titles and section headings.
    Title,
    /// Teal `#1FC8A9`: commands, flags and primary accents.
    Accent,
    /// Teal `#1FC8A9`: healthy state values and success glyphs.
    Ok,
    /// Near-white `#F4F5F5`: labels and body text.
    White,
    /// Grey `#8B949E`: secondary text, hints and unopened state.
    Dim,
    /// Amber `#F5A524`: disabled or not-configured states.
    Warn,
    /// Red `#F2555A`: error glyphs.
    Error,
}

/// Pure colour-depth decision for one output stream.
///
/// `Plain` whenever the stream is not a terminal, `--no-color` is passed,
/// `NO_COLOR` is present or `TERM` is `dumb`. Otherwise 24-bit for
/// `COLORTERM=truecolor|24bit`, 256-colour for `*256color` `TERM`, and
/// 16-colour as the final fallback.
pub fn depth(
    is_terminal: bool,
    no_color_flag: bool,
    no_color: Option<&OsStr>,
    term: Option<&OsStr>,
    colorterm: Option<&OsStr>,
) -> ColorDepth {
    if !is_terminal || no_color_flag || no_color.is_some() {
        return ColorDepth::Plain;
    }
    let term = term.and_then(OsStr::to_str);
    if term.is_some_and(|value| value.eq_ignore_ascii_case("dumb")) {
        return ColorDepth::Plain;
    }
    let colorterm = colorterm.and_then(OsStr::to_str);
    if colorterm.is_some_and(|value| {
        value.eq_ignore_ascii_case("truecolor") || value.eq_ignore_ascii_case("24bit")
    }) {
        return ColorDepth::TrueColor;
    }
    if term.is_some_and(|value| value.to_ascii_lowercase().contains("256color")) {
        return ColorDepth::Ansi256;
    }
    ColorDepth::Ansi16
}

fn detected(is_terminal: bool, no_color_flag: bool) -> ColorDepth {
    if !is_terminal || no_color_flag {
        return ColorDepth::Plain;
    }
    depth(
        true,
        false,
        env::var_os("NO_COLOR").as_deref(),
        env::var_os("TERM").as_deref(),
        env::var_os("COLORTERM").as_deref(),
    )
}

pub fn stdout_depth(no_color_flag: bool) -> ColorDepth {
    detected(io::stdout().is_terminal(), no_color_flag)
}

pub fn stderr_depth(no_color_flag: bool) -> ColorDepth {
    detected(io::stderr().is_terminal(), no_color_flag)
}

fn sgr(depth: ColorDepth, tone: Tone) -> Option<&'static str> {
    match (depth, tone) {
        (ColorDepth::Plain, _) => None,
        (ColorDepth::TrueColor, Tone::Brand) => Some("1;38;2;31;200;169"),
        (ColorDepth::Ansi256, Tone::Brand) => Some("1;38;5;43"),
        (ColorDepth::Ansi16, Tone::Brand) => Some("1;36"),
        (ColorDepth::TrueColor, Tone::Title) => Some("1;38;2;244;245;245"),
        (ColorDepth::Ansi256, Tone::Title) => Some("1;38;5;255"),
        (ColorDepth::Ansi16, Tone::Title) => Some("1;97"),
        (ColorDepth::TrueColor, Tone::Accent) => Some("38;2;31;200;169"),
        (ColorDepth::Ansi256, Tone::Accent) => Some("38;5;43"),
        (ColorDepth::Ansi16, Tone::Accent) => Some("36"),
        (ColorDepth::TrueColor, Tone::Ok) => Some("38;2;31;200;169"),
        (ColorDepth::Ansi256, Tone::Ok) => Some("38;5;43"),
        (ColorDepth::Ansi16, Tone::Ok) => Some("32"),
        (ColorDepth::TrueColor, Tone::White) => Some("38;2;244;245;245"),
        (ColorDepth::Ansi256, Tone::White) => Some("38;5;255"),
        (ColorDepth::Ansi16, Tone::White) => Some("97"),
        (ColorDepth::TrueColor, Tone::Dim) => Some("38;2;139;148;158"),
        (ColorDepth::Ansi256, Tone::Dim) => Some("38;5;245"),
        (ColorDepth::Ansi16, Tone::Dim) => Some("2"),
        (ColorDepth::TrueColor, Tone::Warn) => Some("38;2;245;165;36"),
        (ColorDepth::Ansi256, Tone::Warn) => Some("38;5;214"),
        (ColorDepth::Ansi16, Tone::Warn) => Some("33"),
        (ColorDepth::TrueColor, Tone::Error) => Some("38;2;242;85;90"),
        (ColorDepth::Ansi256, Tone::Error) => Some("38;5;203"),
        (ColorDepth::Ansi16, Tone::Error) => Some("91"),
    }
}

fn paint(depth: ColorDepth, tone: Tone, text: &str) -> String {
    match sgr(depth, tone) {
        Some(params) => format!("\x1b[{params}m{text}{RESET}"),
        None => text.to_owned(),
    }
}

fn pad(text: &str, width: usize) -> String {
    format!("{text:<width$}")
}

pub fn version(depth: ColorDepth) -> String {
    let version = env!("CARGO_PKG_VERSION");
    match depth {
        ColorDepth::Plain => format!("{version}\n"),
        _ => format!(
            "{} {}\n",
            paint(depth, Tone::Brand, "ComGu-CLI"),
            paint(depth, Tone::White, version)
        ),
    }
}

pub fn status(depth: ColorDepth) -> String {
    match depth {
        ColorDepth::Plain => "ComGu Core: running\nLease: held\nStorage: not_opened\n".to_owned(),
        _ => {
            let mut out = String::new();
            out.push_str(&format!(
                "{} {} {}\n",
                paint(depth, Tone::Brand, "ComGu-CLI"),
                paint(depth, Tone::Dim, "·"),
                paint(depth, Tone::Title, "Core status")
            ));
            out.push_str(&format!(
                "  {} {} {}\n",
                paint(depth, Tone::Ok, "●"),
                paint(depth, Tone::White, &pad("Core", LABEL_WIDTH)),
                paint(depth, Tone::Ok, "running")
            ));
            out.push_str(&format!(
                "  {} {} {}\n",
                paint(depth, Tone::Ok, "●"),
                paint(depth, Tone::White, &pad("Lease", LABEL_WIDTH)),
                paint(depth, Tone::Ok, "held")
            ));
            out.push_str(&format!(
                "  {} {} {} {}\n",
                paint(depth, Tone::Dim, "●"),
                paint(depth, Tone::White, &pad("Storage", LABEL_WIDTH)),
                paint(depth, Tone::Dim, "not_opened"),
                paint(depth, Tone::Dim, "(not opened yet)")
            ));
            out.push_str(&format!(
                "  {}\n",
                paint(depth, Tone::Dim, "│ --json for scripts")
            ));
            out
        }
    }
}

pub fn stop_requested(depth: ColorDepth) -> String {
    match depth {
        ColorDepth::Plain => "Stop requested.\n".to_owned(),
        _ => format!(
            "{} {}\n",
            paint(depth, Tone::Ok, "✓"),
            paint(depth, Tone::White, "Stop requested.")
        ),
    }
}

pub fn activity_usage(depth: ColorDepth) -> String {
    let line = "Usage: comgu activity [list|show <id>] [--profile <path>] [--json]";
    match depth {
        ColorDepth::Plain => format!("{line}\n"),
        _ => format!(
            "{} {}\n",
            paint(depth, Tone::Error, "✗"),
            paint(depth, Tone::White, line)
        ),
    }
}

fn header(depth: ColorDepth, title: &str) -> String {
    format!(
        "{} {} {}\n",
        paint(depth, Tone::Brand, "ComGu-CLI"),
        paint(depth, Tone::Dim, "·"),
        paint(depth, Tone::Title, title)
    )
}

fn clean(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

fn clean_output(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch == '\n' || ch == '\t' || !ch.is_control() {
                ch
            } else {
                ' '
            }
        })
        .collect()
}

fn on_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

fn grant_lists(grants: &comgu_local_control::state::CapabilityGrants) -> (String, String) {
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

pub fn tools(depth: ColorDepth, data: &ToolsStateData) -> String {
    if depth == ColorDepth::Plain {
        let mut out = String::new();
        for surface in &data.surfaces {
            out.push_str(&format!(
                "Surface: {} ({})\n",
                clean(&surface.surface),
                clean(&surface.server_name)
            ));
            if surface.tools.is_empty() {
                out.push_str("  no tools exposed yet\n");
            } else {
                for tool in &surface.tools {
                    let state = if tool.live { "live" } else { "disabled" };
                    out.push_str(&format!("  {}: {state}\n", clean(&tool.name)));
                }
            }
            let (granted, not_granted) = grant_lists(&surface.capabilities);
            out.push_str(&format!("  grants: {granted}\n"));
            if !not_granted.is_empty() {
                out.push_str(&format!("  not granted: {not_granted}\n"));
            }
        }
        return out;
    }
    let mut out = header(depth, "Tools");
    for surface in &data.surfaces {
        out.push_str(&format!(
            "  {} {} {}\n",
            paint(depth, Tone::White, &clean(&surface.surface)),
            paint(depth, Tone::Dim, "·"),
            paint(depth, Tone::Dim, &clean(&surface.server_name))
        ));
        if surface.tools.is_empty() {
            out.push_str(&format!(
                "    {}\n",
                paint(depth, Tone::Dim, "no tools exposed yet")
            ));
        } else {
            for tool in &surface.tools {
                let (state, tone) = if tool.live {
                    ("live", Tone::Ok)
                } else {
                    ("disabled", Tone::Warn)
                };
                out.push_str(&format!(
                    "    {} {} {}\n",
                    paint(depth, Tone::White, &clean(&tool.name)),
                    paint(depth, Tone::Dim, "·"),
                    paint(depth, tone, state)
                ));
            }
        }
        let (granted, not_granted) = grant_lists(&surface.capabilities);
        out.push_str(&format!(
            "    {} {}\n",
            paint(depth, Tone::Dim, "Grants:"),
            paint(depth, Tone::White, &granted)
        ));
        if !not_granted.is_empty() {
            out.push_str(&format!(
                "    {} {}\n",
                paint(depth, Tone::Dim, "Not granted:"),
                paint(depth, Tone::Dim, &not_granted)
            ));
        }
    }
    out
}

pub fn channels(depth: ColorDepth, data: &ConnectionsStateData) -> String {
    if depth == ColorDepth::Plain {
        let mut out = String::new();
        for channel in &data.channels {
            let detail = clean(&channel.detail);
            if detail.is_empty() {
                out.push_str(&format!("{}: {}\n", clean(&channel.channel), channel.state));
            } else {
                out.push_str(&format!(
                    "{}: {} - {detail}\n",
                    clean(&channel.channel),
                    channel.state
                ));
            }
        }
        return out;
    }
    let mut out = header(depth, "Channels");
    for channel in &data.channels {
        let tone = match channel.state.as_str() {
            "listening" | "running" => Tone::Ok,
            "refused" => Tone::Error,
            "stopped" => Tone::Dim,
            _ => Tone::Warn,
        };
        out.push_str(&format!(
            "  {} {} {}\n",
            paint(depth, Tone::White, &clean(&channel.channel)),
            paint(depth, Tone::Dim, "·"),
            paint(depth, tone, &channel.state)
        ));
        let detail = clean(&channel.detail);
        if !detail.is_empty() {
            out.push_str(&format!("    {}\n", paint(depth, Tone::Dim, &detail)));
        }
    }
    out
}

fn job_state_tone(state: &str) -> Tone {
    match state {
        "succeeded" | "running" => Tone::Ok,
        "failed" => Tone::Error,
        "interrupted" | "timed_out" | "cancelled" => Tone::Warn,
        _ => Tone::Dim,
    }
}

pub fn activity_list(depth: ColorDepth, data: &ActivityListData) -> String {
    if depth == ColorDepth::Plain {
        if data.running.is_empty() && data.history.is_empty() {
            return "No jobs.\n".to_owned();
        }
        let mut out = String::new();
        for (title, jobs) in [("Running", &data.running), ("History", &data.history)] {
            if jobs.is_empty() {
                continue;
            }
            out.push_str(&format!("{title}:\n"));
            for job in jobs {
                let preview = clean(&job.preview);
                if preview.is_empty() {
                    out.push_str(&format!("  {}: {}\n", clean(&job.id), job.state));
                } else {
                    out.push_str(&format!(
                        "  {}: {} - {preview}\n",
                        clean(&job.id),
                        job.state
                    ));
                }
            }
        }
        if data.truncated {
            out.push_str("... more jobs not shown\n");
        }
        return out;
    }
    let mut out = header(depth, "Activity");
    if data.running.is_empty() && data.history.is_empty() {
        out.push_str(&format!("  {}\n", paint(depth, Tone::Dim, "No jobs.")));
    }
    for (title, jobs) in [("Running", &data.running), ("History", &data.history)] {
        if jobs.is_empty() {
            continue;
        }
        out.push_str(&format!(
            "  {}\n",
            paint(depth, Tone::Title, &format!("{title} ({})", jobs.len()))
        ));
        for job in jobs {
            out.push_str(&format!(
                "    {} {} {} {} {}\n",
                paint(depth, Tone::White, &clean(&job.id)),
                paint(depth, Tone::Dim, "·"),
                paint(depth, job_state_tone(&job.state), &job.state),
                paint(depth, Tone::Dim, "·"),
                paint(depth, Tone::White, &clean(&job.preview))
            ));
        }
    }
    if data.truncated {
        out.push_str(&format!(
            "  {}\n",
            paint(depth, Tone::Dim, "... more jobs not shown")
        ));
    }
    out
}

pub fn activity_detail(depth: ColorDepth, detail: &ActivityJobDetail) -> String {
    let command = clean(&detail.command);
    let command = if detail.command_truncated {
        format!("{command} (truncated)")
    } else {
        command
    };
    let output = clean_output(&detail.output);
    if depth == ColorDepth::Plain {
        let mut out = String::new();
        out.push_str(&format!("Job: {}\n", clean(&detail.id)));
        out.push_str(&format!("Kind: {}\n", clean(&detail.kind)));
        out.push_str(&format!("State: {}\n", detail.state));
        if let Some(code) = &detail.outcome_code {
            out.push_str(&format!("Outcome: {}\n", clean(code)));
        }
        out.push_str(&format!("Command: {command}\n"));
        out.push_str("Output:\n");
        out.push_str(&output);
        if !output.is_empty() && !output.ends_with('\n') {
            out.push('\n');
        }
        return out;
    }
    let mut out = header(depth, &format!("Job {}", clean(&detail.id)));
    let row = |label: &str, value: &str, tone: Tone| {
        format!(
            "  {} {} {}\n",
            paint(depth, Tone::Dim, &pad(label, 8)),
            paint(depth, Tone::Dim, "·"),
            paint(depth, tone, value)
        )
    };
    out.push_str(&row("Kind", &clean(&detail.kind), Tone::White));
    out.push_str(&row("State", &detail.state, job_state_tone(&detail.state)));
    if let Some(code) = &detail.outcome_code {
        out.push_str(&row("Outcome", &clean(code), Tone::White));
    }
    out.push_str(&row("Command", &command, Tone::White));
    out.push_str(&format!(
        "  {} {}\n",
        paint(depth, Tone::Dim, &pad("Output", 8)),
        paint(depth, Tone::Dim, "·")
    ));
    out.push_str(&output);
    if !output.is_empty() && !output.ends_with('\n') {
        out.push('\n');
    }
    out
}

pub fn profile(depth: ColorDepth, data: &SettingsSummaryData) -> String {
    if depth == ColorDepth::Plain {
        let mut out = String::new();
        out.push_str(&format!("Profile: {}\n", clean(&data.profile)));
        out.push_str(&format!("Admission: {}\n", clean(&data.admission)));
        out.push_str(&format!("Lease: {}\n", clean(&data.lease)));
        out.push_str(&format!("Read-only: {}\n", on_off(data.read_only)));
        out.push_str(&format!(
            "Desktop backend: {}\n",
            on_off(data.desktop_backend)
        ));
        out.push_str(&format!(
            "Max concurrent jobs: {}\n",
            data.max_concurrent_jobs
        ));
        out.push_str(&format!("Exec max sessions: {}\n", data.exec_max_sessions));
        out.push_str(&format!("Exec output limit: {}\n", data.exec_output_limit));
        out.push_str(&format!("Log limit bytes: {}\n", data.log_limit_bytes));
        if data.approved_roots.is_empty() {
            out.push_str("Approved roots: none\n");
        } else {
            out.push_str("Approved roots:\n");
            for root in &data.approved_roots {
                out.push_str(&format!(
                    "  {}: {}\n",
                    clean(&root.alias),
                    clean(&root.path)
                ));
            }
        }
        out.push_str("Connections:\n");
        for (name, enabled) in [
            ("gemini_gateway", data.connections.gemini_gateway),
            ("tailscale", data.connections.tailscale),
            ("zrok2", data.connections.zrok2),
            ("openai_tunnel", data.connections.openai_tunnel),
        ] {
            out.push_str(&format!("  {name}: {}\n", on_off(enabled)));
        }
        return out;
    }
    let mut out = header(depth, "Profile and settings");
    let row = |label: &str, value: &str, tone: Tone| {
        format!(
            "  {} {} {}\n",
            paint(depth, Tone::Dim, &pad(label, 20)),
            paint(depth, Tone::Dim, "·"),
            paint(depth, tone, value)
        )
    };
    out.push_str(&row("Profile", &clean(&data.profile), Tone::White));
    out.push_str(&row("Admission", &clean(&data.admission), Tone::Ok));
    out.push_str(&row("Lease", &clean(&data.lease), Tone::Ok));
    out.push_str(&row(
        "Read-only",
        on_off(data.read_only),
        if data.read_only { Tone::Warn } else { Tone::Ok },
    ));
    out.push_str(&row(
        "Desktop backend",
        on_off(data.desktop_backend),
        if data.desktop_backend {
            Tone::Ok
        } else {
            Tone::Dim
        },
    ));
    out.push_str(&row(
        "Max concurrent jobs",
        &data.max_concurrent_jobs.to_string(),
        Tone::White,
    ));
    out.push_str(&row(
        "Exec max sessions",
        &data.exec_max_sessions.to_string(),
        Tone::White,
    ));
    out.push_str(&row(
        "Exec output limit",
        &data.exec_output_limit.to_string(),
        Tone::White,
    ));
    out.push_str(&row(
        "Log limit bytes",
        &data.log_limit_bytes.to_string(),
        Tone::White,
    ));
    if data.approved_roots.is_empty() {
        out.push_str(&row("Approved roots", "none", Tone::Dim));
    } else {
        out.push_str(&format!(
            "  {}\n",
            paint(
                depth,
                Tone::Title,
                &format!("Approved roots ({})", data.approved_roots.len())
            )
        ));
        for root in &data.approved_roots {
            out.push_str(&format!(
                "    {} {} {}\n",
                paint(depth, Tone::White, &clean(&root.alias)),
                paint(depth, Tone::Dim, "·"),
                paint(depth, Tone::Dim, &clean(&root.path))
            ));
        }
    }
    out.push_str(&format!("  {}\n", paint(depth, Tone::Title, "Connections")));
    for (name, enabled) in [
        ("gemini_gateway", data.connections.gemini_gateway),
        ("tailscale", data.connections.tailscale),
        ("zrok2", data.connections.zrok2),
        ("openai_tunnel", data.connections.openai_tunnel),
    ] {
        out.push_str(&format!(
            "    {} {} {}\n",
            paint(depth, Tone::White, name),
            paint(depth, Tone::Dim, "·"),
            paint(
                depth,
                if enabled { Tone::Ok } else { Tone::Dim },
                on_off(enabled)
            )
        ));
    }
    out
}

pub fn error(depth: ColorDepth, message: &str) -> String {
    match depth {
        ColorDepth::Plain => format!("{message}\n"),
        _ => format!(
            "{} {}\n",
            paint(depth, Tone::Error, "✗"),
            paint(depth, Tone::White, message)
        ),
    }
}

pub fn profile_usage(depth: ColorDepth) -> String {
    match depth {
        ColorDepth::Plain => "Usage: --profile <path>\n".to_owned(),
        _ => format!(
            "{} {}\n",
            paint(depth, Tone::Error, "✗"),
            paint(depth, Tone::White, "Usage: --profile <path>")
        ),
    }
}

fn banner(depth: ColorDepth) -> String {
    let rule = "─".repeat(BADGE_WIDTH);
    let dot = paint(depth, Tone::Accent, "●");
    let text = paint(depth, Tone::Dim, "Welcome to ComGu-CLI");
    let mut out = String::new();
    out.push_str(&paint(depth, Tone::Dim, &format!("╭{rule}╮")));
    out.push('\n');
    out.push_str(&format!(
        "{} {dot} {text} {}\n",
        paint(depth, Tone::Dim, "│"),
        paint(depth, Tone::Dim, "│")
    ));
    out.push_str(&paint(depth, Tone::Dim, &format!("╰{rule}╯")));
    out.push_str("\n\n");
    for line in WORDMARK {
        out.push_str(&paint(depth, Tone::Brand, line));
        out.push('\n');
    }
    out.push('\n');
    out
}

/// Explicit help is successful plain stdout (including when --json is present),
/// matching the v4 help contract. Bad invocations still use the compact usage
/// error on stderr. No profile, local connection or terminal is needed.
pub fn help_text() -> String {
    let mut text = usage(ColorDepth::Plain);
    text.push_str(concat!(
        "\nCommands:\n",
        "  help, --help, -h    Show this help without starting Core.\n",
        "  version, --version, -v    Print the CLI version.\n",
        "  status            Inspect the authenticated local Core.\n",
        "  start             Start the Core owner (Linux/Unix; not Windows).\n",
        "  stop              Request shutdown of the running owner.\n",
        "  channels          Show bounded per-channel connection state.\n",
        "  tools             Show the MCP tool surface and its current grants.\n",
        "  activity [list | show <id>]    Inspect bounded job history.\n",
        "  profile, settings    Inspect the admitted Core settings summary.\n",
        "  doctor            Read-only diagnostics for a running Core.\n",
        "  roots [list]      List approved roots from the Core settings summary.\n",
        "  setup [--root <path>]   Prepare a private native profile offline (Linux).\n",
        "  roots add <path> | remove <alias>   Change approved folders offline (Linux).\n",
        "  permissions [<name|read-only> on|off]   Live grants or offline edit (Linux).\n",
        "  connect|disconnect <provider>   Save existing provider enablement offline (Linux).\n",
        "  machine [show]    Inspect the reported native profile, not machine identity.\n",
        "  service status   Inspect the live owner, not an OS service manager.\n",
        "  tui, dashboard    Open the dashboard on an interactive terminal.\n",
        "\nOptions:\n",
        "  --profile <path>  Explicit v5 profile path (required for runtime commands).\n",
        "  --json            Machine-readable output for inspection commands.\n",
        "  --no-color        Disable terminal colour.\n",
        "  --no-tui          Disable the dashboard.\n",
        "\nNotes:\n",
        "  Windows: start the installed Desktop, then use the same v5 profile path.\n",
        "  The inspection commands require a running, authenticated Core.\n",
        "  doctor reports machine identity, credential health and live desktop tests as NOT_RUN.\n",
        "  Linux offline edits require an exclusive profile lease, never start Core, and\n",
        "  connect/disconnect saves provider intent only; it does not connect to a service.\n",
        "  Providers: openai_tunnel, tailscale, zrok2 (already configured for connect).\n",
        "  Windows: use Desktop settings/setup for owner configuration.\n",
        "  Legacy service management, machine rename/clone, logs and doctor --repair-ownership\n",
        "  are not native CLI commands; activity is job\n",
        "  history, not a raw log export.\n",
    ));
    text
}

pub fn usage(depth: ColorDepth) -> String {
    match depth {
        ColorDepth::Plain => {
            "Usage: comgu <help|version|status|start|stop|channels|tools|activity|profile|settings|doctor|roots|setup|permissions|machine|service|connect|disconnect|tui|dashboard> [--profile <path>] [--json]\n".to_owned()
        }
        _ => {
            let mut out = banner(depth);
            out.push_str(&format!(
                "{} {} {}\n",
                paint(depth, Tone::Brand, "ComGu-CLI"),
                paint(depth, Tone::Dim, "·"),
                paint(depth, Tone::Title, "Usage")
            ));
            out.push_str(&format!(
                "  {} {}\n\n",
                paint(depth, Tone::Accent, "comgu"),
                paint(
                    depth,
                    Tone::White,
                    "<command> [--profile <path>] [--json] [--no-color]"
                )
            ));
            out.push_str(&format!("{}\n", paint(depth, Tone::Title, "Commands")));
            for (name, about) in [
                ("help", "Show supported native commands and limits"),
                ("version", "Print the CLI version"),
                ("status", "Show Core status for a profile"),
                ("start", "Start Core for a profile"),
                ("stop", "Ask Core to stop"),
                ("channels", "Show channel connection state"),
                ("tools", "Show the MCP tool surface"),
                ("activity", "List jobs or show one job (show <id>)"),
                ("profile", "Show profile and settings summary"),
                ("settings", "Show profile and settings summary"),
                ("doctor", "Read-only diagnostics for a running Core"),
                ("roots", "List approved roots (list)"),
                ("tui", "Open the interactive dashboard"),
                ("dashboard", "Alias for tui"),
            ] {
                out.push_str(&format!(
                    "  {}  {}\n",
                    paint(depth, Tone::Accent, &pad(name, COMMAND_WIDTH)),
                    paint(depth, Tone::White, about)
                ));
            }
            out.push_str(&format!("\n{}\n", paint(depth, Tone::Title, "Flags")));
            for (flag, about) in [
                (
                    "--profile <path>",
                    "Explicit v5 profile path (required for runtime commands)",
                ),
                ("--json", "Machine-readable output"),
                ("--no-color", "Disable colour and symbols"),
            ] {
                out.push_str(&format!(
                    "  {}  {}\n",
                    paint(depth, Tone::Accent, &pad(flag, FLAG_WIDTH)),
                    paint(depth, Tone::White, about)
                ));
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RICH: [ColorDepth; 3] = [
        ColorDepth::Ansi16,
        ColorDepth::Ansi256,
        ColorDepth::TrueColor,
    ];

    fn strip_sgr(text: &str) -> String {
        let mut out = String::new();
        let mut chars = text.chars();
        while let Some(ch) = chars.next() {
            if ch == '\x1b' {
                assert_eq!(chars.next(), Some('['), "only CSI sequences are emitted");
                let mut terminated = false;
                for next in chars.by_ref() {
                    if next == 'm' {
                        terminated = true;
                        break;
                    }
                    assert!(
                        next.is_ascii_digit() || next == ';',
                        "only SGR codes: {next:?}"
                    );
                }
                assert!(terminated, "unterminated escape sequence");
            } else {
                out.push(ch);
            }
        }
        out
    }

    fn visible_status() -> &'static str {
        concat!(
            "ComGu-CLI · Core status\n",
            "  ● Core    running\n",
            "  ● Lease   held\n",
            "  ● Storage not_opened (not opened yet)\n",
            "  │ --json for scripts\n",
        )
    }

    fn visible_usage() -> String {
        let mut out = String::new();
        out.push_str(&format!("╭{}╮\n", "─".repeat(BADGE_WIDTH)));
        out.push_str("│ ● Welcome to ComGu-CLI │\n");
        out.push_str(&format!("╰{}╯\n\n", "─".repeat(BADGE_WIDTH)));
        for line in WORDMARK {
            out.push_str(line);
            out.push('\n');
        }
        out.push('\n');
        out.push_str(concat!(
            "ComGu-CLI · Usage\n",
            "  comgu <command> [--profile <path>] [--json] [--no-color]\n",
            "\n",
            "Commands\n",
            "  help        Show supported native commands and limits\n",
            "  version     Print the CLI version\n",
            "  status      Show Core status for a profile\n",
            "  start       Start Core for a profile\n",
            "  stop        Ask Core to stop\n",
            "  channels    Show channel connection state\n",
            "  tools       Show the MCP tool surface\n",
            "  activity    List jobs or show one job (show <id>)\n",
            "  profile     Show profile and settings summary\n",
            "  settings    Show profile and settings summary\n",
            "  doctor      Read-only diagnostics for a running Core\n",
            "  roots       List approved roots (list)\n",
            "  tui         Open the interactive dashboard\n",
            "  dashboard   Alias for tui\n",
            "\n",
            "Flags\n",
            "  --profile <path>  Explicit v5 profile path (required for runtime commands)\n",
            "  --json            Machine-readable output\n",
            "  --no-color        Disable colour and symbols\n",
        ));
        out
    }

    #[test]
    fn depth_requires_a_terminal_without_colour_opt_out() {
        let truecolor = Some(OsStr::new("truecolor"));
        assert_eq!(depth(true, false, None, None, None), ColorDepth::Ansi16);
        assert_eq!(
            depth(true, false, None, Some(OsStr::new("xterm")), None),
            ColorDepth::Ansi16
        );
        assert_eq!(
            depth(
                true,
                false,
                None,
                Some(OsStr::new("xterm-256color")),
                Some(OsStr::new("yes"))
            ),
            ColorDepth::Ansi256
        );
        assert_eq!(
            depth(true, false, None, Some(OsStr::new("xterm")), truecolor),
            ColorDepth::TrueColor
        );
        assert_eq!(
            depth(true, false, None, None, Some(OsStr::new("24bit"))),
            ColorDepth::TrueColor
        );
        assert_eq!(
            depth(true, false, None, None, Some(OsStr::new("TRUECOLOR"))),
            ColorDepth::TrueColor
        );
        assert_eq!(
            depth(
                false,
                false,
                None,
                Some(OsStr::new("xterm")),
                Some(OsStr::new("truecolor"))
            ),
            ColorDepth::Plain
        );
        assert_eq!(
            depth(
                true,
                true,
                None,
                Some(OsStr::new("xterm")),
                Some(OsStr::new("truecolor"))
            ),
            ColorDepth::Plain
        );
        assert_eq!(
            depth(
                true,
                false,
                Some(OsStr::new("1")),
                Some(OsStr::new("xterm")),
                Some(OsStr::new("truecolor"))
            ),
            ColorDepth::Plain
        );
        assert_eq!(
            depth(
                true,
                false,
                Some(OsStr::new("")),
                Some(OsStr::new("xterm")),
                Some(OsStr::new("truecolor"))
            ),
            ColorDepth::Plain
        );
        assert_eq!(
            depth(
                true,
                false,
                None,
                Some(OsStr::new("dumb")),
                Some(OsStr::new("truecolor"))
            ),
            ColorDepth::Plain
        );
        assert_eq!(
            depth(
                true,
                false,
                None,
                Some(OsStr::new("DUMB")),
                Some(OsStr::new("truecolor"))
            ),
            ColorDepth::Plain
        );
        assert_eq!(
            depth(
                false,
                true,
                Some(OsStr::new("1")),
                Some(OsStr::new("dumb")),
                Some(OsStr::new("yes"))
            ),
            ColorDepth::Plain
        );
    }

    #[test]
    fn plain_renders_match_the_legacy_bytes() {
        assert_eq!(
            version(ColorDepth::Plain),
            concat!(env!("CARGO_PKG_VERSION"), "\n")
        );
        assert_eq!(
            status(ColorDepth::Plain),
            "ComGu Core: running\nLease: held\nStorage: not_opened\n"
        );
        assert_eq!(stop_requested(ColorDepth::Plain), "Stop requested.\n");
        assert_eq!(
            error(ColorDepth::Plain, "No ComGu Core owns this profile."),
            "No ComGu Core owns this profile.\n"
        );
        assert_eq!(
            profile_usage(ColorDepth::Plain),
            "Usage: --profile <path>\n"
        );
        assert_eq!(
            usage(ColorDepth::Plain),
            "Usage: comgu <help|version|status|start|stop|channels|tools|activity|profile|settings|doctor|roots|setup|permissions|machine|service|connect|disconnect|tui|dashboard> [--profile <path>] [--json]\n"
        );
        let plain = [
            version(ColorDepth::Plain),
            status(ColorDepth::Plain),
            stop_requested(ColorDepth::Plain),
            error(ColorDepth::Plain, "ComGu control token refused."),
            profile_usage(ColorDepth::Plain),
            usage(ColorDepth::Plain),
        ];
        for rendered in plain {
            assert!(!rendered.contains('\x1b'), "{rendered:?}");
        }
    }

    #[test]
    fn rich_visible_text_is_identical_across_colour_depths() {
        for depth in RICH {
            assert_eq!(
                strip_sgr(&version(depth)),
                format!("ComGu-CLI {}\n", env!("CARGO_PKG_VERSION"))
            );
            assert_eq!(strip_sgr(&status(depth)), visible_status());
            assert_eq!(strip_sgr(&stop_requested(depth)), "✓ Stop requested.\n");
            assert_eq!(
                strip_sgr(&error(depth, "No ComGu Core owns this profile.")),
                "✗ No ComGu Core owns this profile.\n"
            );
            assert_eq!(
                strip_sgr(&profile_usage(depth)),
                "✗ Usage: --profile <path>\n"
            );
            assert_eq!(strip_sgr(&usage(depth)), visible_usage());
        }
    }

    #[test]
    fn truecolor_renders_use_the_comgu_palette() {
        let version = version(ColorDepth::TrueColor);
        assert_eq!(
            version,
            format!(
                "\x1b[1;38;2;31;200;169mComGu-CLI\x1b[0m \x1b[38;2;244;245;245m{}\x1b[0m\n",
                env!("CARGO_PKG_VERSION")
            )
        );
        assert_eq!(
            status(ColorDepth::TrueColor),
            concat!(
                "\x1b[1;38;2;31;200;169mComGu-CLI\x1b[0m \x1b[38;2;139;148;158m·\x1b[0m \x1b[1;38;2;244;245;245mCore status\x1b[0m\n",
                "  \x1b[38;2;31;200;169m●\x1b[0m \x1b[38;2;244;245;245mCore   \x1b[0m \x1b[38;2;31;200;169mrunning\x1b[0m\n",
                "  \x1b[38;2;31;200;169m●\x1b[0m \x1b[38;2;244;245;245mLease  \x1b[0m \x1b[38;2;31;200;169mheld\x1b[0m\n",
                "  \x1b[38;2;139;148;158m●\x1b[0m \x1b[38;2;244;245;245mStorage\x1b[0m \x1b[38;2;139;148;158mnot_opened\x1b[0m \x1b[38;2;139;148;158m(not opened yet)\x1b[0m\n",
                "  \x1b[38;2;139;148;158m│ --json for scripts\x1b[0m\n",
            )
        );
        assert_eq!(
            stop_requested(ColorDepth::TrueColor),
            "\x1b[38;2;31;200;169m✓\x1b[0m \x1b[38;2;244;245;245mStop requested.\x1b[0m\n"
        );
        assert_eq!(
            error(ColorDepth::TrueColor, "ComGu control token refused."),
            "\x1b[38;2;242;85;90m✗\x1b[0m \x1b[38;2;244;245;245mComGu control token refused.\x1b[0m\n"
        );
        assert_eq!(
            profile_usage(ColorDepth::TrueColor),
            "\x1b[38;2;242;85;90m✗\x1b[0m \x1b[38;2;244;245;245mUsage: --profile <path>\x1b[0m\n"
        );
        let usage = usage(ColorDepth::TrueColor);
        assert!(usage.starts_with("\x1b[38;2;139;148;158m╭"));
        assert!(usage.contains(
            "\x1b[38;2;31;200;169m●\x1b[0m \x1b[38;2;139;148;158mWelcome to ComGu-CLI\x1b[0m"
        ));
        assert!(usage.contains("\x1b[1;38;2;31;200;169m▄▀▀▀▄"));
        assert!(usage.contains("\x1b[1;38;2;31;200;169mComGu-CLI\x1b[0m"));
        assert!(usage.contains("\x1b[38;2;31;200;169mversion   \x1b[0m"));
        assert!(usage.contains("\x1b[38;2;31;200;169mcomgu\x1b[0m"));
        assert!(
            !usage.contains("\x1b[48;") && !usage.contains(";48;"),
            "no background fills: {usage:?}"
        );
    }

    #[test]
    fn ansi256_and_ansi16_fall_back_without_24_bit_colour() {
        for depth in [ColorDepth::Ansi256, ColorDepth::Ansi16] {
            for rendered in [
                version(depth),
                status(depth),
                stop_requested(depth),
                error(depth, "No ComGu Core owns this profile."),
                profile_usage(depth),
                usage(depth),
            ] {
                assert!(!rendered.contains("38;2;"), "{rendered:?}");
                assert!(
                    !rendered.contains("\x1b[48;") && !rendered.contains(";48;"),
                    "{rendered:?}"
                );
            }
        }
        assert_eq!(
            version(ColorDepth::Ansi256),
            format!(
                "\x1b[1;38;5;43mComGu-CLI\x1b[0m \x1b[38;5;255m{}\x1b[0m\n",
                env!("CARGO_PKG_VERSION")
            )
        );
        assert_eq!(
            version(ColorDepth::Ansi16),
            format!(
                "\x1b[1;36mComGu-CLI\x1b[0m \x1b[97m{}\x1b[0m\n",
                env!("CARGO_PKG_VERSION")
            )
        );
        let ansi256 = status(ColorDepth::Ansi256);
        assert!(ansi256.contains("\x1b[38;5;43mrunning\x1b[0m"));
        assert!(ansi256.contains("\x1b[38;5;245m│ --json for scripts\x1b[0m"));
        let ansi16 = status(ColorDepth::Ansi16);
        assert!(ansi16.contains("\x1b[32mrunning\x1b[0m"));
        assert!(ansi16.contains("\x1b[2m│ --json for scripts\x1b[0m"));
        assert!(usage(ColorDepth::Ansi16).contains("\x1b[1;36mComGu-CLI\x1b[0m"));
        assert!(usage(ColorDepth::Ansi256).contains("\x1b[1;38;5;43mComGu-CLI\x1b[0m"));
        assert_eq!(
            error(ColorDepth::Ansi256, "x"),
            "\x1b[38;5;203m✗\x1b[0m \x1b[38;5;255mx\x1b[0m\n"
        );
        assert_eq!(
            error(ColorDepth::Ansi16, "x"),
            "\x1b[91m✗\x1b[0m \x1b[97mx\x1b[0m\n"
        );
    }

    #[test]
    fn status_rows_align_their_state_column() {
        for depth in RICH {
            let visible = strip_sgr(&status(depth));
            let rows: Vec<&str> = visible.lines().skip(1).take(3).collect();
            let column = rows[0].find("running").unwrap();
            assert_eq!(rows[1].find("held"), Some(column), "{depth:?}");
            assert_eq!(rows[2].find("not_opened"), Some(column), "{depth:?}");
        }
    }

    #[test]
    fn welcome_banner_is_compact_and_only_on_rich_usage() {
        assert!(WORDMARK.len() <= 10);
        for line in WORDMARK {
            assert!(line.chars().count() <= 48, "{line:?}");
            assert!(
                line.chars().all(|ch| matches!(ch, ' ' | '█' | '▀' | '▄')),
                "{line:?}"
            );
        }
        for depth in RICH {
            let visible = strip_sgr(&usage(depth));
            let lines: Vec<&str> = visible.lines().collect();
            assert!(lines.len() <= 32, "{} lines", lines.len());
            let header = lines
                .iter()
                .position(|line| *line == "ComGu-CLI · Usage")
                .unwrap();
            assert_eq!(header, 9, "banner sits above the usage header");
            for line in &lines[..3] {
                assert_eq!(line.chars().count(), BADGE_WIDTH + 2, "{line:?}");
            }
            assert_eq!(lines[0].chars().next(), Some('╭'));
            assert_eq!(lines[2].chars().next(), Some('╰'));
            assert_eq!(lines[1], "│ ● Welcome to ComGu-CLI │");
            for (index, line) in WORDMARK.iter().enumerate() {
                assert_eq!(lines[4 + index], *line);
            }
            assert_eq!(lines[3], "");
            assert_eq!(lines[8], "");
            let rendered = usage(depth);
            assert!(rendered.contains("Welcome to ComGu-CLI"));
            assert!(strip_sgr(&rendered).contains("ComGu-CLI · Usage"));
            assert!(rendered.contains("--no-color"));
            assert!(rendered.contains("Commands"));
            assert!(rendered.contains("Flags"));
        }
        for rendered in [
            version(ColorDepth::TrueColor),
            status(ColorDepth::TrueColor),
            stop_requested(ColorDepth::TrueColor),
            error(ColorDepth::TrueColor, "No ComGu Core owns this profile."),
            profile_usage(ColorDepth::TrueColor),
            usage(ColorDepth::Plain),
        ] {
            assert!(!rendered.contains("Welcome to ComGu-CLI"), "{rendered:?}");
            assert!(!rendered.contains('╭'), "{rendered:?}");
        }
    }

    #[test]
    fn rich_usage_lists_commands_and_flags() {
        for depth in RICH {
            let visible = strip_sgr(&usage(depth));
            for needle in [
                "Commands",
                "  help        Show supported native commands and limits",
                "  version     Print the CLI version",
                "  status      Show Core status for a profile",
                "  start       Start Core for a profile",
                "  stop        Ask Core to stop",
                "  channels    Show channel connection state",
                "  tools       Show the MCP tool surface",
                "  activity    List jobs or show one job (show <id>)",
                "  profile     Show profile and settings summary",
                "  settings    Show profile and settings summary",
                "  doctor      Read-only diagnostics for a running Core",
                "  roots       List approved roots (list)",
                "  tui         Open the interactive dashboard",
                "  dashboard   Alias for tui",
                "Flags",
                "  --profile <path>  Explicit v5 profile path (required for runtime commands)",
                "  --json            Machine-readable output",
                "  --no-color        Disable colour and symbols",
            ] {
                assert!(visible.contains(needle), "{depth:?} missing {needle:?}");
            }
        }
    }

    fn sample_tools() -> ToolsStateData {
        use comgu_local_control::state::{CapabilityGrants, SurfaceState, ToolState};
        let grants = CapabilityGrants {
            browse: true,
            search: true,
            read: true,
            metadata: true,
            create: true,
            edit: true,
            move_file: true,
            delete_file: true,
            command: true,
            screen: false,
            control: false,
            clipboard_read: false,
            clipboard_write: false,
        };
        ToolsStateData {
            surfaces: vec![
                SurfaceState {
                    surface: "core".to_owned(),
                    server_name: "chat-on-steroids-core".to_owned(),
                    tools: vec![
                        ToolState {
                            name: "read".to_owned(),
                            live: true,
                        },
                        ToolState {
                            name: "find".to_owned(),
                            live: false,
                        },
                    ],
                    capabilities: grants,
                },
                SurfaceState {
                    surface: "desktop".to_owned(),
                    server_name: "chat-on-steroids-desktop".to_owned(),
                    tools: Vec::new(),
                    capabilities: grants,
                },
            ],
        }
    }

    fn sample_channels() -> ConnectionsStateData {
        use comgu_local_control::state::ChannelState;
        ConnectionsStateData {
            channels: vec![
                ChannelState {
                    request_seen: false,
                    channel: "chatgpt_core".to_owned(),
                    state: "listening".to_owned(),
                    detail: "Loopback MCP listener is serving this surface.".to_owned(),
                },
                ChannelState {
                    request_seen: false,
                    channel: "zrok2".to_owned(),
                    state: "refused".to_owned(),
                    detail: "zrok proof refused".to_owned(),
                },
                ChannelState {
                    request_seen: false,
                    channel: "dotmai".to_owned(),
                    state: "not_configured".to_owned(),
                    detail: String::new(),
                },
            ],
        }
    }

    fn sample_activity() -> ActivityListData {
        use comgu_local_control::activity::ActivityJobSummary;
        let job = |id: &str, state: &str, preview: &str| ActivityJobSummary {
            id: id.to_owned(),
            kind: "exec".to_owned(),
            state: state.to_owned(),
            created_at: 1_000,
            started_at: Some(1_100),
            finished_at: None,
            outcome_code: None,
            preview: preview.to_owned(),
        };
        ActivityListData {
            running: vec![job("job-2", "running", "sleep 1")],
            history: vec![job("job-1", "succeeded", "echo hello")],
            limit: 100,
            truncated: false,
        }
    }

    fn sample_detail() -> ActivityJobDetail {
        ActivityJobDetail {
            capture_withheld_reason: None,
            execution: None,
            id: "job-1".to_owned(),
            kind: "exec".to_owned(),
            state: "succeeded".to_owned(),
            command: "echo hello".to_owned(),
            command_truncated: false,
            outcome_code: Some("succeeded".to_owned()),
            output: "hello\n".to_owned(),
            created_at: 1_000,
            started_at: Some(1_100),
            finished_at: Some(1_200),
        }
    }

    fn sample_profile() -> SettingsSummaryData {
        use comgu_local_control::state::{ApprovedRootSummary, ConnectionFlags};
        SettingsSummaryData {
            profile: "/synthetic/comgu5".to_owned(),
            admission: "admitted".to_owned(),
            lease: "held".to_owned(),
            approved_roots: vec![ApprovedRootSummary {
                alias: "project".to_owned(),
                path: "/synthetic/project".to_owned(),
            }],
            desktop_backend: false,
            max_concurrent_jobs: 2,
            exec_max_sessions: 64,
            exec_output_limit: 1024 * 1024,
            log_limit_bytes: 64 * 1024,
            read_only: false,
            connections: ConnectionFlags {
                gemini_gateway: true,
                tailscale: false,
                zrok2: false,
                openai_tunnel: false,
            },
        }
    }

    #[test]
    fn new_plain_renderers_are_ascii_and_byte_stable() {
        assert_eq!(
            activity_usage(ColorDepth::Plain),
            "Usage: comgu activity [list|show <id>] [--profile <path>] [--json]\n"
        );
        assert_eq!(
            tools(ColorDepth::Plain, &sample_tools()),
            concat!(
                "Surface: core (chat-on-steroids-core)\n",
                "  read: live\n",
                "  find: disabled\n",
                "  grants: browse, search, read, metadata, create, edit, move_file, delete_file, command\n",
                "  not granted: screen, control, clipboard_read, clipboard_write\n",
                "Surface: desktop (chat-on-steroids-desktop)\n",
                "  no tools exposed yet\n",
                "  grants: browse, search, read, metadata, create, edit, move_file, delete_file, command\n",
                "  not granted: screen, control, clipboard_read, clipboard_write\n",
            )
        );
        assert_eq!(
            channels(ColorDepth::Plain, &sample_channels()),
            concat!(
                "chatgpt_core: listening - Loopback MCP listener is serving this surface.\n",
                "zrok2: refused - zrok proof refused\n",
                "dotmai: not_configured\n",
            )
        );
        assert_eq!(
            activity_list(ColorDepth::Plain, &sample_activity()),
            concat!(
                "Running:\n",
                "  job-2: running - sleep 1\n",
                "History:\n",
                "  job-1: succeeded - echo hello\n",
            )
        );
        assert_eq!(
            activity_list(
                ColorDepth::Plain,
                &ActivityListData {
                    running: Vec::new(),
                    history: Vec::new(),
                    limit: 100,
                    truncated: false,
                }
            ),
            "No jobs.\n"
        );
        assert_eq!(
            activity_detail(ColorDepth::Plain, &sample_detail()),
            concat!(
                "Job: job-1\n",
                "Kind: exec\n",
                "State: succeeded\n",
                "Outcome: succeeded\n",
                "Command: echo hello\n",
                "Output:\n",
                "hello\n",
            )
        );
        assert_eq!(
            profile(ColorDepth::Plain, &sample_profile()),
            concat!(
                "Profile: /synthetic/comgu5\n",
                "Admission: admitted\n",
                "Lease: held\n",
                "Read-only: off\n",
                "Desktop backend: off\n",
                "Max concurrent jobs: 2\n",
                "Exec max sessions: 64\n",
                "Exec output limit: 1048576\n",
                "Log limit bytes: 65536\n",
                "Approved roots:\n",
                "  project: /synthetic/project\n",
                "Connections:\n",
                "  gemini_gateway: on\n",
                "  tailscale: off\n",
                "  zrok2: off\n",
                "  openai_tunnel: off\n",
            )
        );
        for rendered in [
            tools(ColorDepth::Plain, &sample_tools()),
            channels(ColorDepth::Plain, &sample_channels()),
            activity_list(ColorDepth::Plain, &sample_activity()),
            activity_detail(ColorDepth::Plain, &sample_detail()),
            profile(ColorDepth::Plain, &sample_profile()),
        ] {
            assert!(rendered.is_ascii(), "{rendered:?}");
            assert!(!rendered.contains('\x1b'), "{rendered:?}");
        }
    }

    #[test]
    fn new_rich_renderers_keep_visible_text_and_palette() {
        for depth in RICH {
            for rendered in [
                activity_usage(depth),
                tools(depth, &sample_tools()),
                channels(depth, &sample_channels()),
                activity_list(depth, &sample_activity()),
                activity_detail(depth, &sample_detail()),
                profile(depth, &sample_profile()),
            ] {
                assert!(!rendered.contains("38;2;") || depth == ColorDepth::TrueColor);
                assert!(
                    !rendered.contains("\x1b[48;") && !rendered.contains(";48;"),
                    "no background fills: {rendered:?}"
                );
            }
            let visible_tools = strip_sgr(&tools(depth, &sample_tools()));
            assert!(visible_tools.starts_with("ComGu-CLI · Tools\n"));
            assert!(visible_tools.contains("  core · chat-on-steroids-core\n"));
            assert!(visible_tools.contains("    read · live\n"));
            assert!(visible_tools.contains("    find · disabled\n"));
            assert!(visible_tools.contains("    Grants: browse, search, read"));
            let visible_channels = strip_sgr(&channels(depth, &sample_channels()));
            assert!(visible_channels.starts_with("ComGu-CLI · Channels\n"));
            assert!(visible_channels.contains("  zrok2 · refused\n"));
            let visible_list = strip_sgr(&activity_list(depth, &sample_activity()));
            assert!(visible_list.starts_with("ComGu-CLI · Activity\n"));
            assert!(visible_list.contains("  Running (1)\n"));
            assert!(visible_list.contains("    job-1 · succeeded · echo hello\n"));
            let visible_detail = strip_sgr(&activity_detail(depth, &sample_detail()));
            assert!(visible_detail.starts_with("ComGu-CLI · Job job-1\n"));
            assert!(visible_detail.contains("  Command  · echo hello\n"));
            assert!(visible_detail.ends_with("hello\n"));
            let visible_profile = strip_sgr(&profile(depth, &sample_profile()));
            assert!(visible_profile.starts_with("ComGu-CLI · Profile and settings\n"));
            assert!(visible_profile.contains("  Profile "));
            assert!(visible_profile.contains("· /synthetic/comgu5\n"));
            assert!(visible_profile.contains("    gemini_gateway · on\n"));
        }
    }
}
