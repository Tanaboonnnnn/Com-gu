//! Private fixed-record adapter for a held Tailscale owner. No arbitrary path,
//! filesystem fallback, or access to zrok pairing state is possible.
use comgu_gemini_gateway::{HostedOwnerRecord, HostedOwnerRecords, StateError};
use comgu_profile::ProfileLease;
use std::{
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};

pub(crate) struct TailscaleOwnerRecords {
    profile: PathBuf,
    lease: Weak<ProfileLease>,
    gate: Mutex<()>,
    #[cfg(target_os = "linux")]
    directory: rustix::fd::OwnedFd,
    #[cfg(windows)]
    native: comgu_profile::HeldTailscaleRecordStore,
}

impl fmt::Debug for TailscaleOwnerRecords {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TailscaleOwnerRecords")
            .finish_non_exhaustive()
    }
}

impl TailscaleOwnerRecords {
    pub(crate) fn open(profile: &Path, lease: &Arc<ProfileLease>) -> Result<Self, StateError> {
        let store = Self {
            profile: profile.to_owned(),
            lease: Arc::downgrade(lease),
            gate: Mutex::new(()),
            #[cfg(target_os = "linux")]
            directory: lease
                .open_tailscale_owner_dir(true)
                .map_err(|_| StateError::Io)?
                .ok_or(StateError::Io)?,
            #[cfg(windows)]
            native: lease
                .hosted_tailscale_records()
                .map_err(|_| StateError::Io)?,
        };
        if !store.current() {
            return Err(StateError::Io);
        }
        Ok(store)
    }

    /// Read-only open for startup diagnostics. Never creates the private
    /// owner directory when the owner has no saved Tailscale state.
    pub(crate) fn open_existing(
        profile: &Path,
        lease: &Arc<ProfileLease>,
    ) -> Result<Option<Self>, StateError> {
        #[cfg(target_os = "linux")]
        let directory = lease
            .open_tailscale_owner_dir(false)
            .map_err(|_| StateError::Io)?;
        #[cfg(target_os = "linux")]
        let Some(directory) = directory else {
            return Ok(None);
        };
        #[cfg(windows)]
        let native = lease
            .hosted_tailscale_records()
            .map_err(|_| StateError::Io)?;
        let store = Self {
            profile: profile.to_owned(),
            lease: Arc::downgrade(lease),
            gate: Mutex::new(()),
            #[cfg(target_os = "linux")]
            directory,
            #[cfg(windows)]
            native,
        };
        if !store.current() {
            return Err(StateError::Io);
        }
        Ok(Some(store))
    }

    pub(crate) fn current(&self) -> bool {
        let Some(lease) = self.lease.upgrade() else {
            return false;
        };
        #[cfg(target_os = "linux")]
        {
            if !lease.owns_zrok_profile(&self.profile) {
                return false;
            }
            let Ok(Some(named)) = lease.open_tailscale_owner_dir(false) else {
                return false;
            };
            let (Ok(a), Ok(b)) = (rustix::fs::fstat(&self.directory), rustix::fs::fstat(named))
            else {
                return false;
            };
            (a.st_dev, a.st_ino) == (b.st_dev, b.st_ino)
        }
        #[cfg(windows)]
        {
            let _lease = lease;
            self.native.owns_profile(&self.profile) && self.native.available()
        }
    }

    fn read_locked(&self, record: HostedOwnerRecord) -> Result<Option<Vec<u8>>, StateError> {
        if !self.current() {
            return Err(StateError::Io);
        }
        #[cfg(target_os = "linux")]
        let result = comgu_gemini_gateway::read_tailscale_record(&self.directory, record)?;
        #[cfg(windows)]
        let result = self
            .native
            .read(native(record))
            .map_err(|_| StateError::Io)?;
        if !self.current() {
            return Err(StateError::Io);
        }
        Ok(result)
    }

    fn replace_locked(
        &self,
        record: HostedOwnerRecord,
        before: Option<&[u8]>,
        after: &[u8],
    ) -> Result<(), StateError> {
        if !self.current() {
            return Err(StateError::Io);
        }
        #[cfg(target_os = "linux")]
        comgu_gemini_gateway::replace_tailscale_record(&self.directory, record, before, after)?;
        #[cfg(windows)]
        self.native
            .write(native(record), before, after)
            .map_err(|_| StateError::Io)?;
        if !self.current() {
            return Err(StateError::Io);
        }
        Ok(())
    }
}

#[cfg(windows)]
fn native(record: HostedOwnerRecord) -> comgu_profile::HostedTailscaleRecord {
    use comgu_profile::HostedTailscaleRecord as Tail;
    match record {
        HostedOwnerRecord::Pairing => Tail::Pairing,
        HostedOwnerRecord::Route => Tail::Route,
        HostedOwnerRecord::Resume => Tail::Resume,
        HostedOwnerRecord::Log => Tail::Log,
    }
}

impl HostedOwnerRecords for TailscaleOwnerRecords {
    fn read(&self, record: HostedOwnerRecord) -> Result<Option<Vec<u8>>, StateError> {
        let _gate = self.gate.lock().map_err(|_| StateError::Io)?;
        self.read_locked(record)
    }

    fn replace(&self, record: HostedOwnerRecord, bytes: &[u8]) -> Result<(), StateError> {
        let _gate = self.gate.lock().map_err(|_| StateError::Io)?;
        let prior = self.read_locked(record)?;
        self.replace_locked(record, prior.as_deref(), bytes)
    }

    fn replace_if(
        &self,
        record: HostedOwnerRecord,
        before: Option<&[u8]>,
        after: &[u8],
    ) -> Result<(), StateError> {
        let _gate = self.gate.lock().map_err(|_| StateError::Io)?;
        self.replace_locked(record, before, after)
    }

    fn append_log(&self, line: &[u8]) -> Result<(), StateError> {
        let _gate = self.gate.lock().map_err(|_| StateError::Io)?;
        let record = HostedOwnerRecord::Log;
        const LIMIT: usize = 16_384;
        if line.is_empty() || line.len() > LIMIT {
            return Err(StateError::TooLarge);
        }
        let prior = self.read_locked(record)?;
        let mut next = prior
            .as_deref()
            .filter(|old| old.len() + line.len() <= LIMIT)
            .unwrap_or_default()
            .to_vec();
        next.extend_from_slice(line);
        self.replace_locked(record, prior.as_deref(), &next)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn retained_tailscale_records_do_not_open_zrok_namespace_or_outlive_owner() {
        let mut nonce = [0u8; 16];
        comgu_gemini_gateway::crypto::random_bytes(&mut nonce).unwrap();
        let path = std::env::temp_dir().join(format!(
            "comgu-tail-record-test-{}",
            comgu_gemini_gateway::crypto::hex(&nonce)
        ));
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let root = path.canonicalize().unwrap();
        let lease = Arc::new(ProfileLease::try_acquire(&root).unwrap());
        let zrok = root.join("gemini-zrok-native");
        fs::create_dir(&zrok).unwrap();
        fs::set_permissions(&zrok, fs::Permissions::from_mode(0o700)).unwrap();
        let sentinel = zrok.join("pairing.json");
        fs::write(&sentinel, b"untouched").unwrap();
        let records = TailscaleOwnerRecords::open(&root, &lease).unwrap();
        let name = HostedOwnerRecord::Pairing;
        records.replace_if(name, None, b"first").unwrap();
        assert!(records.replace_if(name, None, b"bad").is_err());
        records.replace_if(name, Some(b"first"), b"second").unwrap();
        assert_eq!(records.read(name).unwrap().unwrap(), b"second");
        assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");
        drop(lease);
        assert!(records.read(name).is_err());
        fs::remove_dir_all(&path).unwrap();
    }
}
