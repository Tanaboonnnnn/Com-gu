//! Local setup navigation. Never accept a URL, executable, argument, or
//! credential from the renderer, or navigate the privileged ComGu WebView.
use serde::Deserialize;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SetupLink {
    OpenaiTunnels,
    OpenaiApiKeys,
    ChatgptApps,
    GeminiApps,
}

impl SetupLink {
    const fn url(self) -> &'static str {
        match self {
            Self::OpenaiTunnels => "https://platform.openai.com/settings/organization/tunnels",
            Self::OpenaiApiKeys => "https://platform.openai.com/settings/organization/api-keys",
            Self::ChatgptApps => "https://chatgpt.com/#settings/Apps",
            Self::GeminiApps => "https://gemini.google.com/apps",
        }
    }
}

const OPEN_FAILED: &str = "Could not open the setup page in the default browser.";

#[tauri::command]
pub(crate) async fn open_setup_link(
    window: tauri::WebviewWindow,
    target: SetupLink,
) -> Result<bool, String> {
    if window.label() != "home"
        || !window
            .url()
            .is_ok_and(|url| crate::origin::is_packaged_document(url.as_str()))
    {
        return Err("Use the local ComGu window to open a setup page.".into());
    }
    let active = window.clone();
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let deadline = Instant::now() + Duration::from_secs(5);
    window
        .run_on_main_thread(move || {
            // Do not open a delayed request after its window lost focus.
            let opened = Instant::now() <= deadline
                && active.is_focused().unwrap_or(false)
                && launch(&active, target);
            let _ = sender.send(opened);
        })
        .map_err(|_| OPEN_FAILED.to_owned())?;
    let opened = tauri::async_runtime::spawn_blocking(move || {
        receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or(false)
    })
    .await
    .map_err(|_| OPEN_FAILED.to_owned())?;
    if opened {
        Ok(true)
    } else {
        Err(OPEN_FAILED.into())
    }
}

#[cfg(target_os = "linux")]
fn launch(_window: &tauri::WebviewWindow, target: SetupLink) -> bool {
    // GTK's GIO desktop service selects the user's registered HTTPS handler.
    gtk::gio::AppInfo::launch_default_for_uri(target.url(), None::<&gtk::gio::AppLaunchContext>)
        .is_ok()
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn launch(window: &tauri::WebviewWindow, target: SetupLink) -> bool {
    use std::ptr::null;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let Ok(parent) = window.hwnd() else {
        return false;
    };
    let parent = parent.0 as windows_sys::Win32::Foundation::HWND;
    if parent.is_null() {
        return false;
    }
    let url: Vec<u16> = target
        .url()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let open = [
        u16::from(b'o'),
        u16::from(b'p'),
        u16::from(b'e'),
        u16::from(b'n'),
        0,
    ];
    // SAFETY: the live home HWND and NUL-terminated, static-allowlisted URL
    // are used only for this call. No parameters, shell command, or path
    // originates from the webview. ShellExecute's success result exceeds 32.
    (unsafe {
        ShellExecuteW(
            parent,
            open.as_ptr(),
            url.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    } as isize)
        > 32
}

#[cfg(test)]
mod tests {
    use super::SetupLink;

    #[test]
    fn only_four_public_destinations_can_cross_the_ui_command() {
        for (name, url) in [
            (
                "openai_tunnels",
                "https://platform.openai.com/settings/organization/tunnels",
            ),
            (
                "openai_api_keys",
                "https://platform.openai.com/settings/organization/api-keys",
            ),
            ("chatgpt_apps", "https://chatgpt.com/#settings/Apps"),
            ("gemini_apps", "https://gemini.google.com/apps"),
        ] {
            let target: SetupLink = serde_json::from_value(serde_json::json!(name)).unwrap();
            assert_eq!(target.url(), url);
        }
        for other in [
            "",
            "gemini_apps?key=x",
            "https://chatgpt.com/",
            "file:///tmp/setup",
        ] {
            assert!(serde_json::from_value::<SetupLink>(serde_json::json!(other)).is_err());
        }
    }
}
