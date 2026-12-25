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
    let lifecycle = lifecycle::Lifecycle::new(hosted, move |approval| {
        core_host::CoreHost::spawn(target.clone(), approval)
    });
    let setup_lifecycle = lifecycle.clone();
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
            lifecycle::configure_manual_origin,
            lifecycle::configure_cloudflared_origin,
            lifecycle::show_cloudflared_origin,
            lifecycle::show_manual_origin,
            lifecycle::configure_openai_core,
            lifecycle::configure_tailscale_observer,
            lifecycle::connect_hosted_zrok,
            lifecycle::stop_hosted_zrok,
            lifecycle::show_hosted_zrok_url,
            lifecycle::arm_hosted_zrok_pairing,
            lifecycle::set_read_only,
            lifecycle::set_gemini_desktop,
            lifecycle::set_gemini_command,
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
            // Do not start a hosted Core if window construction was refused.
            setup_lifecycle.launch_initial();
            Ok(())
        })
        .build(tauri::generate_context!());
    let app = match result {
        Ok(app) => app,
        Err(_) => {
            let _ = lifecycle.close();
            return ExitCode::FAILURE;
        }
    };
    // App::run (and Builder::run) exits the process directly. Use the
    // returning event loop so the in-process Core can drain before exit.
    let code = app.run_return(|_, _| {});
    if !lifecycle.close() {
        use std::io::Write as _;
        let _ = writeln!(
            std::io::stderr().lock(),
            "COMGU_DESKTOP_SHUTDOWN_INCOMPLETE"
        );
        return ExitCode::FAILURE;
    }
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
