//! Pure Linux screen-lock and security-prompt policy.
//!
//! Kept free of D-Bus, X11 and `/proc` I/O so the session matching, lock
//! classification, admission rules and prompt-owner matching are unit-tested
//! on every host, not only on Linux.

use crate::DriverError;

pub const SCREEN_LOCKED_CODE: &str = "SCREEN_LOCKED";
pub const SECURITY_PROMPT_PROTECTED: &str = "SECURITY_PROMPT_PROTECTED";
pub const ENUMERATION_UNAVAILABLE_OWNER: &str = "linux_security_prompt_enumeration_unavailable";

/// A well-known session D-Bus screensaver endpoint exposing `GetActive() -> b`
/// on an interface matching `service`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenSaverService {
    pub service: &'static str,
    pub path: &'static str,
}

const GNOME: ScreenSaverService = ScreenSaverService {
    service: "org.gnome.ScreenSaver",
    path: "/org/gnome/ScreenSaver",
};
const FREEDESKTOP: ScreenSaverService = ScreenSaverService {
    service: "org.freedesktop.ScreenSaver",
    path: "/org/freedesktop/ScreenSaver",
};
const CINNAMON: ScreenSaverService = ScreenSaverService {
    service: "org.cinnamon.ScreenSaver",
    path: "/org/cinnamon/ScreenSaver",
};
const MATE: ScreenSaverService = ScreenSaverService {
    service: "org.mate.ScreenSaver",
    path: "/org/mate/ScreenSaver",
};
const XFCE: ScreenSaverService = ScreenSaverService {
    service: "org.xfce.ScreenSaver",
    path: "/org/xfce/ScreenSaver",
};

const ALL_SERVICES: [ScreenSaverService; 5] = [GNOME, FREEDESKTOP, CINNAMON, MATE, XFCE];

/// Return every supported screensaver service in priority order, starting
/// with services hinted by the desktop variables and always including the
/// remaining endpoints so stripped desktop variables still probe GNOME and
/// peers.
#[must_use]
pub fn candidate_services(desktop_vars: &[Option<&str>]) -> Vec<ScreenSaverService> {
    let mut ordered = Vec::with_capacity(ALL_SERVICES.len());
    let mut push_unique = |service: ScreenSaverService| {
        if !ordered.contains(&service) {
            ordered.push(service);
        }
    };
    for raw in desktop_vars.iter().flatten() {
        for token in raw.split([':', ';', ',']).map(str::trim) {
            if token.is_empty() {
                continue;
            }
            let lower = token.to_ascii_lowercase();
            if lower.contains("gnome")
                || lower == "unity"
                || lower.contains("budgie")
                || lower == "pantheon"
            {
                push_unique(GNOME);
            } else if lower.contains("cinnamon") {
                push_unique(CINNAMON);
            } else if lower == "mate" {
                push_unique(MATE);
            } else if lower.contains("xfce") {
                push_unique(XFCE);
            } else if lower == "kde" || lower.contains("plasma") || lower == "lxqt" {
                push_unique(FREEDESKTOP);
            }
        }
    }
    for service in ALL_SERVICES {
        push_unique(service);
    }
    ordered
}

/// Normalize an X11 `DISPLAY` specification by trimming whitespace and
/// dropping a trailing numeric `.screen` suffix after the last `:`.
#[must_use]
pub fn normalize_x11_display(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let Some(colon) = trimmed.rfind(':') else {
        return Some(trimmed.to_owned());
    };
    let after_colon = &trimmed[colon + 1..];
    if let Some((display_num, screen_num)) = after_colon.rsplit_once('.') {
        if !display_num.is_empty()
            && !screen_num.is_empty()
            && display_num.bytes().all(|byte| byte.is_ascii_digit())
            && screen_num.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Some(format!("{}:{display_num}", &trimmed[..colon]));
        }
    }
    Some(trimmed.to_owned())
}

/// Extract a non-empty UTF-8 variable value from a NUL-separated Linux
/// `/proc/<pid>/environ` blob.
#[must_use]
pub fn env_var_from_environ(environ: &[u8], key: &[u8]) -> Option<String> {
    for entry in environ.split(|&byte| byte == 0) {
        let Some(rest) = entry.strip_prefix(key) else {
            continue;
        };
        let Some(value) = rest.strip_prefix(b"=") else {
            continue;
        };
        let Ok(text) = std::str::from_utf8(value) else {
            continue;
        };
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    None
}

/// Identity of the driver process requesting lock-state admission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallerIdentity {
    pub uid: u32,
    pub logind_session: Option<String>,
    pub display: Option<String>,
    pub wayland_display: Option<String>,
    pub xdg_session_id: Option<String>,
    pub is_x11: bool,
}

impl CallerIdentity {
    /// Whether X11 display comparison alone determines whether an owner
    /// matches this caller.
    #[must_use]
    pub fn has_definite_x11_display_decision(&self, owner_display: Option<&str>) -> bool {
        self.is_x11
            && self
                .display
                .as_deref()
                .and_then(normalize_x11_display)
                .is_some()
            && owner_display.and_then(normalize_x11_display).is_some()
    }
}

/// Identity of the D-Bus connection owning a screensaver well-known name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerIdentity {
    pub uid: Option<u32>,
    pub logind_session: Option<String>,
    pub display: Option<String>,
    pub wayland_display: Option<String>,
    pub session_type: Option<String>,
}

/// Whether a screensaver bus owner belongs to the caller's graphical session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerMatch {
    Match,
    OtherSession,
    DifferentUser,
}

/// Decide whether a screensaver owner on the session bus governs the caller's
/// session. A headless `Xvfb` display beside a locked desktop session must
/// never inherit the desktop's lock.
#[must_use]
pub fn owner_matches_caller(caller: &CallerIdentity, owner: &OwnerIdentity) -> OwnerMatch {
    if owner.uid.is_some_and(|uid| uid != caller.uid) {
        return OwnerMatch::DifferentUser;
    }
    let caller_disp = caller.display.as_deref().and_then(normalize_x11_display);
    let owner_disp = owner.display.as_deref().and_then(normalize_x11_display);
    let caller_wl = caller
        .wayland_display
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let owner_wl = owner
        .wayland_display
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    if caller.is_x11 {
        if let (Some(caller_display), Some(owner_display)) = (&caller_disp, &owner_disp) {
            if caller_display != owner_display {
                return OwnerMatch::OtherSession;
            }
        }
    } else if let (Some(caller_wayland), Some(owner_wayland)) = (caller_wl, owner_wl) {
        if caller_wayland != owner_wayland {
            return OwnerMatch::OtherSession;
        }
    }

    if let (Some(caller_session), Some(owner_session)) =
        (&caller.logind_session, &owner.logind_session)
    {
        if caller_session == owner_session {
            return OwnerMatch::Match;
        }
        if caller.is_x11 && caller_disp.is_some() && owner_disp == caller_disp {
            return OwnerMatch::Match;
        }
        if !caller.is_x11 && caller_wl.is_some() && owner_wl == caller_wl {
            return OwnerMatch::Match;
        }
        return OwnerMatch::OtherSession;
    }

    if caller.is_x11
        && owner_disp.is_none()
        && (owner_wl.is_some()
            || owner
                .session_type
                .as_deref()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("wayland")))
    {
        return OwnerMatch::OtherSession;
    }

    OwnerMatch::Match
}

/// Summary of one `org.freedesktop.login1.Session` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogindSession {
    pub id: String,
    pub path: String,
    pub uid: u32,
    pub display: Option<String>,
    pub session_type: String,
    pub state: String,
    pub locked_hint: Option<bool>,
}

fn is_graphical_session_type(kind: &str) -> bool {
    kind.eq_ignore_ascii_case("x11") || kind.eq_ignore_ascii_case("wayland")
}

/// Resolve `LockedHint` for the caller's target graphical session from a list
/// of `logind` sessions. Returns `None` when no matching graphical session
/// applies (for example a headless `Xvfb` session with no logind entry).
#[must_use]
pub fn select_logind_locked(caller: &CallerIdentity, sessions: &[LogindSession]) -> Option<bool> {
    let caller_disp = caller.display.as_deref().and_then(normalize_x11_display);
    let active: Vec<&LogindSession> = sessions
        .iter()
        .filter(|session| {
            session.uid == caller.uid && !session.state.eq_ignore_ascii_case("closing")
        })
        .collect();

    if let Some(caller_path) = caller.logind_session.as_deref() {
        if let Some(session) = active
            .iter()
            .copied()
            .find(|session| session.path == caller_path)
        {
            let session_disp = session.display.as_deref().and_then(normalize_x11_display);
            if is_graphical_session_type(&session.session_type) || session_disp.is_some() {
                if caller.is_x11 && caller_disp.is_some() && session_disp.is_some() {
                    if caller_disp == session_disp {
                        return session.locked_hint;
                    }
                } else {
                    return session.locked_hint;
                }
            }
        }
    }

    if let Some(target_display) = caller_disp.as_deref() {
        let mut saw_unlocked = false;
        for session in &active {
            if !is_graphical_session_type(&session.session_type) {
                continue;
            }
            let session_disp = session.display.as_deref().and_then(normalize_x11_display);
            if session_disp.as_deref() != Some(target_display) {
                continue;
            }
            match session.locked_hint {
                Some(true) => return Some(true),
                Some(false) => saw_unlocked = true,
                None => {}
            }
        }
        if saw_unlocked {
            return Some(false);
        }
        if caller.is_x11 {
            return None;
        }
    }

    if !caller.is_x11 {
        if let Some(session_id) = caller
            .xdg_session_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            if let Some(session) = active
                .iter()
                .copied()
                .find(|session| session.id == session_id)
            {
                if is_graphical_session_type(&session.session_type) {
                    return session.locked_hint;
                }
            }
        }
    }

    None
}

/// Outcome of probing a single owned screensaver well-known name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceProbe {
    Active(bool),
    Unsupported,
    OtherSession,
    Failed(String),
}

/// Whether the session D-Bus was reached for probing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionBusStatus {
    Connected,
    Absent(String),
    Failed(String),
}

/// Result of probing the session's screen-lock state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockState {
    Locked(String),
    Unlocked,
    Unavailable(String),
    Unknown(String),
}

/// What an operation addresses when evaluated against [`LockState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockScope {
    WindowInput,
    TargetBoundInput,
    DesktopInput,
    Capture,
}

/// Classify a D-Bus method error from querying a screensaver service.
#[must_use]
pub fn classify_service_error(error_name: Option<&str>, detail: String) -> ServiceProbe {
    match error_name {
        Some(
            "org.freedesktop.DBus.Error.NameHasNoOwner"
            | "org.freedesktop.DBus.Error.ServiceUnknown"
            | "org.freedesktop.DBus.Error.UnknownMethod"
            | "org.freedesktop.DBus.Error.UnknownObject"
            | "org.freedesktop.DBus.Error.UnknownInterface",
        ) => ServiceProbe::Unsupported,
        _ => ServiceProbe::Failed(detail),
    }
}

/// Combine all matching screensaver probe results with `logind`'s
/// `LockedHint` fallback and the session-bus status into one [`LockState`].
#[must_use]
pub fn classify_lock(
    service_probes: &[(&str, ServiceProbe)],
    logind_locked: Option<bool>,
    session_bus_status: &SessionBusStatus,
) -> LockState {
    for (service, probe) in service_probes {
        if let ServiceProbe::Active(true) = probe {
            return LockState::Locked(format!(
                "the session screensaver ({service}) reports itself active"
            ));
        }
    }
    if logind_locked == Some(true) {
        return LockState::Locked(
            "logind reports the session locked (LockedHint=true)".to_string(),
        );
    }
    for (service, probe) in service_probes {
        if let ServiceProbe::Failed(reason) = probe {
            return LockState::Unknown(format!("{service}.GetActive: {reason}"));
        }
    }
    if service_probes
        .iter()
        .any(|(_, probe)| matches!(probe, ServiceProbe::Active(false)))
        || logind_locked == Some(false)
    {
        return LockState::Unlocked;
    }
    match session_bus_status {
        SessionBusStatus::Failed(reason) => LockState::Unknown(reason.clone()),
        SessionBusStatus::Connected => {
            LockState::Unavailable("no matching session screensaver service is owned".to_string())
        }
        SessionBusStatus::Absent(reason) => LockState::Unavailable(reason.clone()),
    }
}

/// Decide whether `locked` admits an operation of `scope`.
///
/// A locked session refuses every scope with `SCREEN_LOCKED`. An unknown live
/// lock source refuses input rather than guessing, while capture stays
/// admitted. An unavailable lock source (headless `Xvfb`, container without
/// D-Bus or `logind`) admits input and capture.
pub fn admit(scope: LockScope, locked: &LockState) -> Result<(), DriverError> {
    match (locked, scope) {
        (LockState::Locked(why), LockScope::Capture) => Err(DriverError::rejected(
            SCREEN_LOCKED_CODE,
            format!(
                "{why}; windows may not be painted while the screen is locked, so no screenshot was captured"
            ),
        )),
        (LockState::Locked(why), _) => Err(DriverError::rejected(
            SCREEN_LOCKED_CODE,
            format!("{why}, so nothing was sent or captured"),
        )),
        (LockState::Unlocked, _) | (LockState::Unknown(_), LockScope::Capture) => Ok(()),
        (LockState::Unknown(why), _) => Err(DriverError::rejected(
            "FOREGROUND_UNAVAILABLE",
            format!(
                "the lock state is unknown ({why}); nothing was sent. Confirm the session is unlocked and retry"
            ),
        )),
        (LockState::Unavailable(_), _) => Ok(()),
    }
}

/// Linux polkit authentication agents and desktop credential prompters whose
/// windows grant privilege escalation or unlock secrets on the user's behalf.
pub const LINUX_PROMPT_OWNERS: &[&str] = &[
    "polkit-gnome-authentication-agent-1",
    "polkit-kde-authentication-agent-1",
    "org.kde.polkit-kde-authentication-agent-1",
    "polkit-mate-authentication-agent-1",
    "lxpolkit",
    "lxqt-policykit-agent",
    "xfce-polkit",
    "hyprpolkitagent",
    "pantheon-agent-polkit",
    "io.elementary.desktop.agent-polkit",
    "soteria",
    "ukui-polkit",
    "polkit-dumb-agent",
    "budgie-polkit-dialog",
    "dde-polkit-agent",
    "gcr-prompter",
    "gcr4-prompter",
    "kwalletd5",
    "kwalletd6",
    "ksecretd",
    "pinentry",
    "pinentry-gtk",
    "pinentry-gtk-2",
    "pinentry-gtk3",
    "pinentry-gtk-3",
    "pinentry-gnome3",
    "pinentry-qt",
    "pinentry-qt5",
    "pinentry-qt6",
    "pinentry-fltk",
    "pinentry-curses",
    "pinentry-tty",
    "ksshaskpass",
    "ssh-askpass",
    "gnome-ssh-askpass",
    "gnome-ssh-askpass2",
    "gnome-ssh-askpass3",
    "ssh-askpass-gnome",
    "seahorse-ssh-askpass",
    "x11-ssh-askpass",
    "lxqt-openssh-askpass",
];

/// Linux keyring and credential prompters (subset of [`LINUX_PROMPT_OWNERS`]).
pub const LINUX_CREDENTIAL_PROMPT_OWNERS: &[&str] = &[
    "gcr-prompter",
    "gcr4-prompter",
    "kwalletd5",
    "kwalletd6",
    "ksecretd",
    "pinentry",
    "pinentry-gtk",
    "pinentry-gtk-2",
    "pinentry-gtk3",
    "pinentry-gtk-3",
    "pinentry-gnome3",
    "pinentry-qt",
    "pinentry-qt5",
    "pinentry-qt6",
    "pinentry-fltk",
    "pinentry-curses",
    "pinentry-tty",
    "ksshaskpass",
    "ssh-askpass",
    "gnome-ssh-askpass",
    "gnome-ssh-askpass2",
    "gnome-ssh-askpass3",
    "ssh-askpass-gnome",
    "seahorse-ssh-askpass",
    "x11-ssh-askpass",
    "lxqt-openssh-askpass",
];

/// Kernel `TASK_COMM_LEN - 1` maximum byte length of `/proc/<pid>/comm`.
pub const LINUX_COMM_MAX_LEN: usize = 15;

/// Process identity fields inspected for a Linux window or PID.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinuxProcessIdentity<'a> {
    pub app_id: Option<&'a str>,
    pub exe: Option<&'a str>,
    pub argv0: Option<&'a str>,
    pub comm: Option<&'a str>,
}

fn matches_linux_owner(owners: &[&str], candidate: &str, allow_comm_truncation: bool) -> bool {
    if candidate.is_empty() {
        return false;
    }
    owners.iter().any(|owner| {
        owner.eq_ignore_ascii_case(candidate)
            || (allow_comm_truncation
                && !owner.contains('.')
                && candidate.len() == LINUX_COMM_MAX_LEN
                && owner.len() > LINUX_COMM_MAX_LEN
                && owner
                    .as_bytes()
                    .get(..LINUX_COMM_MAX_LEN)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(candidate.as_bytes())))
    })
}

fn matching_owner_in<'a>(owners: &[&str], identity: &LinuxProcessIdentity<'a>) -> Option<&'a str> {
    for (candidate, allow_comm_truncation, strip_path) in [
        (identity.exe, false, true),
        (identity.argv0, false, true),
        (identity.app_id, false, false),
        (identity.comm, true, false),
    ] {
        let Some(raw) = candidate else {
            continue;
        };
        let normalized = if strip_path {
            raw.rsplit('/').next().unwrap_or(raw).trim()
        } else {
            raw.trim()
        };
        if matches_linux_owner(owners, normalized, allow_comm_truncation) {
            return Some(normalized);
        }
    }
    None
}

/// Return the first matching Linux prompt owner label (polkit or credential)
/// from `identity`, preferring untruncated `exe`/`argv0`/`app_id` over `comm`.
#[must_use]
pub fn matching_linux_prompt_owner<'a>(identity: &LinuxProcessIdentity<'a>) -> Option<&'a str> {
    matching_owner_in(LINUX_PROMPT_OWNERS, identity)
}

/// Return the first matching Linux keyring or credential prompt owner label
/// from `identity`. Polkit authentication agents are excluded.
#[must_use]
pub fn matching_linux_credential_prompt_owner<'a>(
    identity: &LinuxProcessIdentity<'a>,
) -> Option<&'a str> {
    matching_owner_in(LINUX_CREDENTIAL_PROMPT_OWNERS, identity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_services_put_desktop_hints_first_and_keep_all_endpoints() {
        let gnome = candidate_services(&[Some("ubuntu:GNOME"), None, None]);
        assert_eq!(gnome[0], GNOME);
        assert_eq!(gnome.len(), 5);
        let kde = candidate_services(&[Some("KDE"), None, None]);
        assert_eq!(kde[0], FREEDESKTOP);
        let stripped = candidate_services(&[None, None, None]);
        assert_eq!(stripped.len(), 5);
        assert_eq!(stripped[0], GNOME);
    }

    #[test]
    fn display_normalization_drops_only_numeric_screen_suffixes() {
        assert_eq!(normalize_x11_display(" :0.0 "), Some(":0".to_string()));
        assert_eq!(
            normalize_x11_display("localhost:10.0"),
            Some("localhost:10".to_string())
        );
        assert_eq!(normalize_x11_display(":99"), Some(":99".to_string()));
        assert_eq!(normalize_x11_display("  "), None);
    }

    #[test]
    fn environ_parsing_reads_non_empty_values() {
        let raw = b"DISPLAY=:0\0WAYLAND_DISPLAY=\0XDG_SESSION_TYPE=x11\0";
        assert_eq!(
            env_var_from_environ(raw, b"DISPLAY"),
            Some(":0".to_string())
        );
        assert_eq!(env_var_from_environ(raw, b"WAYLAND_DISPLAY"), None);
        assert_eq!(
            env_var_from_environ(raw, b"XDG_SESSION_TYPE"),
            Some("x11".to_string())
        );
    }

    fn caller_x11(display: &str) -> CallerIdentity {
        CallerIdentity {
            uid: 1000,
            logind_session: None,
            display: Some(display.to_string()),
            wayland_display: None,
            xdg_session_id: None,
            is_x11: true,
        }
    }

    #[test]
    fn owner_matching_isolates_other_users_displays_and_sessions() {
        let caller = caller_x11(":0");
        let same = OwnerIdentity {
            uid: Some(1000),
            logind_session: None,
            display: Some(":0.0".to_string()),
            wayland_display: None,
            session_type: Some("x11".to_string()),
        };
        assert_eq!(owner_matches_caller(&caller, &same), OwnerMatch::Match);

        let other_display = OwnerIdentity {
            display: Some(":99".to_string()),
            ..same.clone()
        };
        assert_eq!(
            owner_matches_caller(&caller, &other_display),
            OwnerMatch::OtherSession
        );

        let other_user = OwnerIdentity {
            uid: Some(1001),
            ..same.clone()
        };
        assert_eq!(
            owner_matches_caller(&caller, &other_user),
            OwnerMatch::DifferentUser
        );

        let wayland_owner = OwnerIdentity {
            display: None,
            wayland_display: Some("wayland-0".to_string()),
            session_type: Some("wayland".to_string()),
            ..same
        };
        assert_eq!(
            owner_matches_caller(&caller, &wayland_owner),
            OwnerMatch::OtherSession
        );
    }

    fn session(id: &str, display: &str, kind: &str, locked: Option<bool>) -> LogindSession {
        LogindSession {
            id: id.to_string(),
            path: format!("/org/freedesktop/login1/session/{id}"),
            uid: 1000,
            display: Some(display.to_string()),
            session_type: kind.to_string(),
            state: "active".to_string(),
            locked_hint: locked,
        }
    }

    #[test]
    fn logind_selection_matches_the_caller_display_only() {
        let caller = caller_x11(":0");
        let sessions = vec![
            session("1", ":0", "x11", Some(true)),
            session("2", ":99", "x11", Some(false)),
        ];
        assert_eq!(select_logind_locked(&caller, &sessions), Some(true));
        let xvfb = caller_x11(":99");
        assert_eq!(select_logind_locked(&xvfb, &sessions), Some(false));
        let unknown = caller_x11(":42");
        assert_eq!(select_logind_locked(&unknown, &sessions), None);
    }

    #[test]
    fn lock_classification_prefers_locked_then_unknown_then_unlocked() {
        let connected = SessionBusStatus::Connected;
        assert!(matches!(
            classify_lock(
                &[("org.gnome.ScreenSaver", ServiceProbe::Active(true))],
                None,
                &connected
            ),
            LockState::Locked(_)
        ));
        assert!(matches!(
            classify_lock(&[], Some(true), &connected),
            LockState::Locked(_)
        ));
        assert!(matches!(
            classify_lock(
                &[(
                    "org.gnome.ScreenSaver",
                    ServiceProbe::Failed("timeout".into())
                )],
                None,
                &connected
            ),
            LockState::Unknown(_)
        ));
        assert_eq!(
            classify_lock(
                &[("org.gnome.ScreenSaver", ServiceProbe::Active(false))],
                None,
                &connected
            ),
            LockState::Unlocked
        );
        assert_eq!(
            classify_lock(&[], Some(false), &connected),
            LockState::Unlocked
        );
        assert!(matches!(
            classify_lock(&[], None, &connected),
            LockState::Unavailable(_)
        ));
        assert!(matches!(
            classify_lock(&[], None, &SessionBusStatus::Absent("no bus".into())),
            LockState::Unavailable(_)
        ));
        assert!(matches!(
            classify_lock(&[], None, &SessionBusStatus::Failed("list failed".into())),
            LockState::Unknown(_)
        ));
    }

    #[test]
    fn admission_refuses_locked_and_unknown_input_but_admits_headless() {
        let locked = LockState::Locked("screensaver active".into());
        for scope in [
            LockScope::WindowInput,
            LockScope::TargetBoundInput,
            LockScope::DesktopInput,
            LockScope::Capture,
        ] {
            let error = admit(scope, &locked).unwrap_err();
            assert_eq!(error.code, SCREEN_LOCKED_CODE);
            assert!(!error.applied);
        }
        let unknown = LockState::Unknown("probe failed".into());
        assert_eq!(
            admit(LockScope::DesktopInput, &unknown).unwrap_err().code,
            "FOREGROUND_UNAVAILABLE"
        );
        assert!(admit(LockScope::Capture, &unknown).is_ok());
        let unavailable = LockState::Unavailable("no lock source".into());
        assert!(admit(LockScope::DesktopInput, &unavailable).is_ok());
        assert!(admit(LockScope::Capture, &unavailable).is_ok());
        assert!(admit(LockScope::DesktopInput, &LockState::Unlocked).is_ok());
    }

    #[test]
    fn prompt_matching_detects_polkit_and_credential_prompts_only() {
        assert_eq!(
            matching_linux_prompt_owner(&LinuxProcessIdentity {
                app_id: Some("polkit-gnome-authentication-agent-1"),
                ..Default::default()
            }),
            Some("polkit-gnome-authentication-agent-1")
        );
        assert_eq!(
            matching_linux_prompt_owner(&LinuxProcessIdentity {
                exe: Some("/usr/bin/pinentry-qt"),
                ..Default::default()
            }),
            Some("pinentry-qt")
        );
        assert_eq!(
            matching_linux_prompt_owner(&LinuxProcessIdentity {
                comm: Some("polkit-gnome-au"),
                ..Default::default()
            }),
            Some("polkit-gnome-au")
        );
        assert_eq!(
            matching_linux_prompt_owner(&LinuxProcessIdentity {
                app_id: Some("polkit-gnome-au"),
                ..Default::default()
            }),
            None
        );
        assert_eq!(
            matching_linux_prompt_owner(&LinuxProcessIdentity {
                app_id: Some("io.elementary.desktop.appcenter"),
                ..Default::default()
            }),
            None
        );
        assert_eq!(
            matching_linux_prompt_owner(&LinuxProcessIdentity {
                app_id: Some("kitty"),
                exe: Some("kitty"),
                argv0: Some("kitty"),
                comm: Some("kitty"),
            }),
            None
        );
        assert_eq!(
            matching_linux_credential_prompt_owner(&LinuxProcessIdentity {
                exe: Some("gcr-prompter"),
                ..Default::default()
            }),
            Some("gcr-prompter")
        );
        assert_eq!(
            matching_linux_credential_prompt_owner(&LinuxProcessIdentity {
                exe: Some("polkit-gnome-authentication-agent-1"),
                ..Default::default()
            }),
            None
        );
    }
}
