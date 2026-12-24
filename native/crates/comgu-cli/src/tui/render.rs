//! Pure cell-buffer renderer for the interactive dashboard.
//!
//! Rendering produces a [`Buffer`] of styled cells; the live terminal layer
//! converts the buffer into crossterm commands. Keeping rendering pure lets
//! the layout, styling and clipping be unit-tested without a TTY.

use super::app::App;
use super::layout::{
    BACK_CHIP, BACK_CHIP_WIDTH, BannerKind, Divider, Layout, MENU_ITEM_COUNT, MIN_HEIGHT,
    MIN_WIDTH, layout,
};
use super::model::{
    DetailState, JobsFocus, JobsPhase, ListLine, MenuItem, MessageKind, Screen, StatusState,
    Viewport,
};
use super::text::{
    self, BANNER_PILL_AFTER_DOT, BANNER_PILL_BEFORE_DOT, BANNER_PILL_BOTTOM, BANNER_PILL_DOT,
    BANNER_PILL_TOP, BANNER_PILL_WIDTH, BANNER_WORDMARK, BANNER_WORDMARK_WIDTH, DetailKind,
    InfoKind, InfoLine,
};

/// Palette shared with COMG-34's terminal presentation.
pub use crate::style::{PALETTE_BRAND, PALETTE_DIM, PALETTE_ERROR, PALETTE_TITLE, PALETTE_WARN};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Brand,
    Title,
    Accent,
    Ok,
    White,
    Dim,
    Warn,
    Error,
}

pub fn tone_rgb(tone: Tone) -> (u8, u8, u8) {
    match tone {
        Tone::Brand | Tone::Accent | Tone::Ok => PALETTE_BRAND,
        Tone::Title | Tone::White => PALETTE_TITLE,
        Tone::Dim => PALETTE_DIM,
        Tone::Warn => PALETTE_WARN,
        Tone::Error => PALETTE_ERROR,
    }
}

/// 256-colour approximation (matching the COMG-34 SGR table).
pub fn tone_ansi256(tone: Tone) -> u8 {
    match tone {
        Tone::Brand | Tone::Accent | Tone::Ok => 43,
        Tone::Title | Tone::White => 255,
        Tone::Dim => 245,
        Tone::Warn => 214,
        Tone::Error => 203,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Style {
    pub tone: Option<Tone>,
    pub bold: bool,
    pub dim: bool,
    pub reverse: bool,
}

impl Style {
    pub const PLAIN: Self = Self {
        tone: None,
        bold: false,
        dim: false,
        reverse: false,
    };

    pub const fn tone(tone: Tone) -> Self {
        Self {
            tone: Some(tone),
            bold: false,
            dim: false,
            reverse: false,
        }
    }

    pub const fn bold(mut self) -> Self {
        self.bold = true;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub text: String,
    pub style: Style,
    /// Second half of a double-width character; skipped when painting.
    pub continuation: bool,
}

impl Cell {
    fn blank(style: Style) -> Self {
        Self {
            text: " ".to_owned(),
            style,
            continuation: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Buffer {
    width: u16,
    height: u16,
    cells: Vec<Cell>,
}

impl Buffer {
    pub fn new(viewport: Viewport) -> Self {
        let width = viewport.width;
        let height = viewport.height;
        Self {
            width,
            height,
            cells: vec![Cell::blank(Style::PLAIN); width as usize * height as usize],
        }
    }

    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn height(&self) -> u16 {
        self.height
    }

    pub fn cell(&self, x: u16, y: u16) -> &Cell {
        &self.cells[y as usize * self.width as usize + x as usize]
    }

    /// Write one line of text at (x, y), clipping at the right and bottom
    /// edges. Wide characters occupy two cells; combining marks attach to the
    /// preceding cell.
    pub fn put_str(&mut self, x: u16, y: u16, text: &str, style: Style) {
        if y >= self.height || x >= self.width {
            return;
        }
        let row_width = self.width as usize;
        let mut cx = x as usize;
        for ch in text.chars() {
            let cw = text::char_width(ch);
            if cw == 0 {
                let mut back = cx;
                while back > 0 {
                    back -= 1;
                    let cell = &mut self.cells[y as usize * row_width + back];
                    if cell.continuation {
                        continue;
                    }
                    cell.text.push(ch);
                    break;
                }
                continue;
            }
            if cx + cw > row_width {
                break;
            }
            let index = y as usize * row_width + cx;
            self.cells[index] = Cell {
                text: ch.to_string(),
                style,
                continuation: false,
            };
            if cw == 2 {
                self.cells[index + 1] = Cell {
                    text: String::new(),
                    style,
                    continuation: true,
                };
            }
            cx += cw;
        }
    }

    /// Plain text rows (trailing blanks trimmed) for assertions and previews.
    #[cfg(test)]
    pub fn to_lines(&self) -> Vec<String> {
        let mut lines = Vec::with_capacity(self.height as usize);
        for y in 0..self.height {
            let mut line = String::new();
            for x in 0..self.width {
                let cell = self.cell(x, y);
                if !cell.continuation {
                    line.push_str(&cell.text);
                }
            }
            lines.push(line.trim_end().to_owned());
        }
        lines
    }

    #[cfg(test)]
    pub fn to_text(&self) -> String {
        self.to_lines().join("\n")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub text: String,
    pub style: Style,
}

pub fn seg(text: impl Into<String>, style: Style) -> Segment {
    Segment {
        text: text.into(),
        style,
    }
}

fn draw_segments(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    max_width: u16,
    segments: &[Segment],
    ellipsis: bool,
) {
    if max_width == 0 || y >= buf.height() || x >= buf.width() {
        return;
    }
    let max_width = max_width.min(buf.width() - x);
    let total: usize = segments
        .iter()
        .map(|part| text::text_width(&part.text))
        .sum();
    let mut cursor = x;
    if total <= max_width as usize {
        for part in segments {
            buf.put_str(cursor, y, &part.text, part.style);
            cursor = cursor.saturating_add(text::text_width(&part.text) as u16);
        }
        return;
    }
    let budget = if ellipsis {
        max_width.saturating_sub(1) as usize
    } else {
        max_width as usize
    };
    let mut used = 0usize;
    let mut last_style = segments
        .last()
        .map(|part| part.style)
        .unwrap_or(Style::PLAIN);
    'outer: for part in segments {
        let mut piece = String::new();
        for ch in part.text.chars() {
            let cw = text::char_width(ch);
            if used + cw > budget {
                if !piece.is_empty() {
                    buf.put_str(cursor, y, &piece, part.style);
                    cursor = cursor.saturating_add(text::text_width(&piece) as u16);
                }
                last_style = part.style;
                break 'outer;
            }
            piece.push(ch);
            used += cw;
        }
        if !piece.is_empty() {
            buf.put_str(cursor, y, &piece, part.style);
            cursor = cursor.saturating_add(text::text_width(&piece) as u16);
        }
        last_style = part.style;
    }
    if ellipsis && max_width >= 1 {
        buf.put_str(cursor, y, "…", last_style);
    }
}

/// Render the complete dashboard screen into a styled cell buffer.
pub fn render(app: &App) -> Buffer {
    let viewport = app.viewport;
    let mut buffer = Buffer::new(viewport);
    if viewport.width < MIN_WIDTH || viewport.height < MIN_HEIGHT {
        render_too_small(&mut buffer, viewport);
        return buffer;
    }
    let screen = layout(app);
    match app.screen {
        Screen::Menu => render_menu(app, &screen, &mut buffer),
        Screen::Status => {
            render_top_bar(&mut buffer, &screen, "Core status");
            render_status(app, &screen, &mut buffer);
        }
        Screen::Jobs => {
            render_top_bar(&mut buffer, &screen, "Jobs");
            render_jobs(app, &screen, &mut buffer);
        }
        Screen::Tools => {
            render_top_bar(&mut buffer, &screen, "Tools");
            render_info(app, &screen, &mut buffer);
        }
        Screen::Channels => {
            render_top_bar(&mut buffer, &screen, "Channels");
            render_info(app, &screen, &mut buffer);
        }
        Screen::Profile => {
            render_top_bar(&mut buffer, &screen, "Profile");
            render_info(app, &screen, &mut buffer);
        }
        Screen::Version => {
            render_top_bar(&mut buffer, &screen, "Version");
            render_version(&screen, &mut buffer);
        }
        Screen::Help => {
            render_top_bar(&mut buffer, &screen, "Help");
            render_info(app, &screen, &mut buffer);
        }
    }
    render_bottom(app, &screen, &mut buffer);
    if app.editor.is_some() {
        render_editor(app, &mut buffer);
    }
    buffer
}

fn render_too_small(buf: &mut Buffer, viewport: Viewport) {
    let max = viewport.width.saturating_sub(2).max(1);
    draw_segments(
        buf,
        1,
        0,
        max,
        &[seg("Terminal too small", Style::tone(Tone::Warn).bold())],
        true,
    );
    if viewport.height >= 2 {
        let detail = format!(
            "Need at least {}x{} (current {}x{}). Resize to continue.",
            MIN_WIDTH, MIN_HEIGHT, viewport.width, viewport.height
        );
        draw_segments(buf, 1, 1, max, &[seg(detail, Style::tone(Tone::Dim))], true);
    }
}

fn render_top_bar(buf: &mut Buffer, screen: &Layout, title: &str) {
    let width = screen.viewport.width;
    buf.put_str(0, 0, BACK_CHIP, Style::tone(Tone::Brand).bold());
    let title_x = BACK_CHIP_WIDTH + 2;
    let parts = [
        seg("ComGu-CLI", Style::tone(Tone::Brand).bold()),
        seg(" · ", Style::tone(Tone::Dim)),
        seg(title, Style::tone(Tone::Title).bold()),
    ];
    draw_segments(buf, title_x, 0, width.saturating_sub(title_x), &parts, true);
    let rule = "─".repeat(width as usize);
    buf.put_str(0, 1, &rule, Style::tone(Tone::Dim));
}

fn render_banner(buf: &mut Buffer, viewport: Viewport, kind: BannerKind) {
    let width = viewport.width as usize;
    let pill_x = ((width - BANNER_PILL_WIDTH) / 2) as u16;
    buf.put_str(pill_x, 0, BANNER_PILL_TOP, Style::tone(Tone::Dim));
    let dot_x = pill_x + text::text_width(BANNER_PILL_BEFORE_DOT) as u16;
    buf.put_str(pill_x, 1, BANNER_PILL_BEFORE_DOT, Style::tone(Tone::Dim));
    buf.put_str(
        dot_x,
        1,
        &BANNER_PILL_DOT.to_string(),
        Style::tone(Tone::Accent),
    );
    buf.put_str(dot_x + 1, 1, BANNER_PILL_AFTER_DOT, Style::tone(Tone::Dim));
    buf.put_str(pill_x, 2, BANNER_PILL_BOTTOM, Style::tone(Tone::Dim));
    if kind == BannerKind::Full {
        let word_x = ((width - BANNER_WORDMARK_WIDTH) / 2) as u16;
        for (index, line) in BANNER_WORDMARK.iter().enumerate() {
            buf.put_str(
                word_x,
                4 + index as u16,
                line,
                Style::tone(Tone::Brand).bold(),
            );
        }
    }
}

fn render_menu(app: &App, screen: &Layout, buf: &mut Buffer) {
    if let Some(kind) = screen.banner {
        render_banner(buf, screen.viewport, kind);
    }
    let width = screen.viewport.width;
    if let Some(heading) = screen.menu_heading {
        draw_segments(
            buf,
            2,
            heading.y,
            width.saturating_sub(4),
            &[seg("Main menu", Style::tone(Tone::Brand).bold())],
            true,
        );
    }
    for (index, rect) in &screen.menu_items {
        if *index >= MENU_ITEM_COUNT {
            continue;
        }
        let item = MenuItem::ALL[*index];
        let selected = app.menu_selected == *index;
        let marker_style = if selected {
            Style::tone(Tone::Brand).bold()
        } else {
            Style::tone(Tone::Dim)
        };
        let label_style = if selected {
            Style::tone(Tone::Brand).bold()
        } else {
            Style::tone(Tone::White)
        };
        let desc_style = Style::tone(Tone::Dim);
        let parts = [
            seg(if selected { "  ▸ " } else { "    " }, marker_style),
            seg(format!("{:<10}", item.label()), label_style),
            seg("  ", desc_style),
            seg(item.description(), desc_style),
        ];
        draw_segments(buf, 0, rect.y, width, &parts, true);
    }
}

fn status_age_label(app: &App) -> Option<String> {
    app.status_refreshed_ms.map(|at| {
        let seconds = app.now_ms.saturating_sub(at) / 1000;
        if seconds == 0 {
            "Updated just now".to_owned()
        } else {
            format!("Updated {seconds}s ago")
        }
    })
}

fn render_status(app: &App, screen: &Layout, buf: &mut Buffer) {
    let Some(content) = screen.content else {
        return;
    };
    let x = 2u16;
    let max_width = content.width.saturating_sub(4);
    let max_y = content.y + content.height;
    let mut y = content.y;
    let mut line = |buf: &mut Buffer, y: u16, parts: &[Segment]| {
        draw_segments(buf, x, y, max_width, parts, true);
    };
    match &app.status {
        StatusState::NoProfile => {
            line(
                buf,
                y,
                &[
                    seg("! ", Style::tone(Tone::Warn).bold()),
                    seg("Profile not set", Style::tone(Tone::Warn).bold()),
                ],
            );
            y += 1;
            for wrapped in text::wrap_lines(
                "Press p to type the v5 profile path, or start comgu with --profile <path>.",
                max_width as usize,
            ) {
                if y >= max_y {
                    break;
                }
                line(buf, y, &[seg(wrapped, Style::tone(Tone::Dim))]);
                y += 1;
            }
        }
        StatusState::Unknown => {
            line(
                buf,
                y,
                &[
                    seg("… ", Style::tone(Tone::Dim)),
                    seg("Checking Core status", Style::tone(Tone::Dim)),
                ],
            );
        }
        StatusState::Running => {
            status_field(
                &mut line,
                buf,
                y,
                "●",
                Style::tone(Tone::Ok),
                "Core",
                "running",
                Style::tone(Tone::Ok).bold(),
                None,
            );
            y += 1;
            status_field(
                &mut line,
                buf,
                y,
                "●",
                Style::tone(Tone::Ok),
                "Lease",
                "held",
                Style::tone(Tone::Ok).bold(),
                None,
            );
            y += 1;
            status_field(
                &mut line,
                buf,
                y,
                "●",
                Style::tone(Tone::Dim),
                "Storage",
                "not_opened",
                Style::tone(Tone::Dim),
                Some("(not opened yet)"),
            );
            y += 1;
            match app.core_version.as_deref() {
                Some(version) => status_field(
                    &mut line,
                    buf,
                    y,
                    "●",
                    Style::tone(Tone::Ok),
                    "Version",
                    version,
                    Style::tone(Tone::White),
                    None,
                ),
                None => status_field(
                    &mut line,
                    buf,
                    y,
                    "○",
                    Style::tone(Tone::Dim),
                    "Version",
                    "not reported by Core yet",
                    Style::tone(Tone::Warn),
                    None,
                ),
            }
            y += 2;
            render_status_footer(app, &mut line, buf, y, max_y);
        }
        StatusState::NotRunning(message) => {
            status_field(
                &mut line,
                buf,
                y,
                "○",
                Style::tone(Tone::Dim),
                "Core",
                "not running",
                Style::tone(Tone::Dim),
                None,
            );
            y += 1;
            status_field(
                &mut line,
                buf,
                y,
                "○",
                Style::tone(Tone::Dim),
                "Lease",
                "—",
                Style::tone(Tone::Dim),
                None,
            );
            y += 1;
            status_field(
                &mut line,
                buf,
                y,
                "○",
                Style::tone(Tone::Dim),
                "Storage",
                "—",
                Style::tone(Tone::Dim),
                None,
            );
            y += 2;
            for wrapped in text::wrap_lines(message, max_width as usize) {
                if y >= max_y {
                    break;
                }
                line(buf, y, &[seg(wrapped, Style::tone(Tone::Dim))]);
                y += 1;
            }
            y += 1;
            render_status_footer(app, &mut line, buf, y, max_y);
        }
        StatusState::Error(message) => {
            status_field(
                &mut line,
                buf,
                y,
                "✗",
                Style::tone(Tone::Error),
                "Core",
                "unavailable",
                Style::tone(Tone::Error),
                None,
            );
            y += 1;
            status_field(
                &mut line,
                buf,
                y,
                "○",
                Style::tone(Tone::Dim),
                "Lease",
                "—",
                Style::tone(Tone::Dim),
                None,
            );
            y += 1;
            status_field(
                &mut line,
                buf,
                y,
                "○",
                Style::tone(Tone::Dim),
                "Storage",
                "—",
                Style::tone(Tone::Dim),
                None,
            );
            y += 2;
            for wrapped in text::wrap_lines(message, max_width as usize) {
                if y >= max_y {
                    break;
                }
                line(buf, y, &[seg(wrapped, Style::tone(Tone::Error))]);
                y += 1;
            }
            y += 1;
            render_status_footer(app, &mut line, buf, y, max_y);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn status_field(
    line: &mut impl FnMut(&mut Buffer, u16, &[Segment]),
    buf: &mut Buffer,
    y: u16,
    dot: &str,
    dot_style: Style,
    label: &str,
    value: &str,
    value_style: Style,
    note: Option<&str>,
) {
    let mut parts = vec![
        seg(format!("{dot} "), dot_style),
        seg(format!("{label:<8}"), Style::tone(Tone::White)),
        seg(value, value_style),
    ];
    if let Some(note) = note {
        parts.push(seg(format!(" {note}"), Style::tone(Tone::Dim)));
    }
    line(buf, y, &parts);
}

fn render_status_footer(
    app: &App,
    line: &mut impl FnMut(&mut Buffer, u16, &[Segment]),
    buf: &mut Buffer,
    y: u16,
    max_y: u16,
) {
    if y >= max_y {
        return;
    }
    let text_line = match status_age_label(app) {
        Some(age) => format!("{age} · refreshes every 1s · r refresh now"),
        None => "Refreshes every 1s while open · r refresh now".to_owned(),
    };
    line(buf, y, &[seg(text_line, Style::tone(Tone::Dim))]);
}

fn render_version(screen: &Layout, buf: &mut Buffer) {
    let Some(content) = screen.content else {
        return;
    };
    let x = 2u16;
    let max_width = content.width.saturating_sub(4);
    let mut y = content.y;
    draw_segments(
        buf,
        x,
        y,
        max_width,
        &[
            seg("ComGu-CLI", Style::tone(Tone::Brand).bold()),
            seg(" ", Style::PLAIN),
            seg(env!("CARGO_PKG_VERSION"), Style::tone(Tone::White).bold()),
        ],
        true,
    );
    y += 1;
    draw_segments(
        buf,
        x,
        y,
        max_width,
        &[seg(
            "Native v5 CLI · interactive dashboard",
            Style::tone(Tone::Dim),
        )],
        true,
    );
    y += 2;
    draw_segments(
        buf,
        x,
        y,
        max_width,
        &[seg("Version", Style::tone(Tone::Brand).bold())],
        false,
    );
    y += 1;
    draw_segments(
        buf,
        x,
        y,
        max_width,
        &[seg(
            format!(
                "comgu-cli {} · binary comgu-v5-cli-foundation",
                env!("CARGO_PKG_VERSION")
            ),
            Style::tone(Tone::White),
        )],
        true,
    );
    y += 2;
    draw_segments(
        buf,
        x,
        y,
        max_width,
        &[seg("Plain commands", Style::tone(Tone::Brand).bold())],
        false,
    );
    y += 1;
    for row in [
        "version · status · start · stop · connect · disconnect · channels",
        "tools · activity · profile · settings · tui",
        "comgu tui forces this dashboard on a terminal; --no-tui forces the plain CLI",
    ] {
        draw_segments(
            buf,
            x,
            y,
            max_width,
            &[seg(row, Style::tone(Tone::Dim))],
            true,
        );
        y += 1;
    }
}

/// Scrollable info content for Help, Tools, Channels and Profile. Shared
/// with the state machine so scroll clamping always matches the renderer.
pub fn info_lines(app: &App, width: usize) -> Vec<InfoLine> {
    match app.screen {
        Screen::Help => text::help_lines(width),
        Screen::Tools => text::tools_lines(width, &app.tools),
        Screen::Channels => text::channels_lines(width, &app.status, &app.connections),
        Screen::Profile => {
            text::profile_lines(width, app.profile.as_deref(), &app.status, &app.settings)
        }
        _ => Vec::new(),
    }
}

fn render_info(app: &App, screen: &Layout, buf: &mut Buffer) {
    let Some(content) = screen.content else {
        return;
    };
    let x = 2u16;
    let inner_width = content.width.saturating_sub(4).max(1) as usize;
    let lines = info_lines(app, inner_width);
    let visible = content.height as usize;
    let max_scroll = lines.len().saturating_sub(visible);
    let start = app.info_scroll.min(max_scroll);
    for (offset, line) in lines.iter().skip(start).take(visible).enumerate() {
        let style = match line.kind {
            InfoKind::Title => Style::tone(Tone::Brand).bold(),
            InfoKind::Subtitle => Style::tone(Tone::Dim),
            InfoKind::Section => Style::tone(Tone::Title).bold(),
            InfoKind::Entry => Style::tone(Tone::White),
            InfoKind::Body => Style::tone(Tone::White),
            InfoKind::Dim => Style::tone(Tone::Dim),
            InfoKind::Ok => Style::tone(Tone::Ok),
            InfoKind::Warn => Style::tone(Tone::Warn),
            InfoKind::Error => Style::tone(Tone::Error),
            InfoKind::Blank => continue,
        };
        buf.put_str(x, content.y + offset as u16, &line.text, style);
    }
}

fn state_marker(state: &str) -> (&'static str, Tone) {
    match state {
        "running" => ("●", Tone::Ok),
        "queued" => ("○", Tone::Dim),
        "succeeded" => ("✓", Tone::Ok),
        "failed" => ("✗", Tone::Error),
        "cancelled" => ("–", Tone::Dim),
        "timed_out" | "interrupted" => ("!", Tone::Warn),
        _ => ("·", Tone::Dim),
    }
}

fn render_jobs(app: &App, screen: &Layout, buf: &mut Buffer) {
    let Some(jobs) = &screen.jobs else {
        return;
    };
    let focus_style = if app.jobs.focus == JobsFocus::Detail {
        Style::tone(Tone::Brand).bold()
    } else {
        Style::tone(Tone::Dim)
    };
    match &jobs.divider {
        Divider::Vertical { x, y, height } => {
            for row in *y..*y + *height {
                buf.put_str(*x, row, "│", focus_style);
            }
        }
        Divider::Horizontal { x, y, width } => {
            let rule = "─".repeat(*width as usize);
            buf.put_str(*x, *y, &rule, focus_style);
        }
    }

    let list = jobs.list_area;
    let list_x = list.x + 1;
    let list_width = jobs.list_inner_width;
    let list_bottom = list.y + list.height;
    if app.profile.is_none() {
        draw_segments(
            buf,
            list_x,
            list.y,
            list_width,
            &[
                seg("! ", Style::tone(Tone::Warn).bold()),
                seg(
                    "Profile not set — press p to set one.",
                    Style::tone(Tone::Warn),
                ),
            ],
            true,
        );
    } else if jobs.list_total_lines == 0 {
        match &app.jobs.phase {
            JobsPhase::Loading => {
                draw_segments(
                    buf,
                    list_x,
                    list.y,
                    list_width,
                    &[seg("Loading jobs…", Style::tone(Tone::Dim))],
                    true,
                );
            }
            JobsPhase::Error(message) => {
                for (offset, wrapped) in
                    text::wrap_lines(&format!("✗ {message}"), list_width as usize)
                        .into_iter()
                        .enumerate()
                {
                    let y = list.y + offset as u16;
                    if y >= list_bottom {
                        break;
                    }
                    buf.put_str(list_x, y, &wrapped, Style::tone(Tone::Error));
                }
            }
            JobsPhase::Loaded => {
                draw_segments(
                    buf,
                    list_x,
                    list.y,
                    list_width,
                    &[seg("No jobs recorded yet.", Style::tone(Tone::White))],
                    true,
                );
                if list.height >= 2 {
                    draw_segments(
                        buf,
                        list_x,
                        list.y + 1,
                        list_width,
                        &[seg(
                            "Jobs appear here after the Core records activity.",
                            Style::tone(Tone::Dim),
                        )],
                        true,
                    );
                }
            }
        }
    } else {
        for (line, rect) in &jobs.visible_lines {
            if rect.y >= list_bottom {
                break;
            }
            match line {
                ListLine::Section { title, count } => {
                    let title_style = if *title == "Running" {
                        Style::tone(Tone::Brand).bold()
                    } else {
                        Style::tone(Tone::Title).bold()
                    };
                    let parts = [
                        seg("▾ ", Style::tone(Tone::Dim)),
                        seg((*title).to_owned(), title_style),
                        seg(format!(" ({count})"), Style::tone(Tone::Dim)),
                    ];
                    draw_segments(buf, list_x, rect.y, list_width, &parts, true);
                }
                ListLine::Job(flat) => {
                    if let Some(job) = app.jobs.job_at(*flat) {
                        draw_job_row(app, buf, job, *flat, list_x, rect.y, list_width);
                    }
                }
                ListLine::Note(note) => {
                    draw_segments(
                        buf,
                        list_x,
                        rect.y,
                        list_width,
                        &[seg(text::inline(note), Style::tone(Tone::Dim))],
                        true,
                    );
                }
            }
        }
    }

    let detail_area = jobs.detail_area;
    let detail_x = detail_area.x + 2;
    let detail_width = jobs.detail_inner_width;
    let header_style = if app.jobs.focus == JobsFocus::Detail {
        Style::tone(Tone::Brand).bold()
    } else {
        Style::tone(Tone::Dim).bold()
    };
    draw_segments(
        buf,
        detail_x,
        detail_area.y,
        detail_width,
        &[seg("Job detail", header_style)],
        false,
    );
    let content_y = detail_area.y + 1;
    let rows = detail_area.height.saturating_sub(1) as usize;
    if rows == 0 {
        return;
    }
    let detail_bottom = content_y + rows as u16;
    if app.profile.is_none() {
        draw_segments(
            buf,
            detail_x,
            content_y,
            detail_width,
            &[seg(
                "Set a profile with p to read job activity.",
                Style::tone(Tone::Dim),
            )],
            true,
        );
        return;
    }
    match &app.jobs.detail {
        DetailState::None => {
            draw_segments(
                buf,
                detail_x,
                content_y,
                detail_width,
                &[seg(
                    "Select a job to see its command and output.",
                    Style::tone(Tone::Dim),
                )],
                true,
            );
        }
        DetailState::Loading { id } => {
            let parts = [seg(
                format!("Loading {}…", text::inline(id)),
                Style::tone(Tone::Dim),
            )];
            draw_segments(buf, detail_x, content_y, detail_width, &parts, true);
        }
        DetailState::Error { message } => {
            for (offset, wrapped) in
                text::wrap_lines(&format!("✗ {message}"), detail_width as usize)
                    .into_iter()
                    .enumerate()
            {
                let y = content_y + offset as u16;
                if y >= detail_bottom {
                    break;
                }
                buf.put_str(detail_x, y, &wrapped, Style::tone(Tone::Error));
            }
        }
        DetailState::Loaded {
            detail: job_detail, ..
        } => {
            let lines = text::detail_lines(job_detail, detail_width as usize);
            let max_scroll = lines.len().saturating_sub(rows);
            let start = app.jobs.detail_scroll.min(max_scroll);
            for (offset, line) in lines.iter().skip(start).take(rows).enumerate() {
                if line.text.is_empty() {
                    continue;
                }
                let style = match line.kind {
                    DetailKind::Header => Style::tone(Tone::Title).bold(),
                    DetailKind::Section => Style::tone(Tone::Brand).bold(),
                    DetailKind::Body => Style::tone(Tone::White),
                    DetailKind::Placeholder => Style::tone(Tone::Dim),
                };
                buf.put_str(detail_x, content_y + offset as u16, &line.text, style);
            }
            if lines.len() > rows {
                let indicator = format!(
                    "{}-{} of {}",
                    start + 1,
                    (start + rows).min(lines.len()),
                    lines.len()
                );
                let indicator_width = text::text_width(&indicator) as u16;
                if detail_area.width >= indicator_width + 2 {
                    let indicator_x = detail_area.x + detail_area.width - 2 - indicator_width;
                    let header_end = detail_x + text::text_width("Job detail") as u16;
                    if indicator_x > header_end + 1 {
                        buf.put_str(
                            indicator_x,
                            detail_area.y,
                            &indicator,
                            Style::tone(Tone::Dim),
                        );
                    }
                }
            }
        }
    }
}

fn draw_job_row(
    app: &App,
    buf: &mut Buffer,
    job: &super::model::JobSummary,
    flat: usize,
    x: u16,
    y: u16,
    max_width: u16,
) {
    let selected = app.jobs.selected == Some(flat);
    let marker_style = if selected {
        Style::tone(Tone::Brand).bold()
    } else {
        Style::tone(Tone::Dim)
    };
    let id_style = if selected {
        Style::tone(Tone::Brand).bold()
    } else {
        Style::tone(Tone::White).bold()
    };
    let preview_style = if selected {
        Style::tone(Tone::White)
    } else {
        Style::tone(Tone::Dim)
    };
    let (icon, icon_tone) = state_marker(&job.state);
    let state_style = Style::tone(icon_tone);
    let dim = Style::tone(Tone::Dim);
    let id = text::inline(&job.id);
    let kind = text::inline(&job.kind);
    let state = text::inline(&job.state);
    let preview = text::inline(&job.preview);
    let parts = [
        seg(if selected { "▸ " } else { "  " }, marker_style),
        seg(format!("{icon} "), state_style),
        seg(id, id_style),
        seg("  ", dim),
        seg(kind, dim),
        seg(" · ", dim),
        seg(state, state_style),
        seg("  ", dim),
        seg(preview, preview_style),
    ];
    draw_segments(buf, x, y, max_width, &parts, true);
}

fn render_bottom(app: &App, screen: &Layout, buf: &mut Buffer) {
    let width = screen.viewport.width;
    if let Some(rect) = screen.message_row {
        if let Some(message) = &app.message {
            let (icon, style) = match message.kind {
                MessageKind::Ok => ("✓ ", Style::tone(Tone::Ok).bold()),
                MessageKind::Error => ("✗ ", Style::tone(Tone::Error).bold()),
                MessageKind::Info => ("• ", Style::tone(Tone::Brand).bold()),
            };
            let parts = [seg(icon, style), seg(text::inline(&message.text), style)];
            draw_segments(buf, 2, rect.y, width.saturating_sub(4), &parts, true);
        }
    }
    if let Some(rect) = screen.profile_field {
        let prefix = "  Profile  ";
        let prefix_width = text::text_width(prefix) as u16;
        let mut parts = vec![seg(prefix, Style::tone(Tone::Dim))];
        match &app.profile {
            Some(path) => {
                let clean = text::inline_path(&path.to_string_lossy());
                let room = width.saturating_sub(prefix_width + 2) as usize;
                parts.push(seg(text::fit_tail(&clean, room), Style::tone(Tone::White)));
            }
            None => {
                parts.push(seg("not set", Style::tone(Tone::Warn)));
                parts.push(seg("  · press p to set", Style::tone(Tone::Dim)));
            }
        }
        draw_segments(buf, 0, rect.y, width, &parts, true);
    }
    if let Some(rect) = screen.hints_row {
        let hints = hints_for(app);
        draw_segments(
            buf,
            2,
            rect.y,
            width.saturating_sub(4),
            &[seg(hints, Style::tone(Tone::Dim))],
            true,
        );
    }
}

fn hints_for(app: &App) -> &'static str {
    match app.screen {
        Screen::Menu => "↑/↓ or k/j move · Enter select · p profile · ? help · q quit",
        Screen::Status => "r refresh · p profile · ? help · Esc back · q quit",
        Screen::Version => "p profile · ? help · Esc back · q quit",
        Screen::Channels => {
            "c connect · d disconnect · r refresh · ↑/↓ PgUp/PgDn scroll · ? or Esc back · q quit"
        }
        Screen::Help | Screen::Tools | Screen::Profile => {
            "↑/↓ PgUp/PgDn scroll · ? or Esc back · q quit"
        }
        Screen::Jobs => match app.jobs.focus {
            JobsFocus::List => {
                "↑/↓ select · Enter detail · Tab pane · r refresh · Esc back · q quit"
            }
            JobsFocus::Detail => "↑/↓ PgUp/PgDn scroll · Tab list · Esc back · q quit",
        },
    }
}

fn render_editor(app: &App, buf: &mut Buffer) {
    let viewport = app.viewport;
    let text = app.editor.as_deref().unwrap_or_default();
    let top = viewport.height.saturating_sub(3);
    let blank = " ".repeat(viewport.width as usize);
    for row in top..viewport.height {
        buf.put_str(0, row, &blank, Style::PLAIN);
    }
    let max_width = viewport.width.saturating_sub(4);
    draw_segments(
        buf,
        2,
        top,
        max_width,
        &[
            seg("Profile path", Style::tone(Tone::Brand).bold()),
            seg("  v5 profile directory", Style::tone(Tone::Dim)),
        ],
        true,
    );
    let clean: String = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let input_width = max_width.saturating_sub(3) as usize;
    let shown = text::fit_tail(&clean, input_width);
    let mut parts = vec![seg("> ", Style::tone(Tone::Brand).bold())];
    if text.is_empty() {
        parts.push(seg("(not set)", Style::tone(Tone::Dim)));
    } else {
        parts.push(seg(shown, Style::tone(Tone::White)));
    }
    parts.push(seg("█", Style::tone(Tone::Brand).bold()));
    draw_segments(buf, 2, top + 1, max_width, &parts, false);
    draw_segments(
        buf,
        2,
        top + 2,
        max_width,
        &[seg(
            "Enter save · Esc cancel · Ctrl+U clear · paste supported",
            Style::tone(Tone::Dim),
        )],
        true,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::layout::{Target, hit_test};
    use crate::tui::model::{
        JobDetail, JobList, JobSummary, KeyCode, KeyPress, MouseAction, MouseInput,
    };
    use std::path::PathBuf;

    fn render_all(app: &mut App) -> String {
        let mut pages = Vec::new();
        let mut last = String::new();
        for step in 0..50 {
            app.info_scroll = step * 10;
            let page = render(app).to_text();
            if step > 0 && page == last {
                break;
            }
            pages.push(page.clone());
            last = page;
        }
        app.info_scroll = 0;
        pages.join("\n")
    }

    fn app_at(width: u16, height: u16) -> App {
        App::new(
            Some(PathBuf::from("/synthetic/comgu5")),
            Viewport { width, height },
            0,
        )
    }

    fn summary(id: &str, state: &str) -> JobSummary {
        JobSummary {
            id: id.to_owned(),
            kind: "exec".to_owned(),
            state: state.to_owned(),
            preview: format!("echo {id}"),
        }
    }

    fn detail(id: &str) -> JobDetail {
        JobDetail {
            id: id.to_owned(),
            kind: "exec".to_owned(),
            state: "succeeded".to_owned(),
            command: "echo hello".to_owned(),
            command_truncated: false,
            output: "hello\nworld".to_owned(),
            outcome_code: Some("succeeded".to_owned()),
        }
    }

    #[test]
    fn menu_render_shows_banner_selected_item_profile_and_hints() {
        let app = app_at(80, 24);
        let buffer = render(&app);
        let lines = buffer.to_lines();
        assert!(lines.iter().all(|line| text::text_width(line) <= 80));
        let text_out = lines.join("\n");
        assert!(text_out.contains(BANNER_PILL_TOP));
        assert!(text_out.contains("│ ● Welcome to ComGu-CLI │"));
        assert!(text_out.contains(BANNER_PILL_BOTTOM));
        for line in BANNER_WORDMARK {
            assert!(text_out.contains(line), "missing wordmark line {line}");
        }
        assert!(text_out.contains("Main menu"));
        for item in MenuItem::ALL {
            assert!(text_out.contains(item.label()), "missing {}", item.label());
        }
        assert!(text_out.contains("▸ Status"));
        assert!(!text_out.contains("▸ Start Core"));
        assert!(text_out.contains("Profile  /synthetic/comgu5"));
        assert!(text_out.contains("q quit"));
        assert!(!text_out.contains('\x1b'));
    }

    #[test]
    fn menu_hit_test_matches_the_rendered_row_for_every_item() {
        let mut app = app_at(80, 24);
        for expected in 0..MENU_ITEM_COUNT {
            app.menu_selected = expected;
            let buffer = render(&app);
            let lines = buffer.to_lines();
            let item = MenuItem::ALL[expected];
            let row = lines
                .iter()
                .position(|line| line.contains(&format!("▸ {:<10}", item.label())))
                .expect("selected menu item rendered");
            assert_eq!(
                hit_test(&app, 0, row as u16),
                Target::MenuItem(expected),
                "row {row} for {item:?}"
            );
            assert_eq!(hit_test(&app, 79, row as u16), Target::MenuItem(expected));
        }
        app.menu_selected = 1;
        let lines = render(&app).to_lines();
        assert!(lines.iter().any(|line| line.contains("▸ Start Core")));
        assert!(lines.iter().any(|line| line.contains("  Status")));
    }

    #[test]
    fn compact_and_too_small_renders_stay_within_bounds() {
        let compact = render(&app_at(60, 18)).to_lines();
        assert!(compact.iter().any(|line| line.contains(BANNER_PILL_TOP)));
        assert!(!compact.iter().any(|line| line.contains(BANNER_WORDMARK[0])));
        assert!(compact.iter().any(|line| line.contains("Quit")));

        let tiny = render(&app_at(30, 10)).to_lines();
        assert!(tiny[0].contains("Terminal too small"));
        assert!(tiny.iter().any(|line| line.contains("40x15")));
        assert!(tiny.iter().all(|line| text::text_width(line) <= 30));
    }

    #[test]
    fn profile_not_set_is_shown_as_a_warning() {
        let app = App::new(
            None,
            Viewport {
                width: 80,
                height: 24,
            },
            0,
        );
        let lines = render(&app).to_lines();
        let joined = lines.join("\n");
        assert!(joined.contains("Profile  not set"));
        assert!(joined.contains("press p to set"));
    }

    #[test]
    fn status_render_shows_live_fields_and_age() {
        let mut app = app_at(80, 24);
        app.open_status();
        app.on_status_result(crate::tui::model::StatusOutcome::Running, 100);
        app.tick(3_100);
        let lines = render(&app).to_lines();
        let joined = lines.join("\n");
        assert!(joined.contains("[← Back]"));
        assert!(joined.contains("ComGu-CLI · Core status"));
        assert!(joined.contains("● Core    running"));
        assert!(joined.contains("● Lease   held"));
        assert!(joined.contains("● Storage not_opened (not opened yet)"));
        assert!(joined.contains("○ Version not reported by Core yet"));
        assert!(joined.contains("Updated 3s ago"));
        assert!(joined.contains("r refresh now"));
    }

    #[test]
    fn status_render_shows_reported_core_version() {
        let mut app = app_at(80, 24);
        app.open_status();
        app.on_status_report(
            crate::tui::model::StatusOutcome::Running,
            Some("5.0.0-dev.0".to_owned()),
            0,
        );
        let joined = render(&app).to_text();
        assert!(joined.contains("● Version 5.0.0-dev.0"));
        assert!(!joined.contains("not reported by Core yet"));
        app.on_status_report(crate::tui::model::StatusOutcome::Running, None, 10);
        let joined = render(&app).to_text();
        assert!(joined.contains("○ Version not reported by Core yet"));
        app.on_status_report(
            crate::tui::model::StatusOutcome::NotRunning(
                "No ComGu Core owns this profile.".to_owned(),
            ),
            Some("5.0.0-dev.0".to_owned()),
            20,
        );
        let joined = render(&app).to_text();
        assert!(!joined.contains("5.0.0-dev.0"));
    }

    #[test]
    fn status_render_shows_unavailable_and_error_states() {
        let mut app = app_at(80, 24);
        app.open_status();
        app.on_status_result(
            crate::tui::model::StatusOutcome::NotRunning(
                "No ComGu Core owns this profile.".to_owned(),
            ),
            0,
        );
        let joined = render(&app).to_text();
        assert!(joined.contains("○ Core    not running"));
        assert!(joined.contains("No ComGu Core owns this profile."));

        app.on_status_result(
            crate::tui::model::StatusOutcome::Error("ComGu control token refused.".to_owned()),
            10,
        );
        let joined = render(&app).to_text();
        assert!(joined.contains("✗ Core    unavailable"));
        assert!(joined.contains("ComGu control token refused."));

        let unset = App::new(
            None,
            Viewport {
                width: 80,
                height: 24,
            },
            0,
        );
        let mut unset = unset;
        unset.open_status();
        let joined = render(&unset).to_text();
        assert!(joined.contains("Profile not set"));
        assert!(joined.contains("Press p to type the v5 profile path"));
    }

    #[test]
    fn jobs_render_lists_running_before_history_and_shows_detail() {
        let mut app = app_at(80, 24);
        let list = JobList {
            running: vec![summary("job-3", "running")],
            history: vec![summary("job-2", "succeeded"), summary("job-1", "failed")],
            truncated: false,
        };
        let _ = app.on_jobs_list_result(Ok(list), 0);
        app.on_detail_result("job-3", Ok(detail("job-3")), 1);
        app.open_jobs();
        let buffer = render(&app);
        let lines = buffer.to_lines();
        let joined = lines.join("\n");
        let running_pos = joined.find("▾ Running (1)").unwrap();
        let history_pos = joined.find("▾ History (2)").unwrap();
        assert!(running_pos < history_pos);
        let job3 = joined.find("▸ ● job-3").expect("selected job row");
        let job2 = joined.find("✓ job-2").expect("history job row");
        let job1 = joined.find("✗ job-1").expect("history job row");
        assert!(job3 < job2 && job2 < job1);
        assert!(joined.contains("echo job-3"));
        assert!(joined.contains("job-3 · exec · succeeded"));
        assert!(joined.contains("Command"));
        assert!(joined.contains("echo hello"));
        assert!(joined.contains("Output"));
        assert!(joined.contains("hello"));
        assert!(joined.contains("world"));
        assert!(lines.iter().all(|line| text::text_width(line) <= 80));
    }

    #[test]
    fn jobs_hit_test_maps_rendered_job_rows_to_their_flat_index() {
        let mut app = app_at(80, 24);
        let list = JobList {
            running: vec![summary("job-3", "running")],
            history: vec![summary("job-2", "succeeded"), summary("job-1", "failed")],
            truncated: false,
        };
        let _ = app.on_jobs_list_result(Ok(list), 0);
        app.open_jobs();
        let lines = render(&app).to_lines();
        let row_for = |needle: &str| -> u16 {
            lines
                .iter()
                .position(|line| line.contains(needle))
                .expect(needle) as u16
        };
        let row3 = row_for("● job-3");
        let row2 = row_for("✓ job-2");
        let row1 = row_for("✗ job-1");
        let header = row_for("▾ Running (1)");
        assert_eq!(hit_test(&app, 3, row3), Target::JobRow(0));
        assert_eq!(hit_test(&app, 3, row2), Target::JobRow(1));
        assert_eq!(hit_test(&app, 3, row1), Target::JobRow(2));
        assert_eq!(hit_test(&app, 3, header), Target::JobsList);
        // Clicking the first job row selects it through the real mouse path.
        let effects = app.handle_mouse(
            MouseInput {
                action: MouseAction::LeftClick,
                column: 5,
                row: row1,
            },
            100,
        );
        assert_eq!(app.jobs.selected, Some(2));
        assert!(matches!(
            effects.as_slice(),
            [crate::tui::model::Effect::FetchDetail(_, id)] if id == "job-1"
        ));
    }

    #[test]
    fn jobs_render_shows_empty_loading_and_error_states() {
        let mut app = app_at(80, 24);
        app.open_jobs();
        let joined = render(&app).to_text();
        assert!(joined.contains("Loading jobs…"));

        let _ = app.on_jobs_list_result(
            Ok(JobList {
                running: Vec::new(),
                history: Vec::new(),
                truncated: false,
            }),
            1,
        );
        let joined = render(&app).to_text();
        assert!(joined.contains("No jobs recorded yet."));

        let _ = app.on_jobs_list_result(Err("No ComGu Core owns this profile.".to_owned()), 2);
        let joined = render(&app).to_text();
        assert!(joined.contains("✗ No ComGu Core owns this profile."));

        let no_profile = App::new(
            None,
            Viewport {
                width: 80,
                height: 24,
            },
            0,
        );
        let mut no_profile = no_profile;
        no_profile.open_jobs();
        let joined = render(&no_profile).to_text();
        assert!(joined.contains("Profile not set"));
    }

    #[test]
    fn jobs_render_uses_two_columns_and_scrolls_detail_output() {
        let mut app = app_at(120, 30);
        let long_output = (0..40)
            .map(|index| format!("line {index:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        let list = JobList {
            running: Vec::new(),
            history: vec![summary("job-9", "succeeded")],
            truncated: false,
        };
        let _ = app.on_jobs_list_result(Ok(list), 0);
        let detail = JobDetail {
            output: long_output,
            ..detail("job-9")
        };
        app.on_detail_result("job-9", Ok(detail), 1);
        app.open_jobs();
        let lines = render(&app).to_lines();
        let job_row = lines
            .iter()
            .position(|line| line.contains("✓ job-9"))
            .unwrap();
        assert!(lines[job_row].contains("│"));
        assert!(lines[job_row].contains("job-9 · exec · succeeded"));

        app.jobs.focus = JobsFocus::Detail;
        let _ = app.handle_key(KeyPress::plain(KeyCode::End), 2);
        let lines = render(&app).to_lines();
        let joined = lines.join("\n");
        assert!(joined.contains("line 39"));
        assert!(joined.contains("Job detail"));
        assert!(lines.iter().all(|line| text::text_width(line) <= 120));
    }

    #[test]
    fn help_render_scrolls_and_stays_within_width() {
        let mut app = app_at(80, 24);
        app.open_help();
        let first = render(&app).to_text();
        assert!(first.contains("ComGu-CLI dashboard"));
        assert!(first.contains("Keyboard and mouse reference"));
        assert!(first.contains("[← Back]"));
        app.info_scroll = 10_000;
        let last_lines = render(&app).to_lines();
        let last = last_lines.join("\n");
        assert!(last.contains("--no-tui"));
        assert!(last_lines.iter().all(|line| text::text_width(line) <= 80));
        assert!(!last.contains("Keyboard and mouse reference"));
    }

    #[test]
    fn version_render_shows_version_and_commands() {
        let mut app = app_at(80, 24);
        app.open_version();
        let joined = render(&app).to_text();
        assert!(joined.contains("ComGu-CLI 5.0.0-dev.0"));
        assert!(joined.contains("Native v5 CLI · interactive dashboard"));
        assert!(joined.contains("version · status · start · stop"));
        assert!(joined.contains("[← Back]"));
    }

    #[test]
    fn message_row_renders_action_results() {
        let mut app = app_at(80, 24);
        app.set_message(MessageKind::Ok, "Stop requested.");
        assert!(render(&app).to_text().contains("✓ Stop requested."));
        app.set_message(MessageKind::Error, "No ComGu Core owns this profile.");
        assert!(
            render(&app)
                .to_text()
                .contains("✗ No ComGu Core owns this profile.")
        );
        app.message = None;
        let lines = render(&app).to_lines();
        assert!(!lines.iter().any(|line| line.contains("Stop requested.")));
    }

    #[test]
    fn editor_overlay_shows_path_input_and_cursor() {
        let mut app = app_at(80, 24);
        let _ = app.handle_key(KeyPress::plain(KeyCode::Char('p')), 0);
        let joined = render(&app).to_text();
        assert!(joined.contains("Profile path"));
        assert!(joined.contains("> /synthetic/comgu5█"));
        assert!(joined.contains("Enter save · Esc cancel"));
        let _ = app.handle_key(KeyPress::plain(KeyCode::Backspace), 1);
        let joined = render(&app).to_text();
        assert!(joined.contains("> /synthetic/comgu█"));
    }

    #[test]
    fn buffer_handles_wide_combining_and_clipped_text() {
        let mut buffer = Buffer::new(Viewport {
            width: 6,
            height: 2,
        });
        buffer.put_str(0, 0, "ab日本c", Style::PLAIN);
        let lines = buffer.to_lines();
        assert_eq!(lines[0], "ab日本");
        buffer.put_str(0, 1, "e\u{0301}\u{1F600}x", Style::PLAIN);
        let lines = buffer.to_lines();
        assert_eq!(lines[1], "e\u{0301}\u{1F600}x");
        assert!(buffer.cell(3, 0).continuation);
        assert_eq!(buffer.cell(2, 0).text, "日");
        assert_eq!(buffer.cell(0, 1).text, "e\u{0301}");
    }

    #[test]
    fn draw_segments_adds_ellipsis_when_clipped() {
        let mut buffer = Buffer::new(Viewport {
            width: 6,
            height: 1,
        });
        let parts = [
            seg("abc", Style::tone(Tone::White)),
            seg("defgh", Style::tone(Tone::Dim)),
        ];
        draw_segments(&mut buffer, 0, 0, 6, &parts, true);
        assert_eq!(buffer.to_lines()[0], "abcde…");
    }

    #[test]
    fn tools_render_is_honest_about_live_state_and_lists_the_static_surface() {
        let mut app = app_at(80, 24);
        app.open_tools();
        let buffer = render(&app);
        let lines = buffer.to_lines();
        assert!(lines.iter().all(|line| text::text_width(line) <= 80));
        let joined = render_all(&mut app);
        assert!(joined.contains("[← Back]"));
        assert!(joined.contains("ComGu-CLI · Tools"));
        assert!(joined.contains("not reported by Core yet"));
        for tool in [
            "read",
            "view_image",
            "find",
            "apply_patch",
            "exec_command",
            "write_stdin",
            "observe",
            "computer",
        ] {
            assert!(joined.contains(tool), "missing tool {tool}");
        }
        assert!(joined.contains("chat-on-steroids-gemini"));
        app.info_scroll = 10_000;
        let scrolled = render(&app).to_text();
        assert!(scrolled.contains("serverInfo.name chat-on-steroids-gemini"));
        assert!(!scrolled.contains("Live tool surface"));
    }

    #[test]
    fn channels_render_shows_live_core_and_honest_channel_states() {
        let mut app = app_at(80, 24);
        app.open_channels();
        app.on_status_result(crate::tui::model::StatusOutcome::Running, 0);
        let buffer = render(&app);
        let lines = buffer.to_lines();
        assert!(lines.iter().all(|line| text::text_width(line) <= 80));
        let joined = render_all(&mut app);
        assert!(joined.contains("ComGu-CLI · Channels"));
        assert!(joined.contains("Core running · Lease held · Storage not_opened"));
        for channel in [
            "ChatGPT · Core surface",
            "ChatGPT · Desktop surface",
            "Gemini · combined gateway",
            "OpenAI tunnel (OAI)",
            "Tailscale",
            "zrok2",
        ] {
            assert!(joined.contains(channel), "missing {channel}");
        }
        assert!(joined.matches("not reported by Core yet").count() >= 6);

        app.on_status_result(
            crate::tui::model::StatusOutcome::NotRunning(
                "No ComGu Core owns this profile.".to_owned(),
            ),
            10,
        );
        let joined = render(&app).to_text();
        assert!(joined.contains("Core not running"));
        // The channel rows remain honest even when the Core is down.
        assert!(joined.contains("not reported by Core yet"));
    }

    #[test]
    fn profile_render_shows_path_admission_cli_reference_and_wire_methods() {
        let mut app = app_at(80, 24);
        app.open_profile();
        app.on_status_result(crate::tui::model::StatusOutcome::Running, 0);
        let buffer = render(&app);
        let lines = buffer.to_lines();
        assert!(lines.iter().all(|line| text::text_width(line) <= 80));
        let joined = render_all(&mut app);
        assert!(joined.contains("ComGu-CLI · Profile and settings"));
        assert!(joined.contains("/synthetic/comgu5"));
        assert!(joined.contains("Admitted: the Core answered the authenticated status request."));
        assert!(joined.contains("not reported by Core yet"));
        assert!(flat(&joined).contains(
            "status · shutdown · connect · disconnect · activity.list · activity.detail"
        ));
        assert!(joined.contains("--json"));

        app.info_scroll = 10_000;
        let last = render(&app).to_text();
        assert!(flat(&last).contains("tools.state · connections.state · settings.summary"));
    }

    fn flat(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn sample_grants() -> comgu_local_control::state::CapabilityGrants {
        comgu_local_control::state::CapabilityGrants {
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
        }
    }

    fn sample_tools() -> comgu_local_control::state::ToolsStateData {
        comgu_local_control::state::ToolsStateData {
            surfaces: vec![
                comgu_local_control::state::SurfaceState {
                    surface: "core".to_owned(),
                    server_name: "chat-on-steroids-core".to_owned(),
                    tools: vec![
                        comgu_local_control::state::ToolState {
                            name: "read".to_owned(),
                            live: true,
                        },
                        comgu_local_control::state::ToolState {
                            name: "find".to_owned(),
                            live: false,
                        },
                    ],
                    capabilities: sample_grants(),
                },
                comgu_local_control::state::SurfaceState {
                    surface: "desktop".to_owned(),
                    server_name: "chat-on-steroids-desktop".to_owned(),
                    tools: Vec::new(),
                    capabilities: sample_grants(),
                },
                comgu_local_control::state::SurfaceState {
                    surface: "gemini".to_owned(),
                    server_name: "chat-on-steroids-gemini".to_owned(),
                    tools: vec![comgu_local_control::state::ToolState {
                        name: "read".to_owned(),
                        live: true,
                    }],
                    capabilities: sample_grants(),
                },
            ],
        }
    }

    fn sample_connections() -> comgu_local_control::state::ConnectionsStateData {
        comgu_local_control::state::ConnectionsStateData {
            channels: comgu_local_control::state::CHANNELS
                .into_iter()
                .map(|channel| comgu_local_control::state::ChannelState {
                    channel: channel.to_owned(),
                    state: if matches!(channel, "chatgpt_core" | "chatgpt_desktop") {
                        "listening".to_owned()
                    } else {
                        "not_configured".to_owned()
                    },
                    detail: if channel == "dotmai" {
                        "No distinct Dotmai transport is shipped in v5.".to_owned()
                    } else {
                        "synthetic channel state".to_owned()
                    },
                })
                .collect(),
        }
    }

    fn sample_settings() -> comgu_local_control::state::SettingsSummaryData {
        comgu_local_control::state::SettingsSummaryData {
            profile: "/synthetic/comgu5".to_owned(),
            admission: "admitted".to_owned(),
            lease: "held".to_owned(),
            approved_roots: vec![comgu_local_control::state::ApprovedRootSummary {
                alias: "project".to_owned(),
                path: "/synthetic/project".to_owned(),
            }],
            desktop_backend: false,
            max_concurrent_jobs: 2,
            exec_max_sessions: 64,
            exec_output_limit: 1024 * 1024,
            log_limit_bytes: 64 * 1024,
            read_only: false,
            connections: comgu_local_control::state::ConnectionFlags::default(),
        }
    }

    #[test]
    fn tools_render_shows_reported_surface_state_and_keeps_unreported_honest() {
        let mut app = app_at(80, 24);
        app.open_tools();
        let unreported = render_all(&mut app);
        assert!(unreported.contains("not reported by Core yet"));
        app.on_tools_result(Ok(sample_tools()), 10);
        let joined = render_all(&mut app);
        assert!(joined.contains("Core · chat-on-steroids-core"));
        assert!(joined.contains("Desktop · chat-on-steroids-desktop"));
        assert!(joined.contains("Gemini combined · chat-on-steroids-gemini"));
        assert!(joined.contains("read · live"));
        assert!(joined.contains("find · disabled"));
        assert!(joined.contains("No tools exposed yet"));
        assert!(flat(&joined).contains(
            "Grants: browse, search, read, metadata, create, edit, move_file, delete_file, command"
        ));
        assert!(
            flat(&joined).contains("Not granted: screen, control, clipboard_read, clipboard_write")
        );
        assert!(!joined.contains("not reported by Core yet"));
        app.on_tools_result(Err("No ComGu Core owns this profile.".to_owned()), 20);
        let failed = render_all(&mut app);
        assert!(failed.contains("not reported by Core yet"));
        assert!(failed.contains("No ComGu Core owns this profile."));
    }

    #[test]
    fn channels_render_shows_reported_channel_states() {
        let mut app = app_at(80, 24);
        app.open_channels();
        app.on_status_report(
            crate::tui::model::StatusOutcome::Running,
            Some("5.0.0-dev.0".to_owned()),
            0,
        );
        app.on_connections_result(Ok(sample_connections()), 10);
        let joined = render_all(&mut app);
        assert!(joined.contains("ChatGPT · Core surface"));
        assert!(joined.contains("listening"));
        assert!(joined.contains("not_configured"));
        assert!(joined.contains("No distinct Dotmai transport is shipped in v5."));
        assert!(!joined.contains("not reported by Core yet"));
    }

    #[test]
    fn profile_render_shows_reported_settings_summary() {
        let mut app = app_at(80, 24);
        app.open_profile();
        app.on_status_report(
            crate::tui::model::StatusOutcome::Running,
            Some("5.0.0-dev.0".to_owned()),
            0,
        );
        app.on_settings_result(Ok(sample_settings()), 10);
        let joined = render_all(&mut app);
        assert!(joined.contains("Profile (Core): /synthetic/comgu5"));
        assert!(joined.contains("Admission: admitted"));
        assert!(joined.contains("Lease: held"));
        assert!(joined.contains("project → /synthetic/project"));
        assert!(joined.contains("Desktop backend: not wired"));
        assert!(joined.contains("Jobs: max_concurrent 2"));
        assert!(flat(&joined).contains("tools.state · connections.state · settings.summary"));
        assert!(!joined.contains("not reported by Core yet"));
    }
}
