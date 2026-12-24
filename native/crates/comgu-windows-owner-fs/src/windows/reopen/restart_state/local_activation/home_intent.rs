//! Fixed native actions from the real local Core window.
//! No renderer/remote gesture, arguments, or provider authorization.

use super::{
    ApprovedDisabledConnectorDefaults, ApprovedPrepareLocalCoreMcp, ApprovedVerifyLocalCoreMcp,
    ConnectorConfigureOrigin, ConnectorSaveNotice, LocalCoreWindow, LocalWorkspaceIntent,
    LocalWorkspaceResult, PrepareCoreMcpNotice, PrepareCoreMcpOrigin, VerifyCoreMcpNotice,
    VerifyCoreMcpOrigin, WorkspacePreviewOrigin, is_open, workspace_ui,
};
use crate::{FirstRunRefusal, windows::widen};
use std::{
    cell::{Cell, RefCell},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU8, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
};
use windows_sys::Win32::{
    Foundation::{HANDLE, HWND, LPARAM, RECT, WPARAM},
    System::Threading::{CreateEventW, SetEvent},
    UI::WindowsAndMessaging::{
        CreateWindowExW, GetClientRect, HMENU, IsDialogMessageW, MSG, SW_HIDE, SW_SHOWNA,
        SetWindowTextW, ShowWindow, WM_KEYFIRST, WM_KEYLAST, WS_CHILD, WS_TABSTOP, WS_VISIBLE,
    },
};

const OPEN_HOME_ACTION: usize = 0x2302;
const CONFIGURE_ACTION: usize = 0x2303;
const PREPARE_MCP_ACTION: usize = 0x2304;
const VERIFY_MCP_ACTION: usize = 0x2305;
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
    static CONFIGURE_BUTTON: Cell<Button> = const { Cell::new(Button::Absent) };
    static PREPARE_MCP_BUTTON: Cell<Button> = const { Cell::new(Button::Absent) };
    static VERIFY_MCP_BUTTON: Cell<Button> = const { Cell::new(Button::Absent) };
    static DECISION: RefCell<Option<SyncSender<OwnerIntent>>> = const { RefCell::new(None) };
}

pub(super) struct OpenHome {
    _sealed: (),
}

/// Fixed intents from this owned native window only, not a command channel.
pub(super) enum OwnerIntent {
    OpenHome(OpenHome),
    HomeDeclined,
    SaveDisabledConnector(ApprovedDisabledConnectorDefaults),
    PrepareLocalCoreMcp(ApprovedPrepareLocalCoreMcp),
    VerifyLocalCoreMcp(ApprovedVerifyLocalCoreMcp),
    Workspace(LocalWorkspaceIntent),
}

pub(super) struct HomeUi {
    ready: Arc<OwnedHandle>,
    notice: Arc<AtomicU8>,
    offered: Cell<bool>,
    configure: Arc<OnceLock<Arc<ConnectorConfigureOrigin>>>,
    configure_notice: Arc<AtomicU8>,
    prepare: Arc<OnceLock<PrepareCoreMcpOrigin>>,
    prepare_notice: Arc<AtomicU8>,
    verify: Arc<OnceLock<VerifyCoreMcpOrigin>>,
    verify_notice: Arc<AtomicU8>,
    configure_label: Cell<HWND>,
    prepare_label: Cell<HWND>,
    verify_label: Cell<HWND>,
    preview: Option<Arc<OnceLock<WorkspacePreviewOrigin>>>,
    preview_result: Receiver<LocalWorkspaceResult>,
}

pub(super) struct HomeWorker {
    ready: Arc<OwnedHandle>,
    notice: Arc<AtomicU8>,
    decision: Receiver<OwnerIntent>,
    configure: Arc<OnceLock<Arc<ConnectorConfigureOrigin>>>,
    configure_notice: Arc<AtomicU8>,
    prepare: Arc<OnceLock<PrepareCoreMcpOrigin>>,
    prepare_notice: Arc<AtomicU8>,
    verify: Arc<OnceLock<VerifyCoreMcpOrigin>>,
    verify_notice: Arc<AtomicU8>,
    preview: Option<Arc<OnceLock<WorkspacePreviewOrigin>>>,
    preview_result: SyncSender<LocalWorkspaceResult>,
}

pub(super) fn prepare(
    window: &LocalCoreWindow,
    offer_preview: bool,
) -> Result<(HomeUi, HomeWorker), FirstRunRefusal> {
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
    // One terminal intent per real controlled button; Home decline and open
    // consume the same place. No GUI thread waits to send.
    let (send, decision) = mpsc::sync_channel(if offer_preview { 5 } else { 4 });
    DECISION.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_some() {
            return Err(FirstRunRefusal::Unavailable);
        }
        *slot = Some(send);
        Ok(())
    })?;
    let notice = Arc::new(AtomicU8::new(OFFER));
    let configure = Arc::new(OnceLock::new());
    let configure_notice = Arc::new(AtomicU8::new(0));
    let prepare = Arc::new(OnceLock::new());
    let prepare_notice = Arc::new(AtomicU8::new(0));
    let verify = Arc::new(OnceLock::new());
    let verify_notice = Arc::new(AtomicU8::new(0));
    let preview = offer_preview.then(|| Arc::new(OnceLock::new()));
    let (preview_send, preview_recv) = mpsc::sync_channel(1);
    Ok((
        HomeUi {
            ready: Arc::clone(&ready),
            notice: Arc::clone(&notice),
            offered: Cell::new(false),
            configure: Arc::clone(&configure),
            configure_notice: Arc::clone(&configure_notice),
            prepare: Arc::clone(&prepare),
            prepare_notice: Arc::clone(&prepare_notice),
            verify: Arc::clone(&verify),
            verify_notice: Arc::clone(&verify_notice),
            configure_label: Cell::new(null_mut()),
            prepare_label: Cell::new(null_mut()),
            verify_label: Cell::new(null_mut()),
            preview: preview.clone(),
            preview_result: preview_recv,
        },
        HomeWorker {
            ready,
            notice,
            decision,
            configure,
            configure_notice,
            prepare,
            prepare_notice,
            verify,
            verify_notice,
            preview,
            preview_result: preview_send,
        },
    ))
}

impl HomeUi {
    pub(super) fn event(&self) -> HANDLE {
        self.ready.as_raw_handle()
    }

    pub(super) fn owns_result_label(&self, window: HWND) -> bool {
        !window.is_null()
            && (self.configure_label.get() == window
                || self.prepare_label.get() == window
                || self.verify_label.get() == window)
    }

    pub(super) fn dispatch(&self, window: &LocalCoreWindow) -> Result<(), FirstRunRefusal> {
        if !is_open(window.window) {
            return Ok(());
        }
        if !self.offered.replace(true) {
            show_button(window)?;
            // Its separate fixed result label must exist before offering
            // the optional action. Failure leaves Home unaffected.
            if self.configure.get().is_some()
                && let Ok(label) = show_configure_button(window)
            {
                self.configure_label.set(label);
            }
            if self.prepare.get().is_some()
                && let Ok(label) = show_prepare_button(window)
            {
                self.prepare_label.set(label);
            }
            if self.verify.get().is_some()
                && let Ok(label) = show_verify_button(window)
            {
                self.verify_label.set(label);
            }
            if self
                .preview
                .as_ref()
                .is_some_and(|origin| origin.get().is_some())
            {
                let _ = workspace_ui::offer(window);
            }
            return Ok(());
        }
        let home = self.notice.swap(OFFER, Ordering::AcqRel);
        if home != OFFER {
            set_outcome_title(window, home)?;
        }
        let configure = self.configure_notice.swap(0, Ordering::AcqRel);
        if configure != 0 {
            set_configure_result(window, self.configure_label.get(), configure);
        }
        let prepare = self.prepare_notice.swap(0, Ordering::AcqRel);
        if prepare != 0 {
            set_prepare_result(window, self.prepare_label.get(), prepare);
        }
        let verify = self.verify_notice.swap(0, Ordering::AcqRel);
        if verify != 0 {
            set_verify_result(window, self.verify_label.get(), verify);
        }
        if let Some(origin) = self.preview.as_ref().and_then(|cell| cell.get())
            && let Ok(result) = self.preview_result.try_recv()
        {
            match result {
                LocalWorkspaceResult::Qualified(offer) => workspace_ui::qualified(
                    window,
                    origin,
                    offer,
                    |permit| {
                        let request = LocalWorkspaceIntent::Read(permit);
                        send_intent(OwnerIntent::Workspace(request))
                    },
                    |offer| {
                        let request = LocalWorkspaceIntent::Discard(offer);
                        let _ = send_intent(OwnerIntent::Workspace(request));
                    },
                ),
                LocalWorkspaceResult::Snapshot(view) => {
                    workspace_ui::completed(window, origin, view);
                }
                LocalWorkspaceResult::Discarded => {}
            }
        }
        Ok(())
    }

    pub(super) fn deliver_requested(&self, window: &LocalCoreWindow) {
        deliver_if_requested(window);
        if let Some(origin) = self.configure.get() {
            deliver_configure_if_requested(window, origin, self.configure_label.get());
        }
        if let Some(origin) = self.prepare.get() {
            deliver_prepare_if_requested(window, origin, self.prepare_label.get());
        }
        if let Some(origin) = self.verify.get() {
            deliver_verify_if_requested(window, origin, self.verify_label.get());
        }
        if let Some(origin) = self.preview.as_ref().and_then(|cell| cell.get()) {
            workspace_ui::deliver(window, origin, |permit| {
                send_intent(OwnerIntent::Workspace(LocalWorkspaceIntent::Inspect(
                    permit,
                )))
            });
        }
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
    pub(super) fn offer_configure_origin(&self, origin: Arc<ConnectorConfigureOrigin>) {
        // Set before the one initial Offer signal; no GUI-supplied origin.
        let _ = self.configure.set(origin);
    }

    pub(super) fn offer_core_mcp_origin(&self, origin: PrepareCoreMcpOrigin) {
        // Established before the single offer; never supplied by an HWND.
        let _ = self.prepare.set(origin);
    }

    pub(super) fn offer_verify_mcp_origin(&self, origin: VerifyCoreMcpOrigin) {
        let _ = self.verify.set(origin);
    }

    pub(super) fn offer_preview_origin(&self, origin: WorkspacePreviewOrigin) {
        if let Some(slot) = &self.preview {
            let _ = slot.set(origin);
        }
    }

    pub(super) fn publish_preview(&self, outcome: LocalWorkspaceResult) {
        if self.preview_result.try_send(outcome).is_ok() {
            self.wake_results();
        }
    }

    pub(super) fn offer(&self) -> bool {
        // SAFETY: this is the sole configured private signal for our UI.
        (unsafe { SetEvent(self.ready.as_raw_handle()) }) != 0
    }

    pub(super) fn next_intent(&self) -> Option<OwnerIntent> {
        self.decision.recv().ok()
    }

    pub(super) fn wait_for_open(&self) -> Option<OpenHome> {
        if !self.offer() {
            return None;
        }
        match self.next_intent()? {
            OwnerIntent::OpenHome(choice) => Some(choice),
            OwnerIntent::HomeDeclined
            | OwnerIntent::SaveDisabledConnector(_)
            | OwnerIntent::PrepareLocalCoreMcp(_)
            | OwnerIntent::VerifyLocalCoreMcp(_)
            | OwnerIntent::Workspace(_) => None,
        }
    }

    pub(super) fn publish_connector(&self, outcome: ConnectorSaveNotice) {
        self.configure_notice
            .store(outcome as u8, Ordering::Release);
        self.wake_results();
    }

    pub(super) fn publish_core_mcp(&self, outcome: PrepareCoreMcpNotice) {
        self.prepare_notice.store(outcome as u8, Ordering::Release);
        self.wake_results();
    }

    pub(super) fn publish_verified_mcp(&self, outcome: VerifyCoreMcpNotice) {
        self.verify_notice.store(outcome as u8, Ordering::Release);
        self.wake_results();
    }

    pub(super) fn publish(&self, outcome: Outcome) {
        self.notice.store(outcome as u8, Ordering::Release);
        self.wake_results();
    }

    fn wake_results(&self) {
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

fn show_configure_button(window: &LocalCoreWindow) -> Result<HWND, FirstRunRefusal> {
    if !is_open(window.window)
        || !DECISION.with(|slot| slot.borrow().is_some())
        || !CONFIGURE_BUTTON.with(|slot| matches!(slot.get(), Button::Absent))
    {
        return Err(FirstRunRefusal::Unavailable);
    }
    let label_class = widen(b"STATIC\0");
    let empty = widen(b"\0");
    // SAFETY: no notifications or actions on this hidden read-only label.
    // Only our live native window owns the child; no HWND leaves this thread.
    let label = unsafe {
        CreateWindowExW(
            0,
            label_class.as_ptr(),
            empty.as_ptr(),
            WS_CHILD,
            20,
            64,
            360,
            34,
            window.window,
            null_mut(),
            window._class.instance,
            null(),
        )
    };
    if label.is_null() || !is_open(window.window) {
        return Err(FirstRunRefusal::Unavailable);
    }
    let class = widen(b"BUTTON\0");
    let text = widen(b"Save disabled connection settings...\0");
    // SAFETY: fixed strings and actual live native window; this is one
    // separate local action, not a handler exposed to the WebView.
    let button = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            text.as_ptr(),
            WS_CHILD | WS_TABSTOP | WS_VISIBLE,
            20,
            64,
            285,
            34,
            window.window,
            CONFIGURE_ACTION as HMENU,
            window._class.instance,
            null(),
        )
    };
    if button.is_null() || !is_open(window.window) {
        return Err(FirstRunRefusal::Unavailable);
    }
    CONFIGURE_BUTTON.with(|slot| slot.set(Button::Offered(button)));
    Ok(label)
}

fn deliver_configure_if_requested(
    window: &LocalCoreWindow,
    origin: &Arc<ConnectorConfigureOrigin>,
    label: HWND,
) {
    let button = CONFIGURE_BUTTON.with(|slot| match slot.get() {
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
        return;
    }
    // SAFETY: the exact native child just surrendered its one-shot action.
    unsafe { ShowWindow(button, SW_HIDE) };
    // The sole sender remains in Close-owned TLS across native modal reentry.
    let decision = origin.confirm(window);
    if !is_open(window.window) {
        return;
    }
    if decision.is_some_and(|permit| send_intent(OwnerIntent::SaveDisabledConnector(permit))) {
        return;
    }
    set_configure_result(window, label, ConnectorSaveNotice::NotSaved as u8);
}

fn set_configure_result(window: &LocalCoreWindow, label: HWND, state: u8) {
    if label.is_null() || !is_open(window.window) {
        return;
    }
    let text: &[u8] = match state {
        1 => b"Disabled connection settings saved.\0",
        2 => b"Connection settings already disabled.\0",
        3 => b"Connection settings not saved.\0",
        4 => b"Connection settings save unconfirmed.\0",
        _ => return,
    };
    let text = text.iter().copied().map(u16::from).collect::<Vec<_>>();
    // SAFETY: fixed NUL-terminated text and live thread-owned read-only child.
    let set = unsafe { SetWindowTextW(label, text.as_ptr()) };
    if set != 0 && is_open(window.window) {
        // SAFETY: this exact label is still a child of our open window.
        let _ = unsafe { ShowWindow(label, SW_SHOWNA) };
    }
}

fn show_prepare_button(window: &LocalCoreWindow) -> Result<HWND, FirstRunRefusal> {
    if !is_open(window.window)
        || !DECISION.with(|slot| slot.borrow().is_some())
        || !PREPARE_MCP_BUTTON.with(|slot| matches!(slot.get(), Button::Absent))
    {
        return Err(FirstRunRefusal::Unavailable);
    }
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: inspect the current owned window's actual client area.
    if unsafe { GetClientRect(window.window, &mut rect) } == 0
        || rect.right < 380
        || rect.bottom < 142
        || !is_open(window.window)
    {
        return Err(FirstRunRefusal::Unavailable);
    }
    let label_class = widen(b"STATIC\0");
    let empty = widen(b"\0");
    // SAFETY: private noninteractive owned label only.
    let label = unsafe {
        CreateWindowExW(
            0,
            label_class.as_ptr(),
            empty.as_ptr(),
            WS_CHILD,
            20,
            108,
            360,
            34,
            window.window,
            null_mut(),
            window._class.instance,
            null(),
        )
    };
    if label.is_null() || !is_open(window.window) {
        return Err(FirstRunRefusal::Unavailable);
    }
    let class = widen(b"BUTTON\0");
    let text = widen(b"Prepare local MCP for Core...\0");
    // SAFETY: this exact owned button latches a potential foreground intent.
    let button = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            text.as_ptr(),
            WS_CHILD | WS_TABSTOP | WS_VISIBLE,
            20,
            108,
            285,
            34,
            window.window,
            PREPARE_MCP_ACTION as HMENU,
            window._class.instance,
            null(),
        )
    };
    if button.is_null() || !is_open(window.window) {
        return Err(FirstRunRefusal::Unavailable);
    }
    PREPARE_MCP_BUTTON.with(|slot| slot.set(Button::Offered(button)));
    Ok(label)
}

fn deliver_prepare_if_requested(
    window: &LocalCoreWindow,
    origin: &PrepareCoreMcpOrigin,
    label: HWND,
) {
    let button = PREPARE_MCP_BUTTON.with(|slot| match slot.get() {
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
        return;
    }
    // SAFETY: actual native owner hides its spent button.
    unsafe { ShowWindow(button, SW_HIDE) };
    let decision = origin.confirm(window);
    // Native Close owns the sole sender even during modal reentry.
    if !is_open(window.window) {
        return;
    }
    if decision.is_some_and(|permit| send_intent(OwnerIntent::PrepareLocalCoreMcp(permit))) {
        return;
    }
    set_prepare_result(window, label, PrepareCoreMcpNotice::NotPrepared as u8);
}

fn set_prepare_result(window: &LocalCoreWindow, label: HWND, state: u8) {
    if label.is_null() || !is_open(window.window) {
        return;
    }
    let text: &[u8] = match state {
        1 => b"Core key prepared. MCP was not started.\0",
        2 => b"Existing MCP files left unchanged.\0",
        3 => b"Core key was not prepared.\0",
        4 => b"Core key preparation unconfirmed.\0",
        _ => return,
    };
    let text = text.iter().copied().map(u16::from).collect::<Vec<_>>();
    // SAFETY: fixed NUL text to this retained passive native child only.
    let set = unsafe { SetWindowTextW(label, text.as_ptr()) };
    if set != 0 && is_open(window.window) {
        let _ = unsafe { ShowWindow(label, SW_SHOWNA) };
    }
}

fn show_verify_button(window: &LocalCoreWindow) -> Result<HWND, FirstRunRefusal> {
    if !is_open(window.window)
        || !DECISION.with(|slot| slot.borrow().is_some())
        || !VERIFY_MCP_BUTTON.with(|slot| matches!(slot.get(), Button::Absent))
    {
        return Err(FirstRunRefusal::Unavailable);
    }
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: inspect the current owned window's actual client area.
    if unsafe { GetClientRect(window.window, &mut rect) } == 0
        || rect.right < 380
        || rect.bottom < 186
        || !is_open(window.window)
    {
        return Err(FirstRunRefusal::Unavailable);
    }
    let label_class = widen(b"STATIC\0");
    let empty = widen(b"\0");
    // SAFETY: private noninteractive owned label only.
    let label = unsafe {
        CreateWindowExW(
            0,
            label_class.as_ptr(),
            empty.as_ptr(),
            WS_CHILD,
            20,
            152,
            360,
            34,
            window.window,
            null_mut(),
            window._class.instance,
            null(),
        )
    };
    if label.is_null() || !is_open(window.window) {
        return Err(FirstRunRefusal::Unavailable);
    }
    let class = widen(b"BUTTON\0");
    let text = widen(b"Verify a prepared Core key...\0");
    // SAFETY: this exact owned button latches a potential foreground intent.
    let button = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            text.as_ptr(),
            WS_CHILD | WS_TABSTOP | WS_VISIBLE,
            20,
            152,
            285,
            34,
            window.window,
            VERIFY_MCP_ACTION as HMENU,
            window._class.instance,
            null(),
        )
    };
    if button.is_null() || !is_open(window.window) {
        return Err(FirstRunRefusal::Unavailable);
    }
    VERIFY_MCP_BUTTON.with(|slot| slot.set(Button::Offered(button)));
    Ok(label)
}

fn deliver_verify_if_requested(
    window: &LocalCoreWindow,
    origin: &VerifyCoreMcpOrigin,
    label: HWND,
) {
    let button = VERIFY_MCP_BUTTON.with(|slot| match slot.get() {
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
        return;
    }
    // SAFETY: actual native owner hides its spent button.
    unsafe { ShowWindow(button, SW_HIDE) };
    let decision = origin.confirm(window);
    // Native Close owns the sole sender even during modal reentry.
    if !is_open(window.window) {
        return;
    }
    if decision.is_some_and(|permit| send_intent(OwnerIntent::VerifyLocalCoreMcp(permit))) {
        return;
    }
    set_verify_result(window, label, VerifyCoreMcpNotice::NotVerified as u8);
}

fn set_verify_result(window: &LocalCoreWindow, label: HWND, state: u8) {
    if label.is_null() || !is_open(window.window) {
        return;
    }
    let text: &[u8] = match state {
        1 => b"Local Core key verified. Nothing was started.\0",
        2 => b"Local Core key was not verified.\0",
        3 => b"Core key verification unconfirmed.\0",
        _ => return,
    };
    let text = text.iter().copied().map(u16::from).collect::<Vec<_>>();
    // SAFETY: fixed NUL text to this retained passive native child only.
    let set = unsafe { SetWindowTextW(label, text.as_ptr()) };
    if set != 0 && is_open(window.window) {
        let _ = unsafe { ShowWindow(label, SW_SHOWNA) };
    }
}

fn deliver_if_requested(window: &LocalCoreWindow) {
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
            let _ = send_intent(OwnerIntent::HomeDeclined);
        }
        return;
    }
    let _ = send_intent(OwnerIntent::OpenHome(OpenHome { _sealed: () }));
}

fn send_intent(intent: OwnerIntent) -> bool {
    // Keep the sole owner inbox connected until native Close. Never call
    // Win32 or block while borrowing the Close-owned sender.
    DECISION.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|sender| sender.try_send(intent).is_ok())
    })
}

pub(super) fn observe_command(wparam: WPARAM, lparam: LPARAM) -> bool {
    // BN_CLICKED is zero. A matching event only latches a UI request.
    fn latch(slot: &Cell<Button>, lparam: LPARAM) -> bool {
        match slot.get() {
            Button::Offered(button) if lparam == button as LPARAM => {
                slot.set(Button::Requested(button));
                true
            }
            _ => false,
        }
    }
    match wparam {
        OPEN_HOME_ACTION => BUTTON.with(|slot| latch(slot, lparam)),
        CONFIGURE_ACTION => CONFIGURE_BUTTON.with(|slot| latch(slot, lparam)),
        PREPARE_MCP_ACTION => PREPARE_MCP_BUTTON.with(|slot| latch(slot, lparam)),
        VERIFY_MCP_ACTION => VERIFY_MCP_BUTTON.with(|slot| latch(slot, lparam)),
        _ => false,
    }
}

pub(super) fn route_keyboard(window: HWND, message: &mut MSG) -> bool {
    let offered = |slot: &Cell<Button>| match slot.get() {
        Button::Offered(button) => message.hwnd == window || message.hwnd == button,
        _ => false,
    };
    let offered = BUTTON.with(offered)
        || CONFIGURE_BUTTON.with(offered)
        || PREPARE_MCP_BUTTON.with(offered)
        || VERIFY_MCP_BUTTON.with(offered);
    if !offered || !is_open(window) || !(WM_KEYFIRST..=WM_KEYLAST).contains(&message.message) {
        return false;
    }
    // SAFETY: our native parent or exact child only, in the owning UI loop.
    unsafe { IsDialogMessageW(window, message) != 0 }
}

pub(super) fn button_message(window: HWND) -> bool {
    let belongs = |slot: &Cell<Button>| match slot.get() {
        Button::Offered(button) | Button::Requested(button) => button == window,
        Button::Absent | Button::Spent => false,
    };
    BUTTON.with(belongs)
        || CONFIGURE_BUTTON.with(belongs)
        || PREPARE_MCP_BUTTON.with(belongs)
        || VERIFY_MCP_BUTTON.with(belongs)
}

fn take_decision() -> Option<SyncSender<OwnerIntent>> {
    DECISION.with(|slot| slot.borrow_mut().take())
}

pub(super) fn disconnect() {
    drop(take_decision());
}

pub(super) fn reset_button() {
    BUTTON.with(|slot| slot.set(Button::Absent));
    CONFIGURE_BUTTON.with(|slot| slot.set(Button::Absent));
    PREPARE_MCP_BUTTON.with(|slot| slot.set(Button::Absent));
    VERIFY_MCP_BUTTON.with(|slot| slot.set(Button::Absent));
}
