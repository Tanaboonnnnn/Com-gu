#![forbid(unsafe_code)]
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
compile_error!("ComGu 5 Desktop targets Linux x86_64 only.");

mod activity;
mod core_host;
#[path = "../../desktop-v5/desktop_activation.rs"]
mod desktop_activation;
#[path = "../../desktop-v5/desktop_os_preferences.rs"]
mod desktop_os_preferences;
#[path = "../../desktop-v5/desktop_policy.rs"]
mod desktop_policy;
#[path = "../../desktop-v5/desktop_session.rs"]
mod desktop_session;
#[path = "../../desktop-v5/lifecycle.rs"]
mod lifecycle;
#[path = "../../desktop-v5/native_clipboard.rs"]
mod native_clipboard;
#[path = "../../desktop-v5/setup_links.rs"]
mod setup_links;
#[path = "../../desktop-linux-home/src/origin.rs"]
mod origin;
mod status;
use comgu_local_control::status_client as status_reply;
mod updater;

use std::process::ExitCode;
use tauri::webview::{NewWindowResponse, PermissionResponse, WebviewWindowBuilder};
use tauri::{Manager, WebviewUrl};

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
    let activation = desktop_activation::Target::default();
    let _instance = match desktop_activation::Instance::claim(hosted, activation.clone()) {
        Ok(desktop_activation::Instance::Presented) => return ExitCode::SUCCESS,
        Ok(guard) => guard,
        Err(()) => {
            eprintln!("COMGU_HOME_ACTIVATION_REFUSED");
            return ExitCode::FAILURE;
        }
    };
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
        .manage(desktop_session::DesktopSession::new(hosted))
        .on_window_event(desktop_session::on_window_event)
        .manage(updater::UpdateState::default())
        .invoke_handler(tauri::generate_handler![
            activity::activity_list,
            activity::activity_detail,
            lifecycle::activity_copy,
            lifecycle::owner_diagnostics::owner_activity_snapshot,
            lifecycle::owner_diagnostics::owner_activity_copy,
            lifecycle::owner_diagnostics::owner_health_snapshot,
            lifecycle::owner_diagnostics::owner_run_checks,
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
            lifecycle::folder_share_equivalent,
            lifecycle::folder_remove,
            lifecycle::folder_rename,
            lifecycle::set_permission,
            lifecycle::set_provider_enabled,
            lifecycle::configure_manual_origin,
            lifecycle::configure_cloudflared_origin,
            lifecycle::show_cloudflared_origin,
            lifecycle::show_manual_origin,
            lifecycle::copy_connection_field,
            lifecycle::configure_openai_core,
            lifecycle::forget_openai_credentials,
            setup_links::open_setup_link,
            lifecycle::configure_tailscale_observer,
            lifecycle::connect_hosted_zrok,
            lifecycle::connect_hosted_tailscale,
            lifecycle::stop_hosted_tailscale,
            lifecycle::show_hosted_tailscale_url,
            lifecycle::arm_hosted_tailscale_pairing,
            lifecycle::stop_hosted_zrok,
            lifecycle::show_hosted_zrok_url,
            lifecycle::arm_hosted_zrok_pairing,
            lifecycle::revoke_gemini_account,
            lifecycle::set_read_only,
            lifecycle::set_gemini_desktop,
            lifecycle::set_gemini_command,
            desktop_session::desktop_preferences,
            desktop_session::desktop_display_preferences,
            desktop_session::set_desktop_display_preferences,
            desktop_session::set_desktop_preference,
            desktop_session::desktop_quit,
            updater::update_status,
            updater::update_check,
            updater::update_install
        ])
        .setup(move |app| {
            let theme = app
                .state::<desktop_session::DesktopSession>()
                .window_theme();
            let home = WebviewWindowBuilder::new(app, "home", WebviewUrl::App("index.html".into()))
                .title(display.title())
                .data_directory(data_directory.clone())
                // Original light/dark first paint and native titlebar, before opening Home.
                .theme(Some(theme.native()))
                .background_color(theme.background())
                .inner_size(1080.0, 700.0)
                .resizable(true)
                .decorations(true)
                .fullscreen(false)
                .visible(false)
                .devtools(false)
                .on_navigation(|url| origin::is_packaged_document(url.as_str()))
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .on_permission_request(|_, _| PermissionResponse::Deny)
                .on_download(|_, _| false)
                .build()?;
            // Do not start a hosted Core if window construction was refused.
            desktop_session::show_home(&home)?;
            let _ = activation.set(app.handle().clone());
            desktop_session::install(app.handle());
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
    let code = app.run_return(|app, event| {
        if let tauri::RunEvent::ExitRequested { api, .. } = event
            && !desktop_session::begin_shutdown(app)
        {
            api.prevent_exit();
        }
    });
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
