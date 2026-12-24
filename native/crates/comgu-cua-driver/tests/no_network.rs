use std::path::{Path, PathBuf};

#[test]
fn crate_sources_have_no_network_or_shell_surface() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect(&root, &mut files);
    assert!(!files.is_empty());
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for needle in [
            "std::net",
            "TcpListener",
            "TcpStream",
            "UdpSocket",
            "UnixListener",
            "UnixStream",
            "reqwest",
            "hyper",
            "ureq",
            "curl",
            "http://",
            "https://",
            "powershell",
            "PowerShell",
            "Command::new",
            "std::process::Command",
            "node.exe",
            "updater",
        ] {
            assert!(
                !text.contains(needle),
                "{} contains forbidden surface {needle}",
                file.display()
            );
        }
    }
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    for needle in [
        "reqwest",
        "hyper",
        "ureq",
        "tokio",
        "curl",
        "openssl",
        "rustls",
        "tungstenite",
        "axum",
        "warp",
        "tiny_http",
        "base64",
    ] {
        assert!(!manifest.contains(needle), "Cargo.toml contains {needle}");
    }
}

fn collect(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
}
