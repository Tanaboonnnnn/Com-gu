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
    let admitted = crate::profile::admit(profile).map_err(|_| ControlFailure::ProfileRefused)?;
    let token = read_token(&admitted).map_err(|_| ControlFailure::TokenRefused)?;
    match transport::request(&admitted, token.as_str(), Method::Shutdown) {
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

// Both diagnostic views make exactly one authenticated local request.
// Reading the settings file directly (or creating a new profile) would not
// establish what the live Core has actually admitted.
fn diagnostic_summary(profile: &Path) -> Result<SettingsSummaryData, String> {
    settings_summary_result(profile).and_then(require_active_lease)
}

fn require_active_lease(data: SettingsSummaryData) -> Result<SettingsSummaryData, String> {
    if data.lease != "held" {
        return Err("ComGu Core does not hold the profile lease.".to_owned());
    }
    Ok(data)
}

fn doctor_json(data: &SettingsSummaryData) -> serde_json::Value {
    serde_json::json!({
        "lease": data.lease,
        "roots": data.approved_roots.len(),
        "read_only": data.read_only,
        "machine": {"status": "NOT_RUN"},
        "credential": {"status": "NOT_RUN"},
        "desktop": {"backend_configured": data.desktop_backend, "status": "NOT_RUN"}
    })
}

fn doctor_text(data: &SettingsSummaryData) -> String {
    format!(
        "Lease: {}\nMachine identity: NOT_RUN\nApproved roots: {}\nSecure credentials: NOT_RUN\nDesktop: {} (live capabilities NOT_RUN)\nRead-only: {}\n",
        data.lease,
        data.approved_roots.len(),
        if data.desktop_backend {
            "backend configured"
        } else {
            "no backend configured"
        },
        if data.read_only { "on" } else { "off" },
    )
}

fn roots_json(data: &SettingsSummaryData) -> Vec<serde_json::Value> {
    data.approved_roots
        .iter()
        .map(|root| serde_json::json!({"name": root.alias, "path": root.path}))
        .collect()
}

fn roots_text(data: &SettingsSummaryData) -> String {
    if data.approved_roots.is_empty() {
        return "No approved roots.\n".to_owned();
    }
    let mut out = String::new();
    for root in &data.approved_roots {
        out.push_str(&format!("{}\t{}\n", root.alias, root.path));
    }
    out
}

/// Show current per-surface grants, not offline requested permission flags.
/// The owner summary and tool projection are bounded authenticated reads.
pub fn permissions(profile: &Path, json: bool, no_color: bool) -> ExitCode {
    let data = diagnostic_summary(profile)
        .and_then(|summary| tools_state_result(profile).map(|tools| (summary, tools)));
    match data {
        Ok((summary, tools)) if json => write_json!(
            &serde_json::json!({
                "read_only": summary.read_only,
                "surfaces": tools.surfaces.iter().map(|s| serde_json::json!({
                    "surface": s.surface, "capabilities": s.capabilities
                })).collect::<Vec<_>>()
            }),
            no_color
        ),
        Ok((summary, tools)) => {
            let message = format!(
                "Read-only: {}\n{}",
                if summary.read_only { "on" } else { "off" },
                style::tools(style::stdout_depth(no_color), &tools)
            );
            write_stdout(message.as_bytes())
        }
        Err(message) => fail(no_color, &message),
    }
}

/// Identity management is not implemented by the native settings protocol.
/// Prove only which local profile/lease the owner reports.
pub fn machine(profile: &Path, json: bool, no_color: bool) -> ExitCode {
    match diagnostic_summary(profile) {
        Ok(data) if json => write_json!(
            &serde_json::json!({
                "profile": data.profile, "lease": data.lease, "machine_identity": "NOT_RUN"
            }),
            no_color
        ),
        Ok(data) => write_stdout(
            format!(
                "Profile: {}\nLease: {}\nMachine identity: NOT_RUN\n",
                data.profile, data.lease
            )
            .as_bytes(),
        ),
        Err(message) => fail(no_color, &message),
    }
}

/// A live owner does not prove an OS service exists. Do not start a service
/// or infer a service manager state from the authenticated owner response.
pub fn service_status(profile: &Path, json: bool, no_color: bool) -> ExitCode {
    match status_result(profile) {
        Ok(_) if json => write_json!(
            &serde_json::json!({
                "runtime": "running", "lease": "held", "os_service": "NOT_RUN"
            }),
            no_color
        ),
        Ok(_) => write_stdout(b"Core owner: running\nOS service: NOT_RUN\n"),
        Err(error) => fail(no_color, error.message()),
    }
}

/// v4 doctor covered machine identity, secure credentials, roots and desktop.
/// Only the live settings summary is proven by the v5 local-control protocol.
/// Unknown diagnostics stay NOT_RUN; backend presence is not desktop health.
pub fn doctor(profile: &Path, json: bool, no_color: bool) -> ExitCode {
    match diagnostic_summary(profile) {
        Ok(data) if json => write_json!(&doctor_json(&data), no_color),
        Ok(data) => write_stdout(doctor_text(&data).as_bytes()),
        Err(message) => fail(no_color, &message),
    }
}

/// v4's `roots [list]` output shape is retained for the approved roots in the
/// live owner snapshot. Their paths are already explicitly released to this
/// authenticated local client by settings.summary. No other profile paths,
/// tokens, channel credentials or unapproved locations are returned.
pub fn roots(profile: &Path, json: bool, no_color: bool) -> ExitCode {
    match diagnostic_summary(profile) {
        Ok(data) if json => write_json!(&roots_json(&data), no_color),
        Ok(data) => write_stdout(roots_text(&data).as_bytes()),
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

#[cfg(test)]
mod diagnostic_tests {
    use super::*;
    use comgu_local_control::state::{ApprovedRootSummary, ConnectionFlags};

    fn fixture() -> SettingsSummaryData {
        SettingsSummaryData {
            profile: "/PRIVATE-SYNTHETIC-PROFILE/comgu5".to_owned(),
            admission: "admitted".to_owned(),
            lease: "held".to_owned(),
            approved_roots: vec![ApprovedRootSummary {
                alias: "work".to_owned(),
                path: "/approved/SYNTHETIC-ROOT".to_owned(),
            }],
            desktop_backend: false,
            max_concurrent_jobs: 2,
            exec_max_sessions: 4,
            exec_output_limit: 1024,
            log_limit_bytes: 1024,
            read_only: false,
            connections: ConnectionFlags::default(),
        }
    }

    #[test]
    fn doctor_is_bounded_and_does_not_claim_unobserved_capabilities() {
        for configured in [false, true] {
            let mut data = fixture();
            data.desktop_backend = configured;
            data.read_only = configured;
            let expected = serde_json::json!({
                "lease": "held", "roots": 1, "read_only": configured,
                "machine": {"status": "NOT_RUN"}, "credential": {"status": "NOT_RUN"},
                "desktop": {"backend_configured": configured, "status": "NOT_RUN"}
            });
            assert_eq!(doctor_json(&data), expected);
            let text = doctor_text(&data);
            assert!(text.contains("Approved roots: 1\n"));
            assert!(text.contains("Secure credentials: NOT_RUN\n"));
            assert!(text.contains("(live capabilities NOT_RUN)\n"));
            assert!(!text.contains("SYNTHETIC-ROOT"));
            assert!(!text.contains("PRIVATE-SYNTHETIC-PROFILE"));
        }
    }

    #[test]
    fn roots_show_only_approved_roots_using_v4_shape() {
        let mut data = fixture();
        assert_eq!(roots_text(&data), "work\t/approved/SYNTHETIC-ROOT\n");
        assert_eq!(
            roots_json(&data),
            vec![serde_json::json!({
                "name": "work", "path": "/approved/SYNTHETIC-ROOT"
            })]
        );
        data.approved_roots.clear();
        assert_eq!(roots_text(&data), "No approved roots.\n");
        assert!(roots_json(&data).is_empty());
    }

    #[test]
    fn released_lease_is_refused_without_output() {
        let mut data = fixture();
        assert!(require_active_lease(data.clone()).is_ok());
        data.lease = "released".to_owned();
        assert_eq!(
            require_active_lease(data).unwrap_err(),
            "ComGu Core does not hold the profile lease."
        );
    }
}
