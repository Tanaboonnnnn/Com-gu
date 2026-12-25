//! Bounded `handshake-status.ndjson` diagnostics.
//!
//! One JSON object per line with a UTC timestamp, phase and allowlisted
//! booleans/reason labels. Callers never pass token values, client secrets,
//! PINs or digests here; rejection reasons are fixed strings.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

pub const HANDSHAKE_LOG_MAX_BYTES: u64 = 16_384;

#[derive(Clone, Debug)]
pub struct HandshakeLog {
    path: PathBuf,
    owner_private: bool,
    owner_records: Option<std::sync::Arc<dyn crate::HostedOwnerRecords>>,
}

impl HandshakeLog {
    #[must_use]
    pub fn new(state_dir: &Path) -> Self {
        Self {
            path: state_dir.join("handshake-status.ndjson"),
            owner_private: false,
            owner_records: None,
        }
    }

    pub(crate) fn with_owner_private(mut self) -> Self {
        self.owner_private = true;
        self
    }

    pub(crate) fn with_owner_records(
        mut self,
        records: std::sync::Arc<dyn crate::HostedOwnerRecords>,
    ) -> Self {
        self.owner_private = true;
        self.path
            .set_file_name(crate::HostedOwnerRecord::Log.private_file_name());
        self.owner_records = Some(records);
        self
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends one event. Truncates the file first when it exceeds the bound.
    pub fn record(&self, phase: &str, fields: &[(&str, Value)]) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        let mut map = Map::new();
        map.insert("time".to_owned(), Value::String(format_utc(now)));
        map.insert("phase".to_owned(), Value::String(phase.to_owned()));
        for (key, value) in fields {
            map.insert((*key).to_owned(), value.clone());
        }
        let Ok(mut line) = serde_json::to_string(&Value::Object(map)) else {
            return;
        };
        line.push('\n');
        if let Some(records) = &self.owner_records {
            if line.len() as u64 <= HANDSHAKE_LOG_MAX_BYTES {
                let _ = records.append_log(line.as_bytes());
            }
            return;
        }
        if self.owner_private {
            let _ =
                crate::owned_state::append(&self.path, line.as_bytes(), HANDSHAKE_LOG_MAX_BYTES);
            return;
        }
        if let Ok(metadata) = fs::metadata(&self.path) {
            if metadata.len() > HANDSHAKE_LOG_MAX_BYTES {
                let _ = OpenOptions::new()
                    .write(true)
                    .truncate(true)
                    .open(&self.path);
            }
        }
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        if let Ok(mut file) = options.open(&self.path) {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

/// Formats Unix milliseconds as `YYYY-MM-DDTHH:MM:SS.mmmZ`.
#[must_use]
pub fn format_utc(ms: u64) -> String {
    let seconds = ms / 1000;
    let millis = ms % 1000;
    let days = (seconds / 86_400) as i64;
    let day_seconds = seconds % 86_400;
    let hour = day_seconds / 3600;
    let minute = (day_seconds % 3600) / 60;
    let second = day_seconds % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_known_utc_timestamps() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(format_utc(1_700_000_000_123), "2023-11-14T22:13:20.123Z");
        assert_eq!(format_utc(1_735_689_600_000), "2025-01-01T00:00:00.000Z");
    }

    #[test]
    fn log_truncates_and_appends_ndjson() {
        let mut suffix = [0_u8; 6];
        crate::crypto::random_bytes(&mut suffix).unwrap();
        let dir = std::env::temp_dir().join(format!(
            "comgu-gateway-log-{}-{}",
            std::process::id(),
            crate::crypto::hex(&suffix)
        ));
        crate::state::ensure_private_dir(&dir).unwrap();
        let log = HandshakeLog::new(&dir);
        log.record(
            "POST /token",
            &[
                ("accepted", Value::Bool(false)),
                ("reason", Value::String("refreshExpired".to_owned())),
            ],
        );
        let text = fs::read_to_string(log.path()).unwrap();
        let line: Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(line["phase"], "POST /token");
        assert_eq!(line["reason"], "refreshExpired");
        assert_eq!(line["accepted"], false);
        assert!(line["time"].as_str().unwrap().ends_with('Z'));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_truncates_when_it_exceeds_the_bound() {
        let mut suffix = [0_u8; 6];
        crate::crypto::random_bytes(&mut suffix).unwrap();
        let dir = std::env::temp_dir().join(format!(
            "comgu-gateway-log-bound-{}-{}",
            std::process::id(),
            crate::crypto::hex(&suffix)
        ));
        crate::state::ensure_private_dir(&dir).unwrap();
        let log = HandshakeLog::new(&dir);
        log.record("POST /token", &[("accepted", Value::Bool(true))]);
        log.record("POST /token", &[("accepted", Value::Bool(false))]);
        let text = fs::read_to_string(log.path()).unwrap();
        assert_eq!(text.lines().count(), 2);
        fs::write(log.path(), vec![b'x'; HANDSHAKE_LOG_MAX_BYTES as usize + 1]).unwrap();
        log.record("GET /authorize", &[("accepted", Value::Bool(false))]);
        let text = fs::read_to_string(log.path()).unwrap();
        assert!(
            text.len() <= HANDSHAKE_LOG_MAX_BYTES as usize,
            "log grew to {}",
            text.len()
        );
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 1);
        let line: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(line["phase"], "GET /authorize");
        let _ = fs::remove_dir_all(&dir);
    }
}
