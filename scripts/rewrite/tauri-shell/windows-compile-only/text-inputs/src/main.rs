#![forbid(unsafe_code)]
#[cfg(not(target_os = "windows"))]
compile_error!("This source is an inert Windows-only resource/link candidate.");

mod launch_lock;

use std::{hint::black_box, process::ExitCode};

type ContextFactory = fn() -> tauri::Context<tauri::Wry>;

fn windows_context_for_link_only() -> tauri::Context<tauri::Wry> {
    tauri::generate_context!()
}

fn main() -> ExitCode {
    // Retain the typed embedded context in the compile-only executable; never invoke it.
    // There is intentionally no WebView, data directory, argument or environment entry.
    let _ = black_box(windows_context_for_link_only as ContextFactory);
    launch_lock::refuse_launch()
}
