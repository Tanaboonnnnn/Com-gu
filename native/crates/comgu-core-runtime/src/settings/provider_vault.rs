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
        helper(scope, &id, Some(encoded.as_str()))?;
        Ok(format!("ss1:{id}:{}", STANDARD.encode(payload)))
    }
    pub(super) fn open(scope: &[u8; 32], record: &str) -> Result<String, SettingsError> {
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
        let encoded = Zeroizing::new(helper(scope, id, None)?);
        let key = Zeroizing::new(STANDARD.decode(encoded.as_bytes()).map_err(|_| ERR)?);
        let aead = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key[..]).map_err(|_| ERR)?);
        let plain = aead
            .open_in_place(nonce, Aad::from(scope), ciphertext)
            .map_err(|_| ERR)?;
        String::from_utf8(plain.to_vec()).map_err(|_| ERR)
    }
    fn helper(scope: &[u8; 32], id: &str, input: Option<&str>) -> Result<String, SettingsError> {
        let mut cmd = Command::new("/usr/bin/secret-tool");
        cmd.env_clear();
        for name in [
            "HOME",
            "XDG_RUNTIME_DIR",
            "DBUS_SESSION_BUS_ADDRESS",
            "LANG",
        ] {
            if let Some(val) = std::env::var_os(name) {
                cmd.env(name, val);
            }
        }
        if input.is_some() {
            cmd.args(["store", "--label=ComGu tunnel credential"]);
        } else {
            cmd.arg("lookup");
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
            let deadline = Instant::now() + Duration::from_secs(5);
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
            String::from_utf8(out).map_err(|_| ERR)
        })();
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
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
}
