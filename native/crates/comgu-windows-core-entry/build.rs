use std::{env, path::PathBuf};

const MANIFEST_INPUT: &str = "../../packaging/windows-v5/ComGu5Core.exe.manifest";
const TARGET: &str = "x86_64-pc-windows-msvc";

fn main() {
    println!("cargo::rerun-if-changed={MANIFEST_INPUT}");
    if env::var_os("CARGO_FEATURE_INTERNAL_CORE_ENTRY").is_none()
        || env::var("TARGET").ok().as_deref() != Some(TARGET)
    {
        return;
    }
    assert!(
        env::var("HOST").ok().as_deref() == Some(TARGET),
        "Windows x64 Core needs the stock native Windows MSVC build host"
    );
    let location = env::var_os("CARGO_MANIFEST_DIR").expect("Cargo package directory");
    let package = PathBuf::from(location);
    let resolved = package
        .join(MANIFEST_INPUT)
        .canonicalize()
        .expect("fixed Core manifest");
    let path = resolved.to_str().expect("Unicode Core manifest path");
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let bytes = path.as_bytes();
    assert!(
        bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1..3] == *b":\\"
            && path.encode_utf16().count() < 260
            && !path.chars().any(char::is_control),
        "Core manifest requires one ordinary, bounded MSVC path"
    );

    println!("cargo::rustc-link-arg-bin=comgu-v5-core=/MANIFEST:EMBED,ID=1");
    // Suppress the generated fragment only. The fixed XML sets UAC explicitly.
    println!("cargo::rustc-link-arg-bin=comgu-v5-core=/MANIFESTUAC:NO");
    println!("cargo::rustc-link-arg-bin=comgu-v5-core=/MANIFESTINPUT:{path}");
}
