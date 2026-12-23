fn main() {
    assert!(
        matches!(
            std::env::var("TARGET").as_deref(),
            Ok("x86_64-unknown-linux-gnu")
        ),
        "ComGu 5 Desktop targets Linux x86_64 only"
    );
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");
    assert!(
        std::env::var_os("TAURI_CONFIG").is_none(),
        "ComGu 5 Desktop refuses config overrides"
    );
    tauri_build::build();
}
