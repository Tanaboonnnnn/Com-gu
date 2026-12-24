//! Pure data types shared by the interactive dashboard modules.
//!
//! Nothing here touches the terminal, the filesystem or the clock: the state
//! machine, the layout/hit-testing and the renderer all exchange these plain
//! Rust values.

use std::path::PathBuf;

use comgu_local_control::activity::{ActivityJobDetail, ActivityJobSummary};
use comgu_local_control::state::{ConnectionsStateData, SettingsSummaryData, ToolsStateData};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Viewport {
    pub width: u16,
    pub height: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl Rect {
    pub const fn row(x: u16, y: u16, width: u16) -> Self {
        Self {
            x,
            y,
            width,
            height: 1,
        }
    }

    pub fn contains(&self, column: u16, row: u16) -> bool {
        column >= self.x
            && column < self.x.saturating_add(self.width)
            && row >= self.y
            && row < self.y.saturating_add(self.height)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Menu,
    Status,
    Jobs,
    Tools,
    Channels,
    Profile,
    Version,
    Help,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Status,
    StartCore,
    StopCore,
    Jobs,
    Tools,
    Channels,
    Profile,
    Version,
    Help,
    Quit,
}

impl MenuItem {
    pub const ALL: [MenuItem; 10] = [
        MenuItem::Status,
        MenuItem::StartCore,
        MenuItem::StopCore,
        MenuItem::Jobs,
        MenuItem::Tools,
        MenuItem::Channels,
        MenuItem::Profile,
        MenuItem::Version,
        MenuItem::Help,
        MenuItem::Quit,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Status => "Status",
            Self::StartCore => "Start Core",
            Self::StopCore => "Stop Core",
            Self::Jobs => "Jobs",
            Self::Tools => "Tools",
            Self::Channels => "Channels",
            Self::Profile => "Profile",
            Self::Version => "Version",
            Self::Help => "Help",
            Self::Quit => "Quit",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Status => "Live Core, lease and storage status",
            Self::StartCore => "Start Core for the profile (same as comgu start)",
            Self::StopCore => "Ask the running Core to stop (same as comgu stop)",
            Self::Jobs => "Running and finished jobs with command and output",
            Self::Tools => "MCP tool surface exposed by Core",
            Self::Channels => "ChatGPT, Gemini, OAI tunnel, Tailscale, zrok2",
            Self::Profile => "Profile path, admission, plain CLI and wire",
            Self::Version => "Show the ComGu-CLI version",
            Self::Help => "Keyboard, mouse and profile help",
            Self::Quit => "Exit the dashboard",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyCode {
    Char(char),
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Enter,
    Esc,
    Tab,
    BackTab,
    Backspace,
    Delete,
    Insert,
    F(u8),
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyPress {
    pub code: KeyCode,
    pub ctrl: bool,
    pub alt: bool,
}

impl KeyPress {
    #[cfg(test)]
    pub const fn plain(code: KeyCode) -> Self {
        Self {
            code,
            ctrl: false,
            alt: false,
        }
    }

    #[cfg(test)]
    pub const fn ctrl(code: KeyCode) -> Self {
        Self {
            code,
            ctrl: true,
            alt: false,
        }
    }

    #[cfg(test)]
    pub const fn alt(code: KeyCode) -> Self {
        Self {
            code,
            ctrl: false,
            alt: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    LeftClick,
    RightClick,
    ScrollUp,
    ScrollDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseInput {
    pub action: MouseAction,
    pub column: u16,
    pub row: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageKind {
    Info,
    Ok,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub kind: MessageKind,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusOutcome {
    Running,
    NotRunning(String),
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusState {
    Unknown,
    NoProfile,
    Running,
    NotRunning(String),
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobSummary {
    pub id: String,
    pub kind: String,
    pub state: String,
    pub preview: String,
}

impl From<ActivityJobSummary> for JobSummary {
    fn from(summary: ActivityJobSummary) -> Self {
        Self {
            id: summary.id,
            kind: summary.kind,
            state: summary.state,
            preview: summary.preview,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobDetail {
    pub id: String,
    pub kind: String,
    pub state: String,
    pub command: String,
    pub command_truncated: bool,
    pub output: String,
    pub outcome_code: Option<String>,
}

impl From<ActivityJobDetail> for JobDetail {
    fn from(detail: ActivityJobDetail) -> Self {
        Self {
            id: detail.id,
            kind: detail.kind,
            state: detail.state,
            command: detail.command,
            command_truncated: detail.command_truncated,
            output: detail.output,
            outcome_code: detail.outcome_code,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobList {
    pub running: Vec<JobSummary>,
    pub history: Vec<JobSummary>,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum JobsFocus {
    #[default]
    List,
    Detail,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum JobsPhase {
    #[default]
    Loading,
    Loaded,
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum DetailState {
    #[default]
    None,
    Loading {
        id: String,
    },
    Loaded {
        id: String,
        detail: JobDetail,
    },
    Error {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListLine {
    Section { title: &'static str, count: usize },
    Job(usize),
    Note(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteState<T> {
    Unknown,
    Reported(T),
    Error(String),
}

pub type ToolsState = RemoteState<ToolsStateData>;
pub type ConnectionsState = RemoteState<ConnectionsStateData>;
pub type SettingsState = RemoteState<SettingsSummaryData>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Quit,
    FetchStatus(PathBuf),
    StopCore(PathBuf),
    StartCore(PathBuf),
    Connect(PathBuf),
    Disconnect(PathBuf),
    FetchJobs(PathBuf),
    FetchDetail(PathBuf, String),
    FetchTools(PathBuf),
    FetchConnections(PathBuf),
    FetchSettings(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct JobsState {
    pub phase: JobsPhase,
    pub running: Vec<JobSummary>,
    pub history: Vec<JobSummary>,
    pub truncated: bool,
    pub selected: Option<usize>,
    pub list_scroll: usize,
    pub detail: DetailState,
    pub detail_scroll: usize,
    pub focus: JobsFocus,
    pub last_list_request_ms: Option<u64>,
}

impl JobsState {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn job_count(&self) -> usize {
        self.running.len() + self.history.len()
    }

    pub fn job_at(&self, flat: usize) -> Option<&JobSummary> {
        if flat < self.running.len() {
            self.running.get(flat)
        } else {
            self.history.get(flat - self.running.len())
        }
    }

    pub fn selected_job(&self) -> Option<&JobSummary> {
        self.selected.and_then(|flat| self.job_at(flat))
    }

    pub fn selected_id(&self) -> Option<&str> {
        self.selected_job().map(|job| job.id.as_str())
    }

    pub fn flat_index_of(&self, id: &str) -> Option<usize> {
        if let Some(index) = self.running.iter().position(|job| job.id == id) {
            return Some(index);
        }
        self.history
            .iter()
            .position(|job| job.id == id)
            .map(|index| self.running.len() + index)
    }

    /// Running jobs first, then finished history, each in the order supplied
    /// by the read-only activity feed (newest first).
    pub fn list_lines(&self) -> Vec<ListLine> {
        let mut lines = Vec::new();
        if !self.running.is_empty() {
            lines.push(ListLine::Section {
                title: "Running",
                count: self.running.len(),
            });
            for index in 0..self.running.len() {
                lines.push(ListLine::Job(index));
            }
        }
        if !self.history.is_empty() {
            lines.push(ListLine::Section {
                title: "History",
                count: self.history.len(),
            });
            for index in 0..self.history.len() {
                lines.push(ListLine::Job(self.running.len() + index));
            }
        }
        if self.truncated {
            lines.push(ListLine::Note("… more jobs not shown".to_owned()));
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(id: &str, state: &str) -> JobSummary {
        JobSummary {
            id: id.to_owned(),
            kind: "exec".to_owned(),
            state: state.to_owned(),
            preview: format!("preview {id}"),
        }
    }

    #[test]
    fn list_lines_put_running_before_history_in_feed_order() {
        let jobs = JobsState {
            running: vec![summary("job-3", "running"), summary("job-2", "queued")],
            history: vec![summary("job-4", "succeeded"), summary("job-1", "failed")],
            truncated: true,
            ..JobsState::default()
        };
        assert_eq!(
            jobs.list_lines(),
            vec![
                ListLine::Section {
                    title: "Running",
                    count: 2
                },
                ListLine::Job(0),
                ListLine::Job(1),
                ListLine::Section {
                    title: "History",
                    count: 2
                },
                ListLine::Job(2),
                ListLine::Job(3),
                ListLine::Note("… more jobs not shown".to_owned()),
            ]
        );
        assert_eq!(jobs.job_at(0).map(|job| job.id.as_str()), Some("job-3"));
        assert_eq!(jobs.job_at(2).map(|job| job.id.as_str()), Some("job-4"));
        assert_eq!(jobs.flat_index_of("job-1"), Some(3));
        assert_eq!(jobs.flat_index_of("missing"), None);
    }

    #[test]
    fn rect_contains_uses_half_open_bounds() {
        let rect = Rect {
            x: 2,
            y: 3,
            width: 4,
            height: 2,
        };
        assert!(rect.contains(2, 3));
        assert!(rect.contains(5, 4));
        assert!(!rect.contains(6, 3));
        assert!(!rect.contains(2, 5));
        assert!(!rect.contains(1, 3));
        assert!(!Rect::row(0, 0, 0).contains(0, 0));
    }
}
