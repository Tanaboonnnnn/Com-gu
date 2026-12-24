//! Pure cross-check of independently supplied observations. No result is install
//! authority. Trusted code must acquire fresh observations under its own scope.
//! This module cannot select a path, access a handle/registry or change state.

mod reference;
pub mod reported_registration;

#[cfg(windows)]
pub(crate) fn v417_program_reference() -> (u64, ProgramDigest) {
    reference::v417_program_reference()
}

pub const V417_SOURCE: [u8; 40] = *b"11bcbf23d30b2332483e78bbcd29b3be6cebdbb6";
pub const V417_SETUP: SetupDigest = SetupDigest([
    0x7e, 0x0f, 0x1b, 0xf9, 0x5e, 0xa6, 0xb3, 0x53, 0x14, 0xcc, 0x9c, 0x2c, 0xbe, 0xbe, 0x9a, 0xf7,
    0xc5, 0xb9, 0xd8, 0x8e, 0x23, 0xd3, 0x7a, 0x02, 0x90, 0x65, 0x54, 0x5c, 0x26, 0x45, 0x41, 0x88,
]);
pub const V417_LOCATION_KEY: &str = r"Software\9015b47f-b2d6-5ad6-97a3-d1b4a5e93850";
pub const V417_UNINSTALL_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\9015b47f-b2d6-5ad6-97a3-d1b4a5e93850";
pub const COMPETING_UNINSTALL_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\91a49385-f194-54ae-8bf4-449ec245a7d0";

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SetupDigest(pub [u8; 32]);
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ProgramDigest(pub [u8; 32]);
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AsarDigest(pub [u8; 32]);

/// An opaque, transaction-local observation label supplied by the trusted
/// location binder, not a path/hash, durable ID, OS proof or capability.
/// A label must not be reused across different bindings, including retries.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SelectionStamp([u8; 16]);

impl SelectionStamp {
    pub fn from_trusted_binder(stamp: [u8; 16]) -> Option<Self> {
        (stamp != [0; 16]).then_some(Self(stamp))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    SameAccountWindowsX64Nsis,
    Other,
    Unobservable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RegistryView {
    CurrentUser64,
    Other,
    Unobservable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RecordKey {
    InstallLocation,
    UninstallIdentity,
    CompetingUninstall,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Observation<T> {
    Present(T),
    Absent,
    NotObserved,
}

/// Independently observed current binder label. The same trusted binder
/// issues the labels but this observation must come from its current
/// selection, not reconstructed from registration, payload or held reports.
/// The type does not attest authenticity, freshness or authorization.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CurrentBinding(SelectionStamp);

impl CurrentBinding {
    pub fn from_trusted_current_observation(stamp: [u8; 16]) -> Option<Self> {
        SelectionStamp::from_trusted_binder(stamp).map(Self)
    }
}

/// Exact display-version observations retain no raw registry text. A later
/// loader must report the original value type and code units without
/// synthesizing a terminator, expanding variables or trimming the value.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DisplayVersion(bool);

impl DisplayVersion {
    /// Expect one exactly terminated v4.1.7 REG_SZ. A missing/failed query
    /// belongs to the enclosing observation, not a blank default version.
    pub fn from_reg_value(is_reg_sz: bool, utf16: &[u16]) -> Self {
        Self(is_reg_sz && utf16 == [0x34, 0x2e, 0x31, 0x2e, 0x37, 0])
    }
}

/// The installed app package's independently observed version, not a
/// DisplayVersion. The typed source roles cannot be passed interchangeably.
///
/// ```compile_fail
/// use comgu_install_identity::lineage::{AsarVersion, DisplayVersion};
/// let registry = DisplayVersion::from_reg_value(true, &[52, 46, 49, 46, 55, 0]);
/// let _: AsarVersion = registry;
/// ```
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AsarVersion(bool);

impl AsarVersion {
    pub fn from_package_version(value: &str) -> Self {
        Self(value == "4.1.7")
    }
}

/// Whole-key absence is distinct from a key known to exist without a
/// usable required field. An inaccessible/failed query is not either fact.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RegistryField<T> {
    KeyAbsent,
    KeyPresentIncomplete,
    FieldPresent(T),
    NotObserved,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Record<T> {
    pub key: RecordKey,
    pub value: RegistryField<T>,
}

/// Competitor evidence is about the key, not a usable version or command.
/// A known present but incomplete competitor is still present.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum KeyPresence {
    Absent,
    Present,
    NotObserved,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CompetitorRecord {
    pub key: RecordKey,
    pub presence: KeyPresence,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Registration {
    pub view: RegistryView,
    /// Trusted same-account binder's known held selection for exactly
    /// InstallLocation in the install-location key; not a command or path.
    pub selected_location: Record<SelectionStamp>,
    /// DisplayVersion from the uninstall key, not a second path observation.
    pub uninstall_version: Record<DisplayVersion>,
    pub competitor: CompetitorRecord,
}

/// Reported installed program and ASAR observations from the same selected
/// held lineage, not values copied from registration or outer setup metadata.
pub struct PayloadObservation {
    pub selection: SelectionStamp,
    pub program: ProgramDigest,
    pub asar: AsarDigest,
    pub asar_version: AsarVersion,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HandleState {
    ReportedUnchanged,
    ReportedChanged,
    NotObserved,
}

/// Report from separate native observation around this collection. This does
/// not run or replace HeldInstallObjects and does not prove ancestry or access.
pub struct HeldObservation {
    pub before: SelectionStamp,
    pub after: SelectionStamp,
    pub state: HandleState,
}

pub struct LineageInput<'a> {
    pub scope: Scope,
    pub before: Registration,
    pub after: Registration,
    /// Collected independently from the trusted current-selection binder.
    /// Absent means that binder independently observed no active selection.
    pub current_binding: Observation<CurrentBinding>,
    pub payload: Observation<&'a PayloadObservation>,
    pub held: Observation<&'a HeldObservation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineageResult {
    NotApplicable,
    Unavailable,
    Contradiction,
    NoPredecessorRecorded,
    /// The supplied facts and claimed current binding agree. This is not
    /// proof of freshness, authentic native evidence, or authorization.
    ConsistentReportedEvidence,
}

/// Pure comparison against the single source-reviewed published reference.
/// Expected digests are not inputs. Matching reports still do not prove
/// authenticity, installed version, freshness or permission to act.
///
/// A caller cannot attach another reference catalog to the input:
///
/// ```compile_fail
/// fn substitute(input: &mut comgu_install_identity::lineage::LineageInput<'_>) {
///     input.catalog = None;
/// }
/// ```
pub fn assess(input: LineageInput<'_>) -> LineageResult {
    match assess_observations(input) {
        Ok(payload) if reference::matches_published(payload) => {
            LineageResult::ConsistentReportedEvidence
        }
        Ok(_) => LineageResult::Contradiction,
        Err(result) => result,
    }
}

fn assess_observations(input: LineageInput<'_>) -> Result<&PayloadObservation, LineageResult> {
    use LineageResult::{Contradiction, NoPredecessorRecorded, NotApplicable, Unavailable};
    use Observation::{Absent, NotObserved, Present};

    match input.scope {
        Scope::Other => return Err(NotApplicable),
        Scope::Unobservable => return Err(Unavailable),
        Scope::SameAccountWindowsX64Nsis => {}
    }
    for sweep in [input.before, input.after] {
        if sweep.selected_location.key != RecordKey::InstallLocation
            || sweep.uninstall_version.key != RecordKey::UninstallIdentity
            || sweep.competitor.key != RecordKey::CompetingUninstall
            || sweep.view == RegistryView::Other
            || sweep.competitor.presence == KeyPresence::Present
            || matches!(
                sweep.selected_location.value,
                RegistryField::KeyPresentIncomplete
            )
            || matches!(
                sweep.uninstall_version.value,
                RegistryField::KeyPresentIncomplete
            )
        {
            return Err(Contradiction);
        }
    }
    for sweep in [input.before, input.after] {
        if sweep.view == RegistryView::Unobservable
            || matches!(sweep.selected_location.value, RegistryField::NotObserved)
            || matches!(sweep.uninstall_version.value, RegistryField::NotObserved)
            || sweep.competitor.presence == KeyPresence::NotObserved
        {
            return Err(Unavailable);
        }
    }
    if input.before != input.after {
        return Err(Contradiction);
    }

    let selected = match (
        input.after.selected_location.value,
        input.after.uninstall_version.value,
    ) {
        (RegistryField::KeyAbsent, RegistryField::KeyAbsent) => {
            return match (input.current_binding, input.payload, input.held) {
                (Present(_), _, _) | (_, Present(_), _) | (_, _, Present(_)) => Err(Contradiction),
                (Absent, Absent, Absent) => Err(NoPredecessorRecorded),
                _ => Err(Unavailable),
            };
        }
        (
            RegistryField::FieldPresent(selected),
            RegistryField::FieldPresent(DisplayVersion(true)),
        ) => selected,
        _ => return Err(Contradiction),
    };

    match input.current_binding {
        Present(current) if current.0 == selected => {}
        Present(_) | Absent => return Err(Contradiction),
        NotObserved => return Err(Unavailable),
    }
    let (payload, held) = match (input.payload, input.held) {
        (Absent, _) | (_, Absent) => return Err(Contradiction),
        (Present(payload), Present(held)) => (payload, held),
        _ => return Err(Unavailable),
    };
    if payload.selection != selected
        || !payload.asar_version.0
        || held.before != selected
        || held.after != selected
        || held.state == HandleState::ReportedChanged
    {
        return Err(Contradiction);
    }
    if held.state != HandleState::ReportedUnchanged {
        return Err(Unavailable);
    }

    Ok(payload)
}

#[cfg(test)]
mod tests;
