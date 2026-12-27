//! Explicit native-owner Tailscale publication. No renderer or MCP request can
//! construct a provider grant. Foreground tunnel ownership ends with Core.
use crate::{
    EffectiveCapabilities, Settings,
    connections::{ConnectionStatus, ConnectionsState, set_gateway, set_tailscale},
    gateway::CoreMcpProxy,
    log::BoundedLog,
    tailscale_owner_records::TailscaleOwnerRecords,
};
use comgu_gemini_gateway::{
    GatewayConfig, HostedOwnerRecord, HostedOwnerRecords, PairingGrant, PinStyle, RouteSpec,
    tailscale_managed::{ManagedError, ManagedTailscale, RegrantTicket},
};
use comgu_profile::ProfileLease;
use comgu_tunnel::LoopbackTarget;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone)]
pub struct HostedTailscaleOwner(Arc<Owner>);
struct Owner {
    profile: PathBuf,
    lease: Weak<ProfileLease>,
    grant: PairingGrant,
    folders: Vec<(String, String, bool)>,
    roots: Vec<PathBuf>,
    target: LoopbackTarget,
    desktop: Option<comgu_mcp_server::server::AuthenticatedGeminiDesktopHandle>,
    desktop_grant: EffectiveCapabilities,
    alive: AtomicBool,
    managed: Mutex<Option<ManagedTailscale>>,
    states: Arc<Mutex<ConnectionsState>>,
    log: BoundedLog,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum SavedRouteState {
    None,
    Current,
    GrantChanged,
    Invalid,
}

#[derive(Default)]
pub struct HostedTailscaleStatus {
    pub available: bool,
    pub busy: bool,
    pub retained: bool,
    pub proof_ready: bool,
    pub paired: bool,
    pub resumable: bool,
}
/// Native-only result; the regrant ticket is deliberately neither serializable
/// nor constructible by a WebView. Only a confirmed follow-up can consume it.
pub enum HostedTailscaleConnect {
    Connected,
    RegrantRequired(HostedTailscaleRegrant),
}
pub struct HostedTailscaleRegrant(RegrantTicket);

pub struct HostedTailscaleConnection {
    pub mcp_url: String,
    pub paired: bool,
    pub resumable: bool,
}

const REFUSED: &str = "Tailscale owner route unavailable, changed, occupied, or not verified.";
const BUSY: &str = "Tailscale owner action in progress.";

impl HostedTailscaleOwner {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        profile: &Path,
        lease: &Arc<ProfileLease>,
        grant: PairingGrant,
        settings: &Settings,
        roots: &[(String, PathBuf)],
        caps: EffectiveCapabilities,
        target: LoopbackTarget,
        desktop: Option<comgu_mcp_server::server::AuthenticatedGeminiDesktopHandle>,
        states: Arc<Mutex<ConnectionsState>>,
        log: BoundedLog,
    ) -> Result<Self, &'static str> {
        let commands = settings.gemini_command_roots(caps);
        let desktop_grant = if desktop.is_some() {
            settings.gemini_desktop_grant(caps)
        } else {
            EffectiveCapabilities::default()
        };
        let mut folders: Vec<_> = settings
            .approved_roots
            .iter()
            .filter(|r| r.gemini != "off")
            .map(|r| {
                (
                    r.alias.clone(),
                    r.gemini.clone(),
                    commands.iter().any(|(alias, _)| alias == &r.alias),
                )
            })
            .collect();
        folders.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        if folders.is_empty() {
            return Err("no_gemini_folders");
        }
        if !grant.is_current() {
            return Err("grant_changed");
        }
        let owner = Self(Arc::new(Owner {
            profile: profile.to_owned(),
            lease: Arc::downgrade(lease),
            grant,
            folders,
            roots: roots.iter().map(|(_, path)| path.clone()).collect(),
            target,
            desktop,
            desktop_grant,
            alive: AtomicBool::new(true),
            managed: Mutex::new(None),
            states,
            log,
        }));
        if !owner.current() {
            return Err("unsafe_state");
        }
        Ok(owner)
    }

    fn saved_route_state(&self) -> SavedRouteState {
        let Some(lease) = self.0.lease.upgrade() else {
            return SavedRouteState::Invalid;
        };
        let records = match TailscaleOwnerRecords::open_existing(&self.0.profile, &lease) {
            Ok(Some(records)) => records,
            Ok(None) => return SavedRouteState::None,
            Err(_) => return SavedRouteState::Invalid,
        };
        let bytes = match records.read(HostedOwnerRecord::Route) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return SavedRouteState::None,
            Err(_) => return SavedRouteState::Invalid,
        };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return SavedRouteState::Invalid;
        };
        let Some(grant) = value.get("grant").and_then(|value| value.as_str()) else {
            return SavedRouteState::Invalid;
        };
        if grant == comgu_gemini_gateway::crypto::hex(&self.0.grant.digest()) {
            SavedRouteState::Current
        } else {
            SavedRouteState::GrantChanged
        }
    }

    pub(crate) fn startup_skip_reason(&self) -> &'static str {
        match self.saved_route_state() {
            SavedRouteState::None => "route_missing",
            SavedRouteState::Current => "consent_off",
            SavedRouteState::GrantChanged => "grant_changed",
            SavedRouteState::Invalid => "unsafe_state",
        }
    }

    fn current_gateway(&self) -> ConnectionStatus {
        self.0
            .states
            .lock()
            .map(|state| state.gateway)
            .unwrap_or_else(|_| ConnectionStatus::not_configured())
    }

    pub(crate) fn report_startup_state(&self) {
        match self.saved_route_state() {
            SavedRouteState::None => {}
            SavedRouteState::Current => self.set_status(
                ConnectionStatus::stopped("saved Tailscale route is not running — verify again"),
                self.current_gateway(),
            ),
            SavedRouteState::GrantChanged => self.set_status(
                ConnectionStatus::stopped("saved route invalidated by grant change — verify again"),
                ConnectionStatus::stopped(
                    "Gemini connector pairing was revoked because the Gemini grant changed — re-pair",
                ),
            ),
            SavedRouteState::Invalid => self.set_status(
                ConnectionStatus::refused("saved Tailscale route state could not be verified"),
                self.current_gateway(),
            ),
        }
    }

    fn set_status(&self, tailscale: ConnectionStatus, gateway: ConnectionStatus) {
        let tailscale_changed = set_tailscale(&self.0.states, tailscale);
        let gateway_changed = set_gateway(&self.0.states, gateway);
        if tailscale_changed {
            self.0.log.event("tailscale_owner_state", tailscale.reason);
        }
        if gateway_changed {
            self.0.log.event(
                "gateway_state",
                &format!("state={} reason={}", gateway.state.as_str(), gateway.reason),
            );
        }
    }

    fn current(&self) -> bool {
        let inner = &self.0;
        if !inner.alive.load(Ordering::Acquire)
            || inner.folders.is_empty()
            || !inner.grant.is_current()
        {
            return false;
        }
        let Some(lease) = inner.lease.upgrade() else {
            return false;
        };
        #[cfg(target_os = "linux")]
        {
            lease.owns_zrok_profile(&inner.profile)
                && inner.roots.iter().all(|path| {
                    std::fs::canonicalize(path).is_ok_and(|path| {
                        !path.starts_with(&inner.profile) && !inner.profile.starts_with(path)
                    })
                })
        }
        #[cfg(windows)]
        {
            lease.hosted_tailscale_records().is_ok_and(|store| {
                store.owns_profile(&inner.profile)
                    && inner
                        .roots
                        .iter()
                        .all(|path| store.workspace_disjoint(path))
            })
        }
    }

    pub fn validate(&self, issuer: &str, root: &str) -> Result<String, String> {
        if !self.current()
            || !self.0.folders.iter().any(|(alias, _, _)| alias == root)
            || (RouteSpec::Tailscale {
                issuer: issuer.to_owned(),
            })
            .info()
            .is_err()
        {
            return Err(REFUSED.into());
        }
        let folders = self
            .0
            .folders
            .iter()
            .map(|(alias, mode, command)| {
                format!(
                    "/{alias} ({mode}{})",
                    if *command { ", project commands" } else { "" }
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let rights = self.0.desktop_grant;
        let desktop: Vec<_> = [
            ("screen viewing", rights.screen),
            ("mouse/keyboard control", rights.control),
            ("clipboard read", rights.clipboard_read),
            ("clipboard write", rights.clipboard_write),
        ]
        .into_iter()
        .filter_map(|(label, granted)| granted.then_some(label))
        .collect();
        let desktop = if desktop.is_empty() {
            "none".to_owned()
        } else {
            desktop.join(", ")
        };
        Ok(format!("{folders}\nDesktop authority: {desktop}"))
    }

    pub fn status(&self) -> HostedTailscaleStatus {
        let available = self.current();
        let Ok(slot) = self.0.managed.try_lock() else {
            return HostedTailscaleStatus {
                available,
                busy: true,
                ..Default::default()
            };
        };
        let live = slot
            .as_ref()
            .and_then(|owner| owner.status().ok())
            .filter(|s| s.listening && available);
        HostedTailscaleStatus {
            available,
            proof_ready: live.is_some(),
            paired: live.as_ref().is_some_and(|s| s.paired),
            resumable: live.as_ref().is_some_and(|s| s.resumable),
            busy: false,
            retained: slot.is_some(),
        }
    }

    pub fn connect(
        &self,
        issuer: &str,
        root: &str,
        host_open: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Result<HostedTailscaleConnect, String> {
        self.connect_inner(issuer, root, host_open, None)
    }

    pub fn regrant(
        &self,
        issuer: &str,
        root: &str,
        host_open: impl Fn() -> bool + Send + Sync + 'static,
        approval: HostedTailscaleRegrant,
    ) -> Result<(), String> {
        match self.connect_inner(issuer, root, host_open, Some(approval.0))? {
            HostedTailscaleConnect::Connected => Ok(()),
            // A changed record cannot trigger another automatic confirmation.
            HostedTailscaleConnect::RegrantRequired(_) => Err(REFUSED.into()),
        }
    }

    fn connect_inner(
        &self,
        issuer: &str,
        root: &str,
        host_open: impl Fn() -> bool + Send + Sync + 'static,
        ticket: Option<RegrantTicket>,
    ) -> Result<HostedTailscaleConnect, String> {
        self.validate(issuer, root)?;
        let mut slot = self.0.managed.try_lock().map_err(|_| BUSY.to_owned())?;
        if slot.is_some() {
            return Err("Stop the current Tailscale session before opening another.".into());
        }
        if !self.current() || !host_open() {
            return Err(REFUSED.into());
        }
        let lease = self.0.lease.upgrade().ok_or(REFUSED)?;
        let records =
            Arc::new(TailscaleOwnerRecords::open(&self.0.profile, &lease).map_err(|_| REFUSED)?);
        drop(lease);
        let current_owner = Arc::downgrade(&self.0);
        let current_records = Arc::clone(&records);
        let current = Arc::new(move || {
            current_owner
                .upgrade()
                .is_some_and(|inner| HostedTailscaleOwner(inner).current())
                && current_records.current()
                && host_open()
        });
        let config = GatewayConfig::new(
            RouteSpec::Tailscale {
                issuer: issuer.to_owned(),
            },
            0,
            self.0.profile.clone(),
        )
        .with_pin_style(PinStyle::Grouped);
        let proxy = Arc::new(
            CoreMcpProxy::new(self.0.target.clone(), self.0.grant.clone())
                .with_authenticated_desktop(self.0.desktop.clone()),
        );
        let records: Arc<dyn HostedOwnerRecords> = records;
        let outcome = match ticket {
            None => ManagedTailscale::open(config, proxy, records, current.clone(), root),
            Some(ticket) => ManagedTailscale::open_regrant(
                config,
                proxy,
                records,
                current.clone(),
                root,
                ticket,
            ),
        };
        let tunnel = match outcome {
            Ok(tunnel) => tunnel,
            Err(ManagedError::RegrantRequired(ticket)) => {
                self.set_status(
                    ConnectionStatus::stopped(
                        "saved route invalidated by grant change — verify again",
                    ),
                    ConnectionStatus::stopped(
                        "Gemini connector pairing was revoked because the Gemini grant changed — re-pair",
                    ),
                );
                return Ok(HostedTailscaleConnect::RegrantRequired(
                    HostedTailscaleRegrant(ticket),
                ));
            }
            Err(error) => {
                self.set_status(
                    ConnectionStatus::refused(
                        "Tailscale owner route unavailable, changed, occupied, or not verified.",
                    ),
                    self.current_gateway(),
                );
                return Err(error.to_string());
            }
        };
        let grant_reset = tunnel.grant_reset();
        if grant_reset {
            self.0
                .log
                .event("gemini_pairing_revoked", "reason=grant_changed");
        }
        if !current() {
            tunnel.stop().map_err(|error| error.to_string())?;
            return Err(REFUSED.into());
        }
        *slot = Some(tunnel);
        self.set_status(
            ConnectionStatus::running("Tailscale route verified"),
            ConnectionStatus::running(if grant_reset {
                "Gemini connector pairing was revoked because the Gemini grant changed — re-pair"
            } else {
                "gemini hosted OAuth gateway listening"
            }),
        );
        Ok(HostedTailscaleConnect::Connected)
    }

    pub fn connection_details(&self) -> Result<HostedTailscaleConnection, String> {
        if !self.current() {
            return Err(REFUSED.into());
        }
        let slot = self.0.managed.try_lock().map_err(|_| BUSY.to_owned())?;
        let tunnel = slot.as_ref().ok_or(REFUSED)?;
        let status = tunnel.status().map_err(|error| error.to_string())?;
        if !status.listening {
            return Err(REFUSED.into());
        }
        Ok(HostedTailscaleConnection {
            mcp_url: (RouteSpec::Tailscale {
                issuer: tunnel.issuer().to_owned(),
            })
            .info()
            .map_err(|_| REFUSED)?
            .resource()
            .to_owned(),
            paired: status.paired,
            resumable: status.resumable,
        })
    }

    pub fn pending_pair_ticket(&self) -> Result<Option<crate::PendingPairTicket>, String> {
        if !self.current() {
            return Err(REFUSED.into());
        }
        let slot = self.0.managed.try_lock().map_err(|_| BUSY.to_owned())?;
        slot.as_ref()
            .ok_or(REFUSED)?
            .pending_pair_ticket()
            .map_err(|err| err.to_string())
    }

    pub fn pending_pair_view(&self, ticket: &crate::PendingPairTicket) -> crate::PendingPairView {
        use crate::PendingPairView as View;
        if !self.current() {
            return View::Inactive;
        }
        View::inspect(&self.0.managed, |slot| {
            View::remaining(
                slot.as_ref()
                    .and_then(|owner| owner.pending_pair_remaining_ms(ticket)),
            )
        })
    }

    pub fn arm_pairing(&self) -> Result<crate::HostedZrokPairing, String> {
        self.owner_pair(None).map(|(pair, _)| pair)
    }
    pub fn owner_pair(
        &self,
        replace: Option<&crate::PendingPairTicket>,
    ) -> Result<(crate::HostedZrokPairing, crate::PendingPairTicket), String> {
        if !self.current() {
            return Err(REFUSED.into());
        }
        let slot = self.0.managed.try_lock().map_err(|_| BUSY.to_owned())?;
        let tunnel = slot.as_ref().ok_or(REFUSED)?;
        let status = tunnel.status().map_err(|error| error.to_string())?;
        if !may_request_pairing(status.listening) {
            return Err(REFUSED.into());
        }
        let (arm, ticket) = tunnel
            .owner_pair(replace)
            .map_err(|error| error.to_string())?;
        let client = arm.client.ok_or(REFUSED)?;
        Ok((
            crate::HostedZrokPairing {
                mcp_url: (RouteSpec::Tailscale {
                    issuer: tunnel.issuer().to_owned(),
                })
                .info()
                .map_err(|_| REFUSED)?
                .resource()
                .to_owned(),
                client_id: client.client_id,
                client_secret: client.client_secret,
                pin: arm.pin,
            },
            ticket,
        ))
    }

    pub fn accounts(&self) -> Result<Vec<comgu_gemini_gateway::PairedAccount>, String> {
        if !self.current() {
            return Err(REFUSED.into());
        }
        let slot = self.0.managed.try_lock().map_err(|_| BUSY.to_owned())?;
        let tunnel = slot.as_ref().ok_or(REFUSED)?;
        tunnel.accounts().map_err(|error| error.to_string())
    }

    pub fn revoke_account(&self, account_id: &str) -> Result<bool, String> {
        if !self.current() {
            return Err(REFUSED.into());
        }
        let slot = self.0.managed.try_lock().map_err(|_| BUSY.to_owned())?;
        let tunnel = slot.as_ref().ok_or(REFUSED)?;
        tunnel
            .revoke_account(account_id)
            .map_err(|error| error.to_string())
    }

    pub fn revoke_client(&self, client_id: &str) -> Result<bool, String> {
        if !self.current() {
            return Err(REFUSED.into());
        }
        let slot = self.0.managed.try_lock().map_err(|_| BUSY.to_owned())?;
        let tunnel = slot.as_ref().ok_or(REFUSED)?;
        tunnel
            .revoke_client(client_id)
            .map_err(|error| error.to_string())
    }

    pub fn stop(&self) -> Result<(), String> {
        let mut slot = self.0.managed.try_lock().map_err(|_| BUSY.to_owned())?;
        if let Some(tunnel) = slot.take() {
            tunnel.stop().map_err(|error| error.to_string())?;
            self.set_status(
                ConnectionStatus::stopped("Tailscale route stopped"),
                ConnectionStatus::stopped("gemini hosted gateway closed"),
            );
        }
        Ok(())
    }

    pub(crate) fn shutdown(&self) {
        self.0.alive.store(false, Ordering::Release);
        // The worker sees revoked authority during the bounded proof operation;
        // join its owner slot here instead of abandoning a foreground child.
        if let Ok(mut slot) = self.0.managed.lock()
            && let Some(tunnel) = slot.take()
        {
            let _ = tunnel.stop();
        }
    }
}

fn may_request_pairing(listening: bool) -> bool {
    listening
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connections::ConnectionsState;
    use crate::log::BoundedLog;
    use comgu_profile::ProfileLease;
    use comgu_tunnel::LoopbackTarget;
    #[cfg(target_os = "linux")]
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::sync::Mutex;

    #[test]
    fn a_listening_tailscale_session_may_request_native_pairing() {
        // Existing paired accounts do not block adding another account; the
        // underlying store enforces the account cap and exact window state.
        assert!(may_request_pairing(true));
        assert!(!may_request_pairing(false));
    }

    #[cfg(target_os = "linux")]
    struct Scratch(PathBuf);
    #[cfg(target_os = "linux")]
    impl Scratch {
        fn new() -> Self {
            let mut nonce = [0_u8; 16];
            comgu_gemini_gateway::crypto::random_bytes(&mut nonce).unwrap();
            let path = std::env::temp_dir().join(format!(
                "comgu-tailscale-owner-test-{}",
                comgu_gemini_gateway::crypto::hex(&nonce)
            ));
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&path)
                .unwrap();
            Self(path)
        }
    }
    #[cfg(target_os = "linux")]
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(target_os = "linux")]
    fn settings(profile: &Path, workspace: &Path) -> Settings {
        let json = serde_json::json!({
            "version":1,
            "approved_roots":[{"alias":"docs","path":workspace,"chatgpt":false,"gemini":"read"}],
            "connections":{"gemini_gateway":false,"tailscale":false,"zrok2":false,"openai_tunnel":false},
            "read_only":false
        });
        let path = profile.join("settings.json");
        std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        Settings::load(profile).unwrap()
    }

    #[cfg(target_os = "linux")]
    fn owner(
        profile: &Path,
        lease: &Arc<ProfileLease>,
        settings: &Settings,
        states: Arc<Mutex<ConnectionsState>>,
    ) -> Result<HostedTailscaleOwner, &'static str> {
        let caps = crate::core_capabilities();
        HostedTailscaleOwner::new(
            profile,
            lease,
            settings.live_pairing_grant(profile, caps, &[]).unwrap(),
            settings,
            &[],
            caps,
            LoopbackTarget::parse("http://127.0.0.1:9/mcp/gemini/synthetic").unwrap(),
            None,
            states,
            BoundedLog::open(profile, 16 * 1024),
        )
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn startup_skip_reports_saved_route_and_grant_change_reasons() {
        let profile = Scratch::new();
        let workspace = Scratch::new();
        let settings = settings(&profile.0, &workspace.0);
        let lease = Arc::new(ProfileLease::try_acquire(&profile.0).unwrap());
        let states = Arc::new(Mutex::new(ConnectionsState::all_not_configured()));
        let fresh = owner(&profile.0, &lease, &settings, Arc::clone(&states)).unwrap();
        assert_eq!(fresh.startup_skip_reason(), "route_missing");
        fresh.report_startup_state();
        assert_eq!(
            states.lock().unwrap().tailscale,
            ConnectionStatus::not_configured()
        );

        let records = TailscaleOwnerRecords::open(&profile.0, &lease).unwrap();
        let current = serde_json::to_vec(&serde_json::json!({
            "schema": 1,
            "issuer": "https://node.fixture.ts.net/comgu",
            "root": "docs",
            "grant": comgu_gemini_gateway::crypto::hex(&fresh.0.grant.digest()),
        }))
        .unwrap();
        records.replace(HostedOwnerRecord::Route, &current).unwrap();
        assert_eq!(fresh.startup_skip_reason(), "consent_off");
        fresh.report_startup_state();
        {
            let state = states.lock().unwrap();
            assert_eq!(
                state.tailscale,
                ConnectionStatus::stopped("saved Tailscale route is not running — verify again")
            );
            assert_eq!(state.gateway, ConnectionStatus::not_configured());
        }

        let changed = serde_json::to_vec(&serde_json::json!({
            "schema": 1,
            "issuer": "https://node.fixture.ts.net/comgu",
            "root": "docs",
            "grant": "00".repeat(32),
        }))
        .unwrap();
        records.replace(HostedOwnerRecord::Route, &changed).unwrap();
        assert_eq!(fresh.startup_skip_reason(), "grant_changed");
        fresh.report_startup_state();
        {
            let state = states.lock().unwrap();
            assert_eq!(
                state.tailscale,
                ConnectionStatus::stopped("saved route invalidated by grant change — verify again")
            );
            assert_eq!(
                state.gateway,
                ConnectionStatus::stopped(
                    "Gemini connector pairing was revoked because the Gemini grant changed — re-pair"
                )
            );
        }
        drop(records);
        drop(fresh);
        drop(lease);
        let lease = Arc::new(ProfileLease::try_acquire(&profile.0).unwrap());
        let caps = crate::core_capabilities();
        let no_roots = Settings::default();
        assert!(matches!(
            HostedTailscaleOwner::new(
                &profile.0,
                &lease,
                no_roots.live_pairing_grant(&profile.0, caps, &[]).unwrap(),
                &no_roots,
                &[],
                caps,
                LoopbackTarget::parse("http://127.0.0.1:9/mcp/gemini/synthetic").unwrap(),
                None,
                Arc::clone(&states),
                BoundedLog::open(&profile.0, 16 * 1024),
            ),
            Err("no_gemini_folders")
        ));
        assert!(matches!(
            HostedTailscaleOwner::new(
                &profile.0,
                &lease,
                PairingGrant::new([0; 32], || false),
                &settings,
                &[],
                caps,
                LoopbackTarget::parse("http://127.0.0.1:9/mcp/gemini/synthetic").unwrap(),
                None,
                states,
                BoundedLog::open(&profile.0, 16 * 1024),
            ),
            Err("grant_changed")
        ));
    }
}
