//! Native, parent-owned credential sheet. Never expose secrets in the WebView,
//! OS window title, accessibility text or logs. The only outbound data operation
//! is an explicit, foreground, field-specific clipboard write.
use super::{PAIR_FIELDS, PairDialogResult, PairingCopyContext};
use comgu_core_runtime::{HostedZrokPairing, PendingPairView};
use std::sync::Arc;

const ERROR: &str = "Native pairing details unavailable; no credentials were copied.";
const WARNING: &str = "Copy each field into the same Gemini app. Copying does not restart the PIN timer. Clipboard history or other apps may retain copied fields.";
const REPLACE: &str = "Replace pending pairing…";
const CHECKING: &str =
    "Checking the same pairing. No fields can be copied until ComGu confirms its status.";

fn status_line(observation: PendingPairView, hint: &str) -> Option<String> {
    match observation {
        PendingPairView::Current(ms) => Some(remaining_text(ms, hint)),
        PendingPairView::Busy => Some(CHECKING.to_string()),
        PendingPairView::Inactive => None,
    }
}

fn remaining_text(ms: u64, hint: &str) -> String {
    let secs = ms.div_ceil(1000);
    if hint.is_empty() {
        format!("PIN expires in {}:{:02}", secs / 60, secs % 60)
    } else {
        format!("PIN expires in {}:{:02}. {hint}", secs / 60, secs % 60)
    }
}

#[cfg(target_os = "linux")]
pub(super) fn show(
    window: &tauri::WebviewWindow,
    pair: Arc<HostedZrokPairing>,
    context: Arc<PairingCopyContext>,
) -> Result<PairDialogResult, String> {
    use gtk::prelude::*;
    use std::{cell::Cell, rc::Rc, time::Duration};
    let parent = window.gtk_window().map_err(|_| ERROR)?;
    let Some(line) = status_line(context.observe(), context.ticket.authorization_hint()) else {
        return Ok(PairDialogResult::Expired);
    };
    let dialog = gtk::Dialog::with_buttons(
        Some("Gemini pairing details"),
        Some(&parent),
        gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
        &[
            (REPLACE, gtk::ResponseType::Other(11)),
            ("Done", gtk::ResponseType::Close),
        ],
    );
    dialog.set_default_response(gtk::ResponseType::Close);
    let grid = gtk::Grid::builder()
        .row_spacing(8)
        .column_spacing(16)
        .margin_start(18)
        .margin_end(18)
        .margin_top(14)
        .margin_bottom(14)
        .build();
    let intro = gtk::Label::new(Some(WARNING));
    intro.set_line_wrap(true);
    intro.set_max_width_chars(60);
    intro.set_xalign(0.0);
    grid.attach(&intro, 0, 0, 2, 1);
    let timer = gtk::Label::new(Some(&line));
    timer.set_xalign(0.0);
    let feedback = gtk::Label::new(None);
    feedback.set_xalign(0.0);
    for (index, (label, field)) in PAIR_FIELDS.iter().copied().enumerate() {
        let row = index as i32 + 1;
        let display = match index {
            0 => format!("MCP URL: {}", pair.mcp_url),
            1 => "OAuth client ID".to_owned(),
            2 => "OAuth client secret: ••••••••".to_owned(),
            _ => "Approval PIN: ••••••••".to_owned(),
        };
        let text = gtk::Label::new(Some(&display));
        text.set_xalign(0.0);
        text.set_line_wrap(true);
        text.set_max_width_chars(58);
        let button = gtk::Button::with_label(label);
        let grant = Arc::clone(&context);
        let bundle = Arc::clone(&pair);
        let native = window.clone();
        let output = feedback.downgrade();
        let owner = dialog.downgrade();
        button.connect_clicked(move |_| {
            let Some(owner) = owner.upgrade() else {
                return;
            };
            if !owner.is_active() {
                return;
            }
            match grant.observe() {
                PendingPairView::Current(_) => {}
                PendingPairView::Busy => {
                    if let Some(output) = output.upgrade() {
                        output.set_text(CHECKING);
                    }
                    return;
                }
                PendingPairView::Inactive => {
                    owner.response(gtk::ResponseType::Other(12));
                    return;
                }
            }
            let output = output.clone();
            crate::native_clipboard::write(
                &native,
                crate::native_clipboard::ClipboardValue::Field(field.value(&bundle)),
                move |outcome| {
                    if let Some(output) = output.upgrade() {
                        match outcome {
                            Ok(()) => output.set_text(&format!("Copied {}.", field.label())),
                            Err(_) => output.set_text("Clipboard copy could not be confirmed."),
                        }
                    }
                },
            );
        });
        grid.attach(&text, 0, row, 1, 1);
        grid.attach(&button, 1, row, 1, 1);
    }
    grid.attach(&timer, 0, 5, 2, 1);
    grid.attach(&feedback, 0, 6, 2, 1);
    dialog.content_area().add(&grid);
    let live = Rc::new(Cell::new(true));
    let running = Rc::clone(&live);
    let weak = dialog.downgrade();
    let view = Arc::clone(&context);
    let clock = gtk::glib::timeout_add_local(Duration::from_secs(1), move || {
        if let Some(parent) = weak.upgrade()
            && parent.is_visible()
            && let Some(line) = status_line(view.observe(), view.ticket.authorization_hint())
        {
            timer.set_text(&line);
            return gtk::glib::ControlFlow::Continue;
        }
        running.set(false);
        if let Some(parent) = weak.upgrade() {
            parent.response(gtk::ResponseType::Other(12));
        }
        gtk::glib::ControlFlow::Break
    });
    dialog.show_all();
    let response = loop {
        let response = dialog.run();
        if response != gtk::ResponseType::Other(11) {
            break response;
        }
        match context.observe() {
            PendingPairView::Current(_) => break response,
            PendingPairView::Busy => feedback.set_text(CHECKING),
            PendingPairView::Inactive => break gtk::ResponseType::Other(12),
        }
    };
    if live.get() {
        clock.remove();
    }
    dialog.close();
    Ok(match response {
        gtk::ResponseType::Other(11) => PairDialogResult::Replace,
        gtk::ResponseType::Other(12) => PairDialogResult::Expired,
        _ => PairDialogResult::Done,
    })
}

#[cfg(windows)]
pub(super) use windows::show;

#[cfg(windows)]
#[allow(unsafe_code)] // narrowly scoped native TaskDialog callback and HWND messaging
mod windows {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        panic::{AssertUnwindSafe, catch_unwind},
        ptr,
        rc::Rc,
    };
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::{
            Controls::*,
            WindowsAndMessaging::{GetForegroundWindow, IDCLOSE, PostMessageW, SendMessageW},
        },
    };

    const FIRST: i32 = 101;
    const REPLACE_ID: i32 = 110;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    struct Sheet<'a> {
        window: &'a tauri::WebviewWindow,
        pair: Arc<HostedZrokPairing>,
        context: Arc<PairingCopyContext>,
        notice: RefCell<String>,
        last_second: Cell<Option<u64>>,
        expired: Cell<bool>,
    }
    fn expire(hwnd: HWND, sheet: &Sheet<'_>) {
        if !sheet.expired.replace(true) {
            // SAFETY: the task dialog supplies its HWND, valid until the modal
            // returns. Post, do not recursively re-enter a click callback.
            unsafe {
                PostMessageW(hwnd, TDM_CLICK_BUTTON as u32, IDCLOSE as usize, 0);
            }
        }
    }

    fn footer(hwnd: HWND, sheet: &Sheet<'_>, observation: PendingPairView) {
        let Some(mut line) = status_line(observation, sheet.context.ticket.authorization_hint())
        else {
            expire(hwnd, sheet);
            return;
        };
        if let PendingPairView::Current(_) = observation {
            line.push_str("  ");
            line.push_str(&sheet.notice.borrow());
        }
        let text = wide(&line);
        // SAFETY: a synchronous message copies the NUL-terminated buffer before return.
        unsafe {
            SendMessageW(
                hwnd,
                TDM_SET_ELEMENT_TEXT as u32,
                TDE_FOOTER as usize,
                text.as_ptr() as isize,
            );
        }
    }

    unsafe extern "system" fn notify(
        hwnd: HWND,
        msg: u32,
        w: WPARAM,
        _: LPARAM,
        data: isize,
    ) -> i32 {
        // SAFETY: show supplies this exact reference and keeps it live during
        // the synchronous TaskDialogIndirect invocation. No mutable reference
        // is created; a message may re-enter the native notification callback.
        let sheet = unsafe { &*(data as *const Sheet<'_>) };
        catch_unwind(AssertUnwindSafe(|| {
            match msg as i32 {
                TDN_TIMER => {
                    let sec = (w as u64) / 1000;
                    if sheet.last_second.replace(Some(sec)) != Some(sec) {
                        footer(hwnd, sheet, sheet.context.observe());
                    }
                }
                TDN_BUTTON_CLICKED => {
                    let id = w as i32;
                    if id == IDCLOSE {
                        return 0;
                    }
                    let observation = sheet.context.observe();
                    if !matches!(observation, PendingPairView::Current(_)) {
                        footer(hwnd, sheet, observation);
                        return 1;
                    }
                    // SAFETY: only this foreground native window may copy.
                    if unsafe { GetForegroundWindow() } != hwnd {
                        return 1;
                    }
                    if id == REPLACE_ID {
                        return 0;
                    }
                    if let Some((_, field)) = id
                        .checked_sub(FIRST)
                        .and_then(|n| usize::try_from(n).ok())
                        .and_then(|n| PAIR_FIELDS.get(n))
                    {
                        let done = Rc::new(Cell::new(false));
                        let status = Rc::clone(&done);
                        crate::native_clipboard::write(
                            sheet.window,
                            crate::native_clipboard::ClipboardValue::Field(
                                field.value(&sheet.pair),
                            ),
                            move |r| status.set(r.is_ok()),
                        );
                        *sheet.notice.borrow_mut() = if done.get() {
                            format!("Copied {}.", field.label())
                        } else {
                            "Clipboard copy could not be confirmed.".into()
                        };
                        footer(hwnd, sheet, observation);
                    }
                    return 1; // keep the same dialog/generation open
                }
                _ => {}
            }
            0
        }))
        .unwrap_or_else(|_| {
            expire(hwnd, sheet);
            0
        })
    }

    pub(in crate::lifecycle) fn show(
        window: &tauri::WebviewWindow,
        pair: Arc<HostedZrokPairing>,
        context: Arc<PairingCopyContext>,
    ) -> Result<PairDialogResult, String> {
        let parent = window.hwnd().map_err(|_| ERROR)?.0 as HWND;
        if parent.is_null() {
            return Err(ERROR.into());
        }
        let Some(line) = status_line(context.observe(), context.ticket.authorization_hint()) else {
            return Ok(PairDialogResult::Expired);
        };
        let title = wide("Gemini pairing details");
        let instruction = wide("Connect the same Gemini app with these four fields");
        let description = wide(&format!("MCP URL: {}\n\n{}", pair.mcp_url, WARNING));
        let foot = wide(&line);
        let sheet = Sheet {
            window,
            pair,
            context,
            notice: RefCell::new(String::new()),
            expired: Cell::new(false),
            last_second: Cell::new(None),
        };
        let labels: Vec<_> = PAIR_FIELDS
            .iter()
            .map(|(label, _)| wide(label))
            .chain(std::iter::once(wide(REPLACE)))
            .collect();
        let buttons: Vec<_> = labels
            .iter()
            .enumerate()
            .map(|(i, label)| TASKDIALOG_BUTTON {
                nButtonID: if i == PAIR_FIELDS.len() {
                    REPLACE_ID
                } else {
                    FIRST + i as i32
                },
                pszButtonText: label.as_ptr(),
            })
            .collect();
        let config = TASKDIALOGCONFIG {
            cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
            hwndParent: parent,
            dwFlags: TDF_ALLOW_DIALOG_CANCELLATION
                | TDF_CALLBACK_TIMER
                | TDF_USE_COMMAND_LINKS_NO_ICON
                | TDF_POSITION_RELATIVE_TO_WINDOW,
            dwCommonButtons: TDCBF_CLOSE_BUTTON,
            pszWindowTitle: title.as_ptr(),
            pszMainInstruction: instruction.as_ptr(),
            pszContent: description.as_ptr(),
            pszFooter: foot.as_ptr(),
            cButtons: buttons.len() as u32,
            pButtons: buttons.as_ptr(),
            nDefaultButton: IDCLOSE,
            pfCallback: Some(notify),
            lpCallbackData: &sheet as *const Sheet<'_> as isize,
            ..Default::default()
        };
        let mut result = 0;
        // SAFETY: v6 common controls are declared in the installed manifest.
        // All inputs, button IDs, UTF-16 labels and callback state are owned
        // until this call returns. An OS refusal has no generic Yes/No fallback.
        let hr =
            unsafe { TaskDialogIndirect(&config, &mut result, ptr::null_mut(), ptr::null_mut()) };
        if hr < 0 {
            return Err(ERROR.into());
        }
        Ok(if sheet.expired.get() {
            PairDialogResult::Expired
        } else if result == REPLACE_ID {
            PairDialogResult::Replace
        } else {
            PairDialogResult::Done
        })
    }
}
