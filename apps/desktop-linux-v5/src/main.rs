#![forbid(unsafe_code)]
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
compile_error!("ComGu 5 Desktop targets Linux x86_64 only.");

mod activity;
mod core_host;
#[path = "../../desktop-linux-home/src/origin.rs"]
mod origin;
mod status;
#[path = "../../../native/crates/comgu-local-control/src/status_client/reply.rs"]
mod status_reply;
mod updater;

use std::process::ExitCode;
use tauri::WebviewUrl;
use tauri::webview::{NewWindowResponse, PermissionResponse, WebviewWindowBuilder};

fn main() -> ExitCode {
    let Ok(location) = comgu_linux_location::admit_data_home() else {
        return ExitCode::from(78);
    };
    let profile = match activity::parse_profile_arg(std::env::args_os()) {
        Ok(profile) => profile,
        Err(()) => return ExitCode::from(78),
    };
    let profile = match profile {
        Some(path) => match activity::admit_profile(&path) {
            Ok(admitted) => Some(admitted),
            Err(()) => return ExitCode::from(78),
        },
        None => None,
    };
    let hosted = profile.is_none();
    let profile = profile.unwrap_or_else(|| location.path().to_path_buf());
    let core_host = if hosted {
        Some(core_host::CoreHost::spawn(profile.clone()))
    } else {
        None
    };
    let display = if hosted {
        status::hosted()
    } else {
        status::observe()
    };
    let data_directory = location.path().to_path_buf();
    let result = tauri::Builder::default()
        .manage(activity::ActivityState::new(Some(profile)))
        .manage(updater::UpdateState::default())
        .invoke_handler(tauri::generate_handler![
            activity::activity_list,
            activity::activity_detail,
            activity::core_status,
            activity::core_stop,
            activity::tools_state,
            activity::connections_state,
            activity::settings_summary,
            updater::update_status,
            updater::update_check,
            updater::update_install
        ])
        .setup(move |app| {
            WebviewWindowBuilder::new(app, "home", WebviewUrl::App("index.html".into()))
                .title(display.title())
                .data_directory(data_directory.clone())
                .devtools(false)
                .on_navigation(|url| origin::is_packaged_document(url.as_str()))
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .on_permission_request(|_, _| PermissionResponse::Deny)
                .on_download(|_, _| false)
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!());
    if let Some(host) = core_host {
        host.shutdown();
    }
    if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
