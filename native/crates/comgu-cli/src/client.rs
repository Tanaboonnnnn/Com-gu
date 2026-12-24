//! Authenticated local control client commands (`status`, `stop`) and the
//! structured result helpers reused by the interactive dashboard.
//!
//! The plain commands keep their exact plain/`--json` bytes and exit codes;
//! the dashboard reads the same results without printing.

use crate::style;
use comgu_local_control::Method;
use comgu_local_control::activity::{ActivityError, ActivityJobDetail, ActivityListData};
use comgu_local_control::state::{
    ConnectionsStateData, SettingsSummaryData, StateError, ToolsStateData,
};
use comgu_local_control::status_client::{StatusReply, StatusReport};
use comgu_local_control::token::read_token;
use comgu_local_control::transport::{
    self, ActivityClientError, RequestError, StateClientError, StatusReportError,
};
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

const STATUS_JSON: &[u8] =
    b"{\"runtime\":\"running\",\"lease\":\"held\",\"storage\":\"not_opened\"}\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlFailure {
    ProfileRefused,
    TokenRefused,
    Refused,
    NoOwner,
    Exchange,
}

impl ControlFailure {
    pub fn message(self) -> &'static str {
        match self {
            Self::ProfileRefused => "ComGu profile location refused.",
            Self::TokenRefused => "ComGu control token refused.",
            Self::Refused => "ComGu Core refused the control request.",
            Self::NoOwner => "No ComGu Core owns this profile.",
            Self::Exchange => "ComGu Core control exchange failed.",
        }
    }
}

/// Authenticated `status` request. `Ok` carries the only live reply the
/// local-control wire defines (lease held, storage not opened).
pub fn status_result(profile: &Path) -> Result<StatusReply, ControlFailure> {
    status_report_result(profile).map(|report| report.reply)
}

/// Authenticated `status` request including the additive Core version when
/// the Core reports it.
pub fn status_report_result(profile: &Path) -> Result<StatusReport, ControlFailure> {
    let admitted = crate::profile::admit(profile).map_err(|_| ControlFailure::ProfileRefused)?;
    let token = read_token(&admitted).map_err(|_| ControlFailure::TokenRefused)?;
    match transport::request_status_report(&admitted, token.as_str()) {
        Ok(report) if report.reply == StatusReply::LeaseHeldStorageNotOpened => Ok(report),
        Ok(_) => Err(ControlFailure::Refused),
        Err(StatusReportError::Connect) => Err(ControlFailure::NoOwner),
        Err(_) => Err(ControlFailure::Exchange),
    }
}

/// Authenticated `shutdown` request.
pub fn stop_result(profile: &Path) -> Result<StatusReply, ControlFailure> {
    method_result(profile, Method::Shutdown)
}

/// Authenticated `connect` request: ask the Core to connect its channels.
pub fn connect_result(profile: &Path) -> Result<StatusReply, ControlFailure> {
    method_result(profile, Method::Connect)
}

/// Authenticated `disconnect` request: ask the Core to disconnect its channels.
pub fn disconnect_result(profile: &Path) -> Result<StatusReply, ControlFailure> {
    method_result(profile, Method::Disconnect)
}

fn method_result(profile: &Path, method: Method) -> Result<StatusReply, ControlFailure> {
    let admitted = crate::profile::admit(profile).map_err(|_| ControlFailure::ProfileRefused)?;
    let token = read_token(&admitted).map_err(|_| ControlFailure::TokenRefused)?;
    match transport::request(&admitted, token.as_str(), method) {
        Ok(reply @ StatusReply::LeaseHeldStorageNotOpened) => Ok(reply),
        Ok(StatusReply::Refused) => Err(ControlFailure::Refused),
        Err(RequestError::Connect) => Err(ControlFailure::NoOwner),
        Err(RequestError::Exchange(_)) => Err(ControlFailure::Exchange),
    }
}

/// Bounded read-only `activity.list` request for the dashboard.
pub fn activity_list_result(profile: &Path) -> Result<ActivityListData, String> {
    let admitted = crate::profile::admit(profile)
        .map_err(|_| ControlFailure::ProfileRefused.message().to_owned())?;
    let token =
        read_token(&admitted).map_err(|_| ControlFailure::TokenRefused.message().to_owned())?;
    transport::request_activity_list(&admitted, token.as_str()).map_err(activity_failure_message)
}

/// Bounded read-only `activity.detail` request for the dashboard.
pub fn activity_detail_result(profile: &Path, id: &str) -> Result<ActivityJobDetail, String> {
    let admitted = crate::profile::admit(profile)
        .map_err(|_| ControlFailure::ProfileRefused.message().to_owned())?;
    let token =
        read_token(&admitted).map_err(|_| ControlFailure::TokenRefused.message().to_owned())?;
    transport::request_activity_detail(&admitted, token.as_str(), id)
        .map_err(activity_failure_message)
}

/// Bounded read-only `tools.state` request for the dashboard.
pub fn tools_state_result(profile: &Path) -> Result<ToolsStateData, String> {
    let admitted = crate::profile::admit(profile)
        .map_err(|_| ControlFailure::ProfileRefused.message().to_owned())?;
    let token =
        read_token(&admitted).map_err(|_| ControlFailure::TokenRefused.message().to_owned())?;
    transport::request_tools_state(&admitted, token.as_str()).map_err(state_failure_message)
}

/// Bounded read-only `connections.state` request for the dashboard.
pub fn connections_state_result(profile: &Path) -> Result<ConnectionsStateData, String> {
    let admitted = crate::profile::admit(profile)
        .map_err(|_| ControlFailure::ProfileRefused.message().to_owned())?;
    let token =
        read_token(&admitted).map_err(|_| ControlFailure::TokenRefused.message().to_owned())?;
    transport::request_connections_state(&admitted, token.as_str()).map_err(state_failure_message)
}

/// Bounded read-only `settings.summary` request for the dashboard.
pub fn settings_summary_result(profile: &Path) -> Result<SettingsSummaryData, String> {
    let admitted = crate::profile::admit(profile)
        .map_err(|_| ControlFailure::ProfileRefused.message().to_owned())?;
    let token =
        read_token(&admitted).map_err(|_| ControlFailure::TokenRefused.message().to_owned())?;
    transport::request_settings_summary(&admitted, token.as_str()).map_err(state_failure_message)
}

fn activity_failure_message(error: ActivityClientError) -> String {
    match error {
        ActivityClientError::Connect => ControlFailure::NoOwner.message().to_owned(),
        ActivityClientError::Exchange | ActivityClientError::Decode => {
            ControlFailure::Exchange.message().to_owned()
        }
        ActivityClientError::Invalid => "ComGu activity request refused.".to_owned(),
        ActivityClientError::Refused(ActivityError::Denied) => {
            ControlFailure::Refused.message().to_owned()
        }
        ActivityClientError::Refused(error) => error.message().to_owned(),
    }
}

fn state_failure_message(error: StateClientError) -> String {
    match error {
        StateClientError::Connect => ControlFailure::NoOwner.message().to_owned(),
        StateClientError::Exchange | StateClientError::Decode => {
            ControlFailure::Exchange.message().to_owned()
        }
        StateClientError::Invalid => "ComGu state request refused.".to_owned(),
        StateClientError::Refused(StateError::Denied) => {
            ControlFailure::Refused.message().to_owned()
        }
        StateClientError::Refused(error) => error.message().to_owned(),
    }
}

pub fn status(profile: &Path, json: bool, no_color: bool) -> ExitCode {
    match status_result(profile) {
        Ok(_) => {
            if json {
                write_stdout(STATUS_JSON)
            } else {
                let rendered = style::status(style::stdout_depth(no_color));
                write_stdout(rendered.as_bytes())
            }
        }
        Err(error) => fail(no_color, error.message()),
    }
}

pub fn stop(profile: &Path, no_color: bool) -> ExitCode {
    match stop_result(profile) {
        Ok(_) => {
            let rendered = style::stop_requested(style::stdout_depth(no_color));
            write_stdout(rendered.as_bytes())
        }
        Err(error) => fail(no_color, error.message()),
    }
}

pub fn connect(profile: &Path, json: bool, no_color: bool) -> ExitCode {
    match connect_result(profile) {
        Ok(_) => {
            if json {
                write_stdout(b"{\"requested\":\"connect\"}\n")
            } else {
                let rendered = style::connect_requested(style::stdout_depth(no_color));
                write_stdout(rendered.as_bytes())
            }
        }
        Err(error) => fail(no_color, error.message()),
    }
}

pub fn disconnect(profile: &Path, json: bool, no_color: bool) -> ExitCode {
    match disconnect_result(profile) {
        Ok(_) => {
            if json {
                write_stdout(b"{\"requested\":\"disconnect\"}\n")
            } else {
                let rendered = style::disconnected(style::stdout_depth(no_color));
                write_stdout(rendered.as_bytes())
            }
        }
        Err(error) => fail(no_color, error.message()),
    }
}

macro_rules! write_json {
    ($value:expr, $no_color:expr) => {{
        match serde_json::to_string($value) {
            Ok(text) => write_stdout(format!("{text}\n").as_bytes()),
            Err(_) => fail($no_color, "ComGu output could not be encoded."),
        }
    }};
}

pub fn tools(profile: &Path, json: bool, no_color: bool) -> ExitCode {
    match tools_state_result(profile) {
        Ok(data) => {
            if json {
                write_json!(&data, no_color)
            } else {
                let rendered = style::tools(style::stdout_depth(no_color), &data);
                write_stdout(rendered.as_bytes())
            }
        }
        Err(message) => fail(no_color, &message),
    }
}

pub fn channels(profile: &Path, json: bool, no_color: bool) -> ExitCode {
    match connections_state_result(profile) {
        Ok(data) => {
            if json {
                write_json!(&data, no_color)
            } else {
                let rendered = style::channels(style::stdout_depth(no_color), &data);
                write_stdout(rendered.as_bytes())
            }
        }
        Err(message) => fail(no_color, &message),
    }
}

pub fn activity(profile: &Path, args: &[String], json: bool, no_color: bool) -> ExitCode {
    match args {
        [] => activity_list(profile, json, no_color),
        [action] if action == "list" => activity_list(profile, json, no_color),
        [action, id] if action == "show" || action == "detail" => {
            activity_detail(profile, id, json, no_color)
        }
        _ => {
            let rendered = style::activity_usage(style::stderr_depth(no_color));
            let _ = io::stderr().lock().write_all(rendered.as_bytes());
            ExitCode::from(2)
        }
    }
}

fn activity_list(profile: &Path, json: bool, no_color: bool) -> ExitCode {
    match activity_list_result(profile) {
        Ok(data) => {
            if json {
                write_json!(&data, no_color)
            } else {
                let rendered = style::activity_list(style::stdout_depth(no_color), &data);
                write_stdout(rendered.as_bytes())
            }
        }
        Err(message) => fail(no_color, &message),
    }
}

fn activity_detail(profile: &Path, id: &str, json: bool, no_color: bool) -> ExitCode {
    match activity_detail_result(profile, id) {
        Ok(detail) => {
            if json {
                write_json!(&detail, no_color)
            } else {
                let rendered = style::activity_detail(style::stdout_depth(no_color), &detail);
                write_stdout(rendered.as_bytes())
            }
        }
        Err(message) => fail(no_color, &message),
    }
}

pub fn profile(profile: &Path, json: bool, no_color: bool) -> ExitCode {
    match settings_summary_result(profile) {
        Ok(data) => {
            if json {
                write_json!(&data, no_color)
            } else {
                let rendered = style::profile(style::stdout_depth(no_color), &data);
                write_stdout(rendered.as_bytes())
            }
        }
        Err(message) => fail(no_color, &message),
    }
}

fn write_stdout(bytes: &[u8]) -> ExitCode {
    match io::stdout().lock().write_all(bytes) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn fail(no_color: bool, message: &str) -> ExitCode {
    let rendered = style::error(style::stderr_depth(no_color), message);
    let mut stderr = io::stderr().lock();
    let _ = stderr.write_all(rendered.as_bytes());
    ExitCode::FAILURE
}
