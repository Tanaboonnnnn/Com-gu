#![forbid(unsafe_code)]

use std::{env, fs, path::PathBuf};
use tauri_build::{Attributes, WindowsAttributes};

// Resized from the original artwork/comgu-logo.jpg; the same asset is used by Tauri.
const ICON: &[u8] = include_bytes!("icons/icon.ico");
const MANIFEST: &str = include_str!("ComGu5Desktop.exe.manifest");

fn main() {
    assert!(
        matches!(env::var("TARGET").as_deref(), Ok("x86_64-pc-windows-msvc")),
        "ComGu 5 Desktop currently targets Windows x64 MSVC"
    );
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");
    assert!(
        env::var_os("TAURI_CONFIG").is_none(),
        "ComGu 5 Desktop does not allow a Tauri config override"
    );

    println!("cargo:rerun-if-changed=icons/icon.ico");
    assert_eq!(ICON.len(), 131384, "checked-in icon extent");
    assert_eq!(
        &ICON[..6],
        &[0, 0, 1, 0, 6, 0],
        "ICO header and six v4 mascot image sizes"
    );
    let path = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"))
        .join("comgu5-desktop.ico");
    fs::write(&path, ICON).expect("write the app resource in Cargo output");

    let windows = WindowsAttributes::new()
        .window_icon_path(path)
        .app_manifest(MANIFEST);
    let attributes = Attributes::new().windows_attributes(windows);
    tauri_build::try_build(attributes).expect("configure ComGu 5 Desktop");
}
