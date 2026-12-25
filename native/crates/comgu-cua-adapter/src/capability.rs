//! Capability vocabulary, request types and the live grant table.
//!
//! Every GUI request names one operation; the operation determines the
//! capability set that must be both granted by the host and reported by the
//! sidecar driver before anything is sent to the driver.

use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

/// One user-granted desktop capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Screen,
    Control,
    ClipboardRead,
    ClipboardWrite,
}

impl Capability {
    pub const ALL: [Self; 4] = [
        Self::Screen,
        Self::Control,
        Self::ClipboardRead,
        Self::ClipboardWrite,
    ];

    #[must_use]
    pub const fn bit(self) -> u8 {
        match self {
            Self::Screen => 1 << 0,
            Self::Control => 1 << 1,
            Self::ClipboardRead => 1 << 2,
            Self::ClipboardWrite => 1 << 3,
        }
    }

    #[must_use]
    pub const fn set(self) -> CapabilitySet {
        CapabilitySet(self.bit())
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Screen => "screen",
            Self::Control => "control",
            Self::ClipboardRead => "clipboard_read",
            Self::ClipboardWrite => "clipboard_write",
        }
    }
}

/// A set of capabilities. Unknown bits are masked out on construction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CapabilitySet(u8);

impl CapabilitySet {
    pub const NONE: Self = Self(0);
    pub const SCREEN: Self = Self(1 << 0);
    pub const CONTROL: Self = Self(1 << 1);
    pub const CLIPBOARD_READ: Self = Self(1 << 2);
    pub const CLIPBOARD_WRITE: Self = Self(1 << 3);
    pub const CLIPBOARD: Self = Self(Self::CLIPBOARD_READ.0 | Self::CLIPBOARD_WRITE.0);
    pub const ALL: Self = Self(0b1111);

    #[must_use]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & Self::ALL.0)
    }

    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[must_use]
    pub const fn contains(self, required: Self) -> bool {
        (self.0 & required.0) == required.0
    }

    /// Capabilities in `self` that are not in `available`.
    #[must_use]
    pub const fn missing_from(self, available: Self) -> Self {
        Self(self.0 & !available.0)
    }

    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub fn iter(self) -> impl Iterator<Item = Capability> {
        Capability::ALL
            .into_iter()
            .filter(move |capability| self.contains(capability.set()))
    }
}

impl From<Capability> for CapabilitySet {
    fn from(capability: Capability) -> Self {
        capability.set()
    }
}

impl FromIterator<Capability> for CapabilitySet {
    fn from_iter<I: IntoIterator<Item = Capability>>(iter: I) -> Self {
        let mut bits = 0;
        for capability in iter {
            bits |= capability.bit();
        }
        Self(bits)
    }
}

impl Serialize for CapabilitySet {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

impl<'de> Deserialize<'de> for CapabilitySet {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let list = Vec::<Capability>::deserialize(deserializer)?;
        Ok(list.into_iter().collect())
    }
}

/// The four capability classes a GUI request can require.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Observe,
    Control,
    ClipboardRead,
    ClipboardWrite,
}

impl Operation {
    #[must_use]
    pub const fn required_capabilities(self) -> CapabilitySet {
        match self {
            Self::Observe => CapabilitySet::SCREEN,
            Self::Control => CapabilitySet::CONTROL,
            Self::ClipboardRead => CapabilitySet::CLIPBOARD_READ,
            Self::ClipboardWrite => CapabilitySet::CLIPBOARD_WRITE,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Observe => "observe",
            Self::Control => "control",
            Self::ClipboardRead => "clipboard_read",
            Self::ClipboardWrite => "clipboard_write",
        }
    }
}

/// One authorized GUI request. `payload` is opaque driver arguments bounded by
/// the adapter's payload limit.
#[derive(Clone, Debug, PartialEq)]
pub struct GuiRequest {
    pub operation: Operation,
    pub payload: Value,
    pub(crate) expected_generation: Option<u64>,
}

impl GuiRequest {
    #[must_use]
    pub fn new(operation: Operation, payload: Value) -> Self {
        Self {
            operation,
            payload,
            expected_generation: None,
        }
    }

    /// Bind an action to the exact sidecar instance that supplied its context.
    /// This is owner-local metadata, not an extra field on the wire protocol.
    #[must_use]
    pub const fn in_generation(mut self, generation: u64) -> Self {
        self.expected_generation = Some(generation);
        self
    }

    #[must_use]
    pub const fn required_capabilities(&self) -> CapabilitySet {
        self.operation.required_capabilities()
    }
}

/// The bounded reply payload returned by the sidecar driver.
#[derive(Clone, Debug, PartialEq)]
pub struct GuiResponse {
    pub payload: Value,
    pub generation: u64,
}

/// Why a request was refused before any lifecycle effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The injected authorizer denied the request.
    Unauthorized,
    /// The host has not granted every capability the operation requires.
    MissingGrant(CapabilitySet),
    /// The driver did not report every capability the operation requires.
    UnsupportedByDriver(CapabilitySet),
    /// The serialized request payload exceeds the configured limit.
    PayloadTooLarge { limit: usize },
}

/// Live capability grants. The host owns the table and may grant or revoke at
/// any time; the adapter re-reads it before accepting and again before
/// dispatching a request.
#[derive(Debug)]
pub struct GrantTable {
    granted: AtomicU8,
}

impl GrantTable {
    #[must_use]
    pub fn new(granted: CapabilitySet) -> Self {
        Self {
            granted: AtomicU8::new(granted.bits()),
        }
    }

    #[must_use]
    pub fn granted(&self) -> CapabilitySet {
        CapabilitySet::from_bits(self.granted.load(Ordering::SeqCst))
    }

    pub fn set(&self, granted: CapabilitySet) {
        self.granted.store(granted.bits(), Ordering::SeqCst);
    }

    pub fn grant(&self, capabilities: CapabilitySet) {
        self.granted.fetch_or(capabilities.bits(), Ordering::SeqCst);
    }

    pub fn revoke(&self, capabilities: CapabilitySet) {
        self.granted
            .fetch_and(!capabilities.bits(), Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_algebra_and_masking() {
        let set = CapabilitySet::SCREEN.union(CapabilitySet::CONTROL);
        assert!(set.contains(CapabilitySet::SCREEN));
        assert!(set.contains(CapabilitySet::CONTROL));
        assert!(!set.contains(CapabilitySet::CLIPBOARD_READ));
        assert_eq!(
            CapabilitySet::ALL.missing_from(set),
            CapabilitySet::CLIPBOARD
        );
        assert_eq!(CapabilitySet::from_bits(0xff), CapabilitySet::ALL);
        assert!(CapabilitySet::NONE.is_empty());
        assert_eq!(
            CapabilitySet::CLIPBOARD,
            CapabilitySet::CLIPBOARD_READ.union(CapabilitySet::CLIPBOARD_WRITE)
        );
        assert_eq!(
            set.intersection(CapabilitySet::CONTROL),
            CapabilitySet::CONTROL
        );
    }

    #[test]
    fn capability_set_round_trips_as_names() {
        let json = serde_json::to_string(&CapabilitySet::CLIPBOARD).unwrap();
        assert_eq!(json, r#"["clipboard_read","clipboard_write"]"#);
        let parsed: CapabilitySet = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, CapabilitySet::CLIPBOARD);
        assert!(serde_json::from_str::<CapabilitySet>(r#"["screen","camera"]"#).is_err());
    }

    #[test]
    fn grant_table_grants_and_revokes_live() {
        let table = GrantTable::new(CapabilitySet::SCREEN);
        assert_eq!(table.granted(), CapabilitySet::SCREEN);
        table.grant(CapabilitySet::CONTROL);
        assert_eq!(
            table.granted(),
            CapabilitySet::SCREEN.union(CapabilitySet::CONTROL)
        );
        table.revoke(CapabilitySet::SCREEN);
        assert_eq!(table.granted(), CapabilitySet::CONTROL);
        table.set(CapabilitySet::NONE);
        assert!(table.granted().is_empty());
    }

    #[test]
    fn operations_map_to_their_capability() {
        assert_eq!(
            Operation::Observe.required_capabilities(),
            CapabilitySet::SCREEN
        );
        assert_eq!(
            Operation::Control.required_capabilities(),
            CapabilitySet::CONTROL
        );
        assert_eq!(
            Operation::ClipboardRead.required_capabilities(),
            CapabilitySet::CLIPBOARD_READ
        );
        assert_eq!(
            Operation::ClipboardWrite.required_capabilities(),
            CapabilitySet::CLIPBOARD_WRITE
        );
    }
}
