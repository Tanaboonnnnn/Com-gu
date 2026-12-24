//! Live terminal runtime for the interactive dashboard: crossterm setup and
//! teardown (raw mode, alternate screen, mouse capture, bracketed paste),
//! the event loop, effect execution against the existing local-control
//! client and the owned `start` child process.
//!
//! All terminal state is restored through an RAII guard and a panic hook so
//! quit, errors and panics never leave the terminal in raw mode or on the
//! alternate screen.

use std::collections::VecDeque;
use std::env;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, ExitCode, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyCode as CrosstermKeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton,
    MouseEvent, MouseEventKind,
};
use crossterm::style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor};
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{cursor, execute, queue};

use super::app::App;
use super::model::{
    Effect, JobList, KeyCode, KeyPress, MouseAction, MouseInput, StatusOutcome, Viewport,
};
use super::render::{self, Buffer, Tone};
use crate::style::{self, ColorDepth};

const TICK: Duration = Duration::from_millis(200);
const STOP_WAIT: Duration = Duration::from_secs(2);

/// Run the interactive dashboard on the current terminal.
///
/// Colour depth comes from COMG-34's shared `style::depth` decision:
/// `--no-color`, `NO_COLOR`, or `TERM=dumb` render the dashboard with
/// attributes only (still interactive), otherwise 24-bit, 256-colour or
/// 16-colour follows the terminal.
pub fn run(profile: Option<PathBuf>, no_color: bool) -> ExitCode {
    let depth = style::depth(
        true,
        no_color,
        env::var_os("NO_COLOR").as_deref(),
        env::var_os("TERM").as_deref(),
        env::var_os("COLORTERM").as_deref(),
    );
    install_panic_hook();
    let mut session = match TerminalSession::enter() {
        Ok(session) => session,
        Err(_) => {
            eprintln!("ComGu-CLI dashboard could not start: terminal setup failed.");
            return ExitCode::FAILURE;
        }
    };
    let result = event_loop(profile, depth);
    session.restore();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("ComGu-CLI dashboard stopped with a terminal error.");
            ExitCode::FAILURE
        }
    }
}

static TERMINAL_ACTIVE: AtomicBool = AtomicBool::new(false);

struct TerminalSession {
    raw: bool,
    alternate: bool,
    mouse: bool,
    paste: bool,
}

impl TerminalSession {
    fn enter() -> io::Result<Self> {
        let mut session = Self {
            raw: false,
            alternate: false,
            mouse: false,
            paste: false,
        };
        terminal::enable_raw_mode()?;
        session.raw = true;
        let mut out = io::stdout();
        execute!(out, EnterAlternateScreen)?;
        session.alternate = true;
        execute!(out, EnableMouseCapture)?;
        session.mouse = true;
        execute!(out, EnableBracketedPaste)?;
        session.paste = true;
        execute!(out, cursor::Hide)?;
        out.flush()?;
        TERMINAL_ACTIVE.store(true, Ordering::SeqCst);
        Ok(session)
    }

    fn restore(&mut self) {
        if !self.raw && !self.alternate && !self.mouse && !self.paste {
            return;
        }
        let mut out = io::stdout();
        if self.paste {
            let _ = queue!(out, DisableBracketedPaste);
            self.paste = false;
        }
        if self.mouse {
            let _ = queue!(out, DisableMouseCapture);
            self.mouse = false;
        }
        if self.alternate {
            let _ = queue!(out, LeaveAlternateScreen);
            self.alternate = false;
        }
        if self.raw {
            let _ = terminal::disable_raw_mode();
            self.raw = false;
        }
        let _ = queue!(out, cursor::Show);
        let _ = out.flush();
        TERMINAL_ACTIVE.store(false, Ordering::SeqCst);
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.restore();
    }
}

fn restore_terminal_from_hook() {
    let mut out = io::stdout();
    let _ = queue!(out, DisableBracketedPaste);
    let _ = queue!(out, DisableMouseCapture);
    let _ = queue!(out, LeaveAlternateScreen);
    let _ = terminal::disable_raw_mode();
    let _ = queue!(out, cursor::Show);
    let _ = out.flush();
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if TERMINAL_ACTIVE.swap(false, Ordering::SeqCst) {
            restore_terminal_from_hook();
        }
        previous(info);
    }));
}

fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

pub fn convert_key(event: KeyEvent) -> Option<KeyPress> {
    if event.kind == KeyEventKind::Release {
        return None;
    }
    let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
    let alt = event.modifiers.contains(KeyModifiers::ALT);
    let code = match event.code {
        CrosstermKeyCode::Char(ch) => KeyCode::Char(ch),
        CrosstermKeyCode::Up => KeyCode::Up,
        CrosstermKeyCode::Down => KeyCode::Down,
        CrosstermKeyCode::Left => KeyCode::Left,
        CrosstermKeyCode::Right => KeyCode::Right,
        CrosstermKeyCode::Home => KeyCode::Home,
        CrosstermKeyCode::End => KeyCode::End,
        CrosstermKeyCode::PageUp => KeyCode::PageUp,
        CrosstermKeyCode::PageDown => KeyCode::PageDown,
        CrosstermKeyCode::Enter => KeyCode::Enter,
        CrosstermKeyCode::Esc => KeyCode::Esc,
        CrosstermKeyCode::Tab => KeyCode::Tab,
        CrosstermKeyCode::BackTab => KeyCode::BackTab,
        CrosstermKeyCode::Backspace => KeyCode::Backspace,
        CrosstermKeyCode::Delete => KeyCode::Delete,
        CrosstermKeyCode::Insert => KeyCode::Insert,
        CrosstermKeyCode::F(number) => KeyCode::F(number),
        _ => KeyCode::Other,
    };
    Some(KeyPress { code, ctrl, alt })
}

pub fn convert_mouse(event: MouseEvent) -> Option<MouseInput> {
    let action = match event.kind {
        MouseEventKind::Down(MouseButton::Left) => MouseAction::LeftClick,
        MouseEventKind::Down(MouseButton::Right) => MouseAction::RightClick,
        MouseEventKind::ScrollUp => MouseAction::ScrollUp,
        MouseEventKind::ScrollDown => MouseAction::ScrollDown,
        _ => return None,
    };
    Some(MouseInput {
        action,
        column: event.column,
        row: event.row,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NamedColor {
    Cyan,
    Green,
    White,
    Grey,
    Yellow,
    Red,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaintColor {
    Default,
    Rgb(u8, u8, u8),
    Ansi256(u8),
    Named(NamedColor),
}

fn resolve_color(tone: Option<Tone>, depth: ColorDepth) -> PaintColor {
    let Some(tone) = tone else {
        return PaintColor::Default;
    };
    match depth {
        ColorDepth::Plain => PaintColor::Default,
        ColorDepth::TrueColor => {
            let (red, green, blue) = render::tone_rgb(tone);
            PaintColor::Rgb(red, green, blue)
        }
        ColorDepth::Ansi256 => PaintColor::Ansi256(render::tone_ansi256(tone)),
        ColorDepth::Ansi16 => PaintColor::Named(match tone {
            Tone::Brand | Tone::Accent => NamedColor::Cyan,
            Tone::Ok => NamedColor::Green,
            Tone::Title | Tone::White => NamedColor::White,
            Tone::Dim => NamedColor::Grey,
            Tone::Warn => NamedColor::Yellow,
            Tone::Error => NamedColor::Red,
        }),
    }
}

fn crossterm_color(color: PaintColor) -> Option<Color> {
    match color {
        PaintColor::Default => None,
        PaintColor::Rgb(r, g, b) => Some(Color::Rgb { r, g, b }),
        PaintColor::Ansi256(index) => Some(Color::AnsiValue(index)),
        PaintColor::Named(named) => Some(match named {
            NamedColor::Cyan => Color::DarkCyan,
            NamedColor::Green => Color::DarkGreen,
            NamedColor::White => Color::White,
            NamedColor::Grey => Color::Grey,
            NamedColor::Yellow => Color::Yellow,
            NamedColor::Red => Color::Red,
        }),
    }
}

fn paint(buffer: &Buffer, depth: ColorDepth) -> io::Result<()> {
    let mut out = io::stdout().lock();
    for y in 0..buffer.height() {
        queue!(out, cursor::MoveTo(0, y))?;
        let mut current: Option<(PaintColor, bool, bool, bool)> = None;
        let mut run = String::new();
        for x in 0..buffer.width() {
            let cell = buffer.cell(x, y);
            if cell.continuation {
                continue;
            }
            let color = resolve_color(cell.style.tone, depth);
            let key = (color, cell.style.bold, cell.style.dim, cell.style.reverse);
            if current != Some(key) {
                if !run.is_empty() {
                    queue!(out, Print(std::mem::take(&mut run)))?;
                }
                queue!(out, SetAttribute(Attribute::Reset))?;
                if let Some(color) = crossterm_color(color) {
                    queue!(out, SetForegroundColor(color))?;
                }
                if cell.style.bold {
                    queue!(out, SetAttribute(Attribute::Bold))?;
                }
                if cell.style.dim {
                    queue!(out, SetAttribute(Attribute::Dim))?;
                }
                if cell.style.reverse {
                    queue!(out, SetAttribute(Attribute::Reverse))?;
                }
                current = Some(key);
            }
            run.push_str(&cell.text);
        }
        if !run.is_empty() {
            queue!(out, Print(run))?;
        }
    }
    queue!(
        out,
        SetAttribute(Attribute::Reset),
        ResetColor,
        cursor::MoveTo(0, 0)
    )?;
    out.flush()
}

struct OwnedCore {
    profile: PathBuf,
    child: Child,
    stderr: Option<ChildStderr>,
}

struct Runner {
    depth: ColorDepth,
    owned: Option<OwnedCore>,
}

impl Runner {
    fn new(depth: ColorDepth) -> Self {
        Self { depth, owned: None }
    }

    fn draw(&self, app: &App) -> io::Result<()> {
        paint(&render::render(app), self.depth)
    }

    fn spawn_owner_start(profile: &Path) -> io::Result<(Child, Option<ChildStderr>)> {
        let executable = env::current_exe()?;
        let mut child = Command::new(executable)
            .arg("start")
            .arg("--profile")
            .arg(profile.as_os_str())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let stderr = child.stderr.take();
        Ok((child, stderr))
    }

    fn poll_owned_core(&mut self, app: &mut App, now: u64) {
        let exited = match self.owned.as_mut() {
            Some(owned) => match owned.child.try_wait() {
                Ok(Some(status)) => {
                    let mut stderr = String::new();
                    if let Some(mut pipe) = owned.stderr.take() {
                        let _ = pipe.read_to_string(&mut stderr);
                    }
                    Some((status.code(), stderr))
                }
                Ok(None) => None,
                Err(_) => {
                    if let Some(mut owned) = self.owned.take() {
                        let _ = owned.child.kill();
                        let _ = owned.child.wait();
                    }
                    Some((None, String::new()))
                }
            },
            None => None,
        };
        if let Some((code, stderr)) = exited {
            self.owned = None;
            app.on_core_exited(code, &stderr, now);
        }
    }

    fn shutdown_owned_core(&mut self) {
        let Some(mut owned) = self.owned.take() else {
            return;
        };
        if crate::client::stop_result(&owned.profile).is_ok() {
            let deadline = Instant::now() + STOP_WAIT;
            loop {
                match owned.child.try_wait() {
                    Ok(Some(_)) => return,
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    _ => break,
                }
            }
        }
        let _ = owned.child.kill();
        let _ = owned.child.wait();
    }

    fn reconcile_owned(&mut self, app: &mut App, quitting: bool) {
        if quitting {
            self.shutdown_owned_core();
            return;
        }
        let stale_profile = self
            .owned
            .as_ref()
            .is_some_and(|owned| app.profile.as_deref() != Some(owned.profile.as_path()));
        if stale_profile {
            self.shutdown_owned_core();
            app.on_core_exited(Some(0), "", now_ms());
        }
    }

    fn execute(&mut self, effect: Effect, app: &mut App) -> Vec<Effect> {
        let now = now_ms();
        match effect {
            Effect::Quit => Vec::new(),
            Effect::FetchStatus(profile) => {
                let (outcome, version) = match crate::client::status_report_result(&profile) {
                    Ok(report) => (StatusOutcome::Running, report.version),
                    Err(error) if error == crate::client::ControlFailure::NoOwner => {
                        (StatusOutcome::NotRunning(error.message().to_owned()), None)
                    }
                    Err(error) => (StatusOutcome::Error(error.message().to_owned()), None),
                };
                app.on_status_report(outcome, version, now);
                Vec::new()
            }
            Effect::StopCore(profile) => {
                let result = crate::client::stop_result(&profile)
                    .map(|_| "Stop requested.".to_owned())
                    .map_err(|error| error.message().to_owned());
                app.on_action_result(result, now);
                Vec::new()
            }
            Effect::Connect(profile) => {
                let result = crate::client::connect_result(&profile)
                    .map(|_| "Connect requested.".to_owned())
                    .map_err(|error| error.message().to_owned());
                app.on_connection_action_result(result, now)
            }
            Effect::Disconnect(profile) => {
                let result = crate::client::disconnect_result(&profile)
                    .map(|_| "Disconnected.".to_owned())
                    .map_err(|error| error.message().to_owned());
                app.on_connection_action_result(result, now)
            }
            Effect::StartCore(profile) => {
                if self.owned.is_some() {
                    return Vec::new();
                }
                match Self::spawn_owner_start(&profile) {
                    Ok((child, stderr)) => {
                        self.owned = Some(OwnedCore {
                            profile,
                            child,
                            stderr,
                        });
                        app.on_core_launched(now);
                    }
                    Err(error) => {
                        app.on_core_spawn_failed(
                            &format!("Could not start ComGu Core: {error}"),
                            now,
                        );
                    }
                }
                Vec::new()
            }
            Effect::FetchJobs(profile) => {
                let result = crate::client::activity_list_result(&profile).map(|list| JobList {
                    running: list.running.into_iter().map(Into::into).collect(),
                    history: list.history.into_iter().map(Into::into).collect(),
                    truncated: list.truncated,
                });
                app.on_jobs_list_result(result, now)
            }
            Effect::FetchDetail(profile, id) => {
                let result = crate::client::activity_detail_result(&profile, &id).map(Into::into);
                app.on_detail_result(&id, result, now);
                Vec::new()
            }
            Effect::FetchTools(profile) => {
                let result = crate::client::tools_state_result(&profile);
                app.on_tools_result(result, now);
                Vec::new()
            }
            Effect::FetchConnections(profile) => {
                let result = crate::client::connections_state_result(&profile);
                app.on_connections_result(result, now);
                Vec::new()
            }
            Effect::FetchSettings(profile) => {
                let result = crate::client::settings_summary_result(&profile);
                app.on_settings_result(result, now);
                Vec::new()
            }
        }
    }
}

fn event_loop(profile: Option<PathBuf>, depth: ColorDepth) -> io::Result<()> {
    let (cols, rows) = terminal::size()?;
    let now = now_ms();
    let mut app = App::new(
        profile,
        Viewport {
            width: cols.max(1),
            height: rows.max(1),
        },
        now,
    );
    let mut runner = Runner::new(depth);
    loop {
        if app.take_dirty() {
            runner.draw(&app)?;
        }
        let mut effects: Vec<Effect> = Vec::new();
        if event::poll(TICK)? {
            loop {
                match event::read()? {
                    Event::Key(key) => {
                        if let Some(press) = convert_key(key) {
                            effects.extend(app.handle_key(press, now_ms()));
                        }
                    }
                    Event::Mouse(mouse) => {
                        if let Some(input) = convert_mouse(mouse) {
                            effects.extend(app.handle_mouse(input, now_ms()));
                        }
                    }
                    Event::Paste(text) => app.handle_paste(&text),
                    Event::Resize(cols, rows) => app.set_viewport(Viewport {
                        width: cols.max(1),
                        height: rows.max(1),
                    }),
                    _ => {}
                }
                if !event::poll(Duration::from_millis(0))? {
                    break;
                }
            }
        }
        runner.poll_owned_core(&mut app, now_ms());
        effects.extend(app.tick(now_ms()));
        let mut queue: VecDeque<Effect> = effects.into();
        let mut quit = false;
        while let Some(effect) = queue.pop_front() {
            if matches!(effect, Effect::Quit) {
                quit = true;
                break;
            }
            let follow = runner.execute(effect, &mut app);
            queue.extend(follow);
        }
        runner.reconcile_owned(&mut app, quit);
        if quit {
            break;
        }
        runner.poll_owned_core(&mut app, now_ms());
    }
    Ok(())
}

/// Text helpers re-exported for the live layer's unit tests.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::render::Tone;

    #[test]
    fn tone_mapping_matches_the_palette_and_fallbacks() {
        for tone in [
            Tone::Brand,
            Tone::Accent,
            Tone::Ok,
            Tone::Title,
            Tone::White,
            Tone::Dim,
            Tone::Warn,
            Tone::Error,
        ] {
            assert_eq!(
                resolve_color(Some(tone), ColorDepth::TrueColor),
                PaintColor::Rgb(
                    render::tone_rgb(tone).0,
                    render::tone_rgb(tone).1,
                    render::tone_rgb(tone).2
                )
            );
            assert_eq!(
                resolve_color(Some(tone), ColorDepth::Ansi256),
                PaintColor::Ansi256(render::tone_ansi256(tone))
            );
            assert!(matches!(
                resolve_color(Some(tone), ColorDepth::Ansi16),
                PaintColor::Named(_)
            ));
            assert_eq!(
                resolve_color(Some(tone), ColorDepth::Plain),
                PaintColor::Default
            );
        }
        assert_eq!(
            resolve_color(Some(Tone::Brand), ColorDepth::TrueColor),
            PaintColor::Rgb(
                style::PALETTE_BRAND.0,
                style::PALETTE_BRAND.1,
                style::PALETTE_BRAND.2
            )
        );
        assert_eq!(
            resolve_color(Some(Tone::Error), ColorDepth::TrueColor),
            PaintColor::Rgb(
                style::PALETTE_ERROR.0,
                style::PALETTE_ERROR.1,
                style::PALETTE_ERROR.2
            )
        );
        assert_eq!(
            resolve_color(Some(Tone::Warn), ColorDepth::TrueColor),
            PaintColor::Rgb(
                style::PALETTE_WARN.0,
                style::PALETTE_WARN.1,
                style::PALETTE_WARN.2
            )
        );
        assert_eq!(
            resolve_color(None, ColorDepth::TrueColor),
            PaintColor::Default
        );
    }

    #[test]
    fn crossterm_key_events_map_to_dashboard_keys() {
        let plain = |code: CrosstermKeyCode| KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(
            convert_key(plain(CrosstermKeyCode::Char('j'))),
            Some(KeyPress::plain(KeyCode::Char('j')))
        );
        assert_eq!(
            convert_key(plain(CrosstermKeyCode::Up)),
            Some(KeyPress::plain(KeyCode::Up))
        );
        assert_eq!(
            convert_key(plain(CrosstermKeyCode::Esc)),
            Some(KeyPress::plain(KeyCode::Esc))
        );
        assert_eq!(
            convert_key(plain(CrosstermKeyCode::Enter)),
            Some(KeyPress::plain(KeyCode::Enter))
        );
        assert_eq!(
            convert_key(plain(CrosstermKeyCode::BackTab)),
            Some(KeyPress::plain(KeyCode::BackTab))
        );
        assert_eq!(
            convert_key(KeyEvent::new(
                CrosstermKeyCode::Char('c'),
                KeyModifiers::CONTROL
            )),
            Some(KeyPress::ctrl(KeyCode::Char('c')))
        );
        assert_eq!(
            convert_key(KeyEvent::new(
                CrosstermKeyCode::Char('x'),
                KeyModifiers::ALT
            )),
            Some(KeyPress::alt(KeyCode::Char('x')))
        );
        // Key releases (Windows) are ignored.
        let release = KeyEvent {
            code: CrosstermKeyCode::Char('q'),
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Release,
            state: crossterm::event::KeyEventState::NONE,
        };
        assert_eq!(convert_key(release), None);
    }

    #[test]
    fn crossterm_mouse_events_map_to_clicks_and_wheel() {
        let mouse = |kind: MouseEventKind| MouseEvent {
            kind,
            column: 7,
            row: 3,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(
            convert_mouse(mouse(MouseEventKind::Down(MouseButton::Left))),
            Some(MouseInput {
                action: MouseAction::LeftClick,
                column: 7,
                row: 3
            })
        );
        assert_eq!(
            convert_mouse(mouse(MouseEventKind::Down(MouseButton::Right))),
            Some(MouseInput {
                action: MouseAction::RightClick,
                column: 7,
                row: 3
            })
        );
        assert_eq!(
            convert_mouse(mouse(MouseEventKind::ScrollUp)),
            Some(MouseInput {
                action: MouseAction::ScrollUp,
                column: 7,
                row: 3
            })
        );
        assert_eq!(
            convert_mouse(mouse(MouseEventKind::ScrollDown)),
            Some(MouseInput {
                action: MouseAction::ScrollDown,
                column: 7,
                row: 3
            })
        );
        assert_eq!(convert_mouse(mouse(MouseEventKind::Moved)), None);
        assert_eq!(
            convert_mouse(mouse(MouseEventKind::Up(MouseButton::Left))),
            None
        );
    }

    #[test]
    fn text_module_is_reachable_for_live_helpers() {
        assert_eq!(crate::tui::text::inline(" a\n b "), "a b");
    }
}
