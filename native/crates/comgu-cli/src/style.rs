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

use std::env;
use std::ffi::OsStr;
use std::io::{self, IsTerminal};

const RESET: &str = "\x1b[0m";

const LABEL_WIDTH: usize = 7;
const COMMAND_WIDTH: usize = 7;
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

pub fn usage(depth: ColorDepth) -> String {
    match depth {
        ColorDepth::Plain => {
            "Usage: comgu <version|status|start|stop> [--profile <path>] [--json]\n".to_owned()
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
                ("version", "Print the CLI version"),
                ("status", "Show Core status for a profile"),
                ("start", "Start Core for a profile"),
                ("stop", "Ask Core to stop"),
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
                    "Explicit v5 profile path (required for status, start, stop)",
                ),
                ("--json", "Machine-readable status output"),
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
            "  version  Print the CLI version\n",
            "  status   Show Core status for a profile\n",
            "  start    Start Core for a profile\n",
            "  stop     Ask Core to stop\n",
            "\n",
            "Flags\n",
            "  --profile <path>  Explicit v5 profile path (required for status, start, stop)\n",
            "  --json            Machine-readable status output\n",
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
            "Usage: comgu <version|status|start|stop> [--profile <path>] [--json]\n"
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
        assert!(usage.contains("\x1b[38;2;31;200;169mversion\x1b[0m"));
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
            assert!(lines.len() <= 24, "{} lines", lines.len());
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
                "  version  Print the CLI version",
                "  status   Show Core status for a profile",
                "  start    Start Core for a profile",
                "  stop     Ask Core to stop",
                "Flags",
                "  --profile <path>  Explicit v5 profile path (required for status, start, stop)",
                "  --json            Machine-readable status output",
                "  --no-color        Disable colour and symbols",
            ] {
                assert!(visible.contains(needle), "{depth:?} missing {needle:?}");
            }
        }
    }
}
