#![forbid(unsafe_code)]
#[cfg(not(target_os = "linux"))]
compile_error!("The Native Linux Home link diagnostic targets Linux only.");

mod origin;

use std::process::ExitCode;
use tauri::webview::{NewWindowResponse, PermissionResponse, WebviewWindowBuilder};
use tauri::{Builder, Context, WebviewUrl, Wry};

type PreviewLink = fn() -> (Builder<Wry>, Context<Wry>);

// Keep the product builder and embedded configuration in a separately
// inspectable symbol. Never call it from this diagnostic entry point. No
// event loop or runtime admission is compiled in as an app path here.
#[inline(never)]
fn configure_home() -> (Builder<Wry>, Context<Wry>) {
    let builder = Builder::default().setup(|app| {
        WebviewWindowBuilder::new(app, "home", WebviewUrl::App("index.html".into()))
            .title("ComGu Native Linux Home")
            .disable_javascript()
            .incognito(true)
            .devtools(false)
            .on_navigation(|url| origin::is_packaged_document(url.as_str()))
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .on_permission_request(|_, _| PermissionResponse::Deny)
            .on_download(|_, _| false)
            .build()?;
        Ok(())
    });
    (builder, tauri::generate_context!())
}

fn main() -> ExitCode {
    let _ = std::hint::black_box(configure_home as PreviewLink);
    ExitCode::from(78)
}
