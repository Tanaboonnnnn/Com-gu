//! Bounded, strictly validated v5 profile settings.
//!
//! `<profile>/settings.json` is the v5-owned settings source for approved
//! roots, connection enablement and channel configuration, and the read-only
//! switch. It never imports v4 settings. A missing file means an unconfigured
//! profile (no roots, no connections, read-write); a present file is validated
//! strictly and any malformed, oversized, unknown or invalid content refuses
//! startup.
//!
//! Each connection entry is either a bare enablement boolean or an object
//! with an explicit `enabled` flag plus channel fields: `openai_tunnel`
//! (`tunnel_id`, `api_key`, `binary_path`, `surface`), `tailscale` (`issuer`,
//! `selected_root`, `local_port`, `endpoint`) and `zrok2` (`api_base_url`,
//! `account_token`, `reserved_name`, `surface`, `proof_base_url`,
//! `proof_path`, `proof_response`). Stored secrets are redacted from Debug
//! output and never logged. On Unix, a settings file that stores any channel
//! configuration must be owner-only (mode `& 0o077 == 0`); a group- or
//! world-accessible file is refused with [`SettingsError::InsecurePermissions`].

mod provider_vault;

use crate::connections::{ConnectionConfig, ConnectionEnablement};
use comgu_files::valid_alias;
use comgu_mcp_server::strict_json;
use serde_json::{Map, Value};
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

pub const SETTINGS_FILE: &str = "settings.json";
pub const SETTINGS_VERSION: u64 = 1;
pub const MAX_SETTINGS_BYTES: usize = 256 * 1024;
pub const MAX_APPROVED_ROOTS: usize = 32;
pub const MAX_ROOT_PATH_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsError {
    Unsafe,
    TooLarge,
    Malformed,
    UnknownField,
    InvalidValue,
    ProviderConfigurationUnavailable,
    ProviderSetupUnavailable,
    CredentialStoreUnavailable,
    GeminiEditUnavailable,
    GeminiCommandUnavailable,
    GeminiEquivalentUnavailable,
    ReadOnlyPermissionEnable,
    DisableProviderFirst,
    InvalidRoot,
    InsecurePermissions,
    Unavailable,
}

impl fmt::Display for SettingsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Unsafe => "the settings file is not a safe regular file",
            Self::TooLarge => "the settings file is too large",
            Self::Malformed => "the settings file is not valid JSON",
            Self::UnknownField => "the settings file contains an unknown field",
            Self::CredentialStoreUnavailable => "secure OS credential storage is unavailable; unlock the desktop keyring (Ubuntu: libsecret-tools and a Secret Service) or sign in as the original Windows owner; no plaintext fallback",
            Self::InvalidValue => "the settings file contains an invalid value",
            Self::ProviderConfigurationUnavailable => {
                "the saved provider configuration is missing, invalid or unavailable"
            }
            Self::ProviderSetupUnavailable => {
                "private credential storage for setup is unavailable on this platform"
            }
            Self::GeminiEditUnavailable => {
                "Gemini edit requires enabled read/change permissions and an available native editor for this folder"
            }
            Self::GeminiCommandUnavailable => "Gemini commands require explicit approval of this exact current workspace, enabled read/program permissions and native confinement",
            Self::GeminiEquivalentUnavailable => "Equivalent Gemini access requires fresh local consent for this exact approved workspace and current permissions",
            Self::ReadOnlyPermissionEnable => "permission increases require the owner to turn off read-only first",
            Self::DisableProviderFirst => {
                "disable the saved provider before replacing its configuration"
            }
            Self::InvalidRoot => "an approved root is invalid",
            Self::InsecurePermissions => {
                "the settings file stores channel configuration and is accessible to other users"
            }
            Self::Unavailable => "the settings file could not be read",
        })
    }
}

impl std::error::Error for SettingsError {}

/// One canonical approved root directory under a validated lowercase alias.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovedRoot {
    pub chatgpt: bool,
    pub gemini: String,
    /// Explicit local owner approval, never inferred from read/edit or GUI.
    pub gemini_command: bool,
    /// Native directory identity at the actual owner confirmation; retained
    /// as private profile data, never published in MCP or renderer projection.
    pub gemini_command_identity: Option<String>,
    /// Independent explicit equivalent grant; old read/edit rows never infer it.
    pub gemini_full_grant: Option<GeminiFullGrant>,
    pub alias: String,
    pub path: PathBuf,
}

/// Immutable native owner selection for a command grant. The UI displays
/// this exact directory; the transaction re-identifies it before saving.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeminiCommandSelection {
    alias: String,
    path: PathBuf,
    identity: Vec<u8>,
    generation: Option<String>,
    share: String,
    ceiling: crate::EffectiveCapabilities,
}
impl GeminiCommandSelection {
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub(crate) fn identity(&self) -> &[u8] {
        &self.identity
    }
}

/// Private persisted physical-root and Core ceiling receipt. Only the native
/// Settings transaction can construct a new equivalent grant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeminiFullGrant {
    identity: String,
    ceiling: u16,
}

/// Opaque, one-use selection receipt shown in a native owner confirmation.
/// The transaction rechecks the whole material selection before any save.
#[derive(Debug, PartialEq, Eq)]
pub struct GeminiSharedSelection {
    alias: String,
    path: PathBuf,
    identity: Vec<u8>,
    previous: ApprovedRoot,
    core_generation: Option<String>,
    gemini_generation: Option<String>,
    desktop_generation: Option<String>,
    gpt_desktop_generation: Option<String>,
    capabilities: crate::EffectiveCapabilities,
}
impl GeminiSharedSelection {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn capabilities(&self) -> crate::EffectiveCapabilities {
        self.capabilities
    }
}

fn core_mask(caps: crate::EffectiveCapabilities) -> u16 {
    [
        caps.browse,
        caps.search,
        caps.read,
        caps.metadata,
        caps.create,
        caps.edit,
        caps.move_file,
        caps.delete_file,
        caps.command,
    ]
    .into_iter()
    .enumerate()
    .fold(0, |mask, (index, enabled)| {
        mask | ((enabled as u16) << index)
    })
}

const CORE_MASK_ALL: u16 = 0x1ff;

fn core_from_mask(mask: u16) -> crate::EffectiveCapabilities {
    crate::EffectiveCapabilities {
        browse: mask & 1 != 0,
        search: mask & 2 != 0,
        read: mask & 4 != 0,
        metadata: mask & 8 != 0,
        create: mask & 16 != 0,
        edit: mask & 32 != 0,
        move_file: mask & 64 != 0,
        delete_file: mask & 128 != 0,
        command: mask & 256 != 0,
        ..Default::default()
    }
}

fn changes_allowed(caps: crate::EffectiveCapabilities) -> bool {
    caps.create || caps.edit || caps.move_file || caps.delete_file
}

/// Stored OpenAI Secure MCP Tunnel configuration. The tunnel ID, API key and
/// executable path are redacted from Debug output.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct OpenAiTunnelSettings {
    pub tunnel_id: Option<String>,
    pub desktop_tunnel_id: Option<String>,
    pub api_key: Option<String>,
    pub(crate) protected_api_key: Option<VaultRecord>,
    pub binary_path: Option<String>,
    pub surface: Option<String>,
}

impl OpenAiTunnelSettings {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tunnel_id.is_none()
            && self.desktop_tunnel_id.is_none()
            && self.api_key.is_none()
            && self.protected_api_key.is_none()
            && self.binary_path.is_none()
            && self.surface.is_none()
    }
}

impl fmt::Debug for OpenAiTunnelSettings {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("OpenAiTunnelSettings")
            .field("tunnel_id", &self.tunnel_id.as_ref().map(|_| "[redacted]"))
            .field(
                "desktop_tunnel_id",
                &self.desktop_tunnel_id.as_ref().map(|_| "[redacted]"),
            )
            .field("api_key", &self.api_key.as_ref().map(|_| "[redacted]"))
            .field(
                "binary_path",
                &self.binary_path.as_ref().map(|_| "[redacted]"),
            )
            .field("surface", &self.surface)
            .finish()
    }
}

/// Stored Tailscale route configuration. The issuer host is redacted from
/// Debug output.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct TailscaleSettings {
    pub issuer: Option<String>,
    pub selected_root: Option<String>,
    pub local_port: Option<u64>,
    pub endpoint: Option<String>,
}

impl TailscaleSettings {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.issuer.is_none()
            && self.selected_root.is_none()
            && self.local_port.is_none()
            && self.endpoint.is_none()
    }
}

impl fmt::Debug for TailscaleSettings {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("TailscaleSettings")
            .field("issuer", &self.issuer.as_ref().map(|_| "[redacted]"))
            .field("selected_root", &self.selected_root)
            .field("local_port", &self.local_port)
            .field("endpoint", &self.endpoint)
            .finish()
    }
}

/// Stored zrok2 reserved-route configuration. The account token and proof
/// values are redacted from Debug output.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ZrokSettings {
    pub api_base_url: Option<String>,
    pub account_token: Option<String>,
    pub(crate) protected_account_token: Option<VaultRecord>,
    pub reserved_name: Option<String>,
    pub surface: Option<String>,
    pub proof_base_url: Option<String>,
    pub proof_path: Option<String>,
    pub proof_response: Option<String>,
}

impl ZrokSettings {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.api_base_url.is_none()
            && self.account_token.is_none()
            && self.protected_account_token.is_none()
            && self.reserved_name.is_none()
            && self.surface.is_none()
            && self.proof_base_url.is_none()
            && self.proof_path.is_none()
            && self.proof_response.is_none()
    }
}

impl fmt::Debug for ZrokSettings {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ZrokSettings")
            .field("api_base_url", &self.api_base_url)
            .field(
                "account_token",
                &self.account_token.as_ref().map(|_| "[redacted]"),
            )
            .field("reserved_name", &self.reserved_name)
            .field("surface", &self.surface)
            .field("proof_base_url", &self.proof_base_url)
            .field(
                "proof_path",
                &self.proof_path.as_ref().map(|_| "[redacted]"),
            )
            .field(
                "proof_response",
                &self.proof_response.as_ref().map(|_| "[redacted]"),
            )
            .finish()
    }
}

/// Stored per-channel configuration parsed from `settings.json`. A channel
/// with no stored fields keeps its enablement flag only and reports refused
/// when enabled.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConnectionSettings {
    pub openai_tunnel: OpenAiTunnelSettings,
    pub manual_origin: Option<ManualOriginSettings>,
    pub tailscale: TailscaleSettings,
    pub zrok2: ZrokSettings,
}

/// Owner-approved fixed local-only origin for a manually managed reverse
/// proxy. Generation prevents a disabled/re-enabled mapping reviving an old
/// admitted listener, even if the port is unchanged.
#[derive(Clone, PartialEq, Eq)]
pub struct ManualOriginSettings {
    local_port: u16,
    generation: String,
    cloudflared_binary: Option<String>,
}

impl fmt::Debug for ManualOriginSettings {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ManualOriginSettings")
            .field("local_port", &self.local_port)
            .field("cloudflared_configured", &self.cloudflared_binary.is_some())
            .finish_non_exhaustive()
    }
}

/// Exact trusted native picker selection held until the one new helper
/// generation is launched. No signatures or upstream integrity claim: the
/// owner selected the local installation. On Windows the held no-reparse
/// directory/leaf handles deny rename/delete and leaf writes across spawn.
pub struct CloudflaredSelection {
    profile: PathBuf,
    profile_identity: Vec<u8>,
    binary: PathBuf,
    port: u16,
    file: fs::File,
    #[cfg(windows)]
    _parents: Vec<fs::File>,
}

impl CloudflaredSelection {
    pub fn path(&self) -> &Path {
        &self.binary
    }
    pub fn port(&self) -> u16 {
        self.port
    }
    fn current(&self, settings: &Settings, profile: &Path) -> bool {
        self.profile == profile
            && directory_identity(profile).ok().as_ref() == Some(&self.profile_identity)
            && settings.cloudflared_setup_available(profile)
            && settings
                .validate_cloudflared_binary(profile, &self.binary)
                .ok()
                .as_ref()
                == Some(&self.binary)
            && self
                .file
                .metadata()
                .ok()
                .zip(fs::symlink_metadata(&self.binary).ok())
                .is_some_and(|(held, path)| same_cloudflared_file(&held, &path))
    }
}

#[cfg(unix)]
fn same_cloudflared_file(held: &fs::Metadata, path: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    path.file_type().is_file()
        && (
            held.dev(),
            held.ino(),
            held.mode(),
            held.uid(),
            held.size(),
            held.mtime(),
            held.mtime_nsec(),
            held.ctime(),
            held.ctime_nsec(),
        ) == (
            path.dev(),
            path.ino(),
            path.mode(),
            path.uid(),
            path.size(),
            path.mtime(),
            path.mtime_nsec(),
            path.ctime(),
            path.ctime_nsec(),
        )
}
#[cfg(windows)]
fn same_cloudflared_file(held: &fs::Metadata, path: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // Held parents deny deletion, the held executable denies writes and
    // deletion. These metadata checks reject an unsafe/changed path; no
    // reliance on a clock-only identity for an *unheld* executable.
    let unsafe_attributes = 0x400 | 0x1000 | 0x40000 | 0x400000;
    held.file_type().is_file()
        && path.file_type().is_file()
        && held.file_attributes() & unsafe_attributes == 0
        && path.file_attributes() & unsafe_attributes == 0
        && (
            held.creation_time(),
            held.last_write_time(),
            held.file_size(),
        ) == (
            path.creation_time(),
            path.last_write_time(),
            path.file_size(),
        )
}
#[cfg(not(any(unix, windows)))]
fn same_cloudflared_file(_: &fs::Metadata, _: &fs::Metadata) -> bool {
    false
}

/// One-shot in-process approval of the exact held picker selection and new
/// saved generation. Normal CLI/Core restarts never contain this receipt.
pub struct CloudflaredStartApproval {
    selection: CloudflaredSelection,
    config: ManualOriginSettings,
    expires_at: std::time::Instant,
}

impl CloudflaredStartApproval {
    pub(crate) fn admit(self, settings: &Settings, profile: &Path) -> Option<CloudflaredSelection> {
        if std::time::Instant::now() >= self.expires_at
            || !self.selection.current(settings, profile)
            || settings.connection_settings.manual_origin.as_ref() != Some(&self.config)
            || !Settings::load(profile).is_ok_and(|current| {
                current.connection_settings.manual_origin.as_ref() == Some(&self.config)
            })
        {
            return None;
        }
        Some(self.selection)
    }
}

#[cfg(windows)]
fn hold_windows_cloudflared(path: &Path) -> Option<(fs::File, Vec<fs::File>)> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_OPEN_NO_RECALL: u32 = 0x0010_0000;
    const UNSAFE_ATTRS: u32 = 0x400 | 0x1000 | 0x40000 | 0x400000;
    let mut parent_paths: Vec<_> = path.ancestors().skip(1).collect();
    parent_paths.reverse();
    let mut parents = Vec::with_capacity(parent_paths.len());
    for parent in parent_paths {
        let held = fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(
                FILE_FLAG_BACKUP_SEMANTICS
                    | FILE_FLAG_OPEN_REPARSE_POINT
                    | FILE_FLAG_OPEN_NO_RECALL,
            )
            .open(parent)
            .ok()?;
        let meta = held.metadata().ok()?;
        if !meta.file_type().is_dir() || meta.file_attributes() & UNSAFE_ATTRS != 0 {
            return None;
        }
        parents.push(held);
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.file_attributes() & UNSAFE_ATTRS != 0 {
        return None;
    }
    Some((file, parents))
}

/// Validated v5 profile settings. The default is an unconfigured profile.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// Monotonic owner epoch for the independently authorized ChatGPT Core
    /// roots and file/command ceiling; absent on older profiles.
    pub core_grant_generation: Option<String>,
    /// Opaque generation of the Gemini authorization ceiling (not a bearer).
    pub gemini_grant_generation: Option<String>,
    /// Separate explicit local owner opt-in, absent/false on existing profiles.
    pub gemini_desktop_enabled: bool,
    /// Gemini-only desktop grant epoch; does not rotate ChatGPT desktop state.
    pub gemini_desktop_grant_generation: Option<String>,
    /// Private epoch of the four desktop permission bits, not a bearer.
    pub desktop_grant_generation: Option<String>,
    pub disabled_permissions: Vec<String>,
    pub approved_roots: Vec<ApprovedRoot>,
    pub connections: ConnectionEnablement,
    pub connection_settings: ConnectionSettings,
    pub read_only: bool,
}

/// Owner setup hints that share one private-storage boundary check.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SetupAvailability {
    pub openai: bool,
    pub tailscale: bool,
    pub manual_origin: bool,
    pub cloudflared: bool,
}

impl Settings {
    /// Load `<profile>/settings.json`. A missing file is an unconfigured
    /// profile; any present file is validated strictly and fails closed. On
    /// Unix, a file that stores any channel configuration must be owner-only.
    pub fn load(profile: &Path) -> Result<Self, SettingsError> {
        Ok(Self::load_present(profile)?.unwrap_or_default())
    }

    fn load_present(profile: &Path) -> Result<Option<Self>, SettingsError> {
        Self::load_present_with_roots(profile, RootPaths::Canonical)
    }

    fn load_present_with_roots(
        profile: &Path,
        paths: RootPaths,
    ) -> Result<Option<Self>, SettingsError> {
        let Some(file) = read_bounded(&profile.join(SETTINGS_FILE))? else {
            return Ok(None);
        };
        let mut settings = Self::parse_with_roots(&file.bytes, paths)?;
        #[cfg(unix)]
        if settings.contains_channel_config() && file.mode & 0o077 != 0 {
            return Err(SettingsError::InsecurePermissions);
        }
        settings.bind_provider_records(profile)?;
        Ok(Some(settings))
    }

    fn bind_provider_records(&mut self, profile: &Path) -> Result<(), SettingsError> {
        let channels = &mut self.connection_settings;
        for (channel, record, recipient) in [
            (
                "openai_tunnel",
                &mut channels.openai_tunnel.protected_api_key,
                channels.openai_tunnel.binary_path.as_deref(),
            ),
            (
                "zrok2",
                &mut channels.zrok2.protected_account_token,
                channels.zrok2.api_base_url.as_deref(),
            ),
        ] {
            if let Some(record) = record {
                record.scope = Some(provider_vault::scope(
                    profile,
                    channel,
                    recipient.unwrap_or(""),
                )?);
            }
        }
        Ok(())
    }

    // Called with the exclusive owner profile lease during start. A failed
    // vault operation does not erase the source or take down unrelated Core
    // tools. It prevents launch with the exposed legacy key.
    pub(crate) fn migrate_provider_credentials(
        &mut self,
        profile: &Path,
    ) -> Result<(), SettingsError> {
        if self.connection_settings.openai_tunnel.api_key.is_none()
            && self.connection_settings.zrok2.account_token.is_none()
        {
            return Ok(());
        }
        let _guard = comgu_files::claim_mutation().ok_or(SettingsError::Unavailable)?;
        let path = profile.join(SETTINGS_FILE);
        let Some(original) = read_bounded(&path)? else {
            return Ok(());
        }; // Programmatic host settings only.
        let before = Self::parse(&original.bytes)?;
        if before.connection_settings.openai_tunnel.api_key
            != self.connection_settings.openai_tunnel.api_key
            || before.connection_settings.zrok2.account_token
                != self.connection_settings.zrok2.account_token
            || before.connection_settings.openai_tunnel.binary_path
                != self.connection_settings.openai_tunnel.binary_path
            || before.connection_settings.zrok2.api_base_url
                != self.connection_settings.zrok2.api_base_url
        {
            return Err(SettingsError::Unavailable);
        }
        #[cfg(unix)]
        if original.mode & 0o077 != 0 {
            return Err(SettingsError::InsecurePermissions);
        }
        let mut doc = strict_json::parse(&original.bytes).map_err(|_| SettingsError::Malformed)?;
        // Independently migrate each provider. An invalid or unavailable
        // legacy credential must not suppress the successful migration of
        // another provider. A pending legacy value is never launched.
        let mut changed = false;
        let mut pending = None;
        for channel in [ProviderSecret::OpenAi, ProviderSecret::Zrok] {
            match protect_provider_credential(profile, &mut doc, channel) {
                Ok(sealed) => changed |= sealed,
                Err(error) => {
                    pending.get_or_insert(error);
                }
            }
        }
        if !changed {
            return pending.map_or(Ok(()), Err);
        }
        let bytes = serde_json::to_vec(&doc).map_err(|_| SettingsError::Malformed)?;
        if bytes.len() > MAX_SETTINGS_BYTES {
            return Err(SettingsError::TooLarge);
        }
        let mut migrated = Self::parse(&bytes)?;
        migrated.bind_provider_records(profile)?;
        atomic_save(&path, Some(&original), &bytes)?;
        // Preserve in-memory capability ceilings; do not replace unrelated
        // runtime settings or reinterpret a concurrent grant.
        self.connection_settings.openai_tunnel.api_key =
            migrated.connection_settings.openai_tunnel.api_key;
        self.connection_settings.openai_tunnel.protected_api_key =
            migrated.connection_settings.openai_tunnel.protected_api_key;
        self.connection_settings.zrok2.account_token =
            migrated.connection_settings.zrok2.account_token;
        self.connection_settings.zrok2.protected_account_token =
            migrated.connection_settings.zrok2.protected_account_token;
        pending.map_or(Ok(()), Err)
    }

    /// True when any channel configuration is stored. Such a file may carry
    /// credentials, tunnel IDs, endpoints or an issuer, so on Unix it must be
    /// owner-only.
    #[cfg(unix)]
    fn contains_channel_config(&self) -> bool {
        self.connection_settings.manual_origin.is_some()
            || !self.connection_settings.openai_tunnel.is_empty()
            || !self.connection_settings.tailscale.is_empty()
            || !self.connection_settings.zrok2.is_empty()
    }

    /// Approved roots as `(alias, canonical path)` pairs for the File engine.
    #[must_use]
    pub fn root_pairs(&self) -> Vec<(String, PathBuf)> {
        self.approved_roots
            .iter()
            .filter(|root| root.chatgpt)
            .map(|root| (root.alias.clone(), root.path.clone()))
            .collect()
    }

    /// First-run inputs are bounded and validated before any native file
    /// picker or persistence. No source field or validation error echoes a key.
    pub fn validate_openai_credentials(
        tunnel_id: &str,
        api_key: &str,
    ) -> Result<(), SettingsError> {
        if comgu_tunnel::TunnelId::parse(tunnel_id).is_err()
            || api_key.is_empty()
            || api_key.len() > 512
            || !api_key.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(SettingsError::InvalidValue);
        }
        Ok(())
    }

    /// An optional second OpenAI tunnel must have its own distinct ID.
    /// Empty input is represented as None, not an aliased Core route.
    pub fn validate_openai_desktop_id(
        core_id: &str,
        desktop_id: Option<&str>,
    ) -> Result<(), SettingsError> {
        if let Some(id) = desktop_id {
            let core =
                comgu_tunnel::TunnelId::parse(core_id).map_err(|_| SettingsError::InvalidValue)?;
            checked_openai_desktop_id(&core, id).map_err(|_| SettingsError::InvalidValue)?;
        }
        Ok(())
    }

    /// A nonsecret local owner readiness hint, not merely ID presence or a
    /// published Desktop route. Core remains independently usable when the
    /// optional second tunnel is invalid or unavailable.
    #[must_use]
    pub fn openai_desktop_saved(&self) -> bool {
        self.openai_program_scope_current()
            && crate::connections::saved_openai_desktop_ready(
                &self.connection_settings.openai_tunnel,
            )
    }

    /// An attempted optional Desktop ID that cannot be validated against a
    /// distinct valid Core ID. Keep the private original setting for owner
    /// repair; never represent it as an enabled/ready Desktop route.
    #[must_use]
    pub fn openai_desktop_invalid(&self) -> bool {
        let stored = &self.connection_settings.openai_tunnel;
        let Some(id) = stored
            .desktop_tunnel_id
            .as_deref()
            .filter(|id| !id.is_empty())
        else {
            return false;
        };
        let Some(core) = stored
            .tunnel_id
            .as_deref()
            .and_then(|id| comgu_tunnel::TunnelId::parse(id).ok())
        else {
            return true;
        };
        checked_openai_desktop_id(&core, id).is_err()
    }

    /// One private-storage boundary check for every owner setup hint.
    #[must_use]
    pub fn setup_availability(&self, profile: &Path) -> SetupAvailability {
        let storage = Self::private_setup_storage_available(profile);
        SetupAvailability {
            openai: !self.connections.openai_tunnel && storage,
            tailscale: cfg!(any(unix, windows)) && !self.connections.tailscale && storage,
            manual_origin: storage,
            cloudflared: cfg!(any(target_os = "linux", windows))
                && storage
                && !self.connections.openai_tunnel
                && !self.connections.zrok2,
        }
    }

    /// Verify the actual local credential-storage boundary without returning
    /// any credentials to the renderer. Windows uses the held-file private
    /// settings helper; no inherited-default ACL fallback is allowed.
    #[must_use]
    pub fn openai_setup_available(&self, profile: &Path) -> bool {
        self.setup_availability(profile).openai
    }

    /// Return only validated, non-secret tunnel identifiers for owner setup.
    /// Do not resolve an OS vault record or project the stored executable.
    #[must_use]
    pub fn openai_setup_ids(&self) -> (Option<&str>, Option<&str>) {
        let stored = &self.connection_settings.openai_tunnel;
        (
            stored
                .tunnel_id
                .as_deref()
                .filter(|id| comgu_tunnel::TunnelId::parse(id).is_ok()),
            stored
                .desktop_tunnel_id
                .as_deref()
                .filter(|id| comgu_tunnel::TunnelId::parse(id).is_ok()),
        )
    }

    #[must_use]
    pub fn openai_credential_state(&self) -> &'static str {
        let stored = &self.connection_settings.openai_tunnel;
        if stored.protected_api_key.is_some() {
            "protected"
        } else if stored.api_key.is_some() {
            "legacy_pending"
        } else {
            "missing"
        }
    }

    /// Stock Unix socket / Windows service-pipe LocalAPI observation only. This is not a route reservation,
    /// does not configure Serve/Funnel and does not grant or publish MCP.
    #[must_use]
    pub fn tailscale_setup_available(&self, profile: &Path) -> bool {
        self.setup_availability(profile).tailscale
    }

    /// Manual setup changes only a fixed local bind; no proxy, public
    /// service or external account is contacted.
    #[must_use]
    pub fn manual_origin_setup_available(&self, profile: &Path) -> bool {
        self.setup_availability(profile).manual_origin
    }

    #[must_use]
    pub fn manual_origin_port(&self) -> Option<u16> {
        self.connection_settings
            .manual_origin
            .as_ref()
            .map(|mode| mode.local_port)
    }

    /// Optional explicitly owner-selected Quick Tunnel helper for the same
    /// filtered origin. A manual-only origin never starts a provider.
    #[must_use]
    pub fn cloudflared_configured(&self) -> bool {
        self.connection_settings
            .manual_origin
            .as_ref()
            .is_some_and(|mode| mode.cloudflared_binary.is_some())
    }

    #[must_use]
    pub fn cloudflared_setup_available(&self, profile: &Path) -> bool {
        self.setup_availability(profile).cloudflared
    }

    /// Hold the selected local executable and its Windows canonical
    /// parents before the native consent is displayed. The returned object
    /// is not an authorization; only the trusted native controller can
    /// consume it after owner confirmation and a successful edit.
    pub fn select_cloudflared_helper(
        &self,
        profile: &Path,
        port: u16,
        binary: &Path,
    ) -> Option<CloudflaredSelection> {
        if port < 1024 || !self.cloudflared_setup_available(profile) {
            return None;
        }
        let binary = self.validate_cloudflared_binary(profile, binary).ok()?;
        #[cfg(windows)]
        let (file, parents) = hold_windows_cloudflared(&binary)?;
        #[cfg(not(windows))]
        let file = fs::File::open(&binary).ok()?;
        let selection = CloudflaredSelection {
            profile: profile.to_owned(),
            profile_identity: directory_identity(profile).ok()?,
            binary,
            port,
            file,
            #[cfg(windows)]
            _parents: parents,
        };
        selection.current(self, profile).then_some(selection)
    }

    /// Trusted in-process owner controller only, after affirmative native
    /// confirmation of this exact held picker selection and settings edit.
    pub fn owner_cloudflared_start_approval(
        &self,
        profile: &Path,
        selection: CloudflaredSelection,
    ) -> Option<CloudflaredStartApproval> {
        let admitted = self.cloudflared_binary(profile)?;
        if self.manual_origin_port() != Some(selection.port)
            || Path::new(admitted.path()) != selection.path()
            || !selection.current(self, profile)
        {
            return None;
        }
        Some(CloudflaredStartApproval {
            selection,
            config: self.connection_settings.manual_origin.clone()?,
            expires_at: std::time::Instant::now() + std::time::Duration::from_secs(30),
        })
    }

    pub(crate) fn cloudflared_binary(&self, profile: &Path) -> Option<comgu_tunnel::LocatedBinary> {
        let path = self
            .connection_settings
            .manual_origin
            .as_ref()?
            .cloudflared_binary
            .as_deref()?;
        if !self.cloudflared_setup_available(profile) {
            return None;
        }
        // Revalidate the actual local executable every startup, including
        // new workspace shares after the original native owner selection.
        let validated = self
            .validate_cloudflared_binary(profile, Path::new(path))
            .ok()?;
        (validated == Path::new(path)).then(|| comgu_tunnel::LocatedBinary::new(path))?
    }

    fn validate_cloudflared_binary(
        &self,
        profile: &Path,
        binary: &Path,
    ) -> Result<PathBuf, SettingsError> {
        let invalid = SettingsError::ProviderConfigurationUnavailable;
        let text = binary.to_str().ok_or(invalid)?;
        if !binary.is_absolute()
            || text.starts_with(r"\\")
            || text.starts_with("//")
            || text.bytes().any(|byte| byte.is_ascii_control())
        {
            return Err(invalid);
        }
        let metadata = fs::symlink_metadata(binary).map_err(|_| invalid)?;
        if !metadata.file_type().is_file() {
            return Err(invalid);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // Same owner-executable model as the existing saved OpenAI
            // helper. No writable-by-group/other executable trust.
            let uid = rustix::process::geteuid().as_raw();
            let executable = if metadata.uid() == uid {
                metadata.mode() & 0o100 != 0
            } else if metadata.uid() == 0 {
                metadata.mode() & 0o001 != 0
            } else {
                false
            };
            if !executable || metadata.mode() & 0o022 != 0 {
                return Err(invalid);
            }
        }
        #[cfg(windows)]
        if !binary
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err(invalid);
        }
        let canonical = normalize_canonical(fs::canonicalize(binary).map_err(|_| invalid)?)
            .map_err(|_| invalid)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let uid = rustix::process::geteuid().as_raw();
            // A mode-0755 directory owned by another user still permits
            // that user to replace children. Only root/current ancestors.
            for ancestor in canonical.ancestors().skip(1) {
                let meta = fs::symlink_metadata(ancestor).map_err(|_| invalid)?;
                if !meta.file_type().is_dir()
                    || !matches!(meta.uid(), 0) && meta.uid() != uid
                    || meta.mode() & 0o022 != 0
                {
                    return Err(invalid);
                }
            }
        }
        if is_contained(profile, &canonical)
            || self
                .approved_roots
                .iter()
                .any(|root| is_contained(&root.path, &canonical))
        {
            return Err(invalid);
        }
        Ok(canonical)
    }

    pub(crate) fn manual_origin_guard(
        &self,
        profile: &Path,
    ) -> Option<comgu_files::OwnerAuthority> {
        let expected = self.connection_settings.manual_origin.clone()?;
        if !Self::private_setup_storage_available(profile) {
            return None;
        }
        let identity = directory_identity(profile).ok()?;
        let profile = profile.to_owned();
        let retired = std::sync::atomic::AtomicBool::new(false);
        use std::sync::atomic::Ordering;
        Some(std::sync::Arc::new(move || {
            if retired.load(Ordering::Acquire) {
                return false;
            }
            let valid = Self::private_setup_storage_available(&profile)
                && directory_identity(&profile).ok().as_ref() == Some(&identity)
                && Self::load_present_with_roots(&profile, RootPaths::SpellingOnly).is_ok_and(
                    |current| {
                        current.is_some_and(|current| {
                            current.connection_settings.manual_origin.as_ref() == Some(&expected)
                        })
                    },
                );
            if !valid {
                retired.store(true, Ordering::Release);
            }
            valid && !retired.load(Ordering::Acquire)
        }))
    }

    fn private_setup_storage_available(profile: &Path) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            fs::symlink_metadata(profile).is_ok_and(|meta| {
                meta.is_dir()
                    && !meta.file_type().is_symlink()
                    && meta.uid() == rustix::process::geteuid().as_raw()
                    && meta.mode() & 0o077 == 0
            })
        }
        #[cfg(windows)]
        {
            comgu_profile::private_settings_setup_available(profile)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = profile;
            false
        }
    }

    /// Whether an existing provider configuration passes local setup validation.
    /// This is not proof of provider reachability or live route authorization.
    #[must_use]
    pub fn saved_provider_ready(&self, name: &str) -> bool {
        (name != "openai_tunnel" || self.openai_program_scope_current())
            && crate::connections::saved_provider_ready(&self.connection_settings, name)
    }

    fn openai_program_scope_current(&self) -> bool {
        self.connection_settings
            .openai_tunnel
            .binary_path
            .as_deref()
            .is_some_and(|p| crate::provider_bundle::scope_admits(self, Path::new(p)))
    }

    /// Connection configuration derived from the enablement flags and stored
    /// channel configuration.
    #[must_use]
    pub fn connection_config(&self) -> ConnectionConfig {
        ConnectionConfig::from_settings(self)
    }

    fn parse(bytes: &[u8]) -> Result<Self, SettingsError> {
        Self::parse_with_roots(bytes, RootPaths::Canonical)
    }

    fn parse_with_roots(bytes: &[u8], paths: RootPaths) -> Result<Self, SettingsError> {
        if bytes.len() > MAX_SETTINGS_BYTES {
            return Err(SettingsError::TooLarge);
        }
        let value = strict_json::parse(bytes).map_err(|_| SettingsError::Malformed)?;
        let object = value.as_object().ok_or(SettingsError::InvalidValue)?;
        if object.keys().any(|key| {
            !matches!(
                key.as_str(),
                "version"
                    | "approved_roots"
                    | "connections"
                    | "read_only"
                    | "disabled_permissions"
                    | "core_grant_generation"
                    | "gemini_grant_generation"
                    | "gemini_desktop_enabled"
                    | "gemini_desktop_grant_generation"
                    | "desktop_grant_generation"
            )
        }) {
            return Err(SettingsError::UnknownField);
        }
        if object.get("version").and_then(Value::as_u64) != Some(SETTINGS_VERSION) {
            return Err(SettingsError::InvalidValue);
        }
        let roots_value = object
            .get("approved_roots")
            .ok_or(SettingsError::InvalidValue)?;
        let roots_array = roots_value.as_array().ok_or(SettingsError::InvalidValue)?;
        if roots_array.len() > MAX_APPROVED_ROOTS {
            return Err(SettingsError::InvalidRoot);
        }
        let mut approved_roots = Vec::with_capacity(roots_array.len());
        for entry in roots_array {
            let entry = entry.as_object().ok_or(SettingsError::InvalidRoot)?;
            if entry.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    "alias"
                        | "path"
                        | "chatgpt"
                        | "gemini"
                        | "gemini_command"
                        | "gemini_command_identity"
                        | "gemini_full_grant"
                )
            }) {
                return Err(SettingsError::UnknownField);
            }
            let alias = entry
                .get("alias")
                .and_then(Value::as_str)
                .ok_or(SettingsError::InvalidRoot)?;
            let path = entry
                .get("path")
                .and_then(Value::as_str)
                .ok_or(SettingsError::InvalidRoot)?;
            let mut root = match paths {
                RootPaths::Canonical => validate_root(alias, path)?,
                RootPaths::SpellingOnly => validate_root_spelling(alias, path)?,
            };
            if let Some(value) = entry.get("chatgpt") {
                root.chatgpt = value.as_bool().ok_or(SettingsError::InvalidRoot)?;
            }
            if let Some(value) = entry.get("gemini") {
                let mode = value.as_str().ok_or(SettingsError::InvalidRoot)?;
                if !matches!(mode, "off" | "read" | "edit" | "full") {
                    return Err(SettingsError::InvalidRoot);
                }
                root.gemini = mode.to_owned();
            }
            if let Some(value) = entry.get("gemini_command") {
                root.gemini_command = value.as_bool().ok_or(SettingsError::InvalidRoot)?;
            }
            if let Some(value) = entry.get("gemini_command_identity") {
                let identity = value.as_str().ok_or(SettingsError::InvalidRoot)?;
                if !matches!(identity.len(), 32 | 48)
                    || !identity
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                {
                    return Err(SettingsError::InvalidRoot);
                }
                root.gemini_command_identity = Some(identity.to_owned());
            }
            if let Some(value) = entry.get("gemini_full_grant") {
                let grant = value.as_object().ok_or(SettingsError::InvalidRoot)?;
                if grant.len() != 2
                    || grant
                        .keys()
                        .any(|key| !matches!(key.as_str(), "identity" | "ceiling"))
                {
                    return Err(SettingsError::InvalidRoot);
                }
                let identity = grant
                    .get("identity")
                    .and_then(Value::as_str)
                    .ok_or(SettingsError::InvalidRoot)?;
                let ceiling = grant
                    .get("ceiling")
                    .and_then(Value::as_u64)
                    .filter(|value| *value > 0 && *value <= u64::from(CORE_MASK_ALL))
                    .ok_or(SettingsError::InvalidRoot)? as u16;
                if !matches!(identity.len(), 32 | 48)
                    || !identity
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                {
                    return Err(SettingsError::InvalidRoot);
                }
                root.gemini_full_grant = Some(GeminiFullGrant {
                    identity: identity.into(),
                    ceiling,
                });
            }
            if (root.gemini == "full") != root.gemini_full_grant.is_some() {
                return Err(SettingsError::InvalidRoot);
            }
            approved_roots.push(root);
        }
        match paths {
            RootPaths::Canonical => check_root_overlaps(&approved_roots)?,
            RootPaths::SpellingOnly => {
                // Physical overlap cannot be decided before canonicalization.
                // The live Core guard separately inspects all readable roots.
                for (index, root) in approved_roots.iter().enumerate() {
                    if approved_roots[..index]
                        .iter()
                        .any(|other| root.alias.eq_ignore_ascii_case(&other.alias))
                    {
                        return Err(SettingsError::InvalidRoot);
                    }
                }
            }
        }
        let connections_value = object
            .get("connections")
            .ok_or(SettingsError::InvalidValue)?;
        let connections_object = connections_value
            .as_object()
            .ok_or(SettingsError::InvalidValue)?;
        if connections_object.keys().any(|key| {
            !matches!(
                key.as_str(),
                "gemini_gateway" | "tailscale" | "zrok2" | "openai_tunnel" | "manual_origin"
            )
        }) {
            return Err(SettingsError::UnknownField);
        }
        let gemini_gateway = connections_object
            .get("gemini_gateway")
            .and_then(Value::as_bool)
            .ok_or(SettingsError::InvalidValue)?;
        let (tailscale, tailscale_settings) = parse_tailscale(
            connections_object
                .get("tailscale")
                .ok_or(SettingsError::InvalidValue)?,
        )?;
        let (zrok2, zrok_settings) = parse_zrok(
            connections_object
                .get("zrok2")
                .ok_or(SettingsError::InvalidValue)?,
        )?;
        let (openai_tunnel, openai_settings) = parse_openai(
            connections_object
                .get("openai_tunnel")
                .ok_or(SettingsError::InvalidValue)?,
        )?;
        let connections = ConnectionEnablement {
            gemini_gateway,
            tailscale,
            zrok2,
            openai_tunnel,
        };
        let manual_origin = match connections_object.get("manual_origin") {
            None | Some(Value::Bool(false)) => None,
            Some(value) => {
                let (enabled, object) =
                    channel_object(value, &["local_port", "generation", "cloudflared_binary"])?;
                let local_port = optional_u64(object, "local_port")?
                    .and_then(|port| u16::try_from(port).ok())
                    .filter(|port| *port >= 1024)
                    .ok_or(SettingsError::InvalidValue)?;
                let generation = optional_string(object, "generation")?
                    .filter(|value| {
                        value.len() == 32
                            && value
                                .bytes()
                                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    })
                    .ok_or(SettingsError::InvalidValue)?;
                if !enabled {
                    return Err(SettingsError::InvalidValue);
                }
                let cloudflared_binary = optional_string(object, "cloudflared_binary")?;
                Some(ManualOriginSettings {
                    local_port,
                    generation,
                    cloudflared_binary,
                })
            }
        };
        let connection_settings = ConnectionSettings {
            openai_tunnel: openai_settings,
            manual_origin,
            tailscale: tailscale_settings,
            zrok2: zrok_settings,
        };
        let read_only = object
            .get("read_only")
            .and_then(Value::as_bool)
            .ok_or(SettingsError::InvalidValue)?;
        let core_grant_generation = match object.get("core_grant_generation") {
            None => None,
            Some(Value::String(value))
                if value.len() == 32
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) =>
            {
                Some(value.clone())
            }
            _ => return Err(SettingsError::InvalidValue),
        };
        let gemini_grant_generation = match object.get("gemini_grant_generation") {
            None => None,
            Some(Value::String(value))
                if value.len() == 32
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) =>
            {
                Some(value.clone())
            }
            _ => return Err(SettingsError::InvalidValue),
        };
        let gemini_desktop_enabled = match object.get("gemini_desktop_enabled") {
            None => false,
            Some(Value::Bool(enabled)) => *enabled,
            _ => return Err(SettingsError::InvalidValue),
        };
        let gemini_desktop_grant_generation = match object.get("gemini_desktop_grant_generation") {
            None => None,
            Some(Value::String(value))
                if value.len() == 32
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) =>
            {
                Some(value.clone())
            }
            _ => return Err(SettingsError::InvalidValue),
        };
        let desktop_grant_generation = match object.get("desktop_grant_generation") {
            None => None,
            Some(Value::String(value))
                if value.len() == 32
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) =>
            {
                Some(value.clone())
            }
            _ => return Err(SettingsError::InvalidValue),
        };
        Ok(Self {
            core_grant_generation,
            gemini_grant_generation,
            gemini_desktop_enabled,
            gemini_desktop_grant_generation,
            desktop_grant_generation,
            disabled_permissions: permission_names(object.get("disabled_permissions"))?,
            approved_roots,
            connections,
            connection_settings,
            read_only,
        })
    }
}

/// Only these edits can be made from a local settings controller. Channel
/// credentials are never round-tripped through any client.
pub enum SettingsEdit {
    ReadOnly(bool),
    /// Explicit trusted local owner choice; not an MCP or remote operation.
    /// Separate from global Desktop permission and ChatGPT's own grants.
    GeminiDesktopEnabled(bool),
    /// Per-workspace command consent: the owner shown the exact native folder
    /// must confirm again if path, identity or material grant changed.
    GeminiCommand {
        alias: String,
        enabled: bool,
        host_ceiling: crate::EffectiveCapabilities,
        selection: Option<GeminiCommandSelection>,
    },
    /// The native controller must show the exact selected workspace and
    /// equivalent Core ceiling. Full Desktop is an independent explicit
    /// choice shown in that same native confirmation, not folder isolation.
    GeminiShared {
        alias: String,
        chatgpt: bool,
        host_ceiling: crate::EffectiveCapabilities,
        selection: GeminiSharedSelection,
        desktop: bool,
    },
    /// Replace/retire one explicitly owner-approved local-only manual origin.
    /// Native consent is required by the desktop owner for a new port.
    ManualOrigin(Option<u16>),
    /// Start the explicitly selected local Quick Tunnel helper on the same
    /// filtered origin. Native owner confirmation is separate from selection.
    ConfigureCloudflared {
        port: u16,
        binary: PathBuf,
    },
    /// Change the enable bit of exactly one already saved provider.
    ProviderEnabled {
        name: String,
        enabled: bool,
    },
    /// A write-only owner setup for the disabled ChatGPT Core provider.
    ConfigureOpenAiCore {
        tunnel_id: String,
        desktop_tunnel_id: Option<String>,
        api_key: String,
        binary: PathBuf,
    },
    /// Save protected credentials and explicitly enable in one atomic edit.
    /// The desktop must bind this edit to native publication consent.
    ConfigureAndEnableOpenAiCore {
        tunnel_id: String,
        desktop_tunnel_id: Option<String>,
        api_key: String,
        binary: PathBuf,
    },
    /// Remove the saved local key only, while the provider is disabled.
    ForgetOpenAiCredential,
    /// Write-only owner setup for an existing Unix Tailscale /comgu mapping.
    /// No arbitrary LocalAPI endpoint or remote publication can be requested.
    ConfigureTailscaleObserver {
        issuer: String,
        selected_root: String,
        local_port: u16,
    },
    Permission {
        name: String,
        enabled: bool,
    },
    Add(PathBuf),
    /// Native folder picker, for Gemini read/find only (never GPT in the
    /// intermediate or final settings). Existing rows are never modified.
    AddGeminiReadOnly(PathBuf),
    Rename {
        alias: String,
        replacement: String,
    },
    Remove(String),
    /// Compatibility mode for read/off and retaining an already persisted
    /// edit preference. Without a trusted host ceiling this cannot promote
    /// a folder to edit; use ShareQualified for an explicit owner promotion.
    Share {
        alias: String,
        chatgpt: bool,
        gemini: String,
    },
    /// Guided local owner change. The ceiling comes from the trusted native
    /// host, never renderer/remote input. Only promotion to edit needs a new
    /// native preflight; retaining or reducing existing settings stays possible.
    ShareQualified {
        alias: String,
        chatgpt: bool,
        gemini: String,
        host_ceiling: crate::EffectiveCapabilities,
    },
}

pub const PERMISSIONS: [&str; 13] = [
    "browse",
    "search",
    "read",
    "metadata",
    "create",
    "edit",
    "move_file",
    "delete_file",
    "command",
    "screen",
    "control",
    "clipboard_read",
    "clipboard_write",
];

fn permission_names(value: Option<&Value>) -> Result<Vec<String>, SettingsError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let mut names = Vec::new();
    for entry in value.as_array().ok_or(SettingsError::InvalidValue)? {
        let name = entry.as_str().ok_or(SettingsError::InvalidValue)?;
        if !PERMISSIONS.contains(&name) || names.iter().any(|n| n == name) {
            return Err(SettingsError::InvalidValue);
        }
        names.push(name.to_owned());
    }
    Ok(names)
}

impl Settings {
    pub fn restrict(&self, mut caps: crate::EffectiveCapabilities) -> crate::EffectiveCapabilities {
        for name in &self.disabled_permissions {
            match name.as_str() {
                "browse" => caps.browse = false,
                "search" => caps.search = false,
                "read" => caps.read = false,
                "metadata" => caps.metadata = false,
                "create" => caps.create = false,
                "edit" => caps.edit = false,
                "move_file" => caps.move_file = false,
                "delete_file" => caps.delete_file = false,
                "command" => caps.command = false,
                "screen" => caps.screen = false,
                "control" => caps.control = false,
                "clipboard_read" => caps.clipboard_read = false,
                "clipboard_write" => caps.clipboard_write = false,
                _ => return crate::read_only_capabilities(caps),
            }
        }
        if self.read_only {
            crate::read_only_capabilities(caps)
        } else {
            caps
        }
    }

    /// Owner-only availability hint for promoting an already-approved folder
    /// to Gemini Edit (existing-file updates). Windows qualifies its held
    /// native editor; Linux qualifies the existing Core V4A update engine.
    /// Neither grants permission nor mutates settings. The owner must save
    /// Edit explicitly and the runtime rebinds actual root identities.
    #[must_use]
    pub fn gemini_edit_available(
        &self,
        alias: &str,
        host_ceiling: crate::EffectiveCapabilities,
    ) -> bool {
        #[cfg(windows)]
        {
            crate::gemini_edit_backend::edit_available(self, alias, host_ceiling)
        }
        #[cfg(target_os = "linux")]
        {
            let live = self.restrict(host_ceiling);
            live.read
                && live.edit
                && self
                    .approved_roots
                    .iter()
                    .find(|root| root.alias == alias)
                    .is_some_and(|root| {
                        directory_identity(&root.path).is_ok()
                            && comgu_files::ApprovedRoots::new()
                                .add_root(&root.alias, &root.path)
                                .is_ok()
                    })
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = (alias, host_ceiling);
            false
        }
    }

    /// Positive qualification of a new owner consent; never changes settings.
    pub fn gemini_shared_selection(
        &self,
        alias: &str,
        host: crate::EffectiveCapabilities,
    ) -> Option<GeminiSharedSelection> {
        if self.read_only || !cfg!(any(windows, target_os = "linux")) {
            return None;
        }
        let capabilities = self.restrict(host);
        if core_mask(capabilities) == 0 {
            return None;
        }
        let root = self
            .approved_roots
            .iter()
            .find(|root| root.alias == alias)?;
        let verified = validate_root(alias, root.path.to_str()?).ok()?;
        if verified.path != root.path
            || comgu_files::ApprovedRoots::new()
                .add_root(alias, &verified.path)
                .is_err()
        {
            return None;
        }
        let identity = directory_identity(&verified.path).ok()?;
        Some(GeminiSharedSelection {
            alias: alias.into(),
            path: verified.path,
            identity,
            previous: root.clone(),
            core_generation: self.core_grant_generation.clone(),
            gemini_generation: self.gemini_grant_generation.clone(),
            desktop_generation: self.gemini_desktop_grant_generation.clone(),
            gpt_desktop_generation: self.desktop_grant_generation.clone(),
            capabilities,
        })
    }

    pub fn gemini_equivalent_available(
        &self,
        alias: &str,
        host: crate::EffectiveCapabilities,
    ) -> bool {
        self.gemini_shared_selection(alias, host).is_some()
    }

    pub fn gemini_equivalent_active_for(
        &self,
        alias: &str,
        host: crate::EffectiveCapabilities,
    ) -> bool {
        self.gemini_full_capabilities(alias, host)
            .is_some_and(|caps| {
                core_mask(caps) != 0
                    && core_mask(caps) == core_mask(self.restrict(host))
                    && (!caps.command || self.gemini_command_active_for(alias, host))
            })
    }

    /// Actual per-workspace equivalent Core ceiling, not the global union.
    /// Retained grant limits never grow from a later settings or GPT toggle.
    pub(crate) fn gemini_full_capabilities(
        &self,
        alias: &str,
        host: crate::EffectiveCapabilities,
    ) -> Option<crate::EffectiveCapabilities> {
        if self.gemini_grant_generation.is_none() || !cfg!(any(windows, target_os = "linux")) {
            return None;
        }
        let root = self
            .approved_roots
            .iter()
            .find(|root| root.alias == alias && root.gemini == "full")?;
        let grant = root.gemini_full_grant.as_ref()?;
        let verified = validate_root(alias, root.path.to_str()?).ok()?;
        if verified.path != root.path
            || comgu_gemini_gateway::crypto::hex(&directory_identity(&verified.path).ok()?)
                != grant.identity
        {
            return None;
        }
        Some(
            self.restrict(host)
                .intersection(core_from_mask(grant.ceiling)),
        )
    }

    /// The same native default confinement as GPT is available on supported
    /// Windows/Linux hosts. Actual platform admission is checked at spawn;
    /// this inexpensive projection is not an assertion that the OS admitted
    /// every future process or offers stronger read/network/UI isolation.
    pub fn gemini_command_available(
        &self,
        alias: &str,
        host: crate::EffectiveCapabilities,
    ) -> bool {
        let live = self.restrict(host);
        cfg!(any(windows, target_os = "linux"))
            && live.command
            && self.approved_roots.iter().any(|root| {
                root.alias == alias
                    && root.gemini != "off"
                    && if root.gemini == "full" {
                        self.gemini_full_capabilities(alias, host)
                            .is_some_and(|caps| caps.command)
                    } else {
                        live.read
                    }
            })
    }

    pub fn gemini_command_selection(
        &self,
        alias: &str,
        host: crate::EffectiveCapabilities,
    ) -> Option<GeminiCommandSelection> {
        if !self.gemini_command_available(alias, host) {
            return None;
        }
        let root = self
            .approved_roots
            .iter()
            .find(|root| root.alias == alias)?;
        let verified = validate_root(alias, root.path.to_str()?).ok()?;
        if verified.path != root.path {
            return None;
        }
        let identity = directory_identity(&verified.path).ok()?;
        Some(GeminiCommandSelection {
            alias: alias.to_owned(),
            path: verified.path,
            identity,
            generation: self.gemini_grant_generation.clone(),
            share: root.gemini.clone(),
            // Only material command/read permissions; unrelated UI edits do
            // not invalidate a previously shown local selection.
            ceiling: crate::EffectiveCapabilities {
                read: self.restrict(host).read,
                command: self.restrict(host).command,
                ..crate::EffectiveCapabilities::default()
            },
        })
    }

    /// Qualify only persisted owner-approved directory identities. A settings
    /// flag without its proof or a replaced directory is not a command grant.
    pub(crate) fn gemini_command_roots(
        &self,
        host: crate::EffectiveCapabilities,
    ) -> Vec<(String, Vec<u8>)> {
        if self.gemini_grant_generation.is_none() {
            return Vec::new();
        }
        self.approved_roots
            .iter()
            .filter(|root| root.gemini_command && self.gemini_command_available(&root.alias, host))
            .filter_map(|root| {
                let selection = self.gemini_command_selection(&root.alias, host)?;
                if root.gemini_command_identity.as_deref()
                    != Some(comgu_gemini_gateway::crypto::hex(&selection.identity).as_str())
                {
                    return None;
                }
                Some((root.alias.clone(), selection.identity))
            })
            .collect()
    }

    pub fn gemini_command_active_for(
        &self,
        alias: &str,
        host: crate::EffectiveCapabilities,
    ) -> bool {
        self.gemini_grant_generation.is_some()
            && self
                .approved_roots
                .iter()
                .find(|root| root.alias == alias)
                .is_some_and(|root| {
                    root.gemini_command
                        && self
                            .gemini_command_selection(alias, host)
                            .is_some_and(|selection| {
                                root.gemini_command_identity.as_deref()
                                    == Some(
                                        comgu_gemini_gateway::crypto::hex(&selection.identity)
                                            .as_str(),
                                    )
                            })
                })
    }

    // The generic V4A backend uses Core's approved existing-file update
    // contract, separate from the held exact snippet CAS editor. Its actual
    // root identities are bound to pairing, never inferred from read sharing.
    pub(crate) fn gemini_generic_edit_roots(
        &self,
        host_ceiling: crate::EffectiveCapabilities,
    ) -> Vec<(String, Vec<u8>)> {
        self.approved_roots
            .iter()
            .filter(|root| {
                (root.gemini == "edit" && self.gemini_edit_available(&root.alias, host_ceiling))
                    || self
                        .gemini_full_capabilities(&root.alias, host_ceiling)
                        .is_some_and(changes_allowed)
            })
            .filter_map(|root| {
                directory_identity(&root.path)
                    .ok()
                    .map(|id| (root.alias.clone(), id))
            })
            .collect()
    }

    /// Separate Gemini Full Desktop ceiling. The host supplies only its
    /// actual installed backend's permitted desktop bits. Existing ChatGPT
    /// access never enables this until a persisted local owner opt-in has its
    /// own epoch. This projection grants no file, terminal or provider rights.
    #[must_use]
    pub fn gemini_desktop_grant(
        &self,
        host_ceiling: crate::EffectiveCapabilities,
    ) -> crate::EffectiveCapabilities {
        if !self.gemini_desktop_enabled || self.gemini_desktop_grant_generation.is_none() {
            return crate::EffectiveCapabilities::default();
        }
        self.desktop_ceiling().intersection(host_ceiling)
    }

    fn same_gemini_desktop_ceiling(&self, other: &Self) -> bool {
        self.gemini_desktop_enabled == other.gemini_desktop_enabled
            && (!self.gemini_desktop_enabled || self.desktop_ceiling() == other.desktop_ceiling())
    }

    fn core_ceiling(&self) -> crate::EffectiveCapabilities {
        self.restrict(crate::core_capabilities())
    }

    fn sorted_core_roots(&self) -> Vec<(String, PathBuf)> {
        let mut roots = self.root_pairs();
        roots.sort_unstable();
        roots
    }

    fn core_root_identities(&self) -> Result<Vec<CoreRootIdentity>, SettingsError> {
        self.sorted_core_roots()
            .into_iter()
            .map(|(alias, path)| {
                let identity = directory_identity(&path)?;
                Ok((alias, path, identity))
            })
            .collect()
    }

    fn same_core_grant(&self, other: &Self) -> bool {
        self.core_ceiling() == other.core_ceiling()
            && self.sorted_core_roots() == other.sorted_core_roots()
    }

    fn core_disk_scope(profile: &Path) -> Result<CoreDiskScope, SettingsError> {
        crate::validate_profile(profile).map_err(|_| SettingsError::Unsafe)?;
        let identity = directory_identity(profile)?;
        // Decode and validate the bounded private settings even when a root
        // cannot be reached. This spelling-only view never populates the
        // File engine, authorizes a path, or replaces the strict load/edit.
        let settings = Self::load_present_with_roots(profile, RootPaths::SpellingOnly)?;
        let present = settings.is_some();
        let settings = settings.unwrap_or_default();
        let mut roots = Vec::new();
        let mut canonical_roots = Vec::new();
        let mut available = true;
        for root in &settings.approved_roots {
            let path = observe_root_path(&root.path)?;
            let (usable, native_identity) = if let Some(path) = &path {
                canonical_roots.push(ApprovedRoot {
                    path: path.clone(),
                    ..root.clone()
                });
                let usable = observed_directory(path)?;
                let native_identity = if root.chatgpt && usable {
                    observe_directory_identity(path)?
                } else {
                    None
                };
                (usable, native_identity)
            } else {
                (false, None)
            };
            // Continue observing every root; one unavailable root must not
            // mask another root's observed replacement or invalid path.
            available &= usable && (!root.chatgpt || native_identity.is_some());
            if root.chatgpt {
                roots.push(CoreRootObservation {
                    alias: root.alias.clone(),
                    spelling: root.path.clone(),
                    path,
                    identity: native_identity,
                });
            }
        }
        check_root_overlaps(&canonical_roots)?;
        roots.sort_unstable_by(|left, right| left.alias.cmp(&right.alias));
        crate::validate_profile(profile).map_err(|_| SettingsError::Unsafe)?;
        if directory_identity(profile)? != identity {
            return Err(SettingsError::Unsafe);
        }
        Ok(CoreDiskScope {
            identity,
            present,
            roots,
            available,
            capabilities: settings.core_ceiling(),
            generation: settings.core_grant_generation,
        })
    }

    /// Old listeners cannot acquire new owner rights before restart. Bind the
    /// exact admitted settings to the persisted root/permission generation
    /// and physical profile/root identities. No polling or provider/GUI
    /// settings dependencies. All supported owner mutations serialize via the
    /// common mutation claim at actual write and command-start boundaries.
    pub(crate) fn live_core_authority(&self, profile: &Path) -> comgu_files::OwnerAuthority {
        use std::sync::atomic::{AtomicBool, Ordering};
        let profile = profile.to_owned();
        let initial = Self::core_disk_scope(&profile).ok().filter(|scope| {
            scope.available
                && scope.generation == self.core_grant_generation
                && (!scope.present
                    || (self.core_root_identities().ok() == scope.root_identities()
                        && self.core_ceiling() == scope.capabilities))
        });
        let seen_present = AtomicBool::new(initial.as_ref().is_some_and(|scope| scope.present));
        let invalidated = AtomicBool::new(false);
        std::sync::Arc::new(move || {
            let Some(initial) = &initial else {
                return false;
            };
            if invalidated.load(Ordering::Acquire) {
                return false;
            }
            let Ok(current) = Self::core_disk_scope(&profile) else {
                invalidated.store(true, Ordering::Release);
                return false;
            };
            if current.present {
                seen_present.store(true, Ordering::Release);
            }
            let same_grant = current.identity == initial.identity
                && current.generation == initial.generation
                && current.capabilities == initial.capabilities
                && (current.present || !seen_present.load(Ordering::Acquire))
                && current.matches_admitted_roots(initial);
            if !same_grant {
                invalidated.store(true, Ordering::Release);
                return false;
            }
            // A transient native observation failure denies the current call,
            // but is not an owner revocation. Never learn a new identity: the
            // next call must prove every original root and the same epoch.
            current.available && !invalidated.load(Ordering::Acquire)
        })
    }

    fn desktop_ceiling(&self) -> crate::EffectiveCapabilities {
        let caps = self.restrict(crate::desktop_capabilities());
        crate::EffectiveCapabilities {
            screen: caps.screen,
            control: caps.control,
            clipboard_read: caps.clipboard_read,
            clipboard_write: caps.clipboard_write,
            ..Default::default()
        }
    }

    /// Use the existing bounded, owner/private settings reader. Pin the
    /// profile directory's native identity across the read as well.
    fn desktop_disk_scope(profile: &Path) -> Result<DesktopDiskScope, SettingsError> {
        crate::validate_profile(profile).map_err(|_| SettingsError::Unsafe)?;
        let identity = directory_identity(profile)?;
        let settings = Self::load_present(profile)?;
        crate::validate_profile(profile).map_err(|_| SettingsError::Unsafe)?;
        if directory_identity(profile)? != identity {
            return Err(SettingsError::Unsafe);
        }
        let present = settings.is_some();
        let settings = settings.unwrap_or_default();
        Ok(DesktopDiskScope {
            identity,
            present,
            capabilities: settings.desktop_ceiling(),
            generation: settings.desktop_grant_generation,
        })
    }

    /// A Core instance can never inherit an enlarged Desktop grant after its
    /// admission. A real owner permission edit rotates the private epoch, even
    /// if an off/on cycle occurs before the old listener finishes draining.
    /// Unrelated settings changes do not rotate it. Read/check only at GUI
    /// request boundaries; there is no polling or extra external access.
    pub(crate) fn live_desktop_authority(
        &self,
        profile: &Path,
        host: crate::EffectiveCapabilities,
    ) -> comgu_mcp_server::DesktopOwnerAuthority {
        use std::sync::atomic::{AtomicBool, Ordering};
        let profile = profile.to_owned();
        let initial = Self::desktop_disk_scope(&profile)
            .ok()
            .filter(|scope| scope.generation == self.desktop_grant_generation);
        let startup = self.restrict(host);
        let allowed = initial
            .as_ref()
            .map_or(crate::EffectiveCapabilities::default(), |scope| {
                startup.intersection(scope.capabilities)
            });
        let seen_present = AtomicBool::new(initial.as_ref().is_some_and(|scope| scope.present));
        let invalidated = AtomicBool::new(false);
        std::sync::Arc::new(move || {
            let none = crate::EffectiveCapabilities::default();
            let Some(initial) = &initial else {
                return none;
            };
            if invalidated.load(Ordering::Acquire) {
                return none;
            }
            let valid = Self::desktop_disk_scope(&profile).is_ok_and(|current| {
                if current.present {
                    seen_present.store(true, Ordering::Release);
                }
                current.identity == initial.identity
                    && current.generation == initial.generation
                    && current.capabilities == initial.capabilities
                    && (current.present || !seen_present.load(Ordering::Acquire))
            });
            if !valid {
                invalidated.store(true, Ordering::Release);
            }
            if invalidated.load(Ordering::Acquire) {
                none
            } else {
                allowed
            }
        })
    }

    // Canonical path/mode ceilings, independent of ChatGPT-only settings and JSON order.
    fn gemini_grants(&self) -> Vec<(&str, &Path, &str)> {
        let mut grants: Vec<_> = self
            .approved_roots
            .iter()
            .filter(|r| r.gemini != "off")
            .map(|r| (r.alias.as_str(), r.path.as_path(), r.gemini.as_str()))
            .collect();
        grants.sort_unstable();
        grants
    }

    fn command_settings(&self) -> Vec<(&str, &Path, Option<&str>)> {
        let mut values: Vec<_> = self
            .approved_roots
            .iter()
            .filter(|root| root.gemini_command)
            .map(|root| {
                (
                    root.alias.as_str(),
                    root.path.as_path(),
                    root.gemini_command_identity.as_deref(),
                )
            })
            .collect();
        values.sort_unstable();
        values
    }

    fn same_configured_grant(&self, other: &Self) -> bool {
        if !self.same_gemini_desktop_ceiling(other) {
            return false;
        }
        let left = self.gemini_grants();
        let right = other.gemini_grants();
        let full = |settings: &Self| {
            let mut grants: Vec<_> = settings
                .approved_roots
                .iter()
                .filter_map(|root| {
                    root.gemini_full_grant
                        .as_ref()
                        .map(|grant| (root.alias.clone(), grant.clone()))
                })
                .collect();
            grants.sort_unstable_by(|left, right| left.0.cmp(&right.0));
            grants
        };
        if left != right
            || self.command_settings() != other.command_settings()
            || full(self) != full(other)
        {
            return false;
        }
        if left.is_empty() {
            return true;
        }
        // Settings mutations cannot see programmatic host restrictions,
        // so compare the settings ceiling with the maximum Gemini grants.
        let left = self.restrict(crate::core_capabilities());
        let right = other.restrict(crate::core_capabilities());
        (full(self).is_empty() || core_mask(left) == core_mask(right))
            && left.read == right.read
            && left.search == right.search
            && (self.command_settings().is_empty() || left.command == right.command)
            && (!self.approved_roots.iter().any(|root| root.gemini == "edit")
                || (left.read && left.edit) == (right.read && right.edit))
    }

    /// Only the digest is persisted alongside pairing state; no paths or
    /// platform file identifiers leave the Core. Include the actual capability
    /// ceiling even when supplied programmatically, not just UI settings.
    pub(crate) fn pairing_scope(
        &self,
        profile: &Path,
        caps: crate::EffectiveCapabilities,
        edit_roots: &[(String, Vec<u8>)],
        generic_edit_roots: &[(String, Vec<u8>)],
    ) -> Result<[u8; 32], SettingsError> {
        let mut roots = Vec::new();
        for (alias, path, mode) in self.gemini_grants() {
            roots.push((
                alias,
                path.to_str().ok_or(SettingsError::InvalidRoot)?,
                mode,
                directory_identity(path)?,
            ));
        }
        let profile =
            normalize_canonical(fs::canonicalize(profile).map_err(|_| SettingsError::Unsafe)?)?;
        let profile_identity = directory_identity(&profile)?;
        let profile_name = profile.to_str().ok_or(SettingsError::Unsafe)?;
        let reads = [
            !roots.is_empty() && caps.read,
            !roots.is_empty() && caps.search,
        ];
        // A full grant must retain the original physical root and exact
        // native ceiling on disk. Never rebind a replaced directory or
        // fall back to narrower implicit access after an invalid full receipt.
        let mut full = Vec::new();
        for (alias, _, mode, id) in &roots {
            if *mode == "full" {
                let full_caps = self
                    .gemini_full_capabilities(alias, caps)
                    .ok_or(SettingsError::Unsafe)?;
                let receipt = self
                    .approved_roots
                    .iter()
                    .find(|root| root.alias == *alias)
                    .and_then(|root| root.gemini_full_grant.as_ref())
                    .ok_or(SettingsError::Unsafe)?;
                if receipt.identity != comgu_gemini_gateway::crypto::hex(id) {
                    return Err(SettingsError::Unsafe);
                }
                full.push((*alias, receipt.ceiling, core_mask(full_caps)));
            }
        }
        let mut generic = generic_edit_roots.to_vec();
        generic.sort_unstable();
        if !generic.is_empty()
            && (generic.windows(2).any(|pair| pair[0].0 == pair[1].0)
                || generic.iter().any(|(alias, identity)| {
                    !roots.iter().any(|(name, _, mode, id)| {
                        *name == alias
                            && id == identity
                            && ((*mode == "edit" && caps.read && caps.edit)
                                || (*mode == "full"
                                    && self
                                        .gemini_full_capabilities(alias, caps)
                                        .is_some_and(changes_allowed)))
                    })
                }))
        {
            return Err(SettingsError::Unsafe);
        }

        let mut commands = self.gemini_command_roots(caps);
        commands.sort_unstable();
        // Do not bind a newer observation than the directory identity already
        // captured by this same immutable pairing material.
        if commands.iter().any(|(alias, id)| {
            !roots
                .iter()
                .any(|(name, _, _, identity)| *name == alias && identity == id)
        }) {
            return Err(SettingsError::Unsafe);
        }
        let material = if edit_roots.is_empty() {
            // Keep the original text-only file material as the base scope
            // when no held edit backend exists, including unsupported platforms.
            serde_json::to_vec(&(
                "comgu:gemini-workspace-grant:read-find:v2",
                profile_name,
                profile_identity,
                &self.gemini_grant_generation,
                reads,
                roots,
            ))
        } else {
            // Pair only the actual held editor roots, not advertised edit mode
            // alone. A directory replacement or unavailable native backend
            // cannot widen an existing bearer token on relaunch.
            if !caps.read || !caps.edit {
                return Err(SettingsError::Unsafe);
            }
            let mut edits = edit_roots.to_vec();
            edits.sort_unstable();
            if edits.windows(2).any(|pair| pair[0].0 == pair[1].0)
                || edits.iter().any(|(alias, identity)| {
                    !roots.iter().any(|(name, _, mode, id)| {
                        *name == alias
                            && id == identity
                            && (*mode == "edit"
                                || (*mode == "full"
                                    && self
                                        .gemini_full_capabilities(alias, caps)
                                        .is_some_and(|allowed| allowed.read && allowed.edit)))
                    })
                })
            {
                return Err(SettingsError::Unsafe);
            }
            serde_json::to_vec(&(
                "comgu:gemini-workspace-grant:read-find-edit:v3",
                profile_name,
                profile_identity,
                &self.gemini_grant_generation,
                [reads[0], reads[1], true],
                roots,
                edits,
            ))
        }
        .map_err(|_| SettingsError::InvalidValue)?;
        // An approved read now also permits the existing native image tool
        // in the same selected workspace. Retire old text-only OAuth and raw
        // credentials; the owner must pair again before the wider scope can
        // be used. A read-disabled or empty scope acquires no new authority.
        let text_scope = comgu_gemini_gateway::crypto::sha256(&material);
        let file_scope = if reads[0] {
            comgu_gemini_gateway::crypto::sha256(
                &serde_json::to_vec(&("comgu:gemini-workspace-grant:view-image:v5", text_scope))
                    .map_err(|_| SettingsError::InvalidValue)?,
            )
        } else {
            text_scope
        };
        // Existing-file V4A updates are a distinct actual backend scope, not
        // the strict files_patch_v1 receipt or an automatic read upgrade.
        let file_scope = if generic.is_empty() {
            file_scope
        } else {
            comgu_gemini_gateway::crypto::sha256(
                &serde_json::to_vec(&(
                    "comgu:gemini-workspace-grant:generic-v4a-update:v6",
                    file_scope,
                    generic,
                ))
                .map_err(|_| SettingsError::InvalidValue)?,
            )
        };
        let file_scope = if commands.is_empty() {
            file_scope
        } else {
            comgu_gemini_gateway::crypto::sha256(
                &serde_json::to_vec(&(
                    "comgu:gemini-workspace-grant:scoped-native-command:v7",
                    file_scope,
                    commands,
                ))
                .map_err(|_| SettingsError::InvalidValue)?,
            )
        };
        let file_scope = if full.is_empty() {
            file_scope
        } else {
            comgu_gemini_gateway::crypto::sha256(
                &serde_json::to_vec(&(
                    "comgu:gemini-workspace-grant:equivalent-core:v8",
                    file_scope,
                    full,
                ))
                .map_err(|_| SettingsError::InvalidValue)?,
            )
        };
        // Full Desktop still wraps the immutable file digest and its own
        // effective backend ceiling and Gemini-only owner epoch.
        if !self.gemini_desktop_enabled {
            return Ok(file_scope);
        }
        let generation = self
            .gemini_desktop_grant_generation
            .as_ref()
            .ok_or(SettingsError::Unsafe)?;
        let desktop = self.gemini_desktop_grant(caps);
        let material = serde_json::to_vec(&(
            "comgu:gemini-workspace-grant:full-desktop:v4",
            file_scope,
            generation,
            [
                desktop.screen,
                desktop.control,
                desktop.clipboard_read,
                desktop.clipboard_write,
            ],
        ))
        .map_err(|_| SettingsError::InvalidValue)?;
        Ok(comgu_gemini_gateway::crypto::sha256(&material))
    }

    /// Build the approved fingerprint and recheck it just before successful
    /// bearer use / token issuance. Desktop saves before draining an old Core;
    /// an edit must take effect even when that drain is delayed. A host may
    /// supply immutable settings in memory; pin their live directory IDs as
    /// well as the profile's actual persisted settings, never tunnel secrets.
    pub(crate) fn live_pairing_grant(
        &self,
        profile: &Path,
        host_ceiling: crate::EffectiveCapabilities,
        edit_roots: &[(String, Vec<u8>)],
    ) -> Result<comgu_gemini_gateway::PairingGrant, SettingsError> {
        self.live_pairing_grant_with_generic(profile, host_ceiling, edit_roots, &[])
    }

    pub(crate) fn live_pairing_grant_with_generic(
        &self,
        profile: &Path,
        host_ceiling: crate::EffectiveCapabilities,
        edit_roots: &[(String, Vec<u8>)],
        generic_edit_roots: &[(String, Vec<u8>)],
    ) -> Result<comgu_gemini_gateway::PairingGrant, SettingsError> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let profile = profile.to_owned();
        let expected = self.pairing_scope(
            &profile,
            self.restrict(host_ceiling),
            edit_roots,
            generic_edit_roots,
        )?;
        let edits = edit_roots.to_owned();
        let disk_edits = edits.clone();
        let generic = generic_edit_roots.to_owned();
        let disk_generic = generic.clone();
        let disk_scope = move |profile: &Path| -> Result<[u8; 32], SettingsError> {
            let disk = Self::load(profile)?;
            disk.pairing_scope(
                profile,
                disk.restrict(host_ceiling),
                &disk_edits,
                &disk_generic,
            )
        };
        let original_disk = disk_scope(&profile)?;
        // Stored edit and Full Desktop rights must match the actual caller's
        // configured profile. A programmatic in-memory override must never
        // introduce write or broader GUI authority.
        if (!edits.is_empty()
            || !generic.is_empty()
            || self.gemini_desktop_enabled
            || !self.gemini_command_roots(host_ceiling).is_empty()
            || self.approved_roots.iter().any(|root| root.gemini == "full"))
            && expected != original_disk
        {
            return Err(SettingsError::Unsafe);
        }
        // Also bind any explicitly supplied host override to its originating
        // disk grant. A fresh process cannot re-adopt a stale in-memory
        // grant after the persisted ceiling changed.
        let binding = if expected == original_disk {
            expected
        } else {
            comgu_gemini_gateway::crypto::sha256(&[expected, original_disk].concat())
        };
        let programmatic = (expected != original_disk).then(|| Self {
            approved_roots: self.approved_roots.clone(),
            disabled_permissions: self.disabled_permissions.clone(),
            gemini_grant_generation: self.gemini_grant_generation.clone(),
            gemini_desktop_enabled: self.gemini_desktop_enabled,
            gemini_desktop_grant_generation: self.gemini_desktop_grant_generation.clone(),
            read_only: self.read_only,
            ..Self::default()
        });
        let invalidated = AtomicBool::new(false);
        Ok(comgu_gemini_gateway::PairingGrant::new(
            binding,
            move || {
                if invalidated.load(Ordering::Acquire) {
                    return false;
                }
                let valid = disk_scope(&profile) == Ok(original_disk)
                    && programmatic.as_ref().is_none_or(|host| {
                        host.pairing_scope(&profile, host.restrict(host_ceiling), &edits, &generic)
                            == Ok(expected)
                    });
                if !valid {
                    invalidated.store(true, Ordering::Release);
                }
                valid && !invalidated.load(Ordering::Acquire)
            },
        ))
    }

    /// Call only while holding the admitted profile's exclusive owner lease.
    /// Preserve the original JSON channel objects and reject concurrent changes.
    pub fn edit(profile: &Path, edit: SettingsEdit) -> Result<(), SettingsError> {
        use serde_json::json;
        let _mutation = comgu_files::claim_mutation().ok_or(SettingsError::Unavailable)?;
        crate::validate_profile(profile).map_err(|_| SettingsError::Unsafe)?;
        let path = profile.join(SETTINGS_FILE);
        let original = read_bounded(&path)?;
        let (before, mut doc) = if let Some(file) = &original {
            let before = Self::parse(&file.bytes)?;
            #[cfg(unix)]
            if before.contains_channel_config() && file.mode & 0o077 != 0 {
                return Err(SettingsError::InsecurePermissions);
            }
            (
                before,
                strict_json::parse(&file.bytes).map_err(|_| SettingsError::Malformed)?,
            )
        } else {
            (
                Self::default(),
                json!({"version":1,"approved_roots":[],"connections":{"gemini_gateway":false,
                "tailscale":false,"zrok2":false,"openai_tunnel":false},"read_only":false}),
            )
        };
        // Newly entered secrets, even when byte-identical to a previous
        // value, must be sealed before they become durable. Enabling a
        // legacy provider also requires that provider's own migration.
        // Other edits must not acquire a vault dependency: disabling,
        // permission revocation, read-only and root removal cannot fail
        // merely because an old provider credential still needs recovery.
        let required_vault = match &edit {
            SettingsEdit::ConfigureOpenAiCore { .. }
            | SettingsEdit::ConfigureAndEnableOpenAiCore { .. } => Some(ProviderSecret::OpenAi),
            SettingsEdit::ProviderEnabled {
                name,
                enabled: true,
            } => match name.as_str() {
                "openai_tunnel" => Some(ProviderSecret::OpenAi),
                "zrok2" => Some(ProviderSecret::Zrok),
                _ => None,
            },
            _ => None,
        };
        let roots = doc["approved_roots"]
            .as_array_mut()
            .ok_or(SettingsError::InvalidRoot)?;
        let explicit_gemini_desktop = matches!(
            &edit,
            SettingsEdit::GeminiDesktopEnabled(_)
                | SettingsEdit::GeminiShared { desktop: true, .. }
        );
        let explicit_command_enable = matches!(
            &edit,
            SettingsEdit::GeminiCommand { enabled: true, .. } | SettingsEdit::GeminiShared { .. }
        );
        let connect_openai = matches!(&edit, SettingsEdit::ConfigureAndEnableOpenAiCore { .. });
        let gemini_only = matches!(&edit, SettingsEdit::AddGeminiReadOnly(_));
        match edit {
            SettingsEdit::ReadOnly(on) => doc["read_only"] = json!(on),
            SettingsEdit::GeminiDesktopEnabled(on) => doc["gemini_desktop_enabled"] = json!(on),
            SettingsEdit::GeminiCommand {
                alias,
                enabled,
                host_ceiling,
                selection,
            } => {
                let root = roots
                    .iter_mut()
                    .find(|r| r["alias"] == alias)
                    .ok_or(SettingsError::InvalidRoot)?;
                if enabled {
                    if root["gemini"] == "full" {
                        return Err(SettingsError::GeminiEquivalentUnavailable);
                    }
                    let selected = selection
                        .filter(|selected| {
                            before
                                .gemini_command_selection(&alias, host_ceiling)
                                .as_ref()
                                == Some(selected)
                        })
                        .ok_or(SettingsError::GeminiCommandUnavailable)?;
                    root["gemini_command"] = json!(true);
                    root["gemini_command_identity"] =
                        json!(comgu_gemini_gateway::crypto::hex(&selected.identity));
                } else {
                    clear_gemini_command(root);
                    if let Some(ceiling) = root
                        .get("gemini_full_grant")
                        .and_then(|grant| grant["ceiling"].as_u64())
                    {
                        let remaining = ceiling & !256;
                        if remaining == 0 {
                            root["gemini"] = json!("off");
                            root.as_object_mut().unwrap().remove("gemini_full_grant");
                        } else {
                            root["gemini_full_grant"]["ceiling"] = json!(remaining);
                        }
                    }
                }
            }
            SettingsEdit::GeminiShared {
                alias,
                chatgpt,
                host_ceiling,
                selection,
                desktop,
            } => {
                if before
                    .gemini_shared_selection(&alias, host_ceiling)
                    .as_ref()
                    != Some(&selection)
                {
                    return Err(SettingsError::GeminiEquivalentUnavailable);
                }
                let caps = selection.capabilities;
                if desktop
                    && !(caps.screen || caps.control || caps.clipboard_read || caps.clipboard_write)
                {
                    return Err(SettingsError::GeminiEquivalentUnavailable);
                }
                let root = roots
                    .iter_mut()
                    .find(|root| root["alias"] == alias)
                    .ok_or(SettingsError::InvalidRoot)?;
                let identity = comgu_gemini_gateway::crypto::hex(&selection.identity);
                root["chatgpt"] = json!(chatgpt);
                root["gemini"] = json!("full");
                root["gemini_full_grant"] =
                    json!({"identity": identity, "ceiling": core_mask(caps)});
                if caps.command {
                    root["gemini_command"] = json!(true);
                    root["gemini_command_identity"] = json!(identity);
                } else {
                    clear_gemini_command(root);
                }
                if desktop {
                    doc["gemini_desktop_enabled"] = json!(true);
                }
            }
            SettingsEdit::ManualOrigin(port) => {
                if !before.manual_origin_setup_available(profile) {
                    return Err(SettingsError::ProviderSetupUnavailable);
                }
                doc["connections"]["manual_origin"] = match port {
                    None => json!(false),
                    Some(port) if port >= 1024 => {
                        let mut generation = [0u8; 16];
                        getrandom::fill(&mut generation).map_err(|_| SettingsError::Unavailable)?;
                        json!({"enabled":true, "local_port":port,
                          "generation":comgu_gemini_gateway::crypto::hex(&generation)})
                    }
                    _ => return Err(SettingsError::InvalidValue),
                };
            }
            SettingsEdit::ConfigureCloudflared { port, binary } => {
                if !before.cloudflared_setup_available(profile) || port < 1024 {
                    return Err(SettingsError::ProviderSetupUnavailable);
                }
                let binary = before.validate_cloudflared_binary(profile, &binary)?;
                let binary = binary
                    .to_str()
                    .ok_or(SettingsError::ProviderConfigurationUnavailable)?;
                let mut generation = [0u8; 16];
                getrandom::fill(&mut generation).map_err(|_| SettingsError::Unavailable)?;
                doc["connections"]["manual_origin"] = json!({
                    "enabled": true, "local_port": port,
                    "generation": comgu_gemini_gateway::crypto::hex(&generation),
                    "cloudflared_binary": binary
                });
            }
            SettingsEdit::ConfigureOpenAiCore {
                tunnel_id,
                desktop_tunnel_id,
                api_key,
                binary,
            }
            | SettingsEdit::ConfigureAndEnableOpenAiCore {
                tunnel_id,
                desktop_tunnel_id,
                api_key,
                binary,
            } => {
                if before.connections.openai_tunnel
                    || (connect_openai && before.cloudflared_configured())
                {
                    return Err(SettingsError::DisableProviderFirst);
                }
                if !before.openai_setup_available(profile) {
                    return Err(SettingsError::ProviderSetupUnavailable);
                }
                Self::validate_openai_credentials(&tunnel_id, &api_key)?;
                Self::validate_openai_desktop_id(&tunnel_id, desktop_tunnel_id.as_deref())?;
                let binary = normalize_canonical(
                    fs::canonicalize(&binary)
                        .map_err(|_| SettingsError::ProviderConfigurationUnavailable)?,
                )
                .map_err(|_| SettingsError::ProviderConfigurationUnavailable)?;
                // Never authorize a secret-receiving executable in a currently
                // shared workspace. The native picker establishes the choice,
                // not trust in model-editable code.
                if !crate::provider_bundle::scope_admits(&before, &binary) {
                    return Err(SettingsError::ProviderConfigurationUnavailable);
                }
                let binary = binary
                    .to_str()
                    .ok_or(SettingsError::ProviderConfigurationUnavailable)?;
                let mut provider = json!({
                    "enabled":connect_openai, "tunnel_id":tunnel_id, "api_key":api_key,
                    "binary_path":binary, "surface":"core"
                });
                if let Some(id) = desktop_tunnel_id {
                    provider["desktop_tunnel_id"] = json!(id);
                }
                // Validate the actual provider configuration without launching
                // a process or contacting a service.
                let (_, saved) = parse_openai(&provider)?;
                let local = ConnectionSettings {
                    openai_tunnel: saved,
                    ..ConnectionSettings::default()
                };
                if !crate::connections::saved_provider_ready(&local, "openai_tunnel") {
                    return Err(SettingsError::ProviderConfigurationUnavailable);
                }
                doc["connections"]["openai_tunnel"] = provider;
            }
            SettingsEdit::ForgetOpenAiCredential => {
                if before.connections.openai_tunnel {
                    return Err(SettingsError::DisableProviderFirst);
                }
                if !before.openai_setup_available(profile) {
                    return Err(SettingsError::ProviderSetupUnavailable);
                }
                if let Some(provider) = doc["connections"]["openai_tunnel"].as_object_mut() {
                    provider.remove("api_key");
                }
            }
            SettingsEdit::ConfigureTailscaleObserver {
                issuer,
                selected_root,
                local_port,
            } => {
                if before.connections.tailscale {
                    return Err(SettingsError::DisableProviderFirst);
                }
                if !before.tailscale_setup_available(profile) {
                    return Err(SettingsError::ProviderSetupUnavailable);
                }
                // The guided owner flow uses the existing shared HTTPS /comgu
                // mapping. Legacy dedicated ports remain parser-compatible,
                // but this form cannot introduce them or a custom LocalAPI.
                if !matches!(
                    comgu_tunnel::classify_issuer(&issuer),
                    Some(route) if route.kind() == comgu_tunnel::IssuerKind::TailscaleShared443
                ) || !before
                    .approved_roots
                    .iter()
                    .any(|root| root.alias == selected_root)
                {
                    return Err(SettingsError::ProviderConfigurationUnavailable);
                }
                let provider = json!({
                    "enabled": false, "issuer": issuer,
                    "selected_root": selected_root, "local_port": local_port
                });
                let (_, saved) = parse_tailscale(&provider)?;
                let local = ConnectionSettings {
                    tailscale: saved,
                    ..ConnectionSettings::default()
                };
                // This performs only shape/endpoint validation. The observer
                // must not poll a daemon until explicitly enabled by its owner.
                if !crate::connections::saved_provider_ready(&local, "tailscale") {
                    return Err(SettingsError::ProviderConfigurationUnavailable);
                }
                doc["connections"]["tailscale"] = provider;
            }
            SettingsEdit::ProviderEnabled { name, enabled } => {
                // Never accept an arbitrary JSON key or permit raw Gemini
                // exposure. The saved provider's configuration is read
                // locally and stays entirely outside renderer/IPC messages.
                if !matches!(name.as_str(), "openai_tunnel" | "tailscale" | "zrok2") {
                    return Err(SettingsError::InvalidValue);
                }
                // openai_tunnel is the Core channel switch. Its optional
                // Desktop lane has separate checked readiness and is refused
                // independently; an invalid second ID must not disable Core.
                if enabled
                    && matches!(name.as_str(), "openai_tunnel" | "zrok2")
                    && before.cloudflared_configured()
                {
                    return Err(SettingsError::DisableProviderFirst);
                }
                if enabled && !before.saved_provider_ready(&name) {
                    return Err(SettingsError::ProviderConfigurationUnavailable);
                }
                let channel = &mut doc["connections"][&name];
                if channel.is_object() {
                    channel["enabled"] = json!(enabled);
                } else {
                    *channel = json!(enabled);
                }
            }
            SettingsEdit::Permission { name, enabled } => {
                let single = [name.as_str()];
                let group: &[&str] = match name.as_str() {
                    "look" => &PERMISSIONS[..4],
                    "change" => &PERMISSIONS[4..8],
                    "programs" => &PERMISSIONS[8..9],
                    "desktop" => &PERMISSIONS[9..],
                    key if PERMISSIONS.contains(&key) => &single,
                    _ => return Err(SettingsError::InvalidValue),
                };
                let mut disabled = permission_names(doc.get("disabled_permissions"))?;
                if before.read_only
                    && enabled
                    && disabled.iter().any(|name| group.contains(&name.as_str()))
                {
                    // Revocation remains possible under read-only. An actual
                    // permission increase (including a group) requires a
                    // distinct local owner unlock, never a stale UI toggle.
                    return Err(SettingsError::ReadOnlyPermissionEnable);
                }
                disabled.retain(|n| !group.contains(&n.as_str()));
                if !enabled {
                    disabled.extend(group.iter().map(|s| s.to_string()));
                }
                doc["disabled_permissions"] = json!(disabled);
            }
            SettingsEdit::Add(folder) | SettingsEdit::AddGeminiReadOnly(folder) => {
                let aliases: Vec<_> = roots
                    .iter()
                    .filter_map(|r| r["alias"].as_str().map(String::from))
                    .collect();
                let alias = comgu_files::unique_root_name(&folder, &aliases)
                    .map_err(|_| SettingsError::InvalidRoot)?;
                let root =
                    validate_root(&alias, folder.to_str().ok_or(SettingsError::InvalidRoot)?)?;
                // The profile argument may use a short or differently-cased
                // Windows spelling; compare canonical paths component-wise.
                let profile = normalize_canonical(
                    fs::canonicalize(profile).map_err(|_| SettingsError::Unsafe)?,
                )?;
                if is_contained(&profile, &root.path) || is_contained(&root.path, &profile) {
                    return Err(SettingsError::InvalidRoot);
                }
                roots.push(
                    json!({"alias":alias,"path":root.path,"chatgpt":!gemini_only,
                    "gemini":if gemini_only {"read"} else {"off"}}),
                );
            }
            SettingsEdit::Remove(alias) => {
                let index = roots
                    .iter()
                    .position(|r| r["alias"] == alias)
                    .ok_or(SettingsError::InvalidRoot)?;
                roots.remove(index);
            }
            SettingsEdit::Rename { alias, replacement } => {
                let root = roots
                    .iter_mut()
                    .find(|r| r["alias"] == alias)
                    .ok_or(SettingsError::InvalidRoot)?;
                if alias != replacement {
                    clear_gemini_command(root);
                    if root["gemini"] == "full" {
                        root["gemini"] = json!("off");
                        root.as_object_mut().unwrap().remove("gemini_full_grant");
                    }
                }
                root["alias"] = json!(replacement);
            }
            SettingsEdit::Share {
                alias,
                chatgpt,
                gemini,
            } => set_root_share(&before, roots, &alias, chatgpt, &gemini, None)?,
            SettingsEdit::ShareQualified {
                alias,
                chatgpt,
                gemini,
                host_ceiling,
            } => set_root_share(&before, roots, &alias, chatgpt, &gemini, Some(host_ceiling))?,
        }
        let bytes = serde_json::to_vec(&doc).map_err(|_| SettingsError::Malformed)?;
        let after = Self::parse(&bytes)?;
        let bytes = if !before.same_core_grant(&after) {
            let mut generation = [0u8; 16];
            getrandom::fill(&mut generation).map_err(|_| SettingsError::Unavailable)?;
            doc["core_grant_generation"] = json!(comgu_gemini_gateway::crypto::hex(&generation));
            let bytes = serde_json::to_vec(&doc).map_err(|_| SettingsError::Malformed)?;
            if bytes.len() > MAX_SETTINGS_BYTES {
                return Err(SettingsError::TooLarge);
            }
            bytes
        } else {
            bytes
        };
        // An explicit opt-in with no persisted epoch cannot authorize GUI.
        // The owner mutation repairs that incomplete state by issuing a fresh
        // epoch; ordinary unrelated saves may not confer GUI authority.
        let desktop_changed = !before.same_gemini_desktop_ceiling(&after)
            || (explicit_gemini_desktop
                && after.gemini_desktop_enabled
                && before.gemini_desktop_grant_generation.is_none());
        let repair_command_epoch =
            explicit_command_enable && before.gemini_grant_generation.is_none();
        let bytes =
            if before.same_configured_grant(&after) && !desktop_changed && !repair_command_epoch {
                bytes
            } else {
                // Rotate atomically with the private settings edit. An off/on or
                // remove/re-add sequence cannot revive an old refresh token even
                // if Core did not run between those edits.
                let mut generation = [0u8; 16];
                getrandom::fill(&mut generation).map_err(|_| SettingsError::Unavailable)?;
                doc["gemini_grant_generation"] =
                    json!(comgu_gemini_gateway::crypto::hex(&generation));
                let bytes = serde_json::to_vec(&doc).map_err(|_| SettingsError::Malformed)?;
                if bytes.len() > MAX_SETTINGS_BYTES {
                    return Err(SettingsError::TooLarge);
                }
                bytes
            };
        // Do not turn a manually malformed opt-in (missing its owner epoch)
        // into permission merely because some unrelated Desktop bit changed.
        let bytes = if desktop_changed
            && (explicit_gemini_desktop || before.gemini_desktop_grant_generation.is_some())
        {
            let mut generation = [0u8; 16];
            getrandom::fill(&mut generation).map_err(|_| SettingsError::Unavailable)?;
            doc["gemini_desktop_grant_generation"] =
                json!(comgu_gemini_gateway::crypto::hex(&generation));
            let bytes = serde_json::to_vec(&doc).map_err(|_| SettingsError::Malformed)?;
            if bytes.len() > MAX_SETTINGS_BYTES {
                return Err(SettingsError::TooLarge);
            }
            bytes
        } else {
            bytes
        };
        let bytes = if before.desktop_ceiling() != after.desktop_ceiling() {
            // Persist the epoch with the owner permission edit. A transient
            // disable/re-enable cannot restore an old runtime or queued input.
            let mut generation = [0u8; 16];
            getrandom::fill(&mut generation).map_err(|_| SettingsError::Unavailable)?;
            doc["desktop_grant_generation"] = json!(comgu_gemini_gateway::crypto::hex(&generation));
            let bytes = serde_json::to_vec(&doc).map_err(|_| SettingsError::Malformed)?;
            if bytes.len() > MAX_SETTINGS_BYTES {
                return Err(SettingsError::TooLarge);
            }
            bytes
        } else {
            bytes
        };
        // Compare the actual before/after fields too, so a future owner
        // edit introducing a secret or changing its recipient cannot skip
        // the protection boundary by forgetting to mark an edit variant.
        let prior = &before.connection_settings;
        let next = &after.connection_settings;
        let changed_openai = prior.openai_tunnel.api_key != next.openai_tunnel.api_key
            || prior.openai_tunnel.binary_path != next.openai_tunnel.binary_path;
        let changed_zrok = prior.zrok2.account_token != next.zrok2.account_token
            || prior.zrok2.api_base_url != next.zrok2.api_base_url;
        let mut protected = false;
        for (channel, changed) in [
            (ProviderSecret::OpenAi, changed_openai),
            (ProviderSecret::Zrok, changed_zrok),
        ] {
            if required_vault == Some(channel) || changed {
                protected |= protect_provider_credential(profile, &mut doc, channel)?;
            }
        }
        let bytes = if protected {
            let protected = serde_json::to_vec(&doc).map_err(|_| SettingsError::Malformed)?;
            if protected.len() > MAX_SETTINGS_BYTES {
                return Err(SettingsError::TooLarge);
            }
            Self::parse(&protected)?;
            protected
        } else {
            bytes
        };
        atomic_save(&path, original.as_ref(), &bytes)
    }
}

#[derive(Clone, Copy)]
enum RootPaths {
    Canonical,
    // Only the private live Core observation parser uses raw saved path
    // spellings. They are compared to the startup snapshot, never admitted.
    SpellingOnly,
}

type CoreRootIdentity = (String, PathBuf, Vec<u8>);

struct CoreRootObservation {
    alias: String,
    spelling: PathBuf,
    path: Option<PathBuf>,
    identity: Option<Vec<u8>>,
}

struct CoreDiskScope {
    identity: Vec<u8>,
    present: bool,
    roots: Vec<CoreRootObservation>,
    available: bool,
    capabilities: crate::EffectiveCapabilities,
    generation: Option<String>,
}

impl CoreDiskScope {
    fn root_identities(&self) -> Option<Vec<CoreRootIdentity>> {
        self.roots
            .iter()
            .map(|root| {
                Some((
                    root.alias.clone(),
                    root.path.clone()?,
                    root.identity.clone()?,
                ))
            })
            .collect()
    }

    fn matches_admitted_roots(&self, initial: &Self) -> bool {
        self.roots.len() == initial.roots.len()
            && self
                .roots
                .iter()
                .zip(&initial.roots)
                .all(|(root, original)| {
                    root.alias == original.alias
                        && root.spelling.as_os_str() == original.spelling.as_os_str()
                        && root
                            .path
                            .as_ref()
                            .is_none_or(|path| original.path.as_ref() == Some(path))
                        && root
                            .identity
                            .as_ref()
                            .is_none_or(|identity| original.identity.as_ref() == Some(identity))
                })
    }
}

struct DesktopDiskScope {
    identity: Vec<u8>,
    present: bool,
    capabilities: crate::EffectiveCapabilities,
    generation: Option<String>,
}

fn set_root_share(
    before: &Settings,
    roots: &mut [Value],
    alias: &str,
    chatgpt: bool,
    gemini: &str,
    host_ceiling: Option<crate::EffectiveCapabilities>,
) -> Result<(), SettingsError> {
    // All persisted share entry points use the same transaction-held current
    // root, not a stale renderer lookup. Absent host authority never promotes
    // a new edit. Retaining an existing preference grants no new capability:
    // the runtime still requires live, held native root and pairing admission.
    let previous = before
        .approved_roots
        .iter()
        .find(|root| root.alias == alias)
        .ok_or(SettingsError::InvalidRoot)?;
    if gemini == "full" && previous.gemini != "full" {
        return Err(SettingsError::GeminiEquivalentUnavailable);
    }
    // A downgrade may not silently expand a previously limited full grant
    // or adopt a replaced root. Off remains available even for stale scope.
    if previous.gemini == "full" && matches!(gemini, "read" | "edit") {
        let full = before
            .gemini_full_capabilities(alias, crate::core_capabilities())
            .ok_or(SettingsError::GeminiEquivalentUnavailable)?;
        // Legacy Read/Edit always retains Search as a potential operation
        // when the global Search permission is enabled. Require it in the
        // original full consent even if currently disabled, so a later
        // global toggle cannot turn this downgrade into a wider grant.
        let saved_search = previous
            .gemini_full_grant
            .as_ref()
            .is_some_and(|grant| core_from_mask(grant.ceiling).search);
        if !full.read || !saved_search || (gemini == "edit" && !full.edit) {
            return Err(SettingsError::GeminiEquivalentUnavailable);
        }
    }
    if gemini == "edit"
        && previous.gemini != "edit"
        && !host_ceiling.is_some_and(|host| before.gemini_edit_available(alias, host))
    {
        return Err(SettingsError::GeminiEditUnavailable);
    }
    let root = roots
        .iter_mut()
        .find(|root| root["alias"] == alias)
        .ok_or(SettingsError::InvalidRoot)?;
    root["chatgpt"] = serde_json::json!(chatgpt);
    root["gemini"] = serde_json::json!(gemini);
    if gemini == "off" || (previous.gemini == "full" && gemini != "full") {
        clear_gemini_command(root);
        root.as_object_mut().unwrap().remove("gemini_full_grant");
    }
    Ok(())
}

fn clear_gemini_command(root: &mut Value) {
    if let Some(object) = root.as_object_mut() {
        object.remove("gemini_command");
        object.remove("gemini_command_identity");
    }
}

// A canonical pathname alone is not a directory identity after replacement.
// Only Core's observation step distinguishes unavailable from unsafe. All
// other settings/profile/pairing consumers still require a positive identity.
fn directory_identity(path: &Path) -> Result<Vec<u8>, SettingsError> {
    observe_directory_identity(path)?.ok_or(SettingsError::InvalidRoot)
}

#[cfg(unix)]
fn observe_directory_identity(path: &Path) -> Result<Option<Vec<u8>>, SettingsError> {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(None);
    };
    if !meta.is_dir() || meta.ino() == 0 {
        return Err(SettingsError::InvalidRoot);
    }
    Ok(Some(
        [meta.dev().to_be_bytes(), meta.ino().to_be_bytes()].concat(),
    ))
}

#[cfg(windows)]
fn observe_directory_identity(path: &Path) -> Result<Option<Vec<u8>>, SettingsError> {
    match comgu_profile::workspace_directory_identity(path) {
        Ok(identity) => Ok(Some(identity)),
        Err(comgu_profile::FirstRunRefusal::Unavailable) => Ok(None),
        Err(_) => Err(SettingsError::InvalidRoot),
    }
}

#[cfg(not(any(windows, unix)))]
fn observe_directory_identity(_: &Path) -> Result<Option<Vec<u8>>, SettingsError> {
    Err(SettingsError::InvalidRoot)
}

// Linux mirrors the already-qualified native pairing writer: all staging,
// compare-and-replace, cleanup and post-commit checks use one held private
// directory. Flush the directory as well as the file, so power loss cannot
// silently restore a retired plaintext settings generation after success.
#[cfg(target_os = "linux")]
fn atomic_save(
    path: &Path,
    original: Option<&SettingsFile>,
    bytes: &[u8],
) -> Result<(), SettingsError> {
    use rustix::fs::{
        AtFlags, FileType, Mode, OFlags, RenameFlags, fstat, open, openat, renameat, renameat_with,
        statat, unlinkat,
    };
    use rustix::io::Errno;
    use std::io::Write;
    let profile = path.parent().ok_or(SettingsError::Unsafe)?;
    if path.file_name().and_then(|n| n.to_str()) != Some(SETTINGS_FILE) {
        return Err(SettingsError::Unsafe);
    }
    let dir = fs::File::from(
        open(
            profile,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| SettingsError::Unsafe)?,
    );
    let dir_stat = fstat(&dir).map_err(|_| SettingsError::Unavailable)?;
    let owner = rustix::process::geteuid().as_raw();
    if dir_stat.st_uid != owner || dir_stat.st_nlink == 0 || dir_stat.st_mode & 0o077 != 0 {
        return Err(SettingsError::InsecurePermissions);
    }
    let original_path_identity =
        [dir_stat.st_dev.to_be_bytes(), dir_stat.st_ino.to_be_bytes()].concat();
    let directory_matches =
        || directory_identity(profile).is_ok_and(|actual| actual == original_path_identity);
    let read_named = |name: &str| match openat(
        &dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => read_owned_settings(fd),
        Err(Errno::NOENT) => Ok(None),
        Err(Errno::LOOP) => Err(SettingsError::Unsafe),
        Err(_) => Err(SettingsError::Unavailable),
    };
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|_| SettingsError::Unavailable)?;
    let stage = format!(".settings-{:032x}.tmp", u128::from_le_bytes(nonce));
    let mut file = fs::File::from(
        openat(
            &dir,
            stage.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|_| SettingsError::Unavailable)?,
    );
    let staged = fstat(&file).map_err(|_| SettingsError::Unavailable)?;
    let same_stage = |name: &str| {
        statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|s| {
            FileType::from_raw_mode(s.st_mode) == FileType::RegularFile
                && s.st_uid == owner
                && s.st_dev == staged.st_dev
                && s.st_ino == staged.st_ino
                && s.st_nlink == 1
                && s.st_mode & 0o7777 == 0o600
        })
    };
    let result = (|| {
        if !same_stage(&stage) || staged.st_size != 0 || !directory_matches() {
            return Err(SettingsError::Unsafe);
        }
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| SettingsError::Unavailable)?;
        let current = read_named(SETTINGS_FILE)?;
        if current.as_ref().map(|f| (&f.bytes, f.mode)) != original.map(|f| (&f.bytes, f.mode))
            || !same_stage(&stage)
            || !directory_matches()
        {
            return Err(SettingsError::Unavailable);
        }
        if original.is_none() {
            renameat_with(
                &dir,
                stage.as_str(),
                &dir,
                SETTINGS_FILE,
                RenameFlags::NOREPLACE,
            )
        } else {
            renameat(&dir, stage.as_str(), &dir, SETTINGS_FILE)
        }
        .map_err(|_| SettingsError::Unavailable)?;
        dir.sync_all().map_err(|_| SettingsError::Unavailable)?;
        let committed = read_named(SETTINGS_FILE)?.ok_or(SettingsError::Unavailable)?;
        if !directory_matches() || !same_stage(SETTINGS_FILE) || committed.bytes.as_slice() != bytes
        {
            return Err(SettingsError::Unavailable);
        }
        Ok(())
    })();
    if result.is_err() && same_stage(&stage) {
        let _ = unlinkat(&dir, stage.as_str(), AtFlags::empty());
    }
    result
}

#[cfg(not(target_os = "linux"))]
fn atomic_save(
    path: &Path,
    original: Option<&SettingsFile>,
    bytes: &[u8],
) -> Result<(), SettingsError> {
    #[cfg(windows)]
    {
        let profile = path.parent().ok_or(SettingsError::Unsafe)?;
        if comgu_profile::private_settings_profile_is_installed(profile)
            .map_err(private_settings_error)?
        {
            // Production fixed-profile settings always go through the
            // private handle-relative writer; any refusal remains terminal.
            return comgu_profile::write_private_settings(
                profile,
                original.map(|file| file.bytes.as_slice()),
                bytes,
            )
            .map_err(private_settings_error);
        }
        if installed_settings_name(profile) {
            return Err(SettingsError::Unsafe);
        }
    }
    use std::io::Write;
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|_| SettingsError::Unavailable)?;
    let temp = path.with_file_name(format!(".settings-{:032x}.tmp", u128::from_le_bytes(nonce)));
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temp)
        .map_err(|_| SettingsError::Unavailable)?;
    let result = (|| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let metadata = file.metadata().map_err(|_| SettingsError::Unavailable)?;
            if metadata.uid() != rustix::process::geteuid().as_raw()
                || metadata.mode() & 0o777 != 0o600
            {
                return Err(SettingsError::InsecurePermissions);
            }
        }
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| SettingsError::Unavailable)?;
        drop(file);
        let current = read_bounded(path)?;
        if current.as_ref().map(|f| &f.bytes) != original.map(|f| &f.bytes) {
            return Err(SettingsError::Unavailable);
        }
        fs::rename(&temp, path).map_err(|_| SettingsError::Unavailable)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

type ChannelFields<'a> = Option<&'a Map<String, Value>>;

/// A channel entry is either a bare enablement boolean or an object with an
/// explicit `enabled` flag plus channel-specific fields.
fn channel_object<'a>(
    value: &'a Value,
    fields: &[&str],
) -> Result<(bool, ChannelFields<'a>), SettingsError> {
    match value {
        Value::Bool(enabled) => Ok((*enabled, None)),
        Value::Object(object) => {
            if object
                .keys()
                .any(|key| key != "enabled" && !fields.contains(&key.as_str()))
            {
                return Err(SettingsError::UnknownField);
            }
            let enabled = object
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or(SettingsError::InvalidValue)?;
            Ok((enabled, Some(object)))
        }
        _ => Err(SettingsError::InvalidValue),
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct VaultRecord {
    record: String,
    scope: Option<[u8; 32]>,
}
impl VaultRecord {
    pub(crate) fn open(&self) -> Result<String, &'static str> {
        let scope = self
            .scope
            .as_ref()
            .ok_or("secure provider credential scope unavailable")?;
        provider_vault::open(scope,&self.record).map_err(|_|"secure credential store unavailable; unlock the desktop keyring or use the original Windows account")
    }
    /// A redaction matcher may read an already unlocked owner credential
    /// without starting a provider, requesting keyring unlock or saving state.
    pub(crate) fn open_without_prompt(&self) -> Result<String, &'static str> {
        let scope = self
            .scope
            .as_ref()
            .ok_or("secure provider credential scope unavailable")?;
        provider_vault::open_without_prompt(scope,&self.record)
            .map_err(|_| "secure credential store unavailable; unlock the desktop keyring or use the original Windows account")
    }
}

fn parse_provider_secret(
    object: ChannelFields<'_>,
    key: &str,
) -> Result<(Option<String>, Option<VaultRecord>), SettingsError> {
    if let Some(Value::Object(envelope)) = object.and_then(|obj| obj.get(key)) {
        if envelope.len() != 1 {
            return Err(SettingsError::InvalidValue);
        }
        let value = envelope
            .get("os_vault_v1")
            .and_then(Value::as_str)
            .ok_or(SettingsError::InvalidValue)?;
        if value.len() > 16_384 || value.is_empty() || !value.is_ascii() {
            return Err(SettingsError::InvalidValue);
        }
        Ok((
            None,
            Some(VaultRecord {
                record: value.into(),
                scope: None,
            }),
        ))
    } else {
        Ok((optional_string(object, key)?, None))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProviderSecret {
    OpenAi,
    Zrok,
}

fn protect_provider_credential(
    profile: &Path,
    doc: &mut Value,
    provider_secret: ProviderSecret,
) -> Result<bool, SettingsError> {
    let (channel, field, target) = match provider_secret {
        ProviderSecret::OpenAi => ("openai_tunnel", "api_key", "binary_path"),
        ProviderSecret::Zrok => ("zrok2", "account_token", "api_base_url"),
    };
    let Some(provider) = doc
        .get_mut("connections")
        .and_then(|v| v.get_mut(channel))
        .and_then(Value::as_object_mut)
    else {
        return Ok(false);
    };
    let Some(value) = provider
        .get(field)
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
    else {
        return Ok(false);
    };
    #[cfg(unix)]
    if !Settings::private_setup_storage_available(profile) {
        return Err(SettingsError::ProviderSetupUnavailable);
    }
    let scope = provider_vault::scope(
        profile,
        channel,
        provider.get(target).and_then(Value::as_str).unwrap_or(""),
    )?;
    let record = provider_vault::seal(&scope, value)?;
    provider.insert(field.to_owned(), serde_json::json!({"os_vault_v1":record}));
    Ok(true)
}

fn optional_string(
    object: Option<&Map<String, Value>>,
    key: &str,
) -> Result<Option<String>, SettingsError> {
    let Some(object) = object else {
        return Ok(None);
    };
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(value)) if value.is_empty() => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(SettingsError::InvalidValue),
    }
}

fn optional_u64(
    object: Option<&Map<String, Value>>,
    key: &str,
) -> Result<Option<u64>, SettingsError> {
    let Some(object) = object else {
        return Ok(None);
    };
    match object.get(key) {
        None => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or(SettingsError::InvalidValue),
    }
}

/// One optional Desktop ID validator for saved readiness, first setup and
/// actual runtime lane construction. Parsing a hand-edited invalid optional
/// ID preserves its private string for repair and allows the valid Core lane
/// to function; only the second lane is refused. No ID is included in errors.
pub(crate) fn checked_openai_desktop_id(
    core: &comgu_tunnel::TunnelId,
    id: &str,
) -> Result<comgu_tunnel::TunnelId, &'static str> {
    let desktop =
        comgu_tunnel::TunnelId::parse(id).map_err(|_| "openai desktop tunnel id invalid")?;
    if core == &desktop {
        return Err("openai desktop requires a distinct tunnel id");
    }
    Ok(desktop)
}

fn parse_openai(value: &Value) -> Result<(bool, OpenAiTunnelSettings), SettingsError> {
    let (enabled, object) = channel_object(
        value,
        &[
            "tunnel_id",
            "desktop_tunnel_id",
            "api_key",
            "binary_path",
            "surface",
        ],
    )?;
    let (api_key, protected_api_key) = parse_provider_secret(object, "api_key")?;
    Ok((
        enabled,
        OpenAiTunnelSettings {
            tunnel_id: optional_string(object, "tunnel_id")?,
            desktop_tunnel_id: optional_string(object, "desktop_tunnel_id")?,
            api_key,
            protected_api_key,
            binary_path: optional_string(object, "binary_path")?,
            surface: optional_string(object, "surface")?,
        },
    ))
}

fn parse_tailscale(value: &Value) -> Result<(bool, TailscaleSettings), SettingsError> {
    let (enabled, object) = channel_object(
        value,
        &["issuer", "selected_root", "local_port", "endpoint"],
    )?;
    Ok((
        enabled,
        TailscaleSettings {
            issuer: optional_string(object, "issuer")?,
            selected_root: optional_string(object, "selected_root")?,
            local_port: optional_u64(object, "local_port")?,
            endpoint: optional_string(object, "endpoint")?,
        },
    ))
}

fn parse_zrok(value: &Value) -> Result<(bool, ZrokSettings), SettingsError> {
    let (enabled, object) = channel_object(
        value,
        &[
            "api_base_url",
            "account_token",
            "reserved_name",
            "surface",
            "proof_base_url",
            "proof_path",
            "proof_response",
        ],
    )?;
    let (account_token, protected_account_token) = parse_provider_secret(object, "account_token")?;
    Ok((
        enabled,
        ZrokSettings {
            api_base_url: optional_string(object, "api_base_url")?,
            account_token,
            protected_account_token,
            reserved_name: optional_string(object, "reserved_name")?,
            surface: optional_string(object, "surface")?,
            proof_base_url: optional_string(object, "proof_base_url")?,
            proof_path: optional_string(object, "proof_path")?,
            proof_response: optional_string(object, "proof_response")?,
        },
    ))
}

fn validate_root(alias: &str, path: &str) -> Result<ApprovedRoot, SettingsError> {
    let mut root = validate_root_spelling(alias, path)?;
    root.path = observe_root_path(&root.path)?.ok_or(SettingsError::InvalidRoot)?;
    if !observed_directory(&root.path)? {
        return Err(SettingsError::InvalidRoot);
    }
    Ok(root)
}

fn validate_root_spelling(alias: &str, path: &str) -> Result<ApprovedRoot, SettingsError> {
    if !valid_alias(alias) {
        return Err(SettingsError::InvalidRoot);
    }
    if path.is_empty()
        || path.len() > MAX_ROOT_PATH_BYTES
        || path.chars().any(char::is_control)
        || path.starts_with(r"\\")
        || path.starts_with("//")
    {
        return Err(SettingsError::InvalidRoot);
    }
    let raw = Path::new(path);
    if !raw.is_absolute() {
        return Err(SettingsError::InvalidRoot);
    }
    Ok(ApprovedRoot {
        chatgpt: true,
        gemini: "off".into(),
        gemini_command: false,
        gemini_command_identity: None,
        gemini_full_grant: None,
        alias: alias.to_owned(),
        path: raw.to_owned(),
    })
}

fn observe_root_path(raw: &Path) -> Result<Option<PathBuf>, SettingsError> {
    let Ok(canonical) = fs::canonicalize(raw) else {
        return Ok(None);
    };
    let canonical = normalize_canonical(canonical)?;
    if is_filesystem_root(&canonical) {
        return Err(SettingsError::InvalidRoot);
    }
    Ok(Some(canonical))
}

fn observed_directory(path: &Path) -> Result<bool, SettingsError> {
    let Ok(meta) = fs::metadata(path) else {
        return Ok(false);
    };
    if !meta.is_dir() {
        return Err(SettingsError::InvalidRoot);
    }
    Ok(true)
}

#[cfg(windows)]
pub(crate) fn normalize_canonical(path: PathBuf) -> Result<PathBuf, SettingsError> {
    let text = path.to_string_lossy();
    if text.starts_with(r"\\?\UNC\") {
        return Err(SettingsError::InvalidRoot);
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        let stripped = PathBuf::from(rest);
        if stripped.to_string_lossy().starts_with(r"\\") {
            return Err(SettingsError::InvalidRoot);
        }
        return Ok(stripped);
    }
    if text.starts_with(r"\\") {
        return Err(SettingsError::InvalidRoot);
    }
    Ok(path)
}

#[cfg(not(windows))]
pub(crate) fn normalize_canonical(path: PathBuf) -> Result<PathBuf, SettingsError> {
    Ok(path)
}

fn is_filesystem_root(path: &Path) -> bool {
    #[cfg(windows)]
    {
        path.parent().is_none()
    }
    #[cfg(not(windows))]
    {
        path == Path::new("/")
    }
}

fn check_root_overlaps(roots: &[ApprovedRoot]) -> Result<(), SettingsError> {
    for (index, root) in roots.iter().enumerate() {
        for other in &roots[..index] {
            if root.alias.eq_ignore_ascii_case(&other.alias)
                || is_contained(&root.path, &other.path)
                || is_contained(&other.path, &root.path)
            {
                return Err(SettingsError::InvalidRoot);
            }
        }
    }
    Ok(())
}

pub(crate) fn is_contained(parent: &Path, child: &Path) -> bool {
    let mut parent_components = parent.components();
    let mut child_components = child.components();
    loop {
        match (parent_components.next(), child_components.next()) {
            (Some(left), Some(right)) => {
                if !component_eq(&left, &right) {
                    return false;
                }
            }
            (Some(_), None) => return false,
            (None, _) => return true,
        }
    }
}

fn component_eq(left: &Component<'_>, right: &Component<'_>) -> bool {
    #[cfg(windows)]
    {
        left.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

struct SettingsFile {
    bytes: Vec<u8>,
    #[cfg(unix)]
    mode: u64,
}

#[cfg(unix)]
fn read_bounded(path: &Path) -> Result<Option<SettingsFile>, SettingsError> {
    use rustix::fs::{Mode, OFlags, open};
    use rustix::io::Errno;
    let fd = match open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(None),
        Err(Errno::LOOP) => return Err(SettingsError::Unsafe),
        Err(_) => return Err(SettingsError::Unavailable),
    };
    read_owned_settings(fd)
}
#[cfg(unix)]
fn read_owned_settings(fd: rustix::fd::OwnedFd) -> Result<Option<SettingsFile>, SettingsError> {
    use rustix::fs::{FileType, fstat};
    use rustix::process::geteuid;
    use std::io::Read;
    let owner = geteuid().as_raw();
    let before = fstat(&fd).map_err(|_| SettingsError::Unavailable)?;
    if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile
        || before.st_uid != owner
        || before.st_nlink != 1
    {
        return Err(SettingsError::Unsafe);
    }
    if before.st_size < 0 || before.st_size as u64 > MAX_SETTINGS_BYTES as u64 {
        return Err(SettingsError::TooLarge);
    }
    let mut file = fs::File::from(fd);
    let mut bytes = Vec::with_capacity(before.st_size as usize);
    Read::take(&mut file, MAX_SETTINGS_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| SettingsError::Unavailable)?;
    let after = fstat(&file).map_err(|_| SettingsError::Unavailable)?;
    if (
        before.st_dev,
        before.st_ino,
        before.st_size,
        before.st_mtime,
        before.st_mtime_nsec,
        before.st_ctime,
        before.st_ctime_nsec,
    ) != (
        after.st_dev,
        after.st_ino,
        after.st_size,
        after.st_mtime,
        after.st_mtime_nsec,
        after.st_ctime,
        after.st_ctime_nsec,
    ) {
        return Err(SettingsError::Unavailable);
    }
    if bytes.len() > MAX_SETTINGS_BYTES {
        return Err(SettingsError::TooLarge);
    }
    Ok(Some(SettingsFile {
        bytes,
        mode: u64::from(before.st_mode) & 0o7777,
    }))
}

#[cfg(windows)]
fn private_settings_error(error: comgu_profile::FirstRunRefusal) -> SettingsError {
    match error {
        comgu_profile::FirstRunRefusal::Unsafe => SettingsError::InsecurePermissions,
        _ => SettingsError::Unavailable,
    }
}

#[cfg(windows)]
fn installed_settings_name(profile: &Path) -> bool {
    profile
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("ComGu5NativeState"))
}

#[cfg(windows)]
fn read_bounded(path: &Path) -> Result<Option<SettingsFile>, SettingsError> {
    let profile = path.parent().ok_or(SettingsError::Unsafe)?;
    if comgu_profile::private_settings_profile_is_installed(profile)
        .map_err(private_settings_error)?
    {
        return comgu_profile::read_private_settings(profile)
            .map(|file| file.map(|bytes| SettingsFile { bytes }))
            .map_err(private_settings_error);
    }
    if installed_settings_name(profile) {
        return Err(SettingsError::Unsafe);
    }
    // Generic compatibility/test fixture profiles cannot use credential
    // setup on Windows. Installed production settings never take this path.
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(SettingsError::Unavailable),
    };
    if !meta.file_type().is_file()
        || meta.file_type().is_symlink()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(SettingsError::Unsafe);
    }
    if meta.len() > MAX_SETTINGS_BYTES as u64 {
        return Err(SettingsError::TooLarge);
    }
    let bytes = fs::read(path).map_err(|_| SettingsError::Unavailable)?;
    if bytes.len() > MAX_SETTINGS_BYTES {
        return Err(SettingsError::TooLarge);
    }
    Ok(Some(SettingsFile { bytes }))
}

#[cfg(not(any(unix, windows)))]
fn read_bounded(_path: &Path) -> Result<Option<SettingsFile>, SettingsError> {
    Err(SettingsError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(any(target_os = "linux", windows))]
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "comgu-settings-{label}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn dir(&self, rel: &str) -> PathBuf {
            let path = self.0.join(rel);
            fs::create_dir_all(&path).unwrap();
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn later_approved_folder_refuses_retained_helper_before_launch() {
        let scratch = Scratch::new("provider-scope");
        let profile = scratch.dir("profile");
        let workspace = scratch.dir("workspace");
        let program = workspace.join(if cfg!(windows) {
            "owner-custom.exe"
        } else {
            "owner-custom"
        });
        fs::write(&program, b"not executed").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let program = normalize_canonical(fs::canonicalize(program).unwrap()).unwrap();
        let _lease = crate::provider_bundle::for_launch(&profile, &program).unwrap();
        let scope =
            crate::provider_bundle::LaunchScope::new(&profile, std::sync::Arc::default(), None);
        let explicit = crate::provider_bundle::LaunchScope::new(
            &profile,
            std::sync::Arc::new(vec![workspace.clone()]),
            None,
        );
        let saved_but_no_longer_enabled = crate::provider_bundle::LaunchScope::new(
            &profile,
            std::sync::Arc::default(),
            Some(std::sync::Arc::new(OpenAiTunnelSettings::default())),
        );
        assert!(
            saved_but_no_longer_enabled
                .immediately_before_spawn(&program, || false)
                .is_err()
        );
        assert!(scope.immediately_before_spawn(&program, || false).is_ok());
        assert!(scope.immediately_before_spawn(&program, || true).is_err());
        assert!(
            explicit
                .immediately_before_spawn(&program, || false)
                .is_err()
        );
        Settings::edit(&profile, SettingsEdit::Add(workspace)).unwrap();
        assert!(!crate::provider_bundle::scope_admits(
            &Settings::load(&profile).unwrap(),
            &program
        ));
        assert!(scope.immediately_before_spawn(&program, || false).is_err());
        assert!(crate::provider_bundle::for_launch(&profile, &program).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn held_cloudflared_executable_refuses_replace_and_can_launch_native_fixture() {
        // Pure native Windows fixture: no provider binary, account, network
        // or external side effects. The copied current test harness only
        // lists tests while the exact canonical path is held against writes
        // and deletion. A sharing incompatibility must be reported by CI,
        // never bypassed by an unlocked fallback.
        let scratch = Scratch::new("cloudflared-held-exe");
        let helper = scratch.0.join("cloudflared-fixture.exe");
        fs::copy(std::env::current_exe().unwrap(), &helper).unwrap();
        let helper = normalize_canonical(fs::canonicalize(helper).unwrap()).unwrap();
        let (file, parents) =
            hold_windows_cloudflared(&helper).expect("safe native executable path");
        assert!(fs::OpenOptions::new().write(true).open(&helper).is_err());
        assert!(fs::rename(&helper, helper.with_extension("changed")).is_err());
        let status = std::process::Command::new(&helper)
            .arg("--list")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("native process start under the exact held path");
        assert!(status.success());
        assert!(same_cloudflared_file(
            &file.metadata().unwrap(),
            &fs::symlink_metadata(&helper).unwrap()
        ));
        drop(file);
        drop(parents);
    }

    #[cfg(unix)]
    type CoreFixtureLease = std::sync::Arc<comgu_profile::ProfileLease>;
    #[cfg(windows)]
    type CoreFixtureLease = fs::File;

    #[cfg(any(unix, windows))]
    fn core_owner_fixture(label: &str) -> (Scratch, PathBuf, PathBuf, CoreFixtureLease) {
        let scratch = Scratch::new(label);
        let profile = scratch.dir("profile");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&profile, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let root = scratch.dir("project");
        #[cfg(unix)]
        let lease =
            std::sync::Arc::new(comgu_profile::ProfileLease::try_acquire(&profile).unwrap());
        // Generic Windows fixture profile is not a production profile lease.
        #[cfg(windows)]
        let lease = {
            use std::os::windows::fs::OpenOptionsExt;
            // Exclusive, freshly created fixture handle stays held until drop.
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .create_new(true)
                .open(profile.join(".core-authority-fixture.lock"))
                .unwrap()
        };
        Settings::edit(&profile, SettingsEdit::Add(root.clone())).unwrap();
        (scratch, profile, root, lease)
    }

    // Unmodified 5.0.2 settings shape, no real credentials or network. CI
    // supplies a real, disposable user keyring; Windows exercises user DPAPI.
    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn legacy_provider_secret_migration_survives_restart_without_mutating_grants() {
        let (_scratch, profile, _root, _lease) = core_owner_fixture("provider-migration");
        let path = profile.join(SETTINGS_FILE);
        let mut doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let secret = "synthetic-migration-fixture";
        let target = std::env::current_exe()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        doc["connections"]["openai_tunnel"] =
            json!({"enabled":false,"binary_path":target,"api_key":secret});
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let mut first = Settings::load(&profile).unwrap();
        first.migrate_provider_credentials(&profile).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert!(!bytes.windows(secret.len()).any(|s| s == secret.as_bytes()));
        let saved: Value = serde_json::from_slice(&bytes).unwrap();
        let sealed = saved["connections"]["openai_tunnel"]["api_key"].clone();
        assert!(
            sealed["os_vault_v1"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
        doc["connections"]["openai_tunnel"]["api_key"] = sealed;
        assert_eq!(saved, doc, "no grant, endpoint, or other field may change");
        let mut second = Settings::load(&profile).unwrap();
        assert_eq!(
            second
                .connection_settings
                .openai_tunnel
                .protected_api_key
                .as_ref()
                .unwrap()
                .open()
                .unwrap(),
            secret
        );
        second.migrate_provider_credentials(&profile).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            bytes,
            "a second run must not rotate credentials"
        );
        doc["connections"]["openai_tunnel"]["binary_path"] = json!("different-recipient");
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let moved = Settings::load(&profile).unwrap();
        assert!(
            moved
                .connection_settings
                .openai_tunnel
                .protected_api_key
                .as_ref()
                .unwrap()
                .open()
                .is_err()
        );
    }
    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn refusal_keeps_previous_legacy_document_byte_identical() {
        let (_scratch, profile, _root, _lease) = core_owner_fixture("provider-refused");
        let path = profile.join(SETTINGS_FILE);
        let mut doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        // Refused by the store before writing any key material, on all platforms.
        doc["connections"]["openai_tunnel"] = json!({"enabled":false,"api_key":"synthetic fixture with a space","binary_path":"fixture"});
        let prior = serde_json::to_vec(&doc).unwrap();
        fs::write(&path, &prior).unwrap();
        let mut settings = Settings::load(&profile).unwrap();
        assert_eq!(
            settings.migrate_provider_credentials(&profile),
            Err(SettingsError::CredentialStoreUnavailable)
        );
        assert_eq!(fs::read(&path).unwrap(), prior);
    }

    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn pending_legacy_credential_never_blocks_restriction_or_other_provider() {
        let (_scratch, profile, _root, _lease) = core_owner_fixture("pending-credential");
        let path = profile.join(SETTINGS_FILE);
        let mut doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let invalid = "synthetic fixture with a space";
        let binary =
            normalize_canonical(fs::canonicalize(std::env::current_exe().unwrap()).unwrap())
                .unwrap();
        doc["connections"]["openai_tunnel"] = json!({"enabled":true,
            "api_key":invalid,"tunnel_id":"tunnel_0123456789abcdef0123456789abcdef",
            "binary_path":binary,"surface":"core"});
        doc["connections"]["zrok2"] = json!({"enabled":false,
            "account_token":"synthetic-other-provider","api_base_url":"http://127.0.0.1:4321"});
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let mut settings = Settings::load(&profile).unwrap();
        assert_eq!(
            settings.migrate_provider_credentials(&profile),
            Err(SettingsError::CredentialStoreUnavailable)
        );
        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            saved["connections"]["openai_tunnel"],
            doc["connections"]["openai_tunnel"]
        );
        let record = saved["connections"]["zrok2"]["account_token"].clone();
        assert!(record["os_vault_v1"].is_string());
        assert_eq!(
            settings
                .connection_settings
                .zrok2
                .protected_account_token
                .as_ref()
                .unwrap()
                .open()
                .unwrap(),
            "synthetic-other-provider"
        );
        let mut desired = Settings::load(&profile).unwrap();
        assert!(desired.connections.openai_tunnel);
        // Starting from a rejected migration and the exact unchanged raw
        // source, owner controls must still commit and rotate grant epochs.
        Settings::edit(
            &profile,
            SettingsEdit::ProviderEnabled {
                name: "openai_tunnel".into(),
                enabled: false,
            },
        )
        .unwrap();
        Settings::edit(&profile, SettingsEdit::ReadOnly(true)).unwrap();
        Settings::edit(
            &profile,
            SettingsEdit::Permission {
                name: "look".into(),
                enabled: false,
            },
        )
        .unwrap();
        Settings::edit(&profile, SettingsEdit::Remove("project".into())).unwrap();
        desired = Settings::load(&profile).unwrap();
        assert!(desired.approved_roots.is_empty() && desired.read_only);
        assert!(!desired.connections.openai_tunnel);
        let bytes = fs::read(&path).unwrap();
        let current: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(current["connections"]["openai_tunnel"]["api_key"], invalid);
        assert_eq!(current["connections"]["zrok2"]["account_token"], record);
        assert!(
            current["disabled_permissions"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
        );
        // An explicit enabling action is distinct from the revoke path:
        // refuse if the legacy key isn't convertible and preserve settings.
        assert!(
            Settings::edit(
                &profile,
                SettingsEdit::ProviderEnabled {
                    name: "openai_tunnel".into(),
                    enabled: true
                }
            )
            .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let entries = fs::read_dir(&profile).unwrap();
        assert!(!entries.filter_map(Result::ok).any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".settings-")
        }));
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn core_epoch_retires_old_owner_but_not_unrelated_gemini_desktop_or_provider_settings() {
        let (_scratch, profile, root, _lease) = core_owner_fixture("core-owner-epoch");
        let settings = Settings::load(&profile).unwrap();
        let guard = settings.live_core_authority(&profile);
        assert!(guard());
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: "project".into(),
                chatgpt: true,
                gemini: "read".into(),
            },
        )
        .unwrap();
        Settings::edit(&profile, SettingsEdit::GeminiDesktopEnabled(true)).unwrap();
        Settings::edit(
            &profile,
            SettingsEdit::Permission {
                name: "screen".into(),
                enabled: false,
            },
        )
        .unwrap();
        Settings::edit(
            &profile,
            SettingsEdit::ProviderEnabled {
                name: "tailscale".into(),
                enabled: false,
            },
        )
        .unwrap();
        assert_eq!(
            Settings::load(&profile).unwrap().core_grant_generation,
            settings.core_grant_generation
        );
        assert!(guard());
        Settings::edit(
            &profile,
            SettingsEdit::Permission {
                name: "read".into(),
                enabled: false,
            },
        )
        .unwrap();
        Settings::edit(
            &profile,
            SettingsEdit::Permission {
                name: "read".into(),
                enabled: true,
            },
        )
        .unwrap();
        // No authority check between revoke/restore: persisted epoch prevents revival.
        assert!(!guard());
        let next = Settings::load(&profile).unwrap();
        assert_ne!(next.core_grant_generation, settings.core_grant_generation);
        let next = next.live_core_authority(&profile);
        assert!(next());
        Settings::edit(&profile, SettingsEdit::Remove("project".into())).unwrap();
        Settings::edit(&profile, SettingsEdit::Add(root)).unwrap();
        assert!(!next());
        assert!(Settings::load(&profile)
            .unwrap()
            .live_core_authority(&profile)());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn core_root_unavailability_recovers_only_the_original_identity() {
        let (scratch, profile, root, _lease) = core_owner_fixture("core-root-unavailable");
        let other = scratch.dir("other");
        Settings::edit(&profile, SettingsEdit::Add(other)).unwrap();
        let guard = Settings::load(&profile)
            .unwrap()
            .live_core_authority(&profile);
        assert!(guard());

        // Metadata-only fixture: put one approved directory temporarily out
        // of reach. No data operation or mutation is attempted through Core.
        let offline = scratch.0.join("offline");
        fs::rename(&root, &offline).unwrap();
        assert!(!guard());
        fs::rename(&offline, &root).unwrap();
        assert!(
            guard(),
            "the same saved grant and original directory should recover"
        );

        fs::rename(&root, &offline).unwrap();
        fs::create_dir(&root).unwrap();
        assert!(
            !guard(),
            "a different readable directory may never be admitted"
        );
        fs::remove_dir(&root).unwrap();
        fs::rename(&offline, &root).unwrap();
        assert!(
            !guard(),
            "a known replacement permanently retires this instance"
        );
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn core_missing_root_does_not_mask_other_root_replacement_or_owner_change() {
        for changed in [
            "other root",
            "owner epoch",
            "settings disappearance",
            "malformed settings",
        ] {
            let (scratch, profile, root, _lease) = core_owner_fixture("core-root-changed");
            let other = scratch.dir("other");
            Settings::edit(&profile, SettingsEdit::Add(other.clone())).unwrap();
            let guard = Settings::load(&profile)
                .unwrap()
                .live_core_authority(&profile);
            assert!(guard());
            let initial = fs::read(profile.join(SETTINGS_FILE)).unwrap();
            // Supported owner edits rotate the epoch even when the effective
            // permissions returned to the original value.
            if changed == "owner epoch" {
                for enabled in [false, true] {
                    Settings::edit(
                        &profile,
                        SettingsEdit::Permission {
                            name: "read".into(),
                            enabled,
                        },
                    )
                    .unwrap();
                }
            }
            let offline = scratch.0.join("offline");
            fs::rename(&root, &offline).unwrap();
            let parked = scratch.0.join("other-original");
            if changed == "other root" {
                fs::rename(&other, &parked).unwrap();
                fs::create_dir(&other).unwrap();
            } else if changed == "settings disappearance" {
                fs::rename(profile.join(SETTINGS_FILE), &parked).unwrap();
            } else if changed == "malformed settings" {
                fs::write(profile.join(SETTINGS_FILE), b"{").unwrap();
            }
            assert!(!guard(), "{changed}");
            if changed == "other root" {
                fs::remove_dir(&other).unwrap();
                fs::rename(&parked, &other).unwrap();
            } else if changed == "settings disappearance" {
                fs::rename(&parked, profile.join(SETTINGS_FILE)).unwrap();
            } else {
                // Restore exactly the old settings bytes in this scratch
                // fixture: observed epoch mismatch or unsafe settings are sticky.
                fs::write(profile.join(SETTINGS_FILE), initial).unwrap();
            }
            fs::rename(&offline, &root).unwrap();
            assert!(
                !guard(),
                "{changed} must retire the previously admitted instance"
            );
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn read_only_allows_permission_revocation_but_denies_actual_enable_without_unlock() {
        let (_scratch, profile, _root, _lease) = core_owner_fixture("read-only-owner");
        Settings::edit(&profile, SettingsEdit::ReadOnly(true)).unwrap();
        Settings::edit(
            &profile,
            SettingsEdit::Permission {
                name: "read".into(),
                enabled: false,
            },
        )
        .unwrap();
        let before = Settings::load(&profile).unwrap();
        let raw = fs::read(profile.join(SETTINGS_FILE)).unwrap();
        for name in ["read", "look"] {
            assert_eq!(
                Settings::edit(
                    &profile,
                    SettingsEdit::Permission {
                        name: name.into(),
                        enabled: true
                    }
                ),
                Err(SettingsError::ReadOnlyPermissionEnable)
            );
            assert_eq!(fs::read(profile.join(SETTINGS_FILE)).unwrap(), raw);
            assert_eq!(Settings::load(&profile).unwrap(), before);
        }
        Settings::edit(
            &profile,
            SettingsEdit::Permission {
                name: "screen".into(),
                enabled: false,
            },
        )
        .unwrap();
        assert!(!Settings::load(&profile).unwrap().desktop_ceiling().screen);
        Settings::edit(&profile, SettingsEdit::ReadOnly(false)).unwrap();
        Settings::edit(
            &profile,
            SettingsEdit::Permission {
                name: "read".into(),
                enabled: true,
            },
        )
        .unwrap();
        assert!(Settings::load(&profile).unwrap().core_ceiling().read);
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn queued_core_patch_refuses_after_persisted_root_revocation_or_read_only() {
        use comgu_mcp_server::{CoreBackend, CoreTool, LiveContext, ToolCall, ToolContent};
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        };
        use std::time::Duration;
        for edit in [
            SettingsEdit::ReadOnly(true),
            SettingsEdit::Remove("project".into()),
        ] {
            let (_scratch, profile, root, _lease) = core_owner_fixture("queued-owner-patch");
            let file = root.join("note.txt");
            fs::write(&file, b"unchanged\n").unwrap();
            let roots = Arc::new(comgu_files::ApprovedRoots::new());
            roots.add_root("project", &root).unwrap();
            let guard = Settings::load(&profile)
                .unwrap()
                .live_core_authority(&profile);
            let (ready, admitted) = mpsc::channel();
            let (resume, paused) = mpsc::channel();
            let paused = Mutex::new(paused);
            let count = AtomicUsize::new(0);
            let backend = comgu_core_backend::NativeCoreBackend::new(roots).with_owner_authority(
                Arc::new(move || {
                    let current = guard();
                    if count.fetch_add(1, Ordering::AcqRel) == 1 {
                        // The actual backend's V4A pre-claim check passed. Persist
                        // the local owner change before the write transaction.
                        ready.send(()).unwrap();
                        paused
                            .lock()
                            .unwrap()
                            .recv_timeout(Duration::from_secs(10))
                            .unwrap();
                    }
                    current
                }),
            );
            let result = std::thread::scope(|scope| {
                let worker = scope.spawn(move || {
                    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
                    let args = serde_json::json!({"patch":"*** Begin Patch\n*** Update File: /project/note.txt\n@@\n-unchanged\n+changed\n*** End Patch"});
                    runtime.block_on(backend.call(ToolCall {tool: CoreTool::ApplyPatch, arguments:&args, request_id:None,live: LiveContext{capabilities:crate::core_capabilities()}}))
                });
                admitted.recv_timeout(Duration::from_secs(10)).unwrap();
                let save = Settings::edit(&profile, edit);
                resume.send(()).unwrap();
                save.unwrap();
                worker.join().unwrap()
            });
            assert!(result.is_error);
            assert_eq!(
                result.content,
                vec![ToolContent::Text(
                    comgu_files::OWNER_AUTHORITY_REVOKED.into()
                )]
            );
            assert_eq!(fs::read(file).unwrap(), b"unchanged\n");
        }
    }

    #[cfg(unix)]
    #[test]
    fn queued_native_command_refuses_inside_claim_after_owner_revocation() {
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        };
        use std::time::Duration;
        let (_scratch, profile, root, lease) = core_owner_fixture("queued-owner-exec");
        let roots = Arc::new(comgu_files::ApprovedRoots::new());
        roots.add_root("project", &root).unwrap();
        let guard = Settings::load(&profile)
            .unwrap()
            .live_core_authority(&profile);
        let (ready, admitted) = mpsc::channel();
        let (resume, paused) = mpsc::channel();
        let paused = Mutex::new(paused);
        let count = AtomicUsize::new(0);
        let manager = comgu_exec::ExecManager::from_shared_profile_lease(
            roots,
            lease,
            comgu_exec::ExecConfig::default(),
        )
        .unwrap()
        .with_owner_authority(Arc::new(move || {
            let current = guard();
            if count.fetch_add(1, Ordering::AcqRel) == 1 {
                // The actual pre-claim check, after command preflight,
                // passed. Save owner revoke before the actual spawn claim.
                ready.send(()).unwrap();
                paused
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
            }
            current
        }));
        let result = std::thread::scope(|scope| {
            let worker = scope.spawn(|| manager.exec_command(&serde_json::json!({"cmd":"printf 'ordinary fixture'", "shell":"sh", "workdir":"/project"})));
            admitted.recv_timeout(Duration::from_secs(10)).unwrap();
            let save = Settings::edit(
                &profile,
                SettingsEdit::Permission {
                    name: "command".into(),
                    enabled: false,
                },
            );
            resume.send(()).unwrap();
            save.unwrap();
            worker.join().unwrap()
        });
        assert_eq!(result.unwrap_err(), comgu_files::OWNER_AUTHORITY_REVOKED);
        assert_eq!(manager.status(1000), comgu_exec::ExecStatus::Unknown);
        manager.shutdown();
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn gemini_full_desktop_opt_in_separates_grants_rotates_pairing_and_preserves_chatgpt() {
        let scratch = Scratch::new("gemini-full-desktop");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&scratch.0, fs::Permissions::from_mode(0o700)).unwrap();
        }
        #[cfg(windows)]
        let fixture_lock = {
            use std::os::windows::fs::OpenOptionsExt;
            // Exclusive, freshly created fixture handle stays held until drop.
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .create_new(true)
                .open(scratch.0.join(".gemini-desktop-fixture.lock"))
                .unwrap()
        };
        let host = crate::desktop_capabilities();
        let file_host = crate::core_capabilities();
        let initial = Settings::load(&scratch.0).unwrap();
        assert!(!initial.gemini_desktop_enabled);
        assert_eq!(
            initial.gemini_desktop_grant(host),
            crate::EffectiveCapabilities::default()
        );
        let old = initial.live_pairing_grant(&scratch.0, host, &[]).unwrap();
        // Default off preserves the exact prior v2 file scope, irrespective
        // of installed ChatGPT Desktop power.
        assert_eq!(
            old.digest(),
            initial
                .live_pairing_grant(&scratch.0, file_host, &[])
                .unwrap()
                .digest()
        );
        let old_tokens = crate::RouteTokens::for_grant(&scratch.0, Some(old.digest())).unwrap();
        let chatgpt = initial.live_desktop_authority(&scratch.0, host);
        assert!(chatgpt().screen && chatgpt().control);

        // A programmatic flag or epoch cannot fabricate persisted opt-in.
        let mut invented = initial.clone();
        invented.gemini_desktop_enabled = true;
        invented.gemini_desktop_grant_generation = Some("0123456789abcdef0123456789abcdef".into());
        assert!(matches!(
            invented.live_pairing_grant(&scratch.0, host, &[]),
            Err(SettingsError::Unsafe)
        ));
        Settings::edit(&scratch.0, SettingsEdit::GeminiDesktopEnabled(true)).unwrap();
        let enabled = Settings::load(&scratch.0).unwrap();
        assert!(enabled.gemini_desktop_enabled);
        assert!(enabled.gemini_desktop_grant_generation.is_some());
        let caps = enabled.gemini_desktop_grant(host);
        assert!(caps.screen && caps.control && caps.clipboard_read && caps.clipboard_write);
        assert!(!caps.read && !caps.edit && !caps.command);
        assert_eq!(
            enabled.gemini_desktop_grant(file_host),
            crate::EffectiveCapabilities::default()
        );
        let current = enabled.live_pairing_grant(&scratch.0, host, &[]).unwrap();
        assert!(current.is_current());
        assert!(!old.is_current());
        assert_ne!(
            current.digest(),
            enabled
                .live_pairing_grant(&scratch.0, file_host, &[])
                .unwrap()
                .digest()
        );
        let tokens = crate::RouteTokens::for_grant(&scratch.0, Some(current.digest())).unwrap();
        assert_ne!(tokens.gemini(), old_tokens.gemini());
        assert_eq!(tokens.core(), old_tokens.core());
        assert_eq!(tokens.desktop(), old_tokens.desktop());
        assert_eq!(
            enabled.desktop_grant_generation,
            initial.desktop_grant_generation
        );
        assert!(chatgpt().screen && chatgpt().control);

        Settings::edit(
            &scratch.0,
            SettingsEdit::Permission {
                name: "browse".into(),
                enabled: false,
            },
        )
        .unwrap();
        assert!(current.is_current());
        Settings::edit(&scratch.0, SettingsEdit::GeminiDesktopEnabled(false)).unwrap();
        let disabled = Settings::load(&scratch.0).unwrap();
        assert!(!disabled.gemini_desktop_enabled);
        assert_eq!(
            disabled.gemini_desktop_grant(host),
            crate::EffectiveCapabilities::default()
        );
        assert_ne!(
            disabled
                .live_pairing_grant(&scratch.0, host, &[])
                .unwrap()
                .digest(),
            old.digest()
        );
        Settings::edit(&scratch.0, SettingsEdit::GeminiDesktopEnabled(true)).unwrap();
        // No live check between off/on; persisted epoch still prevents revival.
        assert!(!current.is_current());
        let regranted = Settings::load(&scratch.0).unwrap();
        let renewed = regranted.live_pairing_grant(&scratch.0, host, &[]).unwrap();
        assert_ne!(renewed.digest(), current.digest());
        assert_ne!(
            regranted.gemini_desktop_grant_generation,
            enabled.gemini_desktop_grant_generation
        );
        assert_eq!(
            regranted.desktop_grant_generation,
            initial.desktop_grant_generation
        );
        assert!(chatgpt().control);
        Settings::edit(
            &scratch.0,
            SettingsEdit::Permission {
                name: "control".into(),
                enabled: false,
            },
        )
        .unwrap();
        let limited = Settings::load(&scratch.0).unwrap();
        assert!(limited.gemini_desktop_grant(host).screen);
        assert!(!limited.gemini_desktop_grant(host).control);
        Settings::edit(
            &scratch.0,
            SettingsEdit::Permission {
                name: "control".into(),
                enabled: true,
            },
        )
        .unwrap();
        assert!(!renewed.is_current());
        let next = Settings::load(&scratch.0).unwrap();
        assert_ne!(
            next.gemini_desktop_grant_generation,
            regranted.gemini_desktop_grant_generation
        );
        assert_ne!(
            next.desktop_grant_generation,
            regranted.desktop_grant_generation
        );
        assert_ne!(
            next.live_pairing_grant(&scratch.0, host, &[])
                .unwrap()
                .digest(),
            renewed.digest()
        );
        #[cfg(windows)]
        drop(fixture_lock);
    }

    #[cfg(unix)]
    #[test]
    fn desktop_owner_epoch_revokes_old_runtime_without_unrelated_edit_regression() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new("desktop-owner-authority");
        fs::set_permissions(&scratch.0, fs::Permissions::from_mode(0o700)).unwrap();
        let host = crate::desktop_capabilities();
        let initial = Settings::load(&scratch.0).unwrap();
        let authority = initial.live_desktop_authority(&scratch.0, host);
        assert!(authority().screen && authority().control);
        Settings::edit(
            &scratch.0,
            SettingsEdit::Permission {
                name: "read".into(),
                enabled: false,
            },
        )
        .unwrap();
        assert!(authority().screen && authority().control);
        let unrelated = Settings::load(&scratch.0).unwrap();
        assert_eq!(
            unrelated.desktop_grant_generation,
            initial.desktop_grant_generation
        );

        // No guard read occurs between revoke and restore. The old runtime
        // still cannot see its original desktop generation resurrected.
        Settings::edit(
            &scratch.0,
            SettingsEdit::Permission {
                name: "screen".into(),
                enabled: false,
            },
        )
        .unwrap();
        Settings::edit(
            &scratch.0,
            SettingsEdit::Permission {
                name: "screen".into(),
                enabled: true,
            },
        )
        .unwrap();
        let restored = Settings::load(&scratch.0).unwrap();
        assert_ne!(
            restored.desktop_grant_generation,
            unrelated.desktop_grant_generation
        );
        assert_eq!(authority(), crate::EffectiveCapabilities::default());
        let next = restored.live_desktop_authority(&scratch.0, host);
        assert!(next().screen && next().control);
        let path = scratch.0.join(SETTINGS_FILE);
        let bytes = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert_eq!(next(), crate::EffectiveCapabilities::default());
        fs::write(&path, bytes).unwrap();
        assert_eq!(next(), crate::EffectiveCapabilities::default());
    }

    fn canonical(path: &Path) -> PathBuf {
        let canonical = fs::canonicalize(path).unwrap();
        #[cfg(windows)]
        {
            let text = canonical.to_string_lossy();
            if let Some(rest) = text.strip_prefix(r"\\?\") {
                return PathBuf::from(rest);
            }
        }
        canonical
    }

    fn valid_json(roots: &[(&str, &Path)], flags: [bool; 4], read_only: bool) -> Vec<u8> {
        let roots: Vec<String> = roots
            .iter()
            .map(|(alias, path)| {
                format!(
                    "{{\"alias\":{},\"path\":{}}}",
                    serde_json::to_string(alias).unwrap(),
                    serde_json::to_string(path.to_string_lossy().as_ref()).unwrap()
                )
            })
            .collect();
        format!(
            "{{\"version\":1,\"approved_roots\":[{}],\"connections\":{{\"gemini_gateway\":{},\"tailscale\":{},\"zrok2\":{},\"openai_tunnel\":{}}},\"read_only\":{}}}",
            roots.join(","),
            flags[0], flags[1], flags[2], flags[3], read_only
        )
        .into_bytes()
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn gemini_command_requires_exact_owner_selection_and_rotates_only_its_grant() {
        let (_scratch, profile, root, _lease) = core_owner_fixture("command-grant");
        let host = crate::core_capabilities();
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: "project".into(),
                chatgpt: true,
                gemini: "read".into(),
            },
        )
        .unwrap();
        let before = Settings::load(&profile).unwrap();
        assert!(!before.gemini_command_active_for("project", host));
        assert!(before.gemini_command_roots(host).is_empty());
        assert!(before.gemini_command_available("project", host));
        let selection = before.gemini_command_selection("project", host).unwrap();
        assert_eq!(selection.path(), canonical(&root));
        let old = before.live_pairing_grant(&profile, host, &[]).unwrap();
        let enable = |selection| SettingsEdit::GeminiCommand {
            alias: "project".into(),
            enabled: true,
            host_ceiling: host,
            selection,
        };
        assert_eq!(
            Settings::edit(&profile, enable(None)),
            Err(SettingsError::GeminiCommandUnavailable)
        );
        Settings::edit(&profile, enable(Some(selection.clone()))).unwrap();
        let enabled = Settings::load(&profile).unwrap();
        assert!(enabled.gemini_command_active_for("project", host));
        assert_eq!(enabled.gemini_command_roots(host).len(), 1);
        assert_eq!(enabled.core_grant_generation, before.core_grant_generation);
        let new = enabled.live_pairing_grant(&profile, host, &[]).unwrap();
        assert_ne!(new.digest(), old.digest());
        assert!(!old.is_current());
        assert!(new.is_current());
        assert_eq!(
            Settings::edit(&profile, enable(Some(selection))),
            Err(SettingsError::GeminiCommandUnavailable)
        );
        Settings::edit(
            &profile,
            SettingsEdit::Permission {
                name: "command".into(),
                enabled: false,
            },
        )
        .unwrap();
        assert!(!new.is_current());
        let denied = Settings::load(&profile).unwrap();
        assert!(!denied.gemini_command_active_for("project", host));
        assert!(denied.gemini_command_selection("project", host).is_none());
        Settings::edit(
            &profile,
            SettingsEdit::Permission {
                name: "command".into(),
                enabled: true,
            },
        )
        .unwrap();
        let reenabled = Settings::load(&profile).unwrap();
        assert!(reenabled.gemini_command_active_for("project", host));
        assert_ne!(
            reenabled.gemini_grant_generation,
            enabled.gemini_grant_generation
        );
        let fresh = reenabled.live_pairing_grant(&profile, host, &[]).unwrap();
        assert_ne!(fresh.digest(), new.digest());
        assert!(!new.is_current());
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: "project".into(),
                chatgpt: true,
                gemini: "off".into(),
            },
        )
        .unwrap();
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: "project".into(),
                chatgpt: true,
                gemini: "read".into(),
            },
        )
        .unwrap();
        let restored = Settings::load(&profile).unwrap();
        assert!(!restored.approved_roots[0].gemini_command);
        assert!(!restored.gemini_command_active_for("project", host));
        assert!(!fresh.is_current());
        let selection = restored.gemini_command_selection("project", host).unwrap();
        Settings::edit(&profile, enable(Some(selection))).unwrap();
        Settings::edit(&profile, SettingsEdit::ReadOnly(true)).unwrap();
        let readonly = Settings::load(&profile).unwrap();
        assert!(!readonly.gemini_command_active_for("project", host));
        Settings::edit(
            &profile,
            SettingsEdit::GeminiCommand {
                alias: "project".into(),
                enabled: false,
                host_ceiling: Default::default(),
                selection: None,
            },
        )
        .unwrap();
        assert!(!Settings::load(&profile).unwrap().approved_roots[0].gemini_command);
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn equivalent_owner_consent_is_atomic_scoped_and_never_inferred_from_custom_modes() {
        let (_scratch, profile, root, _lease) = core_owner_fixture("equivalent-owner");
        let host = crate::desktop_capabilities();
        let share = |mode: &str, chatgpt| SettingsEdit::Share {
            alias: "project".into(),
            chatgpt,
            gemini: mode.into(),
        };
        Settings::edit(&profile, share("read", true)).unwrap();
        let before = Settings::load(&profile).unwrap();
        let baseline = fs::read(profile.join(SETTINGS_FILE)).unwrap();
        let legacy = before.live_pairing_grant(&profile, host, &[]).unwrap();
        assert!(before.gemini_full_capabilities("project", host).is_none());
        assert_eq!(
            Settings::edit(&profile, share("full", true)),
            Err(SettingsError::GeminiEquivalentUnavailable)
        );
        assert_eq!(fs::read(profile.join(SETTINGS_FILE)).unwrap(), baseline);

        // A cancelled dialog never saves; stale simultaneous confirmation is
        // invalid after the actual atomic transaction issues its new epoch.
        let selection = before.gemini_shared_selection("project", host).unwrap();
        let duplicate = before.gemini_shared_selection("project", host).unwrap();
        assert_eq!(selection.path(), canonical(&root));
        let enable = |selection| SettingsEdit::GeminiShared {
            alias: "project".into(),
            chatgpt: true,
            host_ceiling: host,
            selection,
            desktop: true,
        };
        assert!(!before.gemini_desktop_enabled);
        Settings::edit(&profile, enable(selection)).unwrap();
        let enabled = Settings::load(&profile).unwrap();
        assert_eq!(enabled.approved_roots[0].gemini, "full");
        assert!(enabled.gemini_equivalent_active_for("project", host));
        assert!(enabled.gemini_command_active_for("project", host));
        assert!(enabled.gemini_desktop_enabled);
        assert_eq!(enabled.core_grant_generation, before.core_grant_generation);
        assert!(!legacy.is_current());
        let bytes = fs::read(profile.join(SETTINGS_FILE)).unwrap();
        assert_eq!(
            Settings::edit(&profile, enable(duplicate)),
            Err(SettingsError::GeminiEquivalentUnavailable)
        );
        assert_eq!(fs::read(profile.join(SETTINGS_FILE)).unwrap(), bytes);
        let full = enabled.live_pairing_grant(&profile, host, &[]).unwrap();
        let restart = Settings::load(&profile)
            .unwrap()
            .live_pairing_grant(&profile, host, &[])
            .unwrap();
        assert_eq!(full.digest(), restart.digest());
        assert!(full.is_current());
        Settings::edit(&profile, share("full", false)).unwrap();
        assert!(
            full.is_current(),
            "only GPT root toggle must not alter Gemini receipt"
        );

        Settings::edit(&profile, SettingsEdit::ReadOnly(true)).unwrap();
        let readonly = Settings::load(&profile).unwrap();
        assert!(readonly.gemini_shared_selection("project", host).is_none());
        assert!(!full.is_current());
        assert!(
            !readonly
                .gemini_full_capabilities("project", host)
                .unwrap()
                .delete_file
        );
        Settings::edit(&profile, share("off", false)).unwrap();
        let revoked = Settings::load(&profile).unwrap();
        assert!(revoked.approved_roots[0].gemini_full_grant.is_none());
        assert!(!revoked.approved_roots[0].gemini_command);
        assert!(
            revoked.gemini_desktop_enabled,
            "separate explicit Desktop grant remains independent"
        );
        Settings::edit(&profile, SettingsEdit::ReadOnly(false)).unwrap();
        Settings::edit(&profile, share("read", false)).unwrap();
        assert!(
            !Settings::load(&profile)
                .unwrap()
                .gemini_command_active_for("project", host)
        );
        assert!(!full.is_current());
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn equivalent_ceiling_and_physical_receipt_cannot_be_widened_by_restart_or_permission_toggle() {
        let (_scratch, profile, _root, _lease) = core_owner_fixture("equivalent-ceiling");
        let host = crate::core_capabilities();
        let toggle = |enabled| SettingsEdit::Permission {
            name: "change".into(),
            enabled,
        };
        Settings::edit(&profile, toggle(false)).unwrap();
        let before = Settings::load(&profile).unwrap();
        let selection = before.gemini_shared_selection("project", host).unwrap();
        assert!(!selection.capabilities().create);
        let stale = before.gemini_shared_selection("project", host).unwrap();
        let enable = |selection| SettingsEdit::GeminiShared {
            alias: "project".into(),
            chatgpt: true,
            host_ceiling: host,
            selection,
            desktop: false,
        };
        Settings::edit(&profile, enable(selection)).unwrap();
        let retained = Settings::load(&profile).unwrap();
        let old = retained.live_pairing_grant(&profile, host, &[]).unwrap();
        Settings::edit(&profile, toggle(true)).unwrap();
        let current = Settings::load(&profile).unwrap();
        assert!(!old.is_current());
        assert!(!current.gemini_equivalent_active_for("project", host));
        let caps = current.gemini_full_capabilities("project", host).unwrap();
        assert!(!changes_allowed(caps));
        assert_eq!(
            Settings::edit(&profile, enable(stale)),
            Err(SettingsError::GeminiEquivalentUnavailable)
        );
        let previous = fs::read(profile.join(SETTINGS_FILE)).unwrap();
        assert_eq!(
            Settings::edit(
                &profile,
                SettingsEdit::ShareQualified {
                    alias: "project".into(),
                    chatgpt: true,
                    gemini: "edit".into(),
                    host_ceiling: host,
                }
            ),
            Err(SettingsError::GeminiEquivalentUnavailable)
        );
        assert_eq!(fs::read(profile.join(SETTINGS_FILE)).unwrap(), previous);
        Settings::edit(
            &profile,
            enable(current.gemini_shared_selection("project", host).unwrap()),
        )
        .unwrap();
        assert!(
            Settings::load(&profile)
                .unwrap()
                .gemini_equivalent_active_for("project", host)
        );
        Settings::edit(
            &profile,
            SettingsEdit::Rename {
                alias: "project".into(),
                replacement: "renamed".into(),
            },
        )
        .unwrap();
        let renamed = Settings::load(&profile).unwrap();
        assert_eq!(renamed.approved_roots[0].gemini, "off");
        assert!(renamed.approved_roots[0].gemini_full_grant.is_none());
        assert!(!renamed.approved_roots[0].gemini_command);
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn equivalent_downgrade_never_infers_unsaved_search_permission() {
        let (_scratch, profile, _root, _lease) = core_owner_fixture("equivalent-search-ceiling");
        let host = crate::core_capabilities();
        let search = |enabled| SettingsEdit::Permission {
            name: "search".into(),
            enabled,
        };
        Settings::edit(&profile, search(false)).unwrap();
        let before = Settings::load(&profile).unwrap();
        let selection = before.gemini_shared_selection("project", host).unwrap();
        assert!(selection.capabilities().read && !selection.capabilities().search);
        let enable = |selection| SettingsEdit::GeminiShared {
            alias: "project".into(),
            chatgpt: true,
            host_ceiling: host,
            selection,
            desktop: false,
        };
        let downgrade = |mode: &str| SettingsEdit::ShareQualified {
            alias: "project".into(),
            chatgpt: true,
            gemini: mode.into(),
            host_ceiling: host,
        };
        Settings::edit(&profile, enable(selection)).unwrap();
        // Neither a current denial nor a later global enable may make old
        // no-search consent become a legacy Find grant.
        for enabled in [false, true] {
            Settings::edit(&profile, search(enabled)).unwrap();
            let current = Settings::load(&profile).unwrap();
            assert!(
                !current
                    .gemini_full_capabilities("project", host)
                    .unwrap()
                    .search
            );
            let snapshot = fs::read(profile.join(SETTINGS_FILE)).unwrap();
            for mode in ["read", "edit"] {
                assert_eq!(
                    Settings::edit(&profile, downgrade(mode)),
                    Err(SettingsError::GeminiEquivalentUnavailable)
                );
                assert_eq!(fs::read(profile.join(SETTINGS_FILE)).unwrap(), snapshot);
            }
        }
        let current = Settings::load(&profile).unwrap();
        let fresh = current.gemini_shared_selection("project", host).unwrap();
        assert!(fresh.capabilities().search);
        Settings::edit(&profile, enable(fresh)).unwrap();
        Settings::edit(&profile, downgrade("read")).unwrap();
        let reduced = Settings::load(&profile).unwrap();
        assert_eq!(reduced.approved_roots[0].gemini, "read");
        assert!(reduced.approved_roots[0].gemini_full_grant.is_none());
        assert!(!reduced.approved_roots[0].gemini_command);
    }

    #[test]
    fn missing_file_is_an_unconfigured_profile() {
        let scratch = Scratch::new("missing");
        assert_eq!(Settings::load(&scratch.0), Ok(Settings::default()));
    }

    #[test]
    fn valid_settings_parse_and_canonicalize_roots() {
        let scratch = Scratch::new("valid");
        let root = scratch.dir("root");
        scratch.dir("root/sub");
        let other = scratch.dir("root/other");
        let spelling = root.join("sub").join("..").join("other");
        let bytes = valid_json(&[("project", &spelling)], [true, false, true, false], true);
        let settings = Settings::parse(&bytes).unwrap();
        assert_eq!(
            settings.approved_roots,
            vec![ApprovedRoot {
                chatgpt: true,
                gemini: "off".into(),
                gemini_command: false,
                gemini_command_identity: None,
                gemini_full_grant: None,
                alias: "project".to_owned(),
                path: canonical(&other),
            }]
        );
        assert_eq!(
            settings.connections,
            ConnectionEnablement {
                gemini_gateway: true,
                tailscale: false,
                zrok2: true,
                openai_tunnel: false,
            }
        );
        assert!(settings.read_only);
        assert_eq!(
            settings.root_pairs(),
            vec![("project".to_owned(), canonical(&other))]
        );
    }

    #[test]
    fn malformed_duplicate_and_unknown_fields_are_refused() {
        let scratch = Scratch::new("shape");
        let root = scratch.dir("root");
        assert_eq!(Settings::parse(b"{"), Err(SettingsError::Malformed));
        assert_eq!(Settings::parse(b""), Err(SettingsError::Malformed));
        assert_eq!(
            Settings::parse(b"{\"version\":1,\"version\":1}"),
            Err(SettingsError::Malformed)
        );
        let valid =
            String::from_utf8(valid_json(&[("project", &root)], [false; 4], false)).unwrap();
        let unknown = valid.replace("\"read_only\":false", "\"read_only\":false,\"extra\":true");
        assert_eq!(
            Settings::parse(unknown.as_bytes()),
            Err(SettingsError::UnknownField)
        );
        let unknown_connection = valid.replace(
            "\"openai_tunnel\":false",
            "\"openai_tunnel\":false,\"cloudflared\":true",
        );
        assert_eq!(
            Settings::parse(unknown_connection.as_bytes()),
            Err(SettingsError::UnknownField)
        );
        let unknown_root = valid.replace(
            "\"alias\":\"project\"",
            "\"alias\":\"project\",\"enabled\":true",
        );
        assert_eq!(
            Settings::parse(unknown_root.as_bytes()),
            Err(SettingsError::UnknownField)
        );
        let secret_top = valid.replace(
            "\"read_only\":false",
            "\"read_only\":false,\"api_key\":\"sk-test\"",
        );
        assert_eq!(
            Settings::parse(secret_top.as_bytes()),
            Err(SettingsError::UnknownField)
        );
        let secret_connection = valid.replace(
            "\"openai_tunnel\":false",
            "\"openai_tunnel\":false,\"api_key\":\"sk-test\"",
        );
        assert_eq!(
            Settings::parse(secret_connection.as_bytes()),
            Err(SettingsError::UnknownField)
        );
        let missing = valid.replace(",\"read_only\":false", "");
        assert_eq!(
            Settings::parse(missing.as_bytes()),
            Err(SettingsError::InvalidValue)
        );
        let wrong_type = valid.replace("\"read_only\":false", "\"read_only\":\"no\"");
        assert_eq!(
            Settings::parse(wrong_type.as_bytes()),
            Err(SettingsError::InvalidValue)
        );
        let wrong_flag = valid.replace("\"tailscale\":false", "\"tailscale\":1");
        assert_eq!(
            Settings::parse(wrong_flag.as_bytes()),
            Err(SettingsError::InvalidValue)
        );
        let version = valid.replace("\"version\":1", "\"version\":2");
        assert_eq!(
            Settings::parse(version.as_bytes()),
            Err(SettingsError::InvalidValue)
        );
        let float_version = valid.replace("\"version\":1", "\"version\":1.0");
        assert_eq!(
            Settings::parse(float_version.as_bytes()),
            Err(SettingsError::InvalidValue)
        );
        let not_object = b"[]";
        assert_eq!(
            Settings::parse(not_object),
            Err(SettingsError::InvalidValue)
        );
    }

    #[test]
    fn invalid_roots_are_refused() {
        let scratch = Scratch::new("roots");
        let root = scratch.dir("root");
        let child = scratch.dir("root/child");
        let file = scratch.0.join("file.txt");
        fs::write(&file, b"x").unwrap();
        let too_many: Vec<PathBuf> = (0..=MAX_APPROVED_ROOTS)
            .map(|index| scratch.dir(&format!("many/{index}")))
            .collect();
        let too_many_roots: Vec<String> = too_many
            .iter()
            .enumerate()
            .map(|(index, path)| {
                format!(
                    "{{\"alias\":\"root{index}\",\"path\":{}}}",
                    serde_json::to_string(path.to_string_lossy().as_ref()).unwrap()
                )
            })
            .collect();
        let too_many_json = format!(
            "{{\"version\":1,\"approved_roots\":[{}],\"connections\":{{\"gemini_gateway\":false,\"tailscale\":false,\"zrok2\":false,\"openai_tunnel\":false}},\"read_only\":false}}",
            too_many_roots.join(",")
        );
        let cases: Vec<Vec<u8>> = vec![
            valid_json(
                &[("project", Path::new("relative/path"))],
                [false; 4],
                false,
            ),
            valid_json(
                &[("project", Path::new(r"\\server\share"))],
                [false; 4],
                false,
            ),
            valid_json(
                &[("project", Path::new("//server/share"))],
                [false; 4],
                false,
            ),
            valid_json(&[("project", Path::new("/"))], [false; 4], false),
            valid_json(
                &[("project", &scratch.0.join("missing"))],
                [false; 4],
                false,
            ),
            valid_json(&[("project", &file)], [false; 4], false),
            valid_json(&[("Bad Alias", &root)], [false; 4], false),
            valid_json(&[("skills", &root)], [false; 4], false),
            valid_json(
                &[("project", &root), ("project", &child)],
                [false; 4],
                false,
            ),
            valid_json(&[("project", &root), ("other", &root)], [false; 4], false),
            valid_json(&[("project", &root), ("other", &child)], [false; 4], false),
            valid_json(&[("project", &child), ("other", &root)], [false; 4], false),
            too_many_json.into_bytes(),
        ];
        for bytes in cases {
            assert_eq!(
                Settings::parse(&bytes),
                Err(SettingsError::InvalidRoot),
                "{}",
                String::from_utf8_lossy(&bytes)
            );
        }
        let long_path = format!("/{}", "a".repeat(MAX_ROOT_PATH_BYTES));
        let long = valid_json(&[("project", Path::new(&long_path))], [false; 4], false);
        assert_eq!(Settings::parse(&long), Err(SettingsError::InvalidRoot));
        let control = valid_json(&[("project", Path::new("/tmp/a\nb"))], [false; 4], false);
        assert_eq!(Settings::parse(&control), Err(SettingsError::InvalidRoot));
        #[cfg(windows)]
        {
            let drive_root = Path::new(r"C:\");
            let bytes = valid_json(&[("project", drive_root)], [false; 4], false);
            assert_eq!(Settings::parse(&bytes), Err(SettingsError::InvalidRoot));
        }
    }

    #[test]
    fn oversized_input_is_refused() {
        let bytes = vec![b' '; MAX_SETTINGS_BYTES + 1];
        assert_eq!(Settings::parse(&bytes), Err(SettingsError::TooLarge));
        let scratch = Scratch::new("oversized");
        fs::write(scratch.0.join(SETTINGS_FILE), &bytes).unwrap();
        assert_eq!(Settings::load(&scratch.0), Err(SettingsError::TooLarge));
    }

    #[test]
    fn unsafe_file_shapes_are_refused() {
        let scratch = Scratch::new("unsafe");
        fs::create_dir(scratch.0.join(SETTINGS_FILE)).unwrap();
        assert_eq!(Settings::load(&scratch.0), Err(SettingsError::Unsafe));
        #[cfg(unix)]
        {
            let target = scratch.0.join("target.json");
            fs::write(&target, valid_json(&[], [false; 4], false)).unwrap();
            let profile = scratch.dir("profile");
            std::os::unix::fs::symlink(&target, profile.join(SETTINGS_FILE)).unwrap();
            assert_eq!(Settings::load(&profile), Err(SettingsError::Unsafe));
        }
    }

    #[cfg(unix)]
    #[test]
    fn channel_config_requires_owner_only_mode() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new("mode");
        let profile = scratch.dir("profile");
        let path = profile.join(SETTINGS_FILE);
        let secrets = b"{\"version\":1,\"approved_roots\":[],\"connections\":{\"gemini_gateway\":false,\"tailscale\":false,\"zrok2\":false,\"openai_tunnel\":{\"enabled\":true,\"api_key\":\"sk-test\"}},\"read_only\":false}";
        fs::write(&path, secrets).unwrap();
        for mode in [0o644, 0o640, 0o604, 0o660, 0o601] {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(
                Settings::load(&profile),
                Err(SettingsError::InsecurePermissions),
                "mode {mode:o}"
            );
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(Settings::load(&profile).is_ok());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
        assert!(Settings::load(&profile).is_ok());

        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let plain = valid_json(&[], [false; 4], false);
        fs::write(&path, &plain).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Settings::load(&profile).is_ok());
    }

    #[test]
    fn connection_config_maps_enablement_flags() {
        let scratch = Scratch::new("connections");
        let root = scratch.dir("root");
        let disabled = Settings::parse(&valid_json(&[], [false; 4], false)).unwrap();
        let config = disabled.connection_config();
        assert!(config.gateway.is_none());
        assert!(config.tailscale.is_none());
        assert!(config.zrok.is_none());
        assert!(config.openai.is_none());
        assert_eq!(
            config.effective_enablement(),
            ConnectionEnablement::default()
        );

        let enabled =
            Settings::parse(&valid_json(&[("project", &root)], [true; 4], false)).unwrap();
        let config = enabled.connection_config();
        assert!(config.gateway.is_some());
        assert!(config.tailscale.is_none());
        assert!(config.zrok.is_none());
        assert!(config.openai.is_none());
        assert_eq!(
            config.effective_enablement(),
            ConnectionEnablement {
                gemini_gateway: true,
                tailscale: true,
                zrok2: true,
                openai_tunnel: true,
            }
        );
    }

    #[test]
    fn channel_objects_parse_and_redact_secrets() {
        let scratch = Scratch::new("channel-objects");
        let root = scratch.dir("root");
        let json = format!(
            "{{\"version\":1,\"approved_roots\":[{{\"alias\":\"project\",\"path\":{}}}],\"connections\":{{\"gemini_gateway\":true,\"tailscale\":{{\"enabled\":true,\"issuer\":\"https://node.fixture.ts.net/comgu\",\"selected_root\":\"comgu-root\",\"local_port\":43827,\"endpoint\":\"/var/run/tailscale/tailscaled.sock\"}},\"zrok2\":{{\"enabled\":true,\"api_base_url\":\"http://127.0.0.1:43829\",\"account_token\":\"zrok_test_token\",\"reserved_name\":\"tan-comgu-mcp\",\"surface\":\"gemini\",\"proof_base_url\":\"http://127.0.0.1:43829\",\"proof_path\":\"/.well-known/comgu-route-check/abcdefghijklmnopqrstuvwxyz012345\",\"proof_response\":\"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopq\"}},\"openai_tunnel\":{{\"enabled\":true,\"tunnel_id\":\"tunnel_0123456789abcdef0123456789abcdef\",\"api_key\":\"sk-test\",\"binary_path\":\"/opt/comgu/tunnel-client\",\"surface\":\"core\"}}}},\"read_only\":false}}",
            serde_json::to_string(root.to_string_lossy().as_ref()).unwrap()
        );
        let settings = Settings::parse(json.as_bytes()).unwrap();
        assert_eq!(
            settings.connections,
            ConnectionEnablement {
                gemini_gateway: true,
                tailscale: true,
                zrok2: true,
                openai_tunnel: true,
            }
        );
        assert_eq!(
            settings.connection_settings.tailscale.issuer.as_deref(),
            Some("https://node.fixture.ts.net/comgu")
        );
        assert_eq!(
            settings
                .connection_settings
                .tailscale
                .selected_root
                .as_deref(),
            Some("comgu-root")
        );
        assert_eq!(
            settings.connection_settings.tailscale.local_port,
            Some(43_827)
        );
        assert_eq!(
            settings.connection_settings.tailscale.endpoint.as_deref(),
            Some("/var/run/tailscale/tailscaled.sock")
        );
        assert_eq!(
            settings.connection_settings.zrok2.surface.as_deref(),
            Some("gemini")
        );
        assert_eq!(
            settings.connection_settings.zrok2.account_token.as_deref(),
            Some("zrok_test_token")
        );
        assert_eq!(
            settings
                .connection_settings
                .openai_tunnel
                .tunnel_id
                .as_deref(),
            Some("tunnel_0123456789abcdef0123456789abcdef")
        );
        assert_eq!(
            settings
                .connection_settings
                .openai_tunnel
                .api_key
                .as_deref(),
            Some("sk-test")
        );
        assert_eq!(
            settings
                .connection_settings
                .openai_tunnel
                .binary_path
                .as_deref(),
            Some("/opt/comgu/tunnel-client")
        );
        assert_eq!(
            settings
                .connection_settings
                .openai_tunnel
                .surface
                .as_deref(),
            Some("core")
        );

        let debug = format!("{settings:?}");
        for secret in [
            "sk-test",
            "tunnel_0123456789abcdef0123456789abcdef",
            "zrok_test_token",
            "/.well-known/comgu-route-check/abcdefghijklmnopqrstuvwxyz012345",
            "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopq",
            "node.fixture.ts.net",
            "/opt/comgu/tunnel-client",
        ] {
            assert!(!debug.contains(secret), "settings Debug leaked {secret}");
        }

        let empty = Settings::parse(
            b"{\"version\":1,\"approved_roots\":[],\"connections\":{\"gemini_gateway\":false,\"tailscale\":{\"enabled\":false,\"issuer\":\"\"},\"zrok2\":{\"enabled\":false,\"account_token\":\"\"},\"openai_tunnel\":{\"enabled\":false,\"api_key\":\"\"}},\"read_only\":false}",
        )
        .unwrap();
        assert!(empty.connection_settings.tailscale.issuer.is_none());
        assert!(empty.connection_settings.zrok2.account_token.is_none());
        assert!(empty.connection_settings.openai_tunnel.api_key.is_none());
        assert_eq!(empty.connections, ConnectionEnablement::default());
    }

    #[test]
    fn channel_objects_refuse_unknown_and_mistyped_fields() {
        let base = |connections: &str| {
            format!(
                "{{\"version\":1,\"approved_roots\":[],\"connections\":{connections},\"read_only\":false}}"
            )
        };
        let cases: Vec<(String, SettingsError)> = vec![
            (
                base(
                    "{\"gemini_gateway\":false,\"tailscale\":{\"enabled\":true,\"extra\":true},\"zrok2\":false,\"openai_tunnel\":false}",
                ),
                SettingsError::UnknownField,
            ),
            (
                base(
                    "{\"gemini_gateway\":false,\"tailscale\":{\"enabled\":true,\"issuer\":5},\"zrok2\":false,\"openai_tunnel\":false}",
                ),
                SettingsError::InvalidValue,
            ),
            (
                base(
                    "{\"gemini_gateway\":false,\"tailscale\":{\"issuer\":\"https://node.fixture.ts.net/comgu\"},\"zrok2\":false,\"openai_tunnel\":false}",
                ),
                SettingsError::InvalidValue,
            ),
            (
                base(
                    "{\"gemini_gateway\":false,\"tailscale\":{\"enabled\":\"yes\"},\"zrok2\":false,\"openai_tunnel\":false}",
                ),
                SettingsError::InvalidValue,
            ),
            (
                base(
                    "{\"gemini_gateway\":false,\"tailscale\":{\"enabled\":true,\"local_port\":-1},\"zrok2\":false,\"openai_tunnel\":false}",
                ),
                SettingsError::InvalidValue,
            ),
            (
                base(
                    "{\"gemini_gateway\":false,\"tailscale\":{\"enabled\":true,\"local_port\":1.5},\"zrok2\":false,\"openai_tunnel\":false}",
                ),
                SettingsError::InvalidValue,
            ),
            (
                base(
                    "{\"gemini_gateway\":false,\"tailscale\":false,\"zrok2\":{\"enabled\":true,\"account_token\":false},\"openai_tunnel\":false}",
                ),
                SettingsError::InvalidValue,
            ),
            (
                base(
                    "{\"gemini_gateway\":false,\"tailscale\":false,\"zrok2\":false,\"openai_tunnel\":{\"enabled\":true,\"api_key\":[]}}",
                ),
                SettingsError::InvalidValue,
            ),
            (
                base(
                    "{\"gemini_gateway\":{\"enabled\":true},\"tailscale\":false,\"zrok2\":false,\"openai_tunnel\":false}",
                ),
                SettingsError::InvalidValue,
            ),
            (
                base(
                    "{\"gemini_gateway\":false,\"tailscale\":[],\"zrok2\":false,\"openai_tunnel\":false}",
                ),
                SettingsError::InvalidValue,
            ),
        ];
        for (json, expected) in cases {
            assert_eq!(Settings::parse(json.as_bytes()), Err(expected), "{json}");
        }
    }
}
