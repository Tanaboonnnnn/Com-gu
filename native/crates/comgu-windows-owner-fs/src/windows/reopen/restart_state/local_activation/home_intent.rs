//! One nonprivileged local Open Home action on the actual Core window.
//! No renderer/remote gesture, arguments, or provider authorization.

use super::{LocalCoreWindow, is_open};
use crate::{FirstRunRefusal, windows::widen};
use std::{
    cell::{Cell, RefCell},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
};
use windows_sys::Win32::{
    Foundation::{HANDLE, HWND, LPARAM, WPARAM},
    System::Threading::{CreateEventW, SetEvent},
    UI::WindowsAndMessaging::{
        CreateWindowExW, HMENU, IsDialogMessageW, MSG, SW_HIDE, SetWindowTextW, ShowWindow,
        WM_KEYFIRST, WM_KEYLAST, WS_CHILD, WS_TABSTOP, WS_VISIBLE,
    },
};

const OPEN_HOME_ACTION: usize = 0x2302;
const OFFER: u8 = 0;

#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum Outcome {
    NotOpened = 1,
    LaunchedNoStatus,
    StatusSent,
    CleanupUnconfirmed,
}

#[derive(Clone, Copy)]
enum Button {
    Absent,
    Offered(HWND),
    Requested(HWND),
    Spent,
}

thread_local! {
    static BUTTON: Cell<Button> = const { Cell::new(Button::Absent) };
    static DECISION: RefCell<Option<SyncSender<OpenHome>>> = const { RefCell::new(None) };
}

pub(super) struct OpenHome {
    _sealed: (),
}

pub(super) struct HomeUi {
    ready: Arc<OwnedHandle>,
    notice: Arc<AtomicU8>,
}

pub(super) struct HomeWorker {
    ready: Arc<OwnedHandle>,
    notice: Arc<AtomicU8>,
    decision: Receiver<OpenHome>,
}

pub(super) fn prepare(window: &LocalCoreWindow) -> Result<(HomeUi, HomeWorker), FirstRunRefusal> {
    if !is_open(window.window) {
        return Err(FirstRunRefusal::Unavailable);
    }
    // SAFETY: allocate a new private unnamed auto-reset wake event.
    let raw = unsafe { CreateEventW(null(), 0, 0, null()) };
    if raw.is_null() {
        return Err(FirstRunRefusal::Unavailable);
    }
    // SAFETY: transfer the documented newly allocated event handle.
    let ready = Arc::new(unsafe { OwnedHandle::from_raw_handle(raw) });
    let (send, decision) = mpsc::sync_channel(1);
    DECISION.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_some() {
            return Err(FirstRunRefusal::Unavailable);
        }
        *slot = Some(send);
        Ok(())
    })?;
    let notice = Arc::new(AtomicU8::new(OFFER));
    Ok((
        HomeUi {
            ready: Arc::clone(&ready),
            notice: Arc::clone(&notice),
        },
        HomeWorker {
            ready,
            notice,
            decision,
        },
    ))
}

impl HomeUi {
    pub(super) fn event(&self) -> HANDLE {
        self.ready.as_raw_handle()
    }

    pub(super) fn dispatch(&self, window: &LocalCoreWindow) -> Result<(), FirstRunRefusal> {
        let state = self.notice.load(Ordering::Acquire);
        if state == OFFER {
            return show_button(window);
        }
        if !is_open(window.window) {
            return Ok(());
        }
        set_outcome_title(window, state)
    }
}

fn set_outcome_title(window: &LocalCoreWindow, state: u8) -> Result<(), FirstRunRefusal> {
    let title: &[u8] = match state {
        1 => b"ComGu 5 - Home could not be opened\0",
        2 => b"ComGu 5 - Home launched; Core status unavailable\0",
        3 => b"ComGu 5 - Home launched; initial status sent\0",
        4 => b"ComGu 5 - Home launch cleanup unconfirmed\0",
        _ => return Err(FirstRunRefusal::Unsafe),
    };
    let text = title.iter().copied().map(u16::from).collect::<Vec<_>>();
    // SAFETY: bounded NUL text and actual owned calling-thread HWND.
    // This status title neither changes window focus nor authorizes work.
    let _ = unsafe { SetWindowTextW(window.window, text.as_ptr()) };
    Ok(())
}

impl HomeWorker {
    pub(super) fn wait_for_open(&self) -> Option<OpenHome> {
        // SAFETY: this is the sole configured private signal for our UI.
        if unsafe { SetEvent(self.ready.as_raw_handle()) } == 0 {
            return None;
        }
        self.decision.recv().ok()
    }

    pub(super) fn publish(&self, outcome: Outcome) {
        self.notice.store(outcome as u8, Ordering::Release);
        // SAFETY: the UI owns another reference; no message can be fabricated
        // from an external HWND. A failed wake does not trigger another launch.
        let _ = unsafe { SetEvent(self.ready.as_raw_handle()) };
    }
}

fn show_button(window: &LocalCoreWindow) -> Result<(), FirstRunRefusal> {
    if !is_open(window.window)
        || !DECISION.with(|slot| slot.borrow().is_some())
        || !BUTTON.with(|slot| matches!(slot.get(), Button::Absent))
    {
        return Err(FirstRunRefusal::Unavailable);
    }
    let class = widen(b"BUTTON\0");
    let text = widen(b"Open ComGu 5 Home\0");
    // SAFETY: fixed NUL strings and live thread-owned window/class.
    let button = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            text.as_ptr(),
            WS_CHILD | WS_TABSTOP | WS_VISIBLE,
            20,
            20,
            212,
            34,
            window.window,
            OPEN_HOME_ACTION as HMENU,
            window._class.instance,
            null(),
        )
    };
    if button.is_null() || !is_open(window.window) {
        return Err(FirstRunRefusal::Unavailable);
    }
    BUTTON.with(|slot| slot.set(Button::Offered(button)));
    Ok(())
}

pub(super) fn deliver_if_requested(window: &LocalCoreWindow) {
    let button = BUTTON.with(|slot| match slot.get() {
        Button::Requested(button) => {
            slot.set(Button::Spent);
            Some(button)
        }
        _ => None,
    });
    let Some(button) = button else {
        return;
    };
    if !is_open(window.window) {
        disconnect();
        return;
    }
    // SAFETY: only the original exact child of this still-owned window.
    unsafe { ShowWindow(button, SW_HIDE) };
    if window.require_foreground().is_err() || !is_open(window.window) {
        if is_open(window.window) {
            let _ = set_outcome_title(window, Outcome::NotOpened as u8);
        }
        disconnect();
        return;
    }
    if let Some(decision) = take_decision() {
        let _ = decision.try_send(OpenHome { _sealed: () });
    }
}

pub(super) fn observe_command(wparam: WPARAM, lparam: LPARAM) -> bool {
    // BN_CLICKED is zero. A matching event only latches a UI request.
    if wparam != OPEN_HOME_ACTION {
        return false;
    }
    BUTTON.with(|slot| match slot.get() {
        Button::Offered(button) if lparam == button as LPARAM => {
            slot.set(Button::Requested(button));
            true
        }
        _ => false,
    })
}

pub(super) fn route_keyboard(window: HWND, message: &mut MSG) -> bool {
    let offered = BUTTON.with(|slot| match slot.get() {
        Button::Offered(button) => message.hwnd == window || message.hwnd == button,
        _ => false,
    });
    if !offered || !is_open(window) || !(WM_KEYFIRST..=WM_KEYLAST).contains(&message.message) {
        return false;
    }
    // SAFETY: our native parent or exact child only, in the owning UI loop.
    unsafe { IsDialogMessageW(window, message) != 0 }
}

pub(super) fn button_message(window: HWND) -> bool {
    BUTTON.with(|slot| match slot.get() {
        Button::Offered(button) | Button::Requested(button) => button == window,
        Button::Absent | Button::Spent => false,
    })
}

fn take_decision() -> Option<SyncSender<OpenHome>> {
    DECISION.with(|slot| slot.borrow_mut().take())
}

pub(super) fn disconnect() {
    drop(take_decision());
}

pub(super) fn reset_button() {
    BUTTON.with(|slot| slot.set(Button::Absent));
}
