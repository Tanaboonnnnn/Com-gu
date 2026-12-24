#![forbid(unsafe_code)]
#[cfg(not(target_os = "linux"))]
compile_error!(
    "This isolated proof has a Linux-only test contract; other platform support is NOT_RUN."
);

use std::{
    env,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};
use tauri::{
    Manager, Url, WebviewUrl,
    webview::{
        NewWindowResponse, PageLoadEvent, PermissionResponse, WebviewWindow, WebviewWindowBuilder,
    },
};

const DOCUMENT_TITLE: &str = "ComGu Tauri Shell Proof - Synthetic Asset";
const FINISHED: u8 = 1;
const TITLE_OBSERVED: u8 = 2;
const BOTH: u8 = FINISHED | TITLE_OBSERVED;

fn local_asset(url: &Url) -> bool {
    url.scheme() == "tauri"
        && url.host_str() == Some("localhost")
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(url.path(), "/" | "/index.html")
        && url.query().is_none()
        && url.fragment().is_none()
}

fn observed(window: &WebviewWindow, evidence: &AtomicU8, signal: u8) {
    let previous = evidence.fetch_or(signal, Ordering::AcqRel);
    if previous != BOTH && (previous | signal) == BOTH {
        let mut out = io::stdout().lock();
        let result =
            writeln!(out, "COMGU_TAURI_SHELL_LOCAL_ASSET_FINISHED").and_then(|()| out.flush());
        drop(out);
        // Exit only after the finished local load and the expected document-title observation.
        window.app_handle().exit(if result.is_ok() { 0 } else { 1 });
    }
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let data_dir = env::var_os("COMGU_TAURI_PROOF_DATA").map(PathBuf::from);
    let Some(data_dir) = data_dir.filter(|path| path.is_absolute()) else {
        eprintln!("Launch only with the isolated shell-proof runner.");
        return ExitCode::from(2);
    };
    if !args.next().is_some_and(|arg| arg == "--smoke")
        || args.next().is_some()
        || env::var("COMGU_TAURI_PROOF_OFFLINE").as_deref() != Ok("1")
    {
        eprintln!("Launch only with the isolated shell-proof runner.");
        return ExitCode::from(2);
    }
    let evidence = Arc::new(AtomicU8::new(0));
    let handler_state = Arc::clone(&evidence);
    let result = tauri::Builder::default()
        .setup(move |app| {
            let loaded = Arc::clone(&handler_state);
            let title_seen = Arc::clone(&handler_state);
            WebviewWindowBuilder::new(app, "proof", WebviewUrl::App("index.html".into()))
                .title("ComGu Tauri Shell Proof")
                .data_directory(data_dir.clone())
                .incognito(true)
                .devtools(false)
                .on_navigation(local_asset)
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .on_permission_request(|_, _| PermissionResponse::Deny)
                .on_download(|_, _| false)
                .on_page_load(move |window, payload| {
                    if matches!(payload.event(), PageLoadEvent::Finished)
                        && local_asset(payload.url())
                    {
                        observed(&window, &loaded, FINISHED);
                    }
                })
                .on_document_title_changed(move |window, title| {
                    if title == DOCUMENT_TITLE {
                        observed(&window, &title_seen, TITLE_OBSERVED);
                    }
                })
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!());
    if result.is_ok() && evidence.load(Ordering::Acquire) == BOTH {
        ExitCode::SUCCESS
    } else {
        eprintln!("Local WebView proof did not complete.");
        ExitCode::FAILURE
    }
}
