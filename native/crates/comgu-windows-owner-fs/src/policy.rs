//! Pure validation and exact protected DACL representation.

use crate::{FirstRunError, FirstRunRefusal};

const MAX_SID: usize = 68;
const SID_HEADER: usize = 8;
const SYSTEM_SID: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
const SD_HEADER: usize = 20;
#[cfg(test)]
const SD_OWNER: usize = 4;
#[cfg(test)]
const SD_DACL: usize = 16;
const SE_DACL_PRESENT: u16 = 0x0004;
const SE_DACL_DEFAULTED: u16 = 0x0008;
const SE_DACL_PROTECTED: u16 = 0x1000;
const SE_DACL_AUTO_INHERITED: u16 = 0x0400;
const SE_SELF_RELATIVE: u16 = 0x8000;
const DACL_REQUIRED: u16 = SE_DACL_PRESENT | SE_DACL_PROTECTED;
const REQUIRED_CONTROL: u16 = DACL_REQUIRED | SE_SELF_RELATIVE;
pub(super) const ACL_HEADER: usize = 8;
const ACCESS_ACE_HEADER: usize = 8;
const MAX_DACL: usize = ACL_HEADER + 2 * ACCESS_ACE_HEADER + MAX_SID + SYSTEM_SID.len();
const MAX_DESCRIPTOR: usize = 4096;

#[repr(C, align(4))]
pub(super) struct AccountSid {
    bytes: [u8; MAX_SID],
    len: usize,
}

impl AccountSid {
    #[cfg(windows)]
    pub(super) fn from_observed_bytes(input: &[u8]) -> Result<Self, FirstRunRefusal> {
        if input.len() > MAX_SID {
            return Err(FirstRunRefusal::Unsafe);
        }
        let mut sid = Self {
            bytes: [0; MAX_SID],
            len: input.len(),
        };
        sid.bytes[..input.len()].copy_from_slice(input);
        sid.checked_bytes()?;
        Ok(sid)
    }

    /// Check representation, not account, seat, profile or token authority.
    pub(super) fn checked_bytes(&self) -> Result<&[u8], FirstRunRefusal> {
        let sid = self.bytes.get(..self.len).ok_or(FirstRunRefusal::Unsafe)?;
        if sid.len() < SID_HEADER || sid[0] != 1 || sid[1] == 0 || sid[1] > 15 {
            return Err(FirstRunRefusal::Unsafe);
        }
        if sid.len() != SID_HEADER + 4 * usize::from(sid[1]) || sid == SYSTEM_SID.as_slice() {
            return Err(FirstRunRefusal::Unsafe);
        }
        Ok(sid)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Role {
    Directory,
    Lock,
}

#[repr(C, align(4))]
pub(super) struct ExactDacl {
    bytes: [u8; MAX_DACL],
    len: usize,
}

impl ExactDacl {
    pub(super) fn for_object(account: &AccountSid, role: Role) -> Result<Self, FirstRunRefusal> {
        let flags = match role {
            Role::Directory => 0x03, // OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE
            Role::Lock => 0,
        };
        Self::for_exact_flags(account, flags)
    }

    /// The only private inherited settings-file shape; never used by lock
    /// or profile verification or by the protected creation path.
    pub(super) fn for_inherited_settings_file(
        account: &AccountSid,
    ) -> Result<Self, FirstRunRefusal> {
        Self::for_exact_flags(account, 0x10) // INHERITED_ACE, effective file ACEs only.
    }

    fn for_exact_flags(account: &AccountSid, flags: u8) -> Result<Self, FirstRunRefusal> {
        let account = account.checked_bytes()?;
        let mut bytes = [0; MAX_DACL];
        // ACL_REVISION (2), zero reserved header, exactly two ACCESS_ALLOWED_ACE.
        bytes[0] = 2;
        bytes[4] = 2;
        let end = write_ace(&mut bytes, ACL_HEADER, &SYSTEM_SID, flags);
        let end = write_ace(&mut bytes, end, account, flags);
        bytes[2..4].copy_from_slice(&(end as u16).to_le_bytes());
        Ok(Self { bytes, len: end })
    }

    pub(super) fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    pub(super) fn header_matches(&self, revision: u8, size: u16, count: u16) -> bool {
        revision == 2 && usize::from(size) == self.len && count == 2
    }

    pub(super) fn aces(&self) -> [(u32, usize, &[u8]); 2] {
        let second = ACL_HEADER + ACCESS_ACE_HEADER + SYSTEM_SID.len();
        [
            (0, ACL_HEADER, &self.bytes[ACL_HEADER..second]),
            (1, second, &self.bytes[second..self.len]),
        ]
    }
}

fn write_ace(bytes: &mut [u8], start: usize, sid: &[u8], flags: u8) -> usize {
    let size = ACCESS_ACE_HEADER + sid.len();
    // ACCESS_ALLOWED_ACE_TYPE = 0; ACCESS_MASK = FILE_ALL_ACCESS.
    bytes[start + 1] = flags;
    bytes[start + 2..start + 4].copy_from_slice(&(size as u16).to_le_bytes());
    bytes[start + 4..start + 8].copy_from_slice(&0x001f_01ff_u32.to_le_bytes());
    bytes[start + ACCESS_ACE_HEADER..start + size].copy_from_slice(sid);
    start + size
}

pub(super) fn descriptor_extent_is_bounded(len: usize) -> bool {
    (SD_HEADER..=MAX_DESCRIPTOR).contains(&len)
}

pub(super) fn creation_descriptor_flags_match(revision: u32, control: u16) -> bool {
    revision == 1
        && control & (DACL_REQUIRED | SE_DACL_DEFAULTED | SE_SELF_RELATIVE) == DACL_REQUIRED
}

#[derive(Clone, Copy)]
pub(super) enum CreateRefusal {
    BeforeCall(FirstRunRefusal),
    KnownCollision,
    Indeterminate(FirstRunRefusal),
}

impl CreateRefusal {
    pub(super) fn first_child(self) -> FirstRunError {
        match self {
            Self::BeforeCall(reason) => FirstRunError::NoNewRoot(reason),
            Self::KnownCollision => FirstRunError::NoNewRoot(FirstRunRefusal::Occupied),
            Self::Indeterminate(reason) => FirstRunError::MayHaveLeftInertObjects(reason),
        }
    }

    pub(super) fn after_root(self) -> FirstRunError {
        let reason = match self {
            Self::KnownCollision => FirstRunRefusal::Occupied,
            Self::BeforeCall(reason) | Self::Indeterminate(reason) => reason,
        };
        FirstRunError::MayHaveLeftInertObjects(reason)
    }
}

/// Validated owner and DACL extents within a self-relative OS descriptor.
/// Input offsets are never used as pointers, and the spans cannot overlap.
pub(super) fn descriptor_layout_matches(
    revision: u32,
    flags: u16,
    size: usize,
    owner: usize,
    owner_len: usize,
    acl: usize,
    acl_len: usize,
) -> bool {
    descriptor_layout_matches_flags(
        revision,
        flags,
        size,
        owner,
        owner_len,
        acl,
        acl_len,
        REQUIRED_CONTROL,
        SE_DACL_DEFAULTED,
    )
}

/// Separate settings-file-only acceptance. The inherited shape must be
/// auto-inherited and not protected; both allowed ACEs are exact independently.
pub(super) fn inherited_settings_descriptor_layout_matches(
    revision: u32,
    flags: u16,
    size: usize,
    owner: usize,
    owner_len: usize,
    acl: usize,
    acl_len: usize,
) -> bool {
    descriptor_layout_matches_flags(
        revision,
        flags,
        size,
        owner,
        owner_len,
        acl,
        acl_len,
        SE_SELF_RELATIVE | SE_DACL_PRESENT | SE_DACL_AUTO_INHERITED,
        SE_DACL_DEFAULTED | SE_DACL_PROTECTED,
    )
}

#[allow(clippy::too_many_arguments)]
fn descriptor_layout_matches_flags(
    revision: u32,
    flags: u16,
    size: usize,
    owner: usize,
    owner_len: usize,
    acl: usize,
    acl_len: usize,
    required: u16,
    forbidden: u16,
) -> bool {
    if !descriptor_extent_is_bounded(size)
        || revision != 1
        || flags & required != required
        || flags & forbidden != 0
        || owner < SD_HEADER
        || acl < SD_HEADER
        || !owner.is_multiple_of(4)
        || !acl.is_multiple_of(4)
    {
        return false;
    }
    let owner_end = owner.checked_add(owner_len);
    let acl_end = acl.checked_add(acl_len);
    let (Some(owner_end), Some(acl_end)) = (owner_end, acl_end) else {
        return false;
    };
    owner_end <= size && acl_end <= size && (owner_end <= acl || acl_end <= owner)
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Identity {
    pub(super) volume: u64,
    pub(super) id: [u8; 16],
}

impl Identity {
    pub(super) fn is_known(self) -> bool {
        self.volume != 0 && self.id != [0; 16]
    }

    pub(super) fn is_distinct_child_of(self, parent: Self) -> bool {
        self.is_known() && parent.is_known() && self.volume == parent.volume && self != parent
    }
}

/// Role-specific identity evidence from a separately validated established v5
/// setup. The tuple compares held objects; it is not a marker or authority.
#[derive(Clone, Copy)]
pub(super) struct EstablishedIdentity {
    pub(super) parent: Identity,
    pub(super) directory: Identity,
    pub(super) lock: Identity,
}

impl EstablishedIdentity {
    pub(super) fn is_consistent(self) -> bool {
        self.directory.is_distinct_child_of(self.parent)
            && self.lock.is_distinct_child_of(self.directory)
            && self.lock != self.parent
    }

    pub(super) fn matches(self, parent: Identity, directory: Identity, lock: Identity) -> bool {
        self.is_consistent()
            && self.parent == parent
            && self.directory == directory
            && self.lock == lock
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic account-shaped bytes; never used for an OS call.
    const ACCOUNT: [u8; 24] = [
        1, 4, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0, 10, 0, 0, 0, 20, 0, 0, 0, 30, 0, 0, 0,
    ];

    fn sid(bytes: &[u8]) -> AccountSid {
        let mut out = AccountSid {
            bytes: [0; MAX_SID],
            len: bytes.len(),
        };
        out.bytes[..bytes.len()].copy_from_slice(bytes);
        out
    }

    #[test]
    fn inherited_settings_acceptance_is_exact_and_does_not_relax_profile_policy() {
        let account = sid(&ACCOUNT);
        let inherited = ExactDacl::for_inherited_settings_file(&account).unwrap();
        let protected = ExactDacl::for_object(&account, Role::Lock).unwrap();
        assert_eq!(inherited.as_bytes().len(), protected.as_bytes().len());
        for ((_, offset, new), (_, old_offset, old)) in
            inherited.aces().into_iter().zip(protected.aces())
        {
            assert_eq!(offset, old_offset);
            assert_eq!(new[1], 0x10);
            assert_eq!(old[1], 0);
            assert_eq!(new[0], old[0]);
            assert_eq!(&new[2..], &old[2..]);
        }
        let size = SD_HEADER + ACCOUNT.len() + inherited.as_bytes().len();
        let owner = SD_HEADER;
        let acl = owner + ACCOUNT.len();
        let control = SE_SELF_RELATIVE | SE_DACL_PRESENT | SE_DACL_AUTO_INHERITED;
        assert!(inherited_settings_descriptor_layout_matches(
            1,
            control,
            size,
            owner,
            ACCOUNT.len(),
            acl,
            inherited.as_bytes().len()
        ));
        assert!(!descriptor_layout_matches(
            1,
            control,
            size,
            owner,
            ACCOUNT.len(),
            acl,
            inherited.as_bytes().len()
        ));
        for flags in [
            control | SE_DACL_DEFAULTED,
            control | SE_DACL_PROTECTED,
            control & !SE_DACL_AUTO_INHERITED,
            control & !SE_DACL_PRESENT,
        ] {
            assert!(!inherited_settings_descriptor_layout_matches(
                1,
                flags,
                size,
                owner,
                ACCOUNT.len(),
                acl,
                inherited.as_bytes().len()
            ));
        }
        assert!(!inherited_settings_descriptor_layout_matches(
            1,
            control,
            size,
            owner,
            ACCOUNT.len(),
            owner,
            inherited.as_bytes().len()
        ));
    }

    fn descriptor_matches(descriptor: &[u8], account: &[u8], dacl: &ExactDacl) -> bool {
        if !descriptor_extent_is_bounded(descriptor.len()) {
            return false;
        }
        let flags = u16::from_le_bytes([descriptor[2], descriptor[3]]);
        let owner = u32::from_le_bytes(descriptor[SD_OWNER..SD_OWNER + 4].try_into().unwrap());
        let acl = u32::from_le_bytes(descriptor[SD_DACL..SD_DACL + 4].try_into().unwrap());
        let (owner, acl) = (owner as usize, acl as usize);
        if !descriptor_layout_matches(
            u32::from(descriptor[0]),
            flags,
            descriptor.len(),
            owner,
            account.len(),
            acl,
            dacl.as_bytes().len(),
        ) {
            return false;
        }
        let observed = &descriptor[acl..acl + dacl.as_bytes().len()];
        let size = u16::from_le_bytes([observed[2], observed[3]]);
        let count = u16::from_le_bytes([observed[4], observed[5]]);
        dacl.header_matches(observed[0], size, count)
            && &descriptor[owner..owner + account.len()] == account
            && dacl
                .aces()
                .into_iter()
                .all(|(_, start, ace)| &observed[start..start + ace.len()] == ace)
    }

    fn descriptor(role: Role) -> ([u8; 160], ExactDacl, usize) {
        let mut bytes = [0; 160];
        let acl = ExactDacl::for_object(&sid(&ACCOUNT), role).unwrap();
        let acl_offset = SD_HEADER + ACCOUNT.len();
        let end = acl_offset + acl.as_bytes().len();
        bytes[0] = 1;
        bytes[2..4].copy_from_slice(&REQUIRED_CONTROL.to_le_bytes());
        bytes[4..8].copy_from_slice(&(SD_HEADER as u32).to_le_bytes());
        bytes[16..20].copy_from_slice(&(acl_offset as u32).to_le_bytes());
        bytes[20..acl_offset].copy_from_slice(&ACCOUNT);
        bytes[acl_offset..end].copy_from_slice(acl.as_bytes());
        (bytes, acl, end)
    }

    #[test]
    fn sid_representation_requires_exact_bounded_non_system_account_bytes() {
        assert_eq!(sid(&ACCOUNT).checked_bytes(), Ok(ACCOUNT.as_slice()));
        assert_eq!(
            sid(&ACCOUNT[..11]).checked_bytes(),
            Err(FirstRunRefusal::Unsafe)
        );
        assert_eq!(
            sid(&SYSTEM_SID).checked_bytes(),
            Err(FirstRunRefusal::Unsafe)
        );
        let excessive = [1, 16, 0, 0, 0, 0, 0, 5];
        assert_eq!(
            sid(&excessive).checked_bytes(),
            Err(FirstRunRefusal::Unsafe)
        );
    }

    #[test]
    fn protection_and_owner_and_exact_two_ace_bytes_are_all_required() {
        let (valid, acl, used) = descriptor(Role::Directory);
        assert!(descriptor_matches(&valid[..used], &ACCOUNT, &acl));
        assert!(!descriptor_matches(&valid[..used], &SYSTEM_SID, &acl));
        for bad in [
            REQUIRED_CONTROL & !SE_DACL_PROTECTED,
            REQUIRED_CONTROL & !SE_DACL_PRESENT,
            REQUIRED_CONTROL | SE_DACL_DEFAULTED,
            REQUIRED_CONTROL & !SE_SELF_RELATIVE,
        ] {
            let mut changed = valid;
            changed[2..4].copy_from_slice(&bad.to_le_bytes());
            assert!(!descriptor_matches(&changed[..used], &ACCOUNT, &acl));
        }
        let mut changed = valid;
        changed[SD_DACL..SD_DACL + 4].fill(0);
        assert!(!descriptor_matches(&changed[..used], &ACCOUNT, &acl));
        let mut changed = valid;
        changed[SD_OWNER..SD_OWNER + 4].copy_from_slice(&(SD_HEADER as u32 + 1).to_le_bytes());
        assert!(!descriptor_matches(&changed[..used], &ACCOUNT, &acl));
        let mut changed = valid;
        changed[SD_OWNER..SD_OWNER + 4].copy_from_slice(&valid[SD_DACL..SD_DACL + 4]);
        assert!(!descriptor_matches(&changed[..used], &ACCOUNT, &acl));
        assert!(!descriptor_matches(&valid[..used - 1], &ACCOUNT, &acl));
    }

    #[test]
    fn lock_dacl_cannot_inherit_directory_aces_or_include_other_rights() {
        let (valid, lock_acl, used) = descriptor(Role::Lock);
        assert!(descriptor_matches(&valid[..used], &ACCOUNT, &lock_acl));
        let dir_acl = ExactDacl::for_object(&sid(&ACCOUNT), Role::Directory).unwrap();
        assert!(!descriptor_matches(&valid[..used], &ACCOUNT, &dir_acl));
        let mut changed = valid;
        changed[SD_HEADER + ACCOUNT.len() + ACL_HEADER + 4] ^= 0x01;
        assert!(!descriptor_matches(&changed[..used], &ACCOUNT, &lock_acl));
        let mut changed = valid;
        changed[SD_HEADER + ACCOUNT.len() + 4] = 3;
        assert!(!descriptor_matches(&changed[..used], &ACCOUNT, &lock_acl));
    }

    #[test]
    fn create_descriptor_must_be_absolute_explicit_and_protected_before_any_call() {
        assert!(creation_descriptor_flags_match(1, DACL_REQUIRED));
        assert!(!creation_descriptor_flags_match(2, DACL_REQUIRED));
        assert!(!creation_descriptor_flags_match(1, SE_DACL_PROTECTED));
        assert!(!creation_descriptor_flags_match(1, SE_DACL_PRESENT));
        let defaulted = DACL_REQUIRED | SE_DACL_DEFAULTED;
        assert!(!creation_descriptor_flags_match(1, defaulted));
        assert!(!creation_descriptor_flags_match(1, REQUIRED_CONTROL));
    }

    #[test]
    fn first_create_and_followup_refusals_do_not_hide_possible_mutation() {
        use FirstRunError::{MayHaveLeftInertObjects, NoNewRoot};
        use FirstRunRefusal::{Occupied, Unavailable, Unsafe};

        assert_eq!(
            CreateRefusal::BeforeCall(Unsafe).first_child(),
            NoNewRoot(Unsafe)
        );
        let collision = CreateRefusal::KnownCollision.first_child();
        assert_eq!(collision, NoNewRoot(Occupied));
        assert_eq!(
            CreateRefusal::Indeterminate(Unavailable).first_child(),
            MayHaveLeftInertObjects(Unavailable)
        );
        assert_eq!(
            CreateRefusal::BeforeCall(Unsafe).after_root(),
            MayHaveLeftInertObjects(Unsafe)
        );
        assert_eq!(
            CreateRefusal::KnownCollision.after_root(),
            MayHaveLeftInertObjects(Occupied)
        );
        assert_eq!(
            CreateRefusal::Indeterminate(Unavailable).after_root(),
            MayHaveLeftInertObjects(Unavailable)
        );
    }

    #[test]
    fn established_profile_checks_bind_all_three_roles_without_adopting_a_replacement() {
        let parent = Identity {
            volume: 7,
            id: [1; 16],
        };
        let directory = Identity {
            volume: 7,
            id: [2; 16],
        };
        let lock = Identity {
            volume: 7,
            id: [3; 16],
        };
        let expected = EstablishedIdentity {
            parent,
            directory,
            lock,
        };
        assert!(expected.matches(parent, directory, lock));
        assert!(!expected.matches(parent, lock, directory));
        assert!(!expected.matches(lock, directory, parent));
        let another_lock = Identity {
            id: [4; 16],
            ..lock
        };
        assert!(!expected.matches(parent, directory, another_lock));
        let duplicate_lock = EstablishedIdentity {
            lock: parent,
            ..expected
        };
        assert!(!duplicate_lock.is_consistent());
        let other_volume = EstablishedIdentity {
            lock: Identity { volume: 8, ..lock },
            ..expected
        };
        assert!(!other_volume.is_consistent());
    }

    #[test]
    fn identity_is_not_qualified_by_name_or_volume_alone() {
        let parent = Identity {
            volume: 10,
            id: [1; 16],
        };
        let child = Identity {
            volume: 10,
            id: [2; 16],
        };
        assert!(child.is_distinct_child_of(parent));
        assert!(!parent.is_distinct_child_of(parent));
        assert!(
            !Identity {
                volume: 11,
                ..child
            }
            .is_distinct_child_of(parent)
        );
        assert!(
            !Identity {
                id: [0; 16],
                ..child
            }
            .is_distinct_child_of(parent)
        );
    }
}
