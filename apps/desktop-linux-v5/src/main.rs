#![forbid(unsafe_code)]
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
compile_error!("ComGu 5 Desktop targets Linux x86_64 only.");

mod activity;
mod core_host;
#[path = "../../desktop-v5/lifecycle.rs"]
mod lifecycle;
#[path = "../../desktop-linux-home/src/origin.rs"]
mod origin;
mod status;
use comgu_local_control::status_client as status_reply;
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
    let target = profile.clone();
    let lifecycle =
        lifecycle::Lifecycle::new(hosted, move || core_host::CoreHost::spawn(target.clone()));
    lifecycle.launch_initial();
    let display = if hosted {
        status::hosted()
    } else {
        status::observe()
    };
    let data_directory = location.path().to_path_buf();
    let result = tauri::Builder::default()
        .manage(activity::ActivityState::new(Some(profile)))
        .manage(lifecycle.clone())
        .manage(updater::UpdateState::default())
        .invoke_handler(tauri::generate_handler![
            activity::activity_list,
            activity::activity_detail,
            activity::core_status,
            activity::core_start,
            activity::core_restart,
            activity::core_stop,
            activity::tools_state,
            activity::connections_state,
            activity::settings_summary,
            lifecycle::folder_list,
            lifecycle::folder_add,
            lifecycle::folder_share,
            lifecycle::folder_remove,
            lifecycle::folder_rename,
            lifecycle::set_permission,
            lifecycle::set_provider_enabled,
            lifecycle::set_read_only,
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
    lifecycle.close();
    if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
