#![cfg_attr(windows, windows_subsystem = "windows")]
#![deny(unsafe_code)]

#[cfg(not(all(windows, target_arch = "x86_64", target_env = "msvc")))]
compile_error!("ComGu 5 Desktop currently targets Windows x64 MSVC.");

mod activity;
#[allow(unsafe_code)] // exact pre-WebView native read of the two inherited roles
mod home_bootstrap;
#[path = "../../../native/crates/comgu-local-control/src/status_client/reply.rs"]
mod home_status_reply;
#[path = "../../desktop-windows-home/src/origin.rs"]
mod origin;
#[allow(unsafe_code)] // reuse the existing Win32 WebView cache checks
#[path = "../../desktop-windows-home/src/windows_cache.rs"]
mod windows_cache;

fn main() -> std::process::ExitCode {
    use std::{io, process::ExitCode};
    use tauri::webview::{NewWindowResponse, PermissionResponse, WebviewWindowBuilder};
    use tauri::{Manager, WebviewUrl};

    let profile = match activity::parse_profile_arg(std::env::args_os()) {
        Ok(profile) => profile,
        Err(()) => return ExitCode::FAILURE,
    };
    let profile = match profile {
        Some(path) => match activity::admit_profile(&path) {
            Ok(admitted) => Some(admitted),
            Err(()) => return ExitCode::FAILURE,
        },
        None => None,
    };
    let Ok(status) = home_bootstrap::initial_status() else {
        return ExitCode::FAILURE;
    };
    let result = tauri::Builder::default()
        .manage(activity::ActivityState::new(profile))
        .invoke_handler(tauri::generate_handler![
            activity::activity_list,
            activity::activity_detail,
            activity::core_status,
            activity::core_stop,
            activity::tools_state,
            activity::connections_state,
            activity::settings_summary
        ])
        .setup(move |app| {
            let base = app
                .path()
                .cache_dir()
                .map_err(|_| io::Error::other("Local Home cache unavailable"))?;
            let cache = windows_cache::PrivateWebCache::create(&base)?;
            let path = cache.path().to_path_buf();
            if !app.manage(cache) {
                return Err(io::Error::other("Local Home cache unavailable").into());
            }

            WebviewWindowBuilder::new(app, "home", WebviewUrl::App("index.html".into()))
                .title(status.title())
                .use_https_scheme(true)
                // Do not override managed WebView2 settings.
                .additional_browser_args("")
                .browser_extensions_enabled(false)
                .data_directory(path)
                .incognito(true)
                .devtools(false)
                .on_navigation(|url| origin::is_packaged_document(url.as_str()))
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .on_permission_request(|_, _| PermissionResponse::Deny)
                .on_download(|_, _| false)
                .build()
                .map_err(|_| io::Error::other("Local Home window unavailable"))?;

            Ok(())
        })
        .run(tauri::generate_context!());

    if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
