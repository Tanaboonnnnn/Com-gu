//! Typed settings shared by the exact synthetic importer and separate reader.
//! These values are persisted preferences only, never attached to an engine or grants.
use comgu_legacy_dry_run_candidate::{
    Assessment, ExistingProfile, GeminiStoredMode, InertEvidence, LegacyInput, PairingEvidence,
    RouteEvidence, assess,
};
use serde::{Deserialize, Serialize};

pub const CONFIG: &str = "config.json";
pub const SETTINGS: &str = "settings.json";
pub const REFERENCE: &str = "11bcbf23d30b2332483e78bbcd29b3be6cebdbb6";
pub const PROFILE_KIND: &str = "synthetic-profile-import-v1";
const FIXTURES: [&[u8]; 2] = [
    include_bytes!("../harness/fixtures/v4-settings.json"),
    include_bytes!("../harness/fixtures/v4-defaults.json"),
];

pub fn valid_id(id: &str) -> bool {
    id.strip_prefix("dev-").is_some_and(|tail| {
        tail.len() == 8
            && tail
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    })
}

#[derive(Deserialize)]
struct Source {
    roots: Vec<SourceRoot>,
    ui: SourceUi,
}
#[derive(Deserialize)]
struct SourceRoot {
    enabled: Option<bool>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceUi {
    minimize_to_tray: bool,
    auto_connect: bool,
    privacy_screenshots: Option<bool>,
    theme: Option<Theme>,
    locale: Option<Locale>,
}
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Theme {
    Light,
    Dark,
}
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Locale {
    En,
    Th,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum PreferenceOrigin {
    Default,
    Stored,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Preference<T> {
    origin: PreferenceOrigin,
    value: T,
}
impl<T> Preference<T> {
    fn with_default(actual: Option<T>, default: T) -> Self {
        match actual {
            Some(value) => Self {
                origin: PreferenceOrigin::Stored,
                value,
            },
            None => Self {
                origin: PreferenceOrigin::Default,
                value: default,
            },
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Ui {
    minimize_to_tray: bool,
    theme: Preference<Theme>,
    locale: Preference<Locale>,
    privacy_screenshots: Preference<bool>,
    auto_connect_preference: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum CorePreference {
    Enabled,
    Disabled,
    DefaultEnabled,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum GeminiPreference {
    Off,
    Read,
    Edit,
    LegacyUnverified,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ProviderActivation {
    NotActivated,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Root {
    ordinal: usize,
    core_preference: CorePreference,
    gemini_preference: GeminiPreference,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoredProfile {
    schema: u8,
    origin: String,
    profile_id: String,
    read_only_preference: bool,
    ui: Ui,
    root_labels: Vec<Root>,
    provider_activation: ProviderActivation,
}

/// Explicitly reject every format variant not in this checked-in corpus before backup.
/// In particular, accepting it merely as arbitrary JSON would be too broad here.
pub fn project(id: &str, raw: &[u8]) -> Result<StoredProfile, &'static str> {
    if !valid_id(id) || !FIXTURES.contains(&raw) {
        return Err("unrecognized-synthetic-config");
    }
    let inert = InertEvidence {
        tailscale: RouteEvidence::NoMarker,
        zrok: RouteEvidence::NoMarker,
        gemini_pairing: PairingEvidence::NoArtifactObserved,
    };
    let Assessment::Projection(assessed) = assess(LegacyInput::Existing(ExistingProfile {
        config_json: Some(raw),
        inert,
    })) else {
        return Err("would-need-config-recovery");
    };
    let source: Source =
        serde_json::from_slice(raw).map_err(|_| "unrecognized-synthetic-config")?;
    if source.roots.len() != assessed.roots.len() {
        return Err("unrecognized-synthetic-config");
    }
    let root_labels = source
        .roots
        .into_iter()
        .zip(assessed.roots)
        .map(|(saved, assessed)| Root {
            ordinal: assessed.input_index,
            core_preference: match saved.enabled {
                Some(true) => CorePreference::Enabled,
                Some(false) => CorePreference::Disabled,
                None => CorePreference::DefaultEnabled,
            },
            gemini_preference: match assessed.gemini_stored {
                GeminiStoredMode::Off => GeminiPreference::Off,
                GeminiStoredMode::Read => GeminiPreference::Read,
                GeminiStoredMode::Edit => GeminiPreference::Edit,
                GeminiStoredMode::LegacySelectionNeedsVerification => {
                    GeminiPreference::LegacyUnverified
                }
            },
        })
        .collect();
    let ui = source.ui;
    Ok(StoredProfile {
        schema: 1,
        origin: REFERENCE.into(),
        profile_id: id.into(),
        read_only_preference: assessed.read_only,
        ui: Ui {
            minimize_to_tray: ui.minimize_to_tray,
            theme: Preference::with_default(ui.theme, Theme::Dark),
            locale: Preference::with_default(ui.locale, Locale::En),
            privacy_screenshots: Preference::with_default(ui.privacy_screenshots, false),
            auto_connect_preference: ui.auto_connect,
        },
        root_labels,
        provider_activation: ProviderActivation::NotActivated,
    })
}

pub fn decode(id: &str, bytes: &[u8]) -> Result<StoredProfile, &'static str> {
    let value: StoredProfile =
        serde_json::from_slice(bytes).map_err(|_| "invalid-current-generation")?;
    if value.schema != 1 || value.origin != REFERENCE || value.profile_id != id {
        return Err("invalid-current-generation");
    }
    Ok(value)
}

impl StoredProfile {
    pub(crate) fn presentation(&self) -> crate::view::Presentation {
        crate::view::Presentation {
            theme: match self.ui.theme.value {
                Theme::Light => crate::view::Theme::Light,
                Theme::Dark => crate::view::Theme::Dark,
            },
            locale: match self.ui.locale.value {
                Locale::En => crate::view::Locale::En,
                Locale::Th => crate::view::Locale::Th,
            },
            minimize_to_tray: self.ui.minimize_to_tray,
        }
    }
}
