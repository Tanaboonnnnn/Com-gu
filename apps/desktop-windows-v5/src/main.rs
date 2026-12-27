#![cfg_attr(windows, windows_subsystem = "windows")]
#![deny(unsafe_code)]

#[cfg(not(all(windows, target_arch = "x86_64", target_env = "msvc")))]
compile_error!("ComGu 5 Desktop currently targets Windows x64 MSVC.");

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
#[allow(unsafe_code)] // exact pre-WebView native read of the two inherited roles
mod home_bootstrap;
use comgu_local_control::status_client as home_status_reply;
#[path = "../../desktop-v5/lifecycle.rs"]
mod lifecycle;
#[allow(unsafe_code)] // bounded native clipboard ownership and verification only
#[path = "../../desktop-v5/native_clipboard.rs"]
mod native_clipboard;
#[path = "../../desktop-windows-home/src/origin.rs"]
mod origin;
#[path = "../../desktop-v5/setup_links.rs"]
mod setup_links;
mod updater;
#[allow(unsafe_code)] // reuse the existing Win32 WebView cache checks
#[path = "../../desktop-windows-home/src/windows_cache.rs"]
mod windows_cache;

fn main() -> std::process::ExitCode {
    use std::{io, process::ExitCode};
    use tauri::webview::{NewWindowResponse, PermissionResponse, WebviewWindowBuilder};
    use tauri::{Manager, WebviewUrl};

    let profile = match activity::parse_profile_arg(std::env::args_os()) {
        Ok(profile) => profile,
        Err(()) => {
            windows_cache::report_refusal("PROFILE_ARGUMENT_REFUSED");
            return ExitCode::FAILURE;
        }
    };
    let profile = match profile {
        Some(path) => match activity::admit_profile(&path) {
            Ok(admitted) => Some(admitted),
            Err(()) => {
                windows_cache::report_refusal("PROFILE_ADMISSION_REFUSED");
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    let Ok(status) = home_bootstrap::initial_status() else {
        windows_cache::report_refusal("PRIVATE_HOME_BOOTSTRAP_REFUSED");
        return ExitCode::FAILURE;
    };
    let paired = status != home_bootstrap::StatusDisplay::NotConnected;
    let hosted = profile.is_none() && !paired;
    let activation = desktop_activation::Target::default();
    let _instance = match desktop_activation::Instance::claim(hosted, activation.clone()) {
        Ok(desktop_activation::Instance::Presented) => return ExitCode::SUCCESS,
        Ok(guard) => guard,
        Err(()) => {
            eprintln!("COMGU_HOME_ACTIVATION_REFUSED");
            return ExitCode::FAILURE;
        }
    };
    let profile = match profile {
        Some(admitted) => Some(admitted),
        None if hosted => comgu_windows_owner_fs::installed_profile_path()
            .ok()
            .and_then(|path| activity::admit_profile(&path).ok()),
        None => None,
    };
    // Keep established profile startup unchanged. An unadmitted first profile
    // still requires native qualification; defer only its initial attempt.
    let wait_for_first_focus = hosted && profile.is_none();
    let state = activity::ActivityState::new(profile);
    let target = state.clone();
    let lifecycle = lifecycle::Lifecycle::new(hosted, move |approval| {
        core_host::CoreHost::spawn(target.clone(), approval)
    });
    let setup_lifecycle = lifecycle.clone();
    let title = if hosted { "ComGu" } else { status.title() };
    let result = tauri::Builder::default()
        .manage(state)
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
            lifecycle::folder_add_gemini,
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
            let base = app.path().cache_dir().map_err(|_| {
                windows_cache::report_refusal("OS_CACHE_BASE_UNAVAILABLE");
                io::Error::other("Local Home cache unavailable")
            })?;
            let cache = windows_cache::PrivateWebCache::create(&base)?;
            let path = cache.path().to_path_buf();
            if !app.manage(cache) {
                windows_cache::report_refusal("CACHE_MANAGEMENT_REFUSED");
                return Err(io::Error::other("Local Home cache unavailable").into());
            }

            let theme = app
                .state::<desktop_session::DesktopSession>()
                .window_theme();
            let home = WebviewWindowBuilder::new(app, "home", WebviewUrl::App("index.html".into()))
                .title(title)
                .use_https_scheme(true)
                // Do not override managed WebView2 settings.
                .additional_browser_args("")
                .browser_extensions_enabled(false)
                .data_directory(path)
                .incognito(true)
                // Original light/dark first paint and native titlebar, before opening Home.
                .theme(Some(theme.native()))
                .background_color(theme.background())
                .inner_size(1080.0, 700.0)
                .resizable(true)
                .decorations(true)
                .fullscreen(false)
                .devtools(false)
                .on_navigation(|url| origin::is_packaged_document(url.as_str()))
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .on_permission_request(|_, _| PermissionResponse::Deny)
                .on_download(|_, _| false)
                .build()
                .map_err(|_| {
                    windows_cache::report_refusal("WEBVIEW_WINDOW_BUILD_REFUSED");
                    io::Error::other("Local Home window unavailable")
                })?;

            desktop_session::show_home(&home)?;
            let _ = activation.set(app.handle().clone());
            desktop_session::install(app.handle());
            if wait_for_first_focus {
                // The native host independently revalidates its current foreground,
                // ordinary console and installed owner. Window construction alone
                // is not a foreground observation. Register first so that initial
                // focus cannot slip between the observation and listener.
                let focus_lifecycle = setup_lifecycle.clone();
                home.on_window_event(move |event| {
                    if matches!(event, tauri::WindowEvent::Focused(true)) {
                        focus_lifecycle.launch_initial_on_focus();
                    }
                });
                if home.is_focused().unwrap_or(false) {
                    setup_lifecycle.launch_initial_on_focus();
                }
            } else {
                setup_lifecycle.launch_initial();
            }
            Ok(())
        })
        .build(tauri::generate_context!());

    let app = match result {
        Ok(app) => app,
        Err(_) => {
            let _ = lifecycle.close();
            windows_cache::report_refusal("DESKTOP_RUNTIME_FAILED");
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
        let _ = writeln!(io::stderr().lock(), "COMGU_DESKTOP_SHUTDOWN_INCOMPLETE");
        return ExitCode::FAILURE;
    }
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
