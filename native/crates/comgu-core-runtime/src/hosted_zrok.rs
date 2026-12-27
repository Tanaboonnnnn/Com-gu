//! In-process owner authority for an already configured zrok Reserved Name.
//! This never reaches the local-control token wire or raw MCP dispatch.

use comgu_tunnel::HostedZrokProofError;
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostedZrokOwnerError {
    Unavailable,
    Busy,
    InvalidIssuerOrRoot,
    ScopeChanged,
    ExistingRoute,
    UnsafeState,
    Listener,
    StopBeforePolicyChange,
    Proof(HostedZrokProofError),
    Persistence,
    PairingUnavailable,
    AccountLimit,
    Closed,
}
impl fmt::Display for HostedZrokOwnerError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        if matches!(self, Self::AccountLimit) {
            return write!(
                out,
                "All {} Gemini account slots are in use. Revoke an account before adding another.",
                comgu_gemini_gateway::MAX_ACCOUNTS
            );
        }
        let message = match self {
            Self::Unavailable => "Verified hosted zrok owner storage is unavailable.",
            Self::Busy => "Hosted zrok owner is busy.",
            Self::InvalidIssuerOrRoot => {
                "Choose an exact reserved HTTPS issuer and a Gemini-enabled primary folder."
            }
            Self::ScopeChanged => "Hosted zrok workspace or owner approval changed.",
            Self::ExistingRoute => {
                "A different hosted zrok route is already retained; replacement is not supported."
            }
            Self::UnsafeState => "Hosted zrok private state could not be verified.",
            Self::Listener => {
                "Could not start the local zrok listener at 127.0.0.1:43829. Check whether another ComGu instance owns that port."
            }
            Self::StopBeforePolicyChange => {
                "Stop this connection before changing its restart preference."
            }
            Self::Proof(HostedZrokProofError::Interstitial) => {
                "The zrok provider showed an interstitial; route remains closed."
            }
            Self::Proof(HostedZrokProofError::Access) => {
                "The zrok proof was refused or redirected; route remains closed."
            }
            Self::Proof(HostedZrokProofError::Tls) => {
                "The zrok certificate or TLS handshake was refused."
            }
            Self::Proof(HostedZrokProofError::WrongTarget) => {
                "The Reserved Name did not return this Core’s challenge. Check that your share forwards to http://127.0.0.1:43829."
            }
            Self::Proof(HostedZrokProofError::Unreachable) => {
                "Could not reach the Reserved Name. Check network access and whether your zrok share is running."
            }
            Self::Proof(HostedZrokProofError::Invalid) => {
                "The public proof target was refused. Check the HTTPS Reserved Name."
            }
            Self::Proof(HostedZrokProofError::Cancelled) => {
                "Verification was cancelled or its approval changed; the route remains closed."
            }
            Self::Persistence => {
                "Hosted zrok intent persistence could not be confirmed; route remains closed."
            }
            Self::PairingUnavailable => "A new local OAuth pairing window is unavailable.",
            Self::AccountLimit => "All Gemini account slots are in use.",
            Self::Closed => "The owner Core is stopped.",
        };
        out.write_str(message)
    }
}
impl std::error::Error for HostedZrokOwnerError {}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HostedZrokStatus {
    pub available: bool,
    /// Operation in progress; not evidence that a previously displayed route disconnected.
    pub busy: bool,
    /// Exact saved consent, preserved pairing, network temporarily unavailable.
    pub retry_wait: bool,
    pub saved_ready: bool,
    pub saved_route: bool,
    pub startup_approved: bool,
    /// Explicit owner startup-verification consent exists for this exact
    /// route, scope and capabilities, either active or retained across Stop.
    pub startup_consent: bool,
    pub proof_ready: bool,
    pub paired: bool,
    pub resumable: bool,
}

pub struct HostedZrokConnection {
    pub mcp_url: String,
    pub paired: bool,
    pub resumable: bool,
}
impl fmt::Debug for HostedZrokConnection {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("HostedZrokConnection")
            .field("paired", &self.paired)
            .field("resumable", &self.resumable)
            .finish_non_exhaustive()
    }
}

/// Non-authorizing observations used only for the local native sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingPairView {
    Current(u64),
    Busy,
    Inactive,
}
impl PendingPairView {
    /// A contended slot has an unknown, never current, generation. A poisoned
    /// slot or missing/stale grant is not transient and must close the sheet.
    pub fn inspect<T>(slot: &std::sync::Mutex<T>, read: impl FnOnce(&T) -> Self) -> Self {
        match slot.try_lock() {
            Ok(guard) => read(&guard),
            Err(std::sync::TryLockError::WouldBlock) => Self::Busy,
            Err(std::sync::TryLockError::Poisoned(_)) => Self::Inactive,
        }
    }

    pub(crate) fn remaining(ms: Option<u64>) -> Self {
        ms.filter(|n| *n > 0).map_or(Self::Inactive, Self::Current)
    }
}

pub struct HostedZrokPairing {
    pub mcp_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub pin: String,
}
impl fmt::Debug for HostedZrokPairing {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("HostedZrokPairing")
            .finish_non_exhaustive()
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "../tests/support/gateway.rs"]
mod gateway_fixture;

#[cfg(any(target_os = "linux", windows))]
mod platform {
    use super::*;
    use crate::connections::{ConnectionStatus, ConnectionsState, set_gateway, set_zrok};
    use crate::gateway::CoreMcpProxy;
    use crate::{BoundedLog, EffectiveCapabilities, Settings};
    #[cfg(target_os = "linux")]
    use comgu_gemini_gateway::write_owner_zrok_state;
    use comgu_gemini_gateway::{
        GatewayConfig, HostedZrokVerificationError, PairingGrant, PinStyle, RouteSpec,
        RunningGateway,
        crypto::hex,
        issuer::{
            encode_zrok_resume_stopped, encode_zrok_resume_stopped_with_consent, parse_zrok_resume,
            parse_zrok_route, route_identity, scope_digest,
        },
    };
    #[cfg(windows)]
    use comgu_gemini_gateway::{HostedOwnerRecord, HostedOwnerRecords, StateError};
    use comgu_profile::ProfileLease;
    #[cfg(windows)]
    use comgu_profile::{HeldZrokRecordStore, HostedZrokRecord};
    use comgu_tunnel::{
        LoopbackTarget, ZROK_LOOPBACK_PORT, ZrokResumeIntent, ZrokResumeRecord, ZrokSavedRoute,
    };
    #[cfg(target_os = "linux")]
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, fstat, openat, statat};
    #[cfg(target_os = "linux")]
    use rustix::io::Errno;
    #[cfg(target_os = "linux")]
    use std::{fs::File, io::Read, os::fd::AsRawFd};
    use std::{
        path::{Path, PathBuf},
        sync::{
            Arc, Mutex, Weak,
            atomic::{AtomicBool, Ordering},
        },
    };

    type Fault = HostedZrokOwnerError;
    #[cfg(target_os = "linux")]
    const ROUTE: &str = "gemini-zrok-route.json";
    #[cfg(target_os = "linux")]
    const INTENT: &str = "gemini-zrok-resume.json";

    #[derive(Clone, Eq, PartialEq)]
    struct Snapshot {
        route: Option<Vec<u8>>,
        intent: Option<Vec<u8>>,
    }
    impl Snapshot {
        fn parsed_route(&self) -> Result<Option<ZrokSavedRoute>, Fault> {
            self.route
                .as_deref()
                .map(parse_zrok_route)
                .transpose()
                .map_err(|_| Fault::UnsafeState)
        }
        fn bound_for(
            route_bytes: &[u8],
            route: &ZrokSavedRoute,
            record: &ZrokResumeRecord,
            issuer: &str,
            root: &str,
            scope: &str,
            caps: u8,
        ) -> bool {
            route.canonical_issuer() == issuer
                && route.selected_root() == root
                && record.route() == route
                && hex(record.route_identity()) == route_identity(route_bytes)
                && hex(record.scope()) == scope_digest(scope)
                && record.capabilities() == caps
        }
        fn active_for(&self, issuer: &str, root: &str, scope: &str, caps: u8) -> bool {
            let (Some(route_bytes), Some(intent_bytes)) = (&self.route, &self.intent) else {
                return false;
            };
            let (Ok(route), Ok(ZrokResumeIntent::Active(intent))) = (
                parse_zrok_route(route_bytes),
                parse_zrok_resume(intent_bytes),
            ) else {
                return false;
            };
            Self::bound_for(route_bytes, &route, &intent, issuer, root, scope, caps)
        }
        fn startup_approved(&self) -> bool {
            matches!(self.intent.as_deref().map(parse_zrok_resume),
                Some(Ok(ZrokResumeIntent::Active(record))) if record.startup_proof())
        }
        fn startup_consent_for(&self, issuer: &str, root: &str, scope: &str, caps: u8) -> bool {
            let (Some(route_bytes), Some(intent_bytes)) = (&self.route, &self.intent) else {
                return false;
            };
            let (Ok(route), Ok(intent)) = (
                parse_zrok_route(route_bytes),
                parse_zrok_resume(intent_bytes),
            ) else {
                return false;
            };
            let record = match intent {
                ZrokResumeIntent::Active(record) | ZrokResumeIntent::StoppedWithConsent(record) => {
                    record
                }
                ZrokResumeIntent::Stopped => return false,
            };
            record.startup_proof()
                && Self::bound_for(route_bytes, &route, &record, issuer, root, scope, caps)
        }
        fn validate(&self) -> Result<(), Fault> {
            self.parsed_route()?;
            if let Some(bytes) = &self.intent {
                parse_zrok_resume(bytes).map_err(|_| Fault::UnsafeState)?;
            }
            Ok(())
        }
    }

    fn stopped_intent_bytes(intent: Option<&[u8]>) -> Vec<u8> {
        match intent.map(parse_zrok_resume) {
            Some(Ok(ZrokResumeIntent::Active(record))) if record.startup_proof() => {
                encode_zrok_resume_stopped_with_consent(&record)
            }
            Some(Ok(ZrokResumeIntent::StoppedWithConsent(record))) => {
                encode_zrok_resume_stopped_with_consent(&record)
            }
            _ => encode_zrok_resume_stopped(),
        }
    }

    #[derive(Clone)]
    enum Restart {
        Fresh,
        Restore(Snapshot),
        Rebind(Snapshot),
    }
    enum StartupClass {
        Ready {
            route: ZrokSavedRoute,
            snapshot: Snapshot,
        },
        GrantChanged {
            route: ZrokSavedRoute,
            snapshot: Snapshot,
        },
        Skipped(&'static str),
    }

    #[cfg(target_os = "linux")]
    struct Area {
        fd: File,
        profile: PathBuf,
        lease: Weak<ProfileLease>,
    }
    #[cfg(target_os = "linux")]
    impl Area {
        fn open(
            profile: &Path,
            lease: &Arc<ProfileLease>,
            create: bool,
        ) -> Result<Option<Arc<Self>>, Fault> {
            if !lease.owns_zrok_profile(profile) {
                return Err(Fault::UnsafeState);
            }
            let Some(fd) = lease
                .open_zrok_owner_dir(create)
                .map_err(|_| Fault::UnsafeState)?
            else {
                return Ok(None);
            };
            let area = Arc::new(Self {
                fd: File::from(fd),
                profile: profile.to_owned(),
                lease: Arc::downgrade(lease),
            });
            area.snapshot()?;
            Ok(Some(area))
        }
        fn path(&self) -> PathBuf {
            // Stable directory descriptor, not a later lexical-profile reopen.
            PathBuf::from(format!("/proc/self/fd/{}", self.fd.as_raw_fd()))
        }
        fn sync(&self) -> Result<(), Fault> {
            self.fd.sync_all().map_err(|_| Fault::Persistence)
        }
        fn current(&self) -> bool {
            let Some(lease) = self.lease.upgrade() else {
                return false;
            };
            if !lease.owns_zrok_profile(&self.profile) {
                return false;
            }
            let Ok(Some(named)) = lease.open_zrok_owner_dir(false) else {
                return false;
            };
            let (Ok(a), Ok(b)) = (fstat(&self.fd), fstat(&named)) else {
                return false;
            };
            (a.st_dev, a.st_ino) == (b.st_dev, b.st_ino)
        }
        fn read_file(&self, name: &str, max: usize) -> Result<Option<Vec<u8>>, Fault> {
            if !self.current() {
                return Err(Fault::UnsafeState);
            }
            let fd = match openat(
                &self.fd,
                name,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
                Mode::empty(),
            ) {
                Ok(fd) => fd,
                Err(Errno::NOENT) => return Ok(None),
                Err(_) => return Err(Fault::UnsafeState),
            };
            let before = fstat(&fd).map_err(|_| Fault::UnsafeState)?;
            if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile
                || before.st_uid != rustix::process::geteuid().as_raw()
                || before.st_mode & 0o7777 != 0o600
                || before.st_nlink != 1
                || before.st_size < 0
                || before.st_size as u64 > max as u64
            {
                return Err(Fault::UnsafeState);
            }
            let mut file = File::from(fd);
            let mut bytes = Vec::with_capacity(before.st_size as usize);
            Read::take(&mut file, max as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| Fault::UnsafeState)?;
            let after = fstat(&file).map_err(|_| Fault::UnsafeState)?;
            let at_name = statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|_| Fault::UnsafeState)?;
            if (
                before.st_dev,
                before.st_ino,
                before.st_size,
                before.st_ctime,
                before.st_ctime_nsec,
            ) != (
                after.st_dev,
                after.st_ino,
                after.st_size,
                after.st_ctime,
                after.st_ctime_nsec,
            ) || (after.st_dev, after.st_ino) != (at_name.st_dev, at_name.st_ino)
                || bytes.len() != before.st_size as usize
                || !self.current()
            {
                return Err(Fault::UnsafeState);
            }
            Ok(Some(bytes))
        }
        fn private_regular(&self, name: &str, max: u64) -> bool {
            match statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW) {
                Err(Errno::NOENT) => true,
                Ok(stat) => {
                    FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
                        && stat.st_uid == rustix::process::geteuid().as_raw()
                        && stat.st_mode & 0o7777 == 0o600
                        && stat.st_nlink == 1
                        && stat.st_size >= 0
                        && stat.st_size as u64 <= max
                }
                Err(_) => false,
            }
        }
        fn fixed_files_safe(&self) -> bool {
            // Do not read rotating pairing/log content in the route intent
            // check; their own legitimate writes must not invalidate scope.
            self.current()
                && self.private_regular(
                    "pairing.json",
                    comgu_gemini_gateway::state::STATE_MAX_BYTES as u64,
                )
                && self.private_regular("handshake-status.ndjson", 64 * 1024)
                && matches!(self.read_file("gemini-route.json", 4096), Ok(None))
        }
        fn snapshot(&self) -> Result<Snapshot, Fault> {
            if !self.fixed_files_safe() {
                return Err(Fault::UnsafeState);
            }
            let snapshot = Snapshot {
                route: self.read_file(ROUTE, 4096)?,
                intent: self.read_file(INTENT, 4096)?,
            };
            snapshot.validate()?;
            Ok(snapshot)
        }
        fn stop_intent(&self) -> Result<(), Fault> {
            let before = self.snapshot()?;
            let bytes = stopped_intent_bytes(before.intent.as_deref());
            write_owner_zrok_state(&self.path().join(INTENT), &bytes)
                .map_err(|_| Fault::Persistence)?;
            self.fd.sync_all().map_err(|_| Fault::Persistence)?;
            let snapshot = self.snapshot()?;
            if !matches!(
                snapshot.intent.as_deref().map(parse_zrok_resume),
                Some(Ok(
                    ZrokResumeIntent::Stopped | ZrokResumeIntent::StoppedWithConsent(_)
                ))
            ) {
                return Err(Fault::Persistence);
            }
            Ok(())
        }
    }

    // Windows uses four closed records under the actual held installed
    // profile, not the generic gateway directory or any icacls marker.
    #[cfg(windows)]
    struct Area {
        records: HeldZrokRecordStore,
        profile: PathBuf,
        lease: Weak<ProfileLease>,
    }
    #[cfg(windows)]
    impl Area {
        fn open(
            profile: &Path,
            lease: &Arc<ProfileLease>,
            create: bool,
        ) -> Result<Option<Arc<Self>>, Fault> {
            let records = lease
                .hosted_zrok_records()
                .map_err(|_| Fault::UnsafeState)?;
            if !records.owns_profile(profile) {
                return Err(Fault::UnsafeState);
            }
            let area = Arc::new(Self {
                records,
                profile: profile.to_owned(),
                lease: Arc::downgrade(lease),
            });
            let snapshot = area.snapshot()?;
            if !create && snapshot.route.is_none() && snapshot.intent.is_none() {
                return Ok(None);
            }
            Ok(Some(area))
        }
        fn path(&self) -> PathBuf {
            self.profile.clone()
        } // diagnostic only
        fn snapshot(&self) -> Result<Snapshot, Fault> {
            if self.lease.upgrade().is_none() || !self.records.available() {
                return Err(Fault::UnsafeState);
            }
            let snapshot = Snapshot {
                route: self
                    .records
                    .read(HostedZrokRecord::Route)
                    .map_err(|_| Fault::UnsafeState)?,
                intent: self
                    .records
                    .read(HostedZrokRecord::Resume)
                    .map_err(|_| Fault::UnsafeState)?,
            };
            snapshot.validate()?;
            Ok(snapshot)
        }
        fn sync(&self) -> Result<(), Fault> {
            // Native conditional writes flush the held stage and published
            // record, then read it back from the same handle. No attempt to
            // open/flush an arbitrary volume or request elevated rights.
            self.records
                .available()
                .then_some(())
                .ok_or(Fault::Persistence)
        }
        fn stop_intent(&self) -> Result<(), Fault> {
            let before = self.snapshot()?;
            let bytes = stopped_intent_bytes(before.intent.as_deref());
            self.records
                .write(HostedZrokRecord::Resume, before.intent.as_deref(), &bytes)
                .map_err(|_| Fault::Persistence)?;
            self.sync()?;
            if !matches!(
                self.snapshot()?.intent.as_deref().map(parse_zrok_resume),
                Some(Ok(
                    ZrokResumeIntent::Stopped | ZrokResumeIntent::StoppedWithConsent(_)
                ))
            ) {
                return Err(Fault::Persistence);
            }
            Ok(())
        }
    }

    #[cfg(windows)]
    #[derive(Debug)]
    struct WindowsRecords(HeldZrokRecordStore);
    #[cfg(windows)]
    fn native_record(record: HostedOwnerRecord) -> HostedZrokRecord {
        match record {
            HostedOwnerRecord::Pairing => HostedZrokRecord::Pairing,
            HostedOwnerRecord::Route => HostedZrokRecord::Route,
            HostedOwnerRecord::Resume => HostedZrokRecord::Resume,
            HostedOwnerRecord::Log => HostedZrokRecord::Log,
        }
    }
    #[cfg(windows)]
    impl HostedOwnerRecords for WindowsRecords {
        fn read(&self, record: HostedOwnerRecord) -> Result<Option<Vec<u8>>, StateError> {
            self.0
                .read(native_record(record))
                .map_err(|_| StateError::Io)
        }
        fn replace(&self, record: HostedOwnerRecord, bytes: &[u8]) -> Result<(), StateError> {
            self.0
                .replace(native_record(record), bytes)
                .map_err(|_| StateError::Io)
        }
        fn append_log(&self, line: &[u8]) -> Result<(), StateError> {
            self.0.append_log(line).map_err(|_| StateError::Io)
        }
    }

    fn roots_disjoint<'a>(
        profile: &Path,
        lease: &ProfileLease,
        mut paths: impl Iterator<Item = &'a Path>,
    ) -> bool {
        #[cfg(target_os = "linux")]
        {
            let _ = lease;
            paths.all(|path| {
                std::fs::canonicalize(path)
                    .is_ok_and(|path| !profile.starts_with(&path) && !path.starts_with(profile))
            })
        }
        #[cfg(windows)]
        {
            let Ok(records) = lease.hosted_zrok_records() else {
                return false;
            };
            records.owns_profile(profile) && paths.all(|path| records.workspace_disjoint(path))
        }
    }
    fn disk_admitted(profile: &Path, lease: &ProfileLease) -> bool {
        Settings::load(profile).is_ok_and(|settings| {
            !settings.connections.gemini_gateway
                && !settings.connections.zrok2
                && roots_disjoint(
                    profile,
                    lease,
                    settings
                        .approved_roots
                        .iter()
                        .map(|root| root.path.as_path()),
                )
        })
    }

    // Observational channel status only. A published hosted session gets one
    // interruptible, low-frequency refresh through its existing local proof
    // checks; there is no timer when inactive. Authorization still uses the
    // live receipt/pairing callbacks on every relevant operation.
    const OBSERVATION_INTERVAL: std::time::Duration = std::time::Duration::from_secs(3);

    struct StatusObserver {
        stop: std::sync::mpsc::Sender<()>,
        stopped: std::sync::mpsc::Receiver<()>,
        thread: Option<std::thread::JoinHandle<()>>,
    }
    impl StatusObserver {
        fn start(
            inner: &Arc<Inner>,
            publication: Arc<AtomicBool>,
            authority: comgu_tunnel::ZrokForwardAuthority,
        ) -> Option<Self> {
            let owner = Arc::downgrade(inner);
            let (stop, receiver) = std::sync::mpsc::channel();
            let (did_stop, stopped) = std::sync::mpsc::channel();
            let thread = std::thread::Builder::new()
                .name("comgu-hosted-zrok-observation".into())
                .spawn(move || {
                    struct NotifyExit(std::sync::mpsc::Sender<()>);
                    impl Drop for NotifyExit {
                        fn drop(&mut self) {
                            let _ = self.0.send(());
                        }
                    }
                    let _notify = NotifyExit(did_stop);
                    loop {
                        match receiver.recv_timeout(OBSERVATION_INTERVAL) {
                            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        }
                        if !publication.load(Ordering::Acquire) {
                            break;
                        }
                        let Some(inner) = owner.upgrade() else {
                            break;
                        };
                        if !inner.alive.load(Ordering::Acquire) {
                            break;
                        }
                        // Receipt evaluates real owner/publication proof
                        // outside both admission and session mutexes.
                        let grant_current = inner.grant.is_current();
                        if grant_current && authority.is_current() {
                            continue;
                        }
                        let owner = HostedZrokOwner { inner };
                        // Brief lock only to publish a revoked observation for
                        // this same session. Never overwrite a newer route or Stop.
                        let Ok(slot) = owner.inner.slot.try_lock() else {
                            continue;
                        };
                        if publication.load(Ordering::Acquire)
                            && owner.inner.alive.load(Ordering::Acquire)
                            && slot
                                .as_ref()
                                .is_some_and(|session| Arc::ptr_eq(&session.publish, &publication))
                        {
                            if grant_current {
                                owner.set_status(
                                    ConnectionStatus::refused(
                                        "hosted zrok proof no longer current",
                                    ),
                                    ConnectionStatus::refused(
                                        "gemini hosted proof no longer current",
                                    ),
                                );
                            } else {
                                owner.set_status(
                                    ConnectionStatus::refused("hosted zrok scope revoked"),
                                    ConnectionStatus::refused("gemini hosted scope revoked"),
                                );
                            }
                        }
                        break;
                    }
                })
                .ok()?;
            Some(Self {
                stop,
                stopped,
                thread: Some(thread),
            })
        }
    }
    impl Drop for StatusObserver {
        fn drop(&mut self) {
            let _ = self.stop.send(());
            if let Some(thread) = self.thread.take()
                && thread.thread().id() != std::thread::current().id()
            {
                // This observer is not authority. Publication/alive have
                // already been withdrawn, and a stale worker cannot update
                // another session. A stalled disk/owner observation must not
                // hold up Stop or Quit: wait at most 100 ms for the exit.
                if thread.is_finished()
                    || self
                        .stopped
                        .recv_timeout(std::time::Duration::from_millis(100))
                        .is_ok()
                {
                    let _ = thread.join();
                }
            }
        }
    }

    // Only while transiently offline. Escalate to at most one attempt/hour
    // for long outages; finite total delay, matching the OAuth refresh lifetime.
    // No network polling at all after successful proof.
    const RETRY_DELAYS_SECS: [u64; 6] = [2, 10, 30, 120, 600, 1800];
    fn retry_startup(
        mut attempt: impl FnMut() -> Result<(), Fault>,
        mut wait: impl FnMut(std::time::Duration) -> bool,
    ) -> Result<(), Fault> {
        let budget = comgu_gemini_gateway::REFRESH_TTL_MS / 1000;
        let mut remaining = budget;
        let mut delays = RETRY_DELAYS_SECS.into_iter();
        loop {
            match attempt() {
                Err(error @ Fault::Proof(HostedZrokProofError::Unreachable)) => {
                    if remaining == 0 {
                        return Err(error);
                    }
                    let seconds = delays.next().unwrap_or(3600).min(remaining);
                    remaining -= seconds;
                    if !wait(std::time::Duration::from_secs(seconds)) {
                        return Err(Fault::Closed);
                    }
                }
                result => return result,
            }
        }
    }

    struct Session {
        gateway: RunningGateway,
        area: Arc<Area>,
        publish: Arc<AtomicBool>,
        observer: Option<StatusObserver>,
        startup_proof: bool,
    }
    struct Inner {
        profile: PathBuf,
        lease: Weak<ProfileLease>,
        grant: PairingGrant,
        // Shared ChatGPT/Gemini aliases; local native disclosure, never MCP.
        folders: Vec<(String, String, bool)>,
        caps: u8,
        target: LoopbackTarget,
        authenticated_gateway: Option<comgu_mcp_server::AuthenticatedGatewayHandle>,
        alive: Arc<AtomicBool>,
        slot: Mutex<Option<Session>>,
        stop_epoch: Arc<std::sync::atomic::AtomicU64>,
        #[cfg(all(test, target_os = "linux"))]
        before_publish: Mutex<Option<Box<dyn FnOnce() + Send>>>,
        // Disconnecting this channel interrupts even the longest retry wait.
        restart_cancel: Mutex<Option<std::sync::mpsc::Sender<()>>>,
        retry_wait: AtomicBool,
        states: Arc<Mutex<ConnectionsState>>,
        log: BoundedLog,
    }

    #[derive(Clone)]
    pub struct HostedZrokOwner {
        inner: Arc<Inner>,
    }

    impl HostedZrokOwner {
        #[allow(clippy::too_many_arguments)] // explicit owner authority and backend inputs
        pub(crate) fn new(
            profile: &Path,
            lease: &Arc<ProfileLease>,
            grant: PairingGrant,
            settings: &Settings,
            roots: &[(String, PathBuf)],
            caps: EffectiveCapabilities,
            target: LoopbackTarget,
            authenticated_gateway: Option<comgu_mcp_server::AuthenticatedGatewayHandle>,
            states: Arc<Mutex<ConnectionsState>>,
            log: BoundedLog,
        ) -> Result<Self, &'static str> {
            let mut folders = settings
                .approved_roots
                .iter()
                .filter(|r| r.chatgpt)
                .map(|r| (r.alias.clone(), "shared".to_owned(), caps.command))
                .collect::<Vec<_>>();
            folders.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            if folders.is_empty() {
                return Err("no_gemini_folders");
            }
            if !grant.is_current() {
                return Err("grant_changed");
            }
            if !lease.owns_zrok_profile(profile) {
                return Err("unsafe_state");
            }
            // Every actual MCP root must be separate from the owner's profile;
            // otherwise a remote file tool could replace private pairing state.
            if !roots_disjoint(
                profile,
                lease,
                roots.iter().map(|(_, path)| path.as_path()).chain(
                    settings
                        .approved_roots
                        .iter()
                        .map(|root| root.path.as_path()),
                ),
            ) {
                return Err("roots_overlap_profile");
            }
            // The legacy zrok resume record's capability bits still describe
            // workspace read/find. The exact PairingGrant digest additionally
            // binds any explicitly approved authenticated Full Desktop scope;
            // it is not granted by this record or the raw route.
            let caps = u8::from(caps.read) | (u8::from(caps.search) << 1);
            if caps == 0 {
                return Err("capabilities_unavailable");
            }
            if Area::open(profile, lease, false).is_err() {
                return Err("unsafe_state");
            }
            Ok(Self {
                inner: Arc::new(Inner {
                    profile: profile.to_owned(),
                    lease: Arc::downgrade(lease),
                    grant,
                    folders,
                    caps,
                    target,
                    authenticated_gateway,
                    alive: Arc::new(AtomicBool::new(true)),
                    slot: Mutex::new(None),
                    stop_epoch: Arc::default(),
                    restart_cancel: Mutex::new(None),
                    retry_wait: AtomicBool::new(false),
                    #[cfg(all(test, target_os = "linux"))]
                    before_publish: Mutex::new(None),
                    states,
                    log,
                }),
            })
        }
        pub fn same_instance(&self, other: &Self) -> bool {
            Arc::ptr_eq(&self.inner, &other.inner)
        }
        fn lease(&self) -> Result<Arc<ProfileLease>, Fault> {
            if !self.inner.alive.load(Ordering::Acquire) {
                return Err(Fault::Closed);
            }
            let lease = self.inner.lease.upgrade().ok_or(Fault::Closed)?;
            if !lease.owns_zrok_profile(&self.inner.profile)
                || !self.inner.grant.is_current()
                || !disk_admitted(&self.inner.profile, &lease)
            {
                return Err(Fault::ScopeChanged);
            }
            Ok(lease)
        }
        fn scope(&self) -> String {
            // Stable exact immutable workspace/mode/capability incarnation.
            hex(&self.inner.grant.digest())
        }
        fn requested(&self, issuer: &str, root: &str) -> Result<ZrokSavedRoute, Fault> {
            let requested =
                ZrokSavedRoute::parse(issuer, root).map_err(|_| Fault::InvalidIssuerOrRoot)?;
            if !self.includes(root) {
                return Err(Fault::InvalidIssuerOrRoot);
            }
            Ok(requested)
        }
        fn includes(&self, root: &str) -> bool {
            self.inner.folders.iter().any(|(alias, _, _)| alias == root)
        }
        /// Trusted disclosure for the native owner, generated from the same
        /// immutable grant used by Core and OAuth, not a renderer-provided list.
        pub fn confirmation_scope(&self, issuer: &str, root: &str) -> Result<String, Fault> {
            self.validate_request(issuer, root)?;
            Ok(self
                .inner
                .folders
                .iter()
                .map(|(alias, mode, command)| {
                    let command = if *command { " + scoped command" } else { "" };
                    format!("/{alias} ({mode}{command})")
                })
                .collect::<Vec<_>>()
                .join(", "))
        }
        /// Only used by the local owner dialog. An empty route and root mean
        /// re-prove the exact saved route; neither value is exported to the WebView.
        pub fn resolve_request(&self, issuer: &str, root: &str) -> Result<(String, String), Fault> {
            if issuer.is_empty() && root.is_empty() {
                let lease = self.lease()?;
                let area = Area::open(&self.inner.profile, &lease, false)?
                    .ok_or(Fault::InvalidIssuerOrRoot)?;
                let route = area
                    .snapshot()?
                    .parsed_route()?
                    .ok_or(Fault::InvalidIssuerOrRoot)?;
                self.validate_request(route.canonical_issuer(), route.selected_root())?;
                return Ok((
                    route.canonical_issuer().to_owned(),
                    route.selected_root().to_owned(),
                ));
            }
            self.validate_request(issuer, root)?;
            Ok((issuer.to_owned(), root.to_owned()))
        }
        pub fn validate_request(&self, issuer: &str, root: &str) -> Result<(), Fault> {
            let _slot = self.inner.slot.try_lock().map_err(|_| Fault::Busy)?;
            let lease = self.lease()?;
            let request = self.requested(issuer, root)?;
            if let Some(area) = Area::open(&self.inner.profile, &lease, false)?
                && let Some(previous) = area.snapshot()?.parsed_route()?
                && previous != request
            {
                return Err(Fault::ExistingRoute);
            }
            Ok(())
        }
        fn set_status(&self, zrok: ConnectionStatus, gateway: ConnectionStatus) {
            let zrok_changed = set_zrok(&self.inner.states, zrok);
            let gateway_changed = set_gateway(&self.inner.states, gateway);
            if zrok_changed {
                self.inner.log.event("zrok_owner_state", zrok.reason);
            }
            if gateway_changed {
                self.inner.log.event(
                    "gateway_state",
                    &format!("state={} reason={}", gateway.state.as_str(), gateway.reason),
                );
            }
        }
        /// Explicit owner observation, read-only. Generic connections.state
        /// serves the last channel snapshot, not this detailed filesystem
        /// traversal; active observers update that snapshot independently.
        pub fn status(&self) -> HostedZrokStatus {
            let slot = match self.inner.slot.try_lock() {
                Ok(slot) => slot,
                Err(std::sync::TryLockError::WouldBlock) => {
                    return HostedZrokStatus {
                        busy: true,
                        ..HostedZrokStatus::default()
                    };
                }
                Err(std::sync::TryLockError::Poisoned(_)) => return HostedZrokStatus::default(),
            };
            let Ok(lease) = self.lease() else {
                return HostedZrokStatus::default();
            };
            let Ok(saved_area) = Area::open(&self.inner.profile, &lease, false) else {
                return HostedZrokStatus::default();
            };
            let mut status = HostedZrokStatus {
                available: true,
                ..HostedZrokStatus::default()
            };
            if let Some(area) = saved_area
                && let Ok(snapshot) = area.snapshot()
                && let Ok(Some(route)) = snapshot.parsed_route()
            {
                status.saved_route = self.includes(route.selected_root());
                status.saved_ready = status.saved_route
                    && snapshot.active_for(
                        route.canonical_issuer(),
                        route.selected_root(),
                        &self.scope(),
                        self.inner.caps,
                    );
                status.startup_approved = status.saved_ready && snapshot.startup_approved();
                status.startup_consent = status.saved_route
                    && snapshot.startup_consent_for(
                        route.canonical_issuer(),
                        route.selected_root(),
                        &self.scope(),
                        self.inner.caps,
                    );
            }
            status.retry_wait = status.saved_ready
                && slot.is_none()
                && self.inner.retry_wait.load(Ordering::Acquire);
            if let Some(session) = slot.as_ref() {
                status.proof_ready = session.gateway.zrok_ready();
                if status.proof_ready {
                    if let Ok(pair) = session.gateway.status() {
                        status.paired = pair.paired;
                        status.resumable = pair.resumable;
                    }
                }
            }
            status
        }
        fn details(session: &Session) -> Result<HostedZrokConnection, Fault> {
            if !session.gateway.zrok_ready() {
                return Err(Fault::ScopeChanged);
            }
            let status = session.gateway.status().map_err(|_| Fault::UnsafeState)?;
            Ok(HostedZrokConnection {
                mcp_url: session.gateway.route().resource().to_owned(),
                paired: status.paired,
                resumable: status.resumable,
            })
        }
        pub fn connection_details(&self) -> Result<HostedZrokConnection, Fault> {
            let slot = self.inner.slot.try_lock().map_err(|_| Fault::Busy)?;
            self.lease()?;
            Self::details(slot.as_ref().ok_or(Fault::Unavailable)?)
        }

        fn verify_public(
            gateway: &RunningGateway,
            current: Arc<dyn Fn() -> bool + Send + Sync>,
        ) -> Result<(), Fault> {
            gateway
                .zrok_verify_hosted(move || current())
                .map_err(|error| match error {
                    HostedZrokVerificationError::Admission(_) => Fault::Listener,
                    HostedZrokVerificationError::Proof(error) => Fault::Proof(error),
                })
        }

        pub fn connect(
            &self,
            issuer: &str,
            root: &str,
            still_current: impl Fn() -> bool + Send + Sync + 'static,
        ) -> Result<HostedZrokConnection, Fault> {
            self.connect_with_startup_proof(issuer, root, false, still_current)
        }

        pub fn connect_with_startup_proof(
            &self,
            issuer: &str,
            root: &str,
            startup_proof: bool,
            still_current: impl Fn() -> bool + Send + Sync + 'static,
        ) -> Result<HostedZrokConnection, Fault> {
            self.connect_checked(
                issuer,
                root,
                startup_proof,
                Restart::Fresh,
                still_current,
                Self::verify_public,
            )
        }

        fn startup_class(&self) -> Result<StartupClass, Fault> {
            let lease = self.lease()?;
            let Some(area) = Area::open(&self.inner.profile, &lease, false)? else {
                return Ok(StartupClass::Skipped("route_missing"));
            };
            let saved = area.snapshot()?;
            let Some(route) = saved.parsed_route()? else {
                return Ok(StartupClass::Skipped("route_missing"));
            };
            if !self.includes(route.selected_root()) {
                return Ok(StartupClass::Skipped("root_not_shared"));
            }
            let (Some(route_bytes), Some(intent_bytes)) = (&saved.route, &saved.intent) else {
                return Ok(StartupClass::Skipped("route_missing"));
            };
            let intent = match parse_zrok_resume(intent_bytes) {
                Ok(ZrokResumeIntent::Active(intent)) => intent,
                Ok(ZrokResumeIntent::Stopped | ZrokResumeIntent::StoppedWithConsent(_)) => {
                    return Ok(StartupClass::Skipped("stopped"));
                }
                Err(_) => return Ok(StartupClass::Skipped("consent_off")),
            };
            if !intent.startup_proof() {
                return Ok(StartupClass::Skipped("consent_off"));
            }
            if intent.route() != &route
                || hex(intent.route_identity()) != route_identity(route_bytes)
            {
                return Ok(StartupClass::Skipped("route_mismatch"));
            }
            if intent.capabilities() != self.inner.caps {
                return Ok(StartupClass::Skipped("capabilities_changed"));
            }
            if hex(intent.scope()) != scope_digest(&self.scope()) {
                return Ok(StartupClass::GrantChanged {
                    route,
                    snapshot: saved,
                });
            }
            Ok(StartupClass::Ready {
                route,
                snapshot: saved,
            })
        }

        #[cfg(all(test, target_os = "linux"))]
        fn restart_candidate(&self) -> Result<Option<(ZrokSavedRoute, Snapshot)>, Fault> {
            match self.startup_class()? {
                StartupClass::Ready { route, snapshot } => Ok(Some((route, snapshot))),
                _ => Ok(None),
            }
        }

        fn current_gateway(&self) -> ConnectionStatus {
            self.inner
                .states
                .lock()
                .map(|state| state.gateway)
                .unwrap_or_else(|_| ConnectionStatus::not_configured())
        }

        fn report_startup_state(&self, reason: &'static str) {
            match reason {
                "grant_changed" => self.set_status(
                    ConnectionStatus::stopped(
                        "saved route invalidated by grant change — verify again",
                    ),
                    ConnectionStatus::stopped(
                        "Gemini connector pairing was revoked because the Gemini grant changed — re-pair",
                    ),
                ),
                "consent_off" | "stopped" => self.set_status(
                    ConnectionStatus::stopped("saved route is not running — verify again"),
                    self.current_gateway(),
                ),
                "root_not_shared" => self.set_status(
                    ConnectionStatus::stopped(
                        "saved route root is no longer shared with Gemini — verify again",
                    ),
                    self.current_gateway(),
                ),
                "capabilities_changed" => self.set_status(
                    ConnectionStatus::stopped("saved route capabilities changed — verify again"),
                    self.current_gateway(),
                ),
                "route_mismatch" => self.set_status(
                    ConnectionStatus::stopped("saved route record does not match — verify again"),
                    self.current_gateway(),
                ),
                "unsafe_state" => self.set_status(
                    ConnectionStatus::refused("saved route state could not be verified"),
                    self.current_gateway(),
                ),
                _ => {}
            }
        }

        /// No provider I/O for old active records, stopped routes or changed grants.
        /// One worker per launch, finite backoff only for transient availability.
        pub(crate) fn schedule_startup_proof(&self) {
            self.schedule_startup_proof_with(Self::verify_public);
        }

        fn schedule_startup_proof_with(
            &self,
            verify: impl Fn(&RunningGateway, Arc<dyn Fn() -> bool + Send + Sync>) -> Result<(), Fault>
            + Send
            + Sync
            + 'static,
        ) {
            let epoch = self.inner.stop_epoch.load(Ordering::Acquire);
            let (route, snapshot, rebind) = match self.startup_class() {
                Ok(StartupClass::Ready { route, snapshot }) => (route, snapshot, false),
                Ok(StartupClass::GrantChanged { route, snapshot }) => {
                    self.inner
                        .log
                        .event("zrok_startup_rebind", "reason=grant_changed");
                    self.report_startup_state("grant_changed");
                    (route, snapshot, true)
                }
                Ok(StartupClass::Skipped(reason)) => {
                    self.inner
                        .log
                        .event("zrok_startup_skipped", &format!("reason={reason}"));
                    self.report_startup_state(reason);
                    return;
                }
                Err(_) => {
                    self.inner
                        .log
                        .event("zrok_startup_skipped", "reason=unsafe_state");
                    return;
                }
            };
            let restart = if rebind {
                Restart::Rebind(snapshot)
            } else {
                Restart::Restore(snapshot)
            };
            let (cancel, wait) = std::sync::mpsc::channel();
            let Ok(mut scheduled) = self.inner.restart_cancel.lock() else {
                return;
            };
            if scheduled.is_some()
                || !self.inner.alive.load(Ordering::Acquire)
                || self.inner.stop_epoch.load(Ordering::Acquire) != epoch
            {
                return;
            }
            *scheduled = Some(cancel);
            drop(scheduled);
            let owner = self.clone();
            let verify = Arc::new(verify);
            if std::thread::Builder::new()
                .name("comgu-zrok-startup-proof".into())
                .spawn(move || {
                    let result = retry_startup(
                        || {
                            let cancellation = owner.inner.stop_epoch.clone();
                            let attempt_verify = Arc::clone(&verify);
                            owner
                                .connect_checked(
                                    route.canonical_issuer(),
                                    route.selected_root(),
                                    true,
                                    restart.clone(),
                                    move || cancellation.load(Ordering::Acquire) == epoch,
                                    move |gateway, current| attempt_verify(gateway, current),
                                )
                                .map(|_| ())
                        },
                        |delay| {
                            owner.inner.retry_wait.store(true, Ordering::Release);
                            let elapsed = matches!(
                                wait.recv_timeout(delay),
                                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                            );
                            owner.inner.retry_wait.store(false, Ordering::Release);
                            elapsed
                        },
                    );
                    if let Err(error) = result {
                        owner
                            .inner
                            .log
                            .event("zrok_startup_proof_refused", &error.to_string());
                    }
                })
                .is_err()
            {
                self.inner.log.event(
                    "zrok_startup_proof_unavailable",
                    "Use Verify to retry; no startup worker available.",
                );
            }
        }

        #[cfg(all(test, target_os = "linux"))]
        fn connect_with(
            &self,
            issuer: &str,
            root: &str,
            still_current: impl Fn() -> bool + Send + Sync + 'static,
            verify: impl FnOnce(
                &RunningGateway,
                Arc<dyn Fn() -> bool + Send + Sync>,
            ) -> Result<(), Fault>,
        ) -> Result<HostedZrokConnection, Fault> {
            self.connect_checked(issuer, root, false, Restart::Fresh, still_current, verify)
        }

        fn connect_checked(
            &self,
            issuer: &str,
            root: &str,
            startup_proof: bool,
            restart: Restart,
            still_current: impl Fn() -> bool + Send + Sync + 'static,
            verify: impl FnOnce(
                &RunningGateway,
                Arc<dyn Fn() -> bool + Send + Sync>,
            ) -> Result<(), Fault>,
        ) -> Result<HostedZrokConnection, Fault> {
            let restoring = matches!(restart, Restart::Restore(_));
            let startup_worker = matches!(restart, Restart::Restore(_) | Restart::Rebind(_));
            let stop_epoch = self.inner.stop_epoch.clone();
            let epoch = stop_epoch.load(Ordering::Acquire);
            let still_current =
                move || stop_epoch.load(Ordering::Acquire) == epoch && still_current();
            // An incidental SDK/UI status read must not consume a startup proof.
            // Only the detached startup worker waits here. Stop changes its epoch
            // before acquiring this lock, so a worker in this queue cannot reopen.
            let mut slot = if startup_worker {
                self.inner.slot.lock().map_err(|_| Fault::Busy)?
            } else {
                self.inner.slot.try_lock().map_err(|_| Fault::Busy)?
            };
            let lease = self.lease()?;
            let request = self.requested(issuer, root)?;
            if !still_current() {
                return Err(Fault::ScopeChanged);
            }
            if let Some(existing) = slot.as_ref() {
                if existing.gateway.route().issuer() == issuer
                    && existing.gateway.zrok_ready()
                    && existing.area.snapshot()?.active_for(
                        issuer,
                        root,
                        &self.scope(),
                        self.inner.caps,
                    )
                {
                    if existing.startup_proof != startup_proof {
                        return Err(Fault::StopBeforePolicyChange);
                    }
                    return Self::details(existing);
                }
                return Err(Fault::ExistingRoute);
            }
            let area = Area::open(&self.inner.profile, &lease, true)?.ok_or(Fault::UnsafeState)?;
            let before = area.snapshot()?;
            if before.parsed_route()?.is_some_and(|prior| prior != request) {
                return Err(Fault::ExistingRoute);
            }
            match &restart {
                Restart::Fresh => {}
                Restart::Restore(saved) => {
                    if *saved != before
                        || !before.startup_approved()
                        || !before.active_for(issuer, root, &self.scope(), self.inner.caps)
                    {
                        return Err(Fault::ScopeChanged);
                    }
                }
                Restart::Rebind(saved) => {
                    if *saved != before
                        || !before.startup_approved()
                        || before.active_for(issuer, root, &self.scope(), self.inner.caps)
                    {
                        return Err(Fault::ScopeChanged);
                    }
                }
            }
            let observed = Arc::new(Mutex::new(before));
            let publish = Arc::new(AtomicBool::new(false));
            let publication = publish.clone();
            let live_area = area.clone();
            let expected = Arc::clone(&observed);
            let alive = self.inner.alive.clone();
            let grant = self.inner.grant.clone();
            let revoked = AtomicBool::new(false);
            let current: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
                if revoked.load(Ordering::Acquire) {
                    return false;
                }
                let matches = alive.load(Ordering::Acquire)
                    && grant.is_current()
                    && still_current()
                    && live_area
                        .lease
                        .upgrade()
                        .is_some_and(|lease| disk_admitted(&live_area.profile, &lease))
                    && expected.lock().is_ok_and(|snapshot| {
                        live_area.snapshot().is_ok_and(|actual| actual == *snapshot)
                    });
                if !matches {
                    revoked.store(true, Ordering::Release);
                }
                matches && !revoked.load(Ordering::Acquire)
            });
            if !current() {
                return Err(Fault::ScopeChanged);
            }
            let config = GatewayConfig::new(
                RouteSpec::Zrok2 {
                    issuer: issuer.to_owned(),
                },
                ZROK_LOOPBACK_PORT,
                area.path(),
            )
            .with_pin_style(PinStyle::Grouped);
            let proxy = Arc::new(
                CoreMcpProxy::new(self.inner.target.clone(), self.inner.grant.clone())
                    .with_authenticated_gateway(self.inner.authenticated_gateway.clone()),
            );
            let publication = Arc::new(move || publication.load(Ordering::Acquire));
            #[cfg(target_os = "linux")]
            let gateway = RunningGateway::start_owner_zrok(config, proxy, publication)
                .map_err(|_| Fault::Listener)?;
            #[cfg(windows)]
            let gateway = RunningGateway::start_owner_zrok_with_records(
                config,
                proxy,
                publication,
                Arc::new(WindowsRecords(area.records.clone())),
            )
            .map_err(|_| Fault::Listener)?;
            let grant_reset = gateway.grant_reset();
            if grant_reset {
                self.inner
                    .log
                    .event("gemini_pairing_revoked", "reason=grant_changed");
            }
            let gateway_closed = if grant_reset {
                "Gemini connector pairing was revoked because the Gemini grant changed — re-pair"
            } else {
                "gemini hosted gateway closed"
            };
            let result = verify(&gateway, current.clone());
            if let Err(error) = result {
                gateway.stop();
                self.set_status(
                    ConnectionStatus::refused("hosted zrok proof refused"),
                    ConnectionStatus::stopped(gateway_closed),
                );
                return Err(error);
            }

            let commit = (|| -> Result<(), Fault> {
                // Restart reproof operates on prior owner consent. It is read-only:
                // never rewrite retained records, even with identical bytes.
                if restoring {
                    return current().then_some(()).ok_or(Fault::ScopeChanged);
                }
                let _mutation = comgu_files::claim_mutation().ok_or(Fault::Busy)?;
                if !current() {
                    return Err(Fault::ScopeChanged);
                }
                // No inbound OAuth can cross this commit because publication is
                // false. Synchronize the owner's snapshot transition with the
                // retained current check, never tolerate unrelated disk edits.
                let mut snapshot = observed.lock().map_err(|_| Fault::UnsafeState)?;
                if area.snapshot()? != *snapshot {
                    return Err(Fault::ScopeChanged);
                }
                gateway
                    .connect_zrok_with_startup_proof(
                        root,
                        &self.scope(),
                        self.inner.caps,
                        startup_proof,
                    )
                    .map_err(|_| Fault::Persistence)?;
                area.sync()?;
                let after = area.snapshot()?;
                if after.startup_approved() != startup_proof
                    || !after.active_for(issuer, root, &self.scope(), self.inner.caps)
                {
                    return Err(Fault::Persistence);
                }
                *snapshot = after;
                Ok(())
            })();
            if let Err(error) = commit {
                gateway.stop();
                self.set_status(
                    ConnectionStatus::refused("hosted zrok intent unconfirmed"),
                    ConnectionStatus::stopped(gateway_closed),
                );
                return Err(error);
            }
            #[cfg(all(test, target_os = "linux"))]
            if let Some(hook) = self.inner.before_publish.lock().unwrap().take() {
                hook();
            }
            if !current() {
                // A concurrent Quit is not Stop. Never clobber prior (or a
                // newer) durable consent record when withdrawing publication.
                gateway.stop();
                return Err(Fault::ScopeChanged);
            }
            publish.store(true, Ordering::Release);
            let mut session = Session {
                gateway,
                area,
                publish,
                observer: None,
                startup_proof,
            };
            match Self::details(&session) {
                Ok(details) => {
                    session.observer =
                        session
                            .gateway
                            .zrok_forward_authority()
                            .and_then(|authority| {
                                StatusObserver::start(
                                    &self.inner,
                                    session.publish.clone(),
                                    authority,
                                )
                            });
                    if session.observer.is_none() {
                        self.inner.log.event("zrok_owner_observation_unavailable", "live authorization remains enforced; channel refresh worker could not start");
                    }
                    *slot = Some(session);
                    self.set_status(
                        ConnectionStatus::running(if details.resumable {
                            "hosted zrok route verified; retained pairing resumable"
                        } else {
                            "hosted zrok route verified; OAuth authorization remains required"
                        }),
                        ConnectionStatus::running(if grant_reset {
                            "Gemini connector pairing was revoked because the Gemini grant changed — re-pair"
                        } else {
                            "gemini hosted OAuth gateway listening"
                        }),
                    );
                    Ok(details)
                }
                Err(error) => {
                    session.publish.store(false, Ordering::Release);
                    session.gateway.stop();
                    Err(error)
                }
            }
        }

        pub fn pending_pair_ticket(&self) -> Result<Option<crate::PendingPairTicket>, Fault> {
            let slot = self.inner.slot.try_lock().map_err(|_| Fault::Busy)?;
            self.lease()?;
            let session = slot.as_ref().ok_or(Fault::Unavailable)?;
            if !session.gateway.zrok_ready() {
                return Err(Fault::ScopeChanged);
            }
            session
                .gateway
                .store()
                .pending_pair_ticket()
                .map_err(|_| Fault::PairingUnavailable)
        }

        pub fn pending_pair_view(
            &self,
            ticket: &crate::PendingPairTicket,
        ) -> super::PendingPairView {
            use super::PendingPairView as View;
            View::inspect(&self.inner.slot, |slot| {
                if self.lease().is_err() {
                    return View::Inactive;
                }
                let Some(session) = slot.as_ref() else {
                    return View::Inactive;
                };
                if !session.gateway.zrok_ready() {
                    return View::Inactive;
                }
                View::remaining(session.gateway.store().pending_pair_remaining_ms(ticket))
            })
        }

        pub fn arm_pairing(&self) -> Result<HostedZrokPairing, Fault> {
            self.owner_pair(None).map(|(pair, _)| pair)
        }
        pub fn owner_pair(
            &self,
            replace: Option<&crate::PendingPairTicket>,
        ) -> Result<(HostedZrokPairing, crate::PendingPairTicket), Fault> {
            let slot = self.inner.slot.try_lock().map_err(|_| Fault::Busy)?;
            self.lease()?;
            let session = slot.as_ref().ok_or(Fault::Unavailable)?;
            let details = Self::details(session)?;
            let (armed, ticket) =
                session
                    .gateway
                    .store()
                    .owner_pair(replace)
                    .map_err(|failure| match failure {
                        comgu_gemini_gateway::Failure::Rejected(
                            comgu_gemini_gateway::Rejection::AccountLimit,
                        ) => Fault::AccountLimit,
                        _ => Fault::PairingUnavailable,
                    })?;
            let client = armed.client.ok_or(Fault::PairingUnavailable)?;
            if !session.gateway.zrok_ready() {
                return Err(Fault::ScopeChanged);
            }
            Ok((
                HostedZrokPairing {
                    mcp_url: details.mcp_url,
                    client_id: client.client_id,
                    client_secret: client.client_secret,
                    pin: armed.pin,
                },
                ticket,
            ))
        }

        pub fn accounts(&self) -> Result<Vec<comgu_gemini_gateway::PairedAccount>, Fault> {
            let slot = self.inner.slot.try_lock().map_err(|_| Fault::Busy)?;
            self.lease()?;
            let session = slot.as_ref().ok_or(Fault::Unavailable)?;
            if !session.gateway.zrok_ready() {
                return Err(Fault::ScopeChanged);
            }
            session.gateway.accounts().map_err(|_| Fault::UnsafeState)
        }

        pub fn revoke_account(&self, account_id: &str) -> Result<bool, Fault> {
            let slot = self.inner.slot.try_lock().map_err(|_| Fault::Busy)?;
            self.lease()?;
            let session = slot.as_ref().ok_or(Fault::Unavailable)?;
            if !session.gateway.zrok_ready() {
                return Err(Fault::ScopeChanged);
            }
            session
                .gateway
                .revoke_account(account_id)
                .map_err(|_| Fault::UnsafeState)
        }

        pub fn revoke_client(&self, client_id: &str) -> Result<bool, Fault> {
            let slot = self.inner.slot.try_lock().map_err(|_| Fault::Busy)?;
            self.lease()?;
            let session = slot.as_ref().ok_or(Fault::Unavailable)?;
            if !session.gateway.zrok_ready() {
                return Err(Fault::ScopeChanged);
            }
            session
                .gateway
                .revoke_client(client_id)
                .map_err(|_| Fault::UnsafeState)
        }

        pub fn stop(&self) -> Result<(), Fault> {
            self.inner.stop_epoch.fetch_add(1, Ordering::AcqRel);
            self.inner
                .restart_cancel
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            // An in-flight startup proof sees cancellation before publication.
            // Wait for it to release its bounded challenge, then durably Stop.
            let mut slot = self.inner.slot.lock().map_err(|_| Fault::Busy)?;
            if !self.inner.alive.load(Ordering::Acquire) {
                return Err(Fault::Closed);
            }
            let lease = self.inner.lease.upgrade().ok_or(Fault::Closed)?;
            let result = if let Some(mut session) = slot.take() {
                session.publish.store(false, Ordering::Release);
                drop(session.observer.take());
                let result = session.area.stop_intent();
                session.gateway.stop();
                result
            } else if let Some(area) = Area::open(&self.inner.profile, &lease, false)? {
                area.stop_intent()
            } else {
                Ok(())
            };
            self.set_status(
                if result.is_ok() {
                    ConnectionStatus::stopped("hosted zrok explicitly stopped")
                } else {
                    ConnectionStatus::refused("hosted zrok stop intent unconfirmed")
                },
                ConnectionStatus::stopped("gemini hosted gateway closed"),
            );
            result
        }

        // Core shutdown revokes all stale handle clones before releasing the
        // profile lease. Unlike explicit Stop, Quit preserves the saved intent
        // for a fresh reproof under the originally selected persistence policy.
        pub(crate) fn shutdown(&self) -> bool {
            self.inner.alive.store(false, Ordering::Release);
            self.inner
                .restart_cancel
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            let mut slot = self
                .inner
                .slot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(mut session) = slot.take() {
                session.publish.store(false, Ordering::Release);
                drop(session.observer.take());
                session.gateway.stop();
                self.set_status(
                    ConnectionStatus::stopped("hosted zrok owner stopped"),
                    ConnectionStatus::stopped("gemini hosted gateway closed"),
                );
                true
            } else {
                false
            }
        }
    }
    #[cfg(all(test, target_os = "linux"))]
    mod tests {
        use super::*;
        use std::io::{Read, Write};
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

        struct Scratch(PathBuf);
        impl Scratch {
            fn new() -> Self {
                let mut nonce = [0_u8; 16];
                getrandom::fill(&mut nonce).unwrap();
                let path =
                    std::env::temp_dir().join(format!("comgu-zrok-owner-test-{}", hex(&nonce)));
                std::fs::DirBuilder::new()
                    .mode(0o700)
                    .create(&path)
                    .unwrap();
                Self(path)
            }
        }
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn settings(profile: &Path, workspace: &Path) -> Settings {
            let json = serde_json::json!({
                "version":1,
                "approved_roots":[{"alias":"docs","path":workspace,"chatgpt":true}],
                "connections":{"gemini_gateway":false,"tailscale":false,"zrok2":false,"openai_tunnel":false},
                "read_only":false
            });
            let path = profile.join("settings.json");
            std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            Settings::load(profile).unwrap()
        }
        fn owner(
            profile: &Path,
            lease: &Arc<ProfileLease>,
            settings: &Settings,
        ) -> HostedZrokOwner {
            let cap = crate::core_capabilities();
            HostedZrokOwner::new(
                profile,
                lease,
                settings.live_gateway_grant(profile, cap).unwrap(),
                settings,
                &[],
                cap,
                LoopbackTarget::parse("http://127.0.0.1:9/mcp/gemini/synthetic").unwrap(),
                None,
                Arc::new(Mutex::new(ConnectionsState::all_not_configured())),
                BoundedLog::open(profile, 16 * 1024),
            )
            .unwrap()
        }
        static HOSTED_INGRESS_FIXTURE: Mutex<()> = Mutex::new(());

        fn local_get(gateway: &RunningGateway, target: &str) -> String {
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", gateway.port())).unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            write!(
                stream,
                "GET {target} HTTP/1.1\r\nHost: owner.shares.zrok.io\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            response
        }

        #[test]
        fn hosted_owner_setup_commits_only_proven_route_and_quit_never_auto_republishes() {
            let _fixture = HOSTED_INGRESS_FIXTURE
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let profile = Scratch::new();
            let workspace = Scratch::new();
            let settings = settings(&profile.0, &workspace.0);
            let lease = Arc::new(ProfileLease::try_acquire(&profile.0).unwrap());
            let host = owner(&profile.0, &lease, &settings);
            let issuer = "https://owner.shares.zrok.io";
            assert!(host.same_instance(&host.clone()));
            assert!(host.status().available);
            assert!(!host.status().proof_ready);
            assert!(!profile.0.join("gemini-zrok-native").exists());
            host.validate_request(issuer, "docs").unwrap();
            assert!(
                !profile.0.join("gemini-zrok-native").exists(),
                "confirmation preflight cannot create state"
            );
            assert_eq!(
                host.validate_request("https://other.example", "docs"),
                Err(Fault::InvalidIssuerOrRoot)
            );
            assert_eq!(
                host.validate_request(issuer, "elsewhere"),
                Err(Fault::InvalidIssuerOrRoot)
            );

            let fail = host.connect_with(
                issuer,
                "docs",
                || true,
                |gateway, _| {
                    assert!(
                        local_get(gateway, "/.well-known/oauth-authorization-server")
                            .starts_with("HTTP/1.1 404")
                    );
                    Err(Fault::Proof(HostedZrokProofError::Access))
                },
            );
            assert_eq!(
                fail.unwrap_err(),
                Fault::Proof(HostedZrokProofError::Access)
            );
            assert!(!host.status().saved_ready);
            assert!(!host.status().proof_ready);
            assert!(!profile.0.join("gemini-zrok-native").join(INTENT).exists());

            // Positive protocol fixture only (real local listener and
            // challenge, explicitly no external DNS/TLS/provider request).
            let prove = |gateway: &RunningGateway, current: Arc<dyn Fn() -> bool + Send + Sync>| {
                assert!(current());
                let challenge = gateway.zrok_begin_proof().unwrap();
                let response = local_get(gateway, &challenge.path);
                assert_eq!(
                    response.split_once("\r\n\r\n").unwrap().1,
                    challenge.response
                );
                gateway.zrok_complete_proof(true).unwrap();
                assert!(!gateway.zrok_ready(), "no OAuth before durable intent");
                assert!(
                    local_get(gateway, "/.well-known/oauth-authorization-server")
                        .starts_with("HTTP/1.1 404")
                );
                Ok(())
            };
            let connection = host.connect_with(issuer, "docs", || true, prove).unwrap();
            assert_eq!(connection.mcp_url, format!("{issuer}/mcp"));
            assert!(!connection.paired);
            assert!(host.status().saved_ready && host.status().proof_ready);
            assert_eq!(
                host.resolve_request("", "").unwrap(),
                (issuer.to_string(), "docs".to_string())
            );
            assert!(
                host.resolve_request(issuer, "").is_err()
                    && host.resolve_request("", "docs").is_err()
            );
            assert!(host.status().saved_route && !host.status().startup_approved);
            let (pairing, generation) = host.owner_pair(None).unwrap();
            let shown_again = host.arm_pairing().unwrap();
            assert!(
                shown_again.pin == pairing.pin
                    && shown_again.client_id == pairing.client_id
                    && shown_again.client_secret == pairing.client_secret
            );
            assert!(matches!(
                host.pending_pair_view(&generation),
                crate::PendingPairView::Current(_)
            ));
            {
                let _busy = host.inner.slot.lock().unwrap();
                assert_eq!(
                    host.pending_pair_view(&generation),
                    crate::PendingPairView::Busy
                );
            }
            assert!(matches!(
                host.pending_pair_view(&generation),
                crate::PendingPairView::Current(_)
            ));
            assert!(generation.may_wait_for_presentation());
            assert!(!pairing.pin.is_empty());
            assert!(!pairing.client_id.is_empty() && !pairing.client_secret.is_empty());
            assert!(!format!("{pairing:?}").contains(&pairing.client_secret));
            assert!(host.shutdown());
            assert_eq!(
                host.connect_with(issuer, "docs", || true, prove)
                    .unwrap_err(),
                Fault::Closed
            );
            drop(host);

            // Retained exact intent alone must not open any listener.
            let restarted = owner(&profile.0, &lease, &settings);
            assert!(restarted.status().saved_ready);
            assert!(
                restarted.restart_candidate().unwrap().is_none(),
                "schema 1 never consents to a startup request"
            );
            assert!(!restarted.status().proof_ready);
            assert!(restarted.connection_details().is_err());
            assert_eq!(
                restarted.validate_request("https://different.shares.zrok.io", "docs"),
                Err(Fault::ExistingRoute)
            );
            // This explicit opt-in follows native disclosure, not migration
            // of the prior one-shot record. No provider is contacted here.
            restarted
                .connect_checked(issuer, "docs", true, Restart::Fresh, || true, prove)
                .unwrap();
            assert!(restarted.shutdown());
            let restarted = owner(&profile.0, &lease, &settings);
            assert!(restarted.status().saved_route && restarted.status().startup_approved);
            let (route, snapshot) = restarted.restart_candidate().unwrap().unwrap();
            let stale = snapshot.clone();
            assert!(!restarted.status().proof_ready);

            // Quit exactly between proof and publication must not consume or
            // rewrite the persisted consent, even to identical record bytes.
            use std::os::unix::fs::MetadataExt;
            let intent_file = profile.0.join("gemini-zrok-native").join(INTENT);
            let ino = std::fs::metadata(&intent_file).unwrap().ino();
            let alive = restarted.inner.alive.clone();
            *restarted.inner.before_publish.lock().unwrap() =
                Some(Box::new(move || alive.store(false, Ordering::Release)));
            assert_eq!(
                restarted
                    .connect_checked(
                        issuer,
                        "docs",
                        true,
                        Restart::Restore(snapshot.clone()),
                        || true,
                        prove
                    )
                    .unwrap_err(),
                Fault::ScopeChanged
            );
            assert_eq!(std::fs::metadata(&intent_file).unwrap().ino(), ino);
            let restarted = owner(&profile.0, &lease, &settings);
            assert!(restarted.restart_candidate().unwrap().is_some());
            // A local status/observer holding the slot must not consume the
            // worker's only startup opportunity; it queues, then makes its proof.
            let held = restarted.inner.slot.lock().unwrap();
            let worker = restarted.clone();
            let (entered, queued) = std::sync::mpsc::sync_channel(0);
            let join = std::thread::spawn(move || {
                entered.send(()).unwrap();
                worker.connect_checked(
                    route.canonical_issuer(),
                    route.selected_root(),
                    true,
                    Restart::Restore(snapshot),
                    || true,
                    prove,
                )
            });
            queued
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap();
            drop(held);
            join.join().unwrap().unwrap();
            assert_eq!(std::fs::metadata(&intent_file).unwrap().ino(), ino);
            assert!(restarted.status().proof_ready);
            assert!(restarted.shutdown());
            // A newer record at publication beats the stale worker. Preserve
            // this exact record (including identity), not just its stopped bit.
            let restarted = owner(&profile.0, &lease, &settings);
            let newest = Area::open(&profile.0, &lease, false).unwrap().unwrap();
            let (sent, received) = std::sync::mpsc::channel();
            *restarted.inner.before_publish.lock().unwrap() = Some(Box::new(move || {
                newest.stop_intent().unwrap();
                sent.send(std::fs::metadata(newest.path().join(INTENT)).unwrap().ino())
                    .unwrap();
            }));
            assert_eq!(
                restarted
                    .connect_checked(
                        issuer,
                        "docs",
                        true,
                        Restart::Restore(stale.clone()),
                        || true,
                        prove
                    )
                    .unwrap_err(),
                Fault::ScopeChanged
            );
            assert_eq!(
                std::fs::metadata(&intent_file).unwrap().ino(),
                received.try_recv().unwrap()
            );
            restarted.stop().unwrap();
            assert!(restarted.restart_candidate().unwrap().is_none());
            // A queued worker must not reopen a previously opted-in route
            // after a newer Stop, even if the same folder is still granted.
            assert_eq!(
                restarted
                    .connect_checked(
                        issuer,
                        "docs",
                        true,
                        Restart::Restore(stale),
                        || true,
                        |_, _| panic!("stopped route must not be contacted")
                    )
                    .unwrap_err(),
                Fault::ScopeChanged
            );
            assert!(!restarted.status().proof_ready && !restarted.status().saved_ready);
            assert!(!restarted.shutdown());
            let area = Area::open(&profile.0, &lease, false).unwrap().unwrap();
            assert!(matches!(
                area.snapshot()
                    .unwrap()
                    .intent
                    .as_deref()
                    .map(parse_zrok_resume),
                Some(Ok(ZrokResumeIntent::StoppedWithConsent(record))) if record.startup_proof()
            ));
        }

        #[test]
        fn v502_pairing_survives_opted_in_restart_outage_and_refresh_until_explicit_stop() {
            use super::super::gateway_fixture as gw;
            let _fixture = HOSTED_INGRESS_FIXTURE
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let profile = Scratch::new();
            let workspace = Scratch::new();
            let settings = settings(&profile.0, &workspace.0);
            let lease = Arc::new(ProfileLease::try_acquire(&profile.0).unwrap());
            let old = owner(&profile.0, &lease, &settings);
            let issuer = "https://owner.shares.zrok.io";
            let headers = [("Host", "owner.shares.zrok.io")];
            let origin = [("Origin", issuer)];
            // Inject the same local challenge used by the real gateway.
            // No external DNS, provider, account, tunnel or TLS is contacted.
            let prove = |gateway: &RunningGateway, current: Arc<dyn Fn() -> bool + Send + Sync>| {
                assert!(current());
                let challenge = gateway.zrok_begin_proof().unwrap();
                assert_eq!(
                    local_get(gateway, &challenge.path)
                        .split_once("\r\n\r\n")
                        .unwrap()
                        .1,
                    challenge.response
                );
                gateway.zrok_complete_proof(true).unwrap();
                assert!(!gateway.zrok_ready());
                Ok(())
            };
            // This is the earlier v5.0.2 one-shot record format and OAuth flow
            // exercised through the compatibility path, not another executable.
            old.connect_with(issuer, "docs", || true, prove).unwrap();
            let pairing = old.arm_pairing().unwrap();
            let client = gw::TestClient::new(ZROK_LOOPBACK_PORT);
            let tokens = gw::authorize_and_exchange(
                &client,
                issuer,
                &pairing.client_id,
                &pairing.client_secret,
                &pairing.pin,
                "client_secret_basic",
                &headers,
                &origin,
            );
            let state_path = profile.0.join("gemini-zrok-native").join("pairing.json");
            let old_pairing = std::fs::read(&state_path).unwrap();
            assert!(old.shutdown());
            drop(old);
            drop(lease);
            let lease = Arc::new(ProfileLease::try_acquire(&profile.0).unwrap());
            let upgrade = owner(&profile.0, &lease, &settings);
            assert!(upgrade.restart_candidate().unwrap().is_none());
            assert_eq!(std::fs::read(&state_path).unwrap(), old_pairing);

            // A legacy one-shot approval cannot become a recurring one by
            // merely upgrading. The explicit Stop then Verify opt-in retains
            // the same OAuth record/verifier, without issuing a new PIN.
            upgrade.stop().unwrap();
            upgrade
                .connect_checked(issuer, "docs", true, Restart::Fresh, || true, prove)
                .unwrap();
            assert!(upgrade.status().resumable);
            assert_eq!(std::fs::read(&state_path).unwrap(), old_pairing);
            assert!(upgrade.shutdown());

            // Rewrite the same pairing as the earlier v1 single-account schema
            // and expire only the synthetic access token. Restart must migrate
            // it in memory without rewriting the file until a token changes.
            let legacy: serde_json::Value = serde_json::from_slice(&old_pairing).unwrap();
            let legacy_client = legacy["clients"][0].clone();
            let legacy_tokens = legacy["tokens"][0].clone();
            let expired = serde_json::json!({
                "version": 1,
                "issuer": legacy["issuer"],
                "routeKind": legacy["routeKind"],
                "grantScope": legacy["grantScope"],
                "redirect": legacy["redirect"],
                "pair": null,
                "client": {
                    "id": legacy_client["id"],
                    "secret": legacy_client["secret"],
                    "authMethod": legacy_client["authMethod"],
                    "manual": legacy_client["manual"],
                    "redirects": legacy_client["redirects"],
                },
                "code": null,
                "paired": true,
                "tokens": {
                    "access": legacy_tokens["access"],
                    "accessUntil": 1,
                    "refresh": legacy_tokens["refresh"],
                    "refreshUntil": legacy_tokens["refreshUntil"],
                },
            });
            let expired_bytes = serde_json::to_vec(&expired).unwrap();
            let area = Area::open(&profile.0, &lease, false).unwrap().unwrap();
            write_owner_zrok_state(&area.path().join("pairing.json"), &expired_bytes).unwrap();
            drop(area);
            drop(upgrade);
            drop(lease);

            let lease = Arc::new(ProfileLease::try_acquire(&profile.0).unwrap());
            let restarted = owner(&profile.0, &lease, &settings);
            let (route, snapshot) = restarted.restart_candidate().unwrap().unwrap();
            let saved_intent =
                std::fs::read(profile.0.join("gemini-zrok-native").join(INTENT)).unwrap();
            let mut attempts = 0;
            let mut waits = Vec::new();
            retry_startup(
                || {
                    attempts += 1;
                    let unavailable = attempts == 1;
                    restarted
                        .connect_checked(
                            route.canonical_issuer(),
                            route.selected_root(),
                            true,
                            Restart::Restore(snapshot.clone()),
                            || true,
                            |gateway, current| {
                                assert!(
                                    local_get(gateway, "/.well-known/oauth-authorization-server")
                                        .starts_with("HTTP/1.1 404")
                                );
                                if unavailable {
                                    return Err(Fault::Proof(HostedZrokProofError::Unreachable));
                                }
                                prove(gateway, current)
                            },
                        )
                        .map(|_| ())
                },
                |delay| {
                    waits.push(delay.as_secs());
                    assert!(!restarted.status().proof_ready);
                    assert_eq!(std::fs::read(&state_path).unwrap(), expired_bytes);
                    true // deterministic synthetic passage of the retry delay
                },
            )
            .unwrap();
            assert_eq!(attempts, 2);
            assert_eq!(waits, vec![RETRY_DELAYS_SECS[0]]);
            assert!(restarted.status().proof_ready && restarted.status().resumable);
            assert_eq!(std::fs::read(&state_path).unwrap(), expired_bytes);
            assert_eq!(
                std::fs::read(profile.0.join("gemini-zrok-native").join(INTENT)).unwrap(),
                saved_intent
            );

            // The old access token is now expired, but the original refresh
            // client and token recover real OAuth through the re-proven route.
            let client = gw::TestClient::new(ZROK_LOOPBACK_PORT);
            assert_eq!(
                client
                    .mcp(Some(&tokens.access), &gw::list_body(), &headers)
                    .status,
                401
            );
            let refreshed = gw::refresh(
                &client,
                &pairing.client_id,
                &pairing.client_secret,
                &tokens.refresh,
                "client_secret_basic",
                Some(&format!("{issuer}/mcp")),
                &headers,
            );
            assert_eq!(refreshed.status, 200);
            let response = refreshed.json();
            assert!(response["access_token"].as_str().is_some());
            assert_ne!(response["refresh_token"].as_str().unwrap(), tokens.refresh);
            assert!(restarted.status().resumable);
            let rotated = std::fs::read(&state_path).unwrap();
            let rotated_json: serde_json::Value = serde_json::from_slice(&rotated).unwrap();
            assert_eq!(rotated_json["version"], 2);
            assert_eq!(rotated_json["tokens"][0]["clientId"], pairing.client_id);

            // Explicit Stop, unlike Quit, suppresses the next startup and
            // preserves the latest rotated pairing instead of deleting it.
            restarted.stop().unwrap();
            assert_eq!(std::fs::read(&state_path).unwrap(), rotated);
            drop(restarted);
            drop(lease);
            let lease = Arc::new(ProfileLease::try_acquire(&profile.0).unwrap());
            let stopped = owner(&profile.0, &lease, &settings);
            assert!(stopped.restart_candidate().unwrap().is_none());
            stopped.schedule_startup_proof();
            assert!(stopped.inner.restart_cancel.lock().unwrap().is_none());
            assert!(!stopped.status().proof_ready);
            assert_eq!(std::fs::read(&state_path).unwrap(), rotated);
        }

        #[test]
        fn primary_selection_discloses_all_enabled_roots_and_never_widens_existing_consent() {
            let _guard = HOSTED_INGRESS_FIXTURE
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let profile = Scratch::new();
            let first = Scratch::new();
            let second = Scratch::new();
            let private = Scratch::new();
            let settings_one = settings(&profile.0, &first.0);
            let lease = Arc::new(ProfileLease::try_acquire(&profile.0).unwrap());
            let before = owner(&profile.0, &lease, &settings_one);
            let issuer = "https://owner.shares.zrok.io";
            assert_eq!(
                before.confirmation_scope(issuer, "docs").unwrap(),
                "/docs (shared + scoped command)"
            );
            before
                .connect_checked(
                    issuer,
                    "docs",
                    true,
                    Restart::Fresh,
                    || true,
                    |gateway, _| {
                        let challenge = gateway.zrok_begin_proof().unwrap();
                        assert_eq!(
                            local_get(gateway, &challenge.path)
                                .split_once("\r\n\r\n")
                                .unwrap()
                                .1,
                            challenge.response
                        );
                        gateway.zrok_complete_proof(true).unwrap();
                        Ok(())
                    },
                )
                .unwrap();
            let original = before.restart_candidate().unwrap().unwrap().1;
            let prior_digest = before.scope();
            assert!(before.shutdown());
            let json = serde_json::json!({"version":1, "read_only":false,
                "approved_roots":[
                    {"alias":"docs","path":first.0,"chatgpt":true},
                    {"alias":"more","path":second.0,"chatgpt":true},
                    {"alias":"private","path":private.0,"chatgpt":false}
                ],"connections":{"gemini_gateway":false,"tailscale":false,"zrok2":false,"openai_tunnel":false}});
            std::fs::write(
                profile.0.join("settings.json"),
                serde_json::to_vec(&json).unwrap(),
            )
            .unwrap();
            let changed = owner(&profile.0, &lease, &Settings::load(&profile.0).unwrap());
            assert_ne!(prior_digest, changed.scope());
            assert!(!changed.status().saved_ready);
            assert!(changed.restart_candidate().unwrap().is_none());
            assert_eq!(
                changed.confirmation_scope(issuer, "docs").unwrap(),
                "/docs (shared + scoped command), /more (shared + scoped command)"
            );
            assert!(changed.requested(issuer, "more").is_ok());
            assert!(matches!(
                changed.requested(issuer, "private"),
                Err(Fault::InvalidIssuerOrRoot)
            ));
            assert!(matches!(
                changed.connect_checked(
                    issuer,
                    "docs",
                    true,
                    Restart::Restore(original),
                    || true,
                    |_, _| panic!("no proof using old credentials for a broader scope")
                ),
                Err(Fault::ScopeChanged)
            ));
        }

        #[test]
        fn startup_skip_logs_route_missing_and_consent_off() {
            let _fixture = HOSTED_INGRESS_FIXTURE
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let profile = Scratch::new();
            let workspace = Scratch::new();
            let settings = settings(&profile.0, &workspace.0);
            let lease = Arc::new(ProfileLease::try_acquire(&profile.0).unwrap());
            let issuer = "https://owner.shares.zrok.io";
            let prove = |gateway: &RunningGateway, current: Arc<dyn Fn() -> bool + Send + Sync>| {
                assert!(current());
                let challenge = gateway.zrok_begin_proof().unwrap();
                assert_eq!(
                    local_get(gateway, &challenge.path)
                        .split_once("\r\n\r\n")
                        .unwrap()
                        .1,
                    challenge.response
                );
                gateway.zrok_complete_proof(true).unwrap();
                Ok(())
            };
            let fresh = owner(&profile.0, &lease, &settings);
            fresh.schedule_startup_proof_with(prove);
            let log = std::fs::read_to_string(profile.0.join("core.log")).unwrap();
            assert!(
                log.contains("zrok_startup_skipped reason=route_missing"),
                "{log}"
            );
            assert!(fresh.inner.restart_cancel.lock().unwrap().is_none());
            assert!(!fresh.shutdown());

            // A one-shot verification (no startup consent) must be skipped loudly.
            let one_shot = owner(&profile.0, &lease, &settings);
            one_shot
                .connect_with(issuer, "docs", || true, prove)
                .unwrap();
            assert!(one_shot.shutdown());
            let restarted = owner(&profile.0, &lease, &settings);
            restarted.schedule_startup_proof_with(prove);
            let log = std::fs::read_to_string(profile.0.join("core.log")).unwrap();
            assert!(
                log.contains("zrok_startup_skipped reason=consent_off"),
                "{log}"
            );
            assert!(restarted.inner.restart_cancel.lock().unwrap().is_none());
            let states = *restarted.inner.states.lock().unwrap();
            assert_eq!(
                states.zrok,
                ConnectionStatus::stopped("saved route is not running — verify again")
            );
            assert_eq!(states.gateway, ConnectionStatus::not_configured());
            assert!(!restarted.shutdown());
        }

        #[test]
        fn stop_retains_startup_consent_only_for_the_same_bound_route_and_scope() {
            let _fixture = HOSTED_INGRESS_FIXTURE
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let profile = Scratch::new();
            let workspace = Scratch::new();
            let extra = Scratch::new();
            let settings = settings(&profile.0, &workspace.0);
            let lease = Arc::new(ProfileLease::try_acquire(&profile.0).unwrap());
            let issuer = "https://owner.shares.zrok.io";
            let prove = |gateway: &RunningGateway, current: Arc<dyn Fn() -> bool + Send + Sync>| {
                assert!(current());
                let challenge = gateway.zrok_begin_proof().unwrap();
                assert_eq!(
                    local_get(gateway, &challenge.path)
                        .split_once("\r\n\r\n")
                        .unwrap()
                        .1,
                    challenge.response
                );
                gateway.zrok_complete_proof(true).unwrap();
                Ok(())
            };
            // One-shot verification never becomes startup consent, even after Stop.
            let one_shot = owner(&profile.0, &lease, &settings);
            one_shot
                .connect_checked(issuer, "docs", false, Restart::Fresh, || true, prove)
                .unwrap();
            assert!(!one_shot.status().startup_consent);
            one_shot.stop().unwrap();
            assert!(!one_shot.status().startup_consent);
            let area = Area::open(&profile.0, &lease, false).unwrap().unwrap();
            assert!(matches!(
                area.snapshot()
                    .unwrap()
                    .intent
                    .as_deref()
                    .map(parse_zrok_resume),
                Some(Ok(ZrokResumeIntent::Stopped))
            ));
            assert!(!one_shot.shutdown());
            drop(one_shot);

            // Explicit startup consent survives Stop for the same route/scope/caps,
            // but Stop still suppresses automatic startup.
            let opted_in = owner(&profile.0, &lease, &settings);
            opted_in
                .connect_checked(issuer, "docs", true, Restart::Fresh, || true, prove)
                .unwrap();
            assert!(opted_in.status().startup_approved && opted_in.status().startup_consent);
            opted_in.stop().unwrap();
            let stopped = opted_in.status();
            assert!(stopped.saved_route && !stopped.saved_ready);
            assert!(!stopped.startup_approved && stopped.startup_consent);
            let area = Area::open(&profile.0, &lease, false).unwrap().unwrap();
            assert!(matches!(
                area.snapshot()
                    .unwrap()
                    .intent
                    .as_deref()
                    .map(parse_zrok_resume),
                Some(Ok(ZrokResumeIntent::StoppedWithConsent(record))) if record.startup_proof()
            ));
            // Stop is idempotent for the retained consent.
            opted_in.stop().unwrap();
            assert!(opted_in.status().startup_consent);
            assert!(!opted_in.shutdown());
            drop(opted_in);

            let restarted = owner(&profile.0, &lease, &settings);
            assert!(restarted.status().startup_consent);
            assert!(restarted.restart_candidate().unwrap().is_none());
            restarted.schedule_startup_proof_with(prove);
            assert!(restarted.inner.restart_cancel.lock().unwrap().is_none());
            let log = std::fs::read_to_string(profile.0.join("core.log")).unwrap();
            assert!(log.contains("zrok_startup_skipped reason=stopped"), "{log}");
            // A later explicit Verify for the same route/scope/caps reuses the
            // retained consent and writes schema 2 active again.
            restarted
                .connect_checked(issuer, "docs", true, Restart::Fresh, || true, prove)
                .unwrap();
            assert!(restarted.status().startup_approved && restarted.status().startup_consent);
            let area = Area::open(&profile.0, &lease, false).unwrap().unwrap();
            assert!(matches!(
                area.snapshot()
                    .unwrap()
                    .intent
                    .as_deref()
                    .map(parse_zrok_resume),
                Some(Ok(ZrokResumeIntent::Active(record))) if record.startup_proof()
            ));
            restarted.stop().unwrap();
            assert!(restarted.status().startup_consent);
            assert!(!restarted.shutdown());
            drop(restarted);

            // A changed grant scope invalidates the retained consent: the owner
            // must explicitly opt in again for the new scope.
            let json = serde_json::json!({"version":1, "read_only":false,
                "approved_roots":[
                    {"alias":"docs","path":workspace.0,"chatgpt":true},
                    {"alias":"more","path":extra.0,"chatgpt":true}
                ],"connections":{"gemini_gateway":false,"tailscale":false,"zrok2":false,"openai_tunnel":false}});
            let settings_path = profile.0.join("settings.json");
            std::fs::write(&settings_path, serde_json::to_vec(&json).unwrap()).unwrap();
            std::fs::set_permissions(&settings_path, std::fs::Permissions::from_mode(0o600))
                .unwrap();
            let changed_settings = Settings::load(&profile.0).unwrap();
            let changed = owner(&profile.0, &lease, &changed_settings);
            assert!(!changed.status().startup_consent);
            assert!(changed.restart_candidate().unwrap().is_none());
            assert!(!changed.shutdown());
        }

        #[test]
        fn grant_change_rebinds_saved_resume_and_revokes_pairing() {
            use super::super::gateway_fixture as gw;
            let _fixture = HOSTED_INGRESS_FIXTURE
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let profile = Scratch::new();
            let workspace = Scratch::new();
            let extra = Scratch::new();
            let settings = settings(&profile.0, &workspace.0);
            let lease = Arc::new(ProfileLease::try_acquire(&profile.0).unwrap());
            let issuer = "https://owner.shares.zrok.io";
            let headers = [("Host", "owner.shares.zrok.io")];
            let origin = [("Origin", issuer)];
            let prove = |gateway: &RunningGateway, current: Arc<dyn Fn() -> bool + Send + Sync>| {
                assert!(current());
                let challenge = gateway.zrok_begin_proof().unwrap();
                assert_eq!(
                    local_get(gateway, &challenge.path)
                        .split_once("\r\n\r\n")
                        .unwrap()
                        .1,
                    challenge.response
                );
                gateway.zrok_complete_proof(true).unwrap();
                Ok(())
            };
            let before = owner(&profile.0, &lease, &settings);
            before
                .connect_checked(issuer, "docs", true, Restart::Fresh, || true, prove)
                .unwrap();
            let pairing = before.arm_pairing().unwrap();
            let client = gw::TestClient::new(ZROK_LOOPBACK_PORT);
            let tokens = gw::authorize_and_exchange(
                &client,
                issuer,
                &pairing.client_id,
                &pairing.client_secret,
                &pairing.pin,
                "client_secret_basic",
                &headers,
                &origin,
            );
            let old_scope = before.scope();
            let state_path = profile.0.join("gemini-zrok-native").join("pairing.json");
            assert!(
                std::fs::read_to_string(&state_path)
                    .unwrap()
                    .contains(&old_scope)
            );
            assert!(before.shutdown());
            drop(before);

            let json = serde_json::json!({"version":1, "read_only":false,
                "approved_roots":[
                    {"alias":"docs","path":workspace.0,"chatgpt":true},
                    {"alias":"more","path":extra.0,"chatgpt":true}
                ],"connections":{"gemini_gateway":false,"tailscale":false,"zrok2":false,"openai_tunnel":false}});
            let settings_path = profile.0.join("settings.json");
            std::fs::write(&settings_path, serde_json::to_vec(&json).unwrap()).unwrap();
            std::fs::set_permissions(&settings_path, std::fs::Permissions::from_mode(0o600))
                .unwrap();
            let changed_settings = Settings::load(&profile.0).unwrap();
            let changed = owner(&profile.0, &lease, &changed_settings);
            assert_ne!(old_scope, changed.scope());
            assert!(matches!(
                changed.startup_class().unwrap(),
                StartupClass::GrantChanged { .. }
            ));
            changed.schedule_startup_proof_with(prove);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !changed.status().proof_ready {
                assert!(
                    std::time::Instant::now() < deadline,
                    "grant-change rebind did not finish: {}",
                    std::fs::read_to_string(profile.0.join("core.log")).unwrap_or_default()
                );
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let status = changed.status();
            assert!(status.saved_ready && status.startup_approved && status.proof_ready);
            assert!(!status.resumable);
            let log = std::fs::read_to_string(profile.0.join("core.log")).unwrap();
            assert!(
                log.contains("zrok_startup_rebind reason=grant_changed"),
                "{log}"
            );
            assert!(
                log.contains("gemini_pairing_revoked reason=grant_changed"),
                "{log}"
            );
            let states = *changed.inner.states.lock().unwrap();
            assert_eq!(
                states.zrok,
                ConnectionStatus::running(
                    "hosted zrok route verified; OAuth authorization remains required"
                )
            );
            assert_eq!(
                states.gateway,
                ConnectionStatus::running(
                    "Gemini connector pairing was revoked because the Gemini grant changed — re-pair"
                )
            );
            let pairing_json: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
            assert_eq!(
                pairing_json["grantScope"],
                serde_json::json!(changed.scope())
            );
            assert!(pairing_json["clients"].is_null());
            assert!(pairing_json["tokens"].is_null());
            let client = gw::TestClient::new(ZROK_LOOPBACK_PORT);
            assert_eq!(
                client
                    .mcp(Some(&tokens.access), &gw::list_body(), &headers)
                    .status,
                401
            );
            assert!(changed.shutdown());
        }

        #[test]
        fn startup_backoff_has_a_finite_budget_and_never_retries_failed_authority() {
            let transient = Fault::Proof(HostedZrokProofError::Unreachable);
            let mut attempts = 0;
            let mut delays = Vec::new();
            assert_eq!(
                retry_startup(
                    || {
                        attempts += 1;
                        Err(transient)
                    },
                    |d| {
                        delays.push(d.as_secs());
                        true
                    }
                ),
                Err(transient)
            );
            assert_eq!(&delays[..RETRY_DELAYS_SECS.len()], RETRY_DELAYS_SECS);
            assert_eq!(
                delays.iter().sum::<u64>(),
                comgu_gemini_gateway::REFRESH_TTL_MS / 1000
            );
            assert!(
                delays[RETRY_DELAYS_SECS.len()..delays.len() - 1]
                    .iter()
                    .all(|&d| d == 3600)
            );
            assert_eq!(attempts, delays.len() + 1);
            assert_eq!(
                retry_startup(|| Err(transient), |_| false),
                Err(Fault::Closed)
            );
            let mut history = [Err(transient), Ok(())].into_iter();
            assert_eq!(retry_startup(|| history.next().unwrap(), |_| true), Ok(()));
            for permanent in [
                Fault::UnsafeState,
                Fault::ScopeChanged,
                Fault::Proof(HostedZrokProofError::WrongTarget),
                Fault::Proof(HostedZrokProofError::Cancelled),
                Fault::Proof(HostedZrokProofError::Tls),
            ] {
                assert_eq!(
                    retry_startup(|| Err(permanent), |_| panic!("must not wait")),
                    Err(permanent)
                );
            }
        }

        #[test]
        fn hosted_oauth_proxy_uses_same_explicit_full_desktop_scope() {
            use super::super::gateway_fixture as gw;
            use crate::{CoreRuntime, CoreRuntimeConfig, SettingsEdit, desktop_capabilities};
            use comgu_mcp_server::{BoxFuture, DesktopBackend, DesktopToolCall, ToolOutcome};
            use std::sync::{atomic::AtomicUsize, mpsc};
            use std::time::Duration;
            struct Pause {
                reached: mpsc::SyncSender<()>,
                inspect: mpsc::Receiver<()>,
                checked: mpsc::SyncSender<bool>,
                finish: mpsc::Receiver<()>,
            }
            struct Desktop {
                calls: Arc<AtomicUsize>,
                pause: Arc<Mutex<Option<Pause>>>,
            }
            impl DesktopBackend for Desktop {
                fn call<'a>(&'a self, request: DesktopToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
                    let authority = request.owner_authority.expect("OAuth-scoped authority");
                    let pause = self.pause.lock().unwrap().take();
                    let calls = self.calls.clone();
                    Box::pin(async move {
                        let allowed = tokio::task::spawn_blocking(move || {
                            if let Some(pause) = pause {
                                pause.reached.send(()).unwrap();
                                pause.inspect.recv_timeout(Duration::from_secs(5)).unwrap();
                                let current = authority().control;
                                pause.checked.send(current).unwrap();
                                pause.finish.recv_timeout(Duration::from_secs(5)).unwrap();
                                // Even restoring the synthetic publication gate
                                // cannot revive this admitted request.
                                current && authority().control
                            } else {
                                authority().control
                            }
                        })
                        .await
                        .unwrap_or(false);
                        if !allowed {
                            return ToolOutcome::error(
                                "TOOL_DISABLED: authenticated hosted route withdrawn",
                            );
                        }
                        calls.fetch_add(1, Ordering::SeqCst);
                        ToolOutcome::text("hosted synthetic foreground action")
                    })
                }
            }
            let _fixture = HOSTED_INGRESS_FIXTURE
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let profile = Scratch::new();
            let workspace = Scratch::new();
            settings(&profile.0, &workspace.0);
            let calls = Arc::new(AtomicUsize::new(0));
            let pause = Arc::new(Mutex::new(None));
            let runtime = CoreRuntime::start(
                CoreRuntimeConfig::new(&profile.0)
                    .with_capabilities(desktop_capabilities())
                    .with_desktop_backend(Arc::new(Desktop {
                        calls: calls.clone(),
                        pause: pause.clone(),
                    })),
                ProfileLease::try_acquire(&profile.0).unwrap(),
            )
            .unwrap();
            let host = runtime.hosted_zrok_owner().expect("owner hosted lane");
            let issuer = "https://owner.shares.zrok.io";
            // Local synthetic ingress proof only; never contact zrok or DNS/TLS.
            host.connect_with(
                issuer,
                "docs",
                || true,
                |gateway, current| {
                    assert!(current());
                    let proof = gateway.zrok_begin_proof().unwrap();
                    assert_eq!(
                        local_get(gateway, &proof.path)
                            .split_once("\r\n\r\n")
                            .unwrap()
                            .1,
                        proof.response
                    );
                    gateway.zrok_complete_proof(true).unwrap();
                    Ok(())
                },
            )
            .unwrap();
            let pairing = host.arm_pairing().unwrap();
            let port = host
                .inner
                .slot
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .gateway
                .port();
            let client = gw::TestClient::new(port);
            let headers = [("Host", "owner.shares.zrok.io")];
            let origin = [("Origin", issuer)];
            let tokens = gw::authorize_and_exchange(
                &client,
                issuer,
                &pairing.client_id,
                &pairing.client_secret,
                &pairing.pin,
                "client_secret_basic",
                &headers,
                &origin,
            );
            let list = client
                .mcp(Some(&tokens.access), &gw::list_body(), &headers)
                .rpc();
            let names: Vec<_> = list["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|tool| tool["name"].as_str().unwrap())
                .collect();
            assert_eq!(
                names,
                [
                    "read",
                    "view_image",
                    "apply_patch",
                    "exec_command",
                    "write_stdin",
                    "observe",
                    "computer"
                ]
            );
            let call = gw::call_body(
                serde_json::json!(19),
                "computer",
                serde_json::json!({"actions":[{"type":"focus","window":101}]}),
            );
            let result = client.mcp(Some(&tokens.access), &call, &headers).rpc();
            assert_eq!(
                result["result"]["content"][0]["text"],
                "hosted synthetic foreground action"
            );
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            // Stop first flips publication=false, before persisting intent
            // and shutting the listener. Pause an admitted foreground action
            // at that precise synthetic boundary with the owner/token still
            // valid and listener still running. No input or result may escape.
            let publication = host
                .inner
                .slot
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .publish
                .clone();
            let (reached_tx, reached_rx) = mpsc::sync_channel(1);
            let (inspect_tx, inspect_rx) = mpsc::sync_channel(1);
            let (checked_tx, checked_rx) = mpsc::sync_channel(1);
            let (finish_tx, finish_rx) = mpsc::sync_channel(1);
            *pause.lock().unwrap() = Some(Pause {
                reached: reached_tx,
                inspect: inspect_rx,
                checked: checked_tx,
                finish: finish_rx,
            });
            let queued_token = tokens.access.clone();
            let queued_call = call.clone();
            let queued = std::thread::spawn(move || {
                gw::TestClient::new(port).mcp(
                    Some(&queued_token),
                    &queued_call,
                    &[("Host", "owner.shares.zrok.io")],
                )
            });
            reached_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("backend admitted request");
            publication.store(false, Ordering::Release);
            assert!(
                host.inner
                    .slot
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .gateway
                    .status()
                    .unwrap()
                    .listening
            );
            inspect_tx.send(()).unwrap();
            assert!(!checked_rx.recv_timeout(Duration::from_secs(5)).unwrap());
            // Local synthetic fixture only: restore gate to exercise sticky
            // retirement and continue the already existing revoke tests.
            publication.store(true, Ordering::Release);
            finish_tx.send(()).unwrap();
            let withheld = queued.join().unwrap().rpc();
            assert_eq!(withheld["result"]["isError"], true);
            assert!(
                !withheld
                    .to_string()
                    .contains("hosted synthetic foreground action")
            );
            // The queued action rechecked the revoked publication before it
            // could execute; only the result is withheld.
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            // Explicit OAuth disconnect retires the proof even while ingress
            // is still published. The later owner opt-out also hides the
            // entire old public route before OAuth can run.
            host.inner
                .slot
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .gateway
                .revoke()
                .unwrap();
            assert_eq!(
                client.mcp(Some(&tokens.access), &call, &headers).status,
                401
            );
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            let renewed = host.arm_pairing().unwrap();
            let tokens = gw::authorize_and_exchange(
                &client,
                issuer,
                &renewed.client_id,
                &renewed.client_secret,
                &renewed.pin,
                "client_secret_basic",
                &headers,
                &origin,
            );
            Settings::edit(
                &profile.0,
                SettingsEdit::Permission {
                    name: "desktop".into(),
                    enabled: false,
                },
            )
            .unwrap();
            let refused = client.mcp(Some(&tokens.access), &call, &headers).status;
            assert!(matches!(refused, 401 | 404), "{refused}");
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert!(runtime.shutdown().completed());
        }

        #[test]
        fn connections_snapshot_is_pure_and_hosted_observer_refreshes_retirement() {
            use crate::{ConnectionState, CoreRuntime, CoreRuntimeConfig, SettingsEdit};
            use std::time::{Duration, Instant};
            let _fixture = HOSTED_INGRESS_FIXTURE
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let profile = Scratch::new();
            let workspace = Scratch::new();
            settings(&profile.0, &workspace.0);
            let runtime = CoreRuntime::start(
                CoreRuntimeConfig::new(&profile.0),
                ProfileLease::try_acquire(&profile.0).unwrap(),
            )
            .unwrap();
            let host = runtime.hosted_zrok_owner().expect("owner hosted route");
            let issuer = "https://owner.shares.zrok.io";
            host.connect_with(
                issuer,
                "docs",
                || true,
                |gateway, current| {
                    assert!(current());
                    let proof = gateway.zrok_begin_proof().unwrap();
                    assert_eq!(
                        local_get(gateway, &proof.path)
                            .split_once("\r\n\r\n")
                            .unwrap()
                            .1,
                        proof.response
                    );
                    gateway.zrok_complete_proof(true).unwrap();
                    Ok(())
                },
            )
            .unwrap();
            let handle = runtime.connections_handle();
            assert_eq!(handle.state().gateway.state, ConnectionState::Running);
            // Deterministically pause the observer so getter/query side effects
            // cannot be confused with an already scheduled observation tick.
            let observer = host
                .inner
                .slot
                .lock()
                .unwrap()
                .as_mut()
                .unwrap()
                .observer
                .take()
                .expect("one active observer");
            drop(observer);
            Settings::edit(
                &profile.0,
                SettingsEdit::Share {
                    alias: "docs".into(),
                    chatgpt: false,
                },
            )
            .unwrap();
            assert!(
                !host.status().proof_ready,
                "explicit detailed query sees real revocation"
            );
            for _ in 0..100 {
                assert_eq!(
                    handle.state().gateway.state,
                    ConnectionState::Running,
                    "cheap snapshot must not perform a status refresh or mutate/log on a getter"
                );
            }
            {
                let mut slot = host.inner.slot.lock().unwrap();
                let session = slot.as_mut().unwrap();
                let authority = session.gateway.zrok_forward_authority().unwrap();
                session.observer =
                    StatusObserver::start(&host.inner, session.publish.clone(), authority);
                assert!(session.observer.is_some());
            }
            let deadline = Instant::now() + OBSERVATION_INTERVAL + Duration::from_secs(2);
            while handle.state().gateway.state == ConnectionState::Running
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(handle.state().gateway.state, ConnectionState::Refused);
            assert_eq!(handle.state().zrok.state, ConnectionState::Refused);
            assert!(runtime.shutdown().completed());
        }

        #[test]
        fn unqualified_state_directory_or_file_is_refused_without_following_or_changes() {
            let profile = Scratch::new();
            let workspace = Scratch::new();
            let lease = Arc::new(ProfileLease::try_acquire(&profile.0).unwrap());
            let outside = workspace.0.join("untouched");
            std::fs::write(&outside, b"sentinel").unwrap();
            let state = profile.0.join("gemini-zrok-native");
            symlink(&workspace.0, &state).unwrap();
            assert!(Area::open(&profile.0, &lease, true).is_err());
            assert_eq!(std::fs::read(&outside).unwrap(), b"sentinel");
            std::fs::remove_file(&state).unwrap();
            let area = Area::open(&profile.0, &lease, true).unwrap().unwrap();
            symlink(&outside, state.join(ROUTE)).unwrap();
            assert!(area.snapshot().is_err());
            assert!(area.stop_intent().is_err());
            assert_eq!(std::fs::read(&outside).unwrap(), b"sentinel");
        }
    }
}

#[cfg(any(target_os = "linux", windows))]
pub use platform::HostedZrokOwner;

// Platforms without a qualified native owner record store remain unavailable.
#[cfg(not(any(target_os = "linux", windows)))]
#[derive(Clone)]
pub struct HostedZrokOwner {
    _private: (),
}
#[cfg(not(any(target_os = "linux", windows)))]
impl HostedZrokOwner {
    pub fn same_instance(&self, _: &Self) -> bool {
        false
    }
    pub fn status(&self) -> HostedZrokStatus {
        HostedZrokStatus::default()
    }
    pub fn confirmation_scope(&self, _: &str, _: &str) -> Result<String, HostedZrokOwnerError> {
        Err(HostedZrokOwnerError::Unavailable)
    }
    pub fn connect_with_startup_proof(
        &self,
        _: &str,
        _: &str,
        _: bool,
        _: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Result<HostedZrokConnection, HostedZrokOwnerError> {
        Err(HostedZrokOwnerError::Unavailable)
    }
    pub fn validate_request(&self, _: &str, _: &str) -> Result<(), HostedZrokOwnerError> {
        Err(HostedZrokOwnerError::Unavailable)
    }
    pub fn connect(
        &self,
        _: &str,
        _: &str,
        _: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Result<HostedZrokConnection, HostedZrokOwnerError> {
        Err(HostedZrokOwnerError::Unavailable)
    }
    pub fn connection_details(&self) -> Result<HostedZrokConnection, HostedZrokOwnerError> {
        Err(HostedZrokOwnerError::Unavailable)
    }
    pub fn arm_pairing(&self) -> Result<HostedZrokPairing, HostedZrokOwnerError> {
        Err(HostedZrokOwnerError::Unavailable)
    }
    pub fn accounts(
        &self,
    ) -> Result<Vec<comgu_gemini_gateway::PairedAccount>, HostedZrokOwnerError> {
        Err(HostedZrokOwnerError::Unavailable)
    }
    pub fn revoke_account(&self, _: &str) -> Result<bool, HostedZrokOwnerError> {
        Err(HostedZrokOwnerError::Unavailable)
    }
    pub fn revoke_client(&self, _: &str) -> Result<bool, HostedZrokOwnerError> {
        Err(HostedZrokOwnerError::Unavailable)
    }
    pub fn stop(&self) -> Result<(), HostedZrokOwnerError> {
        Err(HostedZrokOwnerError::Unavailable)
    }
    pub(crate) fn shutdown(&self) -> bool {
        false
    }
}
