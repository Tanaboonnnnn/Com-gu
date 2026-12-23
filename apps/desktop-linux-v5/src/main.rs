#![forbid(unsafe_code)]
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
compile_error!("ComGu 5 Desktop targets Linux x86_64 only.");

#[path = "../../desktop-linux-home/src/origin.rs"]
mod origin;
mod status;
#[path = "../../../native/crates/comgu-local-control/src/status_client/reply.rs"]
mod status_reply;

use std::process::ExitCode;
use tauri::WebviewUrl;
use tauri::webview::{NewWindowResponse, PermissionResponse, WebviewWindowBuilder};

fn main() -> ExitCode {
    let Ok(location) = comgu_linux_location::admit_from_env() else {
        return ExitCode::from(78);
    };
    let display = status::observe();
    let data_directory = location.path().to_path_buf();
    let result = tauri::Builder::default()
        .setup(move |app| {
            WebviewWindowBuilder::new(app, "home", WebviewUrl::App("index.html".into()))
                .title(display.title())
                .data_directory(data_directory.clone())
                .disable_javascript()
                .devtools(false)
                .on_navigation(|url| origin::is_packaged_document(url.as_str()))
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .on_permission_request(|_, _| PermissionResponse::Deny)
                .on_download(|_, _| false)
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!());
    if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
