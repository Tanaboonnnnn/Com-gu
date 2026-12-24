#![deny(unsafe_code)]
#[cfg(not(target_os = "windows"))]
compile_error!("The Native Home milestone currently targets Windows only.");

#[cfg(target_os = "windows")]
mod origin;
#[cfg(target_os = "windows")]
#[allow(unsafe_code)] // only the small Win32 directory/identity binding
mod windows_cache;

#[cfg(target_os = "windows")]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    use tauri::webview::{NewWindowResponse, PermissionResponse, WebviewWindowBuilder};
    use tauri::{Manager, WebviewUrl};

    let result = tauri::Builder::default()
        .setup(|app| {
            // The OS-known cache base is queried only after application launch.
            // No current/past ComGu profile, browser profile, or caller path is read.
            let base = app
                .path()
                .cache_dir()
                .map_err(|_| std::io::Error::other("Local Home cache unavailable"))?;
            let cache = windows_cache::PrivateWebCache::create(&base)?;
            let path = cache.path().to_path_buf();
            if !app.manage(cache) {
                return Err(std::io::Error::other("Local Home cache unavailable").into());
            }
            WebviewWindowBuilder::new(app, "home", WebviewUrl::App("index.html".into()))
                .title("ComGu Native Home")
                .use_https_scheme(true)
                // Preserve managed WebView2 controls instead of Wry's shipped disable flags.
                .additional_browser_args("")
                .browser_extensions_enabled(false)
                .disable_javascript()
                .data_directory(path)
                .incognito(true)
                .devtools(false)
                .on_navigation(|url| origin::is_packaged_document(url.as_str()))
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .on_permission_request(|_, _| PermissionResponse::Deny)
                .on_download(|_, _| false)
                .build()
                .map_err(|_| std::io::Error::other("Local Home window unavailable"))?;
            Ok(())
        })
        .run(tauri::generate_context!());

    if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        eprintln!("COMGU_NATIVE_HOME_UNAVAILABLE");
        ExitCode::FAILURE
    }
}
