#![forbid(unsafe_code)]

/// Tauri/Wry's packaged Windows HTTPS scheme, not a network listener.
/// The real caller passes a parsed Tauri URL's canonical representation.
pub fn is_packaged_document(url: &str) -> bool {
    matches!(
        url,
        "https://tauri.localhost/" | "https://tauri.localhost/index.html"
    )
}

#[cfg(test)]
mod tests {
    use super::is_packaged_document;

    #[test]
    fn only_exact_packaged_documents() {
        for good in [
            "https://tauri.localhost/",
            "https://tauri.localhost/index.html",
        ] {
            assert!(is_packaged_document(good));
        }
        for bad in [
            "http://tauri.localhost/",
            "tauri://localhost/",
            "https://other.example/",
            "https://tauri.localhost.example/",
            "https://tauri.localhost:8443/",
            "https://user@tauri.localhost/",
            "https://tauri.localhost/?x=y",
            "https://tauri.localhost/#x",
            "https://tauri.localhost/styles.css",
            "https://tauri.localhost/%69ndex.html",
            "file:///C:/index.html",
            "about:blank",
        ] {
            assert!(!is_packaged_document(bad));
        }
    }
}
