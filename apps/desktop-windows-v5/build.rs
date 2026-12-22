#![forbid(unsafe_code)]

use base64::{Engine, engine::general_purpose::STANDARD};
use std::{env, fs, path::PathBuf};
use tauri_build::{Attributes, WindowsAttributes};

const ICON: &str = include_str!("../desktop-windows-home/icons/icon.ico.b64");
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

    let icon = ICON.strip_suffix('\n').expect("checked-in icon line");
    let bytes = STANDARD.decode(icon).expect("checked-in icon base64");
    assert_eq!(bytes.len(), 1150, "checked-in icon extent");
    assert_eq!(STANDARD.encode(&bytes), icon, "checked-in icon encoding");
    let path = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"))
        .join("comgu5-desktop.ico");
    fs::write(&path, bytes).expect("write the app resource in Cargo output");

    let windows = WindowsAttributes::new()
        .window_icon_path(path)
        .app_manifest(MANIFEST);
    let attributes = Attributes::new().windows_attributes(windows);
    tauri_build::try_build(attributes).expect("configure ComGu 5 Desktop");
}
