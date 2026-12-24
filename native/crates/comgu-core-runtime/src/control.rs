//! Authenticated local-control dispatch for one running Core.
//!
//! Wire frames are unchanged from the status-only owner: `status` answers the
//! bounded health receipt or refusal, `shutdown` answers the health receipt
//! and stops the host loop, `activity.list` / `activity.detail` map the
//! read-only job store, and every other method is refused. The connection
//! state accessor is ready for a future `connections.state` method; until
//! that wire method lands, `RuntimeDispatch::connections` is the seam it can
//! read.

use crate::{ConnectionsHandle, ConnectionsState, HealthState, RuntimeHealth};
use comgu_local_control::host::{Dispatch, HostReply};
use comgu_local_control::status_client::StatusReply;
use comgu_local_control::{Method, Request};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone)]
pub struct RuntimeDispatch {
    profile: PathBuf,
    health: Arc<HealthState>,
    connections: ConnectionsHandle,
}

impl RuntimeDispatch {
    pub(crate) fn new(
        profile: PathBuf,
        health: Arc<HealthState>,
        connections: ConnectionsHandle,
    ) -> Self {
        Self {
            profile,
            health,
            connections,
        }
    }

    pub fn health(&self) -> RuntimeHealth {
        self.health.snapshot()
    }

    /// Live connection state (Tailscale, zrok2, OpenAI tunnel and the Gemini
    /// gateway) for the control dispatch to expose.
    pub fn connections(&self) -> ConnectionsState {
        self.connections.state()
    }
}

impl Dispatch for RuntimeDispatch {
    fn handle(&mut self, request: Request) -> HostReply {
        match request.method {
            Method::Status => HostReply::health(self.health.healthy()),
            Method::Shutdown => {
                HostReply::from_status(StatusReply::LeaseHeldStorageNotOpened).stop()
            }
            Method::ActivityList | Method::ActivityDetail => {
                HostReply::from_reply(comgu_activity::handle(&self.profile, &request))
            }
            _ => HostReply::from_status(StatusReply::Refused),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use comgu_local_control::Reply;
    use comgu_local_control::activity::ActivityError;
    use comgu_local_control::status_client::decode_status_reply;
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

    #[test]
    fn status_health_and_shutdown_keep_the_existing_wire_frames() {
        let profile = scratch("status");
        let mut dispatch = RuntimeDispatch::new(
            profile.clone(),
            healthy_state(),
            ConnectionsHandle::default(),
        );
        let status = dispatch.handle(Request::new(Method::Status));
        assert_eq!(status.body(), HEALTH);
        assert!(!status.stops());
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
        let mut dispatch =
            RuntimeDispatch::new(profile.clone(), unhealthy, ConnectionsHandle::default());
        let status = dispatch.handle(Request::new(Method::Status));
        assert_eq!(status.body(), REFUSAL);
        assert!(!status.stops());
        let _ = fs::remove_dir_all(profile);
    }

    #[test]
    fn activity_and_unserved_methods_map_to_the_existing_replies() {
        let profile = scratch("activity");
        let mut dispatch = RuntimeDispatch::new(
            profile.clone(),
            healthy_state(),
            ConnectionsHandle::default(),
        );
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
