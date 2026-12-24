//! Literal owner drawing on the actual same-thread native Core window.

use super::{
    ApprovedLocalWorkspacePreview, ApprovedWorkspaceInspection, LocalCoreWindow,
    LocalWorkspacePreviewOffer, PendingView, WorkspacePreviewOrigin, current_foreground, is_open,
    widen,
};
use crate::{
    FirstRunRefusal,
    windows::workspace_preview::{LocalWorkspacePreview, WorkspaceChoice},
};
use std::{
    cell::{Cell, RefCell},
    ptr::{null, null_mut},
    sync::Arc,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RECT, WPARAM},
    Graphics::Gdi::{
        BeginPaint, COLOR_WINDOW, COLOR_WINDOWTEXT, DT_CALCRECT, DT_NOPREFIX, DT_WORDBREAK,
        DrawTextW, EndPaint, FillRect, GetSysColor, GetSysColorBrush, HDC, InvalidateRect,
        PAINTSTRUCT, SetBkMode, SetTextColor, TRANSPARENT,
    },
    UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, ES_AUTOHSCROLL, GetClientRect, GetWindowTextW, HMENU,
        IsDialogMessageW, IsWindowVisible, KillTimer, MSG, SendMessageW, SetTimer, WM_ACTIVATE,
        WM_KEYFIRST, WM_KEYLAST, WM_PAINT, WM_PRINT, WM_PRINTCLIENT, WM_TIMER, WS_BORDER, WS_CHILD,
        WS_TABSTOP, WS_VISIBLE,
    },
};
use zeroize::Zeroizing;

const ACTION: usize = 0x2306;
const RETIRE: usize = 0x2307;
// Win32 EDIT message; exact generated windows-sys 0.61.2 Controls binding.
const EM_SETLIMITTEXT: u32 = 197;

#[derive(Clone, Copy)]
struct Controls {
    window: HWND,
    entry: HWND,
    button: HWND,
    requested: bool,
    spent: bool,
}

#[derive(Default)]
enum Panel {
    #[default]
    Empty,
    Unavailable,
    Returned(LocalWorkspacePreview),
}

thread_local! {
    static CONTROLS: Cell<Option<Controls>> = const { Cell::new(None) };
    static PANEL: RefCell<Panel> = const { RefCell::new(Panel::Empty) };
}

pub(super) fn offer(window: &LocalCoreWindow) -> Result<(), FirstRunRefusal> {
    let unavailable = FirstRunRefusal::Unavailable;
    if !is_open(window.window) || CONTROLS.with(|state| state.get().is_some()) {
        return Err(unavailable);
    }
    let mut area = RECT::default();
    // SAFETY: exact native parent and writable area before adding controls.
    if unsafe { GetClientRect(window.window, &mut area) } == 0
        || area.right < 650
        || area.bottom < 370
    {
        return Err(unavailable);
    }
    let edit = widen(b"EDIT\0");
    let blank = widen(b"\0");
    // SAFETY: exact child of the observed Core parent; no file contents
    // ever enter this field. Submitted length is separately bounded.
    let entry = unsafe {
        CreateWindowExW(
            0,
            edit.as_ptr(),
            blank.as_ptr(),
            WS_BORDER | WS_CHILD | WS_TABSTOP | WS_VISIBLE | ES_AUTOHSCROLL as u32,
            20,
            220,
            370,
            28,
            window.window,
            null_mut(),
            window._class.instance,
            null(),
        )
    };
    if entry.is_null() || !is_open(window.window) {
        return Err(unavailable);
    }
    // SAFETY: exact owned EDIT before user action. 80 is one above the
    // accepted grammar, so truncated 80+ input cannot become a permit.
    let _ = unsafe { SendMessageW(entry, EM_SETLIMITTEXT, 80, 0) };
    if !is_open(window.window) {
        return Err(unavailable);
    }
    let button = widen(b"BUTTON\0");
    let label = widen(b"Check file (metadata only)\0");
    // SAFETY: one local owned action, with a distinct exact native child ID.
    let send = unsafe {
        CreateWindowExW(
            0,
            button.as_ptr(),
            label.as_ptr(),
            WS_CHILD | WS_TABSTOP | WS_VISIBLE,
            406,
            220,
            246,
            28,
            window.window,
            ACTION as HMENU,
            window._class.instance,
            null(),
        )
    };
    if send.is_null() || !is_open(window.window) {
        if is_open(window.window) {
            // SAFETY: no submission can exist; same-thread temporary child only.
            let _ = unsafe { DestroyWindow(entry) };
        }
        return Err(unavailable);
    }
    CONTROLS.with(|slot| {
        slot.set(Some(Controls {
            window: window.window,
            entry,
            button: send,
            requested: false,
            spent: false,
        }));
    });
    invalidate(window.window);
    Ok(())
}

pub(super) fn observe_command(wparam: WPARAM, lparam: LPARAM) -> bool {
    // BN_CLICKED is zero. Compare the exact held child, not an HWND claim.
    CONTROLS.with(|state| {
        let Some(mut controls) = state.get() else {
            return false;
        };
        if wparam != ACTION
            || lparam != controls.button as LPARAM
            || controls.spent
            || controls.requested
        {
            return false;
        }
        controls.requested = true;
        state.set(Some(controls));
        true
    })
}

pub(super) fn belongs(window: HWND) -> bool {
    !window.is_null()
        && CONTROLS.with(|state| {
            state
                .get()
                .is_some_and(|c| !c.spent && (window == c.entry || window == c.button))
        })
}

pub(super) fn route_keyboard(window: HWND, message: &mut MSG) -> bool {
    let applicable =
        CONTROLS.with(|state| state.get().is_some_and(|c| !c.spent && c.window == window));
    if !applicable
        || !is_open(window)
        || !(WM_KEYFIRST..=WM_KEYLAST).contains(&message.message)
        || (message.hwnd != window && !belongs(message.hwnd))
    {
        return false;
    }
    // SAFETY: same-thread actual parent and known controls from its own queue.
    unsafe { IsDialogMessageW(window, message) != 0 }
}

pub(super) fn deliver(
    window: &LocalCoreWindow,
    origin: &WorkspacePreviewOrigin,
    send: impl FnOnce(ApprovedWorkspaceInspection) -> bool,
) {
    let offered = CONTROLS.with(|state| {
        let mut controls = state.get()?;
        if !controls.requested || controls.spent || controls.window != window.window {
            return None;
        }
        controls.spent = true;
        state.set(Some(controls));
        Some(controls)
    });
    let Some(controls) = offered else { return };
    let choice = if window.require_foreground().is_ok() {
        let mut input = Zeroizing::new([0u16; 81]);
        // SAFETY: own live entry and bounded output; 80 units cannot be admitted.
        let copied =
            unsafe { GetWindowTextW(controls.entry, input.as_mut_ptr(), input.len() as i32) };
        (1..=79)
            .contains(&copied)
            .then(|| WorkspaceChoice::parse(&input[..copied as usize]))
            .flatten()
    } else {
        None
    };
    let Some(choice) = choice else {
        // Only a syntax mistake or lost focus; no OS folder or file queried.
        if is_open(window.window) {
            CONTROLS.with(|state| {
                state.set(Some(Controls {
                    spent: false,
                    requested: false,
                    ..controls
                }));
            });
            show(window.window, None);
        }
        return;
    };
    // SAFETY: exact spent native children; remove the input before modal work.
    if is_open(window.window) {
        let _ = unsafe { DestroyWindow(controls.entry) };
    }
    if is_open(window.window) {
        let _ = unsafe { DestroyWindow(controls.button) };
    }
    submit_metadata(window, origin, choice, send);
}

#[derive(Default)]
enum PreviewStage {
    #[default]
    Empty,
    Inspecting(Arc<()>),
    Reading(PendingView),
    Spent,
}

thread_local! {
    static STAGE: RefCell<PreviewStage> = const { RefCell::new(PreviewStage::Empty) };
}

// Existing deliver() obtains and tears down the exact EDIT/BUTTON after a valid
// literal submission. Replace the prior immediate content prompt with this
// first explicitly labeled "Check file (metadata only)" authorization.
fn submit_metadata(
    window: &LocalCoreWindow,
    origin: &WorkspacePreviewOrigin,
    choice: WorkspaceChoice,
    send: impl FnOnce(ApprovedWorkspaceInspection) -> bool,
) {
    let Some((permit, selection)) = origin.inspect(window, choice) else {
        show(window.window, None);
        return;
    };
    if !is_open(window.window) {
        return;
    }
    STAGE.with(|slot| *slot.borrow_mut() = PreviewStage::Inspecting(selection));
    if !send(permit) {
        STAGE.with(|slot| *slot.borrow_mut() = PreviewStage::Spent);
        show(window.window, None);
    }
}

// Call only from the existing owner-result event branch, not a window message
// payload. The exact actor receipt is consumed once, outside any TLS borrow.
pub(super) fn qualified(
    window: &LocalCoreWindow,
    origin: &WorkspacePreviewOrigin,
    receipt: Option<LocalWorkspacePreviewOffer>,
    read: impl FnOnce(ApprovedLocalWorkspacePreview) -> bool,
    discard: impl FnOnce(LocalWorkspacePreviewOffer),
) {
    let stage = STAGE.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), PreviewStage::Spent));
    let PreviewStage::Inspecting(selection) = stage else {
        if let Some(offer) = receipt {
            discard(offer);
        }
        return;
    };
    let Some(receipt) = receipt else {
        show(window.window, None);
        return;
    };
    match origin.confirm(window, receipt, &selection) {
        Ok((permit, view)) if is_open(window.window) => {
            STAGE.with(|slot| *slot.borrow_mut() = PreviewStage::Reading(view));
            if read(permit) {
                return;
            }
            STAGE.with(|slot| *slot.borrow_mut() = PreviewStage::Spent);
        }
        Ok(_) => {}
        Err(offer) => discard(offer),
    }
    show(window.window, None);
}

pub(super) fn completed(
    window: &LocalCoreWindow,
    origin: &WorkspacePreviewOrigin,
    result: Option<LocalWorkspacePreview>,
) {
    let stage = STAGE.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), PreviewStage::Spent));
    if let PreviewStage::Reading(expected) = stage {
        let verified = result.filter(|snapshot| snapshot.scope().matches_view(origin, &expected));
        show(window.window, verified);
    }
}

pub(super) fn show(window: HWND, preview: Option<LocalWorkspacePreview>) {
    if !is_open(window) || !is_parent(window) {
        return;
    }
    let panel = match preview {
        Some(result) if !result.expired() => {
            // SAFETY: callback-free private timer on the actual own window.
            // This can only clear a view, including in a native modal pump.
            if unsafe { SetTimer(window, RETIRE, 250, None) } == 0 || !is_open(window) {
                Panel::Unavailable
            } else {
                Panel::Returned(result)
            }
        }
        _ => Panel::Unavailable,
    };
    if is_open(window) {
        PANEL.with(|slot| *slot.borrow_mut() = panel);
        invalidate(window);
    }
}

fn is_parent(window: HWND) -> bool {
    CONTROLS.with(|state| state.get().is_some_and(|c| c.window == window))
}

fn invalidate(window: HWND) {
    if is_open(window) && is_parent(window) {
        // SAFETY: actual retained parent; queue paint with no synchronous dispatch.
        let _ = unsafe { InvalidateRect(window, null(), 0) };
    }
}

fn clear_if_expired(window: HWND) {
    if !is_open(window) || !is_parent(window) {
        return;
    }
    let retired = PANEL.with(|slot| {
        let mut panel = slot.borrow_mut();
        let Panel::Returned(result) = &*panel else {
            return true;
        };
        if !result.expired() {
            return false;
        }
        *panel = Panel::Empty;
        true
    });
    if retired {
        // SAFETY: exact own timer. A late timer message grants nothing.
        let _ = unsafe { KillTimer(window, RETIRE) };
        invalidate(window);
    }
}

pub(super) fn clear_on_close() {
    // Sticky Close, including a modal pump: clear data before owner join.
    // No kernel paint, event acknowledgement or Win32 call here.
    PANEL.with(|panel| *panel.borrow_mut() = Panel::Empty);
    STAGE.with(|stage| *stage.borrow_mut() = PreviewStage::Spent);
}

pub(super) fn reset() {
    clear_on_close();
    CONTROLS.with(|controls| controls.set(None));
    STAGE.with(|stage| *stage.borrow_mut() = PreviewStage::Empty);
}

pub(super) fn handles(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
    if !is_parent(window) {
        return false;
    }
    match message {
        WM_PAINT => {
            repaint(window);
            true
        }
        // No rendering to a caller-supplied print DC.
        WM_PRINT | WM_PRINTCLIENT => true,
        WM_TIMER if wparam == RETIRE && lparam == 0 => {
            clear_if_expired(window);
            true
        }
        WM_ACTIVATE => {
            invalidate(window);
            false
        }
        _ => false,
    }
}

fn repaint(window: HWND) {
    let mut paint = PAINTSTRUCT::default();
    // SAFETY: actual own WM_PAINT, no external DC. BeginPaint may synchronously
    // send erase/nonclient messages; there is no TLS borrow or pin yet.
    let dc = unsafe { BeginPaint(window, &mut paint) };
    if !dc.is_null() {
        let mut area = RECT::default();
        // SAFETY: exact own DC and writable area; no data admitted yet.
        if unsafe { GetClientRect(window, &mut area) } != 0 {
            unsafe { FillRect(dc, &area, GetSysColorBrush(COLOR_WINDOW)) };
            let colors = unsafe {
                SetBkMode(dc, TRANSPARENT as i32) != 0
                    && SetTextColor(dc, GetSysColor(COLOR_WINDOWTEXT)) != u32::MAX
            };
            if colors && is_open(window) && is_parent(window) {
                let mut hint = RECT {
                    left: 20,
                    top: 194,
                    right: area.right - 20,
                    bottom: 220,
                };
                let hint_text = b"Documents: Project/notes.txt:1-3. Check metadata before reading.";
                let text = widen(hint_text);
                let _ = unsafe {
                    DrawTextW(dc, text.as_ptr(), text.len() as i32, &mut hint, DT_NOPREFIX)
                };
                let mut display = RECT {
                    left: 20,
                    top: 264,
                    right: area.right - 20,
                    bottom: area.bottom - 12,
                };
                draw_panel(window, dc, &mut display);
            }
        }
    }
    // SAFETY: paired with this actual BeginPaint, no pin or borrowed state.
    let _ = unsafe { EndPaint(window, &paint) };
}

fn draw_notice(dc: HDC, rect: &mut RECT) {
    let text = widen(b"Local preview not available.");
    // SAFETY: actual local paint DC and a fixed result with no private data.
    let _ = unsafe { DrawTextW(dc, text.as_ptr(), text.len() as i32, rect, DT_NOPREFIX) };
}

fn draw_panel(window: HWND, dc: HDC, rect: &mut RECT) {
    let panel = PANEL.with(|slot| std::mem::take(&mut *slot.borrow_mut()));
    let restored = match panel {
        Panel::Returned(data) => {
            if data.expired() || data.scope().current_subject().is_err() {
                Panel::Empty
            } else if current_foreground().ok() != Some(window)
                || !is_open(window)
                || draw_current(&data, window, dc, rect)
            {
                Panel::Returned(data)
            } else {
                // draw_current has returned and no sensitive paint pin remains.
                draw_notice(dc, rect);
                Panel::Unavailable
            }
        }
        Panel::Unavailable => {
            draw_notice(dc, rect);
            Panel::Unavailable
        }
        Panel::Empty => Panel::Empty,
    };
    if is_open(window) && is_parent(window) {
        let retained = matches!(&restored, Panel::Returned(_));
        PANEL.with(|slot| *slot.borrow_mut() = restored);
        if !retained {
            // SAFETY: exact local timer only, no sensitive output permitted.
            let _ = unsafe { KillTimer(window, RETIRE) };
        }
    }
}

fn draw_current(preview: &LocalWorkspacePreview, window: HWND, dc: HDC, rect: &mut RECT) -> bool {
    let Some(measure_pin) = preview.paint_pin() else {
        return false;
    };
    if preview.expired() || !is_open(window) || !measure_pin.is_current() {
        return false;
    }
    let text = preview.text();
    let mut measure = *rect;
    let flags = DT_NOPREFIX | DT_WORDBREAK;
    // SAFETY: measured private literal and real DC under short physical custody.
    // This computes geometry only, with no dispatch or caller code.
    let height = unsafe {
        DrawTextW(
            dc,
            text.as_ptr(),
            text.len() as i32,
            &mut measure,
            flags | DT_CALCRECT,
        )
    };
    drop(measure_pin);
    if height <= 0
        || measure.right > rect.right
        || measure.bottom > rect.bottom
        || preview.scope().current_subject().is_err()
    {
        return false;
    }
    let Some(paint_pin) = preview.paint_pin() else {
        return false;
    };
    // SAFETY: final zero-effect check of this same-thread owned HWND, not a post
    // or callback. An actual loss during measurement is now refused.
    let same_window =
        current_foreground().ok() == Some(window) && unsafe { IsWindowVisible(window) } != 0;
    if !same_window || preview.expired() || !is_open(window) || !paint_pin.is_current() {
        return false;
    }
    // SAFETY: exact held, valid snapshot and native DC at final disclosure; no
    // generic event dispatch, external DC, callback or renderer path.
    (unsafe { DrawTextW(dc, text.as_ptr(), text.len() as i32, rect, flags) }) > 0
}
