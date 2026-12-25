//! Native, local-only desktop preferences and tray lifecycle. Closing to tray
//! never grants access or owns a second Core; ordinary Quit retains the
//! main run_return -> Lifecycle::close bounded shutdown path.
use crate::desktop_os_preferences::{self as os, Preference};
use crate::{desktop_policy, lifecycle::Lifecycle};
use serde::Serialize;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, State, WebviewWindow, Window, WindowEvent};

const TRAY_ID: &str = "comgu5-native-tray";
const OPEN_ID: &str = "comgu5-native-open";
const QUIT_ID: &str = "comgu5-native-quit";

pub(crate) struct DesktopSession {
    installed_host: bool,
    tray_ready: AtomicBool,
    hidden: AtomicBool,
    quitting: AtomicBool,
    quit_drained: AtomicBool,
    edits: Mutex<()>,
    #[cfg(target_os = "linux")]
    watcher_epoch: std::sync::atomic::AtomicU64,
}

#[derive(Serialize)]
pub(crate) struct PreferencesView {
    autostart_available: bool,
    autostart_enabled: bool,
    tray_available: bool,
    close_to_tray: bool,
}

impl DesktopSession {
    pub fn new(hosted: bool) -> Self {
        let installed_host = hosted && os::installed();
        Self {
            installed_host,
            tray_ready: AtomicBool::new(false),
            hidden: AtomicBool::new(false),
            quitting: AtomicBool::new(false),
            quit_drained: AtomicBool::new(false),
            edits: Mutex::new(()),
            #[cfg(target_os = "linux")]
            watcher_epoch: std::sync::atomic::AtomicU64::new(0),
        }
    }

    fn current_close_preference(&self) -> Result<bool, ()> {
        if self.installed_host {
            os::read(Preference::CloseToTray)
        } else {
            Err(())
        }
    }

    fn view(&self) -> PreferencesView {
        let close_preference = self.current_close_preference();
        let registration = if self.installed_host {
            os::read(Preference::Autostart)
        } else {
            Err(())
        };
        PreferencesView {
            autostart_available: registration.is_ok(),
            autostart_enabled: registration.unwrap_or(false),
            tray_available: close_preference.is_ok() && self.tray_ready.load(Ordering::Acquire),
            close_to_tray: close_preference.unwrap_or(false),
        }
    }
}

#[tauri::command]
pub(crate) fn desktop_preferences(session: State<'_, DesktopSession>) -> PreferencesView {
    session.view()
}

#[tauri::command]
pub(crate) fn set_desktop_preference(
    window: WebviewWindow,
    session: State<'_, DesktopSession>,
    name: String,
    enabled: bool,
) -> Result<PreferencesView, String> {
    if window.label() != "home"
        || !window.is_focused().unwrap_or(false)
        || !session.installed_host
        || !os::installed()
        || session.quitting.load(Ordering::Acquire)
    {
        return Err("Desktop preference requires the local installed Home window.".into());
    }
    let _edit = session
        .edits
        .try_lock()
        .map_err(|_| "Desktop preference is busy.")?;
    let preference = match name.as_str() {
        "autostart" => Preference::Autostart,
        "close_to_tray" => {
            // The saved choice may be revoked even when a Linux tray host
            // disappeared; it may never be enabled with no way to reopen.
            if enabled && !session.tray_ready.load(Ordering::Acquire) {
                return Err("No reachable system tray.".into());
            }
            Preference::CloseToTray
        }
        _ => return Err("Unknown desktop preference.".into()),
    };
    os::write(preference, enabled)
        .map_err(|()| "The desktop preference could not be changed safely.".to_owned())?;
    let actual = os::read(preference)
        .map_err(|()| "The desktop preference could not be confirmed.".to_owned())?;
    if actual != enabled {
        return Err("The desktop preference could not be confirmed.".into());
    }
    Ok(session.view())
}

fn reopen(app: &AppHandle, focus: bool) {
    let session = app.state::<DesktopSession>();
    if session.quitting.load(Ordering::Acquire) {
        return;
    }
    if let Some(window) = app.get_webview_window("home") {
        if window.show().is_ok() {
            session.hidden.store(false, Ordering::Release);
            let _ = window.unminimize();
            if focus {
                let _ = window.set_focus();
            }
        }
    }
}

fn request_quit(app: &AppHandle) {
    let session = app.state::<DesktopSession>();
    if session.quitting.swap(true, Ordering::AcqRel) {
        return;
    }
    let lifecycle = app.state::<Lifecycle>().inner().clone();
    let app = app.clone();
    // Drain before destroying the tray/event loop: a slow system tray or
    // desktop shutdown must not keep the owned Core/tunnel/CUA running.
    // The main thread stays responsive while existing native consent and
    // lifecycle coordination drain, and the close transaction remains the
    // one authoritative bounded Lifecycle::close implementation.
    tauri::async_runtime::spawn_blocking(move || {
        let closed = lifecycle.close();
        app.state::<DesktopSession>()
            .quit_drained
            .store(true, Ordering::Release);
        let exit_code = i32::from(!closed);
        let route = app.clone();
        if app
            .run_on_main_thread(move || {
                if !route
                    .get_webview_window("home")
                    .is_some_and(|window| window.close().is_ok())
                {
                    // No surviving window to close. Only after the actual drain
                    // result may Tauri's explicit exit path run; failures are
                    // nonzero, including its runtime-delivery fallback.
                    route.exit(exit_code);
                }
            })
            .is_err()
        {
            // Likewise, runtime delivery failure cannot bypass the drain.
            app.exit(exit_code);
        }
    });
}

#[tauri::command]
pub(crate) fn desktop_quit(window: WebviewWindow) -> Result<(), String> {
    if window.label() != "home" || !window.is_focused().unwrap_or(false) {
        return Err("Quit requires the local Home window.".into());
    }
    request_quit(window.app_handle());
    Ok(())
}

pub(crate) fn on_window_event(window: &Window, event: &WindowEvent) {
    if window.label() != "home" {
        return;
    }
    let WindowEvent::CloseRequested { api, .. } = event else {
        return;
    };
    let session = window.state::<DesktopSession>();
    let lifecycle = window.state::<Lifecycle>();
    if session.quit_drained.load(Ordering::Acquire) {
        return;
    }
    if desktop_policy::hide_on_close(
        // Re-read the exact current OS-owned marker on every close. An
        // external revoke, changed/foreign value or failed readback cannot
        // inherit a formerly positive in-memory preference.
        session.current_close_preference(),
        session.tray_ready.load(Ordering::Acquire) && lifecycle.can_hide_to_tray(),
        session.quitting.load(Ordering::Acquire),
    ) && window.hide().is_ok()
    {
        // Prevent native close only after successful hiding, with a reachable
        // tray and an active, owned, non-consenting Core. Tray Open reuses
        // exactly this one window and does not touch the profile lease.
        session.hidden.store(true, Ordering::Release);
        api.prevent_close();
    } else {
        api.prevent_close();
        request_quit(window.app_handle());
    }
}

fn install_tray(app: &AppHandle) -> tauri::Result<()> {
    if app.tray_by_id(TRAY_ID).is_some() {
        return Ok(());
    }
    let icon = app.default_window_icon().ok_or_else(|| {
        tauri::Error::Io(std::io::Error::other(
            "Branded application icon unavailable",
        ))
    })?;
    let open = MenuItem::with_id(app, OPEN_ID, "Open ComGu 5", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, QUIT_ID, "Quit ComGu 5", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon.clone())
        .tooltip("ComGu 5")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            if event.id() == OPEN_ID {
                reopen(app, true);
            } else if event.id() == QUIT_ID {
                request_quit(app);
            }
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                reopen(tray.app_handle(), true);
            }
        })
        .build(app)?;
    Ok(())
}

pub(crate) fn install(app: &AppHandle) {
    let session = app.state::<DesktopSession>();
    if !session.installed_host {
        return;
    }
    #[cfg(windows)]
    session
        .tray_ready
        .store(install_tray(app).is_ok(), Ordering::Release);
    #[cfg(target_os = "linux")]
    linux_tray::watch(app);
}

// Return false to prevent an OS/Tauri exit request before the bounded
// drain has completed (e.g. another native exit while cleanup is in flight).
pub(crate) fn begin_shutdown(app: &AppHandle) -> bool {
    let session = app.state::<DesktopSession>();
    if !session.quit_drained.load(Ordering::Acquire) {
        request_quit(app);
        return false;
    }
    session.quitting.store(true, Ordering::Release);
    session.tray_ready.store(false, Ordering::Release);
    #[cfg(target_os = "linux")]
    linux_tray::stop();
    let _ = app.remove_tray_by_id(TRAY_ID);
    true
}

#[cfg(target_os = "linux")]
mod linux_tray {
    use super::*;
    use glib::prelude::ObjectExt;
    use glib::variant::ToVariant;
    use gtk::{gio, glib};
    use std::cell::RefCell;

    // Tauri's SNI tray backend explicitly assumes a watcher is available.
    // Independently require a live desktop host, not only successful tray
    // construction or a Wayland/X11 environment variable. Watch events rather
    // than polling, and show a hidden window on loss of the last recovery path.
    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    const PATH: &str = "/StatusNotifierWatcher";
    struct Watcher {
        connection: gio::DBusConnection,
        close_handler: Option<glib::SignalHandlerId>,
        subscriptions: Vec<gio::SignalSubscription>,
    }

    impl Drop for Watcher {
        fn drop(&mut self) {
            self.subscriptions.clear();
            if let Some(handler) = self.close_handler.take() {
                self.connection.disconnect(handler);
            }
        }
    }

    thread_local! {
        static WATCH: RefCell<Option<Watcher>> = const { RefCell::new(None) };
    }

    fn unavailable(app: &AppHandle) {
        let session = app.state::<DesktopSession>();
        session.tray_ready.store(false, Ordering::Release);
        if session.hidden.load(Ordering::Acquire) {
            reopen(app, false);
        }
    }

    fn refresh(app: &AppHandle, connection: &gio::DBusConnection, lost: bool) {
        let session = app.state::<DesktopSession>();
        let epoch = session
            .watcher_epoch
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        if lost {
            unavailable(app);
        }
        let app = app.clone();
        let connection = connection.clone();
        glib::MainContext::default().spawn_local(async move {
            let parameters = (WATCHER, "IsStatusNotifierHostRegistered").to_variant();
            let ready = connection
                .call_future(
                    Some(WATCHER),
                    PATH,
                    "org.freedesktop.DBus.Properties",
                    "Get",
                    Some(&parameters),
                    None,
                    gio::DBusCallFlags::NO_AUTO_START,
                    1000,
                )
                .await
                .ok()
                .and_then(|result| result.get::<(glib::Variant,)>())
                .and_then(|(value,)| value.get::<bool>())
                == Some(true);
            let session = app.state::<DesktopSession>();
            if session.quitting.load(Ordering::Acquire)
                || session.watcher_epoch.load(Ordering::Acquire) != epoch
            {
                return;
            }
            if ready && install_tray(&app).is_ok() {
                session.tray_ready.store(true, Ordering::Release);
            } else {
                unavailable(&app);
            }
        });
    }

    pub(super) fn watch(app: &AppHandle) {
        let app = app.clone();
        glib::MainContext::default().spawn_local(async move {
            let Ok(connection) = gio::bus_get_future(gio::BusType::Session).await else {
                return;
            };
            if app
                .state::<DesktopSession>()
                .quitting
                .load(Ordering::Acquire)
            {
                return;
            }
            let mut subscriptions = Vec::new();
            let route = app.clone();
            subscriptions.push(connection.subscribe_to_signal(
                Some("org.freedesktop.DBus"),
                Some("org.freedesktop.DBus"),
                Some("NameOwnerChanged"),
                Some("/org/freedesktop/DBus"),
                Some(WATCHER),
                gio::DBusSignalFlags::NONE,
                move |signal| refresh(&route, signal.connection, true),
            ));
            for (member, lost) in [
                ("StatusNotifierHostRegistered", false),
                ("StatusNotifierHostUnregistered", true),
            ] {
                let route = app.clone();
                subscriptions.push(connection.subscribe_to_signal(
                    Some(WATCHER),
                    Some(WATCHER),
                    Some(member),
                    Some(PATH),
                    None,
                    gio::DBusSignalFlags::NONE,
                    move |signal| refresh(&route, signal.connection, lost),
                ));
            }
            let route = app.clone();
            let close_handler = connection.connect_closed(move |_, _, _| {
                let app = route.clone();
                // A disappearing bus invalidates any outstanding positive
                // receipt. Reopen only on the native main thread.
                route
                    .state::<DesktopSession>()
                    .watcher_epoch
                    .fetch_add(1, Ordering::AcqRel);
                let _ = route.run_on_main_thread(move || unavailable(&app));
            });
            WATCH.with(|slot| {
                *slot.borrow_mut() = Some(Watcher {
                    connection: connection.clone(),
                    close_handler: Some(close_handler),
                    subscriptions,
                })
            });
            refresh(&app, &connection, false);
        });
    }

    pub(super) fn stop() {
        WATCH.with(|slot| *slot.borrow_mut() = None);
    }
}
