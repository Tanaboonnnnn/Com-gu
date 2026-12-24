#![forbid(unsafe_code)]
//! Bounded, offline assessment of *selected* settings at v4.1.7.
//!
//! This is not the importer, a complete config validator, a filesystem check, an
//! authorization function, or a reconnect operation. The only input is caller-supplied
//! bytes and inert evidence labels. Route status and pairing are never asserted to be live.
//! No paths, names, addresses, IDs, or original parser errors leave this module.

pub mod existing_routes;
#[cfg(target_os = "linux")]
pub mod linux_v417_preview;

use serde::{Deserialize, Deserializer, de};
use serde_json::value::RawValue;
use std::fmt;

pub const MAX_CONFIG_BYTES: usize = 512 * 1024;
pub const MAX_CONFIG_DEPTH: usize = 32;
const MAX_ROOTS: usize = 32;

pub enum LegacyInput<'a> {
    // Means only no prior evidence supplied by a trusted future discovery layer,
    // never permission to run new-install logic.
    NoEvidenceOfPriorProfile,
    Existing(ExistingProfile<'a>),
}

pub struct ExistingProfile<'a> {
    /// None means the file was confirmed absent, not a read or permission failure.
    pub config_json: Option<&'a [u8]>,
    pub inert: InertEvidence,
}

/// Caller-supplied observations only, not the result of parsing or opening
/// provider route, proof or credential files here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InertEvidence {
    pub tailscale: RouteEvidence,
    pub zrok: RouteEvidence,
    pub gemini_pairing: PairingEvidence,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouteEvidence {
    NoMarker,
    SavedOnly,
    ExplicitlyStopped,
    PreviouslyActiveUnverified,
    Unreadable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PairingEvidence {
    NoArtifactObserved,
    ArtifactObservedUnverified,
    Unreadable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryReason {
    MissingExistingConfig,
    InputTooLarge,
    InputTooDeep,
    MalformedJson,
    UnsupportedShape,
    UnsupportedDefaultsRevision,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Assessment {
    NoLegacyEvidence,
    ExistingProfileNeedsRecovery {
        reason: RecoveryReason,
        inert: InertEvidence,
    },
    Projection(Projection),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PresentationTheme {
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PresentationLocale {
    En,
    Th,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThemePreference {
    DefaultDark,
    Stored(PresentationTheme),
    /// The earlier v5 parser tolerated this shape, but v4 did not.
    InvalidUnverified,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalePreference {
    DefaultEn,
    Stored(PresentationLocale),
    InvalidFallbackEn,
}

/// Display-only values from accepted legacy config. No live tray action, UI
/// startup authority, auto-connect intent, screenshot policy or secret.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PresentationPreferences {
    pub minimize_to_tray: bool,
    pub theme: ThemePreference,
    pub locale: LocalePreference,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Projection {
    pub inert: InertEvidence,
    pub presentation: PresentationPreferences,
    pub stored_transport: StoredTransport,
    pub roots: Vec<RootAssessment>,
    pub read_only: bool,
    pub stored_capabilities: CapabilityLabels,
    // The read-only ceiling is one of several bounds. No platform, filesystem,
    // session, tool/principal or provider check is performed here.
    pub read_only_capped_capabilities: CapabilityLabels,
}

/// Dormant v4 preferences only; never provider, route, ownership, URL or
/// launch evidence. No platform decision or capability expansion is made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StoredTransport {
    pub provider: StoredProvider,
    pub core_id: StoredIdShape,
    pub desktop_id: StoredIdShape,
    pub id_relation: StoredIdRelation,
    /// Only a stored preference. Meaningful in v4 on Linux with OpenAI and
    /// separately enabled Desktop permissions/support.
    pub linux_desktop_on_core: Option<bool>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoredProvider {
    OpenAi,
    Cloudflared,
    Manual,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoredIdShape {
    Missing,
    /// Matches the v4 launcher's lexical pattern, not evidence of existence.
    PatternMatches,
    OtherText,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoredIdRelation {
    NotComparable,
    Same,
    Distinct,
}

#[derive(Debug, Eq, PartialEq)]
pub struct RootAssessment {
    /// Record ordinal in this exact input, not a stable identifier or filesystem path.
    pub input_index: usize,
    pub core_enabled_preference: bool,
    pub gemini_stored: GeminiStoredMode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GeminiStoredMode {
    Off,
    Read,
    Edit,
    /// V4 may let an old route select one root that lacked an explicit Gemini mode.
    /// We do not inspect or honor the route here.
    LegacySelectionNeedsVerification,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CapabilityLabels {
    pub browse: bool,
    pub search: bool,
    pub read: bool,
    pub metadata: bool,
    pub create: bool,
    pub edit: bool,
    pub move_: bool,
    pub delete_file: bool,
    pub command: bool,
    pub screen: bool,
    pub control: bool,
    pub clipboard_read: bool,
    pub clipboard_write: bool,
}

impl Default for CapabilityLabels {
    fn default() -> Self {
        Self {
            browse: true,
            search: true,
            read: true,
            metadata: true,
            create: false,
            edit: false,
            move_: false,
            delete_file: false,
            command: false,
            screen: false,
            control: false,
            clipboard_read: false,
            clipboard_write: false,
        }
    }
}

impl CapabilityLabels {
    fn cap(self, read_only: bool) -> Self {
        if !read_only {
            return self;
        }
        Self {
            create: false,
            edit: false,
            move_: false,
            delete_file: false,
            command: false,
            control: false,
            clipboard_write: false,
            ..self
        }
    }
}

// Require an object for structs; serde's usual struct visitor also accepts positional
// arrays. Known duplicate keys are rejected by derive, including escaped key spellings.
struct Object<T>(T);
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct MapVisitor<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> de::Visitor<'de> for MapVisitor<T> {
            type Value = Object<T>;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object")
            }
            fn visit_map<A: de::MapAccess<'de>>(self, access: A) -> Result<Self::Value, A::Error> {
                T::deserialize(de::value::MapAccessDeserializer::new(access)).map(Object)
            }
        }
        d.deserialize_map(MapVisitor(std::marker::PhantomData))
    }
}

struct BoundedRoots(Vec<Object<RawRoot>>);
impl<'de> Deserialize<'de> for BoundedRoots {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct RootVisitor;
        impl<'de> de::Visitor<'de> for RootVisitor {
            type Value = BoundedRoots;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a bounded array of root objects")
            }
            fn visit_seq<A: de::SeqAccess<'de>>(
                self,
                mut values: A,
            ) -> Result<Self::Value, A::Error> {
                let mut entries =
                    Vec::with_capacity(values.size_hint().unwrap_or(0).min(MAX_ROOTS));
                while entries.len() < MAX_ROOTS {
                    if let Some(raw) = values.next_element()? {
                        entries.push(raw);
                    } else {
                        return Ok(BoundedRoots(entries));
                    }
                }
                if values.next_element::<de::IgnoredAny>()?.is_some() {
                    return Err(de::Error::custom("too many roots"));
                }
                Ok(BoundedRoots(entries))
            }
        }
        d.deserialize_seq(RootVisitor)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawConfig {
    roots: BoundedRoots,
    capabilities: Object<RawCapabilities>,
    read_only: bool,
    tunnel: Object<RawTunnel>,
    ui: Object<RawUi>,
    #[serde(default, deserialize_with = "present")]
    token_defaults_version: Option<u64>,
    // Other v4 fields are not needed to assess this subset. They are parsed only
    // as JSON, never used to infer optional automation consent or imported here.
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRoot {
    name: String,
    path: String, // shape/length only; never interpreted as an OS path or returned
    #[serde(default, deserialize_with = "present")]
    enabled: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    gemini: Option<RawGemini>,
    #[serde(default, deserialize_with = "present")]
    gemini_grant_id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    gemini_edit_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum RawGemini {
    Off,
    Read,
    Edit,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTunnel {
    kind: RawTunnelKind,
    tunnel_id: String,
    #[serde(default, deserialize_with = "present")]
    desktop_tunnel_id: Option<String>,
    binary_path: String,
    #[serde(rename = "linuxDesktopOnCore", default, deserialize_with = "present")]
    linux_desktop_on_core: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum RawTunnelKind {
    Openai,
    Cloudflared,
    Manual,
}

impl RawTunnel {
    fn stored_transport(&self) -> StoredTransport {
        use StoredIdShape::PatternMatches;
        let core_id = stored_id_shape(Some(&self.tunnel_id));
        let desktop_id = stored_id_shape(self.desktop_tunnel_id.as_deref());
        let id_relation = if core_id != PatternMatches || desktop_id != PatternMatches {
            StoredIdRelation::NotComparable
        } else if Some(self.tunnel_id.as_str()) == self.desktop_tunnel_id.as_deref() {
            StoredIdRelation::Same
        } else {
            StoredIdRelation::Distinct
        };
        StoredTransport {
            provider: match self.kind {
                RawTunnelKind::Openai => StoredProvider::OpenAi,
                RawTunnelKind::Cloudflared => StoredProvider::Cloudflared,
                RawTunnelKind::Manual => StoredProvider::Manual,
            },
            core_id,
            desktop_id,
            id_relation,
            linux_desktop_on_core: self.linux_desktop_on_core,
        }
    }
}

fn stored_id_shape(id: Option<&str>) -> StoredIdShape {
    let Some(id) = id.filter(|id| !id.is_empty()) else {
        return StoredIdShape::Missing;
    };
    // v4.1.7 src/main/tunnel/index.ts TUNNEL_ID_PATTERN; do not trim or normalize.
    if id.strip_prefix("tunnel_").is_some_and(|suffix| {
        suffix.len() == 32
            && suffix
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    }) {
        StoredIdShape::PatternMatches
    } else {
        StoredIdShape::OtherText
    }
}

struct RawUi {
    presentation: PresentationPreferences,
}

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "camelCase")]
enum UiField {
    MinimizeToTray,
    AutoConnect,
    PrivacyScreenshots,
    Theme,
    Locale,
    #[serde(other)]
    Ignored,
}

fn read_ui_once<'de, A, T>(
    map: &mut A,
    slot: &mut Option<T>,
    name: &'static str,
) -> Result<(), A::Error>
where
    A: de::MapAccess<'de>,
    T: Deserialize<'de>,
{
    if slot.is_some() {
        return Err(de::Error::duplicate_field(name));
    }
    *slot = Some(map.next_value()?);
    Ok(())
}

// Keep the earlier v5 theme validation separate from v4-compatible display
// values. Serde's unit enum also accepts a tagged object; it is not a v4
// stored theme and must not be reconstructed as one or as a default.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum AcceptedLegacyTheme {
    Light,
    Dark,
}

struct LegacyThemeChoice(ThemePreference);

impl<'de> Deserialize<'de> for LegacyThemeChoice {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = <&RawValue>::deserialize(d)?.get();
        let accepted: AcceptedLegacyTheme = serde_json::from_str(raw).map_err(de::Error::custom)?;
        let preference = if raw.starts_with('"') {
            ThemePreference::Stored(match accepted {
                AcceptedLegacyTheme::Light => PresentationTheme::Light,
                AcceptedLegacyTheme::Dark => PresentationTheme::Dark,
            })
        } else {
            ThemePreference::InvalidUnverified
        };
        Ok(Self(preference))
    }
}

fn read_locale(value: &RawValue) -> LocalePreference {
    let raw = value.get();
    // No stack of arbitrary objects and numbers to interpret as a Value. A
    // valid en/th spelling is at most two escape sequences plus two quotes.
    if !raw.starts_with('"') || raw.len() > 14 {
        return LocalePreference::InvalidFallbackEn;
    }
    match serde_json::from_str::<String>(raw).as_deref() {
        Ok("en") => LocalePreference::Stored(PresentationLocale::En),
        Ok("th") => LocalePreference::Stored(PresentationLocale::Th),
        _ => LocalePreference::InvalidFallbackEn,
    }
}

impl<'de> Deserialize<'de> for RawUi {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct UiVisitor;
        impl<'de> de::Visitor<'de> for UiVisitor {
            type Value = RawUi;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a legacy UI object")
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<RawUi, A::Error> {
                let mut minimize_to_tray = None;
                let mut auto_connect: Option<bool> = None;
                let mut privacy: Option<bool> = None;
                let mut theme: Option<LegacyThemeChoice> = None;
                let mut locale = LocalePreference::DefaultEn;
                while let Some(field) = map.next_key()? {
                    match field {
                        UiField::MinimizeToTray => {
                            read_ui_once(&mut map, &mut minimize_to_tray, "minimizeToTray")?;
                        }
                        UiField::AutoConnect => {
                            read_ui_once(&mut map, &mut auto_connect, "autoConnect")?;
                        }
                        UiField::PrivacyScreenshots => {
                            read_ui_once(&mut map, &mut privacy, "privacyScreenshots")?;
                        }
                        UiField::Theme => read_ui_once(&mut map, &mut theme, "theme")?,
                        UiField::Locale => {
                            // Previously ignored; preserve acceptance and use V4's last value.
                            locale = read_locale(map.next_value()?);
                        }
                        UiField::Ignored => {
                            let _: de::IgnoredAny = map.next_value()?;
                        }
                    }
                }
                let minimize_to_tray =
                    minimize_to_tray.ok_or_else(|| de::Error::missing_field("minimizeToTray"))?;
                auto_connect.ok_or_else(|| de::Error::missing_field("autoConnect"))?;
                Ok(RawUi {
                    presentation: PresentationPreferences {
                        minimize_to_tray,
                        theme: theme.map_or(ThemePreference::DefaultDark, |value| value.0),
                        locale,
                    },
                })
            }
        }

        d.deserialize_map(UiVisitor)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawCapabilities {
    browse: bool,
    search: bool,
    read: bool,
    metadata: bool,
    create: bool,
    edit: bool,
    #[serde(rename = "move")]
    move_: bool,
    delete_file: bool,
    command: bool,
    screen: bool,
    control: bool,
    clipboard_read: bool,
    clipboard_write: bool,
    powershell: bool,
}
impl Default for RawCapabilities {
    fn default() -> Self {
        let c = CapabilityLabels::default();
        Self {
            browse: c.browse,
            search: c.search,
            read: c.read,
            metadata: c.metadata,
            create: c.create,
            edit: c.edit,
            move_: c.move_,
            delete_file: c.delete_file,
            command: c.command,
            screen: c.screen,
            control: c.control,
            clipboard_read: c.clipboard_read,
            clipboard_write: c.clipboard_write,
            powershell: false,
        }
    }
}
impl From<RawCapabilities> for CapabilityLabels {
    fn from(c: RawCapabilities) -> Self {
        Self {
            browse: c.browse,
            search: c.search,
            read: c.read,
            metadata: c.metadata,
            create: c.create,
            edit: c.edit,
            move_: c.move_,
            delete_file: c.delete_file,
            command: c.command || c.powershell,
            screen: c.screen,
            control: c.control,
            clipboard_read: c.clipboard_read,
            clipboard_write: c.clipboard_write,
        }
    }
}

/// V4 optional setting members allow absence, not a JSON null.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

pub fn assess(input: LegacyInput<'_>) -> Assessment {
    let LegacyInput::Existing(ExistingProfile { config_json, inert }) = input else {
        return Assessment::NoLegacyEvidence;
    };
    match config_json
        .ok_or(RecoveryReason::MissingExistingConfig)
        .and_then(|bytes| assess_existing(bytes, inert))
    {
        Ok(p) => Assessment::Projection(p),
        Err(reason) => Assessment::ExistingProfileNeedsRecovery { reason, inert },
    }
}

fn assess_existing(bytes: &[u8], inert: InertEvidence) -> Result<Projection, RecoveryReason> {
    use RecoveryReason::*;
    if bytes.len() > MAX_CONFIG_BYTES {
        return Err(InputTooLarge);
    }
    if exceeds_depth(bytes) {
        return Err(InputTooDeep);
    }
    // Parse syntax independently, including fields rejected before serde's typed
    // validation could otherwise see the rest of the document. Drop diagnostic details.
    std::str::from_utf8(bytes).map_err(|_| MalformedJson)?;
    serde_json::from_slice::<de::IgnoredAny>(bytes).map_err(|_| MalformedJson)?;
    let Object(c) =
        serde_json::from_slice::<Object<RawConfig>>(bytes).map_err(|_| UnsupportedShape)?;
    if c.token_defaults_version.is_some_and(|v| v > 1) {
        return Err(UnsupportedDefaultsRevision);
    }
    let presentation = c.ui.0.presentation;
    let t = c.tunnel.0;
    if t.tunnel_id.encode_utf16().count() > 128
        || t.desktop_tunnel_id
            .as_deref()
            .is_some_and(|s| s.encode_utf16().count() > 128)
        || t.binary_path.encode_utf16().count() > 4096
    {
        return Err(UnsupportedShape);
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut roots = Vec::with_capacity(c.roots.0.len());
    for (input_index, Object(r)) in c.roots.0.into_iter().enumerate() {
        // V4 can repair duplicates/reserved roots. This slice does not choose a
        // rename that might detach an issuer-scoped approval: report recovery.
        if !valid_root_name(&r.name)
            || !seen.insert(r.name)
            || !(2..=4096).contains(&r.path.encode_utf16().count())
            || !r.gemini_grant_id.as_deref().is_none_or(looks_like_v4_uuid)
            || !r.gemini_edit_id.as_deref().is_none_or(looks_like_v4_uuid)
        {
            return Err(UnsupportedShape);
        }
        let core_enabled_preference = r.enabled.unwrap_or(true);
        let gemini_stored = match r.gemini {
            Some(RawGemini::Read) => GeminiStoredMode::Read,
            Some(RawGemini::Edit) => GeminiStoredMode::Edit,
            Some(RawGemini::Off) => GeminiStoredMode::Off,
            None if core_enabled_preference => GeminiStoredMode::LegacySelectionNeedsVerification,
            None => GeminiStoredMode::Off,
        };
        roots.push(RootAssessment {
            input_index,
            core_enabled_preference,
            gemini_stored,
        });
    }
    let stored_capabilities = CapabilityLabels::from(c.capabilities.0);
    Ok(Projection {
        inert,
        presentation,
        stored_transport: t.stored_transport(),
        roots,
        read_only: c.read_only,
        stored_capabilities,
        read_only_capped_capabilities: stored_capabilities.cap(c.read_only),
    })
}

fn valid_root_name(name: &str) -> bool {
    fn alnum(b: u8) -> bool {
        b.is_ascii_lowercase() || b.is_ascii_digit()
    }
    let b = name.as_bytes();
    (1..=32).contains(&b.len())
        && name != "skills"
        && alnum(b[0])
        && b[1..].iter().all(|&c| alnum(c) || b"._-".contains(&c))
}

fn looks_like_v4_uuid(value: &str) -> bool {
    let b = value.as_bytes();
    // Zod's v4 UUID syntax: supported versions and RFC variant, plus Nil/Max.
    if value == "00000000-0000-0000-0000-000000000000"
        || value == "ffffffff-ffff-ffff-ffff-ffffffffffff"
    {
        return true;
    }
    b.len() == 36
        && b.iter().enumerate().all(|(i, &c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
        && (b'1'..=b'8').contains(&b[14])
        && b"89abAB".contains(&b[19])
}

fn exceeds_depth(bytes: &[u8]) -> bool {
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for &b in bytes {
        if quoted {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                quoted = false;
            }
        } else {
            match b {
                b'"' => quoted = true,
                b'{' | b'[' => {
                    depth += 1;
                    if depth > MAX_CONFIG_DEPTH {
                        return true;
                    }
                }
                b'}' | b']' => depth = depth.saturating_sub(1),
                _ => (),
            }
        }
    }
    false
}
