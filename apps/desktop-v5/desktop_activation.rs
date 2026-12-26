//! Focus-only installed Home activation. The fixed session-scoped channel
//! never accepts argv, URLs, workspace paths, settings, commands or tokens.
//! Explicit profile clients and inherited Core observation are independent.
use std::sync::{Arc, OnceLock};
use tauri::AppHandle;

pub(crate) type Target = Arc<OnceLock<AppHandle>>;

pub(crate) enum Instance {
    Independent,
    Primary { _owner: platform::Owner },
    Presented,
}

impl Instance {
    pub(crate) fn claim(hosted: bool, target: Target) -> Result<Self, ()> {
        if !hosted || !crate::desktop_os_preferences::installed() {
            return Ok(Self::Independent);
        }
        platform::claim(target)
    }
}

fn present(target: &Target) {
    // A second launch during bootstrap cannot create an early window. Once
    // ready, only the existing local Home is eligible. No new Core/lease.
    if let Some(app) = target.get() {
        crate::desktop_session::present_existing(app);
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use glib::variant::ToVariant;
    use gtk::{gio, glib};
    use std::os::unix::fs::MetadataExt;

    const BUS: &str = "org.freedesktop.DBus";
    const BUS_PATH: &str = "/org/freedesktop/DBus";
    const HOME: &str = "dev.comgu.NativeHome5";
    const PATH: &str = "/dev/comgu/NativeHome5";
    const METHOD: &str = "Present";
    const XML: &str =
        "<node><interface name='dev.comgu.NativeHome5'><method name='Present'/></interface></node>";

    pub(crate) struct Owner {
        connection: gio::DBusConnection,
        registration: Option<gio::RegistrationId>,
    }

    impl Drop for Owner {
        fn drop(&mut self) {
            if let Some(id) = self.registration.take() {
                let _ = self.connection.unregister_object(id);
            }
            let _ = bus_call(&self.connection, "ReleaseName", &(HOME,).to_variant());
        }
    }

    fn bus_call(
        bus: &gio::DBusConnection,
        method: &str,
        params: &glib::Variant,
    ) -> Result<glib::Variant, ()> {
        bus.call_sync(
            Some(BUS),
            BUS_PATH,
            BUS,
            method,
            Some(params),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            700,
            None::<&gio::Cancellable>,
        )
        .map_err(|_| ())
    }

    // Use a unique bus name, never a movable well-known name for peer
    // qualification. The installed process must be the same file and uid.
    fn same_install(bus: &gio::DBusConnection, peer: &str) -> bool {
        if !peer.starts_with(':') {
            return false;
        }
        let p = (peer,).to_variant();
        let uid = bus_call(bus, "GetConnectionUnixUser", &p)
            .ok()
            .and_then(|v| v.get::<(u32,)>());
        if uid != Some((rustix::process::geteuid().as_raw(),)) {
            return false;
        }
        let Some((pid,)) = bus_call(bus, "GetConnectionUnixProcessID", &p)
            .ok()
            .and_then(|v| v.get::<(u32,)>())
        else {
            return false;
        };
        let (Ok(ours), Ok(theirs)) = (
            std::fs::metadata("/proc/self/exe"),
            std::fs::metadata(format!("/proc/{pid}/exe")),
        ) else {
            return false;
        };
        ours.dev() == theirs.dev() && ours.ino() != 0 && ours.ino() == theirs.ino()
    }

    pub(super) fn claim(target: Target) -> Result<Instance, ()> {
        let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>) else {
            // Noninteractive/minimal sessions may have no session bus. No
            // alternate unauthenticated socket or duplicated Core authority.
            return Ok(Instance::Independent);
        };
        let info = gio::DBusNodeInfo::for_xml(XML)
            .map_err(|_| ())?
            .lookup_interface(HOME)
            .ok_or(())?;
        // Register the object before acquiring its unique name; a concurrent
        // launch will never find an owner that has not registered Present.
        let registration = bus
            .register_object(PATH, &info)
            .method_call(move |bus, sender, _, interface, method, args, invocation| {
                if interface == Some(HOME)
                    && method == METHOD
                    && args.get::<()>().is_some()
                    && sender.is_some_and(|peer| same_install(&bus, peer))
                {
                    present(&target);
                    invocation.return_value(None);
                } else {
                    invocation
                        .return_dbus_error("dev.comgu.NativeHome5.Refused", "Activation refused");
                }
            })
            .build()
            .map_err(|_| ())?;
        // DBus NAME_FLAG_DO_NOT_QUEUE. This process never queues for another
        // primary's authority or displaces a running owner.
        let request = bus_call(&bus, "RequestName", &(HOME, 4u32).to_variant())
            .ok()
            .and_then(|v| v.get::<(u32,)>());
        match request {
            Some((1,)) => Ok(Instance::Primary {
                _owner: Owner {
                    connection: bus,
                    registration: Some(registration),
                },
            }),
            Some((3,)) => {
                let _ = bus.unregister_object(registration);
                let (peer,) = bus_call(&bus, "GetNameOwner", &(HOME,).to_variant())?
                    .get::<(String,)>()
                    .ok_or(())?;
                if !same_install(&bus, &peer) {
                    return Err(());
                }
                bus.call_sync(
                    Some(&peer),
                    PATH,
                    HOME,
                    METHOD,
                    None,
                    None,
                    gio::DBusCallFlags::NO_AUTO_START,
                    2500,
                    None::<&gio::Cancellable>,
                )
                .map_err(|_| ())?;
                Ok(Instance::Presented)
            }
            _ => {
                let _ = bus.unregister_object(registration);
                Err(())
            }
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)] // Closed Win32 local, logon-scoped, signal-only event.
mod platform {
    use super::*;
    use std::{
        mem::{size_of, size_of_val},
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr::{null, null_mut},
        sync::atomic::{AtomicBool, Ordering},
    };
    use windows_sys::Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, LocalFree, SetLastError,
            WAIT_OBJECT_0,
        },
        Security::{
            Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT},
            EqualSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, TOKEN_QUERY,
            TOKEN_STATISTICS, TOKEN_USER, TokenStatistics, TokenUser,
        },
        System::Threading::{
            CreateEventW, GetCurrentProcess, INFINITE, OpenProcessToken, SetEvent,
            WaitForSingleObject,
        },
    };

    pub(crate) struct Owner {
        event: Arc<OwnedHandle>,
        closing: Arc<AtomicBool>,
    }

    impl Drop for Owner {
        fn drop(&mut self) {
            self.closing.store(true, Ordering::Release);
            // SAFETY: the wait thread and guard share a live event handle.
            unsafe {
                SetEvent(self.event.as_raw_handle());
            }
        }
    }

    fn token() -> Result<OwnedHandle, ()> {
        let mut token = null_mut();
        // SAFETY: only the current process query-only token is opened.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(());
        }
        Ok(unsafe { OwnedHandle::from_raw_handle(token) })
    }

    fn logon_event_name(token: &OwnedHandle) -> Result<Vec<u16>, ()> {
        let mut stats = TOKEN_STATISTICS::default();
        let mut len = 0;
        let capacity = size_of::<TOKEN_STATISTICS>() as u32;
        // SAFETY: aligned fixed-size TOKEN_STATISTICS storage, owned token.
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenStatistics,
                (&raw mut stats).cast(),
                capacity,
                &mut len,
            )
        } == 0
            || len != capacity
        {
            return Err(());
        }
        Ok(format!(
            r"Local\ComGu5Native.Home.{}.{:08x}",
            stats.AuthenticationId.HighPart, stats.AuthenticationId.LowPart
        )
        .encode_utf16()
        .chain([0])
        .collect())
    }

    fn same_owner(event: &OwnedHandle, token: &OwnedHandle) -> bool {
        // TokenUser is a TOKEN_USER plus its variable SID (68 bytes at
        // most). usize storage supplies pointer alignment, without retaining
        // or printing any SID or credential.
        let mut user = [0usize; 64];
        let mut len = 0;
        let mut owner = null_mut();
        let mut security = null_mut();
        // SAFETY: bounded aligned output, live handles, owner descriptor is
        // OS-allocated and released only after consulting its embedded SID.
        unsafe {
            if GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                user.as_mut_ptr().cast(),
                size_of_val(&user) as u32,
                &mut len,
            ) == 0
                || (len as usize) < size_of::<TOKEN_USER>()
            {
                return false;
            }
            if GetSecurityInfo(
                event.as_raw_handle(),
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut security,
            ) != ERROR_SUCCESS
            {
                return false;
            }
            let expected = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
            let same = !security.is_null()
                && !owner.is_null()
                && !expected.is_null()
                && EqualSid(expected, owner) != 0;
            if !security.is_null() {
                LocalFree(security);
            }
            same
        }
    }

    pub(super) fn claim(target: Target) -> Result<Instance, ()> {
        let token = token()?;
        let name = logon_event_name(&token)?;
        // SAFETY: fixed Local namespace with OS logon LUID; default token
        // ACL, non-inheritable event, no global or remote pipe/listener.
        // Keep the handle live before inspecting any other Win32 API.
        let (raw, existing) = unsafe {
            SetLastError(0);
            let handle = CreateEventW(null(), 0, 0, name.as_ptr());
            (handle, GetLastError() == ERROR_ALREADY_EXISTS)
        };
        if raw.is_null() {
            return Err(());
        }
        let event = Arc::new(unsafe { OwnedHandle::from_raw_handle(raw) });
        if existing {
            if !same_owner(&event, &token) {
                return Err(());
            }
            // SAFETY: exact owned signal-only event. No payload or inherited
            // handles are exchanged; Core permissions stay independent.
            if unsafe { SetEvent(event.as_raw_handle()) } == 0 {
                return Err(());
            }
            return Ok(Instance::Presented);
        }
        let closing = Arc::new(AtomicBool::new(false));
        let waiter = event.clone();
        let stop = closing.clone();
        std::thread::Builder::new()
            .name("comgu-home-activation".into())
            .spawn(move || {
                // An early request is coalesced into the one initial Home show.
                // Dispatch through the native event loop, never create a window.
                while unsafe { WaitForSingleObject(waiter.as_raw_handle(), INFINITE) }
                    == WAIT_OBJECT_0
                {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    if let Some(app) = target.get() {
                        let ready = target.clone();
                        let _ = app.run_on_main_thread(move || present(&ready));
                    }
                }
            })
            .map_err(|_| ())?;
        Ok(Instance::Primary {
            _owner: Owner { event, closing },
        })
    }
}
