//! Forward-only Core key birth proof and a separate readonly verification.

use super::{
    super::{
        ExistingWriteScope, Leaf, LeafError, RecordPermit, RecordSlot, check_profile_scope,
        observe_record_file, open_leaf, publish_without_replace, read_defaults_snapshot,
        rename_input,
    },
    CIPHER_MARK, PLAIN_LEN, PrepareLocalMcpError, RECORD_CAP, SECRET_AT, bind_plain_identity,
    open_qualified_dpapi,
};
use crate::{
    FirstRunRefusal,
    policy::{EstablishedIdentity, ExactDacl, Identity, Role},
    windows::{ApprovedPrepareLocalCoreMcp, ApprovedVerifyLocalCoreMcp, HeldProductProfile},
};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null,
};
use windows_sys::Win32::{
    Foundation::{INVALID_HANDLE_VALUE, STATUS_SUCCESS},
    Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_GENERIC_READ, FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0, FILE_SHARE_READ, FileIdType,
        GetFileInformationByHandle, OpenFileById,
    },
};

const RECEIPT_LEN: usize = 184;
const MARK: &[u8; 16] = b"ComGu5.McpBirth2";
const PREFIX: usize = 24;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VerifyLocalMcpError {
    NoForwardReceipt,
    NotVerified(FirstRunRefusal),
}

/// Not an authority to retain a bearer, start a listener, or call an MCP tool.
pub struct VerifiedLocalCoreMcp<'owner> {
    _receipt: BoundRead,
    _key: BoundRead,
    owner: &'owner HeldProductProfile,
    expected: EstablishedIdentity,
    permit: ApprovedVerifyLocalCoreMcp,
}

impl VerifiedLocalCoreMcp<'_> {
    /// Final same-lease and sticky Close check, while both read handles and
    /// the actual originating profile guard are still borrowed/retained.
    pub fn completion(&self) -> Result<(), VerifyLocalMcpError> {
        revalidate_held(self.owner, self.expected, &self.permit)
            .map_err(VerifyLocalMcpError::NotVerified)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Digests {
    pub(super) packet: [u8; 32],
    pub(super) plain: [u8; 32],
}

#[derive(Clone, Copy)]
struct FileOrigin {
    identity: Identity,
    index: u64,
}

struct BirthReceipt {
    key: FileOrigin,
    extent: usize,
    digests: Digests,
}

struct BoundRead {
    // Keep the fixed relative name observation while using the by-ID handle.
    _named: File,
    access: File,
    origin: FileOrigin,
}

struct CheckedReader<'a> {
    guard: &'a HeldProductProfile,
    expected: EstablishedIdentity,
    permit: &'a ApprovedVerifyLocalCoreMcp,
    account: &'a [u8],
    dacl: ExactDacl,
}

fn revalidate_held(
    owner: &HeldProductProfile,
    expected: EstablishedIdentity,
    permit: &ApprovedVerifyLocalCoreMcp,
) -> Result<(), FirstRunRefusal> {
    let found = read_defaults_snapshot(owner)?;
    if !expected.matches(found.parent, found.directory, found.lock) {
        return Err(FirstRunRefusal::Unsafe);
    }
    permit.matches_held(found, owner.core_mcp_activation.as_ref())?;
    permit.revalidate_read()
}

impl CheckedReader<'_> {
    fn ensure_current(&self) -> Result<(), FirstRunRefusal> {
        revalidate_held(self.guard, self.expected, self.permit)
    }

    fn observe_file(&self, file: &File, extent: usize) -> Result<FileOrigin, FirstRunRefusal> {
        let identity = observe_record_file(file, extent as i64, self.account, &self.dacl)?;
        let index = ntfs_index(file)?;
        if !belongs(self.expected, identity) {
            return Err(FirstRunRefusal::Unsafe);
        }
        Ok(FileOrigin { identity, index })
    }

    fn probe(&self, slot: RecordSlot, leaf: Leaf<'_>) -> Result<Option<File>, FirstRunRefusal> {
        self.ensure_current()?;
        let found = open_leaf(&self.guard.directory, slot, leaf).map_err(LeafError::reason)?;
        self.ensure_current()?;
        Ok(found)
    }

    fn open_bound(
        &self,
        named: File,
        slot: RecordSlot,
        extent: usize,
        expected: Option<FileOrigin>,
    ) -> Result<BoundRead, FirstRunRefusal> {
        self.ensure_current()?;
        let origin = self.observe_file(&named, extent)?;
        if expected.is_some_and(|want| !same_file(want, origin)) {
            return Err(FirstRunRefusal::Unsafe);
        }
        self.ensure_current()?;
        let access = readonly_by_id(&named, origin.index)?;
        let bound = BoundRead {
            _named: named,
            access,
            origin,
        };
        self.confirm_namespace(&bound, slot, extent)?;
        Ok(bound)
    }

    fn confirm_namespace(
        &self,
        bound: &BoundRead,
        slot: RecordSlot,
        extent: usize,
    ) -> Result<(), FirstRunRefusal> {
        self.ensure_current()?;
        if !same_file(self.observe_file(&bound.access, extent)?, bound.origin) {
            return Err(FirstRunRefusal::Unsafe);
        }
        let named = self
            .probe(slot, Leaf::Probe)?
            .ok_or(FirstRunRefusal::Unsafe)?;
        if !same_file(self.observe_file(&named, extent)?, bound.origin) {
            return Err(FirstRunRefusal::Unsafe);
        }
        self.ensure_current()
    }

    fn read_checked(
        &self,
        held: &mut BoundRead,
        slot: RecordSlot,
        target: &mut [u8],
    ) -> Result<(), FirstRunRefusal> {
        use FirstRunRefusal::{Unavailable, Unsafe};

        self.confirm_namespace(held, slot, target.len())?;
        held.access
            .seek(SeekFrom::Start(0))
            .map_err(|_| Unavailable)?;
        self.ensure_current()?;
        held.access.read_exact(target).map_err(|_| Unavailable)?;
        self.ensure_current()?;
        if held.access.read(&mut [0; 1]).map_err(|_| Unavailable)? != 0 {
            return Err(Unsafe);
        }
        self.confirm_namespace(held, slot, target.len())
    }

    fn require_no_pending(&self) -> Result<(), FirstRunRefusal> {
        for slot in [RecordSlot::CoreMcpBirth, RecordSlot::CoreMcp] {
            if self.probe(slot, Leaf::ProbeStage)?.is_some() {
                return Err(FirstRunRefusal::Occupied);
            }
        }
        Ok(())
    }
}

pub(in crate::windows) fn verify(
    guard: &HeldProductProfile,
    permit: ApprovedVerifyLocalCoreMcp,
) -> Result<VerifiedLocalCoreMcp<'_>, VerifyLocalMcpError> {
    use FirstRunRefusal::Unsafe;
    use VerifyLocalMcpError::{NoForwardReceipt, NotVerified};

    permit
        .matches_activation(guard.core_mcp_activation.as_ref())
        .map_err(NotVerified)?;
    permit.revalidate_read().map_err(NotVerified)?;
    let expected = read_defaults_snapshot(guard).map_err(NotVerified)?;
    let check = CheckedReader {
        guard,
        expected,
        permit: &permit,
        account: guard.parent.account.checked_bytes().map_err(NotVerified)?,
        dacl: ExactDacl::for_object(&guard.parent.account, Role::Lock).map_err(NotVerified)?,
    };
    check.require_no_pending().map_err(NotVerified)?;
    let receipt_slot = RecordSlot::CoreMcpBirth;
    let named_receipt = check
        .probe(receipt_slot, Leaf::Probe)
        .map_err(NotVerified)?
        .ok_or(NoForwardReceipt)?;
    // Receipt has no bearer; this is the only file for which an observed
    // metadata identity, rather than a prior key ID, grants a data open.
    let mut receipt = check
        .open_bound(named_receipt, receipt_slot, RECEIPT_LEN, None)
        .map_err(NotVerified)?;
    let mut data = [0u8; RECEIPT_LEN];
    check
        .read_checked(&mut receipt, receipt_slot, &mut data)
        .map_err(NotVerified)?;
    let birth = decode_receipt(&data, check.expected, receipt.origin.identity)
        .ok_or(NotVerified(Unsafe))?;
    check.require_no_pending().map_err(NotVerified)?;
    let key_slot = RecordSlot::CoreMcp;
    let named_key = check
        .probe(key_slot, Leaf::Probe)
        .map_err(NotVerified)?
        .ok_or(NotVerified(Unsafe))?;
    // Unknown protected-looking key leaves never get a data-capable open.
    let mut key = check
        .open_bound(named_key, key_slot, birth.extent, Some(birth.key))
        .map_err(NotVerified)?;
    check.require_no_pending().map_err(NotVerified)?;
    let mut packet = [0u8; RECORD_CAP];
    let packet = &mut packet[..birth.extent];
    check
        .read_checked(&mut key, key_slot, packet)
        .map_err(NotVerified)?;
    if hash(packet).map_err(NotVerified)? != birth.digests.packet {
        return Err(NotVerified(Unsafe));
    }
    let ciphertext = ciphertext(packet).ok_or(NotVerified(Unsafe))?;
    check
        .confirm_namespace(&receipt, receipt_slot, RECEIPT_LEN)
        .and_then(|()| check.confirm_namespace(&key, key_slot, birth.extent))
        .and_then(|()| check.require_no_pending())
        .map_err(NotVerified)?;
    let opened = open_qualified_dpapi(ciphertext).map_err(NotVerified)?;
    let validation = check.ensure_current().and_then(|()| {
        opened.with_plain(|plain| {
            let mut expected_prefix = [0u8; PLAIN_LEN];
            bind_plain_identity(&mut expected_prefix, check.expected, birth.key.identity)
                .ok_or(Unsafe)?;
            if plain[..SECRET_AT] != expected_prefix[..SECRET_AT]
                || hash(plain)? != birth.digests.plain
            {
                return Err(Unsafe);
            }
            Ok(())
        })
    });
    // Dispose of the only recovered plaintext even if validation refused.
    opened.finish().map_err(NotVerified)?;
    validation.map_err(NotVerified)?;
    check
        .confirm_namespace(&receipt, receipt_slot, RECEIPT_LEN)
        .and_then(|()| check.confirm_namespace(&key, key_slot, birth.extent))
        .and_then(|()| check.require_no_pending())
        .map_err(NotVerified)?;
    Ok(VerifiedLocalCoreMcp {
        _receipt: receipt,
        _key: key,
        owner: guard,
        expected,
        permit,
    })
}

pub(super) struct WrittenKey<'a> {
    pub(super) file: &'a mut File,
    pub(super) identity: Identity,
    pub(super) packet: &'a [u8],
    pub(super) digests: Digests,
}

pub(super) fn publish(
    guard: &HeldProductProfile,
    directory: &File,
    expected: EstablishedIdentity,
    permit: &ApprovedPrepareLocalCoreMcp,
    key: WrittenKey<'_>,
) -> Result<(), PrepareLocalMcpError> {
    use FirstRunRefusal::{Unavailable, Unsafe};
    use PrepareLocalMcpError::PublicationUnknown;

    let WrittenKey {
        file: key,
        identity: key_identity,
        packet,
        digests,
    } = key;

    // The protected key has already been renamed and reconfirmed on its
    // exclusive original handle. All failures now leave an uncertain birth.
    let current = ExistingWriteScope::CoreMcp(permit);
    check_profile_scope(guard, expected, current).map_err(PublicationUnknown)?;
    let account = guard
        .parent
        .account
        .checked_bytes()
        .map_err(PublicationUnknown)?;
    let dacl =
        ExactDacl::for_object(&guard.parent.account, Role::Lock).map_err(PublicationUnknown)?;
    let index = ntfs_index(key).map_err(PublicationUnknown)?;
    if observe_record_file(key, packet.len() as i64, account, &dacl).map_err(PublicationUnknown)?
        != key_identity
    {
        return Err(PublicationUnknown(Unsafe));
    }
    let slot = RecordSlot::CoreMcpBirth;
    check_profile_scope(guard, expected, current).map_err(PublicationUnknown)?;
    let born = open_leaf(
        directory,
        slot,
        Leaf::Stage {
            account,
            dacl: &dacl,
            permit: RecordPermit::CoreMcpBirth(permit),
        },
    );
    let mut born = born
        .map_err(|error| PublicationUnknown(error.reason()))?
        .ok_or(PublicationUnknown(Unavailable))?;
    let receipt_id = observe_record_file(&born, 0, account, &dacl).map_err(PublicationUnknown)?;
    let bytes = encode_receipt(
        expected,
        receipt_id,
        FileOrigin {
            identity: key_identity,
            index,
        },
        packet.len(),
        digests,
    )
    .ok_or(PublicationUnknown(Unsafe))?;
    check_profile_scope(guard, expected, current).map_err(PublicationUnknown)?;
    born.write_all(&bytes)
        .and_then(|()| born.sync_all())
        .map_err(|_| PublicationUnknown(Unavailable))?;
    verify_receipt_written(&mut born, receipt_id, &bytes, account, &dacl)
        .map_err(PublicationUnknown)?;
    let rename = rename_input(slot);
    check_profile_scope(guard, expected, current).map_err(PublicationUnknown)?;
    publish_without_replace(&born, &rename).map_err(PublicationUnknown)?;
    born.sync_all()
        .map_err(|_| PublicationUnknown(Unavailable))?;
    verify_receipt_written(&mut born, receipt_id, &bytes, account, &dacl)
        .map_err(PublicationUnknown)?;
    super::verify_ciphertext(key, key_identity, packet, account, &dacl)
        .map_err(PublicationUnknown)?;
    check_profile_scope(guard, expected, current).map_err(PublicationUnknown)
}

fn verify_receipt_written(
    receipt: &mut File,
    id: Identity,
    expected: &[u8; RECEIPT_LEN],
    account: &[u8],
    dacl: &ExactDacl,
) -> Result<(), FirstRunRefusal> {
    use FirstRunRefusal::{Unavailable, Unsafe};

    if observe_record_file(receipt, RECEIPT_LEN as i64, account, dacl)? != id {
        return Err(Unsafe);
    }
    let mut saved = [0u8; RECEIPT_LEN];
    receipt.seek(SeekFrom::Start(0)).map_err(|_| Unavailable)?;
    receipt.read_exact(&mut saved).map_err(|_| Unavailable)?;
    if saved != *expected || receipt.read(&mut [0; 1]).map_err(|_| Unavailable)? != 0 {
        return Err(Unsafe);
    }
    if observe_record_file(receipt, RECEIPT_LEN as i64, account, dacl)? != id {
        return Err(Unsafe);
    }
    Ok(())
}

fn belongs(profile: EstablishedIdentity, identity: Identity) -> bool {
    profile.is_consistent()
        && identity.is_distinct_child_of(profile.directory)
        && identity != profile.parent
        && identity != profile.lock
}

fn encode_receipt(
    profile: EstablishedIdentity,
    receipt: Identity,
    key: FileOrigin,
    extent: usize,
    digests: Digests,
) -> Option<[u8; RECEIPT_LEN]> {
    if !belongs(profile, receipt)
        || !belongs(profile, key.identity)
        || key.identity == receipt
        || !(PREFIX + 1..=RECORD_CAP).contains(&extent)
        || key.index == 0
    {
        return None;
    }
    let mut bytes = [0u8; RECEIPT_LEN];
    bytes[..16].copy_from_slice(MARK);
    bytes[16..24].copy_from_slice(&profile.parent.volume.to_le_bytes());
    bytes[24..40].copy_from_slice(&profile.parent.id);
    bytes[40..56].copy_from_slice(&profile.directory.id);
    bytes[56..72].copy_from_slice(&profile.lock.id);
    bytes[72..88].copy_from_slice(&key.identity.id);
    bytes[88..104].copy_from_slice(&receipt.id);
    bytes[104..112].copy_from_slice(&key.index.to_le_bytes());
    bytes[112..116].copy_from_slice(&(extent as u32).to_le_bytes());
    bytes[120..152].copy_from_slice(&digests.packet);
    bytes[152..184].copy_from_slice(&digests.plain);
    Some(bytes)
}

fn decode_receipt(
    bytes: &[u8; RECEIPT_LEN],
    profile: EstablishedIdentity,
    receipt: Identity,
) -> Option<BirthReceipt> {
    let key = FileOrigin {
        identity: Identity {
            volume: profile.parent.volume,
            id: bytes[72..88].try_into().ok()?,
        },
        index: u64::from_le_bytes(bytes[104..112].try_into().ok()?),
    };
    let extent = u32::from_le_bytes(bytes[112..116].try_into().ok()?) as usize;
    let digests = Digests {
        packet: bytes[120..152].try_into().ok()?,
        plain: bytes[152..184].try_into().ok()?,
    };
    let expected = encode_receipt(profile, receipt, key, extent, digests)?;
    if bytes != &expected {
        return None;
    }
    Some(BirthReceipt {
        key,
        extent,
        digests,
    })
}

fn ciphertext(record: &[u8]) -> Option<&[u8]> {
    if !(PREFIX + 1..=RECORD_CAP).contains(&record.len())
        || &record[..16] != CIPHER_MARK
        || record[20..24] != [0; 4]
        || u32::from_le_bytes(record[16..20].try_into().ok()?) as usize != record.len() - PREFIX
    {
        return None;
    }
    Some(&record[PREFIX..])
}

pub(super) fn hash(bytes: &[u8]) -> Result<[u8; 32], FirstRunRefusal> {
    if bytes.is_empty() || bytes.len() > RECORD_CAP {
        return Err(FirstRunRefusal::Unsafe);
    }
    let mut output = [0u8; 32];
    // SAFETY: documented SHA-256 pseudo-handle, no HMAC secret or provider
    // handle to release, exact readable extent and a disjoint 32-byte output.
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            null(),
            0,
            bytes.as_ptr(),
            bytes.len() as u32,
            output.as_mut_ptr(),
            32,
        )
    };
    if status == STATUS_SUCCESS {
        Ok(output)
    } else {
        Err(FirstRunRefusal::Unavailable)
    }
}

fn same_file(first: FileOrigin, second: FileOrigin) -> bool {
    first.identity == second.identity && first.index == second.index
}

fn ntfs_index(file: &File) -> Result<u64, FirstRunRefusal> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: an owned qualified local file and writable documented output.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(FirstRunRefusal::Unavailable);
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    if index == 0 {
        return Err(FirstRunRefusal::Unsafe);
    }
    Ok(index)
}

fn readonly_by_id(named: &File, index: u64) -> Result<File, FirstRunRefusal> {
    // The 64-bit field is its native NTFS bit pattern; never derived by
    // truncating FILE_ID_INFO. Start from zero, including unused union bytes.
    let mut native = FILE_ID_DESCRIPTOR_0::default();
    native.FileId = i64::from_ne_bytes(index.to_ne_bytes());
    let descriptor = FILE_ID_DESCRIPTOR {
        dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: FileIdType,
        Anonymous: native,
    };
    // SAFETY: retained on-volume metadata file, checked exact native file ID,
    // no creation, inheritance, backup, share-write/delete or name fallback.
    let opened = unsafe {
        OpenFileById(
            named.as_raw_handle(),
            &descriptor,
            FILE_GENERIC_READ,
            FILE_SHARE_READ,
            null(),
            FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_OPEN_REPARSE_POINT,
        )
    };
    if opened.is_null() || opened == INVALID_HANDLE_VALUE {
        return Err(FirstRunRefusal::Unavailable);
    }
    // SAFETY: documented success transfers a new, noninherited file handle.
    Ok(File::from(unsafe { OwnedHandle::from_raw_handle(opened) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(volume: u64, value: u8) -> Identity {
        Identity {
            volume,
            id: [value; 16],
        }
    }

    fn examples() -> (EstablishedIdentity, Identity, FileOrigin, Digests) {
        (
            EstablishedIdentity {
                parent: id(7, 1),
                directory: id(7, 2),
                lock: id(7, 3),
            },
            id(7, 4),
            FileOrigin {
                identity: id(7, 5),
                index: 340,
            },
            Digests {
                packet: [0x42; 32],
                plain: [0x24; 32],
            },
        )
    }

    #[test]
    fn receipt_roundtrips_only_the_bound_core_roles() {
        let (profile, receipt, key, digests) = examples();
        let bytes = encode_receipt(profile, receipt, key, 85, digests).unwrap();
        let decoded = decode_receipt(&bytes, profile, receipt).unwrap();
        assert!(decoded.key.identity == key.identity);
        assert_eq!(decoded.key.index, key.index);
        assert_eq!(decoded.extent, 85);
        assert_eq!(decoded.digests.packet, [0x42; 32]);
        assert_eq!(decoded.digests.plain, [0x24; 32]);
        assert!(decode_receipt(&bytes, profile, id(7, 6)).is_none());
        assert!(decode_receipt(&bytes, profile, id(8, 4)).is_none());
        let other = EstablishedIdentity {
            lock: id(7, 6),
            ..profile
        };
        assert!(decode_receipt(&bytes, other, receipt).is_none());
    }

    #[test]
    fn receipt_refuses_legacy_marker_reserved_data_and_ambiguous_binding() {
        let (profile, receipt, key, digests) = examples();
        let bytes = encode_receipt(profile, receipt, key, RECORD_CAP, digests).unwrap();
        let mut different = bytes;
        different[0] ^= 1;
        assert!(decode_receipt(&different, profile, receipt).is_none());
        different = bytes;
        different[119] = 1;
        assert!(decode_receipt(&different, profile, receipt).is_none());
        different = bytes;
        different[72..88].copy_from_slice(&receipt.id);
        assert!(decode_receipt(&different, profile, receipt).is_none());
        different = bytes;
        different[104..112].fill(0);
        assert!(decode_receipt(&different, profile, receipt).is_none());
        different = bytes;
        different[112..116].copy_from_slice(&((RECORD_CAP + 1) as u32).to_le_bytes());
        assert!(decode_receipt(&different, profile, receipt).is_none());
    }

    #[test]
    fn only_forward_exact_packet_extent_can_reach_platform_open() {
        let mut packet = [0u8; 27];
        packet[..16].copy_from_slice(CIPHER_MARK);
        packet[16..20].copy_from_slice(&3u32.to_le_bytes());
        assert_eq!(ciphertext(&packet), Some([0, 0, 0].as_slice()));
        let mut faulty = packet;
        faulty[13] ^= 1;
        assert!(ciphertext(&faulty).is_none());
        faulty = packet;
        faulty[21] = 1;
        assert!(ciphertext(&faulty).is_none());
        assert!(ciphertext(&packet[..26]).is_none());
    }
}
