//! Bounded decoding of reported v4 NSIS registration values. These reports
//! are not a registry observation, a selection, or install/rollback authority.
//! A future installer still needs a trusted same-account hive reader and a
//! separate binder for the currently held filesystem lineage.

#![forbid(unsafe_code)]

use super::{
    CompetitorRecord, DisplayVersion, KeyPresence, Record, RecordKey, RegistryField, RegistryView,
};

const REG_SZ: u32 = 1;
const MAX_LOCATION_BYTES: usize = 65_534;
const MAX_VERSION_BYTES: usize = 32;

/// Exact initialized bytes reported by the reader, before trimming, repairing
/// or expanding anything. No key handle, path or authorization is accepted.
pub struct RawRegistryValue<'a> {
    pub kind: u32,
    pub bytes: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureError {
    UnobservedView,
    OtherView,
    WrongRoles,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldState {
    LeafMissing,
    ValueMissing,
    NotObserved,
    Malformed,
    Present,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comparison {
    AgreeingReports,
    DifferentReports,
    Unavailable,
    CompetitorReported,
}

#[derive(PartialEq, Eq)]
enum Field<T> {
    LeafMissing,
    ValueMissing,
    NotObserved,
    Malformed,
    Present(T),
}

impl<T> Field<T> {
    fn state(&self) -> FieldState {
        match self {
            Self::LeafMissing => FieldState::LeafMissing,
            Self::ValueMissing => FieldState::ValueMissing,
            Self::NotObserved => FieldState::NotObserved,
            Self::Malformed => FieldState::Malformed,
            Self::Present(_) => FieldState::Present,
        }
    }

    fn comparable(&self) -> bool {
        !matches!(self, Self::NotObserved | Self::Malformed)
    }
}

#[derive(PartialEq, Eq)]
struct UnboundLocation<'a>(&'a [u8]);

#[derive(PartialEq, Eq)]
struct ReportedVersion<'a> {
    bytes: &'a [u8],
    label: DisplayVersion,
}

/// Keeps the validated raw values private for exact byte comparison only. Even
/// agreeing reports with both leaves missing do not prove no previous install.
///
/// ```compile_fail
/// use comgu_install_identity::lineage::reported_registration::RegistrationReport;
/// fn raw(report: RegistrationReport<'_>) {
///     let _ = report.location;
/// }
/// ```
pub struct RegistrationReport<'a> {
    location: Field<UnboundLocation<'a>>,
    version: Field<ReportedVersion<'a>>,
    competitor: KeyPresence,
}

impl<'a> RegistrationReport<'a> {
    /// The fixed roles are InstallLocation from [super::V417_LOCATION_KEY],
    /// DisplayVersion from [super::V417_UNINSTALL_KEY], and key presence only
    /// from [super::COMPETING_UNINSTALL_KEY]. The role and view are reports.
    ///
    /// At this raw boundary, use [RegistryField::KeyPresentIncomplete] for a
    /// leaf known present without its required value. Use FieldPresent for any
    /// returned bytes (even malformed), and NotObserved for a failed query.
    pub fn decode(
        view: RegistryView,
        location: Record<RawRegistryValue<'a>>,
        version: Record<RawRegistryValue<'a>>,
        competitor: CompetitorRecord,
    ) -> Result<Self, CaptureError> {
        match view {
            RegistryView::CurrentUser64 => {}
            RegistryView::Other => return Err(CaptureError::OtherView),
            RegistryView::Unobservable => return Err(CaptureError::UnobservedView),
        }
        if location.key != RecordKey::InstallLocation
            || version.key != RecordKey::UninstallIdentity
            || competitor.key != RecordKey::CompetingUninstall
        {
            return Err(CaptureError::WrongRoles);
        }

        Ok(Self {
            location: decode_field(location.value, decode_location),
            version: decode_field(version.value, decode_version),
            competitor: competitor.presence,
        })
    }

    pub fn location_state(&self) -> FieldState {
        self.location.state()
    }

    pub fn version_state(&self) -> FieldState {
        self.version.state()
    }

    pub fn reference_version_reported(&self) -> Option<bool> {
        match &self.version {
            Field::Present(version) => Some(version.label.0),
            _ => None,
        }
    }

    pub fn competitor(&self) -> KeyPresence {
        self.competitor
    }

    /// Compares only the supplied observations, with no path normalization. A
    /// known competing key is never treated as absent, even if the other values
    /// are unavailable. Matching reports do not imply freshness or exclusion
    /// of changes between samples.
    pub fn compare(&self, other: &RegistrationReport<'_>) -> Comparison {
        if [self.competitor, other.competitor].contains(&KeyPresence::Present) {
            return Comparison::CompetitorReported;
        }
        if [self.competitor, other.competitor].contains(&KeyPresence::NotObserved)
            || !self.location.comparable()
            || !self.version.comparable()
            || !other.location.comparable()
            || !other.version.comparable()
        {
            return Comparison::Unavailable;
        }
        if self.location == other.location && self.version == other.version {
            Comparison::AgreeingReports
        } else {
            Comparison::DifferentReports
        }
    }
}

fn decode_field<'a, T>(
    field: RegistryField<RawRegistryValue<'a>>,
    decode: impl FnOnce(RawRegistryValue<'a>) -> Option<T>,
) -> Field<T> {
    use RegistryField::{FieldPresent, KeyAbsent, KeyPresentIncomplete, NotObserved};

    match field {
        KeyAbsent => Field::LeafMissing,
        KeyPresentIncomplete => Field::ValueMissing,
        NotObserved => Field::NotObserved,
        FieldPresent(raw) => decode(raw).map_or(Field::Malformed, Field::Present),
    }
}

fn decode_location(value: RawRegistryValue<'_>) -> Option<UnboundLocation<'_>> {
    strict_reg_sz(value, MAX_LOCATION_BYTES).map(UnboundLocation)
}

fn decode_version(value: RawRegistryValue<'_>) -> Option<ReportedVersion<'_>> {
    let bytes = strict_reg_sz(value, MAX_VERSION_BYTES)?;
    let count = bytes.len() / 2;
    let mut units = [0; MAX_VERSION_BYTES / 2];
    for (unit, pair) in units.iter_mut().zip(bytes.chunks_exact(2)) {
        *unit = u16::from_le_bytes([pair[0], pair[1]]);
    }
    let label = DisplayVersion::from_reg_value(true, &units[..count]);
    Some(ReportedVersion { bytes, label })
}

fn strict_reg_sz(value: RawRegistryValue<'_>, limit: usize) -> Option<&[u8]> {
    if value.kind != REG_SZ || value.bytes.len() > limit {
        return None;
    }
    let (body, terminator) = value.bytes.split_last_chunk::<2>()?;
    let pairs = body.chunks_exact(2);
    if body.is_empty() || *terminator != [0, 0] || !pairs.remainder().is_empty() {
        return None;
    }
    let units = pairs.map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
    if char::decode_utf16(units).any(|item| !matches!(item, Ok(ch) if ch != '\0')) {
        return None;
    }
    Some(value.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use RegistryField::{FieldPresent, KeyAbsent, KeyPresentIncomplete, NotObserved};

    const V417: &[u8] = &[52, 0, 46, 0, 49, 0, 46, 0, 55, 0, 0, 0];
    const V418: &[u8] = &[52, 0, 46, 0, 49, 0, 46, 0, 56, 0, 0, 0];
    const V419: &[u8] = &[52, 0, 46, 0, 49, 0, 46, 0, 57, 0, 0, 0];

    type Input<'a> = RegistryField<RawRegistryValue<'a>>;

    fn typed(kind: u32, bytes: &[u8]) -> Input<'_> {
        FieldPresent(RawRegistryValue { kind, bytes })
    }

    fn raw(bytes: &[u8]) -> Input<'_> {
        typed(REG_SZ, bytes)
    }

    fn record(key: RecordKey, value: Input<'_>) -> Record<RawRegistryValue<'_>> {
        Record { key, value }
    }

    fn competitor(presence: KeyPresence) -> CompetitorRecord {
        CompetitorRecord {
            key: RecordKey::CompetingUninstall,
            presence,
        }
    }

    fn probe<'a>(loc: Input<'a>, ver: Input<'a>, key: KeyPresence) -> RegistrationReport<'a> {
        RegistrationReport::decode(
            RegistryView::CurrentUser64,
            record(RecordKey::InstallLocation, loc),
            record(RecordKey::UninstallIdentity, ver),
            competitor(key),
        )
        .unwrap()
    }

    #[test]
    fn uses_fixed_record_roles_and_the_reported_hkcu64_view() {
        use CaptureError::{OtherView, UnobservedView, WrongRoles};
        use RegistryView::{CurrentUser64, Other, Unobservable};

        let loc = || record(RecordKey::UninstallIdentity, raw(b"X\0\0\0"));
        let ver = || record(RecordKey::UninstallIdentity, raw(V417));
        let other = competitor(KeyPresence::Absent);
        let decode = |view| RegistrationReport::decode(view, loc(), ver(), other);
        assert_eq!(decode(CurrentUser64).err(), Some(WrongRoles));
        assert_eq!(decode(Unobservable).err(), Some(UnobservedView));
        assert_eq!(decode(Other).err(), Some(OtherView));

        let wrong = CompetitorRecord {
            key: RecordKey::Other,
            presence: KeyPresence::Absent,
        };
        let result = RegistrationReport::decode(
            CurrentUser64,
            record(RecordKey::InstallLocation, KeyAbsent),
            ver(),
            wrong,
        );
        assert_eq!(result.err(), Some(WrongRoles));
    }

    #[test]
    fn reports_leaf_absence_value_absence_and_missing_observation_separately() {
        let leaf = probe(KeyAbsent, KeyPresentIncomplete, KeyPresence::Absent);
        assert_eq!(leaf.location_state(), FieldState::LeafMissing);
        assert_eq!(leaf.version_state(), FieldState::ValueMissing);
        assert_eq!(leaf.reference_version_reported(), None);

        let unread = probe(KeyPresentIncomplete, NotObserved, KeyPresence::NotObserved);
        assert_eq!(unread.location_state(), FieldState::ValueMissing);
        assert_eq!(unread.version_state(), FieldState::NotObserved);
        assert!(matches!(unread.competitor(), KeyPresence::NotObserved));
        assert_eq!(unread.compare(&unread), Comparison::Unavailable);
        let missing_value = || KeyPresentIncomplete;
        let no_value = probe(missing_value(), missing_value(), KeyPresence::Absent);
        assert_eq!(leaf.compare(&no_value), Comparison::DifferentReports);
    }

    #[test]
    fn only_well_formed_bounded_reg_sz_counts_as_present() {
        let malformed: &[&[u8]] = &[
            b"",
            b"\0\0",
            b"X\0",
            b"X\0\0",
            b"X\0\0\0\0\0",
            b"X\0\0\0Y\0\0\0",
            &[0, 0xd8, 0, 0],
            &[0, 0xdc, 0, 0],
        ];
        for bytes in malformed {
            let report = probe(raw(bytes), raw(bytes), KeyPresence::Absent);
            assert_eq!(report.location_state(), FieldState::Malformed);
            assert_eq!(report.version_state(), FieldState::Malformed);
            assert_eq!(report.compare(&report), Comparison::Unavailable);
        }
        let bad_type = typed(2, V417);
        let pair = raw(&[0x3d, 0xd8, 0, 0xde, 0, 0]);
        let report = probe(pair, bad_type, KeyPresence::Absent);
        assert_eq!(report.location_state(), FieldState::Present);
        assert_eq!(report.version_state(), FieldState::Malformed);

        let mut longest = b"X\0".repeat(MAX_LOCATION_BYTES / 2 - 1);
        longest.extend_from_slice(b"\0\0");
        let report = probe(raw(&longest), raw(&longest), KeyPresence::Absent);
        assert_eq!(report.location_state(), FieldState::Present);
        assert_eq!(report.version_state(), FieldState::Malformed);
        longest.truncate(MAX_LOCATION_BYTES - 2);
        longest.extend_from_slice(b"X\0\0\0");
        let oversized = probe(raw(&longest), raw(V417), KeyPresence::Absent);
        assert_eq!(oversized.location_state(), FieldState::Malformed);
        assert_eq!(oversized.reference_version_reported(), Some(true));
    }

    #[test]
    fn equal_reports_are_not_authority_and_competing_keys_block() {
        let a = probe(raw(b"X\0\0\0"), raw(V417), KeyPresence::Absent);
        let b = probe(raw(b"X\0\0\0"), raw(V417), KeyPresence::Absent);
        let different = probe(raw(b"x\0\0\0"), raw(V417), KeyPresence::Absent);
        assert_eq!(a.compare(&b), Comparison::AgreeingReports);
        assert_eq!(a.compare(&different), Comparison::DifferentReports);

        let v418 = probe(raw(b"X\0\0\0"), raw(V418), KeyPresence::Absent);
        let v419 = probe(raw(b"X\0\0\0"), raw(V419), KeyPresence::Absent);
        assert_eq!(v418.reference_version_reported(), Some(false));
        assert_eq!(v419.reference_version_reported(), Some(false));
        assert_eq!(v418.compare(&v419), Comparison::DifferentReports);

        let absent = probe(KeyAbsent, KeyAbsent, KeyPresence::Absent);
        let competitor = probe(KeyAbsent, KeyAbsent, KeyPresence::Present);
        assert_eq!(absent.compare(&absent), Comparison::AgreeingReports);
        assert_eq!(absent.compare(&competitor), Comparison::CompetitorReported);
        assert_eq!(competitor.compare(&absent), Comparison::CompetitorReported);
    }
}
