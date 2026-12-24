#![forbid(unsafe_code)]

/// Exact packaged Linux documents, not a network listener. The caller
/// supplies the representation of a URL already parsed by Tauri.
pub(super) fn is_packaged_document(url: &str) -> bool {
    matches!(url, "tauri://localhost/" | "tauri://localhost/index.html")
}

#[cfg(test)]
mod tests {
    use super::is_packaged_document;

    #[test]
    fn only_packaged_linux_documents_are_admitted() {
        for url in ["tauri://localhost/", "tauri://localhost/index.html"] {
            assert!(is_packaged_document(url));
        }
        for url in [
            "https://tauri.localhost/",
            "http://localhost/",
            "tauri://localhost.example/index.html",
            "tauri://localhost:8443/index.html",
            "tauri://user@localhost/index.html",
            "tauri://localhost/index.html?other=true",
            "tauri://localhost/index.html#other",
            "tauri://localhost/styles.css",
            "tauri://localhost/%69ndex.html",
            "file:///index.html",
            "about:blank",
        ] {
            assert!(!is_packaged_document(url));
        }
    }
}
