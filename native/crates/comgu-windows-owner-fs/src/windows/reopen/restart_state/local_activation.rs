//! One native foreground activation for the installed Core's own data only.

mod first_run;

use super::{
    AbsentOwnProfile, ApprovedInstalledV5DefaultsRead, ExistingLocalDefaultsError,
    HeldExistingLocalDefaults, MissingRootUse, OwnLocalDefaultsProbe,
    placement::HeldProgramPlacement, probe_own_local_defaults,
};
use crate::{
    FirstRunRefusal,
    windows::{
        RetainedProfileAnchor,
        foreground_evidence::{Subject, folder, subject},
        fresh_setup::{
            ConfirmedFreshLocalDefaultsError, FreshSetupApprovalError, LocalVolumeName,
            current_foreground, initialize_installed_fresh_local_defaults, local_parts,
            query_local_volume, same_subject,
        },
        setup_state::CommittedFreshLocalDefaults,
        widen,
    },
};
use std::{
    cell::{Cell, RefCell},
    os::windows::io::AsRawHandle,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
};
use windows_sys::Win32::{
    Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM},
    System::{
        LibraryLoader::GetModuleHandleW,
        RemoteDesktop::{ProcessIdToSessionId, WTSGetActiveConsoleSessionId},
        Threading::{GetCurrentProcessId, INFINITE},
    },
    UI::{
        Shell::FOLDERID_LocalAppData,
        WindowsAndMessaging::{
            CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
            GetMessageW, GetSystemMetrics, IsWindowVisible, MSG, MWMO_INPUTAVAILABLE,
            MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW, PostQuitMessage,
            QS_ALLINPUT, RegisterClassW, SM_REMOTECONTROL, SM_REMOTESESSION, SW_SHOWNORMAL,
            ShowWindow, TranslateMessage, UnregisterClassW, WA_INACTIVE, WM_ACTIVATE, WM_APP,
            WM_CLOSE, WM_COMMAND, WM_NCCREATE, WM_NCDESTROY, WM_QUIT, WNDCLASSW, WS_CAPTION,
            WS_SYSMENU,
        },
    },
};

const FOCUSED: u32 = WM_APP + 41;
const CLOSED: u32 = WM_APP + 42;

const PENDING: u8 = 0;
const RESERVED: u8 = 1;
const CANCELLED: u8 = 2;
const MESSAGE_BATCH: usize = 32;

#[derive(Clone, Copy)]
enum WindowState {
    Empty,
    Creating,
    Open(HWND),
    Closed(HWND),
    Retiring,
    Destroyed,
}

thread_local! {
    static WINDOW: Cell<WindowState> = const { Cell::new(WindowState::Empty) };
    static STOP: RefCell<Option<StopSwitch>> = const { RefCell::new(None) };
}

/// Closing-only signal for the one private, same-process owner worker.
/// The window sends no commands and does not authorize any extra operation.
pub struct LocalCoreStop {
    receiver: Receiver<()>,
}

impl LocalCoreStop {
    pub fn wait(self) {
        // The window owns the only sender and never sends a value.
        let _ = self.receiver.recv();
    }
}

struct StopSwitch {
    state: Arc<AtomicU8>,
    _sender: SyncSender<()>,
}

impl Drop for StopSwitch {
    fn drop(&mut self) {
        // Publish cancellation before the only sender is destroyed to wake
        // the owner. Never infer that the underlying NTFS call was cancelled.
        self.state.store(CANCELLED, Ordering::Release);
    }
}

fn close_worker() {
    // No Win32 call or other borrow is made while accessing the TLS slot.
    let switch = STOP.with(|stop| stop.borrow_mut().take());
    drop(switch);
    first_run::disconnect();
}

/// Which same-lease, verified state the dedicated local Core owns.
/// Neither result asserts a live provider, IPC or application readiness.
pub enum LocalCoreDefaults {
    Existing(HeldExistingLocalDefaults),
    Fresh(CommittedFreshLocalDefaults),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalCoreActivationError {
    Existing(ExistingLocalDefaultsError),
    Confirmation(FreshSetupApprovalError),
    Setup(ConfirmedFreshLocalDefaultsError),
}

enum SetupPolicy {
    ExistingOnly,
    OfferOnMissingRoot,
}

// Only the native activation owner can construct this. Still holds the
// read-only parent + exact installed placement and the reserved worker phase.
pub(in crate::windows) struct InstalledFreshOrigin {
    missing: Box<AbsentOwnProfile>,
    state: Arc<AtomicU8>,
}

impl InstalledFreshOrigin {
    pub(in crate::windows) fn revalidate(
        &self,
        owner: &Subject,
        local: &[u16],
        volume: &LocalVolumeName,
    ) -> Result<(), FirstRunRefusal> {
        self.require_reserved()?;
        self.missing.revalidate(owner, local, volume)?;
        self.require_reserved()
    }

    pub(in crate::windows) fn require_reserved(&self) -> Result<(), FirstRunRefusal> {
        if self.state.load(Ordering::Acquire) != RESERVED {
            return Err(FirstRunRefusal::Unavailable);
        }
        Ok(())
    }

    pub(in crate::windows) fn matches_parent(&self, parent: &RetainedProfileAnchor) -> bool {
        self.missing.matches_parent(parent)
    }
}

/// Run the explicit read-only local activation. Existing users see no change
/// of error distinctions and no fresh Setup action.
pub fn run_own_local_core_activation<T: Send + 'static>(
    run: impl FnOnce(HeldExistingLocalDefaults, LocalCoreStop) -> T + Send + 'static,
) -> Result<T, ExistingLocalDefaultsError> {
    let result = run_local(
        SetupPolicy::ExistingOnly,
        move |defaults, stop| match defaults {
            LocalCoreDefaults::Existing(defaults) => Ok(run(defaults, stop)),
            LocalCoreDefaults::Fresh(_) => Err(activation_refused(FirstRunRefusal::Unsafe)),
        },
    );
    result.map_err(|error| match error {
        LocalCoreActivationError::Existing(error) => error,
        _ => ExistingLocalDefaultsError::Admission(FirstRunRefusal::Unavailable),
    })
}

/// Dedicated installed Core action. A checked existing fixed record goes
/// straight to the owner. Only a genuinely absent first root offers a native
/// Setup button. Its one explicit Yes is still separate, with no provider,
/// IPC or live status grant.
pub fn run_own_local_core_start_or_setup<T: Send + 'static>(
    run: impl FnOnce(LocalCoreDefaults, LocalCoreStop) -> T + Send + 'static,
) -> Result<T, LocalCoreActivationError> {
    run_local(SetupPolicy::OfferOnMissingRoot, move |defaults, stop| {
        Ok(run(defaults, stop))
    })
}

fn activation_refused(reason: FirstRunRefusal) -> LocalCoreActivationError {
    LocalCoreActivationError::Existing(ExistingLocalDefaultsError::Admission(reason))
}

fn run_local<T: Send + 'static>(
    policy: SetupPolicy,
    run: impl FnOnce(LocalCoreDefaults, LocalCoreStop) -> Result<T, LocalCoreActivationError>
    + Send
    + 'static,
) -> Result<T, LocalCoreActivationError> {
    use FirstRunRefusal::{Unavailable, Unsafe};
    use LocalCoreActivationError::{Confirmation, Existing, Setup};

    let owner = subject().map_err(|_| activation_refused(Unsafe))?;
    require_current_console(&owner).map_err(activation_refused)?;
    let window = LocalCoreWindow::create().map_err(activation_refused)?;
    window
        .wait_for_own_activation()
        .map_err(activation_refused)?;
    same_subject(&owner).map_err(activation_refused)?;
    require_current_console(&owner).map_err(activation_refused)?;
    window.require_foreground().map_err(activation_refused)?;

    let (offer, intake) = match policy {
        SetupPolicy::ExistingOnly => (None, None),
        SetupPolicy::OfferOnMissingRoot => {
            let handoff = first_run::handoff(&window);
            let (offer, intake) = handoff.map_err(activation_refused)?;
            (Some(offer), Some(intake))
        }
    };
    let state = Arc::new(AtomicU8::new(PENDING));
    let (sender, receiver) = mpsc::sync_channel(0);
    window
        .install_stop(StopSwitch {
            state: Arc::clone(&state),
            _sender: sender,
        })
        .map_err(activation_refused)?;
    let worker = thread::Builder::new()
        .name("comgu-local-core-start".into())
        .spawn(move || {
            let ensure_open = || {
                if state.load(Ordering::Acquire) == CANCELLED {
                    Err(activation_refused(Unavailable))
                } else {
                    Ok(())
                }
            };
            let reserve = || {
                state
                    .compare_exchange(PENDING, RESERVED, Ordering::AcqRel, Ordering::Acquire)
                    .map_err(|_| activation_refused(Unavailable))?;
                ensure_open()
            };
            ensure_open()?;
            require_current_console(&owner).map_err(activation_refused)?;
            same_subject(&owner).map_err(activation_refused)?;
            let local =
                folder(&FOLDERID_LocalAppData).map_err(|_| activation_refused(Unavailable))?;
            let (drive, _) = local_parts(&local).map_err(activation_refused)?;
            let volume = query_local_volume(drive).map_err(activation_refused)?;
            ensure_open()?;
            let program = HeldProgramPlacement::qualify(&owner, &local, &volume)
                .map_err(activation_refused)?;
            let approval = ApprovedInstalledV5DefaultsRead {
                owner,
                local,
                volume,
                program,
            };
            ensure_open()?;
            let missing_root = if intake.is_some() {
                MissingRootUse::RetainForSetup
            } else {
                MissingRootUse::ReportMissing
            };
            let observed = probe_own_local_defaults(approval, missing_root).map_err(Existing)?;
            let defaults = match observed {
                OwnLocalDefaultsProbe::Existing(defaults) => {
                    reserve()?;
                    LocalCoreDefaults::Existing(defaults)
                }
                OwnLocalDefaultsProbe::RootAbsent(missing) => {
                    let Some(intake) = intake else {
                        return Err(Existing(ExistingLocalDefaultsError::Profile(
                            super::ReopenInternalError::Missing,
                        )));
                    };
                    ensure_open()?;
                    let approval = intake.offer_and_wait().map_err(Confirmation)?;
                    reserve()?;
                    let origin = InstalledFreshOrigin {
                        missing,
                        state: Arc::clone(&state),
                    };
                    let defaults = initialize_installed_fresh_local_defaults(approval, origin)
                        .map_err(Setup)?;
                    LocalCoreDefaults::Fresh(defaults)
                }
            };
            ensure_open()?;
            run(defaults, LocalCoreStop { receiver })
        })
        .map_err(|_| activation_refused(Unavailable))?;

    // The same-thread native Close latch disconnects a waiting worker even
    // if Windows is still dispatching the consent modal.
    let event = window.wait_for_close_or_exit(&worker, offer);
    close_worker();
    drop(window);
    // The window and event loop are gone. The worker retains the lease through
    // owner shutdown/join; never wait for a still-needed UI acknowledgment.
    let result = worker.join().map_err(|_| activation_refused(Unavailable))?;
    event.map_err(activation_refused)?;
    result
}

pub(super) fn require_current_console(owner: &Subject) -> Result<(), FirstRunRefusal> {
    let mut session = 0;
    // SAFETY: only the current process ID is used and the out slot is writable.
    if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) } == 0 {
        return Err(FirstRunRefusal::Unavailable);
    }
    // The restriction is scoped to this internal ordinary local action. A
    // guest's own OS console is not treated as remote just for being virtual.
    // SAFETY: the getters observe only the local console/session of this process.
    let (console, remote, shadowed) = unsafe {
        (
            WTSGetActiveConsoleSessionId(),
            GetSystemMetrics(SM_REMOTESESSION),
            GetSystemMetrics(SM_REMOTECONTROL),
        )
    };
    if console == u32::MAX
        || session == 0
        || session != owner.session_id()
        || session != console
        || remote != 0
        || shadowed != 0
    {
        return Err(FirstRunRefusal::Unsafe);
    }
    Ok(())
}

struct CoreClass {
    instance: HINSTANCE,
    name: [u16; 29],
}

impl CoreClass {
    fn register() -> Result<Self, FirstRunRefusal> {
        let name = widen(b"ComGu5Native.Core.LocalStart\0");
        // SAFETY: null means the current executable; no ownership is transferred.
        let instance = unsafe { GetModuleHandleW(null()) };
        if instance.is_null() {
            return Err(FirstRunRefusal::Unavailable);
        }
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: name.as_ptr(),
            ..WNDCLASSW::default()
        };
        // SAFETY: class/name live through the call and function pointer is static.
        if unsafe { RegisterClassW(&class) } == 0 {
            return Err(FirstRunRefusal::Unavailable);
        }
        Ok(Self { instance, name })
    }
}

impl Drop for CoreClass {
    fn drop(&mut self) {
        // SAFETY: our window is destroyed first, on the same thread.
        let _ = unsafe { UnregisterClassW(self.name.as_ptr(), self.instance) };
    }
}

// The HWND and single window slot remain on this one application UI thread.
struct LocalCoreWindow {
    window: HWND,
    _class: CoreClass,
}

impl LocalCoreWindow {
    fn create() -> Result<Self, FirstRunRefusal> {
        let class = CoreClass::register()?;
        if !WINDOW.with(|state| {
            if matches!(state.get(), WindowState::Empty) {
                state.set(WindowState::Creating);
                true
            } else {
                false
            }
        }) {
            return Err(FirstRunRefusal::Unavailable);
        }
        let title = widen(b"ComGu 5 Native Core - Local settings\0");
        // SAFETY: all strings and the class/instance live through creation.
        // No parent, supplied HWND, callback state, WebView, or external message hook.
        let window = unsafe {
            CreateWindowExW(
                0,
                class.name.as_ptr(),
                title.as_ptr(),
                WS_CAPTION | WS_SYSMENU,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                420,
                155,
                null_mut(),
                null_mut(),
                class.instance,
                null(),
            )
        };
        if window.is_null() {
            WINDOW.with(|state| state.set(WindowState::Empty));
            return Err(FirstRunRefusal::Unavailable);
        }
        let owned = Self {
            window,
            _class: class,
        };
        if !is_open(window) {
            return Err(FirstRunRefusal::Unavailable);
        }
        // SAFETY: this is our live window on the same native thread; the
        // return value is the previous visibility, not a success result.
        let _ = unsafe { ShowWindow(owned.window, SW_SHOWNORMAL) };
        // The OS can honor an initial hidden-window startup request. Do not
        // start or wait indefinitely for activation of an unshown window.
        if !is_open(owned.window) || unsafe { IsWindowVisible(owned.window) } == 0 {
            return Err(FirstRunRefusal::Unavailable);
        }
        Ok(owned)
    }

    fn require_foreground(&self) -> Result<(), FirstRunRefusal> {
        if !is_open(self.window) {
            return Err(FirstRunRefusal::Unavailable);
        }
        let current = current_foreground().map_err(|_| FirstRunRefusal::Unsafe)?;
        // SAFETY: self owns the live HWND on this thread.
        if current != self.window || unsafe { IsWindowVisible(self.window) } == 0 {
            return Err(FirstRunRefusal::Unsafe);
        }
        if !is_open(self.window) {
            return Err(FirstRunRefusal::Unavailable);
        }
        Ok(())
    }

    fn install_stop(&self, stop: StopSwitch) -> Result<(), FirstRunRefusal> {
        if !is_open(self.window) {
            return Err(FirstRunRefusal::Unavailable);
        }
        STOP.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.is_some() {
                return Err(FirstRunRefusal::Unavailable);
            }
            *slot = Some(stop);
            Ok(())
        })
    }

    fn wait_for_own_activation(&self) -> Result<(), FirstRunRefusal> {
        if self.require_foreground().is_ok() {
            return Ok(());
        }
        let mut message = MSG::default();
        while is_open(self.window) {
            // SAFETY: message is writable and this HWND belongs to our thread.
            let status = unsafe { GetMessageW(&mut message, self.window, 0, 0) };
            if status <= 0 || !is_open(self.window) {
                return Err(FirstRunRefusal::Unavailable);
            }
            if message.hwnd == self.window
                && message.message == FOCUSED
                && self.require_foreground().is_ok()
            {
                return Ok(());
            }
            // SAFETY: the initialized message was obtained from this window's queue.
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        Err(FirstRunRefusal::Unavailable)
    }

    fn wait_for_close_or_exit<T>(
        &self,
        worker: &JoinHandle<T>,
        setup: Option<first_run::SetupUi>,
    ) -> Result<(), FirstRunRefusal> {
        let event = setup.as_ref().map_or(null_mut(), first_run::SetupUi::event);
        let handle = [worker.as_raw_handle(), event];
        let count = if setup.is_some() { 2 } else { 1 };
        let mut message = MSG::default();
        while is_open(self.window) {
            // SAFETY: the JoinHandle and optional UI event remain live for
            // the complete wait. No handle is transferred or duplicated.
            let observed = unsafe {
                MsgWaitForMultipleObjectsEx(
                    count,
                    handle.as_ptr(),
                    INFINITE,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                )
            };
            if observed == WAIT_OBJECT_0 {
                return Ok(());
            }
            if count == 2 && observed == WAIT_OBJECT_0 + 1 {
                first_run::show_button(self)?;
                continue;
            }
            if observed != WAIT_OBJECT_0 + count {
                return Err(FirstRunRefusal::Unavailable);
            }
            // Bound dispatch work before re-observing actual worker termination.
            for _ in 0..MESSAGE_BATCH {
                // SAFETY: use this dedicated native UI thread's own queue.
                if unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) } == 0 {
                    break;
                }
                if message.message == WM_QUIT || !is_open(self.window) {
                    return Ok(());
                }
                if message.hwnd == self.window || first_run::button_message(message.hwnd) {
                    if first_run::route_keyboard(self.window, &mut message) {
                        continue;
                    }
                    // SAFETY: initialized queued message for our own window or child.
                    unsafe {
                        TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
            }
            if setup.is_some() {
                first_run::deliver_if_requested(self)?;
            }
        }
        Ok(())
    }
}

impl Drop for LocalCoreWindow {
    fn drop(&mut self) {
        if latch_closed(self.window) {
            WINDOW.with(|state| state.set(WindowState::Retiring));
            // SAFETY: same thread, own still-live HWND, before dropping its class.
            let _ = unsafe { DestroyWindow(self.window) };
        }
        first_run::reset_button();
        WINDOW.with(|state| state.set(WindowState::Empty));
    }
}

fn is_open(window: HWND) -> bool {
    WINDOW.with(|state| matches!(state.get(), WindowState::Open(owned) if owned == window))
}

fn latch_closed(window: HWND) -> bool {
    let paired = WINDOW.with(|state| match state.get() {
        WindowState::Open(owned) if owned == window => {
            state.set(WindowState::Closed(window));
            true
        }
        WindowState::Closed(owned) if owned == window => true,
        _ => false,
    });
    if paired {
        close_worker();
    }
    paired
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        WINDOW.with(|state| {
            if matches!(state.get(), WindowState::Creating) {
                state.set(WindowState::Open(window));
            }
        });
    }
    if message == WM_CLOSE && latch_closed(window) {
        // Closure is already latched synchronously. This message only wakes a wait.
        // SAFETY: post one fixed notification to the live owned HWND.
        if unsafe { PostMessageW(window, CLOSED, 0, 0) } == 0 {
            // SAFETY: wake/stop this dedicated thread if its queue rejects the wake.
            unsafe { PostQuitMessage(0) };
        }
        return 0;
    }
    if message == WM_NCDESTROY && latch_closed(window) {
        // Unexpected native destruction also wakes the UI. Our deliberate
        // retirement has already disarmed the actor and posts no stale quit.
        WINDOW.with(|state| state.set(WindowState::Destroyed));
        // SAFETY: enqueue quit only in this dedicated native window thread.
        unsafe { PostQuitMessage(0) };
    }
    if message == WM_COMMAND && is_open(window) && first_run::observe_command(wparam, lparam) {
        return 0;
    }
    if message == WM_ACTIVATE && is_open(window) && (wparam & 0xffff) != WA_INACTIVE as usize {
        // SAFETY: a fixed wake is not an admission; it is followed by the real
        // foreground HWND/process/thread, console, account, and held checks.
        if unsafe { PostMessageW(window, FOCUSED, 0, 0) } == 0 {
            // SAFETY: fail closed if this thread cannot queue the wake.
            unsafe { PostQuitMessage(0) };
        }
    }
    // SAFETY: all parameters are from the Windows-owned window procedure call.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}
