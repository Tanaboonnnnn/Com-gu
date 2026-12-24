//! Linux-only existing-directory admission for an already leased native owner.
//! For a trusted, off-UI lifecycle coordinator only. This is not profile
//! selection, setup, storage readiness, or a production launch entry point.

use crate::{DrainingStatusHost, HostError, MAX_HEALTH_WAIT, MailboxCapacity, StatusHost};
use comgu_profile::{NativeStateDir, NativeStateDirError, ProfileLease};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::time::Duration;

/// One observation made under an already held lease, not a readiness signal.
/// Missing is not permission to initialize state; refusal never falls back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExistingStateAdmission {
    ExistingDirectoryAdmitted,
    Missing,
    PermissionDenied,
    Unsafe,
    Unsupported,
    Unavailable,
}

/// Owns the only startup observation and the only path either to an admitted
/// host or to cleanup. Never hold or drop it on a UI or async executor thread:
/// dropping it closes admission and joins the worker, which may still be in
/// a filesystem call. Wait bounds only observation, not cleanup.
///
/// ```compile_fail
/// use comgu_runtime_owner::prepared_state::PendingExistingStateHost;
/// fn no_status_before_admission(pending: PendingExistingStateHost) {
///     let _ = pending.try_health();
/// }
/// ```
#[must_use = "wait or cancel off UI; dropping also joins"]
pub struct PendingExistingStateHost {
    observation: Receiver<ExistingStateAdmission>,
    host: StatusHost,
}

/// No mailbox access. Retains the join responsibility on every failed wait,
/// including a lost observation. Dropping joins and can block.
#[must_use = "take and join the drainer off UI; dropping also joins"]
pub struct UnstartedExistingStateHost {
    admission: Result<ExistingStateAdmission, HostError>,
    draining: DrainingStatusHost,
}

impl StatusHost {
    /// Starts the internal worker and attempts existing-directory admission
    /// under the supplied lease. It creates no directory and opens no SQLite
    /// state. The lease was authorized and acquired by a separate trusted
    /// caller. Neither a profile path nor an FD is returned.
    pub fn prepare_existing_state(
        lease: ProfileLease,
        capacity: MailboxCapacity,
    ) -> Result<PendingExistingStateHost, HostError> {
        let (ack, observation) = mpsc::sync_channel(1);
        let host = Self::spawn_worker(
            lease,
            capacity,
            None,
            Some(ack),
            #[cfg(test)]
            None,
        )?;
        Ok(PendingExistingStateHost { observation, host })
    }
}

impl PendingExistingStateHost {
    /// A single bounded observation, run off UI. Success confirms only that
    /// an existing directory was admitted. Even then health still reports
    /// storage NotOpened. Timeout or disconnect returns custody of cleanup
    /// without making any claim that the worker has stopped.
    pub fn wait(self, timeout: Duration) -> Result<StatusHost, UnstartedExistingStateHost> {
        let admission = if timeout.is_zero() || timeout > MAX_HEALTH_WAIT {
            Err(HostError::InvalidTimeout)
        } else {
            self.observation
                .recv_timeout(timeout)
                .map_err(|error| match error {
                    RecvTimeoutError::Timeout => HostError::TimedOut,
                    RecvTimeoutError::Disconnected => HostError::Closed,
                })
        };
        match admission {
            Ok(ExistingStateAdmission::ExistingDirectoryAdmitted) => Ok(self.host),
            admission => Err(UnstartedExistingStateHost {
                admission,
                draining: self.cancel(),
            }),
        }
    }

    /// Refuse host activation even if an observation has already arrived. A
    /// filesystem call may still finish; join separately off UI. No detached
    /// task or implicit retry is started.
    pub fn cancel(self) -> DrainingStatusHost {
        drop(self.observation);
        self.host.begin_shutdown()
    }
}

impl UnstartedExistingStateHost {
    /// Retains the distinction between a worker's directory refusal and an
    /// observer error. Only the drainer can complete orderly cleanup.
    pub fn into_parts(
        self,
    ) -> (
        Result<ExistingStateAdmission, HostError>,
        DrainingStatusHost,
    ) {
        (self.admission, self.draining)
    }
}

pub(super) type AdmissionSender = SyncSender<ExistingStateAdmission>;

pub(super) enum MailboxPreparation<'lease> {
    LeaseOnly,
    Existing { _directory: NativeStateDir<'lease> },
    Refused,
}

pub(super) fn prepare_mailbox(
    owner: &ProfileLease,
    ack: Option<AdmissionSender>,
) -> MailboxPreparation<'_> {
    let Some(ack) = ack else {
        return MailboxPreparation::LeaseOnly;
    };

    let (admission, directory) = match owner.open_existing_native_state() {
        Ok(Some(directory)) => (
            ExistingStateAdmission::ExistingDirectoryAdmitted,
            Some(directory),
        ),
        Ok(None) => (ExistingStateAdmission::Missing, None),
        Err(error) => (refusal(error), None),
    };
    // The caller cannot access the mailbox while observing. If the observer
    // was dropped, don't serve. A later cancel closes the sole mailbox sender.
    if ack.try_send(admission).is_err() {
        return MailboxPreparation::Refused;
    }
    match directory {
        Some(directory) => MailboxPreparation::Existing {
            _directory: directory,
        },
        None => MailboxPreparation::Refused,
    }
}

fn refusal(error: NativeStateDirError) -> ExistingStateAdmission {
    match error {
        NativeStateDirError::PermissionDenied => ExistingStateAdmission::PermissionDenied,
        NativeStateDirError::Unsafe => ExistingStateAdmission::Unsafe,
        NativeStateDirError::Unsupported => ExistingStateAdmission::Unsupported,
        NativeStateDirError::Unavailable => ExistingStateAdmission::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LEASE_ONLY_HEALTH, tests::temp_profile};
    use comgu_profile::LeaseError;
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::path::Path;

    const STATE_DIRECTORY: &str = "native-state-v5";
    const WAIT: Duration = Duration::from_secs(3);

    fn start(profile: &Path) -> PendingExistingStateHost {
        StatusHost::prepare_existing_state(
            ProfileLease::try_acquire(profile).unwrap(),
            MailboxCapacity::new(2).unwrap(),
        )
        .unwrap()
    }

    fn busy(profile: &Path) {
        assert_eq!(
            ProfileLease::try_acquire(profile).unwrap_err(),
            LeaseError::Busy
        );
    }

    fn still_leased_until_join(profile: &Path, draining: DrainingStatusHost) {
        busy(profile);
        draining.join().unwrap();
        assert!(ProfileLease::try_acquire(profile).is_ok());
    }

    fn existing(profile: &Path) {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(profile.join(STATE_DIRECTORY))
            .unwrap();
        fs::set_permissions(
            profile.join(STATE_DIRECTORY),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
    }

    fn check_refusal(
        profile: &Path,
        pending: PendingExistingStateHost,
        timeout: Duration,
        expected: Result<ExistingStateAdmission, HostError>,
    ) {
        let Err(refused) = pending.wait(timeout) else {
            panic!("no status host may escape a refused observation");
        };
        let (admission, draining) = refused.into_parts();
        assert_eq!(admission, expected);
        still_leased_until_join(profile, draining);
    }

    #[test]
    #[ignore = "synthetic ProfileLease fixture: provide private COMGU_RUNTIME_OWNER_FIXTURE_ROOT and run --ignored"]
    fn admitted_existing_state_drains_real_status_mailbox_before_releasing_lease() {
        let profile = temp_profile();
        existing(&profile);
        let pending = start(&profile);
        busy(&profile);
        let Ok(host) = pending.wait(WAIT) else {
            panic!("qualified synthetic directory was not admitted");
        };
        let first = host.try_health().unwrap();
        let second = host.try_health().unwrap();
        let draining = host.begin_shutdown();
        assert_eq!(first.wait(WAIT), Ok(LEASE_ONLY_HEALTH));
        assert_eq!(second.wait(WAIT), Ok(LEASE_ONLY_HEALTH));
        still_leased_until_join(&profile, draining);
        assert!(
            fs::read_dir(profile.join(STATE_DIRECTORY))
                .unwrap()
                .next()
                .is_none()
        );
    }

    #[test]
    #[ignore = "synthetic ProfileLease fixture: provide private COMGU_RUNTIME_OWNER_FIXTURE_ROOT and run --ignored"]
    fn missing_state_is_not_created_and_cannot_activate_host() {
        let profile = temp_profile();
        check_refusal(
            &profile,
            start(&profile),
            WAIT,
            Ok(ExistingStateAdmission::Missing),
        );
        assert!(!profile.join(STATE_DIRECTORY).exists());
    }

    #[test]
    #[ignore = "synthetic ProfileLease fixture: provide private COMGU_RUNTIME_OWNER_FIXTURE_ROOT and run --ignored"]
    fn present_unsafe_state_is_not_missing_and_cannot_activate_host() {
        let profile = temp_profile();
        existing(&profile);
        let state = profile.join(STATE_DIRECTORY);
        fs::set_permissions(&state, fs::Permissions::from_mode(0o750)).unwrap();
        check_refusal(
            &profile,
            start(&profile),
            WAIT,
            Ok(ExistingStateAdmission::Unsafe),
        );
        let legacy = StatusHost::start(
            ProfileLease::try_acquire(&profile).unwrap(),
            MailboxCapacity::new(1).unwrap(),
        )
        .unwrap();
        assert_eq!(
            legacy.try_health().unwrap().wait(WAIT),
            Ok(LEASE_ONLY_HEALTH)
        );
        legacy.shutdown().unwrap();
        assert_eq!(
            fs::metadata(&state).unwrap().permissions().mode() & 0o7777,
            0o750
        );
    }

    // Isolate observation timing without a blocking syscall or worker hook.
    fn hold_observation(profile: &Path) -> (AdmissionSender, PendingExistingStateHost) {
        let (held_ack, observation) = mpsc::sync_channel(1);
        let host = StatusHost::start(
            ProfileLease::try_acquire(profile).unwrap(),
            MailboxCapacity::new(1).unwrap(),
        )
        .unwrap();
        (held_ack, PendingExistingStateHost { observation, host })
    }

    #[test]
    #[ignore = "synthetic ProfileLease fixture: provide private COMGU_RUNTIME_OWNER_FIXTURE_ROOT and run --ignored"]
    fn timeout_returns_a_drainer_while_an_ack_is_still_outstanding() {
        let profile = temp_profile();
        let (held_ack, pending) = hold_observation(&profile);
        check_refusal(
            &profile,
            pending,
            Duration::from_millis(1),
            Err(HostError::TimedOut),
        );
        assert!(
            held_ack
                .try_send(ExistingStateAdmission::ExistingDirectoryAdmitted)
                .is_err()
        );
    }

    #[test]
    #[ignore = "synthetic ProfileLease fixture: provide private COMGU_RUNTIME_OWNER_FIXTURE_ROOT and run --ignored"]
    fn cancellation_and_abandonment_never_activate_an_admitted_directory() {
        let profile = temp_profile();
        existing(&profile);
        let pending = start(&profile);
        assert_eq!(
            pending.observation.recv_timeout(WAIT),
            Ok(ExistingStateAdmission::ExistingDirectoryAdmitted)
        );
        still_leased_until_join(&profile, pending.cancel());

        let (held_ack, pending) = hold_observation(&profile);
        still_leased_until_join(&profile, pending.cancel());
        assert!(
            held_ack
                .try_send(ExistingStateAdmission::ExistingDirectoryAdmitted)
                .is_err()
        );

        let pending = start(&profile);
        busy(&profile);
        drop(pending);
        assert!(ProfileLease::try_acquire(&profile).is_ok());
    }

    #[test]
    fn directory_errors_remain_separate_without_forcing_host_conditions() {
        assert_eq!(
            refusal(NativeStateDirError::PermissionDenied),
            ExistingStateAdmission::PermissionDenied
        );
        assert_eq!(
            refusal(NativeStateDirError::Unsafe),
            ExistingStateAdmission::Unsafe
        );
        assert_eq!(
            refusal(NativeStateDirError::Unsupported),
            ExistingStateAdmission::Unsupported
        );
        assert_eq!(
            refusal(NativeStateDirError::Unavailable),
            ExistingStateAdmission::Unavailable
        );
    }
}
