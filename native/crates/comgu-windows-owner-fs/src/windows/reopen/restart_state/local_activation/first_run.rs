//! Same-process handoff for an offered local Setup action. The event is only
//! a wake-up; neither a button message nor receipt of an offer grants consent.

use super::{LocalCoreWindow, is_open};
use crate::{
    FirstRunRefusal,
    windows::{
        fresh_setup::{
            ApprovedForegroundFreshLocalDefaults, FreshSetupApprovalError,
            confirm_fresh_local_defaults_setup,
        },
        widen,
    },
};
use std::{
    cell::{Cell, RefCell},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null,
    sync::{
        Arc,
        mpsc::{self, Receiver, SyncSender},
    },
};
use windows_sys::Win32::{
    Foundation::{HANDLE, HWND, LPARAM, WPARAM},
    System::Threading::{CreateEventW, SetEvent},
    UI::WindowsAndMessaging::{
        CreateWindowExW, HMENU, IsDialogMessageW, MSG, SW_HIDE, ShowWindow, WM_KEYFIRST,
        WM_KEYLAST, WS_CHILD, WS_TABSTOP, WS_VISIBLE,
    },
};

const SETUP_ACTION: usize = 0x2301;

#[derive(Clone, Copy)]
enum ButtonState {
    Absent,
    Offered(HWND),
    Requested(HWND),
    Spent,
}

thread_local! {
    static BUTTON: Cell<ButtonState> = const { Cell::new(ButtonState::Absent) };
    static DECISION: RefCell<Option<SyncSender<Decision>>> = const { RefCell::new(None) };
}

type Decision = Result<ApprovedForegroundFreshLocalDefaults, FreshSetupApprovalError>;

pub(super) struct SetupUi {
    event: Arc<OwnedHandle>,
}

pub(super) struct SetupWorker {
    event: Arc<OwnedHandle>,
    decision: Receiver<Decision>,
}

pub(super) fn handoff(
    window: Option<&LocalCoreWindow>,
) -> Result<(SetupUi, SetupWorker), FirstRunRefusal> {
    if window.is_some_and(|window| !is_open(window.window)) {
        return Err(FirstRunRefusal::Unavailable);
    }
    // SAFETY: an unnamed auto-reset event with null security attributes is
    // private and non-inheritable. No null name is dereferenced by us.
    let event = unsafe { CreateEventW(null(), 0, 0, null()) };
    if event.is_null() {
        return Err(FirstRunRefusal::Unavailable);
    }
    // SAFETY: success transferred the sole newly allocated event handle.
    let event = Arc::new(unsafe { OwnedHandle::from_raw_handle(event) });
    let (sender, receiver) = mpsc::sync_channel(1);
    DECISION.with(|decision| {
        let mut slot = decision.borrow_mut();
        if slot.is_some() {
            return Err(FirstRunRefusal::Unavailable);
        }
        *slot = Some(sender);
        Ok(())
    })?;
    Ok((
        SetupUi {
            event: Arc::clone(&event),
        },
        SetupWorker {
            event,
            decision: receiver,
        },
    ))
}

impl SetupWorker {
    pub(super) fn offer_and_wait(
        self,
    ) -> Result<ApprovedForegroundFreshLocalDefaults, FreshSetupApprovalError> {
        // SAFETY: the Arc keeps this unnamed local event alive through the signal.
        if unsafe { SetEvent(self.event.as_raw_handle()) } == 0 {
            return Err(FreshSetupApprovalError::Unavailable);
        }
        self.decision
            .recv()
            .map_err(|_| FreshSetupApprovalError::Unavailable)?
    }
}

impl SetupUi {
    pub(super) fn event(&self) -> HANDLE {
        self.event.as_raw_handle()
    }
}

pub(super) fn show_button(window: &LocalCoreWindow) -> Result<(), FirstRunRefusal> {
    if !is_open(window.window)
        || !has_decision()
        || !BUTTON.with(|slot| matches!(slot.get(), ButtonState::Absent))
    {
        return Err(FirstRunRefusal::Unavailable);
    }
    let class = widen(b"BUTTON\0");
    let caption = widen(b"Set up ComGu 5...\0");
    // SAFETY: the NUL terminated text and live thread-owned parent/instance
    // remain valid. For a child HWND this hMenu value is a control ID.
    let button = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            caption.as_ptr(),
            WS_CHILD | WS_TABSTOP | WS_VISIBLE,
            20,
            20,
            180,
            34,
            window.window,
            SETUP_ACTION as HMENU,
            window._class.instance,
            null(),
        )
    };
    if button.is_null() || !is_open(window.window) {
        return Err(FirstRunRefusal::Unavailable);
    }
    BUTTON.with(|slot| slot.set(ButtonState::Offered(button)));
    Ok(())
}

pub(super) fn deliver_if_requested(
    window: &LocalCoreWindow,
    hide_window: bool,
) -> Result<(), FirstRunRefusal> {
    let button = BUTTON.with(|slot| match slot.get() {
        ButtonState::Requested(button) => {
            slot.set(ButtonState::Spent);
            Some(button)
        }
        _ => None,
    });
    let Some(button) = button else {
        return Ok(());
    };
    // SAFETY: this is the real child of the still-owned UI; hide before
    // entering the prompt so a second activation cannot reuse the slot.
    if !is_open(window.window) || !has_decision() {
        return Err(FirstRunRefusal::Unavailable);
    }
    unsafe {
        ShowWindow(button, SW_HIDE);
    }
    if let Err(refusal) = window.require_foreground() {
        record_refusal(refusal);
        return Err(refusal);
    }
    let decision = confirm_fresh_local_defaults_setup();
    if !is_open(window.window) {
        return Err(FirstRunRefusal::Unavailable);
    }
    // A Close dispatched by the modal can drop the sole sender now.
    // Only take it after the native call returns with the owner still open.
    let sender = take_decision().ok_or(FirstRunRefusal::Unavailable)?;
    let sent = sender
        .try_send(decision)
        .map_err(|_| FirstRunRefusal::Unavailable);
    if hide_window && is_open(window.window) {
        // SAFETY: this is our live window on the same native thread; hiding
        // the consent window leaves the single-app Tauri window visible.
        let _ = unsafe { ShowWindow(window.window, SW_HIDE) };
    }
    sent
}

fn refusal_detail(refusal: FirstRunRefusal) -> &'static str {
    match refusal {
        FirstRunRefusal::Occupied => "OCCUPIED",
        FirstRunRefusal::Unsafe => "UNSAFE",
        FirstRunRefusal::Unavailable => "UNAVAILABLE",
        FirstRunRefusal::Busy => "BUSY",
    }
}

fn record_refusal(refusal: FirstRunRefusal) {
    use std::io::Write as _;
    let _ = writeln!(
        std::io::stderr().lock(),
        "COMGU_FIRST_RUN_REFUSED:FOREGROUND:{}",
        refusal_detail(refusal)
    );
}

fn has_decision() -> bool {
    DECISION.with(|slot| slot.borrow().is_some())
}

fn take_decision() -> Option<SyncSender<Decision>> {
    DECISION.with(|slot| slot.borrow_mut().take())
}

pub(super) fn disconnect() {
    drop(take_decision());
}

pub(super) fn route_keyboard(window: HWND, message: &mut MSG) -> bool {
    let offered = BUTTON.with(|slot| match slot.get() {
        ButtonState::Offered(button) => message.hwnd == window || message.hwnd == button,
        _ => false,
    });
    if !offered || !is_open(window) || !(WM_KEYFIRST..=WM_KEYLAST).contains(&message.message) {
        return false;
    }
    // SAFETY: the exact eligible parent/child and message are live on the
    // current thread. Success already translates and dispatches the key.
    unsafe { IsDialogMessageW(window, message) != 0 }
}

pub(super) fn button_message(window: HWND) -> bool {
    BUTTON.with(|slot| match slot.get() {
        ButtonState::Offered(button) | ButtonState::Requested(button) => button == window,
        ButtonState::Absent | ButtonState::Spent => false,
    })
}

pub(super) fn observe_command(wparam: WPARAM, lparam: LPARAM) -> bool {
    // BN_CLICKED is zero: require that exact notification and the actual
    // child handle. This is a UI request only, not trusted consent.
    if wparam != SETUP_ACTION {
        return false;
    }
    BUTTON.with(|slot| match slot.get() {
        ButtonState::Offered(button) if lparam == button as LPARAM => {
            slot.set(ButtonState::Requested(button));
            true
        }
        _ => false,
    })
}

pub(super) fn reset_button() {
    BUTTON.with(|slot| slot.set(ButtonState::Absent));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_without_a_window_creates_a_private_event_and_decision() {
        let (ui, worker) = handoff(None).expect("hosted handoff");
        assert!(!ui.event().is_null());
        disconnect();
        drop(worker);
    }

    #[test]
    fn foreground_refusal_detail_is_fixed_and_distinct() {
        assert_eq!(refusal_detail(crate::FirstRunRefusal::Occupied), "OCCUPIED");
        assert_eq!(refusal_detail(crate::FirstRunRefusal::Unsafe), "UNSAFE");
        assert_eq!(
            refusal_detail(crate::FirstRunRefusal::Unavailable),
            "UNAVAILABLE"
        );
        assert_eq!(refusal_detail(crate::FirstRunRefusal::Busy), "BUSY");
    }
}
