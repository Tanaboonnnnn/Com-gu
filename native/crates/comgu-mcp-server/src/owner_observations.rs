//! Bounded process-lifetime diagnostics. No parameters, results, identities, credentials or
//! caller-supplied identifiers are retained. The only reader is the hosted native owner.
use comgu_core_mcp_admission::Surface;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const LIMIT: usize = 160;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct OwnerEvent {
    pub id: String,
    pub kind: &'static str,
    pub source: &'static str,
    pub operation: &'static str,
    pub phase: &'static str,
    pub timestamp_ms: u64,
    pub duration_ms: Option<u64>,
    pub status: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct OwnerSnapshot {
    pub events: Vec<OwnerEvent>,
    pub revision: String,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct OwnerFacts {
    pub uptime_ms: u64,
    pub last_chatgpt_call_ms: Option<u64>,
    pub last_verified_link_ms: Option<u64>,
    pub calls: u64,
    pub errors: u64,
}

#[derive(Default)]
struct Data {
    rows: VecDeque<OwnerEvent>,
    serial: u64,
    truncated: bool,
    facts: OwnerFacts,
}

#[derive(Clone)]
pub struct OwnerObservations {
    // The renderer lives through Core restarts. Never copy a replacement runtime's event N
    // using the former runtime's displayed revision N.
    generation: Option<u64>,
    bound_port: Arc<AtomicU16>,
    started: Instant,
    data: Arc<Mutex<Data>>,
}

impl Default for OwnerObservations {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let generation = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
            .ok();
        Self {
            generation,
            bound_port: Arc::default(),
            started: Instant::now(),
            data: Arc::default(),
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl Data {
    fn push(&mut self, mut row: OwnerEvent) {
        let Some(next) = self.serial.checked_add(1) else {
            return;
        };
        self.serial = next;
        if self.rows.len() >= LIMIT {
            self.rows.pop_front();
            self.truncated = true;
        }
        row.id = format!("event-{next}");
        self.rows.push_back(row);
    }
}

impl OwnerObservations {
    pub(crate) fn set_bound_port(&self, port: u16) {
        self.bound_port.store(port, Ordering::Release);
    }

    /// Explicit local-owner check: no credential, request, tool execution or remote
    /// endpoint; a TCP connection alone must not fabricate "caller seen" evidence.
    pub fn check_local_listener(&self) -> bool {
        use std::net::{Ipv4Addr, SocketAddr, TcpStream};
        let port = self.bound_port.load(Ordering::Acquire);
        port != 0
            && TcpStream::connect_timeout(
                &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
                std::time::Duration::from_secs(1),
            )
            .is_ok()
    }

    /// Immutable real provider evidence, not a state transition timestamp or launch time.
    pub fn observe_core_handshake(&self, handshake_ms: u64) {
        if let Ok(mut d) = self.data.lock() {
            d.facts.last_verified_link_ms =
                Some(d.facts.last_verified_link_ms.unwrap_or(0).max(handshake_ms));
        }
    }

    /// Only closed, known lifecycle event names. Arbitrary log details are never a wire input.
    pub fn observe_runtime(&self, event: &str, failed: bool) {
        let operation = match event {
            "core_started" => "core_started",
            "core_stopped" => "core_stopped",
            "shutdown_step" => "shutdown_step",
            "gateway_started" => "gateway_started",
            "gateway_refused" => "gateway_refused",
            "gateway_state" => "gateway_state",
            "cloudflared_state" => "cloudflared_state",
            "connection_stopped" => "connection_stopped",
            "connection_cleanup_unconfirmed" => "connection_cleanup_unconfirmed",
            "openai_state" => "openai_state",
            "openai_desktop_state" => "openai_desktop_state",
            "tailscale_observed" => "tailscale_observed",
            "zrok_state" => "zrok_state",
            "zrok_owner_state" => "zrok_owner_state",
            "zrok_startup_proof_unavailable" => "zrok_startup_proof_unavailable",
            "zrok_owner_observation_unavailable" => "zrok_owner_observation_unavailable",
            "zrok_startup_skipped" => "zrok_startup_skipped",
            "zrok_startup_rebind" => "zrok_startup_rebind",
            "tailscale_owner_state" => "tailscale_owner_state",
            "tailscale_startup_skipped" => "tailscale_startup_skipped",
            "gemini_pairing_revoked" => "gemini_pairing_revoked",
            _ => return,
        };
        if let Ok(mut d) = self.data.lock() {
            d.push(OwnerEvent {
                id: String::new(),
                kind: "general",
                source: "runtime",
                operation,
                phase: "observed",
                timestamp_ms: now_ms(),
                duration_ms: None,
                status: if failed { "error" } else { "info" },
            });
        }
    }

    /// Start only after the live authority and registered descriptor have admitted the
    /// actual native backend call (not on discovery, a self-test, or a denied attempt).
    pub(crate) fn begin(&self, surface: Surface) -> Instant {
        let started = Instant::now();
        if let Ok(mut d) = self.data.lock() {
            d.facts.calls = d.facts.calls.saturating_add(1);
            if matches!(surface, Surface::Core | Surface::Desktop) {
                d.facts.last_chatgpt_call_ms = Some(now_ms());
            }
        }
        started
    }

    pub(crate) fn durable(operation: &str, outcome: &crate::ToolOutcome) -> bool {
        matches!(operation, "exec_command" | "write_stdin")
            && outcome
                .structured_content
                .as_ref()
                .and_then(|v| v.get("job_id"))
                .and_then(|v| v.as_str())
                .and_then(|id| id.strip_prefix("job-"))
                .is_some_and(|s| {
                    !s.starts_with('0')
                        && s.parse::<u64>().is_ok()
                        && s.bytes().all(|c| c.is_ascii_digit())
                })
    }

    /// Only a resolved descriptor constant, never a submitted tool name. Job receipts go
    /// to scoped durable Activity, even if their output and job ID were withheld upon revoke.
    pub(crate) fn completed(
        &self,
        surface: Surface,
        operation: &'static str,
        started: Instant,
        result: &crate::ToolOutcome,
        durable: bool,
    ) {
        let now = now_ms();
        if let Ok(mut d) = self.data.lock() {
            if result.is_error {
                d.facts.errors = d.facts.errors.saturating_add(1);
            }
            if durable {
                return;
            }
            d.push(OwnerEvent {
                id: String::new(),
                kind: "device",
                source: match surface {
                    Surface::Core => "core",
                    Surface::Desktop => "desktop",
                    Surface::Gemini => "gemini",
                },
                operation,
                phase: "complete",
                timestamp_ms: now,
                duration_ms: Some(started.elapsed().as_millis() as u64),
                status: if result.is_error { "error" } else { "ok" },
            });
        }
    }

    pub fn facts(&self) -> Option<OwnerFacts> {
        let mut facts = self.data.lock().ok()?.facts;
        facts.uptime_ms = self.started.elapsed().as_millis() as u64;
        Some(facts)
    }

    pub fn snapshot(&self) -> Option<OwnerSnapshot> {
        let data = self.data.lock().ok()?;
        Some(OwnerSnapshot {
            events: data.rows.iter().rev().cloned().collect(),
            revision: format!("{}:{}", self.generation?, data.serial),
            truncated: data.truncated,
        })
    }

    pub fn revision(&self) -> Option<String> {
        Some(format!(
            "{}:{}",
            self.generation?,
            self.data.lock().ok()?.serial
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn snapshot_and_local_probes_do_not_invent_tunnel_proof_or_remote_requests() {
        let feed = OwnerObservations::default();
        assert!(!feed.check_local_listener());
        let facts = feed.facts().unwrap();
        assert!(facts.last_chatgpt_call_ms.is_none());
        assert!(facts.last_verified_link_ms.is_none());
        feed.observe_core_handshake(12_345);
        feed.observe_core_handshake(12_300);
        feed.observe_core_handshake(12_345);
        let facts = feed.facts().unwrap();
        assert_eq!(facts.last_verified_link_ms, Some(12_345));
        assert_eq!((facts.calls, facts.errors), (0, 0));
        assert!(feed.snapshot().unwrap().events.is_empty());
        let started = feed.begin(Surface::Core);
        let at_dispatch = feed.facts().unwrap().last_chatgpt_call_ms.unwrap();
        feed.completed(
            Surface::Core,
            "read",
            started,
            &crate::ToolOutcome::text("private"),
            false,
        );
        assert_eq!(
            feed.facts().unwrap().last_chatgpt_call_ms,
            Some(at_dispatch)
        );
    }

    #[test]
    fn events_are_bounded_and_do_not_accept_payloads_or_duplicate_jobs() {
        let feed = OwnerObservations::default();
        let before = feed.revision();
        assert_ne!(before, OwnerObservations::default().revision());
        feed.observe_runtime("DO_NOT_EXPOSE_LOG", true);
        let mut o = crate::ToolOutcome::error("DO_NOT_EXPOSE_RESULT");
        o.structured_content = Some(json!({"job_id":"job-17", "secret":"DO_NOT_EXPOSE_DATA"}));
        let start = feed.begin(Surface::Core);
        assert!(OwnerObservations::durable("exec_command", &o));
        feed.completed(Surface::Core, "exec_command", start, &o, true);
        assert_eq!(feed.revision(), before);
        assert!(feed.facts().unwrap().last_chatgpt_call_ms.is_some());
        for _ in 0..=LIMIT {
            let started = feed.begin(Surface::Gemini);
            feed.completed(Surface::Gemini, "read", started, &o, false);
        }
        let snap = feed.snapshot().unwrap();
        assert_eq!(snap.events.len(), LIMIT);
        assert!(snap.truncated);
        assert_eq!(snap.events.last().unwrap().id, "event-2");
        assert!(
            !serde_json::to_string(&snap)
                .unwrap()
                .contains("DO_NOT_EXPOSE")
        );
        assert!(feed.facts().unwrap().last_verified_link_ms.is_none());
    }
}
