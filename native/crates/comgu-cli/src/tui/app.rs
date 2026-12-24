//! Pure state machine for the interactive dashboard.
//!
//! Every key press, mouse event, timer tick and asynchronous result is a
//! plain function here; effects are returned to the live runtime as values.
//! No terminal, filesystem, socket or clock is touched from this module, so
//! all behaviour is unit-tested without a TTY.

use std::path::PathBuf;

use comgu_local_control::state::{ConnectionsStateData, SettingsSummaryData, ToolsStateData};

use super::layout::{Target, hit_test, layout};
use super::model::{
    ConnectionsState, DetailState, Effect, JobDetail, JobList, JobsFocus, JobsPhase, JobsState,
    KeyCode, KeyPress, ListLine, MenuItem, Message, MessageKind, MouseAction, MouseInput,
    RemoteState, Screen, SettingsState, StatusOutcome, StatusState, ToolsState, Viewport,
};
use super::text;

pub const STATUS_REFRESH_MS: u64 = 1_000;
pub const JOBS_REFRESH_MS: u64 = 2_500;
pub const LIST_SCROLL_STEP: usize = 3;
pub const DETAIL_SCROLL_STEP: usize = 3;
pub const WHEEL_INFO_STEP: usize = 3;
pub const STARTING_MESSAGE: &str = "Starting ComGu Core…";

pub struct App {
    pub viewport: Viewport,
    pub screen: Screen,
    pub menu_selected: usize,
    pub profile: Option<PathBuf>,
    pub status: StatusState,
    pub status_refreshed_ms: Option<u64>,
    pub last_status_request_ms: Option<u64>,
    pub core_version: Option<String>,
    pub tools: ToolsState,
    pub connections: ConnectionsState,
    pub settings: SettingsState,
    pub last_tools_request_ms: Option<u64>,
    pub last_connections_request_ms: Option<u64>,
    pub last_settings_request_ms: Option<u64>,
    pub jobs: JobsState,
    pub message: Option<Message>,
    pub editor: Option<String>,
    pub info_scroll: usize,
    pub start_active: bool,
    pub now_ms: u64,
    dirty: bool,
}

impl App {
    pub fn new(profile: Option<PathBuf>, viewport: Viewport, now_ms: u64) -> Self {
        let status = if profile.is_some() {
            StatusState::Unknown
        } else {
            StatusState::NoProfile
        };
        Self {
            viewport,
            screen: Screen::Menu,
            menu_selected: 0,
            profile,
            status,
            status_refreshed_ms: None,
            last_status_request_ms: None,
            core_version: None,
            tools: RemoteState::Unknown,
            connections: RemoteState::Unknown,
            settings: RemoteState::Unknown,
            last_tools_request_ms: None,
            last_connections_request_ms: None,
            last_settings_request_ms: None,
            jobs: JobsState::default(),
            message: None,
            editor: None,
            info_scroll: 0,
            start_active: false,
            now_ms,
            dirty: true,
        }
    }

    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    fn touch(&mut self) {
        self.dirty = true;
    }

    pub fn set_viewport(&mut self, viewport: Viewport) {
        if self.viewport != viewport {
            self.viewport = viewport;
            self.touch();
        }
    }

    pub fn set_message(&mut self, kind: MessageKind, text: impl Into<String>) {
        self.message = Some(Message {
            kind,
            text: text.into(),
        });
        self.touch();
    }

    /// Screen navigation helpers used by tests.
    #[cfg(test)]
    pub fn open_status(&mut self) {
        let now = self.now_ms;
        let _ = self.open_status_at(now);
    }

    #[cfg(test)]
    pub fn open_jobs(&mut self) {
        let now = self.now_ms;
        let _ = self.open_jobs_at(now);
    }

    pub fn open_version(&mut self) {
        self.screen = Screen::Version;
        self.touch();
    }

    #[cfg(test)]
    pub fn open_help(&mut self) {
        let now = self.now_ms;
        let _ = self.open_info(Screen::Help, now);
    }

    #[cfg(test)]
    pub fn open_tools(&mut self) {
        let now = self.now_ms;
        let _ = self.open_info(Screen::Tools, now);
    }

    #[cfg(test)]
    pub fn open_channels(&mut self) {
        let now = self.now_ms;
        let _ = self.open_info(Screen::Channels, now);
    }

    #[cfg(test)]
    pub fn open_profile(&mut self) {
        let now = self.now_ms;
        let _ = self.open_info(Screen::Profile, now);
    }

    fn open_info(&mut self, screen: Screen, now_ms: u64) -> Vec<Effect> {
        self.now_ms = now_ms;
        self.screen = screen;
        self.info_scroll = 0;
        self.touch();
        self.refresh_info(now_ms)
    }

    fn refresh_info(&mut self, now_ms: u64) -> Vec<Effect> {
        let Some(profile) = self.profile.clone() else {
            if matches!(self.screen, Screen::Profile | Screen::Channels) {
                self.status = StatusState::NoProfile;
            }
            return Vec::new();
        };
        match self.screen {
            Screen::Tools => {
                self.last_tools_request_ms = Some(now_ms);
                vec![Effect::FetchTools(profile)]
            }
            Screen::Channels => {
                self.last_status_request_ms = Some(now_ms);
                self.last_connections_request_ms = Some(now_ms);
                vec![
                    Effect::FetchStatus(profile.clone()),
                    Effect::FetchConnections(profile),
                ]
            }
            Screen::Profile => {
                self.last_status_request_ms = Some(now_ms);
                self.last_settings_request_ms = Some(now_ms);
                vec![
                    Effect::FetchStatus(profile.clone()),
                    Effect::FetchSettings(profile),
                ]
            }
            _ => Vec::new(),
        }
    }

    fn open_editor(&mut self) {
        let current = self
            .profile
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.editor = Some(current);
        self.touch();
    }

    fn toggle_help(&mut self, now_ms: u64) {
        if self.screen == Screen::Help {
            self.screen = Screen::Menu;
            self.touch();
        } else {
            let _ = self.open_info(Screen::Help, now_ms);
        }
    }

    fn back_to_menu(&mut self) {
        if self.screen != Screen::Menu {
            self.screen = Screen::Menu;
            self.touch();
        }
    }

    pub fn handle_key(&mut self, key: KeyPress, now_ms: u64) -> Vec<Effect> {
        self.now_ms = now_ms;
        if key.ctrl && matches!(key.code, KeyCode::Char('c' | 'C')) {
            return vec![Effect::Quit];
        }
        if self.editor.is_some() {
            return self.handle_editor_key(key, now_ms);
        }
        if key.ctrl || key.alt {
            return Vec::new();
        }
        match key.code {
            KeyCode::Char('q') => return vec![Effect::Quit],
            KeyCode::Char('p') => {
                self.open_editor();
                return Vec::new();
            }
            KeyCode::Char('?') => {
                self.toggle_help(now_ms);
                return Vec::new();
            }
            _ => {}
        }
        match self.screen {
            Screen::Menu => self.handle_menu_key(key.code, now_ms),
            Screen::Status => self.handle_status_key(key.code, now_ms),
            Screen::Jobs => self.handle_jobs_key(key.code, now_ms),
            Screen::Version => self.handle_version_key(key.code),
            Screen::Help | Screen::Tools | Screen::Channels | Screen::Profile => {
                self.handle_info_key(key.code, now_ms)
            }
        }
    }

    pub fn handle_paste(&mut self, text: &str) {
        if let Some(editor) = self.editor.as_mut() {
            let mut changed = false;
            for ch in text.chars() {
                if !ch.is_control() {
                    editor.push(ch);
                    changed = true;
                }
            }
            if changed {
                self.touch();
            }
        }
    }

    fn handle_editor_key(&mut self, key: KeyPress, now_ms: u64) -> Vec<Effect> {
        if key.ctrl {
            if matches!(key.code, KeyCode::Char('u' | 'U')) {
                if let Some(editor) = self.editor.as_mut() {
                    editor.clear();
                    self.touch();
                }
            }
            return Vec::new();
        }
        if key.alt {
            return Vec::new();
        }
        match key.code {
            KeyCode::Esc => {
                self.editor = None;
                self.touch();
                Vec::new()
            }
            KeyCode::Enter => self.save_editor(now_ms),
            KeyCode::Backspace => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.pop();
                    self.touch();
                }
                Vec::new()
            }
            KeyCode::Char(ch) if !ch.is_control() => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.push(ch);
                    self.touch();
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn save_editor(&mut self, now_ms: u64) -> Vec<Effect> {
        let raw = self.editor.take().unwrap_or_default();
        self.touch();
        let trimmed = raw.trim();
        let unquoted = if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
            &trimmed[1..trimmed.len() - 1]
        } else {
            trimmed
        };
        let new_profile = if unquoted.is_empty() {
            None
        } else {
            Some(PathBuf::from(unquoted))
        };
        let changed = new_profile != self.profile;
        self.profile = new_profile;
        if !changed {
            return Vec::new();
        }
        self.reset_for_profile();
        self.now_ms = now_ms;
        let mut effects = Vec::new();
        if let Some(profile) = self.profile.clone() {
            match self.screen {
                Screen::Status => {
                    self.last_status_request_ms = Some(now_ms);
                    effects.push(Effect::FetchStatus(profile));
                }
                Screen::Jobs => {
                    self.jobs.last_list_request_ms = Some(now_ms);
                    effects.push(Effect::FetchJobs(profile));
                }
                Screen::Tools => {
                    self.last_tools_request_ms = Some(now_ms);
                    effects.push(Effect::FetchTools(profile));
                }
                Screen::Channels => {
                    self.last_status_request_ms = Some(now_ms);
                    self.last_connections_request_ms = Some(now_ms);
                    effects.push(Effect::FetchStatus(profile.clone()));
                    effects.push(Effect::FetchConnections(profile));
                }
                Screen::Profile => {
                    self.last_status_request_ms = Some(now_ms);
                    self.last_settings_request_ms = Some(now_ms);
                    effects.push(Effect::FetchStatus(profile.clone()));
                    effects.push(Effect::FetchSettings(profile));
                }
                _ => {}
            }
        }
        effects
    }

    fn reset_for_profile(&mut self) {
        self.status = if self.profile.is_some() {
            StatusState::Unknown
        } else {
            StatusState::NoProfile
        };
        self.status_refreshed_ms = None;
        self.last_status_request_ms = None;
        self.core_version = None;
        self.tools = RemoteState::Unknown;
        self.connections = RemoteState::Unknown;
        self.settings = RemoteState::Unknown;
        self.last_tools_request_ms = None;
        self.last_connections_request_ms = None;
        self.last_settings_request_ms = None;
        self.jobs.reset();
        self.message = None;
        self.touch();
    }

    fn handle_menu_key(&mut self, code: KeyCode, now_ms: u64) -> Vec<Effect> {
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.move_menu(-1);
                Vec::new()
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.move_menu(1);
                Vec::new()
            }
            KeyCode::Home => {
                self.menu_selected = 0;
                self.touch();
                Vec::new()
            }
            KeyCode::End => {
                self.menu_selected = MenuItem::ALL.len() - 1;
                self.touch();
                Vec::new()
            }
            KeyCode::Enter | KeyCode::Char(' ') => self.activate_menu(now_ms),
            KeyCode::Esc => vec![Effect::Quit],
            _ => Vec::new(),
        }
    }

    fn move_menu(&mut self, delta: i32) {
        let count = MenuItem::ALL.len() as i32;
        self.menu_selected = ((self.menu_selected as i32 + delta).rem_euclid(count)) as usize;
        self.touch();
    }

    fn activate_menu(&mut self, now_ms: u64) -> Vec<Effect> {
        let item = MenuItem::ALL[self.menu_selected];
        self.activate_item(item, now_ms)
    }

    fn activate_item(&mut self, item: MenuItem, now_ms: u64) -> Vec<Effect> {
        match item {
            MenuItem::Status => self.open_status_at(now_ms),
            MenuItem::StartCore => self.start_core(),
            MenuItem::StopCore => self.stop_core(),
            MenuItem::Jobs => self.open_jobs_at(now_ms),
            MenuItem::Tools => self.open_info(Screen::Tools, now_ms),
            MenuItem::Channels => self.open_info(Screen::Channels, now_ms),
            MenuItem::Profile => self.open_info(Screen::Profile, now_ms),
            MenuItem::Version => {
                self.open_version();
                Vec::new()
            }
            MenuItem::Help => self.open_info(Screen::Help, now_ms),
            MenuItem::Quit => vec![Effect::Quit],
        }
    }

    fn open_status_at(&mut self, now_ms: u64) -> Vec<Effect> {
        self.now_ms = now_ms;
        self.screen = Screen::Status;
        self.touch();
        self.request_status(now_ms)
    }

    fn request_status(&mut self, now_ms: u64) -> Vec<Effect> {
        match self.profile.clone() {
            Some(profile) => {
                self.last_status_request_ms = Some(now_ms);
                vec![Effect::FetchStatus(profile)]
            }
            None => {
                self.status = StatusState::NoProfile;
                Vec::new()
            }
        }
    }

    fn start_core(&mut self) -> Vec<Effect> {
        let Some(profile) = self.profile.clone() else {
            self.set_message(MessageKind::Error, "Set a profile first (press p).");
            return Vec::new();
        };
        if self.start_active {
            self.set_message(
                MessageKind::Info,
                "ComGu Core is already running from this dashboard.",
            );
            return Vec::new();
        }
        self.screen = Screen::Status;
        self.last_status_request_ms = None;
        self.set_message(MessageKind::Info, STARTING_MESSAGE);
        vec![Effect::StartCore(profile)]
    }

    fn stop_core(&mut self) -> Vec<Effect> {
        let Some(profile) = self.profile.clone() else {
            self.set_message(MessageKind::Error, "Set a profile first (press p).");
            return Vec::new();
        };
        self.screen = Screen::Status;
        self.last_status_request_ms = None;
        self.touch();
        vec![Effect::StopCore(profile)]
    }

    fn open_jobs_at(&mut self, now_ms: u64) -> Vec<Effect> {
        self.now_ms = now_ms;
        self.screen = Screen::Jobs;
        self.jobs.focus = JobsFocus::List;
        self.touch();
        match self.profile.clone() {
            Some(profile) => {
                if !matches!(self.jobs.phase, JobsPhase::Loaded) {
                    self.jobs.phase = JobsPhase::Loading;
                }
                self.jobs.last_list_request_ms = Some(now_ms);
                vec![Effect::FetchJobs(profile)]
            }
            None => Vec::new(),
        }
    }

    fn handle_status_key(&mut self, code: KeyCode, now_ms: u64) -> Vec<Effect> {
        match code {
            KeyCode::Esc => {
                self.back_to_menu();
                Vec::new()
            }
            KeyCode::Char('r') => self.request_status(now_ms),
            _ => Vec::new(),
        }
    }

    fn handle_version_key(&mut self, code: KeyCode) -> Vec<Effect> {
        if code == KeyCode::Esc {
            self.back_to_menu();
        }
        Vec::new()
    }

    fn info_visible_rows(&self) -> usize {
        layout(self)
            .content
            .map(|content| content.height as usize)
            .unwrap_or(1)
            .max(1)
    }

    fn info_max_scroll(&self) -> usize {
        let width = self.viewport.width.saturating_sub(4).max(1) as usize;
        super::render::info_lines(self, width)
            .len()
            .saturating_sub(self.info_visible_rows())
    }

    fn set_info_scroll(&mut self, value: usize) {
        let max = self.info_max_scroll();
        let clamped = value.min(max);
        if clamped != self.info_scroll {
            self.info_scroll = clamped;
            self.touch();
        }
    }

    fn scroll_info(&mut self, delta: i64, page: bool) {
        let step = if page { self.info_visible_rows() } else { 1 };
        let current = self.info_scroll.min(self.info_max_scroll()) as i64;
        let next = current + delta * step as i64;
        let clamped = next.clamp(0, self.info_max_scroll() as i64) as usize;
        if clamped != self.info_scroll {
            self.info_scroll = clamped;
            self.touch();
        }
    }

    fn handle_info_key(&mut self, code: KeyCode, now_ms: u64) -> Vec<Effect> {
        match code {
            KeyCode::Esc => self.back_to_menu(),
            KeyCode::Char('r') => return self.refresh_info(now_ms),
            KeyCode::Char('c') if self.screen == Screen::Channels => {
                return self.channel_action(true);
            }
            KeyCode::Char('d') if self.screen == Screen::Channels => {
                return self.channel_action(false);
            }
            KeyCode::Up | KeyCode::Char('k') => self.scroll_info(-1, false),
            KeyCode::Down | KeyCode::Char('j') => self.scroll_info(1, false),
            KeyCode::PageUp => self.scroll_info(-1, true),
            KeyCode::PageDown => self.scroll_info(1, true),
            KeyCode::Home => self.set_info_scroll(0),
            KeyCode::End => {
                let max = self.info_max_scroll();
                self.set_info_scroll(max);
            }
            _ => {}
        }
        Vec::new()
    }

    fn channel_action(&mut self, connect: bool) -> Vec<Effect> {
        let Some(profile) = self.profile.clone() else {
            self.set_message(MessageKind::Error, "Set a profile first (press p).");
            return Vec::new();
        };
        if connect {
            vec![Effect::Connect(profile)]
        } else {
            vec![Effect::Disconnect(profile)]
        }
    }

    fn handle_jobs_key(&mut self, code: KeyCode, now_ms: u64) -> Vec<Effect> {
        self.now_ms = now_ms;
        match code {
            KeyCode::Esc => {
                self.back_to_menu();
                return Vec::new();
            }
            KeyCode::Char('r') => return self.refresh_jobs(now_ms),
            KeyCode::Tab | KeyCode::BackTab => return self.toggle_jobs_focus(now_ms),
            _ => {}
        }
        match self.jobs.focus {
            JobsFocus::List => match code {
                KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1, now_ms),
                KeyCode::Down | KeyCode::Char('j') => self.move_selection(1, now_ms),
                KeyCode::PageUp => {
                    let page = self.list_page() as i64;
                    self.move_selection(-page, now_ms)
                }
                KeyCode::PageDown => {
                    let page = self.list_page() as i64;
                    self.move_selection(page, now_ms)
                }
                KeyCode::Home => self.select_flat(Some(0), false, now_ms),
                KeyCode::End => {
                    let count = self.jobs.job_count();
                    if count == 0 {
                        Vec::new()
                    } else {
                        self.select_flat(Some(count - 1), false, now_ms)
                    }
                }
                KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Right | KeyCode::Char('l') => {
                    self.set_focus(JobsFocus::Detail, now_ms)
                }
                _ => Vec::new(),
            },
            JobsFocus::Detail => match code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.scroll_detail(-1);
                    Vec::new()
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.scroll_detail(1);
                    Vec::new()
                }
                KeyCode::PageUp => {
                    let page = self.detail_page() as i64;
                    self.scroll_detail(-page);
                    Vec::new()
                }
                KeyCode::PageDown => {
                    let page = self.detail_page() as i64;
                    self.scroll_detail(page);
                    Vec::new()
                }
                KeyCode::Home => {
                    self.set_detail_scroll(0);
                    Vec::new()
                }
                KeyCode::End => {
                    let max = self.detail_max_scroll();
                    self.set_detail_scroll(max);
                    Vec::new()
                }
                KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => {
                    self.set_focus(JobsFocus::List, now_ms)
                }
                _ => Vec::new(),
            },
        }
    }

    fn list_page(&self) -> usize {
        layout(self)
            .jobs
            .map(|jobs| jobs.list_visible_rows.max(1))
            .unwrap_or(1)
    }

    fn detail_page(&self) -> usize {
        layout(self)
            .jobs
            .map(|jobs| jobs.detail_area.height.saturating_sub(1).max(1) as usize)
            .unwrap_or(1)
    }

    fn detail_max_scroll(&self) -> usize {
        let Some(jobs) = layout(self).jobs else {
            return 0;
        };
        let rows = jobs.detail_area.height.saturating_sub(1) as usize;
        if rows == 0 {
            return 0;
        }
        match &self.jobs.detail {
            DetailState::Loaded { detail, .. } => {
                text::detail_lines(detail, jobs.detail_inner_width.max(1) as usize)
                    .len()
                    .saturating_sub(rows)
            }
            _ => 0,
        }
    }

    fn set_detail_scroll(&mut self, value: usize) {
        let max = self.detail_max_scroll();
        let clamped = value.min(max);
        if clamped != self.jobs.detail_scroll {
            self.jobs.detail_scroll = clamped;
            self.touch();
        }
    }

    fn scroll_detail(&mut self, delta: i64) {
        let max = self.detail_max_scroll();
        let current = self.jobs.detail_scroll.min(max) as i64;
        let next = (current + delta).clamp(0, max as i64) as usize;
        self.set_detail_scroll(next);
    }

    fn scroll_list(&mut self, delta: i64) {
        let Some(jobs) = layout(self).jobs else {
            return;
        };
        let max_scroll = jobs.list_total_lines.saturating_sub(jobs.list_visible_rows);
        let current = self.jobs.list_scroll.min(max_scroll) as i64;
        let next = (current + delta).clamp(0, max_scroll as i64) as usize;
        if next != self.jobs.list_scroll {
            self.jobs.list_scroll = next;
            self.touch();
        }
    }

    fn ensure_selected_visible(&mut self) {
        let Some(selected) = self.jobs.selected else {
            return;
        };
        let Some(jobs) = layout(self).jobs else {
            return;
        };
        let lines = self.jobs.list_lines();
        let Some(line_index) = lines
            .iter()
            .position(|line| matches!(line, ListLine::Job(flat) if *flat == selected))
        else {
            return;
        };
        let visible = jobs.list_visible_rows.max(1);
        let start = jobs.list_start;
        let max_scroll = lines.len().saturating_sub(visible);
        let target = if line_index < start {
            line_index
        } else if line_index >= start + visible {
            line_index + 1 - visible
        } else {
            start
        };
        let clamped = target.min(max_scroll);
        if clamped != self.jobs.list_scroll {
            self.jobs.list_scroll = clamped;
            self.touch();
        }
    }

    fn select_flat(&mut self, flat: Option<usize>, force_fetch: bool, now_ms: u64) -> Vec<Effect> {
        self.now_ms = now_ms;
        let count = self.jobs.job_count();
        let flat = match flat {
            Some(index) if count > 0 => Some(index.min(count - 1)),
            _ => None,
        };
        let changed = flat != self.jobs.selected;
        self.jobs.selected = flat;
        let mut effects = Vec::new();
        if changed || force_fetch {
            self.jobs.detail_scroll = 0;
            match self.jobs.selected_id().map(str::to_owned) {
                Some(id) => {
                    let loaded_same = matches!(
                        &self.jobs.detail,
                        DetailState::Loaded { id: loaded, .. } if loaded == &id
                    );
                    match self.profile.clone() {
                        Some(profile) => {
                            if !loaded_same {
                                self.jobs.detail = DetailState::Loading { id: id.clone() };
                            }
                            effects.push(Effect::FetchDetail(profile, id));
                        }
                        None => {
                            self.jobs.detail = DetailState::None;
                        }
                    }
                }
                None => {
                    self.jobs.detail = DetailState::None;
                }
            }
            self.ensure_selected_visible();
            self.touch();
        }
        effects
    }

    fn move_selection(&mut self, delta: i64, now_ms: u64) -> Vec<Effect> {
        let count = self.jobs.job_count();
        if count == 0 {
            return Vec::new();
        }
        let current = self.jobs.selected.unwrap_or(0) as i64;
        let next = (current + delta).clamp(0, count as i64 - 1) as usize;
        self.select_flat(Some(next), false, now_ms)
    }

    fn set_focus(&mut self, focus: JobsFocus, now_ms: u64) -> Vec<Effect> {
        self.now_ms = now_ms;
        if self.jobs.focus == focus {
            return Vec::new();
        }
        self.jobs.focus = focus;
        self.touch();
        if focus == JobsFocus::Detail {
            if let Some(id) = self.jobs.selected_id().map(str::to_owned) {
                let needs_fetch = matches!(
                    self.jobs.detail,
                    DetailState::None | DetailState::Error { .. }
                );
                if needs_fetch {
                    if let Some(profile) = self.profile.clone() {
                        self.jobs.detail_scroll = 0;
                        self.jobs.detail = DetailState::Loading { id: id.clone() };
                        return vec![Effect::FetchDetail(profile, id)];
                    }
                }
            }
        }
        Vec::new()
    }

    fn toggle_jobs_focus(&mut self, now_ms: u64) -> Vec<Effect> {
        let focus = match self.jobs.focus {
            JobsFocus::List => JobsFocus::Detail,
            JobsFocus::Detail => JobsFocus::List,
        };
        self.set_focus(focus, now_ms)
    }

    fn refresh_jobs(&mut self, now_ms: u64) -> Vec<Effect> {
        self.now_ms = now_ms;
        let Some(profile) = self.profile.clone() else {
            return Vec::new();
        };
        self.jobs.last_list_request_ms = Some(now_ms);
        let mut effects = vec![Effect::FetchJobs(profile.clone())];
        if let Some(id) = self.jobs.selected_id().map(str::to_owned) {
            if !matches!(self.jobs.detail, DetailState::None) {
                effects.push(Effect::FetchDetail(profile, id));
            }
        }
        self.touch();
        effects
    }

    pub fn tick(&mut self, now_ms: u64) -> Vec<Effect> {
        if now_ms > self.now_ms {
            self.now_ms = now_ms;
        }
        let now = self.now_ms;
        let mut effects = Vec::new();
        if self.editor.is_some() {
            return effects;
        }
        if matches!(
            self.screen,
            Screen::Status | Screen::Channels | Screen::Profile
        ) {
            if self.screen == Screen::Status && self.status_refreshed_ms.is_some() {
                self.touch();
            }
            if let Some(profile) = self.profile.clone() {
                let due = self
                    .last_status_request_ms
                    .is_none_or(|last| now.saturating_sub(last) >= STATUS_REFRESH_MS);
                if due {
                    self.last_status_request_ms = Some(now);
                    effects.push(Effect::FetchStatus(profile));
                }
            }
        }
        if self.screen == Screen::Jobs {
            if let Some(profile) = self.profile.clone() {
                let due = self
                    .jobs
                    .last_list_request_ms
                    .is_none_or(|last| now.saturating_sub(last) >= JOBS_REFRESH_MS);
                if due {
                    self.jobs.last_list_request_ms = Some(now);
                    effects.push(Effect::FetchJobs(profile));
                }
            }
        }
        if let Some(profile) = self.profile.clone() {
            match self.screen {
                Screen::Tools => {
                    let due = self
                        .last_tools_request_ms
                        .is_none_or(|last| now.saturating_sub(last) >= STATUS_REFRESH_MS);
                    if due {
                        self.last_tools_request_ms = Some(now);
                        effects.push(Effect::FetchTools(profile));
                    }
                }
                Screen::Channels => {
                    let due = self
                        .last_connections_request_ms
                        .is_none_or(|last| now.saturating_sub(last) >= STATUS_REFRESH_MS);
                    if due {
                        self.last_connections_request_ms = Some(now);
                        effects.push(Effect::FetchConnections(profile));
                    }
                }
                Screen::Profile => {
                    let due = self
                        .last_settings_request_ms
                        .is_none_or(|last| now.saturating_sub(last) >= STATUS_REFRESH_MS);
                    if due {
                        self.last_settings_request_ms = Some(now);
                        effects.push(Effect::FetchSettings(profile));
                    }
                }
                _ => {}
            }
        }
        effects
    }

    pub fn handle_mouse(&mut self, mouse: MouseInput, now_ms: u64) -> Vec<Effect> {
        self.now_ms = now_ms;
        if self.editor.is_some() {
            if mouse.action == MouseAction::RightClick {
                self.editor = None;
                self.touch();
            }
            return Vec::new();
        }
        match mouse.action {
            MouseAction::LeftClick => self.handle_left_click(mouse.column, mouse.row, now_ms),
            MouseAction::RightClick => {
                self.back_to_menu();
                Vec::new()
            }
            MouseAction::ScrollUp => {
                self.handle_wheel(-1, mouse.column, mouse.row);
                Vec::new()
            }
            MouseAction::ScrollDown => {
                self.handle_wheel(1, mouse.column, mouse.row);
                Vec::new()
            }
        }
    }

    fn handle_left_click(&mut self, column: u16, row: u16, now_ms: u64) -> Vec<Effect> {
        match hit_test(self, column, row) {
            Target::Back => {
                self.back_to_menu();
                Vec::new()
            }
            Target::ProfileField => {
                self.open_editor();
                Vec::new()
            }
            Target::MenuItem(index) => {
                if index < MenuItem::ALL.len() && index != self.menu_selected {
                    self.menu_selected = index;
                    self.touch();
                }
                self.activate_menu(now_ms)
            }
            Target::JobRow(flat) => {
                self.jobs.focus = JobsFocus::List;
                self.select_flat(Some(flat), false, now_ms)
            }
            Target::JobsList | Target::JobsDetail | Target::Content | Target::None => Vec::new(),
        }
    }

    fn handle_wheel(&mut self, direction: i64, column: u16, row: u16) {
        match self.screen {
            Screen::Help | Screen::Tools | Screen::Channels | Screen::Profile => {
                self.scroll_info(direction * WHEEL_INFO_STEP as i64, false)
            }
            Screen::Jobs => {
                let over_detail = layout(self)
                    .jobs
                    .map(|jobs| jobs.detail_area.contains(column, row))
                    .unwrap_or(false);
                if over_detail {
                    self.scroll_detail(direction * DETAIL_SCROLL_STEP as i64);
                } else {
                    self.scroll_list(direction * LIST_SCROLL_STEP as i64);
                }
            }
            Screen::Menu | Screen::Status | Screen::Version => {}
        }
    }

    pub fn on_status_result(&mut self, outcome: StatusOutcome, now_ms: u64) {
        self.now_ms = now_ms;
        if !matches!(&outcome, StatusOutcome::Running) {
            self.core_version = None;
        }
        self.status = match outcome {
            StatusOutcome::Running => StatusState::Running,
            StatusOutcome::NotRunning(message) => StatusState::NotRunning(message),
            StatusOutcome::Error(message) => StatusState::Error(message),
        };
        self.status_refreshed_ms = Some(now_ms);
        if self.status == StatusState::Running
            && matches!(
                &self.message,
                Some(message) if message.kind == MessageKind::Info && message.text == STARTING_MESSAGE
            )
        {
            self.message = None;
        }
        self.touch();
    }

    pub fn on_status_report(
        &mut self,
        outcome: StatusOutcome,
        version: Option<String>,
        now_ms: u64,
    ) {
        self.core_version = match &outcome {
            StatusOutcome::Running => version,
            _ => None,
        };
        self.on_status_result(outcome, now_ms);
    }

    pub fn on_tools_result(&mut self, result: Result<ToolsStateData, String>, now_ms: u64) {
        self.now_ms = now_ms;
        self.tools = match result {
            Ok(data) => RemoteState::Reported(data),
            Err(message) => RemoteState::Error(message),
        };
        self.touch();
    }

    pub fn on_connections_result(
        &mut self,
        result: Result<ConnectionsStateData, String>,
        now_ms: u64,
    ) {
        self.now_ms = now_ms;
        self.connections = match result {
            Ok(data) => RemoteState::Reported(data),
            Err(message) => RemoteState::Error(message),
        };
        self.touch();
    }

    pub fn on_settings_result(&mut self, result: Result<SettingsSummaryData, String>, now_ms: u64) {
        self.now_ms = now_ms;
        self.settings = match result {
            Ok(data) => RemoteState::Reported(data),
            Err(message) => RemoteState::Error(message),
        };
        self.touch();
    }

    pub fn on_jobs_list_result(
        &mut self,
        result: Result<JobList, String>,
        now_ms: u64,
    ) -> Vec<Effect> {
        self.now_ms = now_ms;
        match result {
            Ok(list) => {
                let old_id = self.jobs.selected_id().map(str::to_owned);
                self.jobs.phase = JobsPhase::Loaded;
                self.jobs.running = list.running;
                self.jobs.history = list.history;
                self.jobs.truncated = list.truncated;
                let new_index = old_id
                    .as_deref()
                    .and_then(|id| self.jobs.flat_index_of(id))
                    .or_else(|| {
                        if self.jobs.job_count() > 0 {
                            Some(0)
                        } else {
                            None
                        }
                    });
                self.jobs.selected = new_index;
                let new_id = self.jobs.selected_id().map(str::to_owned);
                let mut effects = Vec::new();
                match new_id {
                    Some(id) => {
                        let detail_matches = matches!(
                            &self.jobs.detail,
                            DetailState::Loaded { id: loaded, .. }
                                | DetailState::Loading { id: loaded }
                                if loaded == &id
                        );
                        if !detail_matches {
                            match self.profile.clone() {
                                Some(profile) => {
                                    self.jobs.detail_scroll = 0;
                                    self.jobs.detail = DetailState::Loading { id: id.clone() };
                                    effects.push(Effect::FetchDetail(profile, id));
                                }
                                None => {
                                    self.jobs.detail = DetailState::None;
                                    self.jobs.detail_scroll = 0;
                                }
                            }
                        }
                    }
                    None => {
                        self.jobs.detail = DetailState::None;
                        self.jobs.detail_scroll = 0;
                    }
                }
                self.ensure_selected_visible();
                self.touch();
                effects
            }
            Err(message) => {
                self.jobs.phase = JobsPhase::Error(message);
                self.jobs.running.clear();
                self.jobs.history.clear();
                self.jobs.truncated = false;
                self.jobs.selected = None;
                self.jobs.list_scroll = 0;
                self.jobs.detail = DetailState::None;
                self.jobs.detail_scroll = 0;
                self.touch();
                Vec::new()
            }
        }
    }

    pub fn on_detail_result(&mut self, id: &str, result: Result<JobDetail, String>, now_ms: u64) {
        self.now_ms = now_ms;
        if self.jobs.selected_id() != Some(id) {
            return;
        }
        let same_loaded = matches!(
            &self.jobs.detail,
            DetailState::Loaded { id: loaded, .. } if loaded == id
        );
        match result {
            Ok(detail) => {
                self.jobs.detail = DetailState::Loaded {
                    id: id.to_owned(),
                    detail,
                };
            }
            Err(message) => {
                self.jobs.detail = DetailState::Error { message };
            }
        }
        if !same_loaded {
            self.jobs.detail_scroll = 0;
        }
        self.touch();
    }

    pub fn on_action_result(&mut self, result: Result<String, String>, now_ms: u64) {
        self.now_ms = now_ms;
        match result {
            Ok(text) => self.set_message(MessageKind::Ok, text),
            Err(text) => self.set_message(MessageKind::Error, text),
        }
        self.last_status_request_ms = None;
        self.touch();
    }

    pub fn on_connection_action_result(
        &mut self,
        result: Result<String, String>,
        now_ms: u64,
    ) -> Vec<Effect> {
        self.now_ms = now_ms;
        match result {
            Ok(text) => self.set_message(MessageKind::Ok, text),
            Err(text) => self.set_message(MessageKind::Error, text),
        }
        self.last_status_request_ms = None;
        self.last_connections_request_ms = None;
        self.touch();
        match self.profile.clone() {
            Some(profile) if self.screen == Screen::Channels => vec![
                Effect::FetchStatus(profile.clone()),
                Effect::FetchConnections(profile),
            ],
            _ => Vec::new(),
        }
    }

    pub fn on_core_launched(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
        self.start_active = true;
        self.last_status_request_ms = None;
        self.touch();
    }

    pub fn on_core_spawn_failed(&mut self, message: &str, now_ms: u64) {
        self.now_ms = now_ms;
        self.start_active = false;
        self.set_message(MessageKind::Error, message);
        self.touch();
    }

    pub fn on_core_exited(&mut self, code: Option<i32>, stderr: &str, now_ms: u64) {
        self.now_ms = now_ms;
        self.start_active = false;
        let stderr = stderr.trim();
        if code == Some(0) && stderr.is_empty() {
            self.set_message(MessageKind::Info, "ComGu Core stopped.");
        } else if !stderr.is_empty() {
            self.set_message(MessageKind::Error, stderr);
        } else {
            let text = match code {
                Some(code) => format!("ComGu Core start failed (exit code {code})."),
                None => "ComGu Core start failed.".to_owned(),
            };
            self.set_message(MessageKind::Error, text);
        }
        self.last_status_request_ms = None;
        self.touch();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::model::{JobSummary, StatusOutcome};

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

    fn detail(id: &str, output: &str) -> JobDetail {
        JobDetail {
            id: id.to_owned(),
            kind: "exec".to_owned(),
            state: "succeeded".to_owned(),
            command: format!("echo {id}"),
            command_truncated: false,
            output: output.to_owned(),
            outcome_code: Some("succeeded".to_owned()),
        }
    }

    fn list(running: &[&str], history: &[&str]) -> JobList {
        JobList {
            running: running.iter().map(|id| summary(id, "running")).collect(),
            history: history.iter().map(|id| summary(id, "succeeded")).collect(),
            truncated: false,
        }
    }

    fn key(app: &mut App, code: KeyCode, now: u64) -> Vec<Effect> {
        app.handle_key(KeyPress::plain(code), now)
    }

    fn char_key(app: &mut App, ch: char, now: u64) -> Vec<Effect> {
        app.handle_key(KeyPress::plain(KeyCode::Char(ch)), now)
    }

    #[test]
    fn menu_navigation_wraps_and_enter_opens_status() {
        let mut app = app_at(80, 24);
        key(&mut app, KeyCode::Down, 0);
        assert_eq!(app.menu_selected, 1);
        char_key(&mut app, 'j', 0);
        assert_eq!(app.menu_selected, 2);
        char_key(&mut app, 'k', 0);
        assert_eq!(app.menu_selected, 1);
        key(&mut app, KeyCode::Up, 0);
        key(&mut app, KeyCode::Up, 0);
        assert_eq!(app.menu_selected, MenuItem::Quit as usize);
        key(&mut app, KeyCode::Down, 0);
        assert_eq!(app.menu_selected, 0);
        key(&mut app, KeyCode::End, 0);
        assert_eq!(app.menu_selected, MenuItem::Quit as usize);
        key(&mut app, KeyCode::Home, 0);
        assert_eq!(app.menu_selected, 0);

        let effects = key(&mut app, KeyCode::Enter, 50);
        assert_eq!(app.screen, Screen::Status);
        assert_eq!(
            effects,
            vec![Effect::FetchStatus(PathBuf::from("/synthetic/comgu5"))]
        );
        assert_eq!(app.last_status_request_ms, Some(50));
        assert!(key(&mut app, KeyCode::Esc, 60).is_empty());
        assert_eq!(app.screen, Screen::Menu);
    }

    #[test]
    fn quit_keys_work_from_menu_and_editor() {
        let mut app = app_at(80, 24);
        assert_eq!(key(&mut app, KeyCode::Esc, 0), vec![Effect::Quit]);
        assert_eq!(char_key(&mut app, 'q', 0), vec![Effect::Quit]);
        assert_eq!(
            app.handle_key(KeyPress::ctrl(KeyCode::Char('c')), 0),
            vec![Effect::Quit]
        );
        assert_eq!(
            app.handle_key(KeyPress::ctrl(KeyCode::Char('C')), 0),
            vec![Effect::Quit]
        );

        char_key(&mut app, 'p', 0);
        assert!(app.editor.is_some());
        // 'q' types into the editor instead of quitting.
        assert!(char_key(&mut app, 'q', 0).is_empty());
        assert!(app.editor.as_deref().unwrap().ends_with('q'));
        assert_eq!(
            app.handle_key(KeyPress::ctrl(KeyCode::Char('c')), 0),
            vec![Effect::Quit]
        );
    }

    #[test]
    fn start_and_stop_core_use_the_profile_and_report_missing_profile() {
        let mut app = App::new(
            None,
            Viewport {
                width: 80,
                height: 24,
            },
            0,
        );
        app.menu_selected = MenuItem::StartCore as usize;
        assert!(key(&mut app, KeyCode::Enter, 0).is_empty());
        assert_eq!(app.screen, Screen::Menu);
        assert_eq!(
            app.message.as_ref().map(|m| (m.kind, m.text.as_str())),
            Some((MessageKind::Error, "Set a profile first (press p)."))
        );
        app.menu_selected = MenuItem::StopCore as usize;
        assert!(key(&mut app, KeyCode::Enter, 0).is_empty());

        let mut app = app_at(80, 24);
        app.menu_selected = MenuItem::StartCore as usize;
        let effects = key(&mut app, KeyCode::Enter, 100);
        assert_eq!(
            effects,
            vec![Effect::StartCore(PathBuf::from("/synthetic/comgu5"))]
        );
        assert_eq!(app.screen, Screen::Status);
        assert_eq!(
            app.message.as_ref().map(|m| m.text.as_str()),
            Some(STARTING_MESSAGE)
        );
        assert_eq!(app.last_status_request_ms, None);

        app.on_core_launched(110);
        assert!(app.start_active);
        app.open_status();
        app.menu_selected = MenuItem::StartCore as usize;
        app.screen = Screen::Menu;
        let effects = key(&mut app, KeyCode::Enter, 120);
        assert!(effects.is_empty());
        assert!(
            app.message
                .as_ref()
                .unwrap()
                .text
                .contains("already running")
        );

        app.screen = Screen::Menu;
        app.menu_selected = MenuItem::StopCore as usize;
        let effects = key(&mut app, KeyCode::Enter, 130);
        assert_eq!(
            effects,
            vec![Effect::StopCore(PathBuf::from("/synthetic/comgu5"))]
        );
        assert_eq!(app.screen, Screen::Status);
        app.on_action_result(Ok("Stop requested.".to_owned()), 140);
        assert_eq!(
            app.message.as_ref().map(|m| (m.kind, m.text.as_str())),
            Some((MessageKind::Ok, "Stop requested."))
        );
        app.on_core_exited(Some(0), "", 150);
        assert!(!app.start_active);
        assert_eq!(
            app.message.as_ref().map(|m| (m.kind, m.text.as_str())),
            Some((MessageKind::Info, "ComGu Core stopped."))
        );
        app.on_core_exited(Some(78), "ComGu profile already has an owner.\n", 160);
        assert_eq!(
            app.message.as_ref().map(|m| (m.kind, m.text.as_str())),
            Some((MessageKind::Error, "ComGu profile already has an owner."))
        );
        app.on_core_spawn_failed("spawn failed", 170);
        assert_eq!(
            app.message.as_ref().map(|m| m.text.as_str()),
            Some("spawn failed")
        );
        app.on_action_result(Err("No ComGu Core owns this profile.".to_owned()), 180);
        assert_eq!(
            app.message.as_ref().map(|m| m.kind),
            Some(MessageKind::Error)
        );
    }

    #[test]
    fn channels_connect_and_disconnect_use_the_profile_and_refresh() {
        let mut app = App::new(
            None,
            Viewport {
                width: 80,
                height: 24,
            },
            0,
        );
        app.screen = Screen::Channels;
        assert!(char_key(&mut app, 'c', 0).is_empty());
        assert_eq!(
            app.message.as_ref().map(|m| (m.kind, m.text.as_str())),
            Some((MessageKind::Error, "Set a profile first (press p)."))
        );

        let mut app = app_at(80, 24);
        app.open_channels();
        let effects = char_key(&mut app, 'c', 100);
        assert_eq!(
            effects,
            vec![Effect::Connect(PathBuf::from("/synthetic/comgu5"))]
        );
        let follow = app.on_connection_action_result(Ok("Connect requested.".to_owned()), 110);
        assert_eq!(
            app.message.as_ref().map(|m| (m.kind, m.text.as_str())),
            Some((MessageKind::Ok, "Connect requested."))
        );
        assert_eq!(
            follow,
            vec![
                Effect::FetchStatus(PathBuf::from("/synthetic/comgu5")),
                Effect::FetchConnections(PathBuf::from("/synthetic/comgu5")),
            ]
        );
        assert_eq!(app.last_connections_request_ms, None);

        let effects = char_key(&mut app, 'd', 120);
        assert_eq!(
            effects,
            vec![Effect::Disconnect(PathBuf::from("/synthetic/comgu5"))]
        );
        let follow = app.on_connection_action_result(
            Err("ComGu Core refused the control request.".to_owned()),
            130,
        );
        assert_eq!(
            app.message.as_ref().map(|m| (m.kind, m.text.as_str())),
            Some((
                MessageKind::Error,
                "ComGu Core refused the control request."
            ))
        );
        assert_eq!(
            follow,
            vec![
                Effect::FetchStatus(PathBuf::from("/synthetic/comgu5")),
                Effect::FetchConnections(PathBuf::from("/synthetic/comgu5")),
            ]
        );

        // c/d are channel actions only on the Channels screen.
        app.open_tools();
        assert!(char_key(&mut app, 'c', 140).is_empty());
        assert!(char_key(&mut app, 'd', 150).is_empty());
    }

    #[test]
    fn profile_editor_saves_cancels_clears_and_quotes() {
        let mut app = app_at(80, 24);
        app.screen = Screen::Status;
        app.status = StatusState::Running;
        app.status_refreshed_ms = Some(1);
        char_key(&mut app, 'p', 10);
        assert_eq!(app.editor.as_deref(), Some("/synthetic/comgu5"));
        key(&mut app, KeyCode::Backspace, 11);
        char_key(&mut app, '6', 12);
        assert_eq!(app.editor.as_deref(), Some("/synthetic/comgu6"));
        let effects = key(&mut app, KeyCode::Enter, 20);
        assert_eq!(
            effects,
            vec![Effect::FetchStatus(PathBuf::from("/synthetic/comgu6"))]
        );
        assert_eq!(app.profile, Some(PathBuf::from("/synthetic/comgu6")));
        assert_eq!(app.editor, None);
        // Profile changed on the Status screen: previous reading is cleared.
        assert_eq!(app.status, StatusState::Unknown);
        assert_eq!(app.status_refreshed_ms, None);
        assert_eq!(app.last_status_request_ms, Some(20));

        // A genuine change from Status emits a fresh fetch.
        char_key(&mut app, 'p', 30);
        app.handle_key(KeyPress::ctrl(KeyCode::Char('u')), 31);
        app.handle_paste("  \"D:\\comgu5\\profile\" \n");
        assert_eq!(app.editor.as_deref(), Some("  \"D:\\comgu5\\profile\" "));
        let effects = key(&mut app, KeyCode::Enter, 40);
        assert_eq!(app.profile, Some(PathBuf::from("D:\\comgu5\\profile")));
        assert_eq!(app.screen, Screen::Status);
        assert_eq!(
            effects,
            vec![Effect::FetchStatus(PathBuf::from("D:\\comgu5\\profile"))]
        );
        assert_eq!(app.last_status_request_ms, Some(40));

        // Esc cancels without changing the profile.
        char_key(&mut app, 'p', 50);
        char_key(&mut app, 'x', 51);
        assert!(key(&mut app, KeyCode::Esc, 52).is_empty());
        assert_eq!(app.profile, Some(PathBuf::from("D:\\comgu5\\profile")));
        assert_eq!(app.editor, None);

        // Empty input unsets the profile.
        char_key(&mut app, 'p', 60);
        app.handle_key(KeyPress::ctrl(KeyCode::Char('u')), 61);
        assert!(key(&mut app, KeyCode::Enter, 62).is_empty());
        assert_eq!(app.profile, None);
        assert_eq!(app.status, StatusState::NoProfile);

        // Clicking the profile bar opens the editor; right click cancels it.
        let l = layout(&app);
        let profile_row = l.profile_field.unwrap().y;
        assert!(
            app.handle_mouse(
                MouseInput {
                    action: MouseAction::LeftClick,
                    column: 4,
                    row: profile_row,
                },
                70,
            )
            .is_empty()
        );
        assert_eq!(app.editor.as_deref(), Some(""));
        assert!(
            app.handle_mouse(
                MouseInput {
                    action: MouseAction::RightClick,
                    column: 4,
                    row: profile_row,
                },
                71,
            )
            .is_empty()
        );
        assert_eq!(app.editor, None);
    }

    #[test]
    fn status_refreshes_every_second_only_while_open() {
        let mut app = app_at(80, 24);
        app.screen = Screen::Status;
        let effects = key(&mut app, KeyCode::Char('r'), 100);
        assert_eq!(
            effects,
            vec![Effect::FetchStatus(PathBuf::from("/synthetic/comgu5"))]
        );
        assert_eq!(app.last_status_request_ms, Some(100));
        app.on_status_result(StatusOutcome::Running, 100);
        assert_eq!(app.status, StatusState::Running);
        assert!(app.tick(500).is_empty());
        assert_eq!(
            app.tick(1_100),
            vec![Effect::FetchStatus(PathBuf::from("/synthetic/comgu5"))]
        );
        assert!(app.tick(1_500).is_empty());
        assert_eq!(
            app.tick(2_100),
            vec![Effect::FetchStatus(PathBuf::from("/synthetic/comgu5"))]
        );
        app.screen = Screen::Menu;
        assert!(app.tick(5_000).is_empty());
        app.screen = Screen::Status;
        char_key(&mut app, 'p', 5_100);
        assert!(app.tick(9_000).is_empty());
        key(&mut app, KeyCode::Esc, 9_001);
        assert_eq!(app.screen, Screen::Status);
    }

    #[test]
    fn status_outcome_states_replace_the_starting_message_only_when_running() {
        let mut app = app_at(80, 24);
        app.menu_selected = MenuItem::StartCore as usize;
        key(&mut app, KeyCode::Enter, 0);
        app.on_status_result(
            StatusOutcome::NotRunning("No ComGu Core owns this profile.".to_owned()),
            100,
        );
        assert_eq!(
            app.status,
            StatusState::NotRunning("No ComGu Core owns this profile.".to_owned())
        );
        assert_eq!(app.message.as_ref().unwrap().text, STARTING_MESSAGE);
        app.on_status_result(StatusOutcome::Running, 200);
        assert_eq!(app.status, StatusState::Running);
        assert_eq!(app.message, None);

        app.on_status_result(StatusOutcome::Error("refused".to_owned()), 300);
        assert_eq!(app.status, StatusState::Error("refused".to_owned()));
        assert_eq!(app.status_refreshed_ms, Some(300));
        let _ = app.take_dirty();
        app.tick(400);
        assert!(app.take_dirty());
    }

    #[test]
    fn jobs_select_first_job_load_detail_and_follow_selection() {
        let mut app = app_at(80, 24);
        app.screen = Screen::Jobs;
        let effects = app.on_jobs_list_result(Ok(list(&["job-3", "job-2"], &["job-1"])), 100);
        assert_eq!(app.jobs.selected, Some(0));
        assert_eq!(app.jobs.selected_id(), Some("job-3"));
        assert_eq!(
            app.jobs.detail,
            DetailState::Loading {
                id: "job-3".to_owned()
            }
        );
        assert_eq!(
            effects,
            vec![Effect::FetchDetail(
                PathBuf::from("/synthetic/comgu5"),
                "job-3".to_owned()
            )]
        );
        app.on_detail_result("job-3", Ok(detail("job-3", "hello")), 110);
        assert!(matches!(app.jobs.detail, DetailState::Loaded { .. }));

        let effects = key(&mut app, KeyCode::Down, 120);
        assert_eq!(app.jobs.selected_id(), Some("job-2"));
        assert_eq!(app.jobs.detail_scroll, 0);
        assert_eq!(
            effects,
            vec![Effect::FetchDetail(
                PathBuf::from("/synthetic/comgu5"),
                "job-2".to_owned()
            )]
        );
        // Stale detail for the previous selection is ignored.
        app.on_detail_result("job-3", Ok(detail("job-3", "stale")), 121);
        assert_eq!(
            app.jobs.detail,
            DetailState::Loading {
                id: "job-2".to_owned()
            }
        );
        app.on_detail_result("job-2", Ok(detail("job-2", "two")), 122);
        assert!(matches!(
            &app.jobs.detail,
            DetailState::Loaded { id, detail } if id == "job-2" && detail.output == "two"
        ));

        let effects = key(&mut app, KeyCode::Down, 130);
        assert_eq!(app.jobs.selected_id(), Some("job-1"));
        assert_eq!(
            effects,
            vec![Effect::FetchDetail(
                PathBuf::from("/synthetic/comgu5"),
                "job-1".to_owned()
            )]
        );
        // Clamps at the end of the list.
        assert!(key(&mut app, KeyCode::Down, 131).is_empty());
        assert_eq!(app.jobs.selected_id(), Some("job-1"));
        // k/j move too.
        assert_eq!(
            char_key(&mut app, 'k', 132),
            vec![Effect::FetchDetail(
                PathBuf::from("/synthetic/comgu5"),
                "job-2".to_owned()
            )]
        );
        assert_eq!(app.jobs.selected_id(), Some("job-2"));
        assert_eq!(
            key(&mut app, KeyCode::Home, 133),
            vec![Effect::FetchDetail(
                PathBuf::from("/synthetic/comgu5"),
                "job-3".to_owned()
            )]
        );
        assert_eq!(app.jobs.selected_id(), Some("job-3"));
        // Selecting the already-loaded job does not refetch.
        app.on_detail_result("job-3", Ok(detail("job-3", "hello")), 134);
        assert!(key(&mut app, KeyCode::Home, 135).is_empty());
        assert!(matches!(
            &app.jobs.detail,
            DetailState::Loaded { id, .. } if id == "job-3"
        ));
    }

    #[test]
    fn jobs_focus_detail_scrolling_and_tab_switching() {
        let mut app = app_at(80, 24);
        app.screen = Screen::Jobs;
        let _ = app.on_jobs_list_result(Ok(list(&[], &["job-1"])), 0);
        let output = (0..60)
            .map(|index| format!("line {index:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.on_detail_result("job-1", Ok(detail("job-1", &output)), 1);

        // Selecting a job keeps focus in the list; Enter moves to the detail.
        assert_eq!(app.jobs.focus, JobsFocus::List);
        let effects = key(&mut app, KeyCode::Enter, 10);
        assert!(effects.is_empty());
        assert_eq!(app.jobs.focus, JobsFocus::Detail);

        assert!(key(&mut app, KeyCode::Down, 11).is_empty());
        assert_eq!(app.jobs.detail_scroll, 1);
        char_key(&mut app, 'j', 12);
        assert_eq!(app.jobs.detail_scroll, 2);
        char_key(&mut app, 'k', 13);
        assert_eq!(app.jobs.detail_scroll, 1);
        key(&mut app, KeyCode::PageDown, 14);
        assert_eq!(app.jobs.detail_scroll, 1 + app.detail_page());
        key(&mut app, KeyCode::End, 15);
        let max = app.detail_max_scroll();
        assert!(max > 0);
        assert_eq!(app.jobs.detail_scroll, max);
        key(&mut app, KeyCode::Home, 16);
        assert_eq!(app.jobs.detail_scroll, 0);
        // Left / Tab return to the list without moving selection.
        key(&mut app, KeyCode::Left, 17);
        assert_eq!(app.jobs.focus, JobsFocus::List);
        key(&mut app, KeyCode::Tab, 18);
        assert_eq!(app.jobs.focus, JobsFocus::Detail);
        key(&mut app, KeyCode::Tab, 19);
        assert_eq!(app.jobs.focus, JobsFocus::List);
        // Up/Down in the list move selection (clamped to one job).
        assert!(key(&mut app, KeyCode::Up, 20).is_empty());
        assert_eq!(app.jobs.selected, Some(0));
        // Esc returns to the menu.
        key(&mut app, KeyCode::Esc, 21);
        assert_eq!(app.screen, Screen::Menu);
    }

    #[test]
    fn jobs_wheel_scrolls_the_list_or_detail_by_pointer_position() {
        let mut app = app_at(80, 24);
        app.screen = Screen::Jobs;
        let history_owned: Vec<String> = (0..20).map(|index| format!("job-{index:03}")).collect();
        let history: Vec<&str> = history_owned.iter().map(String::as_str).collect();
        let _ = app.on_jobs_list_result(Ok(list(&[], &history)), 0);
        let output = (0..60)
            .map(|index| format!("line {index:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.on_detail_result("job-000", Ok(detail("job-000", &output)), 1);
        assert_eq!(app.jobs.selected, Some(0));

        // Wheel over the list scrolls the visible window, not the selection.
        let wheel = |app: &mut App, action: MouseAction, row: u16| {
            app.handle_mouse(
                MouseInput {
                    action,
                    column: 5,
                    row,
                },
                10,
            )
        };
        wheel(&mut app, MouseAction::ScrollDown, 4);
        assert_eq!(app.jobs.list_scroll, 3);
        assert_eq!(app.jobs.selected, Some(0));
        wheel(&mut app, MouseAction::ScrollDown, 4);
        assert_eq!(app.jobs.list_scroll, 6);
        wheel(&mut app, MouseAction::ScrollUp, 4);
        assert_eq!(app.jobs.list_scroll, 3);
        for _ in 0..50 {
            wheel(&mut app, MouseAction::ScrollDown, 4);
        }
        let lines = app.jobs.list_lines().len();
        let visible = layout(&app).jobs.unwrap().list_visible_rows;
        assert_eq!(app.jobs.list_scroll, lines - visible);
        // Moving the selection brings it back into view.
        key(&mut app, KeyCode::Down, 20);
        assert_eq!(app.jobs.selected, Some(1));
        let layout_now = layout(&app).jobs.unwrap();
        let job_line = app
            .jobs
            .list_lines()
            .iter()
            .position(|line| *line == ListLine::Job(1))
            .unwrap();
        assert!(job_line >= layout_now.list_start);
        assert!(job_line < layout_now.list_start + layout_now.list_visible_rows);
        assert!(layout_now.list_start < lines - visible);

        // Load the newly selected job's detail before scrolling it.
        app.on_detail_result("job-001", Ok(detail("job-001", &output)), 21);
        assert!(matches!(
            &app.jobs.detail,
            DetailState::Loaded { id, .. } if id == "job-001"
        ));

        // Wheel over the detail pane scrolls the output, not the list.
        let detail_row = layout_now.detail_area.y + 2;
        let before_list = app.jobs.list_scroll;
        wheel(&mut app, MouseAction::ScrollDown, detail_row);
        assert_eq!(app.jobs.detail_scroll, DETAIL_SCROLL_STEP);
        assert_eq!(app.jobs.list_scroll, before_list);
        for _ in 0..100 {
            wheel(&mut app, MouseAction::ScrollDown, detail_row);
        }
        assert_eq!(app.jobs.detail_scroll, app.detail_max_scroll());
        wheel(&mut app, MouseAction::ScrollUp, detail_row);
        assert_eq!(
            app.jobs.detail_scroll,
            app.detail_max_scroll().saturating_sub(DETAIL_SCROLL_STEP)
        );
    }

    #[test]
    fn jobs_refresh_keeps_selection_and_loaded_detail_and_refetches_when_changed() {
        let mut app = app_at(80, 24);
        app.screen = Screen::Jobs;
        let _ = app.on_jobs_list_result(Ok(list(&["job-2"], &["job-1"])), 0);
        app.on_detail_result("job-2", Ok(detail("job-2", "two")), 1);
        app.jobs.detail_scroll = 0;

        // Auto-refresh preserves the selected id and an already loaded detail.
        let effects = app.on_jobs_list_result(Ok(list(&["job-2"], &["job-1", "job-0"])), 10);
        assert!(effects.is_empty());
        assert_eq!(app.jobs.selected_id(), Some("job-2"));
        assert!(matches!(
            &app.jobs.detail,
            DetailState::Loaded { id, .. } if id == "job-2"
        ));

        // A new running job appears first; selection follows the job id.
        let effects = app.on_jobs_list_result(Ok(list(&["job-4", "job-2"], &["job-1"])), 20);
        assert!(effects.is_empty());
        assert_eq!(app.jobs.selected, Some(1));
        assert_eq!(app.jobs.selected_id(), Some("job-2"));

        // The selected job disappears: fall back to the first job and refetch.
        let effects = app.on_jobs_list_result(Ok(list(&["job-4"], &["job-1"])), 30);
        assert_eq!(app.jobs.selected, Some(0));
        assert_eq!(app.jobs.selected_id(), Some("job-4"));
        assert_eq!(
            effects,
            vec![Effect::FetchDetail(
                PathBuf::from("/synthetic/comgu5"),
                "job-4".to_owned()
            )]
        );
        assert_eq!(
            app.jobs.detail,
            DetailState::Loading {
                id: "job-4".to_owned()
            }
        );

        // An empty result clears selection and detail.
        let effects = app.on_jobs_list_result(
            Ok(JobList {
                running: Vec::new(),
                history: Vec::new(),
                truncated: false,
            }),
            40,
        );
        assert!(effects.is_empty());
        assert_eq!(app.jobs.selected, None);
        assert_eq!(app.jobs.detail, DetailState::None);

        // An error clears the list and shows the message.
        let _ = app.on_jobs_list_result(Ok(list(&["job-2"], &[])), 50);
        let _ = app.on_jobs_list_result(Err("No ComGu Core owns this profile.".to_owned()), 60);
        assert_eq!(
            app.jobs.phase,
            JobsPhase::Error("No ComGu Core owns this profile.".to_owned())
        );
        assert_eq!(app.jobs.job_count(), 0);
        assert_eq!(app.jobs.detail, DetailState::None);
    }

    #[test]
    fn jobs_auto_refresh_and_manual_refresh() {
        let mut app = app_at(80, 24);
        app.screen = Screen::Jobs;
        app.jobs.last_list_request_ms = Some(0);
        assert!(app.tick(2_000).is_empty());
        assert_eq!(
            app.tick(2_500),
            vec![Effect::FetchJobs(PathBuf::from("/synthetic/comgu5"))]
        );
        assert_eq!(app.jobs.last_list_request_ms, Some(2_500));

        let _ = app.on_jobs_list_result(Ok(list(&["job-2"], &["job-1"])), 2_600);
        app.on_detail_result("job-2", Ok(detail("job-2", "two")), 2_610);
        let effects = key(&mut app, KeyCode::Char('r'), 2_700);
        assert_eq!(
            effects,
            vec![
                Effect::FetchJobs(PathBuf::from("/synthetic/comgu5")),
                Effect::FetchDetail(PathBuf::from("/synthetic/comgu5"), "job-2".to_owned()),
            ]
        );
        assert_eq!(app.jobs.last_list_request_ms, Some(2_700));
        // Leaving Jobs stops the auto refresh.
        key(&mut app, KeyCode::Esc, 2_800);
        assert!(app.tick(20_000).is_empty());
        // No profile means no fetch requests.
        let mut bare = App::new(
            None,
            Viewport {
                width: 80,
                height: 24,
            },
            0,
        );
        bare.screen = Screen::Jobs;
        assert!(bare.tick(5_000).is_empty());
        assert!(
            bare.on_jobs_list_result(Ok(list(&["job-1"], &[])), 10)
                .is_empty()
        );
        assert_eq!(bare.jobs.selected, Some(0));
        assert_eq!(bare.jobs.detail, DetailState::None);
    }

    #[test]
    fn mouse_click_activates_menu_items_and_back_chip() {
        let mut app = app_at(80, 24);
        let l = layout(&app);
        let jobs_row = l.menu_items[MenuItem::Jobs as usize].1.y;
        let effects = app.handle_mouse(
            MouseInput {
                action: MouseAction::LeftClick,
                column: 20,
                row: jobs_row,
            },
            10,
        );
        assert_eq!(app.menu_selected, MenuItem::Jobs as usize);
        assert_eq!(app.screen, Screen::Jobs);
        assert_eq!(
            effects,
            vec![Effect::FetchJobs(PathBuf::from("/synthetic/comgu5"))]
        );

        // Back chip returns to the menu; right click does the same.
        assert!(
            app.handle_mouse(
                MouseInput {
                    action: MouseAction::LeftClick,
                    column: 2,
                    row: 0,
                },
                20,
            )
            .is_empty()
        );
        assert_eq!(app.screen, Screen::Menu);
        app.open_help();
        assert!(
            app.handle_mouse(
                MouseInput {
                    action: MouseAction::RightClick,
                    column: 50,
                    row: 10,
                },
                30,
            )
            .is_empty()
        );
        assert_eq!(app.screen, Screen::Menu);

        // Clicking Quit returns Effect::Quit.
        let l = layout(&app);
        let quit_row = l.menu_items[MenuItem::Quit as usize].1.y;
        let effects = app.handle_mouse(
            MouseInput {
                action: MouseAction::LeftClick,
                column: 2,
                row: quit_row,
            },
            40,
        );
        assert_eq!(effects, vec![Effect::Quit]);
    }

    #[test]
    fn info_scrolls_with_keys_and_wheel_and_toggles_with_question_mark() {
        let mut app = app_at(80, 24);
        char_key(&mut app, '?', 0);
        assert_eq!(app.screen, Screen::Help);
        assert_eq!(app.info_scroll, 0);
        key(&mut app, KeyCode::Down, 1);
        assert_eq!(app.info_scroll, 1);
        char_key(&mut app, 'j', 2);
        assert_eq!(app.info_scroll, 2);
        char_key(&mut app, 'k', 3);
        assert_eq!(app.info_scroll, 1);
        key(&mut app, KeyCode::PageDown, 4);
        let page = app.info_visible_rows();
        assert_eq!(app.info_scroll, 1 + page);
        key(&mut app, KeyCode::End, 5);
        let max = app.info_max_scroll();
        assert_eq!(app.info_scroll, max);
        assert!(max > 0);
        key(&mut app, KeyCode::Home, 6);
        assert_eq!(app.info_scroll, 0);
        app.handle_mouse(
            MouseInput {
                action: MouseAction::ScrollDown,
                column: 10,
                row: 5,
            },
            7,
        );
        assert_eq!(app.info_scroll, WHEEL_INFO_STEP);
        app.handle_mouse(
            MouseInput {
                action: MouseAction::ScrollUp,
                column: 10,
                row: 5,
            },
            8,
        );
        assert_eq!(app.info_scroll, 0);
        key(&mut app, KeyCode::Esc, 9);
        assert_eq!(app.screen, Screen::Menu);
        char_key(&mut app, '?', 10);
        assert_eq!(app.screen, Screen::Help);
        char_key(&mut app, '?', 11);
        assert_eq!(app.screen, Screen::Menu);
    }

    #[test]
    fn version_and_help_menu_items_open_their_screens() {
        let mut app = app_at(80, 24);
        app.menu_selected = MenuItem::Version as usize;
        assert!(key(&mut app, KeyCode::Enter, 0).is_empty());
        assert_eq!(app.screen, Screen::Version);
        key(&mut app, KeyCode::Esc, 1);
        assert_eq!(app.screen, Screen::Menu);
        app.menu_selected = MenuItem::Help as usize;
        assert!(key(&mut app, KeyCode::Char(' '), 2).is_empty());
        assert_eq!(app.screen, Screen::Help);
    }

    #[test]
    fn resize_updates_viewport_and_marks_dirty() {
        let mut app = app_at(80, 24);
        let _ = app.take_dirty();
        app.set_viewport(Viewport {
            width: 100,
            height: 30,
        });
        assert!(app.take_dirty());
        assert_eq!(app.viewport.width, 100);
        app.set_viewport(Viewport {
            width: 100,
            height: 30,
        });
        assert!(!app.take_dirty());
    }

    #[test]
    fn clicking_job_row_selects_and_requests_detail_and_focus_switches() {
        let mut app = app_at(80, 24);
        app.screen = Screen::Jobs;
        let _ = app.on_jobs_list_result(Ok(list(&["job-2"], &["job-1"])), 0);
        app.on_detail_result("job-2", Ok(detail("job-2", "two")), 1);
        let jobs_layout = layout(&app).jobs.unwrap();
        let target = jobs_layout
            .visible_lines
            .iter()
            .find_map(|(line, rect)| match line {
                ListLine::Job(1) => Some(rect.y),
                _ => None,
            })
            .unwrap();
        let effects = app.handle_mouse(
            MouseInput {
                action: MouseAction::LeftClick,
                column: 10,
                row: target,
            },
            10,
        );
        assert_eq!(app.jobs.selected_id(), Some("job-1"));
        assert_eq!(
            effects,
            vec![Effect::FetchDetail(
                PathBuf::from("/synthetic/comgu5"),
                "job-1".to_owned()
            )]
        );
        // Tab to detail while detail is still loading: no duplicate fetch.
        let effects = key(&mut app, KeyCode::Tab, 11);
        assert!(effects.is_empty());
        assert_eq!(app.jobs.focus, JobsFocus::Detail);
        // If the detail failed, focusing the pane retries the fetch.
        app.on_detail_result("job-1", Err("job not found".to_owned()), 12);
        key(&mut app, KeyCode::Tab, 13);
        let effects = key(&mut app, KeyCode::Tab, 14);
        assert_eq!(
            effects,
            vec![Effect::FetchDetail(
                PathBuf::from("/synthetic/comgu5"),
                "job-1".to_owned()
            )]
        );
    }

    #[test]
    fn wheel_does_nothing_on_status_and_menu() {
        let mut app = app_at(80, 24);
        app.handle_mouse(
            MouseInput {
                action: MouseAction::ScrollDown,
                column: 1,
                row: 1,
            },
            0,
        );
        app.open_status();
        app.handle_mouse(
            MouseInput {
                action: MouseAction::ScrollDown,
                column: 1,
                row: 4,
            },
            1,
        );
        assert_eq!(app.screen, Screen::Status);
        assert_eq!(app.info_scroll, 0);
        assert_eq!(app.jobs.list_scroll, 0);
    }

    #[test]
    fn info_screens_open_from_the_menu_and_refresh_live_core_state() {
        let mut app = app_at(80, 24);

        // Tools: requests tools.state on open and refreshes while open.
        app.menu_selected = MenuItem::Tools as usize;
        assert_eq!(
            key(&mut app, KeyCode::Enter, 0),
            vec![Effect::FetchTools(PathBuf::from("/synthetic/comgu5"))]
        );
        assert_eq!(app.screen, Screen::Tools);
        assert_eq!(app.info_scroll, 0);
        assert_eq!(app.last_tools_request_ms, Some(0));
        assert!(app.tick(500).is_empty());
        assert_eq!(
            app.tick(1_000),
            vec![Effect::FetchTools(PathBuf::from("/synthetic/comgu5"))]
        );

        // Channels and Profile refresh Core status and their state while open.
        app.screen = Screen::Menu;
        app.menu_selected = MenuItem::Channels as usize;
        let effects = key(&mut app, KeyCode::Enter, 100);
        assert_eq!(app.screen, Screen::Channels);
        assert_eq!(
            effects,
            vec![
                Effect::FetchStatus(PathBuf::from("/synthetic/comgu5")),
                Effect::FetchConnections(PathBuf::from("/synthetic/comgu5")),
            ]
        );
        assert_eq!(app.last_status_request_ms, Some(100));
        app.on_status_result(StatusOutcome::Running, 110);
        assert!(app.tick(500).is_empty());
        assert_eq!(
            app.tick(1_100),
            vec![
                Effect::FetchStatus(PathBuf::from("/synthetic/comgu5")),
                Effect::FetchConnections(PathBuf::from("/synthetic/comgu5")),
            ]
        );

        app.screen = Screen::Menu;
        app.menu_selected = MenuItem::Profile as usize;
        let effects = key(&mut app, KeyCode::Enter, 1_200);
        assert_eq!(app.screen, Screen::Profile);
        assert_eq!(
            effects,
            vec![
                Effect::FetchStatus(PathBuf::from("/synthetic/comgu5")),
                Effect::FetchSettings(PathBuf::from("/synthetic/comgu5")),
            ]
        );

        // Scrolling works with keys and the wheel, and clamps at the bounds.
        key(&mut app, KeyCode::Down, 1_210);
        assert_eq!(app.info_scroll, 1);
        char_key(&mut app, 'j', 1_211);
        assert_eq!(app.info_scroll, 2);
        char_key(&mut app, 'k', 1_212);
        assert_eq!(app.info_scroll, 1);
        app.handle_mouse(
            MouseInput {
                action: MouseAction::ScrollDown,
                column: 10,
                row: 5,
            },
            1_213,
        );
        assert_eq!(app.info_scroll, 1 + WHEEL_INFO_STEP);
        key(&mut app, KeyCode::End, 1_214);
        assert_eq!(app.info_scroll, app.info_max_scroll());
        key(&mut app, KeyCode::Home, 1_215);
        assert_eq!(app.info_scroll, 0);
        key(&mut app, KeyCode::Esc, 1_216);
        assert_eq!(app.screen, Screen::Menu);

        // '?' opens Help from any screen and toggles back.
        app.open_tools();
        char_key(&mut app, '?', 1_300);
        assert_eq!(app.screen, Screen::Help);
        char_key(&mut app, '?', 1_301);
        assert_eq!(app.screen, Screen::Menu);

        // Without a profile, Channels/Profile do not request status.
        let mut bare = App::new(
            None,
            Viewport {
                width: 80,
                height: 24,
            },
            0,
        );
        bare.menu_selected = MenuItem::Channels as usize;
        assert!(key(&mut bare, KeyCode::Enter, 0).is_empty());
        assert_eq!(bare.screen, Screen::Channels);
        assert!(bare.tick(5_000).is_empty());
        bare.screen = Screen::Menu;
        bare.menu_selected = MenuItem::Profile as usize;
        assert!(key(&mut bare, KeyCode::Enter, 10).is_empty());
        assert_eq!(bare.screen, Screen::Profile);
        assert!(bare.tick(9_000).is_empty());
    }
}
