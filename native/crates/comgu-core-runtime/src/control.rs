//! Authenticated local-control dispatch for one running Core.
//!
//! Wire frames are unchanged from the status-only owner: `status` answers the
//! bounded health receipt (with the additive Core version) or refusal,
//! `shutdown` answers the health receipt and stops the host loop,
//! `tools.state` projects the real MCP surface exposure, `connections.state`
//! reports per-channel state without secrets or addresses, `settings.summary`
//! reports the bounded read-only runtime summary, `activity.list` /
//! `activity.detail` map the read-only job store, and every other method is
//! refused.

use crate::{
    ConnectionEnablement, ConnectionState, ConnectionStatus, ConnectionsHandle, ConnectionsState,
    HealthState, RuntimeHealth, SERVER_VERSION,
};
use comgu_local_control::host::{Dispatch, HostReply};
use comgu_local_control::state::{
    ApprovedRootSummary, CHANNELS, CapabilityGrants, ChannelState, ConnectionFlags,
    ConnectionsStateData, OPENAI_DESKTOP_CHANNEL, SettingsSummaryData, StateError, SurfaceState,
    ToolState, ToolsStateData,
};
use comgu_local_control::status_client::StatusReply;
use comgu_local_control::{Method, Reply, Request};
use comgu_mcp_server::{EffectiveCapabilities, SurfaceProjectionHandle};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(crate) struct RuntimeSettings {
    pub(crate) roots: Vec<(String, PathBuf)>,
    pub(crate) desktop_backend: bool,
    pub(crate) max_concurrent_jobs: usize,
    pub(crate) exec_max_sessions: usize,
    pub(crate) exec_output_limit: usize,
    pub(crate) log_limit_bytes: usize,
    pub(crate) read_only: bool,
    pub(crate) connections: ConnectionEnablement,
}

#[derive(Clone)]
pub struct RuntimeDispatch {
    activity_outputs: Option<comgu_jobs::activity::OutputRegistry>,
    profile: PathBuf,
    health: Arc<HealthState>,
    connections: ConnectionsHandle,
    capabilities: EffectiveCapabilities,
    projections: Option<SurfaceProjectionHandle>,
    settings: Arc<RuntimeSettings>,
}

impl RuntimeDispatch {
    pub(crate) fn new(
        profile: PathBuf,
        health: Arc<HealthState>,
        connections: ConnectionsHandle,
        capabilities: EffectiveCapabilities,
        projections: Option<SurfaceProjectionHandle>,
        settings: Arc<RuntimeSettings>,
    ) -> Self {
        Self {
            activity_outputs: None,
            profile,
            health,
            connections,
            capabilities,
            projections,
            settings,
        }
    }

    pub(crate) fn with_activity_outputs(
        mut self,
        outputs: Option<comgu_jobs::activity::OutputRegistry>,
    ) -> Self {
        self.activity_outputs = outputs;
        self
    }

    pub fn health(&self) -> RuntimeHealth {
        self.health.snapshot()
    }

    /// Live connection state (Tailscale, zrok2, OpenAI tunnel and the Gemini
    /// gateway) for the control dispatch to expose.
    pub fn connections(&self) -> ConnectionsState {
        self.connections.state()
    }

    fn tools_state(&self) -> Reply {
        let health = self.health.snapshot();
        let Some(projections) = self.projections.as_ref().filter(|_| health.mcp_running) else {
            return Reply::StateError(StateError::Unavailable);
        };
        let surfaces = projections
            .project(self.capabilities)
            .into_iter()
            .map(|surface| SurfaceState {
                surface: surface.surface.to_owned(),
                server_name: surface.server_name.to_owned(),
                tools: surface
                    .tools
                    .into_iter()
                    .map(|tool| ToolState {
                        name: tool.name.to_owned(),
                        live: tool.live,
                    })
                    .collect(),
                capabilities: capability_grants(surface.capabilities),
            })
            .collect();
        Reply::ToolsState(ToolsStateData { surfaces })
    }

    fn connections_state(&self) -> Reply {
        let health = self.health.snapshot();
        let connections = self.connections.state();
        let (surface_state, surface_detail) = if health.mcp_running {
            (
                "listening",
                "Loopback MCP listener is serving this surface.",
            )
        } else {
            ("stopped", "The loopback MCP listener is not running.")
        };
        // Preserve the original seven-channel payload when the second
        // tunnel is unset. An explicitly configured Desktop worker has its
        // own status and never overwrites the local Desktop listener card.
        let channels = CHANNELS
            .into_iter()
            .chain(
                (connections.openai_desktop.state != ConnectionState::NotConfigured)
                    .then_some(OPENAI_DESKTOP_CHANNEL),
            )
            .map(|channel| {
                let (state, detail) = match channel {
                    "chatgpt_core" | "chatgpt_desktop" => (surface_state, surface_detail),
                    "dotmai" => (
                        "not_configured",
                        "No distinct Dotmai transport is shipped in v5.",
                    ),
                    "gemini_gateway" => channel_state(connections.gateway, "listening"),
                    "oai_tunnel" => channel_state(connections.openai, "running"),
                    OPENAI_DESKTOP_CHANNEL => channel_state(connections.openai_desktop, "running"),
                    "tailscale" => channel_state(connections.tailscale, "running"),
                    "zrok2" => channel_state(connections.zrok, "running"),
                    _ => (
                        "not_configured",
                        "No channel state is configured for this Core.",
                    ),
                };
                let surface = match channel {
                    "chatgpt_core" => Some("core"),
                    "chatgpt_desktop" => Some("desktop"),
                    "gemini_gateway" => Some("gemini"),
                    _ => None,
                };
                let request_seen = health.mcp_running
                    && self
                        .projections
                        .as_ref()
                        .zip(surface)
                        .is_some_and(|(handle, id)| handle.request_seen(id));
                ChannelState {
                    request_seen,
                    channel: channel.to_owned(),
                    state: state.to_owned(),
                    detail: detail.to_owned(),
                }
            })
            .collect();
        Reply::ConnectionsState(ConnectionsStateData { channels })
    }

    fn settings_summary(&self) -> Reply {
        let health = self.health.snapshot();
        Reply::SettingsSummary(SettingsSummaryData {
            profile: self.profile.to_string_lossy().into_owned(),
            admission: "admitted".to_owned(),
            lease: if health.lease_held {
                "held"
            } else {
                "released"
            }
            .to_owned(),
            approved_roots: self
                .settings
                .roots
                .iter()
                .map(|(alias, path)| ApprovedRootSummary {
                    alias: alias.clone(),
                    path: path.to_string_lossy().into_owned(),
                })
                .collect(),
            desktop_backend: self.settings.desktop_backend,
            max_concurrent_jobs: self.settings.max_concurrent_jobs,
            exec_max_sessions: self.settings.exec_max_sessions,
            exec_output_limit: self.settings.exec_output_limit,
            log_limit_bytes: self.settings.log_limit_bytes,
            read_only: self.settings.read_only,
            connections: ConnectionFlags {
                gemini_gateway: self.settings.connections.gemini_gateway,
                tailscale: self.settings.connections.tailscale,
                zrok2: self.settings.connections.zrok2,
                openai_tunnel: self.settings.connections.openai_tunnel,
            },
        })
    }
}

fn channel_state(status: ConnectionStatus, running: &'static str) -> (&'static str, &'static str) {
    match status.state {
        ConnectionState::Running => (running, status.reason),
        ConnectionState::Stopped => ("stopped", status.reason),
        ConnectionState::Refused => ("refused", status.reason),
        ConnectionState::NotConfigured => ("not_configured", status.reason),
    }
}

impl Dispatch for RuntimeDispatch {
    fn handle(&mut self, request: Request) -> HostReply {
        match request.method {
            Method::Status => {
                if self.health.healthy() {
                    HostReply::status_with_version(SERVER_VERSION)
                } else {
                    HostReply::health(false)
                }
            }
            Method::Shutdown => {
                HostReply::from_status(StatusReply::LeaseHeldStorageNotOpened).stop()
            }
            Method::ToolsState => HostReply::from_reply(self.tools_state()),
            Method::ConnectionsState => HostReply::from_reply(self.connections_state()),
            Method::SettingsSummary => HostReply::from_reply(self.settings_summary()),
            Method::ActivityList | Method::ActivityDetail => {
                HostReply::from_reply(comgu_activity::handle_with_outputs(
                    &self.profile,
                    &request,
                    self.activity_outputs.as_ref(),
                ))
            }
            _ => HostReply::from_status(StatusReply::Refused),
        }
    }
}

fn capability_grants(capabilities: EffectiveCapabilities) -> CapabilityGrants {
    CapabilityGrants {
        browse: capabilities.browse,
        search: capabilities.search,
        read: capabilities.read,
        metadata: capabilities.metadata,
        create: capabilities.create,
        edit: capabilities.edit,
        move_file: capabilities.move_file,
        delete_file: capabilities.delete_file,
        command: capabilities.command,
        screen: capabilities.screen,
        control: capabilities.control,
        clipboard_read: capabilities.clipboard_read,
        clipboard_write: capabilities.clipboard_write,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use comgu_local_control::Reply;
    use comgu_local_control::activity::ActivityError;
    use comgu_local_control::state::{
        decode_connections_state_reply, decode_settings_summary_reply, decode_tools_state_reply,
    };
    use comgu_local_control::status_client::{decode_status_reply, decode_status_report};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    const HEALTH: &[u8] =
        b"{\"ok\":true,\"data\":{\"lease\":\"held\",\"storage\":\"not_opened\"}}\n";
    const REFUSAL: &[u8] = b"{\"ok\":false,\"error\":\"Control request denied\"}\n";

    fn scratch(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "comgu-core-runtime-control-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder.create(&path).unwrap();
        path
    }

    fn healthy_state() -> Arc<HealthState> {
        let state = Arc::new(HealthState::new());
        state.lease_held.store(true, Ordering::Release);
        state.jobs_open.store(true, Ordering::Release);
        state.exec_ready.store(true, Ordering::Release);
        state.mcp_running.store(true, Ordering::Release);
        state
    }

    fn settings() -> Arc<RuntimeSettings> {
        Arc::new(RuntimeSettings {
            roots: vec![("project".to_owned(), PathBuf::from("/synthetic/project"))],
            desktop_backend: false,
            max_concurrent_jobs: 2,
            exec_max_sessions: 64,
            exec_output_limit: 1024 * 1024,
            log_limit_bytes: 64 * 1024,
            read_only: true,
            connections: ConnectionEnablement {
                gemini_gateway: true,
                tailscale: false,
                zrok2: true,
                openai_tunnel: false,
            },
        })
    }

    fn make_dispatch(profile: PathBuf, health: Arc<HealthState>) -> RuntimeDispatch {
        RuntimeDispatch::new(
            profile,
            health,
            ConnectionsHandle::default(),
            crate::core_capabilities(),
            None,
            settings(),
        )
    }

    fn make_dispatch_with_connections(
        profile: PathBuf,
        health: Arc<HealthState>,
        connections: ConnectionsHandle,
    ) -> RuntimeDispatch {
        RuntimeDispatch::new(
            profile,
            health,
            connections,
            crate::core_capabilities(),
            None,
            settings(),
        )
    }

    #[test]
    fn status_health_and_shutdown_keep_the_existing_wire_frames() {
        let profile = scratch("status");
        let mut dispatch = make_dispatch(profile.clone(), healthy_state());
        let status = dispatch.handle(Request::new(Method::Status));
        assert!(!status.stops());
        assert_eq!(
            decode_status_reply(status.body()),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        let report = decode_status_report(status.body()).unwrap();
        assert_eq!(report.reply, StatusReply::LeaseHeldStorageNotOpened);
        assert_eq!(report.version.as_deref(), Some(SERVER_VERSION));
        let shutdown = dispatch.handle(Request::new(Method::Shutdown));
        assert_eq!(shutdown.body(), HEALTH);
        assert!(shutdown.stops());
        assert_eq!(
            decode_status_reply(shutdown.body()),
            Ok(StatusReply::LeaseHeldStorageNotOpened)
        );
        assert_eq!(
            dispatch.connections(),
            ConnectionsState::all_not_configured()
        );

        let unhealthy = Arc::new(HealthState::new());
        let mut dispatch = make_dispatch(profile.clone(), unhealthy);
        let status = dispatch.handle(Request::new(Method::Status));
        assert_eq!(status.body(), REFUSAL);
        assert!(!status.stops());
        let _ = fs::remove_dir_all(profile);
    }

    #[test]
    fn state_methods_report_bounded_secret_free_runtime_state() {
        let profile = scratch("state");
        let mut dispatch = make_dispatch(profile.clone(), healthy_state());
        let tools = dispatch.handle(Request::new(Method::ToolsState));
        assert!(!tools.stops());
        assert_eq!(
            decode_tools_state_reply(tools.body()),
            Err(comgu_local_control::state::StateDecodeError::Refused(
                StateError::Unavailable
            ))
        );

        let connections = dispatch.handle(Request::new(Method::ConnectionsState));
        let decoded = decode_connections_state_reply(connections.body()).unwrap();
        assert_eq!(decoded.channels.len(), CHANNELS.len());
        assert_eq!(decoded.channels[0].channel, "chatgpt_core");
        assert_eq!(decoded.channels[0].state, "listening");
        assert_eq!(decoded.channels[1].channel, "chatgpt_desktop");
        assert_eq!(decoded.channels[1].state, "listening");
        assert_eq!(decoded.channels[2].state, "not_configured");
        let text = String::from_utf8(connections.body().to_vec()).unwrap();
        for forbidden in [
            "127.0.0.1",
            "http://",
            "https://",
            "token",
            "secret",
            "pipe",
        ] {
            assert!(!text.contains(forbidden), "connections leaked {forbidden}");
        }

        let summary = dispatch.handle(Request::new(Method::SettingsSummary));
        let decoded = decode_settings_summary_reply(summary.body()).unwrap();
        assert_eq!(decoded.profile, profile.to_string_lossy());
        assert_eq!(decoded.admission, "admitted");
        assert_eq!(decoded.lease, "held");
        assert_eq!(decoded.approved_roots.len(), 1);
        assert_eq!(decoded.approved_roots[0].alias, "project");
        assert!(!decoded.desktop_backend);
        assert_eq!(decoded.max_concurrent_jobs, 2);
        assert_eq!(decoded.exec_max_sessions, 64);
        assert_eq!(decoded.exec_output_limit, 1024 * 1024);
        assert_eq!(decoded.log_limit_bytes, 64 * 1024);
        assert!(decoded.read_only);
        assert!(decoded.connections.gemini_gateway);
        assert!(!decoded.connections.tailscale);
        assert!(decoded.connections.zrok2);
        assert!(!decoded.connections.openai_tunnel);

        let unhealthy = Arc::new(HealthState::new());
        let mut stopped = make_dispatch(profile.clone(), unhealthy);
        let connections = stopped.handle(Request::new(Method::ConnectionsState));
        let decoded = decode_connections_state_reply(connections.body()).unwrap();
        assert_eq!(decoded.channels[0].state, "stopped");
        let summary = stopped.handle(Request::new(Method::SettingsSummary));
        let decoded = decode_settings_summary_reply(summary.body()).unwrap();
        assert_eq!(decoded.lease, "released");
        let _ = fs::remove_dir_all(profile);
    }

    #[test]
    fn connections_state_maps_live_connection_components() {
        let profile = scratch("connections-live");
        let state = Arc::new(std::sync::Mutex::new(ConnectionsState {
            tailscale: ConnectionStatus::running("tailscale serve mapping matches"),
            zrok: ConnectionStatus::refused("zrok proof refused"),
            openai: ConnectionStatus::stopped("openai tunnel stopped"),
            openai_desktop: ConnectionStatus::refused("openai desktop tunnel id invalid"),
            gateway: ConnectionStatus::running("gemini gateway listening"),
        }));
        let mut dispatch = make_dispatch_with_connections(
            profile.clone(),
            healthy_state(),
            ConnectionsHandle::from_state(state),
        );
        let reply = dispatch.handle(Request::new(Method::ConnectionsState));
        let decoded = decode_connections_state_reply(reply.body()).unwrap();
        let channel = |name: &str| {
            decoded
                .channels
                .iter()
                .find(|channel| channel.channel == name)
                .unwrap()
        };
        assert_eq!(channel("gemini_gateway").state, "listening");
        assert_eq!(channel("gemini_gateway").detail, "gemini gateway listening");
        assert_eq!(channel("oai_tunnel").state, "stopped");
        assert_eq!(channel("oai_tunnel").detail, "openai tunnel stopped");
        assert_eq!(
            decoded.channels.last().unwrap().channel,
            OPENAI_DESKTOP_CHANNEL
        );
        assert_eq!(channel(OPENAI_DESKTOP_CHANNEL).state, "refused");
        assert_eq!(
            channel(OPENAI_DESKTOP_CHANNEL).detail,
            "openai desktop tunnel id invalid"
        );
        assert_eq!(channel("chatgpt_desktop").state, "listening");

        assert_eq!(channel("tailscale").state, "running");
        assert_eq!(
            channel("tailscale").detail,
            "tailscale serve mapping matches"
        );
        assert_eq!(channel("zrok2").state, "refused");
        assert_eq!(channel("zrok2").detail, "zrok proof refused");
        let _ = fs::remove_dir_all(profile);
    }

    #[test]
    fn activity_and_unserved_methods_map_to_the_existing_replies() {
        let profile = scratch("activity");
        let mut dispatch = make_dispatch(profile.clone(), healthy_state());
        let list = dispatch.handle(Request::new(Method::ActivityList));
        assert_eq!(
            list.body(),
            b"{\"ok\":true,\"data\":{\"running\":[],\"history\":[],\"limit\":100,\"truncated\":false}}\n"
        );
        assert!(!list.stops());
        let detail = dispatch.handle(Request::activity_detail("job-1"));
        assert_eq!(
            detail.body(),
            b"{\"ok\":false,\"error\":\"job not found\"}\n"
        );
        assert_eq!(
            comgu_local_control::activity::decode_detail_reply(detail.body()),
            Err(comgu_local_control::activity::ActivityDecodeError::Refused(
                ActivityError::NotFound
            ))
        );
        for method in [Method::Connect, Method::Disconnect, Method::Reload] {
            let reply = dispatch.handle(Request::new(method));
            assert_eq!(reply.body(), REFUSAL, "{method:?}");
            assert!(!reply.stops());
        }
        assert_eq!(
            Reply::ActivityError(ActivityError::NotFound).wire_bytes(),
            b"{\"ok\":false,\"error\":\"job not found\"}\n"
        );
        let _ = fs::remove_dir_all(profile);
    }
}
