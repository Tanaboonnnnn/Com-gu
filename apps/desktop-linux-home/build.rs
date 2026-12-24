fn main() {
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");
    assert!(
        std::env::var_os("TAURI_CONFIG").is_none(),
        "Linux Home link diagnostic refuses config overrides"
    );
    tauri_build::build();
}
