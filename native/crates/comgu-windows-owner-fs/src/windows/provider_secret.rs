//! Narrow current-user DPAPI boundary. No machine scope, UI, disk I/O or
//! generic IPC access. Only settings' provider credential context is used.
use crate::FirstRunRefusal;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use zeroize::Zeroize;

pub fn seal_provider_secret(scope: &[u8; 32], plain: &[u8]) -> Result<Vec<u8>, FirstRunRefusal> {
    transform(scope, plain, true)
}
pub fn open_provider_secret(scope: &[u8; 32], sealed: &[u8]) -> Result<Vec<u8>, FirstRunRefusal> {
    transform(scope, sealed, false)
}
fn transform(scope: &[u8; 32], bytes: &[u8], protect: bool) -> Result<Vec<u8>, FirstRunRefusal> {
    if bytes.is_empty() || bytes.len() > if protect { 4096 } else { 12288 } {
        return Err(FirstRunRefusal::Unsafe);
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: 32,
        pbData: scope.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // SAFETY: documented input-only buffers live through the synchronous call.
    // On success DPAPI owns and sizes output; it must be freed with LocalFree.
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &input,
                null(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if ok == 0 || output.pbData.is_null() {
        return Err(FirstRunRefusal::Unavailable);
    }
    let count = output.cbData as usize;
    let result = if count == 0 || count > if protect { 12288 } else { 4096 } {
        Err(FirstRunRefusal::Unsafe)
    } else {
        // SAFETY: success and bounded positive size confirmed above.
        Ok(unsafe { std::slice::from_raw_parts(output.pbData, count) }.to_vec())
    };
    if !protect && count > 0 && count <= isize::MAX as usize {
        // SAFETY: DPAPI returned this initialized allocation and byte count.
        unsafe { std::slice::from_raw_parts_mut(output.pbData, count) }.zeroize();
    }
    // SAFETY: one free, for the sole successful DPAPI output.
    if !unsafe { LocalFree(output.pbData.cast()) }.is_null() {
        return Err(FirstRunRefusal::Unavailable);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owner_dpapi_roundtrip_requires_same_context() {
        let scope = [0x33; 32];
        let secret = b"synthetic-provider-fixture";
        let sealed = seal_provider_secret(&scope, secret).unwrap();
        assert!(!sealed.windows(secret.len()).any(|w| w == secret));
        assert_eq!(open_provider_secret(&scope, &sealed).unwrap(), secret);
        assert!(open_provider_secret(&[0x44; 32], &sealed).is_err());
        let mut invalid = sealed;
        invalid[0] ^= 1;
        assert!(open_provider_secret(&scope, &invalid).is_err());
    }
}
