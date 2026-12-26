// Shared by the packaged owner window on Linux and Windows. These commands are not
// MCP tools and do not add wire authority to the external private-control client.
use super::*;

const NO_OWNER_FEED: &str = "Activity and Health require this window's running Core.";
const STALE_OWNER_FEED: &str = "The Core or Activity changed. Refresh before copying.";

impl Lifecycle {
    fn observations_for(
        &self,
        owner: &OwnerIdentity,
        state: &ActivityState,
    ) -> Result<comgu_core_runtime::OwnerObservations, String> {
        self.require_open()?;
        let slot = self.slot.try_lock().map_err(|_| "Core is busy.")?;
        let host = slot.as_ref().ok_or(NO_OWNER_FEED)?;
        let profile = state.current_profile().ok_or(NO_OWNER_FEED)?;
        let marker = host.owner_marker().ok_or(NO_OWNER_FEED)?;
        if !owner.matches(&profile, &marker) {
            return Err(NO_OWNER_FEED.into());
        }
        host.owner_observations()
            .ok_or_else(|| NO_OWNER_FEED.into())
    }
}

fn owner_home(window: &tauri::WebviewWindow, focused: bool) -> Result<(), String> {
    if window.label() != "home" || (focused && !window.is_focused().unwrap_or(false)) {
        return Err("Use the local ComGu window.".into());
    }
    Ok(())
}

#[tauri::command]
pub fn owner_activity_snapshot(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
) -> Result<comgu_core_runtime::OwnerSnapshot, String> {
    owner_home(&window, false)?;
    let owner = lifecycle.owner_identity(&state)?;
    let result = lifecycle
        .observations_for(&owner, &state)?
        .snapshot()
        .ok_or(NO_OWNER_FEED)?;
    if !lifecycle.owner_current(&state, &owner) {
        return Err(NO_OWNER_FEED.into());
    }
    Ok(result)
}

#[derive(serde::Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum OwnerEventFilter {
    Device,
    All,
    Problems,
}

#[derive(serde::Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum OwnerExportFormat {
    Text,
    Json,
}

// Private constructor: only projection of the native owner feed can use
// the activity-specific larger clipboard limit. Never accept data from IPC.
pub(crate) struct OwnerActivityExport(String);

impl OwnerActivityExport {
    pub(crate) fn into_string(self) -> String {
        self.0
    }
}

fn event_export(
    snapshot: &comgu_core_runtime::OwnerSnapshot,
    filter: OwnerEventFilter,
    format: OwnerExportFormat,
) -> Result<OwnerActivityExport, String> {
    use std::fmt::Write;
    let rows: Vec<_> = snapshot
        .events
        .iter()
        .filter(|event| match filter {
            OwnerEventFilter::All => true,
            OwnerEventFilter::Device => event.kind == "device",
            OwnerEventFilter::Problems => event.status == "error",
        })
        .collect();
    if rows.is_empty() {
        return Err("No recorded events match this filter.".into());
    }
    let value = match format {
        OwnerExportFormat::Json => serde_json::to_string_pretty(&rows)
            .map_err(|_| "Activity export unavailable.".to_owned())?,
        OwnerExportFormat::Text => {
            let mut output = String::new();
            for event in rows {
                let _ = write!(
                    output,
                    "{}  {}  {}  {}  {}  {}",
                    event.timestamp_ms,
                    event.kind,
                    event.source,
                    event.operation,
                    event.phase,
                    event.status
                );
                if let Some(ms) = event.duration_ms {
                    let _ = write!(output, "  {ms}ms");
                }
                output.push('\n');
            }
            output
        }
    };
    if value.len() > crate::native_clipboard::MAX_ACTIVITY_COPY_BYTES || value.contains('\0') {
        return Err("Activity export exceeds the bounded metadata limit.".into());
    }
    Ok(OwnerActivityExport(value))
}

fn feed_revision_current(feed: &comgu_core_runtime::OwnerObservations, revision: &str) -> bool {
    feed.revision().as_deref() == Some(revision)
}

fn current_activity_export(
    feed: &comgu_core_runtime::OwnerObservations,
    filter: OwnerEventFilter,
    format: OwnerExportFormat,
    revision: &str,
) -> Result<OwnerActivityExport, String> {
    let snap = feed.snapshot().ok_or(NO_OWNER_FEED)?;
    if snap.revision != revision {
        return Err(STALE_OWNER_FEED.into());
    }
    event_export(&snap, filter, format)
}

#[tauri::command]
pub async fn owner_activity_copy(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
    format: OwnerExportFormat,
    filter: OwnerEventFilter,
    revision: String,
) -> Result<bool, String> {
    owner_home(&window, true)?;
    if revision.is_empty() || revision.len() > 41 {
        return Err(STALE_OWNER_FEED.into());
    }
    let lifecycle = lifecycle.inner().clone();
    let state = state.inner().clone();
    let _action = lifecycle.begin_picker_action()?;
    let owner = lifecycle.owner_identity(&state)?;
    let feed = lifecycle.observations_for(&owner, &state)?;
    // Source from the current native snapshot, never text or JSON supplied by a renderer.
    let value = current_activity_export(&feed, filter, format, &revision)?;
    let focus = window.clone();
    native_copy_payload(
        window,
        crate::native_clipboard::ClipboardValue::Activity(value),
        move || {
            focus.is_focused().unwrap_or(false)
                && lifecycle.owner_current(&state, &owner)
                && feed_revision_current(&feed, &revision)
        },
    )
    .await?;
    Ok(true)
}

#[tauri::command]
pub fn owner_health_snapshot(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
) -> Result<comgu_core_runtime::OwnerFacts, String> {
    owner_home(&window, false)?;
    let owner = lifecycle.owner_identity(&state)?;
    let result = lifecycle
        .observations_for(&owner, &state)?
        .facts()
        .ok_or(NO_OWNER_FEED)?;
    if !lifecycle.owner_current(&state, &owner) {
        return Err(NO_OWNER_FEED.into());
    }
    Ok(result)
}

#[derive(serde::Serialize)]
pub struct OwnerCheck {
    id: &'static str,
    label: &'static str,
    status: &'static str,
}

#[derive(serde::Serialize)]
pub struct OwnerCheckReport {
    checked_at_ms: u64,
    checks: Vec<OwnerCheck>,
}

fn check_row(id: &'static str, label: &'static str, result: Option<bool>) -> OwnerCheck {
    let status = match result {
        Some(true) => "ok",
        Some(false) => "error",
        None => "not_run",
    };
    OwnerCheck { id, label, status }
}

#[tauri::command]
pub async fn owner_run_checks(
    window: tauri::WebviewWindow,
    state: State<'_, ActivityState>,
    lifecycle: State<'_, Lifecycle>,
) -> Result<OwnerCheckReport, String> {
    owner_home(&window, true)?;
    let state = state.inner().clone();
    let lifecycle = lifecycle.inner().clone();
    if lifecycle.checks_active.swap(true, Ordering::AcqRel) {
        return Err("Checks already in progress.".into());
    }
    let active = OwnerAction(Arc::clone(&lifecycle.checks_active));
    let owner = lifecycle.owner_identity(&state)?;
    let feed = lifecycle.observations_for(&owner, &state)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _active = active;
        let current = || lifecycle.owner_current(&state, &owner);
        let confirm = || {
            if current() {
                Ok(())
            } else {
                Err(NO_OWNER_FEED.to_owned())
            }
        };
        confirm()?;
        let listener = feed.check_local_listener();
        confirm()?;
        // Read typed, authenticated owner status. Never invoke tools, change exposure,
        // count our private diagnostics as a caller, or send requests through a tunnel.
        let tools = crate::activity::tools_state_for(&owner.profile);
        confirm()?;
        let channels = crate::activity::connections_state_for(&owner.profile);
        confirm()?;
        let facts = feed.facts().ok_or(NO_OWNER_FEED)?;
        let route = channels
            .as_ref()
            .ok()
            .and_then(|view| view.channels.iter().find(|v| v.channel == "oai_tunnel"));
        let route_check = route.and_then(|row| match row.state.as_str() {
            "running" => Some(true),
            "refused" | "stopped" => Some(false),
            _ => None,
        });
        let caller_seen = channels.as_ref().ok().is_some_and(|view| {
            view.channels.iter().any(|c| {
                matches!(c.channel.as_str(), "chatgpt_core" | "chatgpt_desktop") && c.request_seen
            })
        });
        let live_tools = tools.as_ref().ok().map(|catalog| {
            catalog
                .surfaces
                .iter()
                .any(|surface| surface.tools.iter().any(|tool| tool.live))
        });
        let checks = vec![
            check_row(
                "listener",
                "Local MCP listener accepts a loopback connection",
                Some(listener),
            ),
            check_row(
                "catalog",
                "Tool catalog responds over authenticated local control",
                Some(tools.is_ok()),
            ),
            check_row(
                "permissions",
                "At least one tool is currently available",
                live_tools,
            ),
            check_row(
                "channels",
                "Connection state responds over authenticated local control",
                Some(channels.is_ok()),
            ),
            check_row(
                "openai_route",
                "OpenAI Core tunnel: latest supervisor evidence",
                route_check,
            ),
            check_row(
                "caller",
                "Authenticated Core/Desktop request observed this session",
                caller_seen.then_some(true),
            ),
            check_row(
                "tool_call",
                "Core/Desktop tool dispatched this session",
                facts.last_chatgpt_call_ms.map(|_| true),
            ),
        ];
        confirm()?;
        let checked_at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "System clock unavailable.")?
            .as_millis() as u64;
        Ok(OwnerCheckReport {
            checked_at_ms,
            checks,
        })
    })
    .await
    .map_err(|_| "Local checks could not be completed.".to_owned())?
}

#[cfg(test)]
mod owner_observation_view_tests {
    use super::*;
    use comgu_core_runtime::{OwnerEvent, OwnerSnapshot};
    #[test]
    fn exports_only_rows_matching_requested_filter_and_never_fabricates_empty_reports() {
        let row = OwnerEvent {
            id: "event-1".into(),
            kind: "device",
            source: "core",
            operation: "find",
            phase: "complete",
            timestamp_ms: 15,
            duration_ms: Some(4),
            status: "ok",
        };
        let error = OwnerEvent {
            id: "event-2".into(),
            kind: "general",
            source: "runtime",
            operation: "gateway_refused",
            phase: "observed",
            duration_ms: None,
            status: "error",
            ..row.clone()
        };
        let snap = OwnerSnapshot {
            events: vec![error, row],
            revision: "7:2".into(),
            truncated: false,
        };
        let errors =
            event_export(&snap, OwnerEventFilter::Problems, OwnerExportFormat::Json).unwrap();
        let rows: serde_json::Value = serde_json::from_str(&errors.into_string()).unwrap();
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["operation"], "gateway_refused");
        let device =
            event_export(&snap, OwnerEventFilter::Device, OwnerExportFormat::Text).unwrap();
        let device = device.into_string();
        assert!(device.contains("core  find  complete  ok  4ms"));
        assert!(!device.contains("gateway_refused"));
        let empty = OwnerSnapshot {
            events: vec![],
            ..snap
        };
        assert!(event_export(&empty, OwnerEventFilter::All, OwnerExportFormat::Text).is_err());
    }

    #[test]
    fn full_native_metadata_ring_fits_both_formats_without_relaxing_raw_copy_limit() {
        use crate::native_clipboard::{ClipboardValue, MAX_ACTIVITY_COPY_BYTES};
        let feed = comgu_core_runtime::OwnerObservations::default();
        for _ in 0..=160 {
            feed.observe_runtime("zrok_owner_observation_unavailable", true);
        }
        let snap = feed.snapshot().unwrap();
        assert_eq!(snap.events.len(), 160);
        assert!(snap.truncated);
        for format in [OwnerExportFormat::Text, OwnerExportFormat::Json] {
            let export =
                current_activity_export(&feed, OwnerEventFilter::All, format, &snap.revision)
                    .unwrap();
            let value = ClipboardValue::Activity(export).into_admissible().unwrap();
            assert!(value.len() > 4096 && value.len() <= MAX_ACTIVITY_COPY_BYTES);
            assert!(
                ClipboardValue::Field(value.clone())
                    .into_admissible()
                    .is_none()
            );
            match format {
                OwnerExportFormat::Json => {
                    let rows: serde_json::Value = serde_json::from_str(&value).unwrap();
                    assert_eq!(rows.as_array().unwrap().len(), 160);
                    assert_eq!(rows[0]["id"], "event-161");
                    assert_eq!(rows[159]["id"], "event-2");
                    assert!(
                        rows.as_array()
                            .unwrap()
                            .iter()
                            .all(|row| row.as_object().unwrap().len() == 8
                                && row["operation"] == "zrok_owner_observation_unavailable")
                    );
                }
                OwnerExportFormat::Text => assert_eq!(value.lines().count(), 160),
            }
        }
        // Bound the worst supported numeric and fixed descriptor field sizes, not
        // only the small timestamps and sequential IDs in a short-lived test.
        let maximal_row = OwnerEvent {
            id: format!("event-{}", u64::MAX),
            kind: "general",
            source: "desktop",
            operation: "zrok_owner_observation_unavailable",
            phase: "complete",
            timestamp_ms: u64::MAX,
            duration_ms: Some(u64::MAX),
            status: "error",
        };
        let maximal = OwnerSnapshot {
            events: vec![maximal_row; 160],
            ..snap
        };
        let value = ClipboardValue::Activity(
            event_export(&maximal, OwnerEventFilter::All, OwnerExportFormat::Json).unwrap(),
        )
        .into_admissible()
        .unwrap();
        assert!(value.len() <= MAX_ACTIVITY_COPY_BYTES);
        let rows: Vec<serde_json::Value> = serde_json::from_str(&value).unwrap();
        assert_eq!(rows.len(), 160);
        assert_eq!(rows[159]["duration_ms"].as_u64(), Some(u64::MAX));
    }

    #[test]
    fn activity_export_refuses_old_revisions_before_projection_and_at_dispatch() {
        use comgu_core_runtime::OwnerObservations;
        let feed = OwnerObservations::default();
        feed.observe_runtime("core_started", false);
        let revision = feed.revision().unwrap();
        assert!(
            current_activity_export(
                &feed,
                OwnerEventFilter::All,
                OwnerExportFormat::Json,
                &revision
            )
            .is_ok()
        );
        assert!(feed_revision_current(&feed, &revision));
        feed.observe_runtime("gateway_refused", true);
        assert!(!feed_revision_current(&feed, &revision));
        assert_eq!(
            current_activity_export(
                &feed,
                OwnerEventFilter::All,
                OwnerExportFormat::Json,
                &revision
            )
            .err()
            .as_deref(),
            Some(STALE_OWNER_FEED)
        );

        // Matching serial number after runtime replacement is also stale.
        let replacement = OwnerObservations::default();
        replacement.observe_runtime("core_started", false);
        assert!(!feed_revision_current(&replacement, &revision));
        assert_eq!(
            current_activity_export(
                &replacement,
                OwnerEventFilter::All,
                OwnerExportFormat::Json,
                &revision
            )
            .err()
            .as_deref(),
            Some(STALE_OWNER_FEED)
        );
    }
}
