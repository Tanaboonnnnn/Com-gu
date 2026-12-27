//! Explicit native-owner Tailscale publication. No renderer or MCP request can
//! construct a provider grant. Foreground tunnel ownership ends with Core.
use crate::{
    EffectiveCapabilities, Settings, gateway::CoreMcpProxy,
    tailscale_owner_records::TailscaleOwnerRecords,
};
use comgu_gemini_gateway::{
    GatewayConfig, HostedOwnerRecords, PairingGrant, PinStyle, RouteSpec,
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
    ) -> Option<Self> {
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
        }));
        owner.current().then_some(owner)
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
                return Ok(HostedTailscaleConnect::RegrantRequired(
                    HostedTailscaleRegrant(ticket),
                ));
            }
            Err(error) => return Err(error.to_string()),
        };
        if !current() {
            tunnel.stop().map_err(|error| error.to_string())?;
            return Err(REFUSED.into());
        }
        *slot = Some(tunnel);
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

    #[test]
    fn a_listening_tailscale_session_may_request_native_pairing() {
        // Existing paired accounts do not block adding another account; the
        // underlying store enforces the account cap and exact window state.
        assert!(may_request_pairing(true));
        assert!(!may_request_pairing(false));
    }
}
