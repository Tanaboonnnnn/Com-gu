//! Owner-side protection for recoverable provider credentials. No tokens in
//! command lines, arguments, logs, error messages, or keyring labels.
use super::SettingsError;
use comgu_gemini_gateway::crypto::sha256;
use std::path::Path;

const ERR: SettingsError = SettingsError::CredentialStoreUnavailable;

pub(super) fn scope(
    profile: &Path,
    channel: &str,
    recipient: &str,
) -> Result<[u8; 32], SettingsError> {
    // A reference copied between profiles, providers or secret-receiving
    // executables/endpoints is not an authority to retrieve that credential.
    let id = super::directory_identity(profile)?;
    let material = serde_json::to_vec(&("ComGu/5/provider-secret/v1", id, channel, recipient))
        .map_err(|_| ERR)?;
    Ok(sha256(&material))
}

pub(super) fn seal(scope: &[u8; 32], value: &str) -> Result<String, SettingsError> {
    if value.is_empty() || value.len() > 4096 || !value.bytes().all(|c| c.is_ascii_graphic()) {
        return Err(ERR);
    }
    let record = platform::seal(scope, value)?;
    // Do not discard the original or commit a new reference until this same
    // user's store can satisfy an independent read.
    if platform::open(scope, &record)?.as_bytes() != value.as_bytes() {
        return Err(ERR);
    }
    Ok(record)
}
pub(super) fn open(scope: &[u8; 32], record: &str) -> Result<String, SettingsError> {
    if record.len() > 16_384 {
        return Err(ERR);
    }
    let value = platform::open(scope, record)?;
    checked_plaintext(value)
}

/// Activity redaction must never request a desktop keyring unlock or create
/// an item. The returned value is for short-lived, internal matching only.
pub(super) fn open_without_prompt(scope: &[u8; 32], record: &str) -> Result<String, SettingsError> {
    if record.len() > 16_384 {
        return Err(ERR);
    }
    let value = platform::open_without_prompt(scope, record)?;
    checked_plaintext(value)
}

fn checked_plaintext(value: String) -> Result<String, SettingsError> {
    if value.is_empty() || value.len() > 4096 || !value.bytes().all(|c| c.is_ascii_graphic()) {
        return Err(ERR);
    }
    Ok(value)
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{ERR, SettingsError};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use comgu_gemini_gateway::crypto::hex;
    use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    use zeroize::Zeroizing;

    pub(super) fn seal(scope: &[u8; 32], value: &str) -> Result<String, SettingsError> {
        // Never put a bearer token in the keyring itself. Each immutable
        // slot is a wrapping key for precisely one ciphertext and nonce.
        // A crash before commit leaves only an inert random key, never an
        // extra usable bearer and never a destroyed previous credential.
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| ERR)?;
        let id = hex(&random);
        let mut key = Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut *key).map_err(|_| ERR)?;
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).map_err(|_| ERR)?;
        let aead = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &*key).map_err(|_| ERR)?);
        let mut ciphertext = value.as_bytes().to_vec();
        aead.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(scope),
            &mut ciphertext,
        )
        .map_err(|_| ERR)?;
        let mut payload = nonce.to_vec();
        payload.extend_from_slice(&ciphertext);
        let encoded = Zeroizing::new(STANDARD.encode(&key[..]));
        helper(scope, &id, HelperOp::Store(encoded.as_str()))?;
        Ok(format!("ss1:{id}:{}", STANDARD.encode(payload)))
    }
    pub(super) fn open(scope: &[u8; 32], record: &str) -> Result<String, SettingsError> {
        open_with(scope, record, HelperOp::Lookup)
    }
    pub(super) fn open_without_prompt(
        scope: &[u8; 32],
        record: &str,
    ) -> Result<String, SettingsError> {
        open_with(scope, record, HelperOp::SearchUnlocked)
    }
    fn open_with(
        scope: &[u8; 32],
        record: &str,
        operation: HelperOp<'_>,
    ) -> Result<String, SettingsError> {
        let (id, data) = record
            .strip_prefix("ss1:")
            .and_then(|v| v.split_once(':'))
            .ok_or(ERR)?;
        if id.len() != 32
            || !id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(ERR);
        }
        let mut data = Zeroizing::new(STANDARD.decode(data).map_err(|_| ERR)?);
        if data.len() <= 12 + 16 || data.len() > 4096 + 12 + 16 {
            return Err(ERR);
        }
        let (nonce, ciphertext) = data.split_at_mut(12);
        let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| ERR)?;
        let encoded = Zeroizing::new(helper(scope, id, operation)?);
        let key = Zeroizing::new(STANDARD.decode(encoded.as_bytes()).map_err(|_| ERR)?);
        let aead = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key[..]).map_err(|_| ERR)?);
        let plain = aead
            .open_in_place(nonce, Aad::from(scope), ciphertext)
            .map_err(|_| ERR)?;
        String::from_utf8(plain.to_vec()).map_err(|_| ERR)
    }
    #[derive(Clone, Copy)]
    enum HelperOp<'a> {
        Store(&'a str),
        Lookup,
        SearchUnlocked,
    }

    // On Ubuntu 24.04's libsecret 0.21.4, search --all without --unlock
    // uses SECRET_SEARCH_LOAD_SECRETS | SECRET_SEARCH_ALL and only retrieves
    // from unlocked Secret Service items. Locked items have no secret line.
    // No fallback to lookup: that operation may request an unlock prompt.
    // See libsecret tag 0.21.4, tool/secret-tool.c, and SecretSearchFlags.
    fn parse_unlocked_record(output: &str) -> Result<String, SettingsError> {
        let mut lines = output.lines();
        let item = lines
            .next()
            .and_then(|s| s.strip_prefix("[/"))
            .and_then(|s| s.strip_suffix(']'))
            .ok_or(ERR)?;
        if item.is_empty() || !item.bytes().all(|v| v.is_ascii_alphanumeric() || v == b'_') {
            return Err(ERR);
        }
        if lines.next() != Some("label = ComGu tunnel credential") {
            return Err(ERR);
        }
        let encoded = lines
            .next()
            .and_then(|s| s.strip_prefix("secret = "))
            .ok_or(ERR)?;
        if encoded.len() != 44
            || !encoded.is_ascii()
            || !lines.next().is_some_and(|s| s.starts_with("created = "))
            || !lines.next().is_some_and(|s| s.starts_with("modified = "))
        {
            return Err(ERR);
        }
        // A second result (even a locked one), unexpected line or partial
        // output is ambiguous. Do not choose a convenient item.
        if let Some(last) = lines.next() {
            if !last.starts_with("schema = ") || lines.next().is_some() {
                return Err(ERR);
            }
        }
        let key = Zeroizing::new(STANDARD.decode(encoded).map_err(|_| ERR)?);
        if key.len() != 32 {
            return Err(ERR);
        }
        Ok(encoded.to_owned())
    }

    fn helper(
        scope: &[u8; 32],
        id: &str,
        operation: HelperOp<'_>,
    ) -> Result<String, SettingsError> {
        // Refuse portal fallback for native noninteractive retrieval. The
        // packaged Ubuntu app is not a Flatpak; a portal can request consent
        // independently of the SearchFlags if this tool runs inside one.
        if matches!(operation, HelperOp::SearchUnlocked)
            && std::path::Path::new("/.flatpak-info").exists()
        {
            return Err(ERR);
        }
        let input = match operation {
            HelperOp::Store(v) => Some(v),
            _ => None,
        };
        let mut cmd = Command::new("/usr/bin/secret-tool");
        cmd.env_clear();
        cmd.env("SECRET_BACKEND", "service");
        cmd.env("LC_ALL", "C");
        for name in ["HOME", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"] {
            if let Some(val) = std::env::var_os(name) {
                cmd.env(name, val);
            }
        }
        match operation {
            HelperOp::Store(_) => {
                cmd.args(["store", "--label=ComGu tunnel credential"]);
            }
            HelperOp::Lookup => {
                cmd.arg("lookup");
            }
            HelperOp::SearchUnlocked => {
                cmd.args(["search", "--all"]);
            }
        }
        cmd.args([
            "application",
            "comgu-native",
            "scope",
            &hex(scope),
            "record",
            id,
        ]);
        let mut child = cmd
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(if input.is_some() {
                Stdio::null()
            } else {
                Stdio::piped()
            })
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| ERR)?;
        let result = (|| {
            // The input is at most PIPE_BUF. secret-tool reads bytes from
            // stdin when not attached to a terminal; never add a newline.
            if let Some(input) = input {
                child
                    .stdin
                    .take()
                    .ok_or(ERR)?
                    .write_all(input.as_bytes())
                    .map_err(|_| ERR)?;
            }
            let deadline = Instant::now()
                + Duration::from_secs(if matches!(operation, HelperOp::SearchUnlocked) {
                    2
                } else {
                    5
                });
            let status = loop {
                if let Some(s) = child.try_wait().map_err(|_| ERR)? {
                    break s;
                }
                if Instant::now() >= deadline {
                    return Err(ERR);
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            if !status.success() {
                return Err(ERR);
            }
            if input.is_some() {
                return Ok(String::new());
            }
            let mut out = Vec::new();
            child
                .stdout
                .take()
                .ok_or(ERR)?
                .take(4098)
                .read_to_end(&mut out)
                .map_err(|_| ERR)?;
            if out.last() == Some(&b'\n') {
                out.pop();
            }
            if out.len() > 4096 {
                return Err(ERR);
            }
            let text = Zeroizing::new(String::from_utf8(out).map_err(|_| ERR)?);
            if matches!(operation, HelperOp::SearchUnlocked) {
                parse_unlocked_record(text.as_str())
            } else {
                Ok(text.as_str().to_owned())
            }
        })();
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn noninteractive_search_rejects_locked_multiple_and_malformed_items() {
            let wrapping = STANDARD.encode([0x11; 32]);
            let valid = format!(
                "[/17]\nlabel = ComGu tunnel credential\nsecret = {wrapping}\ncreated = 2026-01-01 00:00:00\nmodified = 2026-01-01 00:00:00"
            );
            assert_eq!(parse_unlocked_record(&valid).unwrap(), wrapping);
            assert_eq!(
                parse_unlocked_record(&format!("{valid}\nschema = org.freedesktop.Secret.Generic"))
                    .unwrap(),
                wrapping
            );
            let locked = "[/17]\nlabel = ComGu tunnel credential\ncreated = 2026-01-01 00:00:00\nmodified = 2026-01-01 00:00:00";
            for bad in [
                locked.to_owned(),
                format!("{valid}\n{locked}"),
                format!("{locked}\n{valid}"),
                format!("{valid}\n{valid}"),
                valid.replace("ComGu tunnel credential", "another label"),
                valid.replace(&wrapping, "not-an-aes-key"),
                String::new(),
            ] {
                assert_eq!(parse_unlocked_record(&bad), Err(ERR));
            }
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::{ERR, SettingsError};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    pub(super) fn seal(scope: &[u8; 32], value: &str) -> Result<String, SettingsError> {
        let data = comgu_profile::seal_provider_secret(scope, value.as_bytes()).map_err(|_| ERR)?;
        Ok(format!("dp1:{}", STANDARD.encode(data)))
    }
    pub(super) fn open(scope: &[u8; 32], record: &str) -> Result<String, SettingsError> {
        let blob = STANDARD
            .decode(record.strip_prefix("dp1:").ok_or(ERR)?)
            .map_err(|_| ERR)?;
        let plain = comgu_profile::open_provider_secret(scope, &blob).map_err(|_| ERR)?;
        String::from_utf8(plain).map_err(|_| ERR)
    }
    pub(super) fn open_without_prompt(
        scope: &[u8; 32],
        record: &str,
    ) -> Result<String, SettingsError> {
        // Both use current-user DPAPI with CRYPTPROTECT_UI_FORBIDDEN.
        open(scope, record)
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use super::{ERR, SettingsError};
    pub(super) fn seal(_: &[u8; 32], _: &str) -> Result<String, SettingsError> {
        Err(ERR)
    }
    pub(super) fn open(_: &[u8; 32], _: &str) -> Result<String, SettingsError> {
        Err(ERR)
    }
    pub(super) fn open_without_prompt(_: &[u8; 32], _: &str) -> Result<String, SettingsError> {
        Err(ERR)
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests {
    use super::*;
    #[test]
    fn owner_vault_no_prompt_authenticates_record_and_context() {
        let scope = [0x68; 32];
        let record = seal(&scope, "synthetic-redaction-matcher").unwrap();
        assert_eq!(
            open_without_prompt(&scope, &record).unwrap(),
            "synthetic-redaction-matcher"
        );
        assert_eq!(open_without_prompt(&[0x69; 32], &record), Err(ERR));
        assert_eq!(open_without_prompt(&scope, "not-a-vault-record"), Err(ERR));
    }
    // The regular Linux job already uses a disposable unlocked keyring.
    // Give the lock test a separate session/collection, not the shared
    // test keyring and never a developer's or real user's keyring.
    #[cfg(target_os = "linux")]
    #[test]
    fn no_prompt_read_respects_a_locked_disposable_ci_keyring() {
        use std::process::{Command, Stdio};
        if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true") {
            return;
        }
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../scripts/rewrite/with-fixture-keyring.sh");
        let parent_bus = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap();
        let parent_data = std::env::var_os("XDG_DATA_HOME").unwrap();
        let output = Command::new("/usr/bin/timeout")
            .args([
                "--kill-after=5s",
                "45s",
                "/usr/bin/dbus-run-session",
                "--",
                "/bin/bash",
            ])
            .arg(script)
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "settings::provider_vault::tests::locked_keyring_child_fixture",
                "--ignored",
            ])
            .env("COMGU_LOCKED_KEYRING_CHILD_TEST", "1")
            .env("COMGU_TEST_PARENT_KEYRING_BUS", parent_bus)
            .env("COMGU_TEST_PARENT_KEYRING_DATA", parent_data)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("1 passed;"),
            "the exact one-test isolated locked-keyring fixture must succeed"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "only the dedicated, disposable CI keyring subprocess may lock its own collection"]
    fn locked_keyring_child_fixture() {
        use std::process::{Command, Stdio};
        assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        assert_eq!(
            std::env::var("COMGU_LOCKED_KEYRING_CHILD_TEST").as_deref(),
            Ok("1")
        );
        // The fixture wrapper's fresh XDG data dir belongs to this one
        // hosted test process. In particular don't lock the regular test
        // job's unlocked keyring accidentally.
        assert_eq!(
            std::env::var("COMGU_CI_DISPOSABLE_KEYRING").as_deref(),
            Ok("1")
        );
        let root = std::path::PathBuf::from(std::env::var_os("RUNNER_TEMP").unwrap());
        let data = std::path::PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap());
        assert!(
            data.starts_with(&root)
                && data
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|p| p.to_str())
                    .is_some_and(|p| p.starts_with("comgu-keyring-ci."))
        );
        let scope = [0x31; 32];
        let record = seal(&scope, "synthetic-locked-keyring-fixture").unwrap();
        assert!(open_without_prompt(&scope, &record).is_ok());
        assert_ne!(
            std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap(),
            std::env::var("COMGU_TEST_PARENT_KEYRING_BUS").unwrap()
        );
        assert_ne!(
            data,
            std::path::PathBuf::from(std::env::var_os("COMGU_TEST_PARENT_KEYRING_DATA").unwrap())
        );
        // Select only the fixture's actual default collection, not an
        // arbitrary user collection or every keyring on even this private bus.
        let alias = Command::new("/usr/bin/timeout")
            .args([
                "5",
                "/usr/bin/gdbus",
                "call",
                "--session",
                "--dest",
                "org.freedesktop.secrets",
                "--object-path",
                "/org/freedesktop/secrets",
                "--method",
                "org.freedesktop.Secret.Service.ReadAlias",
                "default",
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .unwrap();
        assert!(alias.status.success());
        let response = String::from_utf8(alias.stdout).unwrap();
        let path = response
            .trim()
            .strip_prefix("(objectpath '")
            .and_then(|s| s.strip_suffix("',)"))
            .unwrap();
        let name = path
            .strip_prefix("/org/freedesktop/secrets/collection/")
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
            .unwrap();
        let status = Command::new("/usr/bin/timeout")
            .args(["10", "/usr/bin/secret-tool", "lock", "--collection", name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        let locked = || {
            let output = Command::new("/usr/bin/timeout")
                .args([
                    "5",
                    "/usr/bin/gdbus",
                    "call",
                    "--session",
                    "--dest",
                    "org.freedesktop.secrets",
                    "--object-path",
                    path,
                    "--method",
                    "org.freedesktop.DBus.Properties.Get",
                    "org.freedesktop.Secret.Collection",
                    "Locked",
                ])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .unwrap();
            output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "(<true>,)"
        };
        assert!(locked(), "disposable collection must be locked");
        assert_eq!(open_without_prompt(&scope, &record), Err(ERR));
        assert!(
            locked(),
            "redaction must not unlock the disposable collection"
        );
    }
}
