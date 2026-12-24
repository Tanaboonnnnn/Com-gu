#![forbid(unsafe_code)]

/// Tauri/Wry's packaged Windows HTTPS scheme, not a network listener.
/// The real caller passes a parsed Tauri URL's canonical representation.
pub fn is_packaged_document(url: &str) -> bool {
    matches!(
        url,
        "https://tauri.localhost/" | "https://tauri.localhost/index.html"
    )
}

/// Preserve fail-closed precedence and do not allocate a Home cache when
/// the installed-runtime query fails. Success is only an availability hint.
pub(crate) fn after_webview_prerequisites<T>(
    no_overrides: impl FnOnce() -> bool,
    available: impl FnOnce() -> bool,
    allocate: impl FnOnce() -> std::io::Result<T>,
) -> std::io::Result<T> {
    if !no_overrides() {
        return Err(std::io::Error::other("Local Home cache unavailable"));
    }
    if !available() {
        return Err(std::io::Error::other("System WebView2 runtime unavailable"));
    }
    allocate()
}

#[cfg(test)]
mod tests {
    use super::{after_webview_prerequisites, is_packaged_document};

    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn create() -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "comgu-home-prereq-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn managed_override_stops_before_any_runtime_query_or_cache_allocation() {
        let error = after_webview_prerequisites(
            || false,
            || panic!("runtime queried after policy refusal"),
            || -> std::io::Result<()> { panic!("cache allocated after policy refusal") },
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "Local Home cache unavailable");
    }

    #[test]
    fn unavailable_runtime_leaves_inert_cache_path_uncreated() {
        let scratch = Scratch::create();
        let marker = scratch.0.join("inert-cache");
        let failed =
            after_webview_prerequisites(|| true, || false, || std::fs::create_dir(&marker));
        assert!(!marker.exists(), "cache allocated without availability");
        assert_eq!(
            failed.unwrap_err().to_string(),
            "System WebView2 runtime unavailable"
        );
    }

    #[test]
    fn available_runtime_preserves_original_allocation_result_and_failure() {
        use std::cell::RefCell;
        let scratch = Scratch::create();
        let marker = scratch.0.join("inert-cache");
        let events = RefCell::new(Vec::new());
        let returned = after_webview_prerequisites(
            || {
                events.borrow_mut().push("policy");
                true
            },
            || {
                events.borrow_mut().push("query");
                true
            },
            || {
                events.borrow_mut().push("allocate");
                std::fs::create_dir(&marker)?;
                Ok(marker.clone())
            },
        )
        .unwrap();
        assert_eq!(*events.borrow(), ["policy", "query", "allocate"]);
        assert_eq!(returned, marker);
        assert!(marker.is_dir());
        let refused =
            after_webview_prerequisites(|| true, || true, || std::fs::create_dir(&marker));
        assert_eq!(
            refused.unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
    }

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
