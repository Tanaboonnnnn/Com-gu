#![cfg(target_os = "linux")]

use comgu_approved_read::legacy_config::V417SourceError;
use comgu_legacy_dry_run_candidate::{
    LocalePreference, PresentationLocale, PresentationPreferences, PresentationTheme,
    RecoveryReason, ThemePreference,
    linux_v417_preview::{LinuxV417DisplayPreview, PreviewError, preview_linux_v417_display},
};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::Write,
    os::{
        fd::OwnedFd,
        unix::fs::{DirBuilderExt, OpenOptionsExt, symlink},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const PINNED: &[u8] =
    include_bytes!("../../../tests/reference/migration/fixtures/v4-settings.json");

struct AppData(PathBuf);

impl AppData {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("comgu-v417-preview-{}-{id}", std::process::id());
        let path = std::env::temp_dir().join(name);
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }

    fn fd(&self) -> OwnedFd {
        File::open(&self.0).unwrap().into()
    }

    fn profile(&self, leaf: &str) -> PathBuf {
        let path = self.0.join(leaf);
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        path
    }
}

impl Drop for AppData {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn write_new(path: &Path, data: &[u8]) {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(data).unwrap();
}

#[test]
fn existing_v417_source_projects_only_real_presentation_preferences() {
    let source = AppData::new();
    let config = source.profile("ComGu").join("config.json");
    write_new(&config, PINNED);
    let preferences = PresentationPreferences {
        minimize_to_tray: false,
        theme: ThemePreference::Stored(PresentationTheme::Light),
        locale: LocalePreference::Stored(PresentationLocale::Th),
    };
    let expected = LinuxV417DisplayPreview::Preferences(preferences);
    assert_eq!(preview_linux_v417_display(source.fd()), Ok(expected));
    assert_eq!(fs::read(&config).unwrap(), PINNED);
}

#[test]
fn existing_without_config_cannot_become_no_source_or_ignore_legacy_priority() {
    let source = AppData::new();
    assert_eq!(
        preview_linux_v417_display(source.fd()),
        Ok(LinuxV417DisplayPreview::NoSourceObserved)
    );
    let current = source.profile("ComGu");
    write_new(&current.join("config.json"), PINNED);
    let historical = source.profile("chat-on-steroids");
    write_new(&historical.join("secrets.bin"), b"synthetic marker");
    let recovery = LinuxV417DisplayPreview::ExistingNeedsRecovery;
    assert_eq!(
        preview_linux_v417_display(source.fd()),
        Ok(recovery(RecoveryReason::MissingExistingConfig))
    );
}

#[test]
fn bounded_source_still_rejects_invalid_json_or_unsupported_defaults_revision() {
    let source = AppData::new();
    let config = source.profile("ComGu").join("config.json");
    write_new(&config, b"{");
    let recovery = LinuxV417DisplayPreview::ExistingNeedsRecovery;
    assert_eq!(
        preview_linux_v417_display(source.fd()),
        Ok(recovery(RecoveryReason::MalformedJson))
    );
    let mut settings: serde_json::Value = serde_json::from_slice(PINNED).unwrap();
    settings["tokenDefaultsVersion"] = serde_json::json!(2);
    fs::write(config, serde_json::to_vec(&settings).unwrap()).unwrap();
    assert_eq!(
        preview_linux_v417_display(source.fd()),
        Ok(recovery(RecoveryReason::UnsupportedDefaultsRevision))
    );
}

#[test]
fn refused_source_does_not_return_an_absence_or_preferences() {
    let source = AppData::new();
    let current = source.profile("ComGu");
    let data = source.0.join("not-config");
    write_new(&data, PINNED);
    symlink(data, current.join("config.json")).unwrap();
    let result = preview_linux_v417_display(source.fd());
    assert_eq!(result, Err(PreviewError::Source(V417SourceError::Unsafe)));
}
