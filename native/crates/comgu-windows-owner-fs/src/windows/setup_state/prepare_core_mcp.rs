//! Owned, dormant Core key publication. This module cannot read an incumbent,
//! authenticate requests, launch a listener, or send its credential anywhere.

use super::{
    ExistingWriteScope, Leaf, LeafError, RecordPermit, RecordSlot, check_profile_scope,
    observe_record_file, open_leaf, open_same_settings_directory, publish_without_replace,
    read_defaults_snapshot, rename_input,
};
use crate::{
    FirstRunRefusal,
    policy::{EstablishedIdentity, ExactDacl, Identity, Role},
    windows::{ApprovedPrepareLocalCoreMcp, HeldProductProfile},
};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    ptr::{NonNull, null, null_mut},
    slice::{from_raw_parts, from_raw_parts_mut},
};
use windows_sys::Win32::{
    Foundation::{LocalFree, STATUS_SUCCESS},
    Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, CRYPT_INTEGER_BLOB,
        CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};
use zeroize::{Zeroize, Zeroizing};

mod dormant_birth;

pub(in crate::windows) use dormant_birth::verify;
pub use dormant_birth::{VerifiedLocalCoreMcp, VerifyLocalMcpError};

const PLAIN_MARK: &[u8; 16] = b"ComGu5.McpCore2\0";
const CIPHER_MARK: &[u8; 16] = b"ComGu5.McpSeal2\0";
const SECRET_AT: usize = 88;
const PLAIN_LEN: usize = SECRET_AT + 32;
const PREFIX_LEN: usize = 24;
const CIPHER_CAP: usize = 4096;
const RECORD_CAP: usize = PREFIX_LEN + CIPHER_CAP;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PrepareLocalMcpError {
    Occupied,
    NotPublished(FirstRunRefusal),
    StageMayRemain(FirstRunRefusal),
    PublicationUnknown(FirstRunRefusal),
}

/// A verified result of this operation, not a data handle or transport grant.
pub struct PreparedLocalCoreMcp {
    _verified: (),
}

pub(in crate::windows) fn prepare(
    guard: &HeldProductProfile,
    permit: ApprovedPrepareLocalCoreMcp,
) -> Result<PreparedLocalCoreMcp, PrepareLocalMcpError> {
    use FirstRunRefusal::{Unavailable, Unsafe};
    use PrepareLocalMcpError::{NotPublished, Occupied, PublicationUnknown, StageMayRemain};

    permit
        .matches_activation(guard.core_mcp_activation.as_ref())
        .map_err(NotPublished)?;
    let scope = ExistingWriteScope::CoreMcp(&permit);
    let expected = read_defaults_snapshot(guard).map_err(NotPublished)?;
    check_profile_scope(guard, expected, scope).map_err(NotPublished)?;
    let account = guard.parent.account.checked_bytes().map_err(NotPublished)?;
    let dacl = ExactDacl::for_object(&guard.parent.account, Role::Lock).map_err(NotPublished)?;
    let slot = RecordSlot::CoreMcp;

    // Both the old key filename and the new commit marker are occupancy
    // boundaries. Incumbents are not opened with data rights or migrated.
    for fixed in [slot, RecordSlot::CoreMcpBirth] {
        for leaf in [Leaf::ProbeStage, Leaf::Probe] {
            check_profile_scope(guard, expected, scope).map_err(NotPublished)?;
            if open_leaf(&guard.directory, fixed, leaf)
                .map_err(|error| NotPublished(error.reason()))?
                .is_some()
            {
                return Err(Occupied);
            }
        }
    }
    let directory = open_same_settings_directory(guard, expected, scope).map_err(NotPublished)?;
    check_profile_scope(guard, expected, scope).map_err(NotPublished)?;
    let mut plain = Zeroizing::new([0u8; PLAIN_LEN]);
    let entropy = &mut plain[SECRET_AT..];
    // SAFETY: the system-preferred RNG uses no algorithm handle and writes
    // exactly this nonaliased, fixed 32-byte private slice.
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            entropy.as_mut_ptr(),
            32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != STATUS_SUCCESS {
        return Err(NotPublished(Unavailable));
    }
    check_profile_scope(guard, expected, scope).map_err(NotPublished)?;
    let staged = open_leaf(
        &directory,
        slot,
        Leaf::Stage {
            account,
            dacl: &dacl,
            permit: RecordPermit::CoreMcp(&permit),
        },
    );
    let mut staged = staged
        .map_err(|error| match error {
            LeafError::BeforeCreate(FirstRunRefusal::Occupied) => Occupied,
            LeafError::BeforeCreate(reason) => NotPublished(reason),
            LeafError::Uncertain(reason) => StageMayRemain(reason),
        })?
        .ok_or(StageMayRemain(Unavailable))?;
    let id = observe_record_file(&staged, 0, account, &dacl).map_err(StageMayRemain)?;
    bind_plain_identity(&mut plain, expected, id).ok_or(StageMayRemain(Unsafe))?;
    check_profile_scope(guard, expected, scope).map_err(StageMayRemain)?;

    let mut record = [0u8; RECORD_CAP];
    let used = seal_and_check(&mut plain, &mut record).map_err(StageMayRemain)?;
    let digests = dormant_birth::Digests {
        packet: dormant_birth::hash(used).map_err(StageMayRemain)?,
        plain: dormant_birth::hash(&plain[..]).map_err(StageMayRemain)?,
    };
    drop(plain);
    check_profile_scope(guard, expected, scope).map_err(StageMayRemain)?;
    staged
        .write_all(used)
        .and_then(|()| staged.sync_all())
        .map_err(|_| StageMayRemain(Unavailable))?;
    verify_ciphertext(&mut staged, id, used, account, &dacl).map_err(StageMayRemain)?;

    let rename = rename_input(slot);
    check_profile_scope(guard, expected, scope).map_err(StageMayRemain)?;
    publish_without_replace(&staged, &rename).map_err(PublicationUnknown)?;
    staged
        .sync_all()
        .map_err(|_| PublicationUnknown(Unavailable))?;
    // Successful no-replace rename moved the exact created file. Read back
    // on that same no-share object while still held, never by final name.
    verify_ciphertext(&mut staged, id, used, account, &dacl).map_err(PublicationUnknown)?;
    check_profile_scope(guard, expected, scope).map_err(PublicationUnknown)?;
    dormant_birth::publish(
        guard,
        &directory,
        expected,
        &permit,
        dormant_birth::WrittenKey {
            file: &mut staged,
            identity: id,
            packet: used,
            digests,
        },
    )?;
    // Nothing keeps write/delete authority after both verified publications.
    drop(staged);
    Ok(PreparedLocalCoreMcp { _verified: () })
}

fn bind_plain_identity(
    body: &mut [u8; PLAIN_LEN],
    held: EstablishedIdentity,
    file: Identity,
) -> Option<()> {
    if !held.is_consistent()
        || !file.is_distinct_child_of(held.directory)
        || file == held.parent
        || file == held.lock
    {
        return None;
    }
    body[..16].copy_from_slice(PLAIN_MARK);
    body[16..24].copy_from_slice(&held.parent.volume.to_le_bytes());
    body[24..40].copy_from_slice(&held.parent.id);
    body[40..56].copy_from_slice(&held.directory.id);
    body[56..72].copy_from_slice(&held.lock.id);
    body[72..SECRET_AT].copy_from_slice(&file.id);
    Some(())
}

fn frame_ciphertext<'a>(
    record: &'a mut [u8; RECORD_CAP],
    ciphertext: &[u8],
) -> Option<&'a [u8]> {
    if ciphertext.is_empty() || ciphertext.len() > CIPHER_CAP {
        return None;
    }
    record[..16].copy_from_slice(CIPHER_MARK);
    record[16..20].copy_from_slice(&(ciphertext.len() as u32).to_le_bytes());
    record[20..PREFIX_LEN].fill(0);
    let end = PREFIX_LEN + ciphertext.len();
    record[PREFIX_LEN..end].copy_from_slice(ciphertext);
    Some(&record[..end])
}

fn verify_ciphertext(
    file: &mut File,
    expected: Identity,
    known: &[u8],
    account: &[u8],
    dacl: &ExactDacl,
) -> Result<(), FirstRunRefusal> {
    use FirstRunRefusal::{Unavailable, Unsafe};

    if !(PREFIX_LEN + 1..=RECORD_CAP).contains(&known.len()) {
        return Err(Unsafe);
    }
    let extent = known.len() as i64;
    if observe_record_file(file, extent, account, dacl)? != expected {
        return Err(Unsafe);
    }
    let mut actual = [0u8; RECORD_CAP];
    let actual = &mut actual[..known.len()];
    file.seek(SeekFrom::Start(0)).map_err(|_| Unavailable)?;
    file.read_exact(actual).map_err(|_| Unavailable)?;
    if &*actual != known || file.read(&mut [0; 1]).map_err(|_| Unavailable)? != 0 {
        return Err(Unsafe);
    }
    if observe_record_file(file, extent, account, dacl)? != expected {
        return Err(Unsafe);
    }
    Ok(())
}

fn exact_plain(actual: &[u8], known: &[u8; PLAIN_LEN]) -> bool {
    // Both values are from this one trusted local roundtrip, never an
    // incumbent record or a remotely supplied comparison value.
    actual == known.as_slice()
}

fn seal_and_check<'a>(
    plain: &mut [u8; PLAIN_LEN],
    record: &'a mut [u8; RECORD_CAP],
) -> Result<&'a [u8], FirstRunRefusal> {
    use FirstRunRefusal::{Unavailable, Unsafe};

    let input = CRYPT_INTEGER_BLOB {
        cbData: PLAIN_LEN as u32,
        pbData: plain.as_mut_ptr(),
    };
    let mut protected = empty_blob();
    // SAFETY: the documented optional fields are absent and no UI or machine
    // scope is requested. Input is only this call's still-owned fixed buffer.
    let ok = unsafe {
        CryptProtectData(
            &input,
            null(),
            null(),
            null(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut protected,
        )
    };
    let protected = DpapiBlob::from_success(ok, protected, DpapiPayload::Ciphertext)?;
    let encoded = protected.bounded(CIPHER_CAP).ok_or(Unavailable)?;

    let opened = open_qualified_dpapi(encoded)?;
    let validation = opened.with_plain(|actual| {
        if exact_plain(actual, plain) {
            Ok(())
        } else {
            Err(Unsafe)
        }
    });
    opened.finish()?;
    validation?;
    let used = frame_ciphertext(record, encoded).ok_or(Unavailable)?;
    protected.finish()?;
    Ok(used)
}

/// The only callers present either freshly returned known output or exact
/// committed ciphertext already verified by the private birth receipt path.
fn open_qualified_dpapi(cipher: &[u8]) -> Result<DpapiBlob, FirstRunRefusal> {
    if cipher.is_empty() || cipher.len() > CIPHER_CAP {
        return Err(FirstRunRefusal::Unsafe);
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: cipher.len() as u32,
        pbData: cipher.as_ptr().cast_mut(),
    };
    let mut opened = empty_blob();
    // SAFETY: pDataIn is input-only by the documented DPAPI contract. The
    // retained bounded input lives through this call, no UI or optional fields.
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            null_mut(),
            null(),
            null(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut opened,
        )
    };
    DpapiBlob::from_success(ok, opened, DpapiPayload::Plaintext)
}

fn empty_blob() -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    }
}

#[derive(Clone, Copy)]
enum DpapiPayload {
    Ciphertext,
    Plaintext,
}

/// Owns only the documented successful Windows allocation, not an input.
struct DpapiBlob {
    allocation: Option<NonNull<u8>>,
    api_count: u32,
    payload: DpapiPayload,
}

impl DpapiBlob {
    fn from_success(
        ok: i32,
        blob: CRYPT_INTEGER_BLOB,
        payload: DpapiPayload,
    ) -> Result<Self, FirstRunRefusal> {
        if ok == 0 {
            return Err(FirstRunRefusal::Unavailable);
        }
        let allocation = NonNull::new(blob.pbData).ok_or(FirstRunRefusal::Unavailable)?;
        Ok(Self {
            allocation: Some(allocation),
            api_count: blob.cbData,
            payload,
        })
    }

    fn bounded(&self, cap: usize) -> Option<&[u8]> {
        let count = self.api_count as usize;
        if count == 0 || count > cap || count > isize::MAX as usize {
            return None;
        }
        let allocation = self.allocation?;
        // SAFETY: Windows reports the byte extent of the successful returned
        // buffer. The live guard owns it and readers never exceed the app cap.
        Some(unsafe { from_raw_parts(allocation.as_ptr(), count) })
    }

    fn with_plain<T>(
        &self,
        check: impl FnOnce(&[u8; PLAIN_LEN]) -> Result<T, FirstRunRefusal>,
    ) -> Result<T, FirstRunRefusal> {
        let fixed = self
            .bounded(PLAIN_LEN)
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or(FirstRunRefusal::Unsafe)?;
        check(fixed)
    }

    fn finish(mut self) -> Result<(), FirstRunRefusal> {
        self.release()
    }

    fn release(&mut self) -> Result<(), FirstRunRefusal> {
        if let Some(allocation) = self.allocation.take() {
            let count = self.api_count as usize;
            let valid_extent = count <= isize::MAX as usize;
            if matches!(self.payload, DpapiPayload::Plaintext) && valid_extent && count != 0 {
                // SAFETY: the successful DPAPI output owns its documented
                // byte extent. On Windows x64 every DWORD extent fits isize.
                // Wipe the full returned plaintext extent even on mismatch;
                // app acceptance is still capped at the exact fixed record.
                unsafe { from_raw_parts_mut(allocation.as_ptr(), count) }.zeroize();
            }
            // SAFETY: exactly the LocalFree ownership documented by DPAPI, once.
            let freed = unsafe { LocalFree(allocation.as_ptr().cast()) }.is_null();
            if !freed || !valid_extent {
                return Err(FirstRunRefusal::Unavailable);
            }
        }
        Ok(())
    }
}

impl Drop for DpapiBlob {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(volume: u64, index: u8) -> Identity {
        Identity {
            volume,
            id: [index; 16],
        }
    }

    #[test]
    fn exact_core_record_uses_new_id_tuple_and_leaves_body_typed() {
        let held = EstablishedIdentity {
            parent: example(5, 1),
            directory: example(5, 2),
            lock: example(5, 3),
        };
        let mut body = [0; PLAIN_LEN];
        body[SECRET_AT..].fill(0x5a); // Inert fixture, never a generated key.
        assert!(bind_plain_identity(&mut body, held, example(5, 4)).is_some());
        assert_eq!(&body[..16], PLAIN_MARK);
        assert_eq!(&body[16..24], &5u64.to_le_bytes());
        for index in 1u8..=4 {
            let at = 24 + usize::from(index - 1) * 16;
            assert_eq!(&body[at..at + 16], &[index; 16]);
        }
        assert_eq!(&body[SECRET_AT..], &[0x5a; 32]);
        assert!(bind_plain_identity(&mut body, held, example(5, 3)).is_none());
        assert!(bind_plain_identity(&mut body, held, example(6, 4)).is_none());
    }

    #[test]
    fn ciphertext_storage_bounds_do_not_admit_empty_or_round_length_up() {
        let mut record = [0u8; RECORD_CAP];
        assert!(frame_ciphertext(&mut record, &[]).is_none());
        assert!(frame_ciphertext(&mut record, &[1; CIPHER_CAP + 1]).is_none());
        let used = frame_ciphertext(&mut record, &[2, 7]).unwrap();
        assert_eq!(&used[..16], CIPHER_MARK);
        assert_eq!(&used[16..20], &2u32.to_le_bytes());
        assert_eq!(&used[20..24], &[0; 4]);
        assert_eq!(&used[24..], &[2, 7]);
        let used = frame_ciphertext(&mut record, &[1; CIPHER_CAP]).unwrap();
        assert_eq!(used.len(), RECORD_CAP);
    }

    #[test]
    fn dpapi_unexpected_plain_extent_is_never_compared_as_a_valid_record() {
        assert!(exact_plain(&[0; PLAIN_LEN], &[0; PLAIN_LEN]));
        assert!(!exact_plain(&[0; PLAIN_LEN - 1], &[0; PLAIN_LEN]));
        let mut different = [0; PLAIN_LEN];
        different[PLAIN_LEN - 1] = 1;
        assert!(!exact_plain(&different, &[0; PLAIN_LEN]));
    }
}
