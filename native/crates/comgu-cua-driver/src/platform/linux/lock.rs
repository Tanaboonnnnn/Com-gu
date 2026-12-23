//! Linux session screen-lock probe and security-prompt window check.
//!
//! The pure classification, session matching and prompt-owner rules live in
//! `crate::linux_guard`; this module performs the D-Bus, `/proc` and X11 I/O.

use std::collections::HashMap;
use std::time::Duration;

use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use crate::DriverError;
use crate::linux_guard::{
    self, CallerIdentity, ENUMERATION_UNAVAILABLE_OWNER, LinuxProcessIdentity, LockScope,
    LockState, LogindSession, OwnerIdentity, OwnerMatch, SECURITY_PROMPT_PROTECTED,
    ScreenSaverService, ServiceProbe, SessionBusStatus,
};
use crate::payload::Target;
use crate::platform::WindowInfo;

const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn current_uid() -> u32 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self")
        .map(|metadata| metadata.uid())
        .unwrap_or(0)
}

fn connect_session_bus() -> Result<Connection, String> {
    zbus::blocking::connection::Builder::session()
        .and_then(|builder| builder.method_timeout(PROBE_TIMEOUT).build())
        .map_err(|error| format!("session bus unavailable: {error}"))
}

fn connect_system_bus() -> Option<Connection> {
    zbus::blocking::connection::Builder::system()
        .and_then(|builder| builder.method_timeout(PROBE_TIMEOUT).build())
        .ok()
}

fn daemon_call<B, R>(connection: &Connection, method: &str, body: &B) -> zbus::Result<R>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
    R: serde::de::DeserializeOwned + zbus::zvariant::Type,
{
    let reply = connection.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        method,
        body,
    )?;
    reply.body().deserialize()
}

fn list_names(connection: &Connection) -> zbus::Result<Vec<String>> {
    daemon_call(connection, "ListNames", &())
}

fn classify_dbus_error(error: &zbus::Error) -> ServiceProbe {
    let name = match error {
        zbus::Error::MethodError(name, _, _) => Some(name.to_string()),
        zbus::Error::FDO(error) => Some(zbus::DBusError::name(&**error).to_string()),
        _ => None,
    };
    linux_guard::classify_service_error(name.as_deref(), format!("{error}"))
}

fn read_process_display_env(pid: u32) -> (Option<String>, Option<String>, Option<String>) {
    let Ok(raw) = std::fs::read(format!("/proc/{pid}/environ")) else {
        return (None, None, None);
    };
    (
        linux_guard::env_var_from_environ(&raw, b"DISPLAY"),
        linux_guard::env_var_from_environ(&raw, b"WAYLAND_DISPLAY"),
        linux_guard::env_var_from_environ(&raw, b"XDG_SESSION_TYPE"),
    )
}

fn get_session_by_pid(system: &Connection, pid: u32) -> Option<String> {
    let reply = system
        .call_method(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1",
            Some("org.freedesktop.login1.Manager"),
            "GetSessionByPID",
            &(pid,),
        )
        .ok()?;
    let path: OwnedObjectPath = reply.body().deserialize().ok()?;
    Some(path.as_str().to_owned())
}

fn list_user_logind_sessions(system: &Connection, uid: u32) -> Vec<LogindSession> {
    let reply = match system.call_method(
        Some("org.freedesktop.login1"),
        "/org/freedesktop/login1",
        Some("org.freedesktop.login1.Manager"),
        "ListSessions",
        &(),
    ) {
        Ok(reply) => reply,
        Err(_) => return Vec::new(),
    };
    let raw: Vec<(String, u32, String, String, OwnedObjectPath)> = match reply.body().deserialize()
    {
        Ok(sessions) => sessions,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    for (id, session_uid, _user, _seat, path) in raw {
        if session_uid != uid {
            continue;
        }
        let path_str = path.as_str().to_owned();
        let props_reply = match system.call_method(
            Some("org.freedesktop.login1"),
            path_str.as_str(),
            Some("org.freedesktop.DBus.Properties"),
            "GetAll",
            &("org.freedesktop.login1.Session",),
        ) {
            Ok(reply) => reply,
            Err(_) => continue,
        };
        let props: HashMap<String, OwnedValue> = match props_reply.body().deserialize() {
            Ok(props) => props,
            Err(_) => continue,
        };
        let display = props
            .get("Display")
            .and_then(|value| <&str>::try_from(value).ok())
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned);
        let session_type = props
            .get("Type")
            .and_then(|value| <&str>::try_from(value).ok())
            .unwrap_or_default()
            .to_owned();
        let state = props
            .get("State")
            .and_then(|value| <&str>::try_from(value).ok())
            .unwrap_or_default()
            .to_owned();
        let locked_hint = props
            .get("LockedHint")
            .and_then(|value| bool::try_from(value).ok());
        out.push(LogindSession {
            id,
            path: path_str,
            uid: session_uid,
            display,
            session_type,
            state,
            locked_hint,
        });
    }
    out
}

struct LogindCache {
    system_attempted: bool,
    system: Option<Connection>,
    caller_session_loaded: bool,
    sessions_loaded: bool,
    sessions: Vec<LogindSession>,
}

impl LogindCache {
    fn system(&mut self) -> Option<&Connection> {
        if !self.system_attempted {
            self.system_attempted = true;
            self.system = connect_system_bus();
        }
        self.system.as_ref()
    }

    fn ensure_caller_session(&mut self, caller: &mut CallerIdentity) {
        if self.caller_session_loaded {
            return;
        }
        self.caller_session_loaded = true;
        if let Some(system) = self.system.as_ref() {
            caller.logind_session = get_session_by_pid(system, std::process::id());
        }
    }

    fn ensure_sessions(&mut self, uid: u32) {
        if self.sessions_loaded {
            return;
        }
        self.sessions_loaded = true;
        if let Some(system) = self.system.as_ref() {
            self.sessions = list_user_logind_sessions(system, uid);
        }
    }

    fn populate_owner(
        &mut self,
        caller: &mut CallerIdentity,
        owner_pid: u32,
        owner: &mut OwnerIdentity,
    ) {
        let Some(system) = self.system.as_ref() else {
            return;
        };
        let owner_session = get_session_by_pid(system, owner_pid);
        self.ensure_caller_session(caller);
        owner.logind_session = owner_session;
        if let Some(owner_path) = owner.logind_session.as_deref() {
            if owner.display.is_none() || owner.session_type.is_none() {
                self.ensure_sessions(caller.uid);
                if let Some(session) = self
                    .sessions
                    .iter()
                    .find(|session| session.path == owner_path)
                {
                    if owner.display.is_none() {
                        owner.display = session.display.clone();
                    }
                    if owner.session_type.is_none() && !session.session_type.is_empty() {
                        owner.session_type = Some(session.session_type.clone());
                    }
                }
            }
        }
    }

    fn locked_hint(&mut self, caller: &mut CallerIdentity) -> Option<bool> {
        self.system()?;
        self.ensure_caller_session(caller);
        self.ensure_sessions(caller.uid);
        linux_guard::select_logind_locked(caller, &self.sessions)
    }
}

fn query_get_active(
    session: &Connection,
    owner: &str,
    candidate: ScreenSaverService,
) -> ServiceProbe {
    let reply = match session.call_method(
        Some(owner),
        candidate.path,
        Some(candidate.service),
        "GetActive",
        &(),
    ) {
        Ok(reply) => reply,
        Err(error) => return classify_dbus_error(&error),
    };
    match reply.body().deserialize::<bool>() {
        Ok(active) => ServiceProbe::Active(active),
        Err(error) => ServiceProbe::Failed(format!("invalid GetActive reply: {error}")),
    }
}

fn probe_service(
    session: &Connection,
    logind: &mut LogindCache,
    caller: &mut CallerIdentity,
    candidate: ScreenSaverService,
) -> ServiceProbe {
    let owner = match daemon_call::<_, String>(session, "GetNameOwner", &(candidate.service,)) {
        Ok(owner) => owner,
        Err(error) => return classify_dbus_error(&error),
    };
    let owner_uid =
        match daemon_call::<_, u32>(session, "GetConnectionUnixUser", &(owner.as_str(),)) {
            Ok(uid) => uid,
            Err(error) => return classify_dbus_error(&error),
        };
    let owner_pid =
        match daemon_call::<_, u32>(session, "GetConnectionUnixProcessID", &(owner.as_str(),)) {
            Ok(pid) => pid,
            Err(error) => return classify_dbus_error(&error),
        };
    if owner_pid != std::process::id() {
        let (display, wayland_display, session_type) = read_process_display_env(owner_pid);
        let mut identity = OwnerIdentity {
            uid: Some(owner_uid),
            logind_session: None,
            display,
            wayland_display,
            session_type,
        };
        let pure_wayland_owner = caller.is_x11
            && identity.display.is_none()
            && (identity.wayland_display.is_some()
                || identity
                    .session_type
                    .as_deref()
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("wayland")));
        let needs_logind = owner_uid == caller.uid
            && !caller.has_definite_x11_display_decision(identity.display.as_deref())
            && !pure_wayland_owner;
        if needs_logind {
            logind.populate_owner(caller, owner_pid, &mut identity);
        }
        if linux_guard::owner_matches_caller(caller, &identity) != OwnerMatch::Match {
            return ServiceProbe::OtherSession;
        }
    }
    query_get_active(session, &owner, candidate)
}

/// Probe the session's screen-lock state across owned screensaver services
/// and `systemd-logind`'s `LockedHint` fallback.
pub(crate) fn probe_lock_state(is_x11: bool) -> LockState {
    let xdg_current = env_nonempty("XDG_CURRENT_DESKTOP");
    let xdg_session = env_nonempty("XDG_SESSION_DESKTOP");
    let desktop_session = env_nonempty("DESKTOP_SESSION");
    let candidates = linux_guard::candidate_services(&[
        xdg_current.as_deref(),
        xdg_session.as_deref(),
        desktop_session.as_deref(),
    ]);
    let mut caller = CallerIdentity {
        uid: current_uid(),
        logind_session: None,
        display: env_nonempty("DISPLAY"),
        wayland_display: env_nonempty("WAYLAND_DISPLAY"),
        xdg_session_id: env_nonempty("XDG_SESSION_ID"),
        is_x11,
    };
    let mut logind = LogindCache {
        system_attempted: false,
        system: None,
        caller_session_loaded: false,
        sessions_loaded: false,
        sessions: Vec::new(),
    };
    let session = match connect_session_bus() {
        Ok(session) => session,
        Err(reason) => {
            let logind_locked = logind.locked_hint(&mut caller);
            return linux_guard::classify_lock(
                &[],
                logind_locked,
                &SessionBusStatus::Absent(reason),
            );
        }
    };
    let names = match list_names(&session) {
        Ok(names) => names,
        Err(error) => {
            let logind_locked = logind.locked_hint(&mut caller);
            return linux_guard::classify_lock(
                &[],
                logind_locked,
                &SessionBusStatus::Failed(format!("org.freedesktop.DBus.ListNames: {error}")),
            );
        }
    };
    let mut probes: Vec<(&str, ServiceProbe)> = Vec::new();
    for candidate in &candidates {
        if !names.iter().any(|name| name == candidate.service) {
            continue;
        }
        let probe = probe_service(&session, &mut logind, &mut caller, *candidate);
        let locked_now = matches!(probe, ServiceProbe::Active(true));
        probes.push((candidate.service, probe));
        if locked_now {
            return linux_guard::classify_lock(&probes, None, &SessionBusStatus::Connected);
        }
    }
    let logind_locked = logind.locked_hint(&mut caller);
    linux_guard::classify_lock(&probes, logind_locked, &SessionBusStatus::Connected)
}

fn read_process_identity(pid: u32) -> (Option<String>, Option<String>, Option<String>) {
    let exe = std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .and_then(|path| {
            let name = path.file_name()?.to_str()?;
            let trimmed = name.trim_end_matches(" (deleted)").trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        });
    let argv0 = std::fs::read(format!("/proc/{pid}/cmdline"))
        .ok()
        .and_then(|raw| {
            let first = raw
                .split(|&byte| byte == 0)
                .next()
                .filter(|s| !s.is_empty())?;
            let text = std::str::from_utf8(first).ok()?;
            let base = text.rsplit('/').next().unwrap_or(text).trim();
            (!base.is_empty()).then(|| base.to_owned())
        });
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    (exe, argv0, comm)
}

fn prompt_owner_for(pid: Option<u32>, app_name: &str) -> Option<String> {
    let (exe, argv0, comm) = pid.map(read_process_identity).unwrap_or_default();
    let identity = LinuxProcessIdentity {
        app_id: Some(app_name),
        exe: exe.as_deref(),
        argv0: argv0.as_deref(),
        comm: comm.as_deref(),
    };
    linux_guard::matching_linux_prompt_owner(&identity).map(str::to_owned)
}

fn prompt_owner_for_window(window: &WindowInfo) -> Option<String> {
    prompt_owner_for(window.pid, &window.app_name)
}

fn prompt_refusal(owner: &str) -> DriverError {
    DriverError::rejected(
        SECURITY_PROMPT_PROTECTED,
        format!("{owner} is showing a system security or consent prompt; nothing was sent"),
    )
}

/// Refuse input while a recognized polkit or credential prompt is on screen or
/// directly targeted. X11 window enumeration failure fails closed; Wayland
/// has no window enumeration in this build and is not checked here.
pub(crate) fn check_input_prompt(target: Option<&Target>) -> Result<(), DriverError> {
    if super::current_backend() != super::Backend::X11 {
        return Ok(());
    }
    if let Some(Target::Window { pid: Some(pid), .. }) = target {
        if let Some(owner) = prompt_owner_for(Some(*pid), "") {
            return Err(prompt_refusal(&owner));
        }
    }
    let windows = match super::x11::list_windows(None, false) {
        Ok(windows) => windows,
        Err(_) => return Err(prompt_refusal(ENUMERATION_UNAVAILABLE_OWNER)),
    };
    if let Some(owner) = windows
        .iter()
        .filter(|window| window.is_on_screen)
        .find_map(prompt_owner_for_window)
    {
        return Err(prompt_refusal(&owner));
    }
    if let Some(Target::Window { window_id, .. }) = target {
        if let Some(owner) = windows
            .iter()
            .find(|window| window.window_id == *window_id)
            .and_then(prompt_owner_for_window)
        {
            return Err(prompt_refusal(&owner));
        }
    }
    Ok(())
}

/// Check the session lock state for an operation of `scope`.
pub(crate) fn check_lock(scope: LockScope) -> Result<(), DriverError> {
    let is_x11 = super::current_backend() == super::Backend::X11;
    let state = probe_lock_state(is_x11);
    linux_guard::admit(scope, &state)
}
