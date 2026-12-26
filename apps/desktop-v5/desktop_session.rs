//! Native, local-only desktop preferences and tray lifecycle. Closing to tray
//! never grants access or owns a second Core; ordinary Quit retains the
//! main run_return -> Lifecycle::close bounded shutdown path.
use crate::desktop_os_preferences::{self as os, Preference};
use crate::{desktop_policy, lifecycle::Lifecycle};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, State, WebviewWindow, Window, WindowEvent};

const TRAY_ID: &str = "comgu5-native-tray";
const OPEN_ID: &str = "comgu5-native-open";
const ROUTE_ID: &str = "comgu5-native-setup-route";
const STATUS_ID: &str = "comgu5-native-connection-status";
const QUIT_ID: &str = "comgu5-native-quit";

pub(crate) struct DesktopSession {
    installed_host: bool,
    tray_ready: AtomicBool,
    hidden: AtomicBool,
    quitting: AtomicBool,
    quit_drained: AtomicBool,
    edits: Mutex<()>,
    display: Mutex<DisplayPreferences>,
    route_state: Mutex<TrayRoute>,
    #[cfg(target_os = "linux")]
    watcher_epoch: std::sync::atomic::AtomicU64,
}

#[derive(Serialize)]
pub(crate) struct PreferencesView {
    autostart_available: bool,
    autostart_enabled: bool,
    tray_available: bool,
    close_to_tray: bool,
    update_check_available: bool,
    update_check_on_startup: bool,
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
            route_state: Mutex::new(TrayRoute::Unknown),
            display: Mutex::new(if installed_host {
                DisplayPreferences::stored().unwrap_or_default()
            } else {
                DisplayPreferences::default()
            }),
            #[cfg(target_os = "linux")]
            watcher_epoch: std::sync::atomic::AtomicU64::new(0),
        }
    }

    pub(crate) fn window_theme(&self) -> Theme {
        self.display
            .lock()
            .map(|display| display.theme)
            .unwrap_or_default()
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
        let check_at_startup = if self.installed_host {
            os::read(Preference::CheckAtStartup)
        } else {
            Err(())
        };
        PreferencesView {
            update_check_available: check_at_startup.is_ok(),
            update_check_on_startup: check_at_startup.unwrap_or(false),
            autostart_available: registration.is_ok(),
            autostart_enabled: registration.unwrap_or(false),
            tray_available: close_preference.is_ok() && self.tray_ready.load(Ordering::Acquire),
            close_to_tray: close_preference.unwrap_or(false),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Locale {
    #[default]
    En,
    Th,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Theme {
    #[default]
    Dark,
    Light,
}

impl Theme {
    pub(crate) fn native(self) -> tauri::Theme {
        match self {
            Self::Dark => tauri::Theme::Dark,
            Self::Light => tauri::Theme::Light,
        }
    }
    pub(crate) fn background(self) -> tauri::webview::Color {
        match self {
            Self::Dark => tauri::webview::Color(14, 14, 17, 255),
            Self::Light => tauri::webview::Color(255, 255, 255, 255),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub(crate) struct DisplayPreferences {
    locale: Locale,
    theme: Theme,
}

impl DisplayPreferences {
    fn stored() -> Result<Self, ()> {
        Ok(Self {
            locale: if os::read(Preference::ThaiLocale)? {
                Locale::Th
            } else {
                Locale::En
            },
            theme: if os::read(Preference::LightTheme)? {
                Theme::Light
            } else {
                Theme::Dark
            },
        })
    }

    fn persist(self) -> Result<(), ()> {
        // Two independent non-secret cosmetic settings. Refuse foreign
        // markers and confirm the complete pair before acknowledging a save.
        let old = Self::stored()?;
        if old.locale != self.locale {
            os::write(Preference::ThaiLocale, self.locale == Locale::Th)?;
        }
        if old.theme != self.theme
            && os::write(Preference::LightTheme, self.theme == Theme::Light).is_err()
        {
            if old.locale != self.locale {
                let _ = os::write(Preference::ThaiLocale, old.locale == Locale::Th);
            }
            return Err(());
        }
        (Self::stored()? == self).then_some(()).ok_or(())
    }
}

#[tauri::command]
pub(crate) fn desktop_display_preferences(
    session: State<'_, DesktopSession>,
) -> Result<DisplayPreferences, String> {
    let mut display = session
        .display
        .lock()
        .map_err(|_| "Display preferences unavailable.")?;
    if session.installed_host {
        *display = DisplayPreferences::stored().map_err(|_| "Display preferences unavailable.")?;
    }
    Ok(*display)
}

#[tauri::command]
pub(crate) fn set_desktop_display_preferences(
    window: WebviewWindow,
    session: State<'_, DesktopSession>,
    locale: Locale,
    theme: Theme,
) -> Result<DisplayPreferences, String> {
    if window.label() != "home"
        || !window.is_focused().unwrap_or(false)
        || session.quitting.load(Ordering::Acquire)
    {
        return Err("Display preferences require the local Home window.".into());
    }
    let _edit = session
        .edits
        .try_lock()
        .map_err(|_| "Display preferences busy.")?;
    let preferences = DisplayPreferences { locale, theme };
    let mut display = session
        .display
        .lock()
        .map_err(|_| "Display preferences unavailable.")?;
    if session.installed_host {
        preferences
            .persist()
            .map_err(|_| "Display preferences could not be saved.")?;
    }
    *display = preferences;
    drop(display);
    let _ = window.set_theme(Some(theme.native()));
    let _ = window.set_background_color(Some(theme.background()));
    refresh_labels(window.app_handle());
    Ok(preferences)
}

/// Resize before showing so the taskbar is never covered by a naïvely
/// DIP-sized *client* rect. Wayland compositors can control final position.
pub(crate) fn show_home(home: &WebviewWindow) -> tauri::Result<()> {
    if let (Some(monitor), Ok(outer), Ok(inner)) = (
        home.primary_monitor()
            .ok()
            .flatten()
            .or_else(|| home.current_monitor().ok().flatten()),
        home.outer_size(),
        home.inner_size(),
    ) {
        let work = monitor.work_area();
        if let Some(bounds) = desktop_policy::home_bounds(
            (work.position.x, work.position.y),
            (work.size.width, work.size.height),
            monitor.scale_factor(),
            (
                outer.width.saturating_sub(inner.width),
                outer.height.saturating_sub(inner.height),
            ),
        ) {
            let size = tauri::PhysicalSize::new(bounds.size.0, bounds.size.1);
            let minimum = tauri::PhysicalSize::new(bounds.minimum.0, bounds.minimum.1);
            let _ = home.set_size(size);
            let _ = home.set_min_size(Some(minimum));
            let _ = home.set_position(tauri::PhysicalPosition::new(
                bounds.origin.0,
                bounds.origin.1,
            ));
        }
    }
    home.show()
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
        "update_check_on_startup" => Preference::CheckAtStartup,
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
    if let Some(window) = app.get_webview_window("home")
        && window.show().is_ok()
    {
        session.hidden.store(false, Ordering::Release);
        let _ = window.unminimize();
        if focus {
            let _ = window.set_focus();
        }
    }
}

pub(crate) fn present_existing(app: &AppHandle) {
    // Never steal focus from an active native modal. Reopening Home is
    // visibility only; neither this path nor a signal owns Core authority.
    if app
        .get_webview_window("home")
        .is_some_and(|home| home.is_enabled().unwrap_or(false))
    {
        reopen(app, true);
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

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum TrayRoute {
    #[default]
    Unknown,
    Disconnected,
    Ready,
    Seen,
}

fn tray_route(snapshot: &comgu_local_control::state::ConnectionsStateData) -> TrayRoute {
    // A loopback listener, a Tailscale daemon or a saved checkbox is not a
    // client. Even a genuine MCP request is historical evidence, never a
    // promise that Gemini/GPT or the Internet remains connected now.
    let mut route = TrayRoute::Disconnected;
    for row in &snapshot.channels {
        if row.request_seen
            && row.state == "listening"
            && matches!(
                row.channel.as_str(),
                "chatgpt_core" | "chatgpt_desktop" | "gemini_gateway"
            )
        {
            return TrayRoute::Seen;
        }
        if (matches!(
            row.channel.as_str(),
            "oai_tunnel" | "oai_desktop_tunnel" | "zrok2"
        ) && row.state == "running")
            || (row.channel == "gemini_gateway" && row.state == "listening")
        {
            route = TrayRoute::Ready;
        }
    }
    route
}

impl TrayRoute {
    fn label(self, locale: Locale) -> &'static str {
        match (self, locale) {
            (Self::Unknown, Locale::En) => "Connection status unavailable",
            (Self::Unknown, Locale::Th) => "ยังตรวจสอบสถานะการเชื่อมต่อไม่ได้",
            (Self::Disconnected, Locale::En) => "Not connected",
            (Self::Disconnected, Locale::Th) => "ยังไม่ได้เชื่อมต่อ",
            (Self::Ready, Locale::En) => "Route ready locally",
            (Self::Ready, Locale::Th) => "เส้นทางพร้อมในเครื่อง",
            (Self::Seen, Locale::En) => "MCP request received",
            (Self::Seen, Locale::Th) => "ได้รับคำขอ MCP แล้ว",
        }
    }
}

fn tray_labels(app: &AppHandle) -> (TrayRoute, Locale) {
    let session = app.state::<DesktopSession>();
    let locale = session
        .display
        .lock()
        .map(|display| display.locale)
        .unwrap_or_default();
    let route = session
        .route_state
        .lock()
        .map(|route| *route)
        .unwrap_or_default();
    (route, locale)
}

fn tray_menu(app: &AppHandle, route: TrayRoute, locale: Locale) -> tauri::Result<Menu<tauri::Wry>> {
    let thai = locale == Locale::Th;
    let status = MenuItem::with_id(app, STATUS_ID, route.label(locale), false, None::<&str>)?;
    let open = MenuItem::with_id(
        app,
        OPEN_ID,
        if thai {
            "เปิด ComGu"
        } else {
            "Open ComGu"
        },
        true,
        None::<&str>,
    )?;
    // More than one provider can be enabled. Always pick the intended
    // route in Setup, never publish or revoke all routes from a stale item.
    let manage = matches!(route, TrayRoute::Ready | TrayRoute::Seen);
    let action = match (thai, manage) {
        (true, true) => "จัดการการเชื่อมต่อ…",
        (false, true) => "Manage connections…",
        (true, false) => "เชื่อมต่อ…",
        (false, false) => "Connect…",
    };
    let route_action = MenuItem::with_id(app, ROUTE_ID, action, true, None::<&str>)?;
    let quit = MenuItem::with_id(
        app,
        QUIT_ID,
        if thai {
            "ออกจาก ComGu"
        } else {
            "Quit ComGu"
        },
        true,
        None::<&str>,
    )?;
    let head = PredefinedMenuItem::separator(app)?;
    let tail = PredefinedMenuItem::separator(app)?;
    Menu::with_items(app, &[&status, &head, &open, &route_action, &tail, &quit])
}

fn refresh_labels(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let (route, locale) = tray_labels(app);
    if let Ok(menu) = tray_menu(app, route, locale) {
        let _ = tray.set_menu(Some(menu));
        let _ = tray.set_tooltip(Some(format!("ComGu — {}", route.label(locale))));
    }
}

fn track_route(app: AppHandle) {
    // One bounded, read-only authenticated projection at a time. Hidden
    // WebViews may stop polling entirely. Do not poll when no tray exists.
    // Capture the prior explicit owner opt-in. Changing the checkbox now
    // affects the next launch; revocation before the query is honored.
    let startup_opted_in = os::read(Preference::CheckAtStartup) == Ok(true);
    let _ = std::thread::Builder::new()
        .name("comgu-tray-state".into())
        .spawn(move || {
            let mut startup = desktop_policy::StartupUpdate(startup_opted_in);
            loop {
                let session = app.state::<DesktopSession>();
                if session.quitting.load(Ordering::Acquire) {
                    break;
                }
                let lifecycle = app.state::<Lifecycle>();
                startup.when_owned(
                    lifecycle.controls().0,
                    || os::read(Preference::CheckAtStartup),
                    || {
                        let updater = app.state::<crate::updater::UpdateState>().inner().clone();
                        tauri::async_runtime::spawn_blocking(move || updater.check_at_startup());
                    },
                );
                if session.tray_ready.load(Ordering::Acquire) {
                    let route = if lifecycle.controls().0 {
                        app.state::<crate::activity::ActivityState>()
                            .current_profile()
                            .and_then(|p| crate::activity::connections_state_for(&p).ok())
                            .filter(|_| lifecycle.controls().0)
                            .map_or(TrayRoute::Unknown, |s| tray_route(&s))
                    } else {
                        TrayRoute::Unknown
                    };
                    let changed = session.route_state.lock().is_ok_and(|mut before| {
                        if *before == route {
                            false
                        } else {
                            *before = route;
                            true
                        }
                    });
                    if changed && !session.quitting.load(Ordering::Acquire) {
                        let main = app.clone();
                        let _ = app.run_on_main_thread(move || refresh_labels(&main));
                    }
                }
                std::thread::sleep(std::time::Duration::from_secs(8));
            }
        });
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
    let (route, locale) = tray_labels(app);
    let menu = tray_menu(app, route, locale)?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon.clone())
        .tooltip(format!("ComGu — {}", route.label(locale)))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            if event.id() == OPEN_ID {
                reopen(app, true);
            } else if event.id() == ROUTE_ID {
                reopen(app, true);
                if !app
                    .state::<DesktopSession>()
                    .quitting
                    .load(Ordering::Acquire)
                    && let Some(home) = app.get_webview_window("home")
                {
                    // Fixed local navigation only: no arguments, dynamic script
                    // text, remote URI, new Tauri capability or owner grant.
                    let _ = home.eval("window.dispatchEvent(new Event('comgu-open-setup'))");
                }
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
    track_route(app.clone());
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

#[cfg(test)]
mod tray_tests {
    use super::*;
    use comgu_local_control::state::{ChannelState, ConnectionsStateData};

    #[test]
    fn authenticated_traffic_is_distinct_from_listener_or_running_tunnel() {
        let states = |channel: &str, state: &str, request_seen| ConnectionsStateData {
            channels: vec![ChannelState {
                channel: channel.into(),
                state: state.into(),
                request_seen,
                detail: String::new(),
            }],
        };
        assert!(tray_route(&states("chatgpt_core", "listening", false)) == TrayRoute::Disconnected);
        assert!(tray_route(&states("tailscale", "running", false)) == TrayRoute::Disconnected);
        assert!(tray_route(&states("oai_tunnel", "running", false)) == TrayRoute::Ready);
        assert!(tray_route(&states("gemini_gateway", "listening", true)) == TrayRoute::Seen);
        assert!(tray_route(&states("gemini_gateway", "stopped", true)) == TrayRoute::Disconnected);
        assert_eq!(TrayRoute::Disconnected.label(Locale::Th), "ยังไม่ได้เชื่อมต่อ");
    }

    #[test]
    fn desktop_preferences_default_to_original_en_dark_and_reject_unknown_values() {
        let fresh = DisplayPreferences::default();
        assert_eq!(fresh.locale, Locale::En);
        assert_eq!(fresh.theme, Theme::Dark);
        assert!(serde_json::from_str::<Locale>("\"zz\"").is_err());
        assert!(serde_json::from_str::<Theme>("\"auto\"").is_err());
    }
}
