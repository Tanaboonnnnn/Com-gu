//! ComGu 5 self-update core.
//!
//! Checks GitHub Releases for a newer `comgu5-x.y.z` release, selects the
//! platform installer asset, downloads it over HTTPS, verifies its SHA-256
//! against the release's `SHA256SUMS.txt`, and prepares the platform install
//! command. Nothing here installs without an explicit caller action.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const RELEASES_URL: &str =
    "https://api.github.com/repos/Tanaboonnnnn/Com-gu/releases?per_page=100";
pub const RELEASE_DOWNLOAD_PREFIX: &str =
    "https://github.com/Tanaboonnnnn/Com-gu/releases/download/";
pub const RELEASE_PAGE_PREFIX: &str = "https://github.com/Tanaboonnnnn/Com-gu/releases/";
pub const CHECKSUM_ASSET: &str = "SHA256SUMS.txt";
pub const WINDOWS_ASSET: &str = "ComGu5.msi";
pub const MAX_RELEASE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_CHECKSUM_BYTES: usize = 64 * 1024;
pub const MAX_INSTALLER_BYTES: u64 = 512 * 1024 * 1024;
pub const METADATA_TIMEOUT: Duration = Duration::from_secs(20);
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let major = parse_version_part(parts.next()?)?;
        let minor = parse_version_part(parts.next()?)?;
        let patch = parse_version_part(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }

    pub fn parse_tag(tag: &str) -> Option<Self> {
        Self::parse(tag.strip_prefix("comgu5-")?)
    }
}

fn parse_version_part(text: &str) -> Option<u64> {
    if text.is_empty() || text.len() > 6 || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if text.len() > 1 && text.starts_with('0') {
        return None;
    }
    text.parse().ok()
}

impl fmt::Display for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Windows,
    LinuxDeb,
}

impl Platform {
    pub fn current() -> Self {
        #[cfg(windows)]
        {
            Self::Windows
        }
        #[cfg(unix)]
        {
            Self::LinuxDeb
        }
    }

    pub fn asset_name(self, version: Version) -> String {
        match self {
            Self::Windows => WINDOWS_ASSET.to_owned(),
            Self::LinuxDeb => format!("comgu5_{version}_amd64.deb"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePhase {
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Installing,
    Installed,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UpdateStatus {
    pub state: UpdatePhase,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub message: Option<String>,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub release_url: Option<String>,
    pub asset_name: Option<String>,
    pub restart_required: bool,
}

impl UpdateStatus {
    fn base(current: Version, state: UpdatePhase) -> Self {
        Self {
            state,
            current_version: current.to_string(),
            latest_version: None,
            message: None,
            downloaded_bytes: 0,
            total_bytes: None,
            release_url: None,
            asset_name: None,
            restart_required: false,
        }
    }

    pub fn idle(current: Version) -> Self {
        Self::base(current, UpdatePhase::Idle)
    }

    pub fn checking(current: Version) -> Self {
        Self::base(current, UpdatePhase::Checking)
    }

    pub fn up_to_date(current: Version, latest: Version) -> Self {
        Self {
            latest_version: Some(latest.to_string()),
            ..Self::base(current, UpdatePhase::UpToDate)
        }
    }

    pub fn available(current: Version, offer: &ReleaseOffer) -> Self {
        Self {
            latest_version: Some(offer.version.to_string()),
            release_url: Some(offer.release_url.clone()),
            asset_name: Some(offer.asset_name.clone()),
            ..Self::base(current, UpdatePhase::Available)
        }
    }

    pub fn downloading(
        current: Version,
        offer: &ReleaseOffer,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    ) -> Self {
        Self {
            downloaded_bytes,
            total_bytes,
            ..Self::available(current, offer).with_state(UpdatePhase::Downloading)
        }
    }

    pub fn installing(current: Version, offer: &ReleaseOffer) -> Self {
        Self::available(current, offer).with_state(UpdatePhase::Installing)
    }

    pub fn installed(
        current: Version,
        offer: &ReleaseOffer,
        restart_required: bool,
        message: String,
    ) -> Self {
        Self {
            message: Some(message),
            restart_required,
            ..Self::available(current, offer).with_state(UpdatePhase::Installed)
        }
    }

    pub fn error(current: Version, message: String) -> Self {
        Self {
            message: Some(message),
            ..Self::base(current, UpdatePhase::Error)
        }
    }

    fn with_state(mut self, state: UpdatePhase) -> Self {
        self.state = state;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseOffer {
    pub tag: String,
    pub version: Version,
    pub release_url: String,
    pub asset_name: String,
    pub asset_url: String,
    pub checksum_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckOutcome {
    UpToDate { latest: Version },
    Available(ReleaseOffer),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
    NoRelease,
    InvalidRelease,
    InvalidChecksums,
    MissingChecksum,
    Network,
    HttpStatus(u16),
    TooLarge,
    Staging,
    ChecksumMismatch,
    NotAvailable,
    Busy,
    InstallFailed(i32),
    Cancelled,
    ElevationUnavailable,
    InstallerUnavailable,
}

impl fmt::Display for UpdateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRelease => formatter.write_str("No ComGu 5 release was found on GitHub."),
            Self::InvalidRelease => {
                formatter.write_str("GitHub returned invalid release metadata.")
            }
            Self::InvalidChecksums => {
                formatter.write_str("The release checksum manifest is invalid.")
            }
            Self::MissingChecksum => formatter
                .write_str("The release checksum manifest has no entry for this installer."),
            Self::Network => {
                formatter.write_str("Could not reach GitHub. Check your connection and try again.")
            }
            Self::HttpStatus(403 | 429) => {
                formatter.write_str("GitHub update check rate limit reached. Try again later.")
            }
            Self::HttpStatus(404) => {
                formatter.write_str("No accessible ComGu 5 release was found.")
            }
            Self::HttpStatus(code) => write!(formatter, "GitHub returned HTTP {code}."),
            Self::TooLarge => formatter.write_str("The update download exceeded the size limit."),
            Self::Staging => formatter.write_str("Could not stage the update on disk."),
            Self::ChecksumMismatch => {
                formatter.write_str("The downloaded update failed SHA-256 verification.")
            }
            Self::NotAvailable => formatter.write_str("Check for an update first."),
            Self::Busy => formatter.write_str("An update is already in progress."),
            Self::InstallFailed(code) => {
                write!(formatter, "The installer exited with code {code}.")
            }
            Self::Cancelled => formatter.write_str("The installer was cancelled."),
            Self::ElevationUnavailable => {
                formatter.write_str("Administrator approval is required to install the update.")
            }
            Self::InstallerUnavailable => formatter.write_str("Could not start the installer."),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportError {
    Network,
    Status(u16),
    TooLarge,
    Aborted,
}

pub trait Transport {
    fn get_bytes(&self, url: &str, limit: usize) -> Result<Vec<u8>, TransportError>;
    fn download(
        &self,
        url: &str,
        limit: u64,
        sink: &mut dyn FnMut(&[u8]) -> Result<(), ()>,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), TransportError>;
}

pub struct UreqTransport {
    agent: ureq::Agent,
}

impl UreqTransport {
    pub fn new() -> Self {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let config = ureq::Agent::config_builder()
            .https_only(true)
            .http_status_as_error(false)
            .max_redirects(5)
            .max_response_header_size(64 * 1024)
            .timeout_global(Some(DOWNLOAD_TIMEOUT))
            .timeout_connect(Some(METADATA_TIMEOUT))
            .user_agent("ComGu-Updater")
            .build();
        Self {
            agent: config.new_agent(),
        }
    }

    fn request(
        &self,
        url: &str,
        accept: Option<&str>,
        timeout: Duration,
    ) -> Result<ureq::http::Response<ureq::Body>, TransportError> {
        let mut builder = self
            .agent
            .get(url)
            .config()
            .timeout_global(Some(timeout))
            .build();
        if let Some(accept) = accept {
            builder = builder.header("Accept", accept);
        }
        let response = builder.call().map_err(|_| TransportError::Network)?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(TransportError::Status(status));
        }
        Ok(response)
    }
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl Transport for UreqTransport {
    fn get_bytes(&self, url: &str, limit: usize) -> Result<Vec<u8>, TransportError> {
        let mut response =
            self.request(url, Some("application/vnd.github+json"), METADATA_TIMEOUT)?;
        if let Some(length) = response.body().content_length() {
            if length > limit as u64 {
                return Err(TransportError::TooLarge);
            }
        }
        let mut body = Vec::new();
        let mut reader = response.body_mut().as_reader();
        let mut chunk = [0_u8; 16 * 1024];
        loop {
            let read = reader
                .read(&mut chunk)
                .map_err(|_| TransportError::Network)?;
            if read == 0 {
                break;
            }
            if body.len() + read > limit {
                return Err(TransportError::TooLarge);
            }
            body.extend_from_slice(&chunk[..read]);
        }
        Ok(body)
    }

    fn download(
        &self,
        url: &str,
        limit: u64,
        sink: &mut dyn FnMut(&[u8]) -> Result<(), ()>,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), TransportError> {
        let mut response = self.request(url, None, DOWNLOAD_TIMEOUT)?;
        let total = response.body().content_length();
        if let Some(length) = total {
            if length > limit {
                return Err(TransportError::TooLarge);
            }
        }
        let mut reader = response.body_mut().as_reader();
        let mut chunk = [0_u8; 64 * 1024];
        let mut downloaded = 0_u64;
        progress(0, total);
        loop {
            let read = reader
                .read(&mut chunk)
                .map_err(|_| TransportError::Network)?;
            if read == 0 {
                break;
            }
            downloaded += read as u64;
            if downloaded > limit {
                return Err(TransportError::TooLarge);
            }
            sink(&chunk[..read]).map_err(|()| TransportError::Aborted)?;
            progress(downloaded, total);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct ReleaseJson {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<AssetJson>,
}

#[derive(Deserialize)]
struct AssetJson {
    name: String,
    browser_download_url: String,
}

pub fn select_release(
    json: &str,
    current: Version,
    platform: Platform,
) -> Result<CheckOutcome, UpdateError> {
    let releases: Vec<ReleaseJson> =
        serde_json::from_str(json).map_err(|_| UpdateError::InvalidRelease)?;
    let mut latest: Option<(Version, ReleaseJson)> = None;
    for release in releases {
        if release.draft || release.prerelease {
            continue;
        }
        let Some(version) = Version::parse_tag(&release.tag_name) else {
            continue;
        };
        if latest.as_ref().is_none_or(|(best, _)| version > *best) {
            latest = Some((version, release));
        }
    }
    let Some((version, release)) = latest else {
        return Err(UpdateError::NoRelease);
    };
    if version <= current {
        return Ok(CheckOutcome::UpToDate { latest: version });
    }
    if !release.html_url.starts_with(RELEASE_PAGE_PREFIX)
        || release.html_url.len() > 256
        || release
            .html_url
            .bytes()
            .any(|byte| byte < 0x20 || byte == 0x7f)
    {
        return Err(UpdateError::InvalidRelease);
    }
    let asset_name = platform.asset_name(version);
    let asset = exact_asset(&release.assets, &asset_name, &release.tag_name)?;
    let checksum = exact_asset(&release.assets, CHECKSUM_ASSET, &release.tag_name)?;
    Ok(CheckOutcome::Available(ReleaseOffer {
        tag: release.tag_name,
        version,
        release_url: release.html_url,
        asset_name,
        asset_url: asset.browser_download_url.clone(),
        checksum_url: checksum.browser_download_url.clone(),
    }))
}

fn exact_asset<'a>(
    assets: &'a [AssetJson],
    name: &str,
    tag: &str,
) -> Result<&'a AssetJson, UpdateError> {
    let mut matches = assets.iter().filter(|asset| asset.name == name);
    let Some(asset) = matches.next() else {
        return Err(UpdateError::InvalidRelease);
    };
    if matches.next().is_some() {
        return Err(UpdateError::InvalidRelease);
    }
    let expected = format!("{RELEASE_DOWNLOAD_PREFIX}{tag}/{name}");
    if asset.browser_download_url != expected {
        return Err(UpdateError::InvalidRelease);
    }
    Ok(asset)
}

pub fn checksum_for(text: &str, asset_name: &str) -> Result<String, UpdateError> {
    let mut found: Option<String> = None;
    for line in text.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        let (hash, rest) = line.split_once(' ').ok_or(UpdateError::InvalidChecksums)?;
        let name = rest
            .strip_prefix(' ')
            .or_else(|| rest.strip_prefix('*'))
            .ok_or(UpdateError::InvalidChecksums)?;
        if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) || name.is_empty()
        {
            return Err(UpdateError::InvalidChecksums);
        }
        if name == asset_name {
            if found.is_some() {
                return Err(UpdateError::InvalidChecksums);
            }
            found = Some(hash.to_ascii_lowercase());
        }
    }
    found.ok_or(UpdateError::MissingChecksum)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex(&hasher.finalize())
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedInstaller {
    pub path: PathBuf,
    pub sha256: String,
}

pub fn download_and_verify(
    transport: &dyn Transport,
    offer: &ReleaseOffer,
    staging_root: &Path,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<StagedInstaller, UpdateError> {
    let checksum_bytes = transport
        .get_bytes(&offer.checksum_url, MAX_CHECKSUM_BYTES)
        .map_err(map_transport)?;
    let checksum_text =
        std::str::from_utf8(&checksum_bytes).map_err(|_| UpdateError::InvalidChecksums)?;
    let expected = checksum_for(checksum_text, &offer.asset_name)?;
    let directory = staging_root.join(format!("v{}", offer.version));
    fs::create_dir_all(&directory).map_err(|_| UpdateError::Staging)?;
    let path = directory.join(&offer.asset_name);
    if path.exists() {
        fs::remove_file(&path).map_err(|_| UpdateError::Staging)?;
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|_| UpdateError::Staging)?;
    let mut hasher = Sha256::new();
    let mut write_failed = false;
    let result = transport.download(
        &offer.asset_url,
        MAX_INSTALLER_BYTES,
        &mut |chunk| {
            hasher.update(chunk);
            if file.write_all(chunk).is_err() {
                write_failed = true;
                return Err(());
            }
            Ok(())
        },
        progress,
    );
    drop(file);
    if write_failed {
        let _ = fs::remove_file(&path);
        return Err(UpdateError::Staging);
    }
    if let Err(error) = result {
        let _ = fs::remove_file(&path);
        return Err(map_transport(error));
    }
    let actual = hex(&hasher.finalize());
    if actual != expected {
        let _ = fs::remove_file(&path);
        return Err(UpdateError::ChecksumMismatch);
    }
    Ok(StagedInstaller {
        path,
        sha256: actual,
    })
}

fn map_transport(error: TransportError) -> UpdateError {
    match error {
        TransportError::Network => UpdateError::Network,
        TransportError::Status(code) => UpdateError::HttpStatus(code),
        TransportError::TooLarge => UpdateError::TooLarge,
        TransportError::Aborted => UpdateError::Staging,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallCommand {
    pub program: String,
    pub args: Vec<String>,
}

#[cfg(windows)]
pub fn install_command(installer: &Path) -> InstallCommand {
    let program = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .map(|root| root.join("System32").join("msiexec.exe"))
        .filter(|path| path.is_file())
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|| "msiexec.exe".to_owned());
    InstallCommand {
        program,
        args: vec![
            "/i".to_owned(),
            installer.as_os_str().to_string_lossy().into_owned(),
            "/qn".to_owned(),
            "/norestart".to_owned(),
        ],
    }
}

#[cfg(unix)]
pub fn install_command(installer: &Path) -> InstallCommand {
    InstallCommand {
        program: "pkexec".to_owned(),
        args: vec![
            "dpkg".to_owned(),
            "-i".to_owned(),
            installer.as_os_str().to_string_lossy().into_owned(),
        ],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallOutcome {
    Installed {
        restart_required: bool,
        reboot_required: bool,
    },
    Cancelled,
    Busy,
    Failed(i32),
}

#[cfg(windows)]
pub fn interpret_exit(code: i32) -> InstallOutcome {
    match code {
        0 => InstallOutcome::Installed {
            restart_required: true,
            reboot_required: false,
        },
        3010 => InstallOutcome::Installed {
            restart_required: true,
            reboot_required: true,
        },
        1602 => InstallOutcome::Cancelled,
        1618 => InstallOutcome::Busy,
        other => InstallOutcome::Failed(other),
    }
}

#[cfg(unix)]
pub fn interpret_exit(code: i32) -> InstallOutcome {
    match code {
        0 => InstallOutcome::Installed {
            restart_required: true,
            reboot_required: false,
        },
        126 => InstallOutcome::Cancelled,
        127 => InstallOutcome::Failed(code),
        other => InstallOutcome::Failed(other),
    }
}

#[cfg(windows)]
pub fn spawn_failure() -> UpdateError {
    UpdateError::InstallerUnavailable
}

#[cfg(unix)]
pub fn spawn_failure() -> UpdateError {
    UpdateError::ElevationUnavailable
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const CODE: &str = "{AFE249E0-A551-445A-8EF2-FF5C097B4342}";

    fn release_json(tag: &str, assets: &[(&str, &str)], draft: bool, prerelease: bool) -> String {
        let assets: Vec<String> = assets
            .iter()
            .map(|(name, url)| {
                format!("{{\"name\":\"{name}\",\"browser_download_url\":\"{url}\"}}")
            })
            .collect();
        format!(
            "{{\"tag_name\":\"{tag}\",\"html_url\":\"https://github.com/Tanaboonnnnn/Com-gu/releases/tag/{tag}\",\"draft\":{draft},\"prerelease\":{prerelease},\"assets\":[{}]}}",
            assets.join(",")
        )
    }

    fn asset_url(tag: &str, name: &str) -> String {
        format!("{RELEASE_DOWNLOAD_PREFIX}{tag}/{name}")
    }

    fn comgu5_release(version: &str) -> String {
        let tag = format!("comgu5-{version}");
        let msi = asset_url(&tag, WINDOWS_ASSET);
        let deb_name = format!("comgu5_{version}_amd64.deb");
        let deb = asset_url(&tag, &deb_name);
        let sums = asset_url(&tag, CHECKSUM_ASSET);
        release_json(
            &tag,
            &[
                (WINDOWS_ASSET, &msi),
                (&deb_name, &deb),
                (CHECKSUM_ASSET, &sums),
            ],
            false,
            false,
        )
    }

    #[test]
    fn version_parses_strict_semver_and_tags() {
        assert_eq!(
            Version::parse("5.0.1"),
            Some(Version {
                major: 5,
                minor: 0,
                patch: 1
            })
        );
        assert_eq!(Version::parse_tag("comgu5-5.0.1"), Version::parse("5.0.1"));
        for bad in [
            "",
            "5",
            "5.0",
            "5.0.1.2",
            "v5.0.1",
            "05.0.1",
            "5.0.01",
            "5.0.x",
            "5.0.1-rc1",
            " 5.0.1",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert_eq!(Version::parse_tag("v4.1.7"), None);
        assert_eq!(Version::parse_tag("comgu5-5.0.1-draft"), None);
        assert_eq!(Version::parse_tag("comgu5-5.0.1"), Version::parse("5.0.1"));
        assert!(Version::parse("5.0.1").unwrap() > Version::parse("5.0.0").unwrap());
        assert!(Version::parse("5.0.2").unwrap() > Version::parse("5.0.1").unwrap());
        assert!(Version::parse("5.0.3").unwrap() > Version::parse("5.0.2").unwrap());
        assert!(Version::parse("5.0.4").unwrap() > Version::parse("5.0.3").unwrap());
        assert!(Version::parse("5.10.0").unwrap() > Version::parse("5.9.9").unwrap());
        assert_eq!(Version::parse("5.0.1").unwrap().to_string(), "5.0.1");
    }

    #[test]
    fn platform_asset_names_match_release_assets() {
        let version = Version::parse("5.0.1").unwrap();
        assert_eq!(Platform::Windows.asset_name(version), "ComGu5.msi");
        assert_eq!(
            Platform::LinuxDeb.asset_name(version),
            "comgu5_5.0.1_amd64.deb"
        );
    }

    #[test]
    fn selects_newer_comgu5_release_and_ignores_v4_drafts_and_prereleases() {
        let json = format!(
            "[{}, {}, {}, {}, {}]",
            release_json("v4.1.7", &[], false, false),
            comgu5_release("5.0.0"),
            release_json("comgu5-5.0.2", &[], true, false),
            release_json("comgu5-5.0.3", &[], false, true),
            comgu5_release("5.0.1"),
        );
        let current = Version::parse("5.0.0").unwrap();
        let outcome = select_release(&json, current, Platform::Windows).unwrap();
        let CheckOutcome::Available(offer) = outcome else {
            panic!("expected an available update");
        };
        assert_eq!(offer.version, Version::parse("5.0.1").unwrap());
        assert_eq!(offer.tag, "comgu5-5.0.1");
        assert_eq!(offer.asset_name, "ComGu5.msi");
        assert_eq!(offer.asset_url, asset_url("comgu5-5.0.1", "ComGu5.msi"));
        assert_eq!(
            offer.checksum_url,
            asset_url("comgu5-5.0.1", "SHA256SUMS.txt")
        );
        assert_eq!(
            offer.release_url,
            "https://github.com/Tanaboonnnnn/Com-gu/releases/tag/comgu5-5.0.1"
        );
        let linux = select_release(&json, current, Platform::LinuxDeb).unwrap();
        let CheckOutcome::Available(offer) = linux else {
            panic!("expected an available linux update");
        };
        assert_eq!(offer.asset_name, "comgu5_5.0.1_amd64.deb");
        assert_eq!(
            offer.asset_url,
            asset_url("comgu5-5.0.1", "comgu5_5.0.1_amd64.deb")
        );
    }

    #[test]
    fn reports_up_to_date_when_latest_is_not_newer() {
        let json = format!("[{}, {}]", comgu5_release("5.0.0"), comgu5_release("5.0.1"));
        let current = Version::parse("5.0.1").unwrap();
        assert_eq!(
            select_release(&json, current, Platform::Windows).unwrap(),
            CheckOutcome::UpToDate {
                latest: Version::parse("5.0.1").unwrap()
            }
        );
        let newer = Version::parse("5.0.2").unwrap();
        assert_eq!(
            select_release(&json, newer, Platform::Windows).unwrap(),
            CheckOutcome::UpToDate {
                latest: Version::parse("5.0.1").unwrap()
            }
        );
    }

    #[test]
    fn refuses_missing_duplicate_or_foreign_assets_and_bad_metadata() {
        let current = Version::parse("5.0.0").unwrap();
        assert_eq!(
            select_release("[]", current, Platform::Windows),
            Err(UpdateError::NoRelease)
        );
        let v4_only = format!("[{}]", release_json("v4.1.7", &[], false, false));
        assert_eq!(
            select_release(&v4_only, current, Platform::Windows),
            Err(UpdateError::NoRelease)
        );
        assert_eq!(
            select_release("not json", current, Platform::Windows),
            Err(UpdateError::InvalidRelease)
        );
        let tag = "comgu5-5.0.1";
        let msi = asset_url(tag, WINDOWS_ASSET);
        let sums = asset_url(tag, CHECKSUM_ASSET);
        let missing_checksum = release_json(tag, &[(WINDOWS_ASSET, &msi)], false, false);
        assert_eq!(
            select_release(&missing_checksum, current, Platform::Windows),
            Err(UpdateError::InvalidRelease)
        );
        let missing_msi = release_json(tag, &[(CHECKSUM_ASSET, &sums)], false, false);
        assert_eq!(
            select_release(&missing_msi, current, Platform::Windows),
            Err(UpdateError::InvalidRelease)
        );
        let duplicate = release_json(
            tag,
            &[
                (WINDOWS_ASSET, &msi),
                (WINDOWS_ASSET, &msi),
                (CHECKSUM_ASSET, &sums),
            ],
            false,
            false,
        );
        assert_eq!(
            select_release(&duplicate, current, Platform::Windows),
            Err(UpdateError::InvalidRelease)
        );
        let foreign = release_json(
            tag,
            &[
                (WINDOWS_ASSET, "https://evil.example/ComGu5.msi"),
                (CHECKSUM_ASSET, &sums),
            ],
            false,
            false,
        );
        assert_eq!(
            select_release(&foreign, current, Platform::Windows),
            Err(UpdateError::InvalidRelease)
        );
        let wrong_tag = release_json(
            tag,
            &[
                (WINDOWS_ASSET, &asset_url("comgu5-5.0.0", WINDOWS_ASSET)),
                (CHECKSUM_ASSET, &sums),
            ],
            false,
            false,
        );
        assert_eq!(
            select_release(&wrong_tag, current, Platform::Windows),
            Err(UpdateError::InvalidRelease)
        );
        let bad_page = format!(
            "{{\"tag_name\":\"{tag}\",\"html_url\":\"https://evil.example/release\",\"assets\":[{{\"name\":\"{WINDOWS_ASSET}\",\"browser_download_url\":\"{msi}\"}},{{\"name\":\"{CHECKSUM_ASSET}\",\"browser_download_url\":\"{sums}\"}}]}}"
        );
        assert_eq!(
            select_release(&bad_page, current, Platform::Windows),
            Err(UpdateError::InvalidRelease)
        );
        let linux_missing = release_json(
            tag,
            &[(WINDOWS_ASSET, &msi), (CHECKSUM_ASSET, &sums)],
            false,
            false,
        );
        assert_eq!(
            select_release(&linux_missing, current, Platform::LinuxDeb),
            Err(UpdateError::InvalidRelease)
        );
        let _ = CODE;
    }

    #[test]
    fn checksum_manifest_requires_one_exact_entry() {
        let hash = "9e5d32a229edbcda5e1bc3b39eb9c23c8acb23ed299c11475bd30d9738df1f6a";
        let other = "0d7d1c2ad131671c85e143bae0e7ca05d51eb6d5ec0535180236a67d535504a2";
        let text = format!("{hash}  ComGu5.msi\n{other}  comgu5_5.0.0_amd64.deb\n");
        assert_eq!(checksum_for(&text, "ComGu5.msi").unwrap(), hash);
        assert_eq!(
            checksum_for(&text, "comgu5_5.0.0_amd64.deb").unwrap(),
            other
        );
        assert_eq!(
            checksum_for(&text, "comgu5_5.0.1_amd64.deb"),
            Err(UpdateError::MissingChecksum)
        );
        let upper = format!("{}  ComGu5.msi\n", hash.to_uppercase());
        assert_eq!(checksum_for(&upper, "ComGu5.msi").unwrap(), hash);
        let binary = format!("{hash} *ComGu5.msi\n");
        assert_eq!(checksum_for(&binary, "ComGu5.msi").unwrap(), hash);
        let duplicate = format!("{hash}  ComGu5.msi\n{other}  ComGu5.msi\n");
        assert_eq!(
            checksum_for(&duplicate, "ComGu5.msi"),
            Err(UpdateError::InvalidChecksums)
        );
        for bad in [
            format!("{hash} ComGu5.msi\n"),
            format!("{}  ComGu5.msi\n", &hash[..63]),
            format!("{}  ComGu5.msi\n", "z".repeat(64)),
            format!("{hash}  \n"),
            format!("{hash}  ComGu5.msi\nnot-a-checksum\n"),
        ] {
            assert_eq!(
                checksum_for(&bad, "ComGu5.msi"),
                Err(UpdateError::InvalidChecksums),
                "{bad}"
            );
        }
    }

    #[test]
    fn sha256_matches_known_vectors() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    type MockResponses = RefCell<Vec<(String, Result<Vec<u8>, TransportError>)>>;

    struct MockTransport {
        responses: MockResponses,
        downloads: RefCell<Vec<(String, Vec<u8>)>>,
    }

    impl MockTransport {
        fn new() -> Self {
            Self {
                responses: RefCell::new(Vec::new()),
                downloads: RefCell::new(Vec::new()),
            }
        }
    }

    impl Transport for MockTransport {
        fn get_bytes(&self, url: &str, limit: usize) -> Result<Vec<u8>, TransportError> {
            let mut responses = self.responses.borrow_mut();
            let index = responses
                .iter()
                .position(|(candidate, _)| candidate == url)
                .ok_or(TransportError::Network)?;
            let (_, body) = responses.remove(index);
            let body = body?;
            if body.len() > limit {
                return Err(TransportError::TooLarge);
            }
            Ok(body)
        }

        fn download(
            &self,
            url: &str,
            limit: u64,
            sink: &mut dyn FnMut(&[u8]) -> Result<(), ()>,
            progress: &mut dyn FnMut(u64, Option<u64>),
        ) -> Result<(), TransportError> {
            let body = self
                .downloads
                .borrow()
                .iter()
                .find(|(candidate, _)| candidate == url)
                .map(|(_, body)| body.clone())
                .ok_or(TransportError::Network)?;
            if body.len() as u64 > limit {
                return Err(TransportError::TooLarge);
            }
            progress(0, Some(body.len() as u64));
            let mut sent = 0_u64;
            for chunk in body.chunks(7) {
                sink(chunk).map_err(|()| TransportError::Aborted)?;
                sent += chunk.len() as u64;
                progress(sent, Some(body.len() as u64));
            }
            Ok(())
        }
    }

    fn offer() -> ReleaseOffer {
        ReleaseOffer {
            tag: "comgu5-5.0.1".to_owned(),
            version: Version::parse("5.0.1").unwrap(),
            release_url: "https://github.com/Tanaboonnnnn/Com-gu/releases/tag/comgu5-5.0.1"
                .to_owned(),
            asset_name: "ComGu5.msi".to_owned(),
            asset_url: asset_url("comgu5-5.0.1", "ComGu5.msi"),
            checksum_url: asset_url("comgu5-5.0.1", "SHA256SUMS.txt"),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("comgu-updater-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn downloads_verifies_and_stages_the_installer() {
        let payload = b"MZ installer bytes".to_vec();
        let digest = sha256_hex(&payload);
        let transport = MockTransport::new();
        transport.responses.borrow_mut().push((
            offer().checksum_url.clone(),
            Ok(format!("{digest}  ComGu5.msi\n").into_bytes()),
        ));
        transport
            .downloads
            .borrow_mut()
            .push((offer().asset_url.clone(), payload.clone()));
        let root = scratch("ok");
        let mut progress = Vec::new();
        let staged = download_and_verify(&transport, &offer(), &root, &mut |downloaded, total| {
            progress.push((downloaded, total));
        })
        .unwrap();
        assert_eq!(staged.sha256, digest);
        assert_eq!(staged.path, root.join("v5.0.1").join("ComGu5.msi"));
        assert_eq!(fs::read(&staged.path).unwrap(), payload);
        assert_eq!(progress.first(), Some(&(0, Some(payload.len() as u64))));
        assert_eq!(
            progress.last(),
            Some(&(payload.len() as u64, Some(payload.len() as u64)))
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_checksum_mismatch_and_removes_the_staged_file() {
        let payload = b"tampered".to_vec();
        let transport = MockTransport::new();
        transport.responses.borrow_mut().push((
            offer().checksum_url.clone(),
            Ok(format!("{}  ComGu5.msi\n", "a".repeat(64)).into_bytes()),
        ));
        transport
            .downloads
            .borrow_mut()
            .push((offer().asset_url.clone(), payload));
        let root = scratch("mismatch");
        let result = download_and_verify(&transport, &offer(), &root, &mut |_, _| {});
        assert_eq!(result, Err(UpdateError::ChecksumMismatch));
        assert!(!root.join("v5.0.1").join("ComGu5.msi").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_missing_checksum_entry_and_transport_failures() {
        let transport = MockTransport::new();
        transport.responses.borrow_mut().push((
            offer().checksum_url.clone(),
            Ok(format!("{}  other.msi\n", "a".repeat(64)).into_bytes()),
        ));
        let root = scratch("missing");
        assert_eq!(
            download_and_verify(&transport, &offer(), &root, &mut |_, _| {}),
            Err(UpdateError::MissingChecksum)
        );
        let transport = MockTransport::new();
        transport.responses.borrow_mut().push((
            offer().checksum_url.clone(),
            Err(TransportError::Status(404)),
        ));
        assert_eq!(
            download_and_verify(&transport, &offer(), &root, &mut |_, _| {}),
            Err(UpdateError::HttpStatus(404))
        );
        let transport = MockTransport::new();
        let digest = sha256_hex(b"x");
        transport.responses.borrow_mut().push((
            offer().checksum_url.clone(),
            Ok(format!("{digest}  ComGu5.msi\n").into_bytes()),
        ));
        transport
            .downloads
            .borrow_mut()
            .push((offer().asset_url.clone(), b"x".to_vec()));
        let transport = MockTransport {
            responses: RefCell::new(transport.responses.into_inner()),
            downloads: RefCell::new(Vec::new()),
        };
        assert_eq!(
            download_and_verify(&transport, &offer(), &root, &mut |_, _| {}),
            Err(UpdateError::Network)
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn status_serializes_the_ui_contract() {
        let current = Version::parse("5.0.0").unwrap();
        let offer = offer();
        let idle = serde_json::to_value(UpdateStatus::idle(current)).unwrap();
        assert_eq!(idle["state"], "idle");
        assert_eq!(idle["current_version"], "5.0.0");
        assert_eq!(idle["latest_version"], serde_json::Value::Null);
        assert_eq!(idle["downloaded_bytes"], 0);
        assert_eq!(idle["restart_required"], false);
        let available = serde_json::to_value(UpdateStatus::available(current, &offer)).unwrap();
        assert_eq!(available["state"], "available");
        assert_eq!(available["latest_version"], "5.0.1");
        assert_eq!(available["asset_name"], "ComGu5.msi");
        assert_eq!(
            available["release_url"],
            "https://github.com/Tanaboonnnnn/Com-gu/releases/tag/comgu5-5.0.1"
        );
        let downloading =
            serde_json::to_value(UpdateStatus::downloading(current, &offer, 10, Some(20))).unwrap();
        assert_eq!(downloading["state"], "downloading");
        assert_eq!(downloading["downloaded_bytes"], 10);
        assert_eq!(downloading["total_bytes"], 20);
        let installed = serde_json::to_value(UpdateStatus::installed(
            current,
            &offer,
            true,
            "Restart ComGu to use 5.0.1.".to_owned(),
        ))
        .unwrap();
        assert_eq!(installed["state"], "installed");
        assert_eq!(installed["restart_required"], true);
        assert_eq!(installed["message"], "Restart ComGu to use 5.0.1.");
        let error = serde_json::to_value(UpdateStatus::error(
            current,
            UpdateError::Network.to_string(),
        ))
        .unwrap();
        assert_eq!(error["state"], "error");
        assert_eq!(
            error["message"],
            "Could not reach GitHub. Check your connection and try again."
        );
        for (phase, name) in [
            (UpdatePhase::Idle, "idle"),
            (UpdatePhase::Checking, "checking"),
            (UpdatePhase::UpToDate, "up_to_date"),
            (UpdatePhase::Available, "available"),
            (UpdatePhase::Downloading, "downloading"),
            (UpdatePhase::Installing, "installing"),
            (UpdatePhase::Installed, "installed"),
            (UpdatePhase::Error, "error"),
        ] {
            assert_eq!(serde_json::to_value(phase).unwrap(), name);
        }
    }

    #[test]
    fn install_command_and_exit_codes_match_the_platform() {
        let installer = Path::new("/tmp/comgu5-updates/v5.0.1/ComGu5.msi");
        let command = install_command(installer);
        #[cfg(windows)]
        {
            assert!(
                command
                    .program
                    .to_ascii_lowercase()
                    .ends_with("msiexec.exe")
            );
            assert_eq!(command.args[0], "/i");
            assert_eq!(command.args[1], installer.to_string_lossy());
            assert_eq!(command.args[2], "/qn");
            assert_eq!(command.args[3], "/norestart");
            assert_eq!(
                interpret_exit(0),
                InstallOutcome::Installed {
                    restart_required: true,
                    reboot_required: false
                }
            );
            assert_eq!(
                interpret_exit(3010),
                InstallOutcome::Installed {
                    restart_required: true,
                    reboot_required: true
                }
            );
            assert_eq!(interpret_exit(1602), InstallOutcome::Cancelled);
            assert_eq!(interpret_exit(1618), InstallOutcome::Busy);
            assert_eq!(interpret_exit(1603), InstallOutcome::Failed(1603));
        }
        #[cfg(unix)]
        {
            assert_eq!(command.program, "pkexec");
            assert_eq!(command.args[0], "dpkg");
            assert_eq!(command.args[1], "-i");
            assert_eq!(command.args[2], installer.to_string_lossy());
            assert_eq!(
                interpret_exit(0),
                InstallOutcome::Installed {
                    restart_required: true,
                    reboot_required: false
                }
            );
            assert_eq!(interpret_exit(126), InstallOutcome::Cancelled);
            assert_eq!(interpret_exit(1), InstallOutcome::Failed(1));
        }
    }

    #[test]
    fn error_messages_are_bounded_and_actionable() {
        assert_eq!(
            UpdateError::HttpStatus(429).to_string(),
            "GitHub update check rate limit reached. Try again later."
        );
        assert_eq!(
            UpdateError::HttpStatus(403).to_string(),
            "GitHub update check rate limit reached. Try again later."
        );
        assert_eq!(
            UpdateError::HttpStatus(404).to_string(),
            "No accessible ComGu 5 release was found."
        );
        assert_eq!(
            UpdateError::HttpStatus(500).to_string(),
            "GitHub returned HTTP 500."
        );
        assert_eq!(
            UpdateError::ChecksumMismatch.to_string(),
            "The downloaded update failed SHA-256 verification."
        );
        assert_eq!(
            UpdateError::InstallFailed(1603).to_string(),
            "The installer exited with code 1603."
        );
        assert_eq!(
            UpdateError::NotAvailable.to_string(),
            "Check for an update first."
        );
        assert_eq!(
            UpdateError::Busy.to_string(),
            "An update is already in progress."
        );
        assert_eq!(
            UpdateError::Cancelled.to_string(),
            "The installer was cancelled."
        );
    }
}
